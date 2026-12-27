//! Reconstruct ticket state through the domain transitions, never public setters.

use std::borrow::Cow;

use serde::{Deserialize, Serialize};
use ticket_domain::{ProjectAction, TicketState};

use crate::{
    Actor, Error, MemberId, OrgId, Organization, ProjectId, QueueId, Scope, Status, Sync, TicketId,
    TokenId, next_id,
    operations::{Ticket, valid_title},
    projects::repository_name,
};

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Requester {
    Admin,
    Token(TokenId),
    Member(MemberId),
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct TicketRow<'a> {
    pub(super) id: TicketId,
    org_id: OrgId,
    queue: QueueId,
    #[serde(deserialize_with = "Option::deserialize")]
    project: Option<ProjectId>,
    title: Cow<'a, str>,
    status: Cow<'a, str>,
    version: i64,
    requester: Requester,
    #[serde(deserialize_with = "Option::deserialize")]
    reviewer: Option<MemberId>,
    #[serde(deserialize_with = "Option::deserialize")]
    completed_by: Option<MemberId>,
    #[serde(deserialize_with = "Option::deserialize")]
    repository: Option<Cow<'a, str>>,
    #[serde(deserialize_with = "Option::deserialize")]
    github_repo: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    issue: Option<u64>,
    sync: Sync,
}

impl<'a> TicketRow<'a> {
    pub(super) fn capture(org_id: OrgId, id: TicketId, t: &'a Ticket) -> Result<Self, Error> {
        let requester = match t.requester {
            Actor::Admin => Requester::Admin,
            Actor::Member(member) => Requester::Member(member),
            Actor::Token(token) => Requester::Token(token),
            Actor::IssueWorker | Actor::BotWorker => return Err(Error::Invalid),
        };
        Ok(Self {
            id,
            org_id,
            queue: t.queue,
            project: t.project,
            title: Cow::Borrowed(&t.title),
            status: Cow::Borrowed(t.view(id).status),
            version: t.state.version().get(),
            requester,
            reviewer: t.reviewer,
            completed_by: t.completed_by,
            repository: t.repository.as_deref().map(Cow::Borrowed),
            github_repo: t.github_repo,
            issue: t.issue,
            sync: t.sync,
        })
    }

    fn requester(&self, org: &Organization) -> Result<Actor, Error> {
        match self.requester {
            Requester::Admin if self.project.is_none() => Ok(Actor::Admin),
            Requester::Admin => Err(Error::Invalid),
            Requester::Token(id) => {
                let token = &org.tokens.get(&id).ok_or(Error::Invalid)?.info;
                if token.queue != self.queue
                    || token.project != self.project
                    || !token.scopes.contains(&Scope::TicketsCreate)
                {
                    return Err(Error::Invalid);
                }
                Ok(Actor::Token(id))
            }
            Requester::Member(id) => {
                if org.member_queue(id)? != self.queue
                    || self.reviewer.is_some_and(|r| !org.distinct_accounts(id, r))
                {
                    return Err(Error::Invalid);
                }
                Ok(Actor::Member(id))
            }
        }
    }

    fn state(&self) -> Result<TicketState, Error> {
        if self.project.is_none() {
            if self.reviewer.is_some() || self.completed_by.is_some() || self.repository.is_some() {
                return Err(Error::Invalid);
            }
            let mut state = TicketState::open();
            if self.status == "closed" {
                state.close(state.version()).map_err(|_| Error::Invalid)?;
            }
            return Ok(state);
        }
        let mut state = TicketState::submit();
        let mut advance = |action| {
            state
                .transition(action, state.version())
                .map_err(|_| Error::Invalid)
        };
        if self.reviewer.is_some() {
            if self.status == "rejected" {
                advance(ProjectAction::Reject)?;
            } else if self.repository.is_some() {
                advance(ProjectAction::Approve)?;
            } else {
                advance(ProjectAction::ApproveDirect)?;
            }
        }
        if self.issue.is_some() {
            advance(ProjectAction::LinkIssue)?;
        }
        if self.completed_by.is_some() {
            advance(ProjectAction::Finish)?;
        }
        Ok(state)
    }

    pub(super) fn restore(self, org: &Organization) -> Result<Ticket, Error> {
        if self.org_id != org.id
            || self.id != TicketId(next_id(org.tickets.len())?)
            || !org.queues.contains(&self.queue)
            || !valid_title(&self.title)
            || self.title.trim() != self.title
            || self.github_repo == Some(0)
            || (self.github_repo.is_some() && self.repository.is_none())
            || self.issue == Some(0)
            || repository_name(self.repository.as_deref().unwrap_or_default())?.as_deref()
                != self.repository.as_deref()
        {
            return Err(Error::Invalid);
        }
        let requester = self.requester(org)?;
        let state = self.state()?;
        for member in self.reviewer.into_iter().chain(self.completed_by) {
            if org.member_queue(member)? != self.queue {
                return Err(Error::Invalid);
            }
        }
        if let Some(id) = self.project {
            let project = org.projects.get(&id).ok_or(Error::Invalid)?;
            if project.queue != self.queue
                || (state.status() == Status::AwaitingIssue
                    && (self.repository.as_deref() != project.repository.as_deref()
                        || self.github_repo != project.github_repo))
            {
                return Err(Error::Invalid);
            }
        }
        let valid_sync = match state.status() {
            Status::AwaitingIssue => !matches!(self.sync, Sync::Linked | Sync::Verify(0)),
            Status::InProgress | Status::Closed if self.repository.is_some() => {
                self.sync == Sync::Linked && self.issue.is_some()
            }
            Status::Open
            | Status::PendingReview
            | Status::Rejected
            | Status::InProgress
            | Status::Closed => {
                self.sync == Sync::Pending && self.repository.is_none() && self.issue.is_none()
            }
        };
        let ticket = Ticket {
            queue: self.queue,
            project: self.project,
            title: self.title.into_owned(),
            state,
            requester,
            reviewer: self.reviewer,
            completed_by: self.completed_by,
            repository: self.repository.map(Cow::into_owned),
            github_repo: self.github_repo,
            issue: self.issue,
            sync: self.sync,
        };
        let view = ticket.view(self.id);
        if !valid_sync || view.status != self.status || view.version != self.version {
            return Err(Error::Invalid);
        }
        Ok(ticket)
    }
}
