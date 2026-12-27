DO $$
BEGIN
    IF (SELECT count(*) FROM ticket_platform.platform_admins) <> 1 OR NOT EXISTS (
        SELECT FROM ticket_platform.platform_admins
        WHERE username = 'admin'
          AND password_hash = '$argon2id$v=19$m=19456,t=2,p=1$AAAAAAAAAAAAAAAAAAAAAA$AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA'
          AND bootstrap
          AND revoked_at IS NULL
    ) THEN RAISE EXCEPTION 'expected exactly one seeded platform administrator'; END IF;

    IF (SELECT count(*) FROM ticket_platform.platform_audit) <> 1 OR NOT EXISTS (
        SELECT FROM ticket_platform.platform_audit audit
        JOIN ticket_platform.platform_admins admin ON admin.id = audit.administrator_id
        WHERE audit.action = 'platform_admin.seeded' AND audit.operator = 'test_owner'
    ) THEN RAISE EXCEPTION 'expected exactly one matching bootstrap audit'; END IF;
END $$;
