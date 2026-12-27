use super::*;
use ticket_application::{
    BotId, Incoming, MemberId, Platform, ProjectId,
    ProjectRole::{Executor, Requester, Reviewer},
    RelationAction, Scope, Status, TicketId, TokenId,
};

const FIRST: OrgId = OrgId(601);
const OTHER: OrgId = OrgId(602);
const QUEUE: QueueId = QueueId(7);

async fn start(dsn: &str, tenants: &[OrgId]) -> Result<Server, Error> {
    let organizations: Vec<_> = tenants
        .iter()
        .map(|id| json!({"id": id.0, "queues": [QUEUE.0]}))
        .collect();
    let config = serde_json::to_vec(&json!({
        "listen":"127.0.0.1:3500",
        "origin":"https://tickets.example",
        "organizations": organizations
    }))
    .map_err(|_| Error::Invalid)?;
    Server::configure_with_workspace(&config, None, Some(Workspace::connect(dsn)?)).await
}

fn session(server: &Server, org: OrgId) -> Result<&str, Error> {
    Ok(server.sessions.get(&org).ok_or(Error::NotFound)?.expose())
}

fn message<'a>(sender: &'a str, message: &'a str, text: &'a str) -> Incoming<'a> {
    Incoming {
        platform: Platform::WeCom,
        app: "bot",
        chat: "group",
        sender,
        message,
        mentioned: true,
        text,
    }
}

async fn link_on_board(server: &Server) -> TestResult {
    let cookie = session(server, FIRST)?;
    let csrf = server
        .registry
        .with_org(FIRST, |org| Ok(org.admin(cookie)?.csrf().to_owned()))?;
    let http = TestServer::new(server.http_app()).await;
    http.post("/o/601/tickets/1/relations")
        .with_request_header("origin", "https://tickets.example")
        .with_request_header("content-type", "application/x-www-form-urlencoded")
        .with_request_header("cookie", format!("__Host-ticket={cookie}"))
        .with_body(format!("csrf={csrf}&action=link&revision=0&related=2"))
        .await
        .assert_status(trillium::Status::SeeOther);
    Ok(())
}

// Only the isolated test owner can read the append-only audit.
async fn audit_reader(socket: &str) -> Result<sqlx::PgConnection, sqlx::Error> {
    use sqlx::{Connection, PgConnection};

    let dsn = format!("postgresql://test_owner@localhost/postgres?host={socket}");
    PgConnection::connect(&dsn).await
}

async fn check_stored_metadata(socket: &str, cookie: &str, token: &str) -> TestResult {
    let mut owner = audit_reader(socket).await?;
    let events: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT action, target::bigint, related_ticket::bigint FROM ticket_workspace.audit
         WHERE org_id = '601' AND action IN ('ticket.link', 'ticket.unlink')
         ORDER BY revision, sequence",
    )
    .fetch_all(&mut owner)
    .await?;
    assert_eq!(
        events,
        [
            ("ticket.link".to_owned(), 1, 2),
            ("ticket.unlink".to_owned(), 2, 1)
        ]
    );
    let context: String = sqlx::query_scalar(
        "SELECT context::text FROM ticket_workspace.organizations WHERE org_id = '601'",
    )
    .fetch_one(&mut owner)
    .await?;
    let (_, secret) = token.split_once('.').ok_or(Error::Invalid)?;
    assert!(!context.contains(secret));
    assert!(!context.contains(cookie));
    Ok(())
}

