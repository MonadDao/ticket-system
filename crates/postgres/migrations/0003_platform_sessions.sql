ALTER TABLE ticket_platform.platform_admins
    ADD COLUMN auth_generation bigint NOT NULL DEFAULT 0 CHECK (auth_generation >= 0);

CREATE FUNCTION ticket_platform.advance_auth_generation() RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog
AS $$
BEGIN
    NEW.auth_generation := OLD.auth_generation + 1;
    RETURN NEW;
END;
$$;

CREATE TRIGGER platform_admin_changed
    BEFORE UPDATE OF username, password_hash, revoked_at ON ticket_platform.platform_admins
    FOR EACH ROW
    WHEN (OLD.username IS DISTINCT FROM NEW.username
       OR OLD.password_hash IS DISTINCT FROM NEW.password_hash
       OR OLD.revoked_at IS DISTINCT FROM NEW.revoked_at)
    EXECUTE FUNCTION ticket_platform.advance_auth_generation();

CREATE TABLE ticket_platform.platform_sessions (
    digest bytea PRIMARY KEY CHECK (octet_length(digest) = 32),
    administrator_id uuid NOT NULL REFERENCES ticket_platform.platform_admins(id),
    auth_generation bigint NOT NULL,
    expires_at timestamptz NOT NULL
);

CREATE INDEX platform_sessions_expiry ON ticket_platform.platform_sessions (expires_at);

REVOKE ALL ON FUNCTION ticket_platform.advance_auth_generation() FROM PUBLIC;
REVOKE ALL ON ticket_platform.platform_sessions FROM PUBLIC, ticket_model_app;
GRANT USAGE ON SCHEMA ticket_platform TO ticket_platform_web;
GRANT SELECT (id, username, password_hash, auth_generation, revoked_at)
    ON ticket_platform.platform_admins TO ticket_platform_web;
GRANT SELECT, INSERT, DELETE ON ticket_platform.platform_sessions TO ticket_platform_web;
