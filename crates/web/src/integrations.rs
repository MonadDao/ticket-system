use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use axum::extract::DefaultBodyLimit;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router, middleware};
use serde_json::json;
use ticket_application::{Error, OrgId, Organization};

use crate::{admin, api, board};

/// Registry shared by the trusted chat transports and the HTTP router.
/// Separate locks prevent a slow tenant from holding a global lock.
#[derive(Clone)]
pub struct Organizations {
    tenants: Arc<BTreeMap<OrgId, Mutex<Organization>>>,
    pub(crate) origin: Arc<str>,
}

impl Organizations {
    /// Browser origin configured by the trusted host.
    pub fn origin(&self) -> &str {
        &self.origin
    }

    /// Returns the tenant lock for a trusted background worker. The worker
    /// checks its pinned organization and releases the lock before network I/O.
    ///
    /// # Errors
    /// Rejects unknown tenants.
    pub fn tenant(&self, id: OrgId) -> Result<&Mutex<Organization>, Error> {
        self.tenants.get(&id).ok_or(Error::Unauthorized)
    }

    /// Registers already provisioned organizations with a fixed browser origin.
    ///
    /// # Errors
    /// Rejects duplicate IDs or a missing HTTPS origin.
    pub fn new(origin: &str, orgs: Vec<Organization>) -> Result<Self, Error> {
        let authority = origin.strip_prefix("https://").ok_or(Error::Invalid)?;
        if authority.is_empty()
            || authority.contains(['/', '?', '#', '@'])
            || authority.contains(char::is_whitespace)
        {
            return Err(Error::Invalid);
        }
        let mut tenants = BTreeMap::new();
        for org in orgs {
            if tenants.insert(org.id(), Mutex::new(org)).is_some() {
                return Err(Error::Conflict);
            }
        }
        Ok(Self {
            tenants: Arc::new(tenants),
            origin: Arc::from(origin),
        })
    }

    /// Runs one synchronous operation. Transport workers must perform network I/O
    /// outside this closure and select the tenant from their trusted installation.
    ///
    /// # Errors
    /// Returns the operation error or fails closed on an absent or poisoned tenant.
    pub fn with_org<T>(
        &self,
        id: OrgId,
        action: impl FnOnce(&mut Organization) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let mut org = self
            .tenants
            .get(&id)
            .ok_or(Error::Unauthorized)?
            .lock()
            .map_err(|_| Error::Unavailable)?;
        action(&mut org)
    }
}

/// Sanitized HTTP representation of an application error.
pub struct Failure(pub(crate) Error);

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Self(error)
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let status = match self.0 {
            Error::Unauthorized => StatusCode::UNAUTHORIZED,
            Error::Forbidden => StatusCode::FORBIDDEN,
            Error::NotFound => StatusCode::NOT_FOUND,
            Error::Invalid => StatusCode::UNPROCESSABLE_ENTITY,
            Error::Conflict => StatusCode::CONFLICT,
            Error::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
        };
        (status, Json(json!({ "error": self.0.to_string() }))).into_response()
    }
}

pub(crate) fn single<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let first = values.next()?.to_str().ok()?;
    if values.next().is_some() {
        None
    } else {
        Some(first)
    }
}

/// Apply the workspace response policy to integration routes.
pub async fn protect(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("private, no-store"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        header::HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        header::HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        header::HeaderValue::from_static(
            "default-src 'none'; style-src 'self'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'",
        ),
    );
    response
}

async fn stylesheet() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        include_str!("../styles/workspace.css"),
    )
}

/// Builds the cookie-authenticated workspace and separate bearer-only API routes.
/// No public route accepts events purporting to originate from a chat platform.
pub fn integration_router(orgs: Organizations) -> Router {
    Router::new()
        .route("/assets/workspace.css", get(stylesheet))
        .route("/o/{org}", get(board::show))
        .route("/o/{org}/tickets", get(board::show))
        .route("/o/{org}/tickets/{id}/decision", post(board::decide))
        .route(
            "/o/{org}/settings/integrations",
            get(admin::show).post(admin::change),
        )
        .route("/api/v1/orgs/{org}/bots", get(api::bots).post(api::add_bot))
        .route(
            "/api/v1/orgs/{org}/bots/{id}",
            axum::routing::patch(api::set_bot),
        )
        .route(
            "/api/v1/orgs/{org}/members",
            get(api::members).post(api::add_member),
        )
        .route(
            "/api/v1/orgs/{org}/members/{id}",
            axum::routing::patch(api::set_member),
        )
        .route("/api/v1/orgs/{org}/tickets", post(api::create_ticket))
        .route("/api/v1/orgs/{org}/tickets/{id}", get(api::ticket))
        .route(
            "/api/v1/orgs/{org}/tickets/{id}/close",
            post(api::close_ticket),
        )
        .layer(DefaultBodyLimit::max(8192))
        .layer(middleware::map_response(protect))
        .with_state(orgs)
}
