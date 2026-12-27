CREATE SCHEMA ticket_platform;
REVOKE ALL ON SCHEMA ticket_platform FROM PUBLIC, ticket_model_app;

CREATE TABLE ticket_platform.platform_admins (
    id uuid PRIMARY KEY DEFAULT pg_catalog.gen_random_uuid(),
    username text COLLATE "C" NOT NULL UNIQUE CHECK (username ~ '^[a-z][a-z0-9_-]{2,63}$'),
    password_hash text COLLATE "C" NOT NULL CHECK (
        password_hash ~ '^[$]argon2id[$]v=19[$]m=19456,t=2,p=1[$][A-Za-z0-9+/]{22}[$][A-Za-z0-9+/]{43}$'
    ),
    bootstrap boolean NOT NULL DEFAULT false,
    granted_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    revoked_at timestamptz
);

CREATE UNIQUE INDEX one_bootstrap_platform_admin
    ON ticket_platform.platform_admins (bootstrap) WHERE bootstrap;

CREATE TABLE ticket_platform.platform_audit (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    administrator_id uuid NOT NULL REFERENCES ticket_platform.platform_admins(id),
    action text NOT NULL CHECK (action = 'platform_admin.seeded'),
    operator name NOT NULL,
    recorded_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP
);

REVOKE ALL ON ALL TABLES IN SCHEMA ticket_platform FROM PUBLIC, ticket_model_app;
