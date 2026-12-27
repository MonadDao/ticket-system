//! PostgreSQL storage for organization workspaces, model settings and platform login.

use std::{future::Future, pin::Pin, str::FromStr, time::Duration};

use ring::{
    aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey},
    rand::{SecureRandom, SystemRandom},
};
use sqlx::{
    ConnectOptions, PgPool, Postgres, Transaction,
    postgres::{PgConnectOptions, PgPoolOptions, PgSslMode},
};
use ticket_application::{
    DeepSeekKey, Error, ModelChange, ModelName, ModelSettingsStore, ModelUpdate, OrgId,
};

mod platform;
mod workspace;

pub use platform::{PlatformCredential, PostgresPlatformAuth};
pub use workspace::PostgresWorkspace;

async fn connect_pool(dsn: &str) -> Result<PgPool, Error> {
    let options = PgConnectOptions::from_str(dsn).map_err(|_| Error::Invalid)?;
    let ssl = if options.get_socket().is_some() {
        PgSslMode::Disable
    } else {
        PgSslMode::VerifyFull
    };
    PgPoolOptions::new()
        .acquire_timeout(Duration::from_secs(5))
        .max_connections(5)
        .connect_with(options.ssl_mode(ssl).disable_statement_logging())
        .await
        .map_err(|_| Error::Unavailable)
}

/// Restricted runtime connection pool and optional deployment encryption key.
pub struct PostgresModels {
    pool: PgPool,
    encryption: Option<LessSafeKey>,
}

/// The selection and credential loaded for a trusted startup organization.
pub struct StoredModelSettings {
    /// Models delegated to the organization by the host.
    pub catalog: Vec<ModelName>,
    /// Selection persisted for the organization.
    pub model: Option<ModelName>,
    /// Credential for the organization's inference worker.
    pub deepseek_key: Option<DeepSeekKey>,
}

impl PostgresModels {
    /// Connect using the restricted role. TCP connections require verified TLS.
    ///
    /// # Errors
    /// Rejects invalid options, privileged roles, a missing schema or a failed connection.
    pub async fn connect(dsn: &str, key: Option<&[u8; 32]>) -> Result<Self, Error> {
        let pool = connect_pool(dsn).await?;
        let restricted: bool = sqlx::query_scalar(
            "SELECT NOT (r.rolsuper OR r.rolbypassrls OR r.rolcreaterole OR r.rolcreatedb)
                AND pg_has_role('ticket_model_app', 'USAGE')
                AND NOT has_schema_privilege('ticket_settings', 'CREATE')
                AND (SELECT count(*) = 2 AND bool_and(
                         c.relrowsecurity AND c.relforcerowsecurity
                         AND NOT pg_has_role(c.relowner, 'MEMBER'))
                     FROM pg_class c
                     WHERE c.oid IN ('ticket_settings.models'::regclass,
                                     'ticket_settings.model_audit'::regclass))
             FROM pg_roles r WHERE r.rolname = current_user",
        )
        .fetch_one(&pool)
        .await
        .map_err(|_| Error::Unavailable)?;
        if !restricted {
            return Err(Error::Forbidden);
        }
        let encryption = key
            .map(|bytes| UnboundKey::new(&AES_256_GCM, bytes).map(LessSafeKey::new))
            .transpose()
            .map_err(|_| Error::Invalid)?;
        Ok(Self { pool, encryption })
    }

    /// Whether the host supplied the key needed to store external credentials.
    #[must_use]
    pub fn supports_deepseek(&self) -> bool {
        self.encryption.is_some()
    }