#[tokio::test]
#[ignore = "cargo verify db provisions the workspace role in an isolated PostgreSQL cluster"]
async fn postgres_workspace_survives_restart() -> TestResult {
    let socket = env::var("TICKET_TEST_PG_SOCKET")?;
    let dsn = format!("postgresql://ticket_test_workspace@localhost/postgres?host={socket}");
    let boot = || start(&dsn, &[FIRST, OTHER]);
    let server = boot().await?;
    let initial = session(&server, FIRST)?.to_owned();
    let token = server.registry.with_org(FIRST, |org| {
        let mut admin = org.admin(&initial)?;
        let mut access = admin.access(QUEUE)?;
        let bot = access.add_bot(Platform::WeCom, "bot", "group")?;
        let alice = access.add_member(bot, "alice")?;
        let ben = access.add_member(bot, "ben")?;
        let interface = admin.create_project(QUEUE, "接口", "")?;
        let page = admin.create_project(QUEUE, "页面", "")?;
        admin.set_project_roles(interface, alice, &[Requester])?;
        admin.set_project_roles(interface, ben, &[Reviewer])?;
        admin.issue_project(page, &[Scope::TicketsCreate, Scope::TicketsRead])
    })?;
    let token = token.expose();
    let submit = |org: &mut Organization| org.receive(message("alice", "a", "建单 P1 导出接口"));
    let api = |org: &mut Organization| org.bearer(&token)?.create_ticket_once("b", "导出页面");
    let a = server.registry.with_org(FIRST, submit)?.ticket;
    let b = server.registry.with_org(FIRST, api)?;
    assert_eq!((a, b), (TicketId(1), TicketId(2)));
    let other = session(&server, OTHER)?;
    let local = server.registry.with_org(OTHER, |org| {
        org.admin(other)?.access(QUEUE)?.create_ticket("独立工单")
    })?;
    assert_eq!(local, a);
    link_on_board(&server).await?;
    drop(server);

    let server = boot().await?;
    let cookie = session(&server, FIRST)?;
    server.registry.with_org(FIRST, |org| {
        assert!(matches!(org.admin(&initial), Err(Error::Unauthorized)));
        let admin = org.admin(cookie)?;
        assert_eq!(admin.relation_revision(a)?, 1);
        assert_eq!(admin.relation_revision(b)?, 1);
        let board = org.board(cookie)?;
        let left = &board.groups[&Some(ProjectId(1))].tickets[0];
        let right = &board.groups[&Some(ProjectId(2))].tickets[0];
        assert_eq!(left.related[0].id, b);
        assert_eq!(right.related[0].id, a);
        assert_eq!(right.related[0].title, "导出接口");
        assert!(matches!(
            org.bearer(&token)?.ticket(a),
            Err(Error::NotFound)
        ));
        Ok(())
    })?;
    let other = session(&server, OTHER)?;
    server.registry.with_org(OTHER, |org| {
        assert!(matches!(org.bearer(&token), Err(Error::Unauthorized)));
        let admin = org.admin(other)?;
        assert_eq!(admin.relation_revision(a)?, 0);
        assert_eq!(admin.relation_revision(b), Err(Error::NotFound));
        assert_eq!(org.board(other)?.groups[&None].tickets[0].title, "独立工单");
        Ok(())
    })?;
    assert_eq!(server.registry.with_org(FIRST, submit)?.ticket, a);
    assert_eq!(server.registry.with_org(FIRST, api)?, b);
    server.registry.with_org(FIRST, |org| {
        org.receive(message("ben", "reject", "驳回 #1"))
    })?;
    server.registry.with_org(FIRST, |org| {
        org.admin(cookie)?
            .change_relation(b, a, 1, RelationAction::Unlink)
    })?;
    server
        .registry
        .with_org(FIRST, |org| org.admin(cookie)?.revoke(TokenId(1)))?;
    drop(server);

    let server = boot().await?;
    let cookie = session(&server, FIRST)?;
    server.registry.with_org(FIRST, |org| {
        assert!(matches!(org.bearer(&token), Err(Error::Unauthorized)));
        let admin = org.admin(cookie)?;
        assert_eq!(admin.relation_revision(a)?, 2);
        assert_eq!(admin.relation_revision(b)?, 2);
        let board = org.board(cookie)?;
        let left = &board.groups[&Some(ProjectId(1))].tickets[0];
        assert!(left.related.is_empty());
        assert_eq!(left.status, Status::Rejected);
        assert_eq!(left.version, 2);
        assert_eq!(left.reviewer.as_deref(), Some("ben"));
        let (delivery, _, status) = org.pending(BotId(1)).ok_or(Error::NotFound)?;
        assert_eq!(delivery.member, MemberId(1));
        assert_eq!(status.status, Status::Rejected);
        org.acknowledge(delivery);
        Ok(())
    })?;
    assert_eq!(
        server.registry.with_org(FIRST, |org| {
            org.admin(cookie)?
                .change_relation(a, b, 0, RelationAction::Link)
        }),
        Err(Error::Conflict)
    );
    drop(server);

    // Acknowledgements have no business audit entry, but must still commit.
    let server = boot().await?;
    check_stored_metadata(&socket, &initial, &token).await?;
    server.registry.with_org(FIRST, |org| {
        assert!(org.pending(BotId(1)).is_none());
        let next = org.receive(message("alice", "next", "建单 P1 下载鉴权"))?;
        assert_eq!(next.ticket, TicketId(3));
        Ok(())
    })?;
    Ok(())
}

