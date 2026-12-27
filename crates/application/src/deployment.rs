//! A platform installation owns one connection, independent of the number of group routes.
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

use crate::{
    Actor, Admin, BotId, Error, Incoming, OrgId, Organization, Platform, next_id,
    operations::{valid_app, valid_key},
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

/// Safe classification of a frame received on an authenticated WeCom connection.
pub enum WecomFrame {
    /// Successful acknowledgement of a pending platform heartbeat.
    Heartbeat,
    /// User message callback before application authorization.
    Message,
    /// Platform event, such as entering a conversation.
    Event,
    /// Unrecognized command or malformed payload.
    Ignored,
}

/// Receive counters for the current deployment. Contains no message data.
#[derive(Clone, Copy, Default)]
pub struct WecomTraffic {
    /// Confirmed application heartbeats.
    pub heartbeats: u64,
    /// User message callbacks.
    pub messages: u64,
    /// Other platform events.
    pub events: u64,
    /// Unrecognized or malformed frames.
    pub ignored: u64,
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
    group_discovery: Option<GroupDiscovery>,
    wecom_traffic: WecomTraffic,
}

struct GroupDiscovery {
    expires: Instant,
    candidates: BTreeSet<(String, String)>,
    seen_callback: bool,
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

    /// WeCom groups and senders to review in the organization settings.
    /// Observation grants no group or member permission.
    pub fn wecom_group_candidates(&self) -> impl Iterator<Item = (&str, &str)> {
        self.active_discovery()
            .into_iter()
            .flat_map(|discovery| &discovery.candidates)
            .map(|(chat, sender)| (chat.as_str(), sender.as_str()))
    }

    /// Whether an administrator has opened a current discovery window.
    #[must_use]
    pub fn wecom_discovery_active(&self) -> bool {
        self.active_discovery().is_some()
    }

    /// Whether a callback arrived during the current discovery window.
    #[must_use]
    pub fn wecom_discovery_has_activity(&self) -> bool {
        self.active_discovery()
            .is_some_and(|discovery| discovery.seen_callback)
    }

    /// Returns the current counters for an organization administrator.
    #[must_use]
    pub fn wecom_traffic(&self) -> WecomTraffic {
        self.wecom_traffic
    }

    fn active_discovery(&self) -> Option<&GroupDiscovery> {
        self.group_discovery
            .as_ref()
            .filter(|discovery| Instant::now() < discovery.expires)
    }
}

impl Organization {
    // A host with no registered workers can still provide its own authenticated
    // transports. Once managed, a tenant only accepts its live installations.
    pub(super) fn connected(&self, platform: Platform, app: &str) -> bool {
        !self.managed_bots
            || self
                .deployments
                .values()
                .any(|d| d.platform == platform && d.app == app && d.state() == LinkState::Online)
    }

    pub(super) fn supports(&self, platform: Platform, app: &str) -> bool {
        !self.managed_bots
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
        self.managed_bots = true;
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
                group_discovery: None,
                wecom_traffic: WecomTraffic::default(),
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

    /// Opens a bounded window for identifying groups and senders from WeCom ticket commands.
    /// Starting discovery again replaces earlier candidates.
    ///
    /// # Errors
    /// Rejects unprovisioned, non-WeCom or offline deployments.
    pub fn start_wecom_group_discovery(&mut self, id: DeploymentId) -> Result<(), Error> {
        let deployment = self.0.deployments.get_mut(&id).ok_or(Error::NotFound)?;
        if deployment.platform != Platform::WeCom || deployment.state() != LinkState::Online {
            return Err(Error::Conflict);
        }
        deployment.group_discovery = Some(GroupDiscovery {
            expires: Instant::now() + Duration::from_secs(3600),
            candidates: BTreeSet::new(),
            seen_callback: false,
        });
        Ok(())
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
        d.group_discovery = None;
        d.wecom_traffic = WecomTraffic::default();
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

    /// Records a classified frame before any group or member filtering.
    ///
    /// # Errors
    /// Rejects foreign, replaced or non-WeCom connections.
    pub fn record_wecom_frame(
        self,
        org: &mut Organization,
        frame: WecomFrame,
    ) -> Result<(), Error> {
        self.check(org)?;
        let deployment = org.deployments.get_mut(&self.id).ok_or(Error::NotFound)?;
        if deployment.platform != Platform::WeCom {
            return Err(Error::Forbidden);
        }
        if matches!(frame, WecomFrame::Message)
            && let Some(discovery) = &mut deployment.group_discovery
            && Instant::now() < discovery.expires
        {
            discovery.seen_callback = true;
        }
        let counter = match frame {
            WecomFrame::Heartbeat => &mut deployment.wecom_traffic.heartbeats,
            WecomFrame::Message => &mut deployment.wecom_traffic.messages,
            WecomFrame::Event => &mut deployment.wecom_traffic.events,
            WecomFrame::Ignored => &mut deployment.wecom_traffic.ignored,
        };
        *counter = counter.saturating_add(1);
        Ok(())
    }

    /// Records group and sender metadata from ordinary ticket commands during
    /// discovery, without taking over normal dispatch or granting permissions.
    ///
    /// # Errors
    /// Rejects mismatched, stale or invalid discovery events.
    pub fn observe_wecom_group(
        self,
        org: &mut Organization,
        input: &Incoming<'_>,
    ) -> Result<(), Error> {
        if input.platform != Platform::WeCom {
            return Ok(());
        }
        let Some(("建单", title)) = input.text.trim().split_once(char::is_whitespace) else {
            return Ok(());
        };
        if title.trim().is_empty() {
            return Ok(());
        }
        self.check(org)?;
        let deployment = org.deployments.get_mut(&self.id).ok_or(Error::NotFound)?;
        if deployment.active_discovery().is_none() {
            return Ok(());
        }
        if deployment.platform != input.platform
            || deployment.app != input.app
            || deployment.state() != LinkState::Online
            || !input.mentioned
            || !valid_key(input.chat)
            || !valid_key(input.sender)
            || !valid_key(input.message)
        {
            return Err(Error::Forbidden);
        }
        let already_bound = org.bots.values().any(|bot| {
            bot.enabled
                && bot.platform == input.platform
                && bot.app == input.app
                && bot.chat == input.chat
                && org.members.values().any(|member| {
                    member.bot == bot.id && member.active && member.sender == input.sender
                })
        });
        if already_bound {
            return Ok(());
        }
        if let Some(discovery) = &mut deployment.group_discovery
            && discovery.candidates.len() < 16
        {
            discovery
                .candidates
                .insert((input.chat.to_owned(), input.sender.to_owned()));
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
    fn group_discovery_is_bounded_and_does_not_authorize_a_sender() -> Result<(), Error> {
        let (mut org, cookie) = Organization::provision(OrgId(1), &[QueueId(7)])?;
        let (mut other, _) = Organization::provision(OrgId(2), &[QueueId(7)])?;
        let id = org.register_deployment(Platform::WeCom, "bot")?;
        assert_eq!(
            org.admin(cookie.expose())?.start_wecom_group_discovery(id),
            Err(Error::Conflict)
        );
        org.admin(cookie.expose())?.set_deployment(id, 0, true)?;
        let run = org.deployment(id)?.run().ok_or(Error::NotFound)?;
        run.report(&mut org, LinkState::Online)?;
        let event = || Incoming {
            platform: Platform::WeCom,
            app: "bot",
            chat: "room",
            sender: "member",
            message: "example",
            mentioned: true,
            text: "建单 测试",
        };
        run.observe_wecom_group(&mut org, &event())?;
        assert_eq!(org.deployment(id)?.wecom_group_candidates().count(), 0);
        org.admin(cookie.expose())?
            .start_wecom_group_discovery(id)?;
        assert_eq!(
            run.observe_wecom_group(&mut other, &event()),
            Err(Error::Forbidden)
        );
        for invalid in [
            Incoming {
                app: "other",
                ..event()
            },
            Incoming {
                mentioned: false,
                ..event()
            },
        ] {
            assert_eq!(
                run.observe_wecom_group(&mut org, &invalid),
                Err(Error::Forbidden)
            );
        }
        run.observe_wecom_group(
            &mut org,
            &Incoming {
                text: "普通聊天",
                ..event()
            },
        )?;
        assert_eq!(org.deployment(id)?.wecom_group_candidates().count(), 0);
        for _ in 0..2 {
            run.observe_wecom_group(&mut org, &event())?;
        }
        assert_eq!(
            org.deployment(id)?
                .wecom_group_candidates()
                .collect::<Vec<_>>(),
            [("room", "member")]
        );
        for number in 0..20 {
            run.observe_wecom_group(
                &mut org,
                &Incoming {
                    chat: &format!("room-{number}"),
                    ..event()
                },
            )?;
        }
        assert_eq!(org.deployment(id)?.wecom_group_candidates().count(), 16);
        assert!(run.routes(&org)?.is_empty());
        assert_eq!(org.receive(event()), Err(Error::Forbidden));
        org.deployments
            .get_mut(&id)
            .and_then(|d| d.group_discovery.as_mut())
            .ok_or(Error::NotFound)?
            .expires = Instant::now();
        assert_eq!(org.deployment(id)?.wecom_group_candidates().count(), 0);
        org.admin(cookie.expose())?.set_deployment(id, 1, false)?;
        assert_eq!(
            run.observe_wecom_group(&mut org, &event()),
            Err(Error::Forbidden)
        );
        assert!(!org.deployment(id)?.wecom_discovery_active());
        Ok(())
    }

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
