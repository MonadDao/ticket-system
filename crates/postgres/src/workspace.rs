//! Organization-local snapshots, ticket rows, undirected relations and audit metadata.

use sqlx::{PgConnection, PgPool};
use ticket_application::{Actor, Audit, Error, OrgId, WorkspaceData};

use super::connect_pool;

/// Restricted storage for the ticket workspace of each provisioned organization.
pub struct PostgresWorkspace {
    pool: PgPool,
}

impl PostgresWorkspace {
    /// Open a pool with transaction-local tenant isolation and append-only audit access.
    ///
    /// # Errors
    /// Rejects invalid connection options, privileged roles, missing migrations and outages.
    pub async fn connect(url: &str) -> Result<Self, Error> {
        let pool = connect_pool(url).await?;
        let restricted: bool = sqlx::query_scalar(
            "SELECT NOT (r.rolsuper OR r.rolbypassrls OR r.rolcreaterole OR r.rolcreatedb OR r.rolreplication)
                AND pg_has_role('ticket_workspace_app', 'USAGE')
                AND NOT has_schema_privilege('ticket_workspace', 'CREATE')
                AND NOT EXISTS (SELECT FROM pg_namespace
                                WHERE nspname IN ('ticket_settings', 'ticket_platform')
                                  AND has_schema_privilege(oid, 'USAGE'))
                AND NOT has_any_column_privilege('ticket_workspace.audit', 'SELECT, UPDATE')
                AND NOT has_table_privilege('ticket_workspace.audit', 'DELETE, TRUNCATE')
                AND (SELECT count(*) = 4 AND bool_and(
                         c.relrowsecurity AND c.relforcerowsecurity
                         AND NOT pg_has_role(c.relowner, 'MEMBER'))
                     FROM pg_class c
                     WHERE c.oid IN ('ticket_workspace.organizations'::regclass,
                                     'ticket_workspace.tickets'::regclass,
                                     'ticket_workspace.relations'::regclass,
                                     'ticket_workspace.audit'::regclass))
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

    /// Read the context, tickets in numeric order and canonical links from one snapshot.
    /// An organization that has never been saved returns `None`.
    ///
    /// # Errors
    /// Returns unavailable on storage failures or invalid identifiers.
    pub async fn load(&self, org: OrgId) -> Result<Option<(i64, WorkspaceData)>, Error> {
        let id = org.0.to_string();
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .await
            .map_err(|_| Error::Unavailable)?;
        scope(&mut tx, &id).await?;
        let row: Option<(i64, String, String)> = sqlx::query_as(
            "SELECT revision, context::text,
                    (SELECT COALESCE(json_agg(data ORDER BY ticket_id)::text, '[]')
                     FROM ticket_workspace.tickets WHERE org_id = $1)
             FROM ticket_workspace.organizations WHERE org_id = $1",
        )
        .bind(&id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| Error::Unavailable)?;
        let Some((revision, context, tickets)) = row else {
            tx.commit().await.map_err(|_| Error::Unavailable)?;
            return Ok(None);
        };
        let pairs: Vec<(String, String)> = sqlx::query_as(
            "SELECT lower_id::text, higher_id::text
             FROM ticket_workspace.relations r WHERE r.org_id = $1
             ORDER BY r.lower_id, r.higher_id",
        )
        .bind(&id)
        .fetch_all(&mut *tx)
        .await
        .map_err(|_| Error::Unavailable)?;
        let mut relations = Vec::with_capacity(pairs.len());
        for (lower, higher) in pairs {
            relations.push((
                lower.parse().map_err(|_| Error::Unavailable)?,
                higher.parse().map_err(|_| Error::Unavailable)?,
            ));
        }
        tx.commit().await.map_err(|_| Error::Unavailable)?;
        let data = WorkspaceData {
            context,
            tickets,
            relations,
        };
        Ok(Some((revision, data)))
    }

    /// Check that the stored revision still matches the caller's in-memory workspace.
    ///
    /// # Errors
    /// Returns conflict for an absent or changed workspace and unavailable on storage failure.
    pub async fn check_revision(&self, org: OrgId, expected: i64) -> Result<(), Error> {
        let id = org.0.to_string();
        let mut tx = self.pool.begin().await.map_err(|_| Error::Unavailable)?;
        scope(&mut tx, &id).await?;
        let current: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM ticket_workspace.organizations
                            WHERE org_id = $1 AND revision = $2)",
        )
        .bind(&id)
        .bind(expected)
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| Error::Unavailable)?;
        tx.commit().await.map_err(|_| Error::Unavailable)?;
        if !current {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    /// Commit one complete workspace and only its new audit events. Expected revision zero
    /// initializes the organization. The revision comparison serializes competing writers.
    ///
    /// # Errors
    /// Returns conflict for a stale revision. Invalid snapshots, omitted tickets, failed
    /// audit inserts and other storage failures return unavailable.
    pub async fn save(
        &self,
        org: OrgId,
        expected: i64,
        data: &WorkspaceData,
        audit: &[Audit],
    ) -> Result<i64, Error> {
        let id = org.0.to_string();
        let mut tx = self.pool.begin().await.map_err(|_| Error::Unavailable)?;
        scope(&mut tx, &id).await?;
        let revision: i64 = if expected == 0 {
            sqlx::query_scalar(
                "INSERT INTO ticket_workspace.organizations (org_id, revision, context)
                 VALUES ($1, 1, $2::text::jsonb)
                 ON CONFLICT (org_id) DO NOTHING RETURNING revision",
            )
            .bind(&id)
            .bind(&data.context)
            .fetch_optional(&mut *tx)
            .await
        } else {
            sqlx::query_scalar(
                "UPDATE ticket_workspace.organizations
                 SET revision = revision + 1, context = $3::text::jsonb
                 WHERE org_id = $1 AND revision = $2 RETURNING revision",
            )
            .bind(&id)
            .bind(expected)
            .bind(&data.context)
            .fetch_optional(&mut *tx)
            .await
        }
        .map_err(|_| Error::Unavailable)?
        .ok_or(Error::Conflict)?;
        save_tickets(&mut tx, &id, &data.tickets).await?;
        save_relations(&mut tx, &id, &data.relations).await?;
        append_audit(&mut tx, &id, revision, audit).await?;
        tx.commit().await.map_err(|_| Error::Unavailable)?;
        Ok(revision)
    }
}

async fn scope(conn: &mut PgConnection, id: &str) -> Result<(), Error> {
    sqlx::query(
        "SELECT set_config('ticket_workspace.org_id', $1, true),
                set_config('statement_timeout', '5s', true)",
    )
    .bind(id)
    .execute(conn)
    .await
    .map_err(|_| Error::Unavailable)?;
    Ok(())
}

async fn save_tickets(conn: &mut PgConnection, id: &str, tickets: &str) -> Result<(), Error> {
    // Ticket IDs are never reused. Reject partial snapshots rather than retaining
    // untracked rows which would change the meaning of a later restore.
    let complete: bool = sqlx::query_scalar(
        "WITH incoming AS (
             SELECT (data->>'id')::numeric AS ticket_id, data
             FROM jsonb_array_elements($2::text::jsonb) AS items(data)
         ), saved AS (
             INSERT INTO ticket_workspace.tickets AS t (org_id, ticket_id, data)
             SELECT $1, ticket_id, data FROM incoming
             ON CONFLICT (org_id, ticket_id) DO UPDATE SET data = EXCLUDED.data
             WHERE t.org_id = $1 AND t.data IS DISTINCT FROM EXCLUDED.data
         )
         SELECT NOT EXISTS (
             SELECT ticket_id FROM ticket_workspace.tickets WHERE org_id = $1
             EXCEPT SELECT ticket_id FROM incoming
         )",
    )
    .bind(id)
    .bind(tickets)
    .fetch_one(conn)
    .await
    .map_err(|_| Error::Unavailable)?;
    if !complete {
        return Err(Error::Unavailable);
    }
    Ok(())
}

