-- Test-only contract. Replace the example tables and policies with real migrations
-- once the storage crate exists. Only the temporary cluster owner runs this file.
CREATE ROLE test_app LOGIN NOSUPERUSER NOBYPASSRLS;
CREATE SCHEMA fixture;
GRANT USAGE ON SCHEMA fixture TO test_app;

CREATE TABLE fixture.organizations (id uuid PRIMARY KEY);
CREATE TABLE fixture.admins (
    org_id uuid REFERENCES fixture.organizations,
    actor integer,
    PRIMARY KEY (org_id, actor)
);
CREATE TABLE fixture.tickets (
    org_id uuid REFERENCES fixture.organizations,
    id integer,
    status text NOT NULL,
    version bigint NOT NULL CHECK (version > 0),
    PRIMARY KEY (org_id, id)
);
CREATE TABLE fixture.comments (
    org_id uuid NOT NULL,
    ticket_id integer NOT NULL,
    FOREIGN KEY (org_id, ticket_id) REFERENCES fixture.tickets(org_id, id)
);
CREATE TABLE fixture.events (
    org_id uuid NOT NULL,
    ticket_id integer NOT NULL,
    action text NOT NULL CHECK (action = 'closed'),
    FOREIGN KEY (org_id, ticket_id) REFERENCES fixture.tickets(org_id, id)
);

INSERT INTO fixture.organizations VALUES
    ('00000000-0000-0000-0000-000000000001'),
    ('00000000-0000-0000-0000-000000000002');
INSERT INTO fixture.admins VALUES
    ('00000000-0000-0000-0000-000000000001', 1),
    ('00000000-0000-0000-0000-000000000001', 2);
INSERT INTO fixture.tickets VALUES
    ('00000000-0000-0000-0000-000000000001', 1, 'open', 1),
    ('00000000-0000-0000-0000-000000000002', 2, 'open', 1);

GRANT SELECT, UPDATE ON fixture.organizations TO test_app;
GRANT SELECT, DELETE ON fixture.admins TO test_app;
GRANT SELECT, INSERT, UPDATE ON fixture.tickets TO test_app;
GRANT SELECT, INSERT ON fixture.comments, fixture.events TO test_app;

DO $$
DECLARE
    tbl text;
BEGIN
    FOREACH tbl IN ARRAY ARRAY['admins', 'tickets', 'comments', 'events'] LOOP
        EXECUTE format('ALTER TABLE fixture.%I ENABLE ROW LEVEL SECURITY', tbl);
        EXECUTE format('ALTER TABLE fixture.%I FORCE ROW LEVEL SECURITY', tbl);
        EXECUTE format($policy$
            CREATE POLICY scoped ON fixture.%I TO test_app
            USING (org_id = NULLIF(current_setting('app.org_id', true), '')::uuid)
            WITH CHECK (org_id = NULLIF(current_setting('app.org_id', true), '')::uuid)
        $policy$, tbl);
    END LOOP;
END $$;

-- The first client holds the target row lock before publishing this marker.
-- Poll the lock manager, not a guessed delay. statement_timeout bounds both waits.
CREATE FUNCTION fixture.wait_for_marker(marker integer) RETURNS void
LANGUAGE plpgsql AS $$
BEGIN
    WHILE NOT EXISTS (
        SELECT FROM pg_locks WHERE locktype = 'advisory'
          AND classid = 0 AND objid = marker::oid AND granted
    ) LOOP
        PERFORM pg_sleep(0.01);
    END LOOP;
END $$;

CREATE FUNCTION fixture.wait_for_contender() RETURNS void
LANGUAGE plpgsql AS $$
BEGIN
    WHILE NOT EXISTS (
        SELECT FROM pg_locks WHERE NOT granted
          AND pg_backend_pid() = ANY(pg_blocking_pids(pid))
    ) LOOP
        PERFORM pg_sleep(0.01);
    END LOOP;
END $$;
