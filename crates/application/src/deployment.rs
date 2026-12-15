//! A platform installation owns one connection, independent of the number of group routes.
use std::time::{Duration, Instant};

use crate::{
    Actor, Admin, BotId, Error, OrgId, Organization, Platform, next_id, operations::valid_app,
};

/// Local identifier for a provisioned bot application. Not a group route.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct DeploymentId(pub u64);

/// Last observed state of the platform connection. Contains no provider messages.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LinkState {
    /// No connection requested.
    Stopped,
    /// An administrator requested a connection.
    Queued,
    /// The worker is negotiating with the platform.
    Connecting,
    /// The platform authenticated the connection.
    Online,
    /// A network or provider failure triggered backoff.
    Retrying,
    /// The worker has not refreshed its status.
    Stale,
}

/// Non-secret metadata registered by the trusted host, never by a browser or API token.
pub struct Deployment {
    id: DeploymentId,
    org: OrgId,
    platform: Platform,
    app: String,
    revision: u64,
    state: LinkState,
    updated: Instant,
}

impl Deployment {
    /// Identifier within this organization.
    #[must_use]
    pub fn id(&self) -> DeploymentId {
        self.id
    }

    /// Platform of the credential held by the worker.
    #[must_use]
    pub fn platform(&self) -> Platform {
        self.platform
    }

    /// Exact application identity shared with the group's route.
    #[must_use]
    pub fn app(&self) -> &str {
        &self.app
    }

    /// Compare-and-set revision for administrative changes.
    #[must_use]
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Stale workers cannot continue to advertise an online connection.
    #[must_use]
    pub fn state(&self) -> LinkState {
        if self.state != LinkState::Stopped && self.updated.elapsed() > Duration::from_secs(150) {
            return LinkState::Stale;
        }
        self.state
    }

    /// A new generation invalidates any outstanding worker or response.
    #[must_use]
    pub fn run(&self) -> Option<DeploymentRun> {
        (self.state != LinkState::Stopped).then_some(DeploymentRun {
            org: self.org,
            id: self.id,
            revision: self.revision,
        })
    }
}

impl Organization {
    // A host with no registered workers can still provide its own authenticated
    // transports. Once managed, a tenant only accepts its live installations.
    pub(super) fn connected(&self, platform: Platform, app: &str) -> bool {
        self.deployments.is_empty()
            || self
                .deployments
                .values()
                .any(|d| d.platform == platform && d.app == app && d.state() == LinkState::Online)
    }

    pub(super) fn supports(&self, platform: Platform, app: &str) -> bool {
        self.deployments.is_empty()
            || self
                .deployments
                .values()
                .any(|d| d.platform == platform && d.app == app)
    }

    /// Register a non-secret identity after the host binds this organization's
    /// platform credential. Registration by itself never opens a connection.
    ///
    /// # Errors
    /// Rejects malformed or duplicate applications.
    pub fn register_deployment(
        &mut self,
        platform: Platform,
        app: &str,
    ) -> Result<DeploymentId, Error> {
        if !valid_app(platform, app) {
            return Err(Error::Invalid);
        }
        if self
            .deployments
            .values()
            .any(|d| d.platform == platform && d.app == app)
        {
            return Err(Error::Conflict);
        }
        let id = DeploymentId(next_id(self.deployments.len())?);
        self.deployments.insert(
            id,
            Deployment {
                id,
                org: self.id,
                platform,
                app: app.to_owned(),
                revision: 0,
                state: LinkState::Stopped,
                updated: Instant::now(),
            },
        );
        Ok(id)
    }

    /// Look up the host's specific registered installation.
    ///
    /// # Errors
    /// Returns not found for an unprovisioned installation.
    pub fn deployment(&self, id: DeploymentId) -> Result<&Deployment, Error> {
        self.deployments.get(&id).ok_or(Error::NotFound)
    }
}

