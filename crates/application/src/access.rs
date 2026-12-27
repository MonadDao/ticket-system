use std::collections::BTreeSet;
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use ticket_auth::{Secret, Verifier};

use crate::{Actor, Error, Organization, ProjectId, QueueId, TokenId, next_id};

/// Independent delegations. There is deliberately no role or token management scope.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// Inspect tickets in the specified queue.
    TicketsRead,
    /// Open tickets.
    TicketsCreate,
    /// Close tickets with an expected version.
    TicketsClose,
    /// Inspect bot routing metadata.
    BotsRead,
    /// Register and suspend bot routes.
    BotsWrite,
    /// Inspect ordinary chat members.
    MembersRead,
    /// Enroll and suspend ordinary chat members.
    MembersWrite,
}

impl Scope {
    /// Wire names used in both the administration form and the API guide.
    pub const ALL: [Self; 7] = [
        Self::TicketsRead,
        Self::TicketsCreate,
        Self::TicketsClose,
        Self::BotsRead,
        Self::BotsWrite,
        Self::MembersRead,
        Self::MembersWrite,
    ];

    /// Stable case-sensitive scope name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::TicketsRead => "tickets:read",
            Self::TicketsCreate => "tickets:create",
            Self::TicketsClose => "tickets:close",
            Self::BotsRead => "bots:read",
            Self::BotsWrite => "bots:write",
            Self::MembersRead => "members:read",
            Self::MembersWrite => "members:write",
        }
    }
}

/// Metadata safe for the administrator to list.
pub struct TokenInfo {
    /// Non-secret lookup ID.
    pub id: TokenId,
    /// Only this queue may be accessed.
    pub queue: QueueId,
    /// Project restriction. A queue credential cannot see any project's tickets.
    pub project: Option<ProjectId>,
    /// Explicit grants.
    pub scopes: BTreeSet<Scope>,
    expires: Instant,
    expires_at: SystemTime,
    revoked: bool,
}

impl TokenInfo {
    /// False at and beyond the expiration instant or after revocation.
    #[must_use]
    pub fn active(&self) -> bool {
        !self.revoked && Instant::now() < self.expires && SystemTime::now() < self.expires_at
    }
}

pub(super) struct Token {
    pub(super) info: TokenInfo,
    verifier: Verifier,
}

const TOKEN_LIFETIME: Duration = Duration::from_secs(30 * 86400);

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct StoredToken {
    id: TokenId,
    queue: QueueId,
    // An absent field must never turn a project credential into a queue credential.
    #[serde(deserialize_with = "Option::deserialize")]
    project: Option<ProjectId>,
    scopes: BTreeSet<Scope>,
    expires_at: SystemTime,
    revoked: bool,
    digest: [u8; 32],
}

impl Token {
    pub(super) fn stored(&self) -> StoredToken {
        StoredToken {
            id: self.info.id,
            queue: self.info.queue,
            project: self.info.project,
            scopes: self.info.scopes.clone(),
            expires_at: self.info.expires_at,
            revoked: self.info.revoked,
            digest: self.verifier.digest(),
        }
    }
}

impl StoredToken {
    pub(super) fn restore(self, org: &Organization) -> Result<Token, Error> {
        let remaining = self
            .expires_at
            .duration_since(SystemTime::now())
            .unwrap_or_default();
        if self.id != TokenId(next_id(org.tokens.len())?)
            || self.scopes.is_empty()
            || !org.queues.contains(&self.queue)
            || remaining > TOKEN_LIFETIME
        {
            return Err(Error::Invalid);
        }
        if let Some(id) = self.project
            && (org.projects.get(&id).is_none_or(|p| p.queue != self.queue)
                || !self.scopes.iter().all(project_scope))
        {
            return Err(Error::Invalid);
        }
        Ok(Token {
            info: TokenInfo {
                id: self.id,
                queue: self.queue,
                project: self.project,
                scopes: self.scopes,
                expires: Instant::now() + remaining,
                expires_at: self.expires_at,
                revoked: self.revoked,
            },
            verifier: Verifier::from_digest(self.digest),
        })
    }
}

fn project_scope(scope: &Scope) -> bool {
    matches!(scope, Scope::TicketsRead | Scope::TicketsCreate)
}

/// One-time response. Never included in the list or audit trail.
pub struct IssuedToken {
    id: TokenId,
    secret: Secret,
}

impl IssuedToken {
    /// Returns the credential for the initial no-store response.
    #[must_use]
    pub fn expose(&self) -> String {
        format!("tkt_{}.{}", self.id.0, self.secret.expose())
    }
}

