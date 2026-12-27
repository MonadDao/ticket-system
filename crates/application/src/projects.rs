use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{Actor, Admin, Error, MemberId, NoticeKind, Organization, QueueId, TicketId, next_id};
use ticket_domain::{ProjectAction, Status};

/// Stable identifier local to an organization. Names can change.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct ProjectId(pub u64);

/// A human decision. Repository routing is exclusively server-controlled.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MemberAction {
    /// Approve according to the current project configuration.
    Approve,
    /// Decline a pending request.
    Reject,
    /// Complete assigned work.
    Finish,
}

/// An explicit grant for one member in one project. Never grants organization administration.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectRole {
    /// Open tickets and follow one's own requests.
    Requester,
    /// Review submitted work.
    Reviewer,
    /// Execute approved work.
    Executor,
    /// Receive a private completion notice, without ticket read or edit access.
    Observer,
}

impl ProjectRole {
    /// Roles available in the administration form.
    pub const ALL: [Self; 4] = [
        Self::Requester,
        Self::Reviewer,
        Self::Executor,
        Self::Observer,
    ];

    /// Stable form value.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Requester => "requester",
            Self::Reviewer => "reviewer",
            Self::Executor => "executor",
            Self::Observer => "observer",
        }
    }
}

/// An organization project routed through a single queue. Only the
/// administrator can change its membership or settings.
///
/// ```
/// use ticket_application::{OrgId, Organization, QueueId};
/// let (mut org, cookie) = Organization::provision(OrgId(1), &[QueueId(7)])?;
/// let project = org.admin(cookie.expose())?.create_project(QueueId(7), "设备保障", "example/devices")?;
/// assert_eq!(project, ticket_application::ProjectId(1));
/// assert_eq!(project.0, 1);
/// # Ok::<(), ticket_application::Error>(())
/// ```
///
/// ```compile_fail,E0599
/// use ticket_application::{Access, ProjectId, MemberId, ProjectRole};
/// fn escalate(api: &mut Access<'_>) {
///     let _result = api.set_project_roles(ProjectId(1), MemberId(2), &[ProjectRole::Reviewer]);
/// }
/// ```
pub struct Project {
    /// Organization-local number used in bot commands.
    pub id: ProjectId,
    /// Human-readable, unique name.
    pub name: String,
    /// Queue allowed to accept messages for this project.
    pub queue: QueueId,
    /// A configured GitHub repository selects the development workflow.
    pub repository: Option<String>,
    pub(super) github_repo: Option<u64>,
    pub(super) routing_revision: usize,
    pub(super) roles: BTreeMap<MemberId, BTreeSet<ProjectRole>>,
}

impl Project {
    /// Lists the explicit grants. Disabled members cannot exercise their grants.
    pub fn roles(&self, member: MemberId) -> impl Iterator<Item = ProjectRole> + '_ {
        self.roles.get(&member).into_iter().flatten().copied()
    }

    pub(super) fn grants(&self, member: MemberId, role: ProjectRole) -> bool {
        self.roles
            .get(&member)
            .is_some_and(|roles| roles.contains(&role))
    }

    /// Single designated executor. A project without one cannot pass review.
    #[must_use]
    pub fn executor(&self) -> Option<MemberId> {
        self.roles
            .iter()
            .find_map(|(&id, roles)| roles.contains(&ProjectRole::Executor).then_some(id))
    }

    pub(super) fn observers(&self) -> impl Iterator<Item = MemberId> + '_ {
        self.roles
            .iter()
            .filter_map(|(&id, roles)| roles.contains(&ProjectRole::Observer).then_some(id))
    }
}

