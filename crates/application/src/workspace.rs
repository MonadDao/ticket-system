//! Versioned tenant data, deliberately excluding sessions and provider credentials.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{
    Actor, Bot, BotId, Delivery, Error, Member, MemberId, Notice, NoticeKind, OrgId, Organization,
    Platform, Project, ProjectId, ProjectRole, QueueId, Status, TicketId, TokenId,
    access::StoredToken,
    next_id,
    operations::{valid_app, valid_key, valid_request_key},
    projects::repository_name,
    relations::Relations,
};

mod ticket;
use ticket::TicketRow;

const VERSION: u32 = 1;

/// Sensitive storage payload for one tenant. Never log or expose it over HTTP.
#[derive(Eq, PartialEq)]
pub struct WorkspaceData {
    /// Versioned organization metadata and delivery state as JSON.
    pub context: String,
    /// Ordered JSON array of tickets with numeric organization-local IDs.
    pub tickets: String,
    /// Unique undirected edges in ascending order, smaller endpoint first.
    pub relations: Vec<(u64, u64)>,
}

// Keep the durable shape explicit. In particular, neither a live organization nor
// an authenticated browser or transport capability implements Deserialize.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Context<'a> {
    version: u32,
    org_id: OrgId,
    queues: Vec<QueueId>,
    managed_bots: bool,
    bots: Vec<BotRow<'a>>,
    members: Vec<MemberRow<'a>>,
    projects: Vec<ProjectRow<'a>>,
    tokens: Vec<StoredToken>,
    relation_revisions: Vec<(TicketId, u64)>,
    receipts: Vec<(BotId, Cow<'a, str>, MemberId, TicketId)>,
    api_receipts: Vec<(TokenId, Cow<'a, str>, TicketId)>,
    pending: Vec<(TicketId, BotId, MemberId, i64)>,
    notices: Vec<(TicketId, BotId, MemberId, NoticeKind, usize)>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct BotRow<'a> {
    id: BotId,
    queue: QueueId,
    platform: Platform,
    app: Cow<'a, str>,
    chat: Cow<'a, str>,
    enabled: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct MemberRow<'a> {
    id: MemberId,
    bot: BotId,
    sender: Cow<'a, str>,
    active: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ProjectRow<'a> {
    id: ProjectId,
    queue: QueueId,
    name: Cow<'a, str>,
    #[serde(deserialize_with = "Option::deserialize")]
    repository: Option<Cow<'a, str>>,
    #[serde(deserialize_with = "Option::deserialize")]
    github_repo: Option<u64>,
    routing_revision: usize,
    roles: Cow<'a, BTreeMap<MemberId, BTreeSet<ProjectRole>>>,
}

impl Organization {
    /// Capture the durable state for a single atomic storage transaction.
    /// Browser sessions, active connections, GitHub grants and model keys stay local.
    ///
    /// # Errors
    /// Rejects inconsistent tickets or data that cannot be represented in JSON.
    pub fn workspace_data(&self) -> Result<WorkspaceData, Error> {
        let context = Context {
            version: VERSION,
            org_id: self.id,
            queues: self.queues.iter().copied().collect(),
            managed_bots: self.managed_bots,
            bots: self
                .bots
                .values()
                .map(|b| BotRow {
                    id: b.id,
                    queue: b.queue,
                    platform: b.platform,
                    app: Cow::Borrowed(&b.app),
                    chat: Cow::Borrowed(&b.chat),
                    enabled: b.enabled,
                })
                .collect(),
            members: self
                .members
                .values()
                .map(|m| MemberRow {
                    id: m.id,
                    bot: m.bot,
                    sender: Cow::Borrowed(&m.sender),
                    active: m.active,
                })
                .collect(),
            projects: self
                .projects
                .values()
                .map(|p| ProjectRow {
                    id: p.id,
                    queue: p.queue,
                    name: Cow::Borrowed(&p.name),
                    repository: p.repository.as_deref().map(Cow::Borrowed),
                    github_repo: p.github_repo,
                    routing_revision: p.routing_revision,
                    roles: Cow::Borrowed(&p.roles),
                })
                .collect(),
            tokens: self
                .tokens
                .values()
                .map(crate::access::Token::stored)
                .collect(),
            relation_revisions: self
                .relations
                .iter()
                .map(|(&id, links)| (id, links.revision))
                .collect(),
            receipts: self
                .receipts
                .iter()
                .map(|((bot, key), &(member, id))| (*bot, Cow::Borrowed(key.as_str()), member, id))
                .collect(),
            api_receipts: self
                .api_receipts
                .iter()
                .map(|((token, key), &id)| (*token, Cow::Borrowed(key.as_str()), id))
                .collect(),
            pending: self
                .pending
                .values()
                .map(|d| (d.ticket, d.bot, d.member, d.version))
                .collect(),
            notices: self
                .notices
                .values()
                .map(|n| (n.ticket, n.bot, n.member, n.kind, n.sequence))
                .collect(),
        };
        let tickets = self
            .tickets
            .iter()
            .map(|(&id, ticket)| TicketRow::capture(self.id, id, ticket))
            .collect::<Result<Vec<_>, _>>()?;
        let relations = self
            .relations
            .iter()
            .flat_map(|(&id, links)| {
                links
                    .ids
                    .iter()
                    .filter(move |&&other| id < other)
                    .map(move |other| (id.0, other.0))
            })
            .collect();
        Ok(WorkspaceData {
            context: serde_json::to_string(&context).map_err(|_| Error::Unavailable)?,
            tickets: serde_json::to_string(&tickets).map_err(|_| Error::Unavailable)?,
            relations,
        })
    }

    /// Restore a trusted database snapshot into a freshly provisioned organization.
    /// Interrupted Issue jobs require manual verification, including read-only
    /// searches that may originally have been manual verification jobs.
    ///
    /// # Errors
    /// Rejects an initialized workspace, unsupported schema, tenant or queue
    /// mismatch, malformed data and broken references before publishing any state.
    pub fn restore_workspace(&mut self, data: &WorkspaceData) -> Result<(), Error> {
        if self.persistence.is_some()
            || !self.bots.is_empty()
            || !self.tokens.is_empty()
            || !self.projects.is_empty()
            || !self.tickets.is_empty()
        {
            return Err(Error::Conflict);
        }
        let ctx: Context<'_> = serde_json::from_str(&data.context).map_err(|_| Error::Invalid)?;
        if ctx.version != VERSION
            || ctx.org_id != self.id
            || !self.queues.iter().copied().eq(ctx.queues.iter().copied())
        {
            return Err(Error::Invalid);
        }
        let tickets: Vec<TicketRow<'_>> =
            serde_json::from_str(&data.tickets).map_err(|_| Error::Invalid)?;
        // Validate references in isolation. The host keeps its own credentials,
        // connection registrations and fresh administrator session.
        let (mut staged, _) = Self::provision(self.id, &ctx.queues)?;
        staged.restore_routes(ctx.bots, ctx.members)?;
        staged.restore_projects(ctx.projects)?;
        for stored in ctx.tokens {
            let token = stored.restore(&staged)?;
            staged.tokens.insert(token.info.id, token);
        }
        for row in tickets {
            let id = row.id;
            let ticket = row.restore(&staged)?;
            staged.tickets.insert(id, ticket);
        }
        staged.restore_relations(ctx.relation_revisions, &data.relations)?;
        for (bot, key, member, ticket) in ctx.receipts {
            staged.check_destination(bot, member, ticket)?;
            if !valid_key(&key)
                || staged
                    .receipts
                    .insert((bot, key.into_owned()), (member, ticket))
                    .is_some()
            {
                return Err(Error::Invalid);
            }
        }
        for (token, key, ticket) in ctx.api_receipts {
            if !valid_request_key(&key)
                || staged.tickets.get(&ticket).map(|t| t.requester) != Some(Actor::Token(token))
                || staged
                    .api_receipts
                    .insert((token, key.into_owned()), ticket)
                    .is_some()
            {
                return Err(Error::Invalid);
            }
        }
        for (ticket, bot, member, version) in ctx.pending {
            staged.restore_delivery(Delivery {
                org: self.id,
                ticket,
                bot,
                member,
                version,
            })?;
        }
        for (ticket, bot, member, kind, sequence) in ctx.notices {
            staged.restore_notice(Notice {
                org: self.id,
                ticket,
                bot,
                member,
                kind,
                sequence,
            })?;
        }
        self.managed_bots |= ctx.managed_bots;
        self.bots = staged.bots;
        self.members = staged.members;
        self.projects = staged.projects;
        self.tokens = staged.tokens;
        self.tickets = staged.tickets;
        self.relations = staged.relations;
        self.receipts = staged.receipts;
        self.api_receipts = staged.api_receipts;
        self.pending = staged.pending;
        self.notices = staged.notices;
        for (&id, ticket) in &mut self.tickets {
            if matches!(ticket.sync, crate::Sync::Checking | crate::Sync::Creating) {
                ticket.sync = crate::Sync::NeedsReview;
                self.audit.push(crate::Audit {
                    actor: Actor::IssueWorker,
                    action: "issue.interrupted",
                    target: id.0,
                    project: ticket.project,
                    related_ticket: None,
                });
            }
        }
        Ok(())
    }

    fn restore_routes(
        &mut self,
        bots: Vec<BotRow<'_>>,
        members: Vec<MemberRow<'_>>,
    ) -> Result<(), Error> {
        let mut routes = BTreeSet::new();
        for b in &bots {
            if !self.queues.contains(&b.queue)
                || !valid_app(b.platform, &b.app)
                || !valid_key(&b.chat)
                || !routes.insert((b.platform.name(), &b.app, &b.chat))
            {
                return Err(Error::Invalid);
            }
        }
        for b in bots {
            if b.id != BotId(next_id(self.bots.len())?) {
                return Err(Error::Invalid);
            }
            self.bots.insert(
                b.id,
                Bot {
                    id: b.id,
                    queue: b.queue,
                    platform: b.platform,
                    app: b.app.into_owned(),
                    chat: b.chat.into_owned(),
                    enabled: b.enabled,
                },
            );
        }
        let mut senders = BTreeSet::new();
        for m in &members {
            if !self.bots.contains_key(&m.bot)
                || !valid_key(&m.sender)
                || !senders.insert((m.bot, &m.sender))
            {
                return Err(Error::Invalid);
            }
        }
        for m in members {
            if m.id != MemberId(next_id(self.members.len())?) {
                return Err(Error::Invalid);
            }
            self.members.insert(
                m.id,
                Member {
                    id: m.id,
                    bot: m.bot,
                    sender: m.sender.into_owned(),
                    active: m.active,
                },
            );
        }
        Ok(())
    }

    fn restore_projects(&mut self, projects: Vec<ProjectRow<'_>>) -> Result<(), Error> {
        for p in projects {
            if p.id != ProjectId(next_id(self.projects.len())?)
                || !self.queues.contains(&p.queue)
                || self.project_name(&p.name, None)? != p.name
                || p.github_repo == Some(0)
                || (p.github_repo.is_some() && p.repository.is_none())
                || repository_name(p.repository.as_deref().unwrap_or_default())?.as_deref()
                    != p.repository.as_deref()
            {
                return Err(Error::Invalid);
            }
            let mut executor = None;
            for (&member, grants) in p.roles.iter() {
                if self.member_queue(member)? != p.queue
                    || (grants.contains(&ProjectRole::Executor)
                        && executor.replace(member).is_some())
                {
                    return Err(Error::Invalid);
                }
            }
            self.projects.insert(
                p.id,
                Project {
                    id: p.id,
                    queue: p.queue,
                    name: p.name.into_owned(),
                    repository: p.repository.map(Cow::into_owned),
                    github_repo: p.github_repo,
                    routing_revision: p.routing_revision,
                    roles: p.roles.into_owned(),
                },
            );
        }
        Ok(())
    }

    fn member_queue(&self, member: MemberId) -> Result<QueueId, Error> {
        self.members
            .get(&member)
            .and_then(|m| self.bots.get(&m.bot))
            .map(|b| b.queue)
            .ok_or(Error::Invalid)
    }

    fn check_destination(
        &self,
        bot: BotId,
        member: MemberId,
        ticket: TicketId,
    ) -> Result<&crate::operations::Ticket, Error> {
        let t = self.tickets.get(&ticket).ok_or(Error::Invalid)?;
        if self.members.get(&member).map(|m| m.bot) != Some(bot)
            || self.member_queue(member)? != t.queue
        {
            return Err(Error::Invalid);
        }
        Ok(t)
    }

    fn restore_delivery(&mut self, delivery: Delivery) -> Result<(), Error> {
        let t = self.check_destination(delivery.bot, delivery.member, delivery.ticket)?;
        if !self.active(delivery.member)
            || t.requester != Actor::Member(delivery.member)
            || !self.can_read(delivery.ticket, delivery.member, t.queue)
            || t.state.version().get() != delivery.version
            || !matches!(
                t.state.status(),
                Status::InProgress | Status::Closed | Status::Rejected
            )
            || self.pending.insert(delivery.ticket, delivery).is_some()
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }

    fn restore_notice(&mut self, notice: Notice) -> Result<(), Error> {
        let t = self.check_destination(notice.bot, notice.member, notice.ticket)?;
        let project = t
            .project
            .and_then(|id| self.projects.get(&id))
            .ok_or(Error::Invalid)?;
        let permitted = match notice.kind {
            NoticeKind::Assigned => {
                t.state.status() == Status::InProgress && project.executor() == Some(notice.member)
            }
            NoticeKind::Completed => self
                .recipients(notice.ticket, notice.kind)
                .contains(&notice.member),
        };
        if !permitted
            || !self.active(notice.member)
            || notice.sequence > project.routing_revision
            || self
                .notices
                .insert((notice.ticket, notice.member), notice)
                .is_some()
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }

    fn restore_relations(
        &mut self,
        revisions: Vec<(TicketId, u64)>,
        pairs: &[(u64, u64)],
    ) -> Result<(), Error> {
        for (id, revision) in revisions {
            let links = Relations {
                revision,
                ids: BTreeSet::new(),
            };
            if revision == 0
                || !self.tickets.contains_key(&id)
                || self.relations.insert(id, links).is_some()
            {
                return Err(Error::Invalid);
            }
        }
        if !pairs.is_sorted_by(|a, b| a < b) {
            return Err(Error::Invalid);
        }
        for &(a, b) in pairs {
            if a >= b {
                return Err(Error::Invalid);
            }
            for (source, other) in [(a, b), (b, a)] {
                let links = self
                    .relations
                    .get_mut(&TicketId(source))
                    .ok_or(Error::Invalid)?;
                links.ids.insert(TicketId(other));
            }
        }
        for links in self.relations.values() {
            let count = u64::try_from(links.ids.len()).map_err(|_| Error::Invalid)?;
            // Each edit changes both the degree and the revision by one.
            if links.revision < count || (links.revision - count) % 2 != 0 {
                return Err(Error::Invalid);
            }
        }
        Ok(())
    }
}
