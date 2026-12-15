-- Use one physical connection across commit and rollback, with no owner privileges.
DO $$
BEGIN
    IF current_user <> 'test_app' OR EXISTS (
        SELECT FROM pg_roles WHERE rolname = current_user AND (rolsuper OR rolbypassrls)
    ) THEN RAISE EXCEPTION 'tests require the restricted application role'; END IF;
    IF EXISTS (SELECT FROM fixture.tickets) THEN
        RAISE EXCEPTION 'missing context exposed tickets';
    END IF;
    BEGIN
        INSERT INTO fixture.tickets VALUES ('00000000-0000-0000-0000-000000000001', 3, 'open', 1);
        RAISE EXCEPTION 'insert succeeded without a tenant';
    EXCEPTION WHEN insufficient_privilege THEN NULL;
    END;
END $$;

BEGIN;
SET LOCAL app.org_id = '00000000-0000-0000-0000-000000000001';
DO $$
BEGIN
    IF (SELECT array_agg(id) FROM fixture.tickets) IS DISTINCT FROM ARRAY[1] THEN
        RAISE EXCEPTION 'A must see exactly ticket 1';
    END IF;
    BEGIN
        UPDATE fixture.tickets SET version = 0 WHERE id = 1;
        RAISE EXCEPTION 'accepted a nonpositive ticket version';
    EXCEPTION WHEN check_violation THEN NULL;
    END;
    UPDATE fixture.tickets SET status = 'closed' WHERE id = 2;
    IF FOUND THEN RAISE EXCEPTION 'A modified a ticket in B'; END IF;
    BEGIN
        INSERT INTO fixture.tickets VALUES
            ('00000000-0000-0000-0000-000000000002', 3, 'open', 1);
        RAISE EXCEPTION 'A inserted a ticket in B';
    EXCEPTION WHEN insufficient_privilege THEN NULL;
    END;
    BEGIN
        UPDATE fixture.tickets SET org_id = '00000000-0000-0000-0000-000000000002' WHERE id = 1;
        RAISE EXCEPTION 'A moved a ticket to B';
    EXCEPTION WHEN insufficient_privilege THEN NULL;
    END;
    BEGIN
        INSERT INTO fixture.comments VALUES ('00000000-0000-0000-0000-000000000001', 2);
        RAISE EXCEPTION 'A referenced a ticket in B';
    EXCEPTION WHEN foreign_key_violation THEN NULL;
    END;
    INSERT INTO fixture.comments VALUES ('00000000-0000-0000-0000-000000000001', 1);
    BEGIN
        UPDATE fixture.tickets SET status = 'closed', version = 2 WHERE id = 1;
        IF NOT FOUND THEN RAISE EXCEPTION 'positive control update failed'; END IF;
        -- The table CHECK rejects this action, rolling the update back with the event.
        INSERT INTO fixture.events SELECT org_id, id, 'invalid' FROM fixture.tickets WHERE id = 1;
        RAISE EXCEPTION 'audit failure was not triggered';
    EXCEPTION WHEN check_violation THEN NULL;
    END;
    IF NOT EXISTS (SELECT FROM fixture.tickets WHERE id = 1 AND version = 1 AND status = 'open')
       OR EXISTS (SELECT FROM fixture.events) THEN
        RAISE EXCEPTION 'audit failure did not roll back the change';
    END IF;
END $$;
COMMIT;

DO $$ BEGIN
    IF EXISTS (SELECT FROM fixture.tickets) THEN RAISE EXCEPTION 'tenant leaked after commit'; END IF;
END $$;
BEGIN;
SET LOCAL app.org_id = '00000000-0000-0000-0000-000000000002';
DO $$ BEGIN
    IF (SELECT array_agg(id) FROM fixture.tickets) IS DISTINCT FROM ARRAY[2]
       OR EXISTS (SELECT FROM fixture.comments) THEN
        RAISE EXCEPTION 'B must see exactly ticket 2 and no comments';
    END IF;
END $$;
ROLLBACK;
DO $$ BEGIN
    IF EXISTS (SELECT FROM fixture.tickets) THEN RAISE EXCEPTION 'tenant leaked after rollback'; END IF;
END $$;
