use std::collections::BTreeSet;
use std::time::Instant;
use std::{future::Future, pin::Pin};

use crate::{Actor, Admin, Error, OrgId, Organization};

/// Name of a model in the deployment's catalog.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct ModelName(String);

impl ModelName {
    /// Returns the configured model identifier.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Returns the provider model ID for a DeepSeek model.
    #[must_use]
    pub fn deepseek_id(&self) -> Option<&str> {
        self.0.strip_prefix("deepseek/")
    }
}

impl TryFrom<&str> for ModelName {
    type Error = Error;

    fn try_from(value: &str) -> Result<Self, Error> {
        if value.is_empty()
            || value.len() > 128
            || value.contains("://")
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-._:/".contains(&byte))
            || value.strip_prefix("deepseek/").is_some_and(|id| {
                id.is_empty()
                    || !id
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
            })
        {
            return Err(Error::Invalid);
        }
        Ok(Self(value.to_owned()))
    }
}

/// The organization's opaque DeepSeek credential.
pub struct DeepSeekKey(String);

impl DeepSeekKey {
    /// Provides the credential to trusted storage and inference adapters.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for DeepSeekKey {
    type Error = Error;

    fn try_from(value: String) -> Result<Self, Error> {
        if value.is_empty() || value.len() > 4096 || !value.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(Error::Invalid);
        }
        Ok(Self(value))
    }
}

/// What an organization administrator intends to change.
pub enum ModelChange {
    /// Select an approved model, or use the deployment default.
    Select(Option<ModelName>),
    /// Replace the credential for this organization's external inference.
    ReplaceDeepSeekKey(DeepSeekKey),
}

/// One authorized settings write, bound to the tenant and revision that prepared it.
pub struct ModelUpdate {
    org: OrgId,
    revision: u64,
    valid_until: Instant,
    change: ModelChange,
}

impl ModelUpdate {
    /// Organization authorized for this write.
    #[must_use]
    pub fn org(&self) -> OrgId {
        self.org
    }

    /// Validated operation for the storage adapter.
    #[must_use]
    pub fn change(&self) -> &ModelChange {
        &self.change
    }

    /// Rechecks the authorizing session deadline before the durable write.
    ///
    /// # Errors
    /// Returns unauthorized after the session expires.
    pub fn check_authorization(&self) -> Result<(), Error> {
        if Instant::now() >= self.valid_until {
            return Err(Error::Unauthorized);
        }
        Ok(())
    }
}

/// Durable write boundary for model settings and their audit record.
pub trait ModelSettingsStore: Send + Sync {
    /// Commit the authorized change and its audit event together.
    ///
    /// # Errors
    /// Returns an error if storage cannot confirm the transaction.
    fn save<'a>(
        &'a self,
        update: &'a ModelUpdate,
    ) -> Pin<Box<dyn Future<Output = Result<(), Error>> + Send + 'a>>;
}

/// Initial display name and model permissions supplied by the trusted host.
#[derive(Default)]
pub struct OrganizationProfile {
    name: Option<String>,
    models: BTreeSet<ModelName>,
    issue_model: Option<ModelName>,
    model_revision: u64,
    model_update_pending: bool,
    deepseek_key: Option<DeepSeekKey>,
}

impl OrganizationProfile {
    /// Configures model choices and the organization's initial selection.
    /// An absent selection uses the deployment default.
    ///
    /// # Errors
    /// Rejects blank or invalid display names and selections outside the catalog.
    pub fn new(
        name: Option<&str>,
        models: Vec<ModelName>,
        issue_model: Option<ModelName>,
    ) -> Result<Self, Error> {
        let name = name.map(str::trim);
        if name.is_some_and(|value| {
            value.is_empty() || value.chars().count() > 100 || value.chars().any(char::is_control)
        }) {
            return Err(Error::Invalid);
        }
        let profile = Self {
            name: name.map(str::to_owned),
            models: models.into_iter().collect(),
            issue_model,
            ..Self::default()
        };
        profile.validate_selection(profile.issue_model.as_ref())?;
        Ok(profile)
    }

    fn validate_selection(&self, model: Option<&ModelName>) -> Result<(), Error> {
        if model.is_some_and(|name| !self.models.contains(name)) {
            return Err(Error::Forbidden);
        }
        Ok(())
    }

    /// Restores the organization's credential before the service accepts requests.
    #[must_use]
    pub fn with_deepseek_key(mut self, key: Option<DeepSeekKey>) -> Self {
        self.deepseek_key = key;
        self
    }

    fn allows_deepseek(&self) -> bool {
        self.models
            .iter()
            .any(|model| model.deepseek_id().is_some())
    }

