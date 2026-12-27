CREATE ROLE ticket_model_app LOGIN NOSUPERUSER NOBYPASSRLS;
CREATE ROLE ticket_platform_web LOGIN NOSUPERUSER NOBYPASSRLS;
\ir ../../crates/postgres/migrations/0001_model_settings.sql

CREATE FUNCTION fixture.reject_test_model_audit() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'deliberate model audit failure';
END $$;

CREATE TRIGGER reject_test_model_audit
    BEFORE INSERT ON ticket_settings.model_audit
    FOR EACH ROW WHEN (NEW.new_model = 'rollback-test')
    EXECUTE FUNCTION fixture.reject_test_model_audit();
