use crate::{
    Actor, BotId, Error, MemberAction, MemberId, Organization, ProjectId, ProjectRole, TicketId,
    operations::valid_key,
};
use ticket_domain::Status;

/// Supported interactive bot transports.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    /// WeCom intelligent bot.
    WeCom,
    /// Feishu application bot.
    Feishu,
    /// DingTalk enterprise bot.
    DingTalk,
}

impl Platform {
    /// Stable configuration value.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::WeCom => "wecom",
            Self::Feishu => "feishu",
            Self::DingTalk => "dingtalk",
        }
    }
}

impl TryFrom<&str> for Platform {
    type Error = Error;
    fn try_from(value: &str) -> Result<Self, Error> {
        match value {
            "wecom" => Ok(Self::WeCom),
            "feishu" => Ok(Self::Feishu),
            "dingtalk" => Ok(Self::DingTalk),
            _ => Err(Error::Invalid),
        }
    }
}

/// Input from a trusted platform connection. This is not an HTTP extractor.
/// The host selects the organization from the authenticated installation.
/// Validate the platform tenant, reject bot senders and strip only the
/// structured mention targeting this bot before calling the application.
pub struct Incoming<'a> {
    /// Connected messaging platform.
    pub platform: Platform,
    /// Identity of the authenticated application.
    pub app: &'a str,
    /// Conversation from the platform envelope.
    pub chat: &'a str,
    /// Stable platform sender ID.
    pub sender: &'a str,
    /// Stable message ID across retries.
    pub message: &'a str,
    /// True only for a structured mention of the connected bot.
    pub mentioned: bool,
    /// Remaining plain text, never interpreted as markup.
    pub text: &'a str,
}

/// Safe chat response. No title, author, membership or credential data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Reply {
    /// Local ticket number.
    pub ticket: TicketId,
    /// Stable current status, including on a duplicate creation event.
    pub status: Status,
}

impl std::fmt::Display for Reply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let label = match self.status {
            Status::Open => "待处理",
            Status::PendingReview => "待审查",
            Status::Rejected => "已驳回",
            Status::AwaitingIssue => "待关联 GitHub Issue",
            Status::InProgress => "执行中",
            Status::Closed => "已关闭",
        };
        write!(f, "工单 #{} · {label}", self.ticket.0)
    }
}

/// One pending status change. A worker acknowledges it only after successful delivery.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Delivery {
    /// Owning tenant. Local ticket and bot numbers may collide across tenants.
    pub(super) org: crate::OrgId,
    /// Immutable source conversation route.
    pub bot: BotId,
    /// Original requester.
    pub member: MemberId,
    /// Local ticket number.
    pub ticket: TicketId,
    /// Event revision for deduplication.
    pub version: i64,
}

impl Organization {
    /// Processes a verified group mention. No HTTP endpoint accepts these fields.
    ///
    /// # Errors
    /// Unbound identities, disabled routes and non-mentions are denied before
    /// looking up a receipt. Replays also require current project access.
    pub fn receive(&mut self, input: Incoming<'_>) -> Result<Reply, Error> {
        if !input.mentioned
            || !valid_key(input.message)
            || !self.connected(input.platform, input.app)
        {
            return Err(Error::Forbidden);
        }
        let bot = self
            .bots
            .values()
            .find(|b| {
                b.enabled
                    && b.platform == input.platform
                    && b.app == input.app
                    && b.chat == input.chat
            })
            .ok_or(Error::Forbidden)?;
        let member = self
            .members
            .values()
            .find(|m| m.active && m.bot == bot.id && m.sender == input.sender)
            .ok_or(Error::Forbidden)?
            .id;
        let key = (bot.id, input.message.to_owned());
        let queue = bot.queue;
        let id = if let Some(&(original, id)) = self.receipts.get(&key) {
            if original != member {
                return Err(Error::Forbidden);
            }
            if !self.can_read(id, member, queue) {
                return Err(Error::NotFound);
            }
            id
        } else {
            let (verb, argument) = input
                .text
                .trim()
                .split_once(char::is_whitespace)
                .ok_or(Error::Invalid)?;
            let argument = argument.trim();
            let id = if verb == "建单" {
                let (project, title) = if self.projects.values().any(|p| p.queue == queue) {
                    let (prefix, title) = argument
                        .split_once(char::is_whitespace)
                        .ok_or(Error::Invalid)?;
                    let id = ProjectId(
                        prefix
                            .strip_prefix('P')
                            .ok_or(Error::Invalid)?
                            .parse()
                            .map_err(|_| Error::Invalid)?,
                    );
                    let project = self
                        .projects
                        .get(&id)
                        .filter(|p| p.queue == queue)
                        .ok_or(Error::NotFound)?;
                    if !project.grants(member, ProjectRole::Requester) {
                        return Err(Error::Forbidden);
                    }
                    (Some(id), title)
                } else {
                    (None, argument)
                };
                self.open_ticket(Actor::Member(member), queue, project, title)?
            } else {
                let number = argument.strip_prefix('#').unwrap_or(argument);
                let id = TicketId(number.parse().map_err(|_| Error::Invalid)?);
                match verb {
                    "查进度" if self.can_read(id, member, queue) => {}
                    "查进度" => return Err(Error::NotFound),
                    "通过" => self.project_command(member, queue, id, MemberAction::Approve)?,
                    "驳回" => self.project_command(member, queue, id, MemberAction::Reject)?,
                    "完成" => self.project_command(member, queue, id, MemberAction::Finish)?,
                    _ => return Err(Error::Invalid),
                }
                id
            };
            self.receipts.insert(key, (member, id));
            id
        };
        let ticket = self.tickets.get(&id).ok_or(Error::NotFound)?;
        Ok(Reply {
            ticket: id,
            status: ticket.state.status(),
        })
    }

    /// Retrieves a pending change and its original destination for the trusted host.
    /// Recheck authorization for each attempt, release locks before network I/O.
    #[must_use]
    pub fn pending(&self, bot: BotId) -> Option<(Delivery, &crate::Bot, Reply)> {
        let route = self
            .bots
            .get(&bot)
            .filter(|b| b.enabled && self.connected(b.platform, &b.app))?;
        let event = self.pending.values().find(|event| {
            event.bot == bot
                && self.can_read(event.ticket, event.member, route.queue)
                && self
                    .members
                    .get(&event.member)
                    .is_some_and(|m| m.active && m.bot == bot)
        })?;
        let ticket = self.tickets.get(&event.ticket)?;
        Some((
            *event,
            route,
            Reply {
                ticket: event.ticket,
                status: ticket.state.status(),
            },
        ))
    }

    /// Removes only the exact event acknowledged by the transport.
    pub fn acknowledge(&mut self, event: Delivery) {
        if self.pending.get(&event.ticket) == Some(&event) {
            self.pending.remove(&event.ticket);
        }
    }

    /// Removes a definitively rejected status delivery and records the failure.
    /// A receipt for an older status has no effect.
    pub fn reject_delivery(&mut self, event: Delivery) {
        if self.pending.get(&event.ticket) == Some(&event) {
            self.acknowledge(event);
            self.record(Actor::BotWorker, "delivery.rejected", event.ticket.0);
        }
    }
}
