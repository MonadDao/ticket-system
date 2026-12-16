use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use ticket_application::{Error, OrgId, Organization};
use trillium::{Conn, Handler, Method, state};
use trillium_router::Router;

use crate::{admin, api, board, http::Protect};

/// Registry shared by the trusted chat transports and the HTTP router.
/// Separate locks prevent a slow tenant from holding a global lock.
#[derive(Clone)]
pub struct Organizations {
    tenants: Arc<BTreeMap<OrgId, Mutex<Organization>>>,
    origin: Arc<str>,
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

async fn stylesheet(conn: Conn) -> Conn {
    conn.with_response_header("content-type", "text/css; charset=utf-8")
        .ok(include_str!("../styles/workspace.css"))
}

/// Adds the workspace and bearer API to the host's router, with the same request
/// path and response policy applied to every route.
pub fn workspace(organizations: Organizations, router: Router) -> impl Handler {
    let read = [Method::Get, Method::Head];
    let router = router
        .without_options_handling()
        .with_method_not_allowed()
        .any(&read, "/assets/workspace.css", stylesheet)
        .any(&read, "/o/:org", board::show)
        .any(&read, "/o/:org/tickets", board::show)
        .post("/o/:org/tickets/:id/decision", board::decide)
        .any(&read, "/o/:org/settings/integrations", admin::show)
        .post("/o/:org/settings/integrations", admin::change)
        .any(&read, "/api/v1/orgs/:org/bots", api::bots)
        .post("/api/v1/orgs/:org/bots", api::add_bot)
        .patch("/api/v1/orgs/:org/bots/:id", api::set_bot)
        .any(&read, "/api/v1/orgs/:org/members", api::members)
        .post("/api/v1/orgs/:org/members", api::add_member)
        .patch("/api/v1/orgs/:org/members/:id", api::set_member)
        .post("/api/v1/orgs/:org/tickets", api::create_ticket)
        .any(&read, "/api/v1/orgs/:org/tickets/:id", api::ticket)
        .post("/api/v1/orgs/:org/tickets/:id/close", api::close_ticket);
    (Protect, state(organizations), router)
}
