DO $$
BEGIN
    IF current_user <> 'ticket_model_app' OR EXISTS (SELECT FROM ticket_settings.models) THEN
        RAISE EXCEPTION 'runtime role can read settings without a tenant';
    END IF;

    BEGIN
        PERFORM id FROM ticket_platform.platform_admins;
        RAISE EXCEPTION 'model runtime read a platform account';
    EXCEPTION WHEN insufficient_privilege THEN NULL;
    END;

    BEGIN
        INSERT INTO ticket_platform.platform_admins (username, password_hash)
        VALUES ('synthetic-model-user',
            '$argon2id$v=19$m=19456,t=2,p=1$AAAAAAAAAAAAAAAAAAAAAA$AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA');
        RAISE EXCEPTION 'model runtime granted a platform role';
    EXCEPTION WHEN insufficient_privilege THEN NULL;
    END;
END $$;

BEGIN;
SET LOCAL ticket_settings.org_id = '1';
DO $$
BEGIN
    IF (SELECT array_agg(org_id) FROM ticket_settings.models) IS DISTINCT FROM ARRAY['1'] THEN
        RAISE EXCEPTION 'model reads escaped their tenant';
    END IF;

    UPDATE ticket_settings.models SET model = NULL WHERE org_id = '2';
    IF FOUND THEN RAISE EXCEPTION 'cross-tenant model update succeeded'; END IF;

    BEGIN
        INSERT INTO ticket_settings.models (org_id) VALUES ('987');
        RAISE EXCEPTION 'cross-tenant model insert succeeded';
    EXCEPTION WHEN insufficient_privilege THEN NULL;
    END;

    BEGIN
        INSERT INTO ticket_settings.model_audit (org_id, action) VALUES ('2', 'key.replace');
        RAISE EXCEPTION 'cross-tenant audit insert succeeded';
    EXCEPTION WHEN insufficient_privilege THEN NULL;
    END;
END $$;
COMMIT;

DO $$ BEGIN
    IF EXISTS (SELECT FROM ticket_settings.models) THEN
        RAISE EXCEPTION 'model context survived transaction end';
    END IF;
END $$;
