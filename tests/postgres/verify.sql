BEGIN;
SET LOCAL app.org_id = '00000000-0000-0000-0000-000000000001';
DO $$
BEGIN
    IF (SELECT array_agg(actor) FROM fixture.admins) IS DISTINCT FROM ARRAY[2] THEN
        RAISE EXCEPTION 'expected exactly the second administrator to remain';
    END IF;
    IF NOT EXISTS (SELECT FROM fixture.tickets WHERE id = 1 AND version = 2 AND status = 'closed')
       OR (SELECT count(*) FROM fixture.events WHERE ticket_id = 1 AND action = 'closed') <> 1 THEN
        RAISE EXCEPTION 'two racing closes must produce one change and one event';
    END IF;
END $$;
COMMIT;
BEGIN;
SET LOCAL app.org_id = '00000000-0000-0000-0000-000000000002';
DO $$ BEGIN
    IF NOT EXISTS (SELECT FROM fixture.tickets WHERE id = 2 AND version = 1 AND status = 'open')
       OR EXISTS (SELECT FROM fixture.events) THEN
        RAISE EXCEPTION 'concurrent actions in A affected B';
    END IF;
END $$;
COMMIT;
