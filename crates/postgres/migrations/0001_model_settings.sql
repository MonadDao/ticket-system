CREATE SCHEMA ticket_settings;
GRANT USAGE ON SCHEMA ticket_settings TO ticket_model_app;

CREATE TABLE ticket_settings.models (
    org_id text PRIMARY KEY CHECK (org_id ~ '^[1-9][0-9]{0,19}$'),
    model_catalog text[] NOT NULL DEFAULT ARRAY[]::text[]
        CHECK (array_position(model_catalog, NULL) IS NULL),
    model text CHECK (model IS NULL OR (length(model) BETWEEN 1 AND 128 AND model = ANY(model_catalog))),
    deepseek_key bytea CHECK (octet_length(deepseek_key) BETWEEN 29 AND 4124)
);

CREATE TABLE ticket_settings.model_audit (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    org_id text NOT NULL REFERENCES ticket_settings.models(org_id),
    action text NOT NULL CHECK (action IN ('catalog.replace', 'model.select', 'key.replace')),
    previous_model text,
    new_model text,
    recorded_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    CHECK (action <> 'key.replace' OR (previous_model IS NULL AND new_model IS NULL))
);

ALTER TABLE ticket_settings.models ENABLE ROW LEVEL SECURITY;
ALTER TABLE ticket_settings.models FORCE ROW LEVEL SECURITY;
CREATE POLICY scoped ON ticket_settings.models TO ticket_model_app
    USING (org_id = current_setting('ticket_settings.org_id', true))
    WITH CHECK (org_id = current_setting('ticket_settings.org_id', true));

ALTER TABLE ticket_settings.model_audit ENABLE ROW LEVEL SECURITY;
ALTER TABLE ticket_settings.model_audit FORCE ROW LEVEL SECURITY;
CREATE POLICY scoped ON ticket_settings.model_audit TO ticket_model_app
    USING (org_id = current_setting('ticket_settings.org_id', true))
    WITH CHECK (org_id = current_setting('ticket_settings.org_id', true));

GRANT SELECT, INSERT ON ticket_settings.models TO ticket_model_app;
GRANT UPDATE (model_catalog, model, deepseek_key) ON ticket_settings.models TO ticket_model_app;
GRANT INSERT ON ticket_settings.model_audit TO ticket_model_app;