#[tokio::test]
#[ignore = "cargo verify db provisions the workspace role in an isolated PostgreSQL cluster"]
async fn postgres_workspace_interrupted_issue_requires_review() -> TestResult {
    const ORG: OrgId = OrgId(603);
    const REPO: &str = "example/private";
    let socket = env::var("TICKET_TEST_PG_SOCKET")?;
    let dsn = format!("postgresql://ticket_test_workspace@localhost/postgres?host={socket}");
    let boot = || start(&dsn, &[ORG]);
    let grant = |org: &mut Organization, cookie: &str| {
        org.enable_github();
        org.admin(cookie)?
            .save_github(80, vec![(90, REPO.to_owned())])
    };
    let server = boot().await?;
    let cookie = session(&server, ORG)?;
    let project = server.registry.with_org(ORG, |org| {
        grant(org, cookie)?;
        let mut admin = org.admin(cookie)?;
        let mut access = admin.access(QUEUE)?;
        let bot = access.add_bot(Platform::WeCom, "bot", "group")?;
        let alice = access.add_member(bot, "alice")?;
        let ben = access.add_member(bot, "ben")?;
        let project = admin.create_project(QUEUE, "开发", REPO)?;
        admin.set_project_roles(project, alice, &[Requester])?;
        admin.set_project_roles(project, ben, &[Reviewer, Executor])?;
        Ok(project)
    })?;
    server.registry.with_org(ORG, |org| {
        org.receive(message("alice", "submit", "建单 P1 导出接口"))
    })?;
    server
        .registry
        .with_org(ORG, |org| org.receive(message("ben", "approve", "通过 #1")))?;
    let claim = |org: &mut Organization| org.claim_issue(project, REPO)?.ok_or(Error::NotFound);
    let job = server.registry.with_org(ORG, claim)?;
    server
        .registry
        .with_org(ORG, |org| org.authorize_creation(&job))?;
    // Simulate termination after authorization and before a response from GitHub.
    drop(server);

    let server = boot().await?;
    let cookie = session(&server, ORG)?;
    server.registry.with_org(ORG, |org| {
        assert!(org.github_binding(project).is_none());
        let admin = org.admin(cookie)?;
        assert!(admin.unresolved().eq([(TicketId(1), project)]));
        grant(org, cookie)
    })?;
    server.registry.with_org(ORG, |org| {
        assert!(org.claim_issue(project, REPO)?.is_none());
        org.admin(cookie)?.verify_issue(TicketId(1), 91)
    })?;
    let verification = server.registry.with_org(ORG, claim)?;
    assert_eq!(verification.verify(), Some(91));
    assert_eq!(
        server
            .registry
            .with_org(ORG, |org| org.authorize_creation(&verification)),
        Err(Error::Forbidden)
    );
    server.registry.with_org(ORG, |org| {
        assert_eq!(org.resolve_issue(verification, Some(91))?, Some(91));
        assert!(org.next_notice(BotId(1)).is_some());
        Ok(())
    })?;
    drop(server);

    let server = boot().await?;
    let cookie = session(&server, ORG)?;
    server.registry.with_org(ORG, |org| {
        assert!(org.next_notice(BotId(1)).is_none());
        grant(org, cookie)?;
        let (_, _, recipient, text) = org.next_notice(BotId(1)).ok_or(Error::NotFound)?;
        assert_eq!(recipient, "ben");
        assert!(text.contains("https://github.com/example/private/issues/91"));
        Ok(())
    })?;
    Ok(())
}

