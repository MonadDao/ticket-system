//! GitHub App HTTP entry points and tenant worker assembly.

use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use ticket_application::{Error, OrgId};
use ticket_auth::{Secret, Verifier};
use ticket_connectors::github::{GithubApp, GithubInstallation};
use ticket_web::{
    Organizations, github_selection,
    http::{self, Failure, Response},
    session_cookie,
};
use trillium::{Conn, Headers, Method, Status};
use trillium_router::Router;

const CALLBACK: &str = "/integrations/github/callback";
pub(super) const WEBHOOK_BODY_LIMIT: u64 = 1024 * 1024;
pub(super) const OAUTH_FORM_LIMIT: u64 = 2 * 1024 * 1024;
const VALID_FOR: Duration = Duration::from_secs(600);
const HISTORY: usize = 4096;

#[derive(Clone)]
pub(super) struct Github {
    orgs: Organizations,
    app: Arc<GithubApp>,
    control: Arc<Mutex<Control>>,
}

#[derive(Default)]
struct Control {
    attempts: BTreeMap<OrgId, Attempt>,
    owners: BTreeMap<u64, OrgId>,
    invalidated: BTreeMap<u64, u64>,
    epoch: u64,
    deliveries: VecDeque<String>,
}

struct Attempt {
    state: Verifier,
    pkce: Option<Secret>,
    choices: Vec<GithubInstallation>,
    expires: Instant,
    epoch: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    csrf: String,
}

#[derive(Deserialize)]
struct Callback {
    state: String,
    code: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    csrf: String,
    installation: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Confirmation {
    csrf: String,
    installation: u64,
    proof: String,
}

impl Github {
    pub(super) fn new(app: GithubApp, orgs: Organizations) -> Self {
        Self {
            orgs,
            app: Arc::new(app),
            control: Arc::default(),
        }
    }

    pub(super) fn routes(router: Router) -> Router {
        let read = [Method::Get, Method::Head];
        router
            .any(&read, "/o/:org/settings/github/install", Self::install)
            .post("/o/:org/settings/github/connect", Self::connect)
            .get(CALLBACK, Self::callback)
            .post("/o/:org/settings/github/confirm", Self::confirm)
            .post("/o/:org/settings/github/disconnect", Self::disconnect)
            .post("/integrations/github/webhook", Self::webhook)
    }

    pub(super) async fn serve(&self, org: OrgId) -> Result<(), Error> {
        let tenant = self.orgs.tenant(org)?;
        let mut timer = tokio::time::interval(Duration::from_secs(5));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            timer.tick().await;
            self.app.run_once(tenant).await?;
        }
    }

    fn callback_url(&self) -> String {
        format!("{}{CALLBACK}", self.orgs.origin())
    }