impl Admin<'_> {
    /// Project settings in this organization only.
    pub fn projects(&self) -> impl Iterator<Item = &Project> {
        self.0.projects.values()
    }

    /// Creates an empty project with no implicit grants.
    ///
    /// # Errors
    /// Rejects unavailable queues, invalid names or duplicate names in this organization.
    pub fn create_project(
        &mut self,
        queue: QueueId,
        name: &str,
        repository: &str,
    ) -> Result<ProjectId, Error> {
        if !self.0.queues.contains(&queue) {
            return Err(Error::NotFound);
        }
        let name = self.0.project_name(name, None)?;
        let repository = repository_name(repository)?;
        let github_repo = self.0.repository_id(repository.as_deref())?;
        let id = ProjectId(next_id(self.0.projects.len())?);
        self.0.projects.insert(
            id,
            Project {
                id,
                name,
                queue,
                repository,
                github_repo,
                routing_revision: 0,
                roles: BTreeMap::new(),
            },
        );
        self.0
            .record_in(Actor::Admin, "project.create", id.0, Some(id));
        Ok(id)
    }

    /// Sets or clears the development repository. Approved work keeps its destination.
    ///
    /// # Errors
    /// Rejects an unknown project, an invalid name or a change during issue resolution.
    pub fn set_repository(&mut self, id: ProjectId, repository: &str) -> Result<(), Error> {
        let repository = repository_name(repository)?;
        let github_repo = self.0.repository_id(repository.as_deref())?;
        let project = self.0.projects.get_mut(&id).ok_or(Error::NotFound)?;
        if project.repository == repository && project.github_repo == github_repo {
            return Ok(());
        }
        if self
            .0
            .tickets
            .values()
            .any(|t| t.project == Some(id) && t.state.status() == Status::AwaitingIssue)
        {
            return Err(Error::Conflict);
        }
        project.routing_revision = project
            .routing_revision
            .checked_add(1)
            .ok_or(Error::Unavailable)?;
        project.repository = repository;
        project.github_repo = github_repo;
        self.0
            .record_in(Actor::Admin, "project.repository", id.0, Some(id));
        Ok(())
    }

    /// Replaces one member's grants. Selecting an executor transfers unfinished
    /// assignments and withdraws the previous executor's undelivered notices.
    ///
    /// # Errors
    /// Rejects foreign queues, absent projects and new grants to inactive members.
    pub fn set_project_roles(
        &mut self,
        id: ProjectId,
        member: MemberId,
        roles: &[ProjectRole],
    ) -> Result<(), Error> {
        let org = &mut self.0;
        let project = org.projects.get(&id).ok_or(Error::NotFound)?;
        let target = org.members.get(&member).ok_or(Error::NotFound)?;
        let bot = org
            .bots
            .get(&target.bot)
            .filter(|b| b.queue == project.queue)
            .ok_or(Error::NotFound)?;
        if !roles.is_empty() && (!target.active || !bot.enabled) {
            return Err(Error::Forbidden);
        }
        let roles: BTreeSet<_> = roles.iter().copied().collect();
        let previous = project.executor();
        if project.roles(member).eq(roles.iter().copied()) {
            return Ok(());
        }
        let next_revision = project
            .routing_revision
            .checked_add(1)
            .ok_or(Error::Unavailable)?;
        let project = org.projects.get_mut(&id).ok_or(Error::NotFound)?;
        if roles.contains(&ProjectRole::Executor)
            && let Some(old) = previous
            && let Some(grants) = project.roles.get_mut(&old)
        {
            grants.remove(&ProjectRole::Executor);
        }
        if roles.is_empty() {
            project.roles.remove(&member);
        } else {
            project.roles.insert(member, roles);
        }
        let next = project.executor();
        if previous != next {
            project.routing_revision = next_revision;
            org.reassign(id);
        }
        org.withdraw_obsolete(id);
        org.record_in(Actor::Admin, "project.roles", member.0, Some(id));
        Ok(())
    }

    /// Renames a project without changing its identity or moving tickets.
    ///
    /// # Errors
    /// Rejects unknown projects, invalid names and duplicates.
    pub fn rename_project(&mut self, id: ProjectId, name: &str) -> Result<(), Error> {
        let name = self.0.project_name(name, Some(id))?;
        let project = self.0.projects.get_mut(&id).ok_or(Error::NotFound)?;
        if project.name != name {
            project.name = name;
            self.0
                .record_in(Actor::Admin, "project.rename", id.0, Some(id));
        }
        Ok(())
    }
}

impl Organization {
    pub(super) fn active(&self, id: MemberId) -> bool {
        self.members
            .get(&id)
            .is_some_and(|m| m.active && self.bots.get(&m.bot).is_some_and(|b| b.enabled))
    }

    // Sender IDs are comparable only within an authenticated installation.
    // Cross-platform review requires a verified organization identity link.
    pub(super) fn distinct_accounts(&self, a: MemberId, b: MemberId) -> bool {
        let Some((a, b)) = self.members.get(&a).zip(self.members.get(&b)) else {
            return false;
        };
        let Some((left, right)) = self.bots.get(&a.bot).zip(self.bots.get(&b.bot)) else {
            return false;
        };
        a.sender != b.sender && left.platform == right.platform && left.app == right.app
    }

    pub(super) fn may_review(&self, project: &Project, member: MemberId, requester: Actor) -> bool {
        project.grants(member, ProjectRole::Reviewer)
            && match requester {
                Actor::Member(author) => self.distinct_accounts(author, member),
                Actor::Token(_) => true,
                Actor::Admin | Actor::IssueWorker | Actor::BotWorker => false,
            }
    }