    /// Restore choices and credentials. A supplied host catalog replaces stored grants.
    ///
    /// # Errors
    /// Rejects unavailable storage, invalid stored values or credentials that cannot be decrypted.
    pub async fn restore(
        &self,
        org: OrgId,
        catalog: Option<&[ModelName]>,
        model: Option<&ModelName>,
        key: Option<&DeepSeekKey>,
    ) -> Result<StoredModelSettings, Error> {
        let id = org.0.to_string();
        let mut tx = self.tenant(&id).await?;
        let catalog =
            catalog.map(|models| models.iter().map(ModelName::as_str).collect::<Vec<_>>());
        let sealed = key.map(|key| self.seal(org, key)).transpose()?;
        sqlx::query(
            "INSERT INTO ticket_settings.models (org_id, model_catalog, model, deepseek_key)
             VALUES ($1, COALESCE($2, ARRAY[]::text[]), $3, $4)
             ON CONFLICT (org_id) DO NOTHING",
        )
        .bind(&id)
        .bind(catalog.as_deref())
        .bind(model.map(ModelName::as_str))
        .bind(sealed)
        .execute(&mut *tx)
        .await
        .map_err(|_| Error::Unavailable)?;
        if let Some(catalog) = catalog {
            sqlx::query(
                "WITH changed AS (
                    UPDATE ticket_settings.models
                    SET model_catalog = $2, model = CASE WHEN model = ANY($2) THEN model END
                    WHERE org_id = $1 AND model_catalog IS DISTINCT FROM $2
                    RETURNING org_id
                 )
                 INSERT INTO ticket_settings.model_audit (org_id, action)
                 SELECT org_id, 'catalog.replace' FROM changed",
            )
            .bind(&id)
            .bind(catalog)
            .execute(&mut *tx)
            .await
            .map_err(|_| Error::Unavailable)?;
        }
        let (catalog, model, key): (Vec<String>, Option<String>, Option<Vec<u8>>) = sqlx::query_as(
            "SELECT model_catalog, model, deepseek_key FROM ticket_settings.models WHERE org_id = $1",
        )
        .bind(&id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| Error::Unavailable)?;
        let catalog = catalog
            .iter()
            .map(|name| ModelName::try_from(name.as_str()))
            .collect::<Result<Vec<_>, _>>()?;
        let deepseek_key = if catalog.iter().any(|model| model.deepseek_id().is_some()) {
            key.map(|key| self.open(org, &key)).transpose()?
        } else {
            None
        };
        let settings = StoredModelSettings {
            catalog,
            model: model.as_deref().map(ModelName::try_from).transpose()?,
            deepseek_key,
        };
        tx.commit().await.map_err(|_| Error::Unavailable)?;
        Ok(settings)
    }

    async fn tenant(&self, id: &str) -> Result<Transaction<'_, Postgres>, Error> {
        let mut tx = self.pool.begin().await.map_err(|_| Error::Unavailable)?;
        sqlx::query(
            "SELECT set_config('ticket_settings.org_id', $1, true),
                    set_config('statement_timeout', '5s', true)",
        )
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(|_| Error::Unavailable)?;
        Ok(tx)
    }

    async fn save_update(&self, update: &ModelUpdate) -> Result<(), Error> {
        let id = update.org().0.to_string();
        let mut tx = self.tenant(&id).await?;
        let current: Option<String> = sqlx::query_scalar(
            "SELECT model FROM ticket_settings.models WHERE org_id = $1 FOR UPDATE",
        )
        .bind(&id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| Error::Unavailable)?;
        update.check_authorization()?;
        let (action, before, after) = match update.change() {
            ModelChange::Select(model) => {
                let next = model.as_ref().map(ModelName::as_str);
                if current.as_deref() == next {
                    return tx.commit().await.map_err(|_| Error::Unavailable);
                }
                sqlx::query("UPDATE ticket_settings.models SET model = $2 WHERE org_id = $1")
                    .bind(&id)
                    .bind(next)
                    .execute(&mut *tx)
                    .await
                    .map_err(|_| Error::Unavailable)?;
                ("model.select", current.as_deref(), next)
            }
            ModelChange::ReplaceDeepSeekKey(key) => {
                let sealed = self.seal(update.org(), key)?;
                sqlx::query(
                    "UPDATE ticket_settings.models SET deepseek_key = $2 WHERE org_id = $1",
                )
                .bind(&id)
                .bind(sealed)
                .execute(&mut *tx)
                .await
                .map_err(|_| Error::Unavailable)?;
                ("key.replace", None, None)
            }
        };
        sqlx::query(
            "INSERT INTO ticket_settings.model_audit (org_id, action, previous_model, new_model)
             VALUES ($1, $2, $3, $4)",
        )
        .bind(&id)
        .bind(action)
        .bind(before)
        .bind(after)
        .execute(&mut *tx)
        .await
        .map_err(|_| Error::Unavailable)?;
        tx.commit().await.map_err(|_| Error::Unavailable)
    }

    fn seal(&self, org: OrgId, value: &DeepSeekKey) -> Result<Vec<u8>, Error> {
        let key = self.encryption.as_ref().ok_or(Error::Unavailable)?;
        let mut nonce = [0; NONCE_LEN];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| Error::Unavailable)?;
        let mut encrypted = value.expose().as_bytes().to_vec();
        key.seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(org.0.to_be_bytes()),
            &mut encrypted,
        )
        .map_err(|_| Error::Unavailable)?;
        Ok([nonce.as_slice(), encrypted.as_slice()].concat())
    }

    fn open(&self, org: OrgId, value: &[u8]) -> Result<DeepSeekKey, Error> {
        let key = self.encryption.as_ref().ok_or(Error::Unavailable)?;
        let (nonce, ciphertext) = value
            .split_first_chunk::<NONCE_LEN>()
            .ok_or(Error::Invalid)?;
        let mut data = ciphertext.to_vec();
        let plaintext = key
            .open_in_place(
                Nonce::assume_unique_for_key(*nonce),
                Aad::from(org.0.to_be_bytes()),
                &mut data,
            )
            .map_err(|_| Error::Unavailable)?;
        let len = plaintext.len();
        data.truncate(len);
        DeepSeekKey::try_from(String::from_utf8(data).map_err(|_| Error::Invalid)?)
    }
}

impl ModelSettingsStore for PostgresModels {
    fn save<'a>(
        &'a self,
        update: &'a ModelUpdate,
    ) -> Pin<Box<dyn Future<Output = Result<(), Error>> + Send + 'a>> {
        Box::pin(self.save_update(update))
    }
}