    fn authorize<'a>(
        &self,
        org: OrgId,
        headers: &'a Headers,
        csrf: Option<&str>,
    ) -> Result<&'a str, Error> {
        if csrf.is_some() && header(headers, "origin")? != self.orgs.origin() {
            return Err(Error::Forbidden);
        }
        let cookie = session_cookie(headers)?;
        self.orgs.with_org(org, |data| {
            let admin = data.admin(cookie)?;
            if csrf.is_some_and(|token| token != admin.csrf()) {
                return Err(Error::Forbidden);
            }
            Ok(())
        })?;
        Ok(cookie)
    }

    async fn install(conn: Conn) -> Conn {
        let result = (|| {
            let org = OrgId(http::number(&conn, "org")?);
            let this = http::state::<Self>(&conn)?;
            this.authorize(org, conn.request_headers(), None)?;
            Ok(Response::redirect(this.app.install_url()))
        })();
        Response::send(conn, result)
    }

    async fn connect(mut conn: Conn) -> Conn {
        let result = Self::begin_connect(&mut conn).await;
        Response::send(conn, result)
    }

    async fn begin_connect(conn: &mut Conn) -> Result<Response, Failure> {
        let org = OrgId(http::number(conn, "org")?);
        let form = http::form::<Start>(conn, OAUTH_FORM_LIMIT).await?;
        let this = http::state::<Self>(conn)?;
        this.authorize(org, conn.request_headers(), Some(&form.csrf))?;
        let (state, nonce) = Verifier::issue().map_err(|_| Error::Unavailable)?;
        let (_, pkce) = Verifier::issue().map_err(|_| Error::Unavailable)?;
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(pkce.expose().as_bytes()));
        let wire = format!("{}.{}", org.0, nonce.expose());
        let target = this
            .app
            .oauth_url(&this.callback_url(), &wire, &challenge)?;
        let mut control = this.control.lock().map_err(|_| Error::Unavailable)?;
        let epoch = control.epoch;
        control.attempts.insert(
            org,
            Attempt {
                state,
                pkce: Some(pkce),
                choices: Vec::new(),
                expires: Instant::now() + VALID_FOR,
                epoch,
            },
        );
        Ok(Response::html(ticket_web::github_connect(target)))
    }

    async fn callback(conn: Conn) -> Conn {
        let result = Self::complete_oauth(&conn).await;
        Response::send(conn, result)
    }

    async fn complete_oauth(conn: &Conn) -> Result<Response, Failure> {
        let query = http::query::<Callback>(conn)?;
        let this = http::state::<Self>(conn)?;
        let (org, nonce) = query.state.split_once('.').ok_or(Error::Invalid)?;
        let id = OrgId(org.parse().map_err(|_| Error::Invalid)?);
        let cookie = this.authorize(id, conn.request_headers(), None)?;
        if query.code.is_empty() || query.code.len() > 512 {
            return Err(Error::Invalid.into());
        }
        let pkce = this
            .control
            .lock()
            .map_err(|_| Error::Unavailable)?
            .take_pkce(id, nonce)?;
        let choices = tokio::time::timeout(
            Duration::from_secs(60),
            this.app
                .authorized_installations(&this.callback_url(), &query.code, pkce.expose()),
        )
        .await
        .map_err(|_| Error::Unavailable)??;
        let csrf = this
            .orgs
            .with_org(id, |org| Ok(org.admin(cookie)?.csrf().to_owned()))?;
        let proof = this
            .control
            .lock()
            .map_err(|_| Error::Unavailable)?
            .stage_choices(id, nonce, choices)?;
        Ok(Response::html(github_selection(
            id,
            csrf,
            nonce.to_owned(),
            proof,
        )))
    }

    async fn confirm(mut conn: Conn) -> Conn {
        let result = Self::confirm_installation(&mut conn).await;
        Response::send(conn, result)
    }

    async fn confirm_installation(conn: &mut Conn) -> Result<Response, Failure> {
        let org = OrgId(http::number(conn, "org")?);
        let form = http::form::<Confirmation>(conn, OAUTH_FORM_LIMIT).await?;
        let this = http::state::<Self>(conn)?;
        let cookie = this.authorize(org, conn.request_headers(), Some(&form.csrf))?;
        this.control
            .lock()
            .map_err(|_| Error::Unavailable)?
            .commit(&this.orgs, org, cookie, form.installation, &form.proof)?;
        Ok(settings(org))
    }

    async fn disconnect(mut conn: Conn) -> Conn {
        let result = Self::disconnect_installation(&mut conn).await;
        Response::send(conn, result)
    }

    async fn disconnect_installation(conn: &mut Conn) -> Result<Response, Failure> {
        let org = OrgId(http::number(conn, "org")?);
        let form = http::form::<Selection>(conn, OAUTH_FORM_LIMIT).await?;
        let this = http::state::<Self>(conn)?;
        let cookie = this.authorize(org, conn.request_headers(), Some(&form.csrf))?;
        let mut c = this.control.lock().map_err(|_| Error::Unavailable)?;
        if c.owners.get(&form.installation) != Some(&org) {
            return Err(Error::NotFound.into());
        }
        // Preserve installation ownership so a disconnect cannot transfer access to a different tenant.
        this.orgs.with_org(org, |data| {
            data.admin(cookie)?.disconnect_github(form.installation);
            Ok(())
        })?;
        c.attempts.remove(&org);
        Ok(settings(org))
    }

    async fn webhook(mut conn: Conn) -> Conn {
        let result = Self::receive_webhook(&mut conn).await;
        Response::send(conn, result)
    }

    async fn receive_webhook(conn: &mut Conn) -> Result<Response, Failure> {
        let body = http::bytes(conn, WEBHOOK_BODY_LIMIT).await?;
        let this = http::state::<Self>(conn)?;
        let headers = conn.request_headers();
        let event = header(headers, "x-github-event")?;
        let signature = header(headers, "x-hub-signature-256")?;
        let delivery = header(headers, "x-github-delivery")?;
        if delivery.len() != 36 || !delivery.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
            return Err(Error::Invalid.into());
        }
        if let Some(revoke) = this.app.revocation(event, signature, &body)? {
            this.control
                .lock()
                .map_err(|_| Error::Unavailable)?
                .apply_revocation(&this.orgs, delivery, revoke)?;
        }
        Ok(Response::empty(Status::NoContent))
    }
}

