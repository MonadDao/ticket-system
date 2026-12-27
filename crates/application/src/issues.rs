//! Approval gates for outbound GitHub operations and private chat notifications.

use std::collections::BTreeSet;
use ticket_domain::{ProjectAction, Status};

use crate::{
    Actor, Admin, BotId, Error, MemberId, ModelName, OrgId, Organization, ProjectId, ProjectRole,
    TicketId,
};

/// GitHub coordination state. A timed-out write must never trigger an automatic second POST.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Sync {
    /// Waiting for approval or for the worker to run.
    Pending,
    /// The worker owns this repository's search.
    Checking,
    /// A create request may have been sent.
    Creating,
    /// Lookup failed, model was uncertain or creation outcome is unknown.
    NeedsReview,
    /// A human selected an issue to verify against the same repository.
    Verify(u64),
    /// Resolved to a verified issue.
    Linked,
}

/// An approved work item. Constructed only by claiming from an organization.
/// No chat identity, credentials or free-form issue body crosses this boundary.
pub struct IssueJob {
    org: OrgId,
    project: ProjectId,
    ticket: TicketId,
    repository: String,
    title: String,
    model: Option<ModelName>,
    model_revision: u64,
    verify: Option<u64>,
    grant_revision: Option<u64>,
}

impl IssueJob {
    /// Configured repository, never selected by the model.
    #[must_use]
    pub fn repository(&self) -> &str {
        &self.repository
    }
    /// Approved plain text used for matching and issue creation.
    #[must_use]
    pub fn title(&self) -> &str {
        &self.title
    }
    /// Organization's model selection at claim time. None uses the host default.
    #[must_use]
    pub fn model(&self) -> Option<&ModelName> {
        self.model.as_ref()
    }
    /// Stable local ticket number.
    #[must_use]
    pub fn ticket(&self) -> TicketId {
        self.ticket
    }
    /// Manual selection permits GET only.
    #[must_use]
    pub fn verify(&self) -> Option<u64> {
        self.verify
    }
}

/// A direct message to the designated executor or a completion recipient.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeKind {
    /// Work is ready for execution, with a private link for development tickets.
    Assigned,
    /// The executor marked the ticket complete.
    Completed,
}

/// Tenant-bound receipt for a single direct notification.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Notice {
    pub(super) org: OrgId,
    /// Bot used for this member's private delivery.
    pub bot: BotId,
    /// Recipient, deduplicated across roles.
    pub member: MemberId,
    /// Local ticket ID.
    pub ticket: TicketId,
    /// Determines whether to include the private issue URL.
    pub kind: NoticeKind,
    pub(super) sequence: usize,
}

impl Admin<'_> {
    /// Approved tickets requiring manual issue resolution, excluding their content.
    pub fn unresolved(&self) -> impl Iterator<Item = (TicketId, ProjectId)> + '_ {
        self.0
            .tickets
            .iter()
            .filter_map(|(&id, t)| (t.sync == Sync::NeedsReview).then_some((id, t.project?)))
    }

    /// Requests verification of an existing issue. Never grants permission to create.
    ///
    /// # Errors
    /// Rejects invalid numbers and tickets that do not require manual resolution.
    pub fn verify_issue(&mut self, id: TicketId, number: u64) -> Result<(), Error> {
        if number == 0 {
            return Err(Error::Invalid);
        }
        let ticket = self.0.tickets.get_mut(&id).ok_or(Error::NotFound)?;
        if ticket.sync != Sync::NeedsReview {
            return Err(Error::Conflict);
        }
        ticket.sync = Sync::Verify(number);
        let project = ticket.project;
        self.0
            .record_in(Actor::Admin, "issue.verify", id.0, project);
        Ok(())
    }
}

