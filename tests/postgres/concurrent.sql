-- pgbench runs one copy per client. Client 0 waits for an actual blocked peer.
BEGIN ISOLATION LEVEL READ COMMITTED;
SET LOCAL app.org_id = '00000000-0000-0000-0000-000000000001';
\if :client_id = 1
    SELECT fixture.wait_for_marker(101);
\endif
SELECT id FROM fixture.organizations WHERE id = current_setting('app.org_id')::uuid FOR UPDATE;
DELETE FROM fixture.admins
 WHERE org_id = current_setting('app.org_id')::uuid AND actor = :client_id + 1
   AND (SELECT count(*) FROM fixture.admins WHERE org_id = current_setting('app.org_id')::uuid) > 1;
\if :client_id = 0
    SELECT pg_advisory_xact_lock(101);
    SELECT fixture.wait_for_contender();
\endif
COMMIT;

BEGIN ISOLATION LEVEL READ COMMITTED;
SET LOCAL app.org_id = '00000000-0000-0000-0000-000000000001';
\if :client_id = 1
    SELECT fixture.wait_for_marker(102);
\endif
WITH changed AS (
    UPDATE fixture.tickets SET status = 'closed', version = version + 1
    WHERE org_id = current_setting('app.org_id')::uuid AND id = 1 AND version = 1 AND status = 'open'
    RETURNING org_id, id
)
INSERT INTO fixture.events SELECT org_id, id, 'closed' FROM changed;
\if :client_id = 0
    SELECT pg_advisory_xact_lock(102);
    SELECT fixture.wait_for_contender();
\endif
COMMIT;