/// Browser-only administrative capability. A bearer cannot mint new tokens.
///
/// ```
/// use ticket_application::{OrgId, Organization, QueueId, Scope};
/// let (mut org, session) = Organization::provision(OrgId(1), &[QueueId(2)])?;
/// let token = org.admin(session.expose())?.issue(QueueId(2), &[Scope::BotsRead])?;
/// assert_eq!(org.bearer(&token.expose())?.bots()?.len(), 0);
/// # Ok::<(), ticket_application::Error>(())
/// ```
///
/// ```compile_fail,E0599
/// use ticket_application::{Access, QueueId, Scope};
/// fn escalate(api: &mut Access<'_>) {
///     let _result = api.issue(QueueId(2), &[Scope::BotsWrite]);
/// }
/// ```
pub struct Admin<'a>(pub(super) &'a mut Organization);

/// Short-lived, queue-bound authority, exclusively borrowing current state.
///
/// ```compile_fail,E0451
/// use ticket_application::{Access, Actor, Organization, QueueId};
/// fn forge(org: &mut Organization) -> Access<'_> {
///     Access { org, actor: Actor::Admin, queue: QueueId(1) }
/// }
/// ```
pub struct Access<'a> {
    pub(super) org: &'a mut Organization,
    pub(super) actor: Actor,
    pub(super) queue: QueueId,
}

impl Organization {
    pub(super) fn is_admin(&self, cookie: &str) -> bool {
        Instant::now() < self.session_until && self.session.accepts(cookie)
    }

    /// Verifies the browser session. HTTP writes additionally require Origin and CSRF checks.
    ///
    /// # Errors
    /// Returns unauthorized for an expired session or a credential from any other organization.
    pub fn admin(&mut self, cookie: &str) -> Result<Admin<'_>, Error> {
        if !self.is_admin(cookie) {
            return Err(Error::Unauthorized);
        }
        Ok(Admin(self))
    }

    /// Exchanges the initial trusted-host credential for a browser session once.
    /// Keeps the original expiry and invalidates the initial credential and CSRF value.
    ///
    /// # Errors
    /// Rejects an invalid, expired or already claimed credential or unavailable randomness.
    pub fn claim_admin_handoff(&mut self, initial: &str) -> Result<Secret, Error> {
        if self.handoff_claimed || !self.is_admin(initial) {
            return Err(Error::Unauthorized);
        }
        let (session, cookie) = Verifier::issue().map_err(|_| Error::Unavailable)?;
        let (_, csrf) = Verifier::issue().map_err(|_| Error::Unavailable)?;
        self.session = session;
        self.csrf = csrf;
        self.handoff_claimed = true;
        Ok(cookie)
    }

    /// Resolves a management credential inside this organization only.
    ///
    /// # Errors
    /// Malformed, invalid, expired and revoked credentials all fail identically.
    pub fn bearer(&mut self, value: &str) -> Result<Access<'_>, Error> {
        let (number, secret) = value
            .strip_prefix("tkt_")
            .and_then(|s| s.split_once('.'))
            .ok_or(Error::Unauthorized)?;
        let id = TokenId(number.parse().map_err(|_| Error::Unauthorized)?);
        let token = self.tokens.get(&id).ok_or(Error::Unauthorized)?;
        if number != id.0.to_string() || !token.verifier.accepts(secret) || !token.info.active() {
            return Err(Error::Unauthorized);
        }
        let queue = token.info.queue;
        Ok(Access {
            org: self,
            actor: Actor::Token(id),
            queue,
        })
    }
}

