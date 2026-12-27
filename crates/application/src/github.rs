//! Organization-local grants and stable project bindings.

use std::collections::BTreeMap;

use crate::{Actor, Admin, Error, Organization, ProjectId, projects::repository_name};

#[derive(Default)]
pub(super) struct Github {
    next_revision: u64,
    repositories: BTreeMap<u64, GithubRepository>,
}

/// Authorized private repository and its current grant revision.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GithubRepository {
    id: u64,
    installation: u64,
    name: String,
    revision: u64,
}

impl GithubRepository {
    /// Immutable GitHub repository ID.
    pub fn id(&self) -> u64 {
        self.id
    }
    /// GitHub App installation which granted access.
    pub fn installation(&self) -> u64 {
        self.installation
    }
    /// Canonical owner and repository used to verify the API response.
    pub fn name(&self) -> &str {
        &self.name
    }
    /// Changes when an installation is authorized again.
    pub fn revision(&self) -> u64 {
        self.revision
    }
}

impl Organization {
    /// Require GitHub App grants for project bindings in this organization.
    pub fn enable_github(&mut self) {
        self.github.get_or_insert_default();
    }

    /// Whether the host configured GitHub App authorization.
    pub fn github_enabled(&self) -> bool {
        self.github.is_some()
    }

    pub(super) fn repository_id(&self, name: Option<&str>) -> Result<Option<u64>, Error> {
        let Some((name, github)) = name.zip(self.github.as_ref()) else {
            return Ok(None);
        };
        github
            .repositories
            .values()
            .find(|r| r.name == name)
            .map(|r| Some(r.id))
            .ok_or(Error::Forbidden)
    }

    /// Resolve a project only while its exact numeric repository and name remain granted.
    pub fn github_binding(&self, project: ProjectId) -> Option<&GithubRepository> {
        let project = self.projects.get(&project)?;
        let grant = self
            .github
            .as_ref()?
            .repositories
            .get(&project.github_repo?)?;
        (project.repository.as_deref() == Some(grant.name())).then_some(grant)
    }

    /// Pick one authorized project with eligible work. Wait during a model configuration write.
    pub fn github_ready(&self) -> Option<(ProjectId, GithubRepository)> {
        if !self.profile.model_updates_ready() {
            return None;
        }
        self.tickets.iter().find_map(|(&id, t)| {
            if !matches!(t.sync, crate::Sync::Pending | crate::Sync::Verify(_))
                || !self.sync_allowed(id)
            {
                return None;
            }
            let project = t.project?;
            Some((project, self.github_binding(project)?.clone()))
        })
    }

    /// Discard a grant after a verified GitHub removal, optionally for specific repositories.
    /// Existing project bindings and approved tickets are retained.
    pub fn revoke_github(&mut self, installation: u64, repositories: Option<&[u64]>) {
        if let Some(github) = &mut self.github {
            let before = github.repositories.len();
            github.repositories.retain(|id, grant| {
                grant.installation != installation
                    || repositories.is_some_and(|ids| !ids.contains(id))
            });
            if github.repositories.len() != before {
                self.record(Actor::IssueWorker, "github.revoke", installation);
            }
        }
    }
}

impl Admin<'_> {
    /// Whether the installation workflow is configured on the current host.
    pub fn github_enabled(&self) -> bool {
        self.0.github_enabled()
    }

    /// Repositories visible to this organization's administrators.
    pub fn github_repositories(&self) -> impl Iterator<Item = &GithubRepository> {
        self.0
            .github
            .iter()
            .flat_map(|github| github.repositories.values())
    }

    /// Current grant for a project, if available.
    pub fn github_binding(&self, project: ProjectId) -> Option<&GithubRepository> {
        self.0.github_binding(project)
    }

    /// Replace the grants for one installation. The host must verify each repository
    /// against the authenticated GitHub user and guard installation ownership.
    ///
    /// ```compile_fail,E0599
    /// use ticket_application::Access;
    /// fn escalate(access: &mut Access<'_>) -> Result<(), ticket_application::Error> {
    ///     access.save_github(1, vec![(2, "owner/repo".to_owned())])
    /// }
    /// ```
    ///
    /// # Errors
    /// Rejects invalid repositories, overlaps with another installation, disabled
    /// integration and revision exhaustion.
    pub fn save_github(
        &mut self,
        installation: u64,
        repositories: Vec<(u64, String)>,
    ) -> Result<(), Error> {
        if installation == 0 || repositories.is_empty() {
            return Err(Error::Invalid);
        }
        let github = self.0.github.as_mut().ok_or(Error::Forbidden)?;
        let revision = github
            .next_revision
            .checked_add(1)
            .ok_or(Error::Unavailable)?;
        let mut grants: BTreeMap<u64, GithubRepository> = BTreeMap::new();
        for (id, name) in repositories {
            let name = repository_name(&name)?.ok_or(Error::Invalid)?;
            if id == 0 || grants.contains_key(&id) || grants.values().any(|r| r.name == name) {
                return Err(Error::Invalid);
            }
            if github
                .repositories
                .values()
                .any(|r| r.installation != installation && (r.id == id || r.name == name))
            {
                return Err(Error::Conflict);
            }
            grants.insert(
                id,
                GithubRepository {
                    id,
                    name,
                    installation,
                    revision,
                },
            );
        }
        github.next_revision = revision;
        github
            .repositories
            .retain(|_, r| r.installation != installation);
        github.repositories.append(&mut grants);
        self.0
            .record(Actor::Admin, "github.authorize", installation);
        Ok(())
    }

    /// Disconnect locally. The host also discards pending authorization for this installation.
    pub fn disconnect_github(&mut self, installation: u64) {
        self.0.revoke_github(installation, None);
        self.0
            .record(Actor::Admin, "github.disconnect", installation);
    }
}
