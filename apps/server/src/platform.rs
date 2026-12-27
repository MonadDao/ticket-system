//! Local platform login with a session separate from organization authorization.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use ticket_application::Error;
use ticket_auth::{Secret, Verifier, hash_platform_password, verify_platform_password};
use ticket_postgres::PostgresPlatformAuth;
use ticket_web::{
    Organizations,
    http::{self, Failure, Response},
};
use tokio::{runtime::Handle, sync::Semaphore};
use trillium::{Conn, Headers, Method, Status};
use trillium_router::Router;

const LOGIN: &str = "/platform/login";
const DIRECTORY: &str = "/platform/organizations";
const COOKIE: &str = "__Host-ticket-platform";
const COOKIE_FLAGS: &str = "Path=/; Secure; HttpOnly; SameSite=Strict";
const LOGIN_FORM_LIMIT: u64 = 4096;
const ATTEMPTS_PER_MINUTE: u8 = 12;

#[derive(Clone)]
pub(super) struct Platform {
    orgs: Organizations,
    store: Arc<PostgresPlatformAuth>,
    runtime: Handle,
    attempts: Arc<Mutex<LoginWindow>>,
    hashes: Arc<Semaphore>,
    dummy_hash: Arc<str>,
}

struct LoginWindow {
    started: Instant,
    attempts: u8,
}

