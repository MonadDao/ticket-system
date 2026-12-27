-- Run as the unprivileged workspace login after migration 0004.
BEGIN;
SET LOCAL ticket_workspace.org_id = '710002';
INSERT INTO ticket_workspace.organizations (org_id, revision, context)
VALUES ('710002', 1, '{"org_id":710002}');
INSERT INTO ticket_workspace.tickets (org_id, ticket_id, data) VALUES
    ('710002', 1, '{"org_id":710002,"id":1}'),
    ('710002', 3, '{"org_id":710002,"id":3}');
INSERT INTO ticket_workspace.relations VALUES ('710002', 1, 3);
COMMIT;

DO $$
BEGIN
    IF EXISTS (SELECT FROM ticket_workspace.organizations)
       OR EXISTS (SELECT FROM ticket_workspace.tickets)
       OR EXISTS (SELECT FROM ticket_workspace.relations) THEN
        RAISE EXCEPTION 'workspace readable outside an organization transaction';
    END IF;
    IF has_any_column_privilege('ticket_workspace.audit', 'SELECT, UPDATE')
       OR has_table_privilege('ticket_workspace.audit', 'DELETE, TRUNCATE')
       OR has_table_privilege('ticket_workspace.tickets', 'DELETE, TRUNCATE')
       OR has_schema_privilege('ticket_workspace', 'CREATE')
       OR has_schema_privilege('ticket_platform', 'USAGE')
       OR has_schema_privilege('ticket_settings', 'USAGE') THEN
        RAISE EXCEPTION 'workspace role has excessive privileges';
    END IF;
END $$;

BEGIN;
SET LOCAL ticket_workspace.org_id = '710001';
INSERT INTO ticket_workspace.organizations (org_id, revision, context)
VALUES ('710001', 1, '{"org_id":710001}');
INSERT INTO ticket_workspace.tickets (org_id, ticket_id, data) VALUES
    ('710001', 1, '{"org_id":710001,"id":1}'),
    ('710001', 2, '{"org_id":710001,"id":2}'),
    ('710001', 18446744073709551615, '{"org_id":710001,"id":18446744073709551615}');
INSERT INTO ticket_workspace.relations VALUES ('710001', 1, 2);
INSERT INTO ticket_workspace.audit
    (org_id, revision, sequence, actor, action, target, related_ticket)
VALUES ('710001', 1, 0, 'admin', 'ticket.link', 1, 2);

DO $$
BEGIN
    IF (SELECT count(*) FROM ticket_workspace.organizations) <> 1
       OR (SELECT count(*) FROM ticket_workspace.tickets) <> 3
       OR (SELECT count(*) FROM ticket_workspace.relations) <> 1 THEN
        RAISE EXCEPTION 'workspace reads escaped the current organization';
    END IF;
    UPDATE ticket_workspace.organizations SET revision = 2 WHERE org_id = '710002';
    IF FOUND THEN RAISE EXCEPTION 'cross-organization update succeeded'; END IF;
    DELETE FROM ticket_workspace.relations WHERE org_id = '710002';
    IF FOUND THEN RAISE EXCEPTION 'cross-organization unlink succeeded'; END IF;
    BEGIN
        INSERT INTO ticket_workspace.tickets VALUES ('710002', 4, '{"org_id":710002,"id":4}');
        RAISE EXCEPTION 'cross-organization ticket insert succeeded';
    EXCEPTION WHEN insufficient_privilege THEN NULL;
    END;
    BEGIN
        INSERT INTO ticket_workspace.audit (org_id, revision, sequence, actor, action, target)
        VALUES ('710002', 1, 1, 'admin', 'ticket.create', 1);
        RAISE EXCEPTION 'cross-organization audit insert succeeded';
    EXCEPTION WHEN insufficient_privilege THEN NULL;
    END;
    BEGIN
        INSERT INTO ticket_workspace.tickets VALUES ('710001', 4, '{"org_id":710002,"id":4}');
        RAISE EXCEPTION 'ticket JSON from another organization accepted';
    EXCEPTION WHEN check_violation THEN NULL;
    END;
    BEGIN
        INSERT INTO ticket_workspace.relations VALUES ('710001', 1, 3);
        RAISE EXCEPTION 'link to a ticket in another organization succeeded';
    EXCEPTION WHEN foreign_key_violation THEN NULL;
    END;
    BEGIN
        INSERT INTO ticket_workspace.relations VALUES ('710001', 1, 1);
        RAISE EXCEPTION 'self-link accepted';
    EXCEPTION WHEN check_violation THEN NULL;
    END;
    BEGIN
        INSERT INTO ticket_workspace.relations VALUES ('710001', 2, 1);
        RAISE EXCEPTION 'reversed link accepted';
    EXCEPTION WHEN check_violation THEN NULL;
    END;
    BEGIN
        INSERT INTO ticket_workspace.relations VALUES ('710001', 1, 2);
        RAISE EXCEPTION 'duplicate link accepted';
    EXCEPTION WHEN unique_violation THEN NULL;
    END;
    BEGIN
        UPDATE ticket_workspace.organizations SET revision = 2 WHERE org_id = '710001';
        DELETE FROM ticket_workspace.relations WHERE org_id = '710001';
        INSERT INTO ticket_workspace.audit (org_id, revision, sequence, actor, action, target)
        VALUES ('710001', 2, 0, 'admin', 'ticket.unlink', 1);
        RAISE EXCEPTION 'unlink audit without related ticket accepted';
    EXCEPTION WHEN check_violation THEN NULL;
    END;
    IF (SELECT revision FROM ticket_workspace.organizations WHERE org_id = '710001') <> 1
       OR NOT EXISTS (SELECT FROM ticket_workspace.relations WHERE org_id = '710001') THEN
        RAISE EXCEPTION 'audit rejection did not roll back revision and unlink';
    END IF;
END $$;
ROLLBACK;

DO $$
BEGIN
    IF EXISTS (SELECT FROM ticket_workspace.tickets) THEN
        RAISE EXCEPTION 'workspace context survived rollback';
    END IF;
END $$;
