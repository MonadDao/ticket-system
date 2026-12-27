use super::*;
use ticket_application::{RelationAction, TicketId};

#[tokio::test]
#[ignore = "cargo verify db injects an audit failure into an isolated PostgreSQL database"]
async fn postgres_workspace_audit_error_rolls_back_relation() -> TestResult {
    let socket = env::var("TICKET_TEST_PG_SOCKET")?;
    let dsn = format!("postgresql://ticket_test_workspace@localhost/postgres?host={socket}");
    let (mut org, session) = Organization::provision(OrgId(605), &[QueueId(7)])?;
    org.attach_workspace(Workspace::connect(&dsn)?)?;
    let tenant = std::sync::Mutex::new(org);
    let (a, b) = Organization::transact(&tenant, |org| {
        let mut admin = org.admin(session.expose())?;
        let mut access = admin.access(QueueId(7))?;
        Ok((
            access.create_ticket("First")?,
            access.create_ticket("Second")?,
        ))
    })?;
    let link = Organization::transact(&tenant, |org| {
        org.admin(session.expose())?
            .change_relation(a, b, 0, RelationAction::Link)
    });
    assert_eq!(link, Err(Error::Unavailable));
    assert_eq!(
        Organization::transact(&tenant, |org| org
            .admin(session.expose())?
            .relation_revision(a)),
        Err(Error::Unavailable)
    );
    let (mut restored, session) = Organization::provision(OrgId(605), &[QueueId(7)])?;
    restored.attach_workspace(Workspace::connect(&dsn)?)?;
    let ticket = Organization::transact(&std::sync::Mutex::new(restored), |org| {
        let mut admin = org.admin(session.expose())?;
        assert_eq!(admin.relation_revision(a)?, 0);
        assert_eq!(admin.relation_revision(b)?, 0);
        admin.access(QueueId(7))?.create_ticket("Third")
    })?;
    assert_eq!(ticket, TicketId(3));
    Ok(())
}
