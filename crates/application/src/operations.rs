use ticket_domain::{Status, TicketState, TicketVersion};

use crate::{
    Access, Actor, BotId, Delivery, Error, MemberId, Organization, Platform, ProjectId, QueueId,
    Scope, TicketId, next_id,
};

/// Non-secret routing information. The credential store is keyed by organization,
/// platform and application, never by a user-supplied URL.
pub struct Bot {
    /// Immutable installation identifier.
    pub id: BotId,
    /// Owning queue.
    pub queue: QueueId,
    /// Messaging service.
    pub platform: Platform,
    /// Application identity within the organization's credential store.
    pub app: String,
    /// Allowed conversation identifier.
    pub chat: String,
    /// Suspended routes accept neither messages nor deliveries.
    pub enabled: bool,
}

/// Ordinary chat membership. This record cannot grant an administrator role.
pub struct Member {
    /// Local identity.
    pub id: MemberId,
    /// Installation that established the sender namespace.
    pub bot: BotId,
    /// Exact stable platform identifier, never a display name.
    pub sender: String,
    /// Whether this member may use the bot.
    pub active: bool,
}

pub(super) struct Ticket {
    pub queue: QueueId,
    pub requester: Actor,
    pub title: String,
    pub state: TicketState,
    pub project: Option<ProjectId>,
    pub reviewer: Option<MemberId>,
    pub completed_by: Option<MemberId>,
    pub repository: Option<String>,
    pub github_repo: Option<u64>,
    pub issue: Option<u64>,
    pub sync: crate::issues::Sync,
}

/// Result of an authorized ticket query.
#[derive(Clone, Copy)]
pub struct TicketView<'a> {
    /// Absent only for the original non-project queue workflow.
    pub project: Option<ProjectId>,
    /// Issue number in the repository used at approval.
    pub issue: Option<u64>,
    /// Local ticket number.
    pub id: TicketId,
    /// Plain text. Never render as HTML.
    pub title: &'a str,
    /// Stable status name.
    pub status: &'static str,
    /// Expected revision for a close command.
    pub version: i64,
}

impl Ticket {
    pub(super) fn view(&self, id: TicketId) -> TicketView<'_> {
        let status = match self.state.status() {
            Status::Open => "open",
            Status::PendingReview => "pending_review",
            Status::Rejected => "rejected",
            Status::AwaitingIssue => "awaiting_issue",
            Status::InProgress => "in_progress",
            Status::Closed => "closed",
        };
        TicketView {
            project: self.project,
            issue: self.issue,
            id,
            title: &self.title,
            status,
            version: self.state.version().get(),
        }
    }
}

pub(super) fn valid_key(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && !value.contains(['?', '#', ':', '&', '<', '>'])
        && !value.chars().any(|c| c.is_control() || c.is_whitespace())
}

pub(super) fn valid_request_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 128
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
}

pub(super) fn valid_title(title: &str) -> bool {
    !title.is_empty() && title.chars().count() <= 160 && !title.chars().any(char::is_control)
}

pub(super) fn valid_app(platform: Platform, app: &str) -> bool {
    if !valid_key(app) {
        return false;
    }
    match platform {
        Platform::WeCom => !app.contains('/'),
        Platform::Feishu | Platform::DingTalk => app
            .split_once('/')
            .is_some_and(|(tenant, id)| !tenant.is_empty() && !id.is_empty() && !id.contains('/')),
    }
}