impl Admin<'_> {
    /// Only this organization's explicitly provisioned applications.
    pub fn deployments(&self) -> impl Iterator<Item = &Deployment> {
        self.0.deployments.values()
    }

    /// Request a connection or revoke the current one, without altering group grants.
    ///
    /// ```
    /// use ticket_application::{OrgId, Organization, Platform, QueueId, LinkState};
    /// let (mut org, cookie) = Organization::provision(OrgId(1), &[QueueId(7)])?;
    /// let app = org.register_deployment(Platform::WeCom, "bot")?;
    /// org.admin(cookie.expose())?.set_deployment(app, 0, true)?;
    /// assert_eq!(org.deployment(app)?.state(), LinkState::Queued);
    /// # Ok::<(), ticket_application::Error>(())
    /// ```
    ///
    /// ```compile_fail,E0599
    /// use ticket_application::{Access, DeploymentId};
    /// fn deploy_with_management_token(access: &mut Access<'_>) {
    ///     let _result = access.set_deployment(DeploymentId(1), 0, true);
    /// }
    /// ```
    ///
    /// # Errors
    /// Rejects unprovisioned apps, stale forms and revision exhaustion.
    pub fn set_deployment(
        &mut self,
        id: DeploymentId,
        revision: u64,
        enabled: bool,
    ) -> Result<(), Error> {
        let d = self.0.deployments.get_mut(&id).ok_or(Error::NotFound)?;
        if d.revision != revision {
            return Err(Error::Conflict);
        }
        if d.run().is_some() == enabled {
            return Ok(());
        }
        d.revision = revision.checked_add(1).ok_or(Error::Unavailable)?;
        d.state = if enabled {
            LinkState::Queued
        } else {
            LinkState::Stopped
        };
        d.updated = Instant::now();
        let action = if enabled {
            "deployment.start"
        } else {
            "deployment.stop"
        };
        self.0.record(Actor::Admin, action, id.0);
        Ok(())
    }
}

/// A requested connection generation. A stopped or replaced generation can
/// neither update status nor select destinations.
///
/// ```compile_fail,E0451
/// use ticket_application::{DeploymentId, DeploymentRun, OrgId};
/// let forged = DeploymentRun { org: OrgId(1), id: DeploymentId(1), revision: 1 };
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DeploymentRun {
    org: OrgId,
    id: DeploymentId,
    revision: u64,
}

impl DeploymentRun {
    /// Check before dispatch, state changes and acknowledgements.
    ///
    /// # Errors
    /// Fails closed on foreign or stale workers.
    pub fn check(self, org: &Organization) -> Result<(), Error> {
        if org.id != self.org || org.deployment(self.id)?.run() != Some(self) {
            return Err(Error::Forbidden);
        }
        Ok(())
    }

    /// Enabled routes of this exact application. Re-evaluated before sending.
    ///
    /// # Errors
    /// Rejects stale or foreign generations.
    pub fn routes(self, org: &Organization) -> Result<Vec<BotId>, Error> {
        self.check(org)?;
        let d = org.deployment(self.id)?;
        Ok(org
            .bots
            .values()
            .filter(|b| b.enabled && b.platform == d.platform && b.app == d.app)
            .map(|b| b.id)
            .collect())
    }

    /// Report a live worker transition. Only administrators change desired state.
    ///
    /// # Errors
    /// Rejects an expired generation or values reserved for the control plane.
    pub fn report(self, org: &mut Organization, state: LinkState) -> Result<(), Error> {
        self.check(org)?;
        match state {
            LinkState::Stopped | LinkState::Queued | LinkState::Stale => {
                return Err(Error::Invalid);
            }
            LinkState::Connecting | LinkState::Online | LinkState::Retrying => {}
        }
        let d = org.deployments.get_mut(&self.id).ok_or(Error::NotFound)?;
        d.state = state;
        d.updated = Instant::now();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::QueueId;

    #[test]
    fn an_offline_worker_cannot_claim_to_still_be_online() -> Result<(), Error> {
        let (mut org, cookie) = Organization::provision(OrgId(1), &[QueueId(7)])?;
        let id = org.register_deployment(Platform::WeCom, "a")?;
        org.admin(cookie.expose())?.set_deployment(id, 0, true)?;
        let run = org.deployment(id)?.run().ok_or(Error::NotFound)?;
        run.report(&mut org, LinkState::Online)?;
        org.deployments.get_mut(&id).ok_or(Error::NotFound)?.updated =
            Instant::now() - Duration::from_secs(151);
        assert_eq!(org.deployment(id)?.state(), LinkState::Stale);
        assert_eq!(
            run.report(&mut org, LinkState::Stopped),
            Err(Error::Invalid)
        );
        org.admin(cookie.expose())?.set_deployment(id, 1, false)?;
        assert_eq!(run.check(&org), Err(Error::Forbidden));
        Ok(())
    }
}