async fn save_relations(
    conn: &mut PgConnection,
    id: &str,
    relations: &[(u64, u64)],
) -> Result<(), Error> {
    if !relations.is_sorted_by(|a, b| a < b) {
        return Err(Error::Unavailable);
    }
    let (lower, higher): (Vec<_>, Vec<_>) = relations
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .unzip();
    sqlx::query(
        "WITH incoming AS (
             SELECT a::numeric AS lower_id, b::numeric AS higher_id
             FROM unnest($2::text[], $3::text[]) AS pairs(a, b)
         ), removed AS (
             DELETE FROM ticket_workspace.relations r WHERE r.org_id = $1
               AND NOT EXISTS (SELECT FROM incoming i
                               WHERE (i.lower_id, i.higher_id) = (r.lower_id, r.higher_id))
         )
         INSERT INTO ticket_workspace.relations (org_id, lower_id, higher_id)
         SELECT $1, lower_id, higher_id FROM incoming
         ON CONFLICT (org_id, lower_id, higher_id) DO NOTHING",
    )
    .bind(id)
    .bind(lower)
    .bind(higher)
    .execute(conn)
    .await
    .map_err(|_| Error::Unavailable)?;
    Ok(())
}

async fn append_audit(
    conn: &mut PgConnection,
    id: &str,
    revision: i64,
    audit: &[Audit],
) -> Result<(), Error> {
    for (sequence, event) in audit.iter().enumerate() {
        let (actor, actor_id) = match event.actor {
            Actor::Admin => ("admin", None),
            Actor::Member(member) => ("member", Some(member.0)),
            Actor::Token(token) => ("token", Some(token.0)),
            Actor::IssueWorker => ("issue_worker", None),
            Actor::BotWorker => ("bot_worker", None),
        };
        sqlx::query(
            "INSERT INTO ticket_workspace.audit
                (org_id, revision, sequence, actor, actor_id, action, target, project_id, related_ticket)
             VALUES ($1, $2, $3, $4, $5::text::numeric, $6, $7::text::numeric,
                     $8::text::numeric, $9::text::numeric)",
        )
        .bind(id)
        .bind(revision)
        .bind(i64::try_from(sequence).map_err(|_| Error::Unavailable)?)
        .bind(actor)
        .bind(actor_id.map(|value| value.to_string()))
        .bind(event.action)
        .bind(event.target.to_string())
        .bind(event.project.map(|project| project.0.to_string()))
        .bind(event.related_ticket.map(|ticket| ticket.0.to_string()))
        .execute(&mut *conn)
        .await
        .map_err(|_| Error::Unavailable)?;
    }
    Ok(())
}