impl Access<'_> {
    /// Returns only routes visible in this queue.
    ///
    /// # Errors
    /// Requires `bots:read`.
    pub fn bots(&self) -> Result<Vec<&Bot>, Error> {
        self.require(Scope::BotsRead)?;
        Ok(self
            .org
            .bots
            .values()
            .filter(|b| b.queue == self.queue)
            .collect())
    }

    /// Adds a route. Changing a destination requires a new route and fresh member bindings.
    ///
    /// # Errors
    /// Requires `bots:write`, valid identifiers and an unclaimed destination.
    pub fn add_bot(&mut self, platform: Platform, app: &str, chat: &str) -> Result<BotId, Error> {
        self.require(Scope::BotsWrite)?;
        if !valid_app(platform, app) || !valid_key(chat) {
            return Err(Error::Invalid);
        }
        if !self.org.supports(platform, app) {
            return Err(Error::NotFound);
        }
        if self
            .org
            .bots
            .values()
            .any(|b| b.platform == platform && b.app == app && b.chat == chat)
        {
            return Err(Error::Conflict);
        }
        let id = BotId(next_id(self.org.bots.len())?);
        self.org.bots.insert(
            id,
            Bot {
                id,
                queue: self.queue,
                platform,
                app: app.to_owned(),
                chat: chat.to_owned(),
                enabled: true,
            },
        );
        self.org.record(self.actor, "bot.add", id.0);
        Ok(id)
    }

    /// Enables or suspends a route. Suspension cancels outstanding pushes.
    ///
    /// # Errors
    /// Requires `bots:write` and a route in this queue.
    pub fn set_bot(&mut self, id: BotId, enabled: bool) -> Result<(), Error> {
        self.require(Scope::BotsWrite)?;
        let bot = self
            .org
            .bots
            .get_mut(&id)
            .filter(|b| b.queue == self.queue)
            .ok_or(Error::NotFound)?;
        if bot.enabled != enabled {
            bot.enabled = enabled;
            if !enabled {
                self.org
                    .member_sessions
                    .retain(|member, _| self.org.members.get(member).is_some_and(|m| m.bot != id));
                self.org.pending.retain(|_, delivery| delivery.bot != id);
                self.org.notices.retain(|_, n| n.bot != id);
            }
            let action = if enabled { "bot.enable" } else { "bot.disable" };
            self.org.record(self.actor, action, id.0);
        }
        Ok(())
    }

    fn in_queue(&self, id: BotId) -> bool {
        self.org
            .bots
            .get(&id)
            .is_some_and(|b| b.queue == self.queue)
    }

    /// Lists ordinary chat members for this queue only.
    ///
    /// # Errors
    /// Requires `members:read`.
    pub fn members(&self) -> Result<Vec<&Member>, Error> {
        self.require(Scope::MembersRead)?;
        Ok(self
            .org
            .members
            .values()
            .filter(|m| self.in_queue(m.bot))
            .collect())
    }

    /// Enrolls an ordinary member bound to an immutable platform sender.
    ///
    /// # Errors
    /// Requires `members:write`, a visible bot and a unique, valid sender.
    pub fn add_member(&mut self, bot: BotId, sender: &str) -> Result<MemberId, Error> {
        self.require(Scope::MembersWrite)?;
        if !self.in_queue(bot) {
            return Err(Error::NotFound);
        }
        if !valid_key(sender) {
            return Err(Error::Invalid);
        }
        if self
            .org
            .members
            .values()
            .any(|m| m.bot == bot && m.sender == sender)
        {
            return Err(Error::Conflict);
        }
        let id = MemberId(next_id(self.org.members.len())?);
        self.org.members.insert(
            id,
            Member {
                id,
                bot,
                sender: sender.to_owned(),
                active: true,
            },
        );
        self.org.record(self.actor, "member.add", id.0);
        Ok(id)
    }

    /// Suspends or restores a chat member. Never modifies administrator roles.
    ///
    /// # Errors
    /// Requires `members:write` and a visible member.
    pub fn set_member(&mut self, id: MemberId, active: bool) -> Result<(), Error> {
        self.require(Scope::MembersWrite)?;
        let member = self.org.members.get(&id).ok_or(Error::NotFound)?;
        if !self.in_queue(member.bot) {
            return Err(Error::NotFound);
        }
        if member.active != active {
            self.org.members.get_mut(&id).ok_or(Error::NotFound)?.active = active;
            if !active {
                self.org.member_sessions.remove(&id);
                self.org.pending.retain(|_, delivery| delivery.member != id);
                self.org.notices.retain(|(_, member), _| *member != id);
            }
            let action = if active {
                "member.enable"
            } else {
                "member.disable"
            };
            self.org.record(self.actor, action, id.0);
        }
        Ok(())
    }

    /// Opens a ticket in this queue.
    ///
    /// # Errors
    /// Requires `tickets:create` and a valid title.
    pub fn create_ticket(&mut self, title: &str) -> Result<TicketId, Error> {
        self.require(Scope::TicketsCreate)?;
        self.org
            .open_ticket(self.actor, self.queue, self.project(), title)
    }

    /// Replays the original create result for a token-scoped request key.
    /// The ticket title is immutable in this implementation.
    ///
    /// # Errors
    /// Requires a current create grant and a 1–128 byte opaque request key.
    /// Reuse with a different title is a conflict.
    pub fn create_ticket_once(&mut self, key: &str, title: &str) -> Result<TicketId, Error> {
        self.require(Scope::TicketsCreate)?;
        let Actor::Token(token) = self.actor else {
            return Err(Error::Forbidden);
        };
        if !valid_request_key(key) {
            return Err(Error::Invalid);
        }
        let request = (token, key.to_owned());
        if let Some(&id) = self.org.api_receipts.get(&request) {
            let ticket = self.org.tickets.get(&id).ok_or(Error::Unavailable)?;
            return if ticket.queue == self.queue
                && ticket.project == self.project()
                && ticket.title == title.trim()
            {
                Ok(id)
            } else {
                Err(Error::Conflict)
            };
        }
        let id = self
            .org
            .open_ticket(self.actor, self.queue, self.project(), title)?;
        self.org.api_receipts.insert(request, id);
        Ok(id)
    }

    /// Reads a ticket in this queue.
    ///
    /// # Errors
    /// Requires `tickets:read`. Invisible records are reported as absent.
    pub fn ticket(&self, id: TicketId) -> Result<TicketView<'_>, Error> {
        self.require(Scope::TicketsRead)?;
        let ticket = self
            .org
            .tickets
            .get(&id)
            .filter(|t| t.queue == self.queue && t.project == self.project())
            .ok_or(Error::NotFound)?;
        Ok(ticket.view(id))
    }

    /// Closes once, recording the audit event and scheduling a status-only push
    /// to the original chat if both the binding and the member remain active.
    ///
    /// # Errors
    /// Requires `tickets:close`, a visible open ticket and its current version.
    pub fn close_ticket(&mut self, id: TicketId, version: i64) -> Result<(), Error> {
        self.require(Scope::TicketsClose)?;
        let expected = TicketVersion::try_from(version).map_err(|_| Error::Invalid)?;
        let ticket = self
            .org
            .tickets
            .get_mut(&id)
            .filter(|t| t.queue == self.queue && t.project.is_none())
            .ok_or(Error::NotFound)?;
        ticket.state.close(expected).map_err(|_| Error::Conflict)?;
        self.org.queue_status(id);
        self.org.record(self.actor, "ticket.close", id.0);
        Ok(())
    }
}