impl Organization {
    pub(super) fn sync_allowed(&self, id: TicketId) -> bool {
        let Some(t) = self.tickets.get(&id) else {
            return false;
        };
        let Some(p) = t.project.and_then(|p| self.projects.get(&p)) else {
            return false;
        };
        t.state.status() == Status::AwaitingIssue
            && t.repository.is_some()
            && t.repository == p.repository
            && t.github_repo == p.github_repo
            && ((self.github.is_none() && t.github_repo.is_none())
                || self.github_binding(p.id).is_some())
            && p.executor().is_some_and(|e| self.active(e))
            && t.reviewer
                .is_some_and(|r| self.active(r) && p.grants(r, ProjectRole::Reviewer))
            && match t.requester {
                Actor::Member(author) => {
                    self.active(author) && p.grants(author, ProjectRole::Requester)
                }
                Actor::Token(token) => self.tokens.get(&token).is_some_and(|t| t.info.active()),
                Actor::Admin | Actor::IssueWorker | Actor::BotWorker => false,
            }
    }

    /// Claims at most one approved ticket per repository. Release the lock before I/O.
    ///
    /// # Errors
    /// Rejects missing projects, repository mismatches and in-flight work.
    pub fn claim_issue(
        &mut self,
        project: ProjectId,
        repository: &str,
    ) -> Result<Option<IssueJob>, Error> {
        let p = self.projects.get(&project).ok_or(Error::NotFound)?;
        let binding = self.github_binding(project);
        if p.repository.as_deref() != Some(repository)
            || ((self.github.is_some() || p.github_repo.is_some()) && binding.is_none())
        {
            return Err(Error::Forbidden);
        }
        if !self.profile.model_updates_ready() {
            return Ok(None);
        }
        if self.tickets.values().any(|t| {
            matches!(t.sync, Sync::Checking | Sync::Creating)
                && t.repository.as_deref() == Some(repository)
        }) {
            return Err(Error::Conflict);
        }
        let Some(id) = self.tickets.iter().find_map(|(&id, t)| {
            (t.project == Some(project)
                && matches!(t.sync, Sync::Pending | Sync::Verify(_))
                && self.sync_allowed(id))
            .then_some(id)
        }) else {
            return Ok(None);
        };
        let grant_revision = binding.map(crate::GithubRepository::revision);
        let t = self.tickets.get_mut(&id).ok_or(Error::NotFound)?;
        let verify = if let Sync::Verify(n) = t.sync {
            Some(n)
        } else {
            None
        };
        t.sync = Sync::Checking;
        let job = IssueJob {
            org: self.id,
            project,
            ticket: id,
            repository: repository.to_owned(),
            title: t.title.clone(),
            model: self.profile.issue_model().cloned(),
            model_revision: self.profile.model_revision(),
            verify,
            grant_revision,
        };
        self.record_in(Actor::IssueWorker, "issue.claim", id.0, Some(project));
        Ok(Some(job))
    }

