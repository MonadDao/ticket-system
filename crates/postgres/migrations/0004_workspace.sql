CREATE SCHEMA ticket_workspace;
REVOKE ALL ON SCHEMA ticket_workspace FROM PUBLIC;
GRANT USAGE ON SCHEMA ticket_workspace TO ticket_workspace_app;

-- Keep the full unsigned ID range without rounding fractional inputs.
CREATE DOMAIN ticket_workspace.object_id AS numeric
    CHECK (VALUE BETWEEN 1 AND 18446744073709551615 AND scale(VALUE) = 0);

CREATE TABLE ticket_workspace.organizations (
    org_id text PRIMARY KEY CHECK (
        org_id ~ '^[1-9][0-9]{0,19}$' AND org_id::numeric <= 18446744073709551615
    ),
    revision bigint NOT NULL CHECK (revision > 0),
    context jsonb NOT NULL CHECK (
        jsonb_typeof(context) = 'object' AND context ? 'org_id'
        AND jsonb_typeof(context->'org_id') = 'number' AND context->>'org_id' = org_id
    )
);

CREATE TABLE ticket_workspace.tickets (
    org_id text NOT NULL REFERENCES ticket_workspace.organizations (org_id),
    ticket_id ticket_workspace.object_id NOT NULL,
    data jsonb NOT NULL CHECK (
        jsonb_typeof(data) = 'object' AND data ? 'org_id' AND data ? 'id'
        AND jsonb_typeof(data->'org_id') = 'number' AND data->>'org_id' = org_id
        AND jsonb_typeof(data->'id') = 'number' AND data->>'id' = ticket_id::text
    ),
    PRIMARY KEY (org_id, ticket_id)
);

CREATE TABLE ticket_workspace.relations (
    org_id text NOT NULL,
    lower_id ticket_workspace.object_id NOT NULL,
    higher_id ticket_workspace.object_id NOT NULL,
    PRIMARY KEY (org_id, lower_id, higher_id),
    CHECK (lower_id < higher_id),
    FOREIGN KEY (org_id, lower_id) REFERENCES ticket_workspace.tickets (org_id, ticket_id),
    FOREIGN KEY (org_id, higher_id) REFERENCES ticket_workspace.tickets (org_id, ticket_id)
);

CREATE TABLE ticket_workspace.audit (
    org_id text NOT NULL REFERENCES ticket_workspace.organizations (org_id),
    revision bigint NOT NULL CHECK (revision > 0),
    sequence bigint NOT NULL CHECK (sequence >= 0),
    actor text NOT NULL CHECK (actor IN ('admin', 'member', 'token', 'issue_worker', 'bot_worker')),
    actor_id ticket_workspace.object_id,
    action text NOT NULL CHECK (length(action) BETWEEN 1 AND 80),
    target ticket_workspace.object_id NOT NULL,
    project_id ticket_workspace.object_id,
    related_ticket ticket_workspace.object_id,
    recorded_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (org_id, revision, sequence),
    CHECK ((actor IN ('member', 'token')) = (actor_id IS NOT NULL)),
    CHECK ((action IN ('ticket.link', 'ticket.unlink')) = (related_ticket IS NOT NULL)),
    CHECK (target <> related_ticket),
    FOREIGN KEY (org_id, related_ticket) REFERENCES ticket_workspace.tickets (org_id, ticket_id)
);

ALTER TABLE ticket_workspace.organizations ENABLE ROW LEVEL SECURITY;
ALTER TABLE ticket_workspace.organizations FORCE ROW LEVEL SECURITY;
CREATE POLICY scoped ON ticket_workspace.organizations TO ticket_workspace_app
    USING (org_id = current_setting('ticket_workspace.org_id', true))
    WITH CHECK (org_id = current_setting('ticket_workspace.org_id', true));

ALTER TABLE ticket_workspace.tickets ENABLE ROW LEVEL SECURITY;
ALTER TABLE ticket_workspace.tickets FORCE ROW LEVEL SECURITY;
CREATE POLICY scoped ON ticket_workspace.tickets TO ticket_workspace_app
    USING (org_id = current_setting('ticket_workspace.org_id', true))
    WITH CHECK (org_id = current_setting('ticket_workspace.org_id', true));

ALTER TABLE ticket_workspace.relations ENABLE ROW LEVEL SECURITY;
ALTER TABLE ticket_workspace.relations FORCE ROW LEVEL SECURITY;
CREATE POLICY scoped ON ticket_workspace.relations TO ticket_workspace_app
    USING (org_id = current_setting('ticket_workspace.org_id', true))
    WITH CHECK (org_id = current_setting('ticket_workspace.org_id', true));

ALTER TABLE ticket_workspace.audit ENABLE ROW LEVEL SECURITY;
ALTER TABLE ticket_workspace.audit FORCE ROW LEVEL SECURITY;
CREATE POLICY append_audit ON ticket_workspace.audit FOR INSERT TO ticket_workspace_app
    WITH CHECK (org_id = current_setting('ticket_workspace.org_id', true)
        AND EXISTS (SELECT FROM ticket_workspace.organizations o
                    WHERE o.org_id = audit.org_id AND o.revision = audit.revision));

REVOKE ALL ON ALL TABLES IN SCHEMA ticket_workspace FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE (revision, context) ON ticket_workspace.organizations TO ticket_workspace_app;
GRANT SELECT, INSERT, UPDATE (data) ON ticket_workspace.tickets TO ticket_workspace_app;
GRANT SELECT, INSERT, DELETE ON ticket_workspace.relations TO ticket_workspace_app;
GRANT INSERT (org_id, revision, sequence, actor, actor_id, action, target, project_id, related_ticket)
    ON ticket_workspace.audit TO ticket_workspace_app;