impl Admin<'_> {
    /// Opaque synchronizer token for same-origin forms.
    #[must_use]
    pub fn csrf(&self) -> &str {
        self.0.csrf.expose()
    }

    /// Queues delegated by the trusted host.
    pub fn queues(&self) -> impl Iterator<Item = QueueId> + '_ {
        self.0.queues.iter().copied()
    }

    /// Includes inactive records, never bearer secrets.
    pub fn tokens(&self) -> impl Iterator<Item = &TokenInfo> {
        self.0.tokens.values().map(|token| &token.info)
    }

    /// Lists bot configuration across the delegated queues.
    pub fn bots(&self) -> impl Iterator<Item = &crate::Bot> {
        self.0.bots.values()
    }

    /// Lists ordinary chat members, excluding administrator credentials.
    pub fn members(&self) -> impl Iterator<Item = &crate::Member> {
        self.0.members.values()
    }

    /// Selects a queue for the same configuration operations used by the API.
    ///
    /// # Errors
    /// Unknown or undelegated queues are invisible.
    pub fn access(&mut self, queue: QueueId) -> Result<Access<'_>, Error> {
        if !self.0.queues.contains(&queue) {
            return Err(Error::NotFound);
        }
        Ok(Access {
            org: self.0,
            actor: Actor::Admin,
            queue,
        })
    }

    /// Issues a 30-day management credential, storing only its verifier.
    ///
    /// # Errors
    /// Rejects empty grants, invalid queues and unavailable randomness.
    pub fn issue(&mut self, queue: QueueId, scopes: &[Scope]) -> Result<IssuedToken, Error> {
        self.issue_scoped(queue, None, scopes)
    }

    /// Issues a project token for creation or reading. Human review and completion
    /// cannot be delegated to a machine credential.
    ///
    /// # Errors
    /// Rejects an unknown project, administrative scopes, empty grants or entropy failure.
    pub fn issue_project(
        &mut self,
        project: ProjectId,
        scopes: &[Scope],
    ) -> Result<IssuedToken, Error> {
        let queue = self.0.projects.get(&project).ok_or(Error::NotFound)?.queue;
        if !scopes.iter().all(project_scope) {
            return Err(Error::Forbidden);
        }
        self.issue_scoped(queue, Some(project), scopes)
    }

    fn issue_scoped(
        &mut self,
        queue: QueueId,
        project: Option<ProjectId>,
        scopes: &[Scope],
    ) -> Result<IssuedToken, Error> {
        if scopes.is_empty() || !self.0.queues.contains(&queue) {
            return Err(Error::Invalid);
        }
        let (verifier, secret) = Verifier::issue().map_err(|_| Error::Unavailable)?;
        let id = TokenId(next_id(self.0.tokens.len())?);
        let info = TokenInfo {
            id,
            queue,
            project,
            scopes: scopes.iter().copied().collect(),
            expires: Instant::now() + TOKEN_LIFETIME,
            expires_at: SystemTime::now() + TOKEN_LIFETIME,
            revoked: false,
        };
        self.0.tokens.insert(id, Token { info, verifier });
        self.0.record_in(Actor::Admin, "token.issue", id.0, project);
        Ok(IssuedToken { id, secret })
    }

    /// Revokes a token immediately. Repeating the operation adds no second event.
    ///
    /// # Errors
    /// Returns not found for unknown credentials.
    pub fn revoke(&mut self, id: TokenId) -> Result<(), Error> {
        let token = self.0.tokens.get_mut(&id).ok_or(Error::NotFound)?;
        if !token.info.revoked {
            token.info.revoked = true;
            self.0.record(Actor::Admin, "token.revoke", id.0);
        }
        Ok(())
    }
}

impl Access<'_> {
    pub(super) fn project(&self) -> Option<ProjectId> {
        match self.actor {
            Actor::Token(id) => self.org.tokens.get(&id).and_then(|t| t.info.project),
            Actor::Admin | Actor::Member(_) | Actor::IssueWorker | Actor::BotWorker => None,
        }
    }

    pub(super) fn require(&self, scope: Scope) -> Result<(), Error> {
        match self.actor {
            Actor::Admin => Ok(()),
            Actor::Token(id) => {
                let token = self.org.tokens.get(&id).ok_or(Error::Unauthorized)?;
                if !token.info.active() {
                    return Err(Error::Unauthorized);
                }
                if !token.info.scopes.contains(&scope) {
                    return Err(Error::Forbidden);
                }
                Ok(())
            }
            Actor::Member(_) | Actor::IssueWorker | Actor::BotWorker => Err(Error::Forbidden),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OrgId;

    #[test]
    fn expiry_is_exclusive_for_browser_and_machine_access() -> Result<(), Error> {
        let (mut org, session) = Organization::provision(OrgId(1), &[QueueId(1)])?;
        let issued = org
            .admin(session.expose())?
            .issue(QueueId(1), &[Scope::BotsRead])?;
        let value = issued.expose();
        assert!(org.bearer(&value)?.bots()?.is_empty());
        assert!(matches!(
            org.bearer(&format!("{value}a")),
            Err(Error::Unauthorized)
        ));
        org.tokens
            .get_mut(&TokenId(1))
            .ok_or(Error::NotFound)?
            .info
            .expires = Instant::now();
        assert!(matches!(org.bearer(&value), Err(Error::Unauthorized)));
        org.session_until = Instant::now();
        assert!(matches!(
            org.admin(session.expose()),
            Err(Error::Unauthorized)
        ));
        Ok(())
    }
}