    fn check_job(&self, job: &IssueJob) -> Result<(), Error> {
        if job.org != self.id
            || !self.tickets.get(&job.ticket).is_some_and(|t| {
                t.project == Some(job.project) && matches!(t.sync, Sync::Checking | Sync::Creating)
            })
        {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    fn job_allowed(&self, job: &IssueJob) -> bool {
        self.sync_allowed(job.ticket)
            && job.grant_revision
                == self
                    .github_binding(job.project)
                    .map(crate::GithubRepository::revision)
    }

    /// Verify a claimed job still has a valid approval and current repository grant.
    ///
    /// # Errors
    /// Rejects stale, unauthorized or foreign jobs.
    pub fn check_issue_grant(&self, job: &IssueJob) -> Result<(), Error> {
        self.check_job(job)?;
        if !self.job_allowed(job) {
            return Err(Error::Forbidden);
        }
        Ok(())
    }

    /// Authorizes a new external inference request for the claimed selection.
    ///
    /// # Errors
    /// Rejects revoked job grants or a model selection changed since claim.
    pub fn check_external_issue_model(&self, job: &IssueJob) -> Result<(), Error> {
        self.check_issue_grant(job)?;
        if !self.profile.external_model_allowed(job.model_revision) {
            return Err(Error::Forbidden);
        }
        Ok(())
    }

    /// Provides an organization credential to a worker with a current external inference grant.
    ///
    /// # Errors
    /// Rejects a revoked grant, a changed model, or an organization without a credential.
    pub fn deepseek_key(&self, job: &IssueJob) -> Result<&crate::DeepSeekKey, Error> {
        self.check_external_issue_model(job)?;
        if job.model().and_then(ModelName::deepseek_id).is_none() {
            return Err(Error::Forbidden);
        }
        self.profile.deepseek_key().ok_or(Error::Unavailable)
    }

    /// Rechecks approval immediately before the only allowed create attempt.
    ///
    /// # Errors
    /// Denies revoked grants, a repeated write or a manual verification job.
    pub fn authorize_creation(&mut self, job: &IssueJob) -> Result<(), Error> {
        self.check_issue_grant(job)?;
        if job.verify.is_some() {
            return Err(Error::Forbidden);
        }
        let ticket = self.tickets.get_mut(&job.ticket).ok_or(Error::NotFound)?;
        if ticket.sync != Sync::Checking {
            return Err(Error::Conflict);
        }
        ticket.sync = Sync::Creating;
        self.record_in(
            Actor::IssueWorker,
            "issue.create_requested",
            job.ticket.0,
            Some(job.project),
        );
        Ok(())
    }

    /// Records an authenticated GitHub result or sends an ambiguous outcome to manual review.
    ///
    /// # Errors
    /// Invalid or stale jobs cannot mutate another project's state.
    pub fn resolve_issue(
        &mut self,
        job: IssueJob,
        number: Option<u64>,
    ) -> Result<Option<u64>, Error> {
        self.check_job(&job)?;
        let allowed = self.job_allowed(&job);
        let t = self.tickets.get_mut(&job.ticket).ok_or(Error::NotFound)?;
        let Some(number) =
            number.filter(|n| *n > 0 && allowed && job.verify.is_none_or(|target| target == *n))
        else {
            t.sync = Sync::NeedsReview;
            self.record_in(
                Actor::IssueWorker,
                "issue.needs_review",
                job.ticket.0,
                Some(job.project),
            );
            return Ok(None);
        };
        t.state
            .transition(ProjectAction::LinkIssue, t.state.version())
            .map_err(|_| Error::Conflict)?;
        t.issue = Some(number);
        t.sync = Sync::Linked;
        self.queue_status(job.ticket);
        self.notify(job.ticket, NoticeKind::Assigned);
        self.record_in(
            Actor::IssueWorker,
            "issue.link",
            job.ticket.0,
            Some(job.project),
        );
        Ok(Some(number))
    }

    pub(super) fn recipients(&self, id: TicketId, kind: NoticeKind) -> BTreeSet<MemberId> {
        let mut result = BTreeSet::new();
        let Some(ticket) = self.tickets.get(&id) else {
            return result;
        };
        let Some(p) = ticket.project.and_then(|pid| self.projects.get(&pid)) else {
            return result;
        };
        match kind {
            NoticeKind::Assigned if ticket.state.status() == Status::InProgress => {
                let linked_allowed = ticket.repository.is_none()
                    || (self.github.is_none() && ticket.github_repo.is_none())
                    || self.github_binding(p.id).is_some_and(|r| {
                        Some(r.id()) == ticket.github_repo
                            && Some(r.name()) == ticket.repository.as_deref()
                    });
                if linked_allowed {
                    result.extend(p.executor());
                }
            }
            NoticeKind::Completed if ticket.state.status() == Status::Closed => {
                if let Actor::Member(author) = ticket.requester
                    && p.grants(author, ProjectRole::Requester)
                {
                    result.insert(author);
                }
                result.extend(
                    ticket
                        .reviewer
                        .filter(|&r| p.grants(r, ProjectRole::Reviewer)),
                );
                result.extend(p.observers());
                if let Some(executor) = p.executor() {
                    result.remove(&executor);
                }
            }
            NoticeKind::Assigned | NoticeKind::Completed => {}
        }
        result.retain(|&m| self.active(m));
        result
    }

    pub(super) fn notify(&mut self, id: TicketId, kind: NoticeKind) {
        self.notices.retain(|(ticket, _), _| *ticket != id);
        // Assignment revisions survive restarts even when the audit log is stored separately.
        let Some(project) = self
            .tickets
            .get(&id)
            .and_then(|ticket| ticket.project)
            .and_then(|project| self.projects.get(&project))
        else {
            return;
        };
        for member in self.recipients(id, kind) {
            if let Some(m) = self.members.get(&member) {
                self.notices.insert(
                    (id, member),
                    Notice {
                        org: self.id,
                        bot: m.bot,
                        member,
                        ticket: id,
                        kind,
                        sequence: project.routing_revision,
                    },
                );
            }
        }
    }

    pub(super) fn reassign(&mut self, project: ProjectId) {
        let open: Vec<_> = self
            .tickets
            .iter()
            .filter_map(|(&id, t)| {
                (t.project == Some(project) && t.state.status() == Status::InProgress).then_some(id)
            })
            .collect();
        for id in open {
            self.notify(id, NoticeKind::Assigned);
        }
    }

    pub(super) fn withdraw_obsolete(&mut self, project: ProjectId) {
        let obsolete: Vec<_> = self
            .notices
            .iter()
            .filter_map(|(&key, n)| {
                (self.tickets.get(&n.ticket)?.project == Some(project)
                    && !self.recipients(n.ticket, n.kind).contains(&n.member))
                .then_some(key)
            })
            .collect();
        for key in obsolete {
            self.notices.remove(&key);
        }
        self.pending.retain(|id, event| {
            self.tickets.get(id).is_some_and(|t| {
                t.project != Some(project)
                    || self
                        .projects
                        .get(&project)
                        .is_some_and(|p| p.grants(event.member, ProjectRole::Requester))
            })
        });
    }

    /// Revalidates membership and roles before giving the transport a private destination.
    /// Only the executor receives the private repository URL.
    #[must_use]
    pub fn next_notice(&self, bot: BotId) -> Option<(Notice, &crate::Bot, &str, String)> {
        let n = self
            .notices
            .values()
            .find(|n| n.bot == bot && self.recipients(n.ticket, n.kind).contains(&n.member))?;
        let route = self
            .bots
            .get(&bot)
            .filter(|b| b.enabled && self.connected(b.platform, &b.app))?;
        let ticket = self.tickets.get(&n.ticket)?;
        let text = match n.kind {
            NoticeKind::Assigned if ticket.repository.is_none() => {
                format!("工单 #{} 已指派给你", n.ticket.0)
            }
            NoticeKind::Assigned => format!(
                "工单 #{} 已指派给你 https://github.com/{}/issues/{}",
                n.ticket.0,
                ticket.repository.as_deref()?,
                ticket.issue?
            ),
            NoticeKind::Completed => format!("工单 #{} · 已完成", n.ticket.0),
        };
        Some((*n, route, &self.members.get(&n.member)?.sender, text))
    }

    /// Acknowledges the exact private delivery without consuming a replacement assignment.
    pub fn acknowledge_notice(&mut self, receipt: Notice) {
        let key = (receipt.ticket, receipt.member);
        if self.notices.get(&key) == Some(&receipt) {
            self.notices.remove(&key);
        }
    }

    /// Removes a definitively rejected private delivery and records the failure.
    /// A receipt for a superseded assignment has no effect.
    pub fn reject_notice(&mut self, receipt: Notice) {
        if self.notices.get(&(receipt.ticket, receipt.member)) == Some(&receipt) {
            self.acknowledge_notice(receipt);
            self.record(Actor::BotWorker, "notice.rejected", receipt.ticket.0);
        }
    }
}