impl Organization {
    pub(super) fn queue_status(&mut self, id: TicketId) {
        if let Some(ticket) = self.tickets.get(&id)
            && let Actor::Member(member) = ticket.requester
            && self.can_read(id, member, ticket.queue)
            && let Some(m) = self.members.get(&member).filter(|m| m.active)
            && let Some(bot) = self.bots.get(&m.bot).filter(|b| b.enabled)
        {
            self.pending.insert(
                id,
                Delivery {
                    org: self.id,
                    bot: bot.id,
                    member,
                    ticket: id,
                    version: ticket.state.version().get(),
                },
            );
        }
    }

    pub(super) fn open_ticket(
        &mut self,
        actor: Actor,
        queue: QueueId,
        project: Option<ProjectId>,
        title: &str,
    ) -> Result<TicketId, Error> {
        if let Some(id) = project {
            if self.projects.get(&id).is_none_or(|p| p.queue != queue) {
                return Err(Error::NotFound);
            }
        } else if self.projects.values().any(|p| p.queue == queue) {
            return Err(Error::Forbidden);
        }
        let title = title.trim();
        if !valid_title(title) {
            return Err(Error::Invalid);
        }
        let id = TicketId(next_id(self.tickets.len())?);
        self.tickets.insert(
            id,
            Ticket {
                queue,
                requester: actor,
                title: title.to_owned(),
                state: if project.is_some() {
                    TicketState::submit()
                } else {
                    TicketState::open()
                },
                project,
                reviewer: None,
                completed_by: None,
                repository: None,
                github_repo: None,
                issue: None,
                sync: crate::issues::Sync::Pending,
            },
        );
        self.record_in(actor, "ticket.create", id.0, project);
        Ok(id)
    }
}