    pub(super) fn can_read(&self, id: TicketId, member: MemberId, queue: QueueId) -> bool {
        let Some(ticket) = self.tickets.get(&id).filter(|t| t.queue == queue) else {
            return false;
        };
        let Some(project) = ticket.project else {
            return ticket.requester == Actor::Member(member);
        };
        self.projects.get(&project).is_some_and(|p| {
            let status = ticket.state.status();
            (ticket.requester == Actor::Member(member) && p.grants(member, ProjectRole::Requester))
                || (self.may_review(p, member, ticket.requester)
                    && (status == Status::PendingReview || ticket.reviewer == Some(member)))
                || (p.grants(member, ProjectRole::Executor)
                    && (status == Status::InProgress || ticket.completed_by == Some(member)))
        })
    }

    pub(super) fn project_command(
        &mut self,
        member: MemberId,
        queue: QueueId,
        id: TicketId,
        action: MemberAction,
    ) -> Result<(), Error> {
        let ticket = self
            .tickets
            .get(&id)
            .filter(|t| t.queue == queue)
            .ok_or(Error::NotFound)?;
        let project_id = ticket.project.ok_or(Error::NotFound)?;
        let project = self.projects.get(&project_id).ok_or(Error::NotFound)?;
        if !self.can_read(id, member, queue) {
            // A chat command may arrive before assignment or from a reviewer
            // whose identity cannot be separated from the requester.
            return Err(match action {
                MemberAction::Approve | MemberAction::Reject
                    if ticket.state.status() == Status::PendingReview
                        && project.grants(member, ProjectRole::Reviewer) =>
                {
                    Error::Forbidden
                }
                MemberAction::Finish
                    if ticket.state.status() == Status::AwaitingIssue
                        && project.executor() == Some(member) =>
                {
                    Error::Conflict
                }
                MemberAction::Approve | MemberAction::Reject | MemberAction::Finish => {
                    Error::NotFound
                }
            });
        }
        let (step, operation) = match action {
            MemberAction::Approve | MemberAction::Reject
                if !self.may_review(project, member, ticket.requester) =>
            {
                return Err(Error::Forbidden);
            }
            MemberAction::Approve => {
                if !project
                    .executor()
                    .is_some_and(|executor| self.active(executor))
                {
                    return Err(Error::Conflict);
                }
                let step = if project.repository.is_some() {
                    ProjectAction::Approve
                } else {
                    ProjectAction::ApproveDirect
                };
                (step, "ticket.approve")
            }
            MemberAction::Reject => (ProjectAction::Reject, "ticket.reject"),
            MemberAction::Finish if project.executor() == Some(member) => {
                (ProjectAction::Finish, "ticket.finish")
            }
            MemberAction::Finish => return Err(Error::Forbidden),
        };
        let ticket = self.tickets.get_mut(&id).ok_or(Error::NotFound)?;
        ticket
            .state
            .transition(step, ticket.state.version())
            .map_err(|_| Error::Conflict)?;
        match action {
            MemberAction::Approve => {
                ticket.reviewer = Some(member);
                ticket.repository.clone_from(&project.repository);
                ticket.github_repo = project.github_repo;
                if ticket.repository.is_none() {
                    self.notify(id, NoticeKind::Assigned);
                    self.queue_status(id);
                }
            }
            MemberAction::Reject => {
                ticket.reviewer = Some(member);
                self.queue_status(id);
            }
            MemberAction::Finish => {
                ticket.completed_by = Some(member);
                self.queue_status(id);
                self.notify(id, NoticeKind::Completed);
            }
        }
        self.record_in(Actor::Member(member), operation, id.0, Some(project_id));
        Ok(())
    }
    pub(super) fn project_name(
        &self,
        name: &str,
        except: Option<ProjectId>,
    ) -> Result<String, Error> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
            return Err(Error::Invalid);
        }
        if self
            .projects
            .values()
            .any(|p| Some(p.id) != except && p.name.eq_ignore_ascii_case(name))
        {
            return Err(Error::Conflict);
        }
        Ok(name.to_owned())
    }
}

pub(super) fn repository_name(repository: &str) -> Result<Option<String>, Error> {
    if repository.trim().is_empty() {
        return Ok(None);
    }
    let repository = repository.trim().to_ascii_lowercase();
    let (owner, repo) = repository.split_once('/').ok_or(Error::Invalid)?;
    if owner.is_empty()
        || owner.len() > 39
        || owner.starts_with('-')
        || owner.ends_with('-')
        || !owner
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        || matches!(repo, "" | "." | "..")
        || repo.len() > 100
        || !repo
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-._".contains(&c))
    {
        return Err(Error::Invalid);
    }
    Ok(Some(repository))
}
