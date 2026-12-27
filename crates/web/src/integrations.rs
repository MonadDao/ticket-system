use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use ticket_application::{Error, ModelChange, ModelSettingsStore, OrgId, Organization};
use trillium::{Conn, Handler, Method, state};
use trillium_router::Router;

use crate::{admin, api, board, handoff, http::Protect, openapi, relations};

/// Registry shared by the trusted chat transports and the HTTP router.
/// Separate locks prevent a slow tenant from holding a global lock.
#[derive(Clone)]
pub struct Organizations {
    tenants: Arc<BTreeMap<OrgId, Tenant>>,
    origin: Arc<str>,
    model_store: Option<PersistentModels>,
    trial_handoff: bool,
}

#[derive(Clone)]
struct PersistentModels {
    store: Arc<dyn ModelSettingsStore>,
    runtime: tokio::runtime::Handle,
}

struct Tenant {
    organization: Mutex<Organization>,
    model_writes: tokio::sync::Mutex<()>,
}

impl Organizations {
    /// Browser origin configured by the trusted host.
    pub fn origin(&self) -> &str {
        &self.origin
    }

    /// Returns the names of the provisioned organizations to the trusted platform host.
    ///
    /// # Errors
    /// Fails closed if an organization cannot be read.
    pub fn platform_directory(&self) -> Result<Vec<(OrgId, String)>, Error> {
        self.tenants
            .keys()
            .map(|&id| self.with_org(id, |org| Ok((id, org.display_name()))))
            .collect()
    }

    /// Returns the tenant lock for a trusted background worker. The worker
    /// checks its pinned organization and releases the lock before network I/O.
    ///
    /// # Errors
    /// Rejects unknown tenants.
    pub fn tenant(&self, id: OrgId) -> Result<&Mutex<Organization>, Error> {
        Ok(&self
            .tenants
            .get(&id)
            .ok_or(Error::Unauthorized)?
            .organization)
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
            let id = org.id();
            let tenant = Tenant {
                organization: Mutex::new(org),
                model_writes: tokio::sync::Mutex::new(()),
            };
            if tenants.insert(id, tenant).is_some() {
                return Err(Error::Conflict);
            }
        }
        Ok(Self {
            tenants: Arc::new(tenants),
            origin: Arc::from(origin),
            model_store: None,
            trial_handoff: false,
        })
    }

    /// Enables the organization session handoff page for a local trial.
    ///
    /// # Errors
    /// Rejects non-loopback browser origins.
    pub fn with_trial_handoff(mut self) -> Result<Self, Error> {
        let origin = self.origin();
        let local = ["https://localhost", "https://127.0.0.1"]
            .iter()
            .any(|&host| {
                origin == host
                    || origin
                        .strip_prefix(host)
                        .and_then(|suffix| suffix.strip_prefix(':'))
                        .and_then(|port| port.parse::<u16>().ok())
                        .is_some_and(|port| port != 0)
            });
        if !local {
            return Err(Error::Forbidden);
        }
        self.trial_handoff = true;
        Ok(self)
    }

    /// Configures model persistence and the host runtime that drives its writes.
    #[must_use]
    pub fn with_model_store(
        mut self,
        store: Arc<dyn ModelSettingsStore>,
        runtime: tokio::runtime::Handle,
    ) -> Self {
        self.model_store = Some(PersistentModels { store, runtime });
        self
    }

    pub(crate) fn persistent_models(&self) -> bool {
        self.model_store.is_some()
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
        Organization::transact(self.tenant(id)?, action)
    }

    pub(crate) async fn change_model(
        &self,
        id: OrgId,
        cookie: &str,
        csrf: &str,
        change: ModelChange,
    ) -> Result<(), Error> {
        let authorize = |org: &mut Organization| -> Result<(), Error> {
            if org.admin(cookie)?.csrf() != csrf {
                return Err(Error::Forbidden);
            }
            Ok(())
        };
        self.with_org(id, authorize)?;
        let Some(PersistentModels { store, runtime }) = self.model_store.clone() else {
            return match change {
                ModelChange::Select(model) => self.with_org(id, |org| {
                    authorize(org)?;
                    org.admin(cookie)?.set_issue_model(model)
                }),
                ModelChange::ReplaceDeepSeekKey(_) => Err(Error::Forbidden),
            };
        };
        let state = self.clone();
        let cookie = cookie.to_owned();
        let csrf = csrf.to_owned();
        // Finish the write even if the browser disconnects after it has been submitted.
        runtime
            .spawn(async move {
                let tenant = state.tenants.get(&id).ok_or(Error::Unauthorized)?;
                let _write = tenant.model_writes.lock().await;
                let update = state.with_org(id, |org| {
                    let mut admin = org.admin(&cookie)?;
                    if admin.csrf() != csrf {
                        return Err(Error::Forbidden);
                    }
                    admin.prepare_model_update(change)
                })?;
                store.save(&update).await?;
                state.with_org(id, |org| org.apply_model_update(update))
            })
            .await
            .map_err(|_| Error::Unavailable)?
    }
}

async fn stylesheet(conn: Conn) -> Conn {
    conn.with_response_header("content-type", "text/css; charset=utf-8")
        .ok(crate::page::CSS)
}

/// Adds the workspace and bearer API to the host's router, with the same request
/// path and response policy applied to every route.
pub fn workspace(organizations: Organizations, router: Router) -> impl Handler {
    let read = [Method::Get, Method::Head];
    let mut router = router
        .without_options_handling()
        .with_method_not_allowed()
        .any(&read, crate::page::CSS_PATH.as_str(), stylesheet)
        // Previously rendered pages can still fetch the unversioned path.
        .any(&read, "/assets/workspace.css", stylesheet)
        .any(&read, "/o/:org", board::show)
        .any(&read, "/o/:org/tickets", board::show)
        .post("/o/:org/tickets/:id/decision", board::decide)
        .post("/o/:org/tickets/:id/relations", relations::change_relation)
        .any(&read, "/o/:org/settings/integrations", admin::show)
        .post("/o/:org/settings/integrations", admin::change)
        .any(
            &read,
            "/o/:org/settings/integrations/api",
            openapi::reference,
        )
        .any(
            &read,
            "/o/:org/settings/integrations/api/openapi.json",
            openapi::specification,
        );
    if organizations.trial_handoff {
        router = router
            .any(&read, "/o/:org/sign-in", handoff::show)
            .post("/o/:org/sign-in", handoff::claim);
    }
    (Protect, state(organizations), api::routes(router))
}
