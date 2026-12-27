//! Organization administration and ticket operations shared by chat, API and web.

mod access;
mod board;
mod chat;
mod deployment;
mod github;
mod issues;
mod operations;
mod persistence;
mod profile;
mod projects;
mod relations;
mod workspace;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::time::Instant;

use serde::{Deserialize, Serialize};

pub use access::{Access, Admin, IssuedToken, Scope, TokenInfo};
pub use board::{Board, BoardGroup, BoardTask, BoardTicket, MemberCookie};
pub use chat::{Delivery, Incoming, Platform, Reply};
pub use deployment::{
    Deployment, DeploymentId, DeploymentRun, LinkState, WecomFrame, WecomTraffic,
};
pub use github::GithubRepository;
pub use issues::{IssueJob, Notice, NoticeKind, Sync};
pub use operations::{Bot, Member, TicketView};
pub use persistence::WorkspaceStore;
pub use profile::{
    DeepSeekKey, ModelChange, ModelName, ModelSettingsStore, ModelUpdate, OrganizationProfile,
};
pub use projects::{MemberAction, Project, ProjectId, ProjectRole};
pub use relations::{RelatedTicket, RelationAction};
use ticket_auth::{Secret, Verifier};
pub use ticket_domain::Status;
pub use workspace::WorkspaceData;

/// Organization selected by the server before resolving a credential.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct OrgId(pub u64);

/// Queue within an organization.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct QueueId(pub u64);

/// Installation for a single authorized conversation.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct BotId(pub u64);

/// Ordinary member linked to a platform identity.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct MemberId(pub u64);

/// Organization-local ticket number.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct TicketId(pub u64);

/// Public lookup identifier, insufficient for authentication.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct TokenId(pub u64);

/// Failures do not include request data, identities or secrets.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// Unknown or expired credential.
    Unauthorized,
    /// Operation outside the caller's grant.
    Forbidden,
    /// Resource absent or invisible.
    NotFound,
    /// Invalid input.
    Invalid,
    /// Duplicate binding or stale version.
    Conflict,
    /// Unable to issue credentials or access the service.
    Unavailable,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unauthorized => "unauthorized",
            Self::Forbidden => "forbidden",
            Self::NotFound => "not_found",
            Self::Invalid => "invalid_request",
            Self::Conflict => "conflict",
            Self::Unavailable => "unavailable",
        })
    }
}

impl std::error::Error for Error {}

/// Actor accountable for a committed change. Never taken from a request body.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Actor {
    /// Repository-specific issue synchronizer.
    IssueWorker,
    /// Trusted transport delivering a queued chat notification.
    BotWorker,
    /// Provisioning administrator of this isolated instance.
    Admin,
    /// Machine credential.
    Token(TokenId),
    /// Bound chat member.
    Member(MemberId),
}

/// Metadata only. No message bodies or credential values.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Audit {
    /// Who initiated the operation.
    pub actor: Actor,
    /// Stable operation name.
    pub action: &'static str,
    /// Affected object number in this organization.
    pub target: u64,
    /// Project boundary at the time of the change, if applicable.
    pub project: Option<ProjectId>,
    /// Other organization-local ticket for a relation change.
    pub related_ticket: Option<TicketId>,
}

/// Tenant working set. The serving host uses [Self::transact] to publish
/// changes only after the corresponding database commit.
pub struct Organization {
    id: OrgId,
    persistence: Option<persistence::Persistence>,
    profile: OrganizationProfile,
    queues: BTreeSet<QueueId>,
    session: Verifier,
    session_until: Instant,
    handoff_claimed: bool,
    csrf: Secret,
    member_sessions: BTreeMap<MemberId, board::MemberSession>,
    tokens: BTreeMap<TokenId, access::Token>,
    deployments: BTreeMap<DeploymentId, Deployment>,
    managed_bots: bool,
    bots: BTreeMap<BotId, Bot>,
    members: BTreeMap<MemberId, Member>,
    projects: BTreeMap<ProjectId, Project>,
    github: Option<github::Github>,
    tickets: BTreeMap<TicketId, operations::Ticket>,
    relations: BTreeMap<TicketId, relations::Relations>,
    receipts: BTreeMap<(BotId, String), (MemberId, TicketId)>,
    api_receipts: BTreeMap<(TokenId, String), TicketId>,
    pending: BTreeMap<TicketId, Delivery>,
    notices: BTreeMap<(TicketId, MemberId), Notice>,
    audit: Vec<Audit>,
}

impl Organization {
    /// Creates a new, empty organization and its initial administrator session.
    /// The trusted host supplies the queues this administrator may delegate.
    /// There is no HTTP endpoint for this operation.
    ///
    /// # Errors
    /// Rejects empty or zero identifiers and unavailable system randomness.
    pub fn provision(id: OrgId, queues: &[QueueId]) -> Result<(Self, Secret), Error> {
        Self::provision_with_profile(id, queues, OrganizationProfile::default())
    }

    /// Provisions an organization with display and model settings from the trusted host.
    ///
    /// # Errors
    /// Rejects empty or zero identifiers and unavailable system randomness.
    pub fn provision_with_profile(
        id: OrgId,
        queues: &[QueueId],
        profile: OrganizationProfile,
    ) -> Result<(Self, Secret), Error> {
        if id.0 == 0 || queues.is_empty() || queues.contains(&QueueId(0)) {
            return Err(Error::Invalid);
        }
        let (session, cookie) = Verifier::issue().map_err(|_| Error::Unavailable)?;
        let (_, csrf) = Verifier::issue().map_err(|_| Error::Unavailable)?;
        let org = Self {
            id,
            persistence: None,
            profile,
            queues: queues.iter().copied().collect(),
            session,
            session_until: Instant::now() + std::time::Duration::from_secs(1800),
            handoff_claimed: false,
            csrf,
            member_sessions: BTreeMap::new(),
            tokens: BTreeMap::new(),
            deployments: BTreeMap::new(),
            managed_bots: false,
            bots: BTreeMap::new(),
            members: BTreeMap::new(),
            projects: BTreeMap::new(),
            github: None,
            tickets: BTreeMap::new(),
            relations: BTreeMap::new(),
            receipts: BTreeMap::new(),
            api_receipts: BTreeMap::new(),
            pending: BTreeMap::new(),
            notices: BTreeMap::new(),
            audit: Vec::new(),
        };
        Ok((org, cookie))
    }

    /// Returns this instance's tenant key.
    #[must_use]
    pub fn id(&self) -> OrgId {
        self.id
    }

    /// Committed events for the trusted host.
    #[must_use]
    pub fn audit(&self) -> &[Audit] {
        &self.audit
    }

    fn record(&mut self, actor: Actor, action: &'static str, target: u64) {
        self.record_in(actor, action, target, None);
    }

    fn record_in(
        &mut self,
        actor: Actor,
        action: &'static str,
        target: u64,
        project: Option<ProjectId>,
    ) {
        self.audit.push(Audit {
            actor,
            action,
            target,
            project,
            related_ticket: None,
        });
    }
}

// Records are never physically removed. IDs cannot be reassigned after revocation.
fn next_id(count: usize) -> Result<u64, Error> {
    u64::try_from(count)
        .ok()
        .and_then(|v| v.checked_add(1))
        .ok_or(Error::Unavailable)
}