impl LoginWindow {
    fn take(&mut self, now: Instant) -> Result<(), Status> {
        if now.duration_since(self.started) >= Duration::from_secs(60) {
            self.started = now;
            self.attempts = 0;
        }
        if self.attempts >= ATTEMPTS_PER_MINUTE {
            return Err(Status::TooManyRequests);
        }
        self.attempts += 1;
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Login {
    username: String,
    password: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Logout {
    csrf: String,
}

impl Platform {
    pub(super) fn new(store: PostgresPlatformAuth, orgs: Organizations) -> Result<Self, Error> {
        let (_, dummy_secret) = Verifier::issue().map_err(|_| Error::Unavailable)?;
        let dummy_hash =
            hash_platform_password(dummy_secret.expose()).map_err(|_| Error::Unavailable)?;
        Ok(Self {
            orgs,
            store: Arc::new(store),
            runtime: Handle::try_current().map_err(|_| Error::Unavailable)?,
            attempts: Arc::new(Mutex::new(LoginWindow {
                started: Instant::now(),
                attempts: 0,
            })),
            hashes: Arc::new(Semaphore::new(2)),
            dummy_hash: Arc::from(dummy_hash),
        })
    }

    pub(super) fn routes(router: Router) -> Router {
        let read = [Method::Get, Method::Head];
        router
            .any(&read, LOGIN, Self::login_page)
            .post(LOGIN, Self::sign_in)
            .post("/platform/logout", Self::sign_out)
            .any(&read, "/platform", Self::directory)
            .any(&read, DIRECTORY, Self::directory)
    }

    fn same_origin(&self, headers: &Headers) -> Result<(), Error> {
        if http::single(headers, "origin") != Some(self.orgs.origin()) {
            return Err(Error::Forbidden);
        }
        Ok(())
    }

    async fn login_page(conn: Conn) -> Conn {
        Response::send(conn, Ok(Response::html(ticket_web::platform_login(None))))
    }

    async fn sign_in(mut conn: Conn) -> Conn {
        match Self::authenticate(&mut conn).await {
            Ok(session) => {
                conn.response_headers_mut().insert(
                    "set-cookie",
                    format!(
                        "{COOKIE}={}; {COOKIE_FLAGS}; Max-Age=1800",
                        session.expose()
                    ),
                );
                Response::send(conn, Ok(Response::redirect(DIRECTORY.to_owned())))
            }
            Err(Failure::Application(Error::Unauthorized)) => Response::send(
                conn,
                Ok(Response::html_with_status(
                    Status::Unauthorized,
                    ticket_web::platform_login(Some("用户名或密码不正确")),
                )),
            ),
            Err(Failure::Request(Status::TooManyRequests)) => {
                let conn = conn.with_response_header("retry-after", "60");
                Response::send(
                    conn,
                    Ok(Response::html_with_status(
                        Status::TooManyRequests,
                        ticket_web::platform_login(Some("登录尝试过多，请稍后再试")),
                    )),
                )
            }
            Err(error) => Response::send(conn, Err(error)),
        }
    }

    async fn authenticate(conn: &mut Conn) -> Result<Secret, Failure> {
        let login = http::form::<Login>(conn, LOGIN_FORM_LIMIT).await?;
        let this = http::state::<Self>(conn)?.clone();
        this.same_origin(conn.request_headers())?;
        let previous = session_cookie(conn.request_headers()).map(digest);
        let permit = this
            .hashes
            .clone()
            .try_acquire_owned()
            .map_err(|_| Status::TooManyRequests)?;
        this.attempts
            .lock()
            .map_err(|_| Error::Unavailable)?
            .take(Instant::now())?;

        let store = this.store;
        let dummy_hash = this.dummy_hash;
        this.runtime
            .spawn(async move {
                let Login { username, password } = login;
                if !(3..=64).contains(&username.len())
                    || !username
                        .as_bytes()
                        .first()
                        .is_some_and(u8::is_ascii_lowercase)
                    || !username.bytes().all(|b| {
                        b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_'
                    })
                {
                    return Err(Error::Unauthorized);
                }
                let credential = store.credential(&username).await?;
                let valid = tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    let hash = credential
                        .as_ref()
                        .map_or(dummy_hash.as_ref(), |credential| credential.password_hash());
                    if verify_platform_password(hash, &password) {
                        credential
                    } else {
                        None
                    }
                })
                .await
                .map_err(|_| Error::Unavailable)?
                .ok_or(Error::Unauthorized)?;
                let (_, session) = Verifier::issue().map_err(|_| Error::Unavailable)?;
                store
                    .start_session(
                        &username,
                        &valid,
                        &digest(session.expose()),
                        previous.as_ref(),
                    )
                    .await?;
                Ok(session)
            })
            .await
            .map_err(|_| Error::Unavailable)?
            .map_err(Failure::Application)
    }

    async fn directory(conn: Conn) -> Conn {
        let result = Self::authorized_directory(&conn).await;
        Response::send(conn, result)
    }

    async fn authorized_directory(conn: &Conn) -> Result<Response, Failure> {
        let this = http::state::<Self>(conn)?;
        let Some(token) = session_cookie(conn.request_headers()) else {
            return Ok(Response::redirect(LOGIN.to_owned()));
        };
        let hash = digest(token);
        let store = this.store.clone();
        let username = this
            .runtime
            .spawn(async move { store.session_username(&hash).await })
            .await
            .map_err(|_| Error::Unavailable)??;
        let Some(username) = username else {
            return Ok(Response::redirect(LOGIN.to_owned()));
        };
        let organizations = this.orgs.platform_directory()?;
        Ok(Response::html(ticket_web::platform_directory(
            username,
            csrf(token),
            organizations,
        )))
    }

    async fn sign_out(mut conn: Conn) -> Conn {
        let result = Self::end_session(&mut conn).await;
        if result.is_ok() {
            conn.response_headers_mut().insert(
                "set-cookie",
                format!("{COOKIE}=; {COOKIE_FLAGS}; Max-Age=0"),
            );
        }
        Response::send(conn, result)
    }

    async fn end_session(conn: &mut Conn) -> Result<Response, Failure> {
        let logout = http::form::<Logout>(conn, LOGIN_FORM_LIMIT).await?;
        let this = http::state::<Self>(conn)?.clone();
        this.same_origin(conn.request_headers())?;
        let token = session_cookie(conn.request_headers()).ok_or(Error::Unauthorized)?;
        let expected = csrf(token);
        let hash = digest(token);
        if !bool::from(expected.as_bytes().ct_eq(logout.csrf.as_bytes())) {
            return Err(Error::Forbidden.into());
        }
        this.runtime
            .spawn(async move { this.store.end_session(&hash).await })
            .await
            .map_err(|_| Error::Unavailable)??;
        Ok(Response::redirect(LOGIN.to_owned()))
    }
}

fn session_cookie(headers: &Headers) -> Option<&str> {
    let mut values = http::single(headers, "cookie")?
        .split(';')
        .filter_map(|pair| pair.trim().split_once('='))
        .filter_map(|(name, value)| (name == COOKIE).then_some(value));
    let token = values.next()?;
    if values.next().is_some()
        || token.len() != 43
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }
    Some(token)
}

fn digest(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

fn csrf(token: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(b"ticket-platform-logout\0");
    hash.update(token.as_bytes());
    URL_SAFE_NO_PAD.encode(hash.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_window_limits_attempts_without_tracking_untrusted_keys() -> Result<(), Status> {
        let now = Instant::now();
        let mut window = LoginWindow {
            started: now,
            attempts: 0,
        };
        for _ in 0..ATTEMPTS_PER_MINUTE {
            window.take(now)?;
        }
        assert_eq!(window.take(now), Err(Status::TooManyRequests));
        window.take(now + Duration::from_secs(60))
    }
}