impl Control {
    fn take_pkce(&mut self, org: OrgId, nonce: &str) -> Result<Secret, Error> {
        self.attempts
            .get_mut(&org)
            .filter(|attempt| Instant::now() < attempt.expires && attempt.state.accepts(nonce))
            .and_then(|attempt| attempt.pkce.take())
            .ok_or(Error::Forbidden)
    }

    fn stage_choices(
        &mut self,
        org: OrgId,
        nonce: &str,
        mut choices: Vec<GithubInstallation>,
    ) -> Result<Vec<(u64, Vec<String>)>, Error> {
        let attempt = self
            .attempts
            .get(&org)
            .filter(|a| Instant::now() < a.expires && a.state.accepts(nonce) && a.pkce.is_none())
            .ok_or(Error::Forbidden)?;
        choices.retain(|i| {
            self.owners.get(&i.id).is_none_or(|owner| *owner == org)
                && self
                    .invalidated
                    .get(&i.id)
                    .is_none_or(|revision| *revision <= attempt.epoch)
        });
        let display = choices
            .iter()
            .map(|i| {
                (
                    i.id,
                    i.repositories
                        .iter()
                        .map(|(_, name)| name.clone())
                        .collect(),
                )
            })
            .collect();
        self.attempts.get_mut(&org).ok_or(Error::Forbidden)?.choices = choices;
        Ok(display)
    }

    fn commit(
        &mut self,
        orgs: &Organizations,
        org: OrgId,
        cookie: &str,
        installation: u64,
        proof: &str,
    ) -> Result<(), Error> {
        if self
            .owners
            .get(&installation)
            .is_some_and(|owner| *owner != org)
        {
            return Err(Error::Forbidden);
        }
        if !self
            .attempts
            .get(&org)
            .is_some_and(|a| a.state.accepts(proof))
        {
            return Err(Error::Forbidden);
        }
        let attempt = self
            .attempts
            .remove(&org)
            .filter(|a| Instant::now() < a.expires && a.pkce.is_none())
            .ok_or(Error::Forbidden)?;
        if self
            .invalidated
            .get(&installation)
            .is_some_and(|epoch| *epoch > attempt.epoch)
        {
            return Err(Error::Forbidden);
        }
        let choice = attempt
            .choices
            .into_iter()
            .find(|i| i.id == installation)
            .ok_or(Error::Forbidden)?;
        orgs.with_org(org, |data| {
            data.admin(cookie)?
                .save_github(choice.id, choice.repositories)
        })?;
        self.owners.insert(choice.id, org);
        Ok(())
    }

    fn apply_revocation(
        &mut self,
        orgs: &Organizations,
        delivery: &str,
        revoke: ticket_connectors::github::Revocation,
    ) -> Result<(), Error> {
        if self.deliveries.iter().any(|d| d == delivery) {
            return Ok(());
        }
        let epoch = self.epoch.checked_add(1).ok_or(Error::Unavailable)?;
        if let Some(&org) = self.owners.get(&revoke.installation) {
            orgs.with_org(org, |data| {
                data.revoke_github(revoke.installation, revoke.repositories.as_deref());
                Ok(())
            })?;
        }
        self.epoch = epoch;
        self.invalidated.insert(revoke.installation, epoch);
        if self.deliveries.len() >= HISTORY {
            self.deliveries.pop_front();
        }
        self.deliveries.push_back(delivery.to_owned());
        Ok(())
    }
}

fn header<'a>(headers: &'a Headers, name: &str) -> Result<&'a str, Error> {
    let mut all = headers.get_values(name).ok_or(Error::Forbidden)?.iter();
    let value = all
        .next()
        .and_then(|v| v.as_str())
        .ok_or(Error::Forbidden)?;
    if all.next().is_some() {
        return Err(Error::Invalid);
    }
    Ok(value)
}

