DO $$
BEGIN
    IF (SELECT model FROM ticket_settings.models WHERE org_id = '1')
        IS DISTINCT FROM 'deepseek/test-model' THEN
        RAISE EXCEPTION 'selected model was not persisted';
    END IF;
    IF NOT EXISTS (
        SELECT FROM ticket_settings.models WHERE org_id = '1'
          AND deepseek_key IS NOT NULL
          AND position(convert_to('synthetic-rotated-key', 'UTF8') IN deepseek_key) = 0
    ) THEN RAISE EXCEPTION 'missing encrypted credential'; END IF;
    IF EXISTS (SELECT FROM ticket_settings.models WHERE org_id = '2' AND deepseek_key IS NOT NULL) THEN
        RAISE EXCEPTION 'rotation changed another organization';
    END IF;
    IF NOT EXISTS (
        SELECT FROM ticket_settings.models
        WHERE org_id = '2' AND model_catalog = ARRAY[]::text[] AND model IS NULL
    ) THEN RAISE EXCEPTION 'removed model grant was restored'; END IF;
    IF (SELECT array_agg(action ORDER BY id) FROM ticket_settings.model_audit WHERE org_id = '1')
        IS DISTINCT FROM ARRAY['key.replace', 'model.select'] THEN
        RAISE EXCEPTION 'unexpected model audit events';
    END IF;
END $$;
