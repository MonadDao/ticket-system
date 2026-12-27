-- Run as the deployment owner in the ticket database with a locally generated password hash.
\set ON_ERROR_STOP on
\set bootstrap_username ''
\set bootstrap_hash ''
\getenv bootstrap_username TICKET_PLATFORM_ADMIN_USERNAME
\getenv bootstrap_hash TICKET_PLATFORM_ADMIN_HASH

BEGIN;
SET LOCAL search_path = pg_catalog;
SET LOCAL lock_timeout = '5s';
LOCK TABLE ticket_platform.platform_admins IN SHARE ROW EXCLUSIVE MODE;

SELECT set_config('ticket.bootstrap_username', :'bootstrap_username', true) AS bootstrap_username,
       set_config('ticket.bootstrap_hash', :'bootstrap_hash', true) AS bootstrap_hash
\gset

DO $$
DECLARE
    requested_username text := current_setting('ticket.bootstrap_username');
    requested_hash text := current_setting('ticket.bootstrap_hash');
    existing ticket_platform.platform_admins%ROWTYPE;
    administrator uuid;
BEGIN
    SELECT * INTO existing
    FROM ticket_platform.platform_admins
    WHERE bootstrap;

    IF FOUND THEN
        IF existing.username COLLATE "C" <> requested_username THEN
            RAISE unique_violation USING MESSAGE = 'platform bootstrap already bound';
        END IF;
        IF existing.revoked_at IS NOT NULL THEN
            RAISE insufficient_privilege USING MESSAGE = 'platform bootstrap was revoked';
        END IF;
        RETURN;
    END IF;

    IF EXISTS (SELECT FROM ticket_platform.platform_admins) THEN
        RAISE unique_violation USING MESSAGE = 'platform administrators already exist';
    END IF;

    INSERT INTO ticket_platform.platform_admins (username, password_hash, bootstrap)
    VALUES (requested_username, requested_hash, true)
    RETURNING id INTO administrator;

    INSERT INTO ticket_platform.platform_audit (administrator_id, action, operator)
    VALUES (administrator, 'platform_admin.seeded', SESSION_USER);
END $$;

COMMIT;
\unset bootstrap_username
\unset bootstrap_hash