fn settings(org: OrgId) -> Response {
    Response::redirect(format!("/o/{}/settings/integrations#github", org.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ticket_application::{Organization, QueueId};
    use ticket_connectors::github::Revocation;
    use trillium_testing::TestServer;

    #[tokio::test]
    async fn head_cannot_enter_the_oauth_callback() -> Result<(), Error> {
        let (org, _) = Organization::provision(OrgId(1), &[QueueId(1)])?;
        let orgs = Organizations::new("https://tickets.example", vec![org])?;
        let http =
            TestServer::new(ticket_web::workspace(orgs, Github::routes(Router::new()))).await;
        http.build(Method::Head, CALLBACK)
            .await
            .assert_status(Status::MethodNotAllowed);
        Ok(())
    }

    fn begin(control: &mut Control, org: OrgId) -> Result<Secret, Error> {
        let (state, proof) = Verifier::issue().map_err(|_| Error::Unavailable)?;
        control.attempts.insert(
            org,
            Attempt {
                state,
                pkce: Some(Verifier::issue().map_err(|_| Error::Unavailable)?.1),
                choices: Vec::new(),
                expires: Instant::now() + VALID_FOR,
                epoch: control.epoch,
            },
        );
        Ok(proof)
    }

    fn choice(installation: u64) -> Vec<GithubInstallation> {
        vec![GithubInstallation {
            id: installation,
            repositories: vec![
                (20, "tenant/allowed".to_owned()),
                (21, "tenant/second".to_owned()),
            ],
        }]
    }

    #[test]
    fn installation_is_exclusive_and_revocation_invalidates_uncommitted_and_active_grants()
    -> Result<(), Error> {
        let (mut a, ca) = Organization::provision(OrgId(1), &[QueueId(1)])?;
        let (mut b, cb) = Organization::provision(OrgId(2), &[QueueId(1)])?;
        a.enable_github();
        b.enable_github();
        let orgs = Organizations::new("https://tickets.example", vec![a, b])?;
        let mut control = Control::default();
        let a = OrgId(1);
        let b = OrgId(2);
        let first = begin(&mut control, a)?;
        let second = begin(&mut control, b)?;
        assert!(matches!(
            control.take_pkce(a, second.expose()),
            Err(Error::Forbidden)
        ));
        let _pkce = control.take_pkce(a, first.expose())?;
        assert!(matches!(
            control.take_pkce(a, first.expose()),
            Err(Error::Forbidden)
        ));
        let _pkce = control.take_pkce(b, second.expose())?;
        assert_eq!(
            control.stage_choices(a, first.expose(), choice(70))?.len(),
            1
        );
        assert_eq!(
            control.stage_choices(b, second.expose(), choice(70))?.len(),
            1
        );
        assert_eq!(
            control.commit(&orgs, a, ca.expose(), 70, second.expose()),
            Err(Error::Forbidden)
        );
        control.commit(&orgs, a, ca.expose(), 70, first.expose())?;
        assert_eq!(
            control.commit(&orgs, a, ca.expose(), 70, first.expose()),
            Err(Error::Forbidden)
        );
        assert_eq!(
            control.commit(&orgs, b, cb.expose(), 70, second.expose()),
            Err(Error::Forbidden)
        );
        let stale = begin(&mut control, a)?;
        let _pkce = control.take_pkce(a, stale.expose())?;
        assert_eq!(
            control.stage_choices(a, stale.expose(), choice(70))?.len(),
            1
        );
        let revoke = || Revocation {
            installation: 70,
            repositories: Some(vec![20]),
        };
        control.apply_revocation(&orgs, "first", revoke())?;
        assert_eq!(
            control.commit(&orgs, a, ca.expose(), 70, stale.expose()),
            Err(Error::Forbidden)
        );
        let repos = |id, cookie: &Secret| {
            orgs.with_org(id, |o| {
                Ok(o.admin(cookie.expose())?
                    .github_repositories()
                    .map(|r| r.id())
                    .collect::<Vec<_>>())
            })
        };
        assert_eq!(repos(a, &ca)?, vec![21]);
        assert!(repos(b, &cb)?.is_empty());
        let renewed = begin(&mut control, a)?;
        let _pkce = control.take_pkce(a, renewed.expose())?;
        control.stage_choices(a, renewed.expose(), choice(70))?;
        control.commit(&orgs, a, ca.expose(), 70, renewed.expose())?;
        control.apply_revocation(&orgs, "first", revoke())?;
        assert_eq!(repos(a, &ca)?, vec![20, 21]);
        control.apply_revocation(
            &orgs,
            "uninstall",
            Revocation {
                installation: 70,
                repositories: None,
            },
        )?;
        assert!(repos(a, &ca)?.is_empty());
        Ok(())
    }
}
