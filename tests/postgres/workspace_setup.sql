CREATE ROLE ticket_workspace_app NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
\ir ../../crates/postgres/migrations/0004_workspace.sql

CREATE ROLE ticket_test_workspace LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOBYPASSRLS;
GRANT ticket_workspace_app TO ticket_test_workspace;

-- Inject an error at the very end of a link operation, after writing the edge.
ALTER TABLE ticket_workspace.audit ADD CONSTRAINT reject_test_link
    CHECK (org_id <> '605' OR action <> 'ticket.link');
