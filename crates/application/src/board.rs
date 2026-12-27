//! Organization home. Scope each row before exposing project metadata or computing counts.
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use ticket_auth::{Secret, Verifier};
use ticket_domain::{Status, TicketVersion};

use crate::{
    Actor, Error, MemberAction, MemberId, Organization, Project, ProjectId, QueueId, RelatedTicket,
    TicketId, operations::Ticket,
};

pub(super) struct MemberSession {
    verifier: Verifier,
    until: Instant,
    csrf: Secret,
}

/// One-time handoff to a trusted login handler. The member ID alone grants nothing.
///
/// ```compile_fail,E0599
/// use ticket_application::{Access, MemberId};
/// fn impersonate(api: &mut Access<'_>) {
///     let _result = api.start_member_session(MemberId(1));
/// }
/// ```
pub struct MemberCookie(MemberId, Secret);

impl MemberCookie {
    /// Value for a secure, HTTP-only host cookie. Never write this value to logs.
    #[must_use]
    pub fn expose(&self) -> String {
        format!("m{}.{}", self.0.0, self.1.expose())
    }
}

/// Authorized organization snapshot. Never accepted as authority for writes.
pub struct Board {
    /// Plain-text organization label for the authenticated viewer.
    pub organization_name: String,
    /// Member name or None for the organization administrator.
    pub member: Option<String>,
    /// Visible groups, with the original unclassified queue under None.
    pub groups: BTreeMap<Option<ProjectId>, BoardGroup>,
    csrf: Option<String>,
}

impl Board {
    /// Synchronizer for member action forms only.
    #[must_use]
    pub fn csrf(&self) -> Option<&str> {
        self.csrf.as_deref()
    }
}

/// One project or the unclassified group.
pub struct BoardGroup {
    /// Project name as plain text.
    pub name: String,
    /// Whether this project currently requires GitHub issues.
    pub development: bool,
    /// Newest visible tickets first.
    pub tickets: Vec<BoardTicket>,
}

/// Visible ticket fields. Excludes private repository links and integration credentials.
pub struct BoardTicket {
    /// Organization-local number.
    pub id: TicketId,
    /// Queue for this request.
    pub queue: QueueId,
    /// Untrusted text for escaped rendering.
    pub title: String,
    /// Current workflow stage.
    pub status: Status,
    /// Ticket revision for stale form detection.
    pub version: i64,
    /// Assignment and repository revision for stale form detection.
    pub routing_revision: usize,
    /// Member or machine origin.
    pub requester: String,
    /// Actual reviewer, if decided.
    pub reviewer: Option<String>,
    /// Designated executor or the person who completed the work.
    pub executor: Option<String>,
    /// Available actions, checked again at submission.
    pub task: Option<BoardTask>,
    /// Direct links whose other endpoint is also visible to the viewer.
    pub related: Vec<RelatedTicket>,
}

/// Action controls to show for this viewer.
#[derive(Clone, Copy)]
pub enum BoardTask {
    /// May reject or, with a valid executor, approve.
    Review {
        /// Whether an active executor is assigned.
        can_approve: bool,
    },
    /// Assigned work can be completed.
    Finish,
}

impl Organization {
    /// Rotate a 30-minute session after the trusted host authenticates this
    /// exact tenant membership. Never expose this method as a public route.
    ///
    /// ```
    /// use ticket_application::{OrgId, Organization, Platform, QueueId};
    /// let (mut org, admin) = Organization::provision(OrgId(1), &[QueueId(2)])?;
    /// let mut admin = org.admin(admin.expose())?;
    /// let mut queue = admin.access(QueueId(2))?;
    /// let bot = queue.add_bot(Platform::WeCom, "bot", "group")?;
    /// let member = queue.add_member(bot, "alice")?;
    /// let cookie = org.start_member_session(member)?;
    /// assert_eq!(org.board(&cookie.expose())?.member.as_deref(), Some("alice"));
    /// # Ok::<(), ticket_application::Error>(())
    /// ```
    ///
    /// # Errors
    /// Rejects absent or disabled members and unavailable system randomness.
    pub fn start_member_session(&mut self, member: MemberId) -> Result<MemberCookie, Error> {
        if !self.active(member) {
            return Err(Error::Unauthorized);
        }
        let (verifier, secret) = Verifier::issue().map_err(|_| Error::Unavailable)?;
        let (_, csrf) = Verifier::issue().map_err(|_| Error::Unavailable)?;
        self.member_sessions.insert(
            member,
            MemberSession {
                verifier,
                csrf,
                until: Instant::now() + Duration::from_secs(1800),
            },
        );
        Ok(MemberCookie(member, secret))
    }

