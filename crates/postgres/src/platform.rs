//! Credential lookup and revocable sessions for the separate platform login role.

use sqlx::PgPool;
use ticket_application::Error;

use super::connect_pool;

/// Connection pool for platform authentication. It has no organization privileges.
pub struct PostgresPlatformAuth {
    pool: PgPool,
}

/// An active platform account's credential at the start of a login attempt.
pub struct PlatformCredential {
    hash: String,
    generation: i64,
}

impl PlatformCredential {
    /// Password hash for the authentication service.
    #[must_use]
    pub fn password_hash(&self) -> &str {
        &self.hash
    }
}

impl PostgresPlatformAuth {
    /// Opens a connection pool and verifies the role against the platform schema.
    ///
    /// # Errors
    /// Rejects privileged roles, missing migrations and unavailable connections.
    pub async fn connect(dsn: &str) -> Result<Self, Error> {
        let pool = connect_pool(dsn).await?;
        let restricted: bool = sqlx::query_scalar(
            "SELECT NOT (r.rolsuper OR r.rolbypassrls OR r.rolcreaterole OR r.rolcreatedb OR r.rolreplication)
                AND pg_has_role('ticket_platform_web', 'USAGE')
                AND NOT pg_has_role('ticket_model_app', 'MEMBER')
                AND NOT has_schema_privilege('ticket_platform', 'CREATE')
                AND NOT has_schema_privilege('ticket_settings', 'USAGE')
                AND NOT has_any_column_privilege('ticket_platform.platform_admins', 'INSERT, UPDATE')
                AND NOT has_table_privilege('ticket_platform.platform_admins', 'DELETE, TRUNCATE')
                AND (SELECT count(*) = 2 AND bool_and(NOT pg_has_role(c.relowner, 'MEMBER'))
                     FROM pg_class c
                     WHERE c.oid IN ('ticket_platform.platform_admins'::regclass,
                                     'ticket_platform.platform_sessions'::regclass))
             FROM pg_roles r WHERE r.rolname = current_user",
        )
        .fetch_one(&pool)
        .await
        .map_err(|_| Error::Unavailable)?;
        if !restricted {
            return Err(Error::Forbidden);
        }
        Ok(Self { pool })
    }

    /// Loads the password hash of an active platform administrator.
    ///
    /// # Errors
    /// Returns unavailable when PostgreSQL cannot complete the lookup.
    pub async fn credential(&self, username: &str) -> Result<Option<PlatformCredential>, Error> {
        let row: Option<(String, i64)> = sqlx::query_as(
            "SELECT password_hash, auth_generation FROM ticket_platform.platform_admins
             WHERE username = $1 AND revoked_at IS NULL",
        )
        .bind(username)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| Error::Unavailable)?;
        Ok(row.map(|(hash, generation)| PlatformCredential { hash, generation }))
    }

    /// Creates a session for a verified password and rotates the presented session.
    ///
    /// # Errors
    /// Rejects credentials changed during verification and incomplete writes.
    pub async fn start_session(
        &self,
        username: &str,
        verified: &PlatformCredential,
        digest: &[u8; 32],
        previous: Option<&[u8; 32]>,
    ) -> Result<(), Error> {
        let mut tx = self.pool.begin().await.map_err(|_| Error::Unavailable)?;
        let inserted = sqlx::query(
            "INSERT INTO ticket_platform.platform_sessions
                (digest, administrator_id, auth_generation, expires_at)
             SELECT $1, id, auth_generation, CURRENT_TIMESTAMP + INTERVAL '30 minutes'
             FROM ticket_platform.platform_admins
             WHERE username = $2 AND password_hash = $3 AND auth_generation = $4
               AND revoked_at IS NULL",
        )
        .bind(digest.as_slice())
        .bind(username)
        .bind(&verified.hash)
        .bind(verified.generation)
        .execute(&mut *tx)
        .await
        .map_err(|_| Error::Unavailable)?;
        if inserted.rows_affected() != 1 {
            return Err(Error::Unauthorized);
        }
        sqlx::query(
            "DELETE FROM ticket_platform.platform_sessions
             WHERE expires_at <= CURRENT_TIMESTAMP OR digest = $1",
        )
        .bind(previous.map(|digest| digest.as_slice()))
        .execute(&mut *tx)
        .await
        .map_err(|_| Error::Unavailable)?;
        tx.commit().await.map_err(|_| Error::Unavailable)
    }

    /// Looks up the current platform account behind a valid session digest.
    ///
    /// # Errors
    /// Returns unavailable when PostgreSQL cannot check session validity.
    pub async fn session_username(&self, digest: &[u8; 32]) -> Result<Option<String>, Error> {
        sqlx::query_scalar(
            "SELECT a.username FROM ticket_platform.platform_sessions s
             JOIN ticket_platform.platform_admins a ON a.id = s.administrator_id
             WHERE s.digest = $1 AND s.expires_at > CURRENT_TIMESTAMP
               AND a.revoked_at IS NULL AND s.auth_generation = a.auth_generation",
        )
        .bind(digest.as_slice())
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| Error::Unavailable)
    }

    /// Revokes the exact presented session. Repeating a logout has no additional effect.
    ///
    /// # Errors
    /// Returns unavailable when PostgreSQL cannot confirm revocation.
    pub async fn end_session(&self, digest: &[u8; 32]) -> Result<(), Error> {
        sqlx::query("DELETE FROM ticket_platform.platform_sessions WHERE digest = $1")
            .bind(digest.as_slice())
            .execute(&self.pool)
            .await
            .map_err(|_| Error::Unavailable)?;
        Ok(())
    }
}