#[tokio::test]
#[ignore = "cargo verify db provisions the workspace role in an isolated PostgreSQL cluster"]
async fn postgres_workspace_rejects_competing_writes_and_stale_access() -> TestResult {
    const ORG: OrgId = OrgId(604);
    let socket = env::var("TICKET_TEST_PG_SOCKET")?;
    let dsn = format!("postgresql://ticket_test_workspace@localhost/postgres?host={socket}");
    let boot = || start(&dsn, &[ORG]);
    let first = boot().await?;
    let cookie = session(&first, ORG)?;
    let token = first.registry.with_org(ORG, |org| {
        org.admin(cookie)?
            .issue(QUEUE, &[Scope::TicketsCreate, Scope::TicketsRead])
    })?;
    let token = token.expose();
    let second = boot().await?;
    let barrier = std::sync::Barrier::new(2);
    let create = |registry: &Organizations, title: &str| {
        barrier.wait();
        registry.with_org(ORG, |org| org.bearer(&token)?.create_ticket(title))
    };
    // Each server holds the same committed revision, with a separate SQLx pool.
    let (left, right) = std::thread::scope(|scope| {
        let task = scope.spawn(|| create(&first.registry, "甲"));
        let right = create(&second.registry, "乙");
        Ok::<_, Error>((task.join().map_err(|_| Error::Unavailable)?, right))
    })?;
    let (winner, title) = if left.is_ok() {
        assert_eq!(left, Ok(TicketId(1)));
        assert_eq!(right, Err(Error::Conflict));
        (&first, "甲")
    } else {
        assert_eq!(left, Err(Error::Conflict));
        assert_eq!(right, Ok(TicketId(1)));
        (&second, "乙")
    };

    let reader = boot().await?;
    let read =
        |org: &mut Organization| Ok(org.bearer(&token)?.ticket(TicketId(1))?.title.to_owned());
    assert_eq!(reader.registry.with_org(ORG, read)?, title);
    let cookie = session(winner, ORG)?;
    winner
        .registry
        .with_org(ORG, |org| org.admin(cookie)?.revoke(TokenId(1)))?;
    assert_eq!(reader.registry.with_org(ORG, read), Err(Error::Conflict));
    assert_eq!(
        reader
            .registry
            .with_org(ORG, |org| org.bearer(&token)?.create_ticket("过期写入")),
        Err(Error::Conflict)
    );

    let fresh = boot().await?;
    assert_eq!(fresh.registry.with_org(ORG, read), Err(Error::Unauthorized));
    let cookie = session(&fresh, ORG)?;
    let board = fresh.registry.with_org(ORG, |org| org.board(cookie))?;
    assert_eq!(board.groups[&None].tickets.len(), 1);
    assert_eq!(board.groups[&None].tickets[0].title, title);
    let mut owner = audit_reader(&socket).await?;
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ticket_workspace.audit WHERE org_id = '604' AND action = 'ticket.create'",
    )
    .fetch_one(&mut owner)
    .await?;
    assert_eq!(count, 1);
    Ok(())
}