    fn member_session(&self, cookie: &str) -> Result<(MemberId, &MemberSession), Error> {
        let (number, secret) = cookie
            .strip_prefix('m')
            .and_then(|s| s.split_once('.'))
            .ok_or(Error::Unauthorized)?;
        let id = MemberId(number.parse().map_err(|_| Error::Unauthorized)?);
        let session = self.member_sessions.get(&id).ok_or(Error::Unauthorized)?;
        if number != id.0.to_string()
            || !session.verifier.accepts(secret)
            || Instant::now() >= session.until
            || !self.active(id)
        {
            return Err(Error::Unauthorized);
        }
        Ok((id, session))
    }

    /// Lists all organization work for administrators and only related work
    /// for members. Unrelated projects, even empty ones, are hidden from members.
    ///
    /// # Errors
    /// Rejects foreign, revoked, expired or non-browser credentials.
    pub fn board(&self, cookie: &str) -> Result<Board, Error> {
        let (viewer, csrf) = if self.is_admin(cookie) {
            (None, None)
        } else {
            let (member, session) = self.member_session(cookie)?;
            (Some(member), Some(session.csrf.expose().to_owned()))
        };
        let mut groups = BTreeMap::new();
        if viewer.is_none() {
            for p in self.projects.values() {
                groups.insert(Some(p.id), BoardGroup::new(Some(p)));
            }
        }
        for (&id, ticket) in self.tickets.iter().rev() {
            if viewer.is_some_and(|member| !self.can_read(id, member, ticket.queue)) {
                continue;
            }
            let project = ticket.project.and_then(|key| self.projects.get(&key));
            let group = groups
                .entry(ticket.project)
                .or_insert_with(|| BoardGroup::new(project));
            group
                .tickets
                .push(self.board_ticket(viewer, id, ticket, project));
        }
        Ok(Board {
            organization_name: self.display_name(),
            member: viewer
                .and_then(|id| self.members.get(&id))
                .map(|m| m.sender.clone()),
            groups,
            csrf,
        })
    }

    fn board_ticket(
        &self,
        viewer: Option<MemberId>,
        id: TicketId,
        ticket: &Ticket,
        project: Option<&Project>,
    ) -> BoardTicket {
        let label = |id: MemberId| {
            if viewer == Some(id) {
                return "我".to_owned();
            }
            if viewer.is_none()
                && let Some(member) = self.members.get(&id)
            {
                return member.sender.clone();
            }
            format!("成员 #{}", id.0)
        };
        let status = ticket.state.status();
        let executor = match status {
            Status::Open | Status::Rejected => None,
            Status::Closed => ticket.completed_by,
            Status::PendingReview | Status::AwaitingIssue | Status::InProgress => project
                .and_then(Project::executor)
                .filter(|&member| self.active(member)),
        };
        let task = viewer.zip(project).and_then(|(member, p)| {
            if status == Status::PendingReview && self.may_review(p, member, ticket.requester) {
                Some(BoardTask::Review {
                    can_approve: executor.is_some(),
                })
            } else if status == Status::InProgress && executor == Some(member) {
                Some(BoardTask::Finish)
            } else {
                None
            }
        });
        BoardTicket {
            id,
            queue: ticket.queue,
            title: ticket.title.clone(),
            status,
            version: ticket.state.version().get(),
            routing_revision: project.map_or(0, |p| p.routing_revision),
            requester: match ticket.requester {
                Actor::Member(member) => label(member),
                Actor::Token(_) => "API".to_owned(),
                Actor::Admin => "管理员".to_owned(),
                Actor::IssueWorker => "GitHub".to_owned(),
                Actor::BotWorker => "机器人".to_owned(),
            },
            reviewer: ticket.reviewer.map(label),
            executor: executor.map(label),
            task,
            related: self.related_tickets(id, viewer),
        }
    }

    /// Apply a member decision inside the same organization lock as authorization.
    ///
    /// # Errors
    /// Rejects invalid sessions, mismatched CSRF, invisible work, stale versions
    /// and actions outside the current member's role or ticket stage.
    pub fn decide(
        &mut self,
        cookie: &str,
        csrf: &str,
        id: TicketId,
        version: i64,
        routing_revision: usize,
        action: MemberAction,
    ) -> Result<(), Error> {
        let (member, session) = self.member_session(cookie)?;
        if csrf != session.csrf.expose() {
            return Err(Error::Forbidden);
        }
        let ticket = self
            .tickets
            .get(&id)
            .filter(|t| self.can_read(id, member, t.queue))
            .ok_or(Error::NotFound)?;
        let project = ticket
            .project
            .and_then(|p| self.projects.get(&p))
            .ok_or(Error::NotFound)?;
        if ticket.state.version() != TicketVersion::try_from(version).map_err(|_| Error::Invalid)?
            || project.routing_revision != routing_revision
        {
            return Err(Error::Conflict);
        }
        self.project_command(member, ticket.queue, id, action)
    }
}

impl BoardGroup {
    fn new(project: Option<&Project>) -> Self {
        Self {
            name: project.map_or_else(|| "未归类".to_owned(), |p| p.name.clone()),
            development: project.is_some_and(|p| p.repository.is_some()),
            tickets: Vec::new(),
        }
    }
}