    pub(super) fn external_model_allowed(&self, revision: u64) -> bool {
        self.model_updates_ready() && self.model_revision == revision
    }

    pub(super) fn model_updates_ready(&self) -> bool {
        !self.model_update_pending
    }

    pub(super) fn deepseek_key(&self) -> Option<&DeepSeekKey> {
        self.deepseek_key.as_ref()
    }

    pub(super) fn display_name(&self, id: OrgId) -> String {
        self.name
            .clone()
            .unwrap_or_else(|| format!("组织 {}", id.0))
    }

    pub(super) fn issue_model(&self) -> Option<&ModelName> {
        self.issue_model.as_ref()
    }

    pub(super) fn model_revision(&self) -> u64 {
        self.model_revision
    }
}

impl Organization {
    /// Configured display name, with a numbered label for older configurations.
    #[must_use]
    pub fn display_name(&self) -> String {
        self.profile.display_name(self.id)
    }

    /// Apply the committed write to the running organization.
    ///
    /// # Errors
    /// Rejects an update prepared for another tenant or a superseded revision.
    pub fn apply_model_update(&mut self, update: ModelUpdate) -> Result<(), Error> {
        let profile = &mut self.profile;
        if self.id != update.org
            || profile.model_revision != update.revision
            || !profile.model_update_pending
        {
            return Err(Error::Conflict);
        }
        let action = match update.change {
            ModelChange::Select(model) => {
                let changed = model != profile.issue_model;
                profile.issue_model = model;
                changed.then_some("organization.issue_model")
            }
            ModelChange::ReplaceDeepSeekKey(key) => {
                profile.deepseek_key = Some(key);
                Some("organization.deepseek_key")
            }
        };
        profile.model_update_pending = false;
        if let Some(action) = action {
            self.record(Actor::Admin, action, self.id.0);
        }
        Ok(())
    }
}

impl Admin<'_> {
    /// Display name of the organization this session administers.
    #[must_use]
    pub fn organization_name(&self) -> String {
        self.0.display_name()
    }

    /// Model choices delegated to this organization by the host.
    pub fn models(&self) -> impl ExactSizeIterator<Item = &ModelName> {
        self.0.profile.models.iter()
    }

    /// Model override for Issue deduplication, if one is selected.
    #[must_use]
    pub fn issue_model(&self) -> Option<&ModelName> {
        self.0.profile.issue_model()
    }

    /// Whether the trusted host permits the organization to use DeepSeek.
    #[must_use]
    pub fn allows_deepseek(&self) -> bool {
        self.0.profile.allows_deepseek()
    }

    /// Whether a DeepSeek credential is configured, without exposing the secret.
    #[must_use]
    pub fn deepseek_configured(&self) -> bool {
        self.0.profile.deepseek_key.is_some()
    }

    /// Validate a settings change and suspend external inference until it is applied.
    ///
    /// # Errors
    /// Rejects models outside the catalog and credentials for an undelegated provider.
    ///
    /// ```compile_fail,E0599
    /// use ticket_application::{Access, ModelChange};
    /// fn change_without_admin(api: &mut Access<'_>, change: ModelChange) {
    ///     let _result = api.prepare_model_update(change);
    /// }
    /// ```
    pub fn prepare_model_update(&mut self, change: ModelChange) -> Result<ModelUpdate, Error> {
        let profile = &mut self.0.profile;
        match &change {
            ModelChange::Select(model) => profile.validate_selection(model.as_ref())?,
            ModelChange::ReplaceDeepSeekKey(_) if !profile.allows_deepseek() => {
                return Err(Error::Forbidden);
            }
            ModelChange::ReplaceDeepSeekKey(_) => {}
        }
        profile.model_revision = profile
            .model_revision
            .checked_add(1)
            .ok_or(Error::Unavailable)?;
        profile.model_update_pending = true;
        Ok(ModelUpdate {
            org: self.0.id,
            revision: profile.model_revision,
            valid_until: self.0.session_until,
            change,
        })
    }

    /// Selects a model for newly claimed jobs and audits changes to the selection.
    /// Pass `None` to use the deployment default.
    ///
    /// # Errors
    /// Rejects models outside this organization's catalog.
    ///
    /// ```compile_fail,E0599
    /// use ticket_application::Access;
    /// fn set_model_with_a_management_token(api: &mut Access<'_>) {
    ///     let _result = api.set_issue_model(None);
    /// }
    /// ```
    pub fn set_issue_model(&mut self, model: Option<ModelName>) -> Result<(), Error> {
        if self.0.profile.issue_model != model || self.0.profile.model_update_pending {
            let update = self.prepare_model_update(ModelChange::Select(model))?;
            self.0.apply_model_update(update)?;
        }
        Ok(())
    }
}
