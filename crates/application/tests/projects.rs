//! Project boundaries, reviewer separation and lifecycle effects.
use ticket_application::{
    BotId, Error, Incoming, MemberId, NoticeKind, OrgId, Organization, Platform, ProjectId,
    ProjectRole::{Executor, Observer, Requester, Reviewer},
    QueueId, Scope, TicketId,
};

fn msg<'a>(sender: &'a str, message: &'a str, text: &'a str) -> Incoming<'a> {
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

fn fixture() -> Result<(Organization, String), Error> {
    let (mut org, session) = Organization::provision(OrgId(1), &[QueueId(7), QueueId(8)])?;
    let mut admin = org.admin(session.expose())?;
    let mut queue = admin.access(QueueId(7))?;
    let bot = queue.add_bot(Platform::WeCom, "bot", "group")?;
    for name in ["alice", "ben", "cora", "dee", "eve"] {
        queue.add_member(bot, name)?;
    }
    let mut other = admin.access(QueueId(8))?;
    let route = other.add_bot(Platform::WeCom, "bot", "second")?;
    other.add_member(route, "alice")?;
    let one = admin.create_project(QueueId(7), "设备", "acme/devices")?;
    let two = admin.create_project(QueueId(7), "网络", "acme/network")?;
    admin.set_project_roles(one, MemberId(1), &[Requester, Reviewer, Observer])?;
    admin.set_project_roles(one, MemberId(2), &[Reviewer, Observer])?;
    admin.set_project_roles(one, MemberId(3), &[Executor])?;
    admin.set_project_roles(one, MemberId(4), &[Observer])?;
    admin.set_project_roles(two, MemberId(1), &[Executor])?;
    admin.set_project_roles(two, MemberId(3), &[Requester])?;
    Ok((org, session.expose().to_owned()))
}

#[test]
fn relations_are_direct_symmetric_and_independent_of_ticket_workflows() -> Result<(), Error> {
    use ticket_application::{Actor, RelationAction, Status};

    let (mut org, cookie) = fixture()?;
    let a = org.receive(msg("alice", "a", "建单 P1 导出接口"))?.ticket;
    let b = org.receive(msg("cora", "b", "建单 P2 导出页面"))?.ticket;
    let c = org.receive(msg("alice", "c", "建单 P1 下载鉴权"))?.ticket;
    let before = org.audit().len();
    let mut admin = org.admin(&cookie)?;
    assert_eq!(
        admin.change_relation(a, a, 0, RelationAction::Link),
        Err(Error::Invalid)
    );
    assert_eq!(
        admin.change_relation(a, TicketId(99), 0, RelationAction::Link),
        Err(Error::NotFound)
    );
    admin.change_relation(a, b, 0, RelationAction::Link)?;
    admin.change_relation(b, a, 0, RelationAction::Link)?;
    assert_eq!(
        admin.change_relation(a, c, 0, RelationAction::Link),
        Err(Error::Conflict)
    );
    admin.change_relation(a, c, 1, RelationAction::Link)?;
    assert_eq!(admin.relation_revision(a)?, 2);
    assert_eq!(admin.relation_revision(b)?, 1);
    let events = &org.audit()[before..];
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].actor, Actor::Admin);
    assert_eq!(events[0].action, "ticket.link");
    assert_eq!(events[0].target, a.0);
    assert_eq!(events[0].related_ticket, Some(b));
    assert_eq!(events[0].project, Some(ProjectId(1)));

    let board = org.board(&cookie)?;
    let tickets = board.groups.values().flat_map(|g| &g.tickets);
    for row in tickets {
        assert_eq!(row.version, 1);
        assert_eq!(row.status, Status::PendingReview);
        let linked: Vec<_> = row.related.iter().map(|t| t.id).collect();
        assert_eq!(linked, if row.id == a { vec![c, b] } else { vec![a] });
    }
    org.receive(msg("ben", "reject", "驳回 #1"))?;
    let board = org.board(&cookie)?;
    let second = &board.groups[&Some(ProjectId(2))].tickets[0];
    assert_eq!(second.status, Status::PendingReview);
    assert_eq!(second.related[0].status, Status::Rejected);
    assert_eq!(second.related[0].project.as_deref(), Some("设备"));

    let before = org.audit().len();
    let mut admin = org.admin(&cookie)?;
    admin.change_relation(b, a, 1, RelationAction::Unlink)?;
    admin.change_relation(a, b, 2, RelationAction::Unlink)?;
    assert_eq!(
        admin.change_relation(a, b, 0, RelationAction::Link),
        Err(Error::Conflict)
    );
    assert_eq!(admin.relation_revision(a)?, 3);
    assert_eq!(admin.relation_revision(b)?, 2);
    assert_eq!(org.audit().len(), before + 1);
    assert_eq!(org.audit()[before].action, "ticket.unlink");
    let board = org.board(&cookie)?;
    let second = &board.groups[&Some(ProjectId(2))].tickets[0];
    assert!(second.related.is_empty());
    let first = &board.groups[&Some(ProjectId(1))].tickets[1];
    assert_eq!(first.related.len(), 1);
    assert_eq!(first.related[0].id, c);
    Ok(())
}

#[test]
fn same_group_multiple_projects_and_no_self_review() -> Result<(), Error> {
    let (mut org, cookie) = fixture()?;
    let mut admin = org.admin(&cookie)?;
    assert_eq!(
        admin.create_project(QueueId(7), " 设备 ", "acme/other"),
        Err(Error::Conflict)
    );
    assert_eq!(
        admin.create_project(QueueId(7), "错误", "../../other"),
        Err(Error::Invalid)
    );
    assert_eq!(
        admin.set_project_roles(ProjectId(1), MemberId(6), &[Reviewer]),
        Err(Error::NotFound)
    );
    let queue = admin.issue(QueueId(7), &Scope::ALL)?.expose();
    let one = admin
        .issue_project(ProjectId(1), &[Scope::TicketsRead, Scope::TicketsCreate])?
        .expose();
    let two = admin
        .issue_project(ProjectId(2), &[Scope::TicketsRead])?
        .expose();
    assert!(matches!(
        admin.issue_project(ProjectId(1), &[Scope::TicketsClose]),
        Err(Error::Forbidden)
    ));
    assert_eq!(
        org.receive(msg("alice", "a", "建单 P2 故障")),
        Err(Error::Forbidden)
    );
    assert_eq!(
        org.receive(msg("dee", "b", "建单 P1 故障")),
        Err(Error::Forbidden)
    );
    let id = org.receive(msg("alice", "c", "建单 P1 设备离线"))?.ticket;
    assert_eq!(
        org.receive(msg("alice", "s", "通过 #1")),
        Err(Error::Forbidden)
    );
    assert_eq!(
        org.receive(msg("alice", "s2", "驳回 #1")),
        Err(Error::Forbidden)
    );
    assert_eq!(
        org.receive(msg("eve", "d", "查进度 #1")),
        Err(Error::NotFound)
    );
    assert_eq!(
        org.receive(msg("dee", "u", "查进度 #1")),
        Err(Error::NotFound)
    );
    assert!(org.claim_issue(ProjectId(1), "acme/devices")?.is_none());
    assert_eq!(org.bearer(&one)?.ticket(id)?.status, "pending_review");
    assert!(matches!(org.bearer(&two)?.ticket(id), Err(Error::NotFound)));
    assert!(matches!(
        org.bearer(&queue)?.ticket(id),
        Err(Error::NotFound)
    ));
    assert_eq!(
        org.bearer(&queue)?.close_ticket(id, 1),
        Err(Error::NotFound)
    );
    assert_eq!(
        org.bearer(&queue)?.create_ticket("绕过"),
        Err(Error::Forbidden)
    );
    org.receive(msg("ben", "r", "驳回 #1"))?;
    assert_eq!(
        org.receive(msg("ben", "r2", "通过 #1")),
        Err(Error::Conflict)
    );
    assert!(org.claim_issue(ProjectId(1), "acme/devices")?.is_none());
    assert_eq!(org.bearer(&one)?.ticket(id)?.status, "rejected");
    let machine = org.bearer(&one)?.create_ticket_once("req", "自动报障")?;
    assert_eq!(
        org.bearer(&one)?.ticket(machine)?.project,
        Some(ProjectId(1))
    );
    Ok(())
}

#[test]
fn assignment_transfer_withdraws_old_delivery_and_completion_deduplicates_recipients()
-> Result<(), Error> {
    let (mut org, cookie) = fixture()?;
    org.receive(msg("alice", "a", "建单 P1 登录失败"))?;
    for _ in 0..2 {
        org.receive(msg("ben", "b", "通过 #1"))?;
    }
    assert_eq!(
        org.receive(msg("cora", "premature", "完成 #1")),
        Err(Error::Conflict)
    );
    let job = org
        .claim_issue(ProjectId(1), "acme/devices")?
        .ok_or(Error::NotFound)?;
    assert!(matches!(
        org.claim_issue(ProjectId(1), "acme/devices"),
        Err(Error::Conflict)
    ));
    org.resolve_issue(job, Some(73))?;
    let (old, _, sender, text) = org.next_notice(BotId(1)).ok_or(Error::NotFound)?;
    assert_eq!(sender, "cora");
    assert!(text.contains("https://github.com/acme/devices/issues/73"));
    org.admin(&cookie)?
        .set_project_roles(ProjectId(1), MemberId(5), &[Executor])?;
    org.acknowledge_notice(old);
    let (current, _, sender, _) = org.next_notice(BotId(1)).ok_or(Error::NotFound)?;
    assert_eq!(sender, "eve");
    org.acknowledge_notice(current);
    assert_eq!(
        org.receive(msg("cora", "old", "完成 #1")),
        Err(Error::NotFound)
    );
    for _ in 0..2 {
        org.receive(msg("eve", "f", "完成 #1"))?;
    }
    let mut recipients = Vec::new();
    while let Some((receipt, _, sender, text)) = org.next_notice(BotId(1)) {
        assert_eq!(receipt.kind, NoticeKind::Completed);
        assert!(!text.contains("github"));
        recipients.push(sender.to_owned());
        org.acknowledge_notice(receipt);
    }
    assert_eq!(recipients, ["alice", "ben", "dee"]);
    assert_eq!(
        org.audit()
            .iter()
            .filter(|e| e.action == "ticket.finish")
            .count(),
        1
    );
    assert_eq!(
        org.audit()
            .iter()
            .filter(|e| e.action == "ticket.approve")
            .count(),
        1
    );
    assert_eq!(org.pending(BotId(1)).map(|p| p.2.ticket), Some(TicketId(1)));
    Ok(())
}

#[test]
fn revoked_scope_invalidates_retries_and_blocks_a_pending_publication() -> Result<(), Error> {
    let (mut org, cookie) = fixture()?;
    org.receive(msg("alice", "a", "建单 P1 登录失败"))?;
    org.admin(&cookie)?
        .set_project_roles(ProjectId(1), MemberId(3), &[])?;
    assert_eq!(
        org.receive(msg("ben", "b", "通过 #1")),
        Err(Error::Conflict)
    );
    org.admin(&cookie)?
        .set_project_roles(ProjectId(1), MemberId(3), &[Executor])?;
    org.receive(msg("ben", "b", "通过 #1"))?;
    let job = org
        .claim_issue(ProjectId(1), "acme/devices")?
        .ok_or(Error::NotFound)?;
    org.admin(&cookie)?
        .set_project_roles(ProjectId(1), MemberId(2), &[])?;
    assert_eq!(
        org.receive(msg("ben", "b", "通过 #1")),
        Err(Error::NotFound)
    );
    assert_eq!(org.authorize_creation(&job), Err(Error::Forbidden));
    assert_eq!(org.resolve_issue(job, Some(5))?, None);
    assert!(org.next_notice(BotId(1)).is_none());
    let (mut foreign, foreign_session) = Organization::provision(OrgId(2), &[QueueId(7)])?;
    assert!(matches!(foreign.admin(&cookie), Err(Error::Unauthorized)));
    assert!(
        foreign
            .admin(foreign_session.expose())?
            .projects()
            .next()
            .is_none()
    );
    Ok(())
}

#[test]
fn second_group_or_unverified_cross_platform_identity_cannot_bypass_separation() -> Result<(), Error>
{
    let (mut org, cookie) = fixture()?;
    org.receive(msg("alice", "1", "建单 P1 设备检查"))?;
    for (platform, app, chat, sender) in [
        (Platform::WeCom, "bot", "elsewhere", "alice"),
        (Platform::Feishu, "t/app", "other", "another-id"),
    ] {
        let mut admin = org.admin(&cookie)?;
        let mut access = admin.access(QueueId(7))?;
        let bot = access.add_bot(platform, app, chat)?;
        let reviewer = access.add_member(bot, sender)?;
        admin.set_project_roles(ProjectId(1), reviewer, &[Reviewer])?;
        assert_eq!(
            org.receive(Incoming {
                platform,
                app,
                chat,
                sender,
                ..msg("alice", "2", "通过 #1")
            }),
            Err(Error::Forbidden)
        );
    }
    Ok(())
}

#[test]
fn changing_repository_preserves_approved_destinations_and_ordinary_work_skips_github()
-> Result<(), Error> {
    let (mut org, cookie) = fixture()?;
    let project = ProjectId(1);
    let mut admin = org.admin(&cookie)?;
    assert_eq!(
        admin.set_repository(project, "https://github.com/acme/devices"),
        Err(Error::Invalid)
    );
    assert_eq!(
        admin.set_repository(ProjectId(42), ""),
        Err(Error::NotFound)
    );
    admin.set_repository(project, " ")?;
    org.receive(msg("alice", "1", "建单 P1 会议室布置"))?;
    let reply = org.receive(msg("ben", "2", "通过 #1"))?;
    assert_eq!(reply.status, ticket_application::Status::InProgress);
    assert!(matches!(
        org.claim_issue(project, "acme/devices"),
        Err(Error::Forbidden)
    ));
    let (notice, _, recipient, text) = org.next_notice(BotId(1)).ok_or(Error::NotFound)?;
    assert_eq!(recipient, "cora");
    assert_eq!(text, "工单 #1 已指派给你");
    org.acknowledge_notice(notice);
    org.receive(msg("cora", "3", "完成 #1"))?;
    while let Some((receipt, _, _, _)) = org.next_notice(BotId(1)) {
        org.acknowledge_notice(receipt);
    }
    org.admin(&cookie)?
        .set_repository(project, " Acme/Private ")?;
    org.receive(msg("alice", "4", "建单 P1 预约失败"))?;
    let reply = org.receive(msg("ben", "5", "通过 #2"))?;
    assert_eq!(reply.status, ticket_application::Status::AwaitingIssue);
    assert_eq!(
        org.admin(&cookie)?.set_repository(project, ""),
        Err(Error::Conflict)
    );
    let job = org
        .claim_issue(project, "acme/private")?
        .ok_or(Error::NotFound)?;
    assert_eq!(
        org.admin(&cookie)?.set_repository(project, "acme/other"),
        Err(Error::Conflict)
    );
    org.resolve_issue(job, Some(81))?;
    org.admin(&cookie)?.set_repository(project, "acme/other")?;
    let (_, _, _, text) = org.next_notice(BotId(1)).ok_or(Error::NotFound)?;
    assert!(text.ends_with("github.com/acme/private/issues/81"));
    Ok(())
}

#[test]
fn board_visibility_follows_real_participation_and_current_grants() -> Result<(), Error> {
    let (mut org, cookie) = fixture()?;
    let project = ProjectId(1);
    let alice = org.start_member_session(MemberId(1))?.expose();
    let ben = org.start_member_session(MemberId(2))?.expose();
    let cora = org.start_member_session(MemberId(3))?.expose();
    let dee = org.start_member_session(MemberId(4))?.expose();
    let eve = org.start_member_session(MemberId(5))?.expose();
    let mut admin = org.admin(&cookie)?;
    admin.set_repository(project, "")?;
    admin.set_project_roles(project, MemberId(5), &[Reviewer])?;
    org.receive(msg("alice", "1", "建单 P1 采购配件"))?;
    assert_eq!(org.board(&cookie)?.groups.len(), 2);
    for who in [&alice, &ben, &eve] {
        assert_eq!(org.board(who)?.groups.len(), 1);
    }
    for who in [&cora, &dee] {
        assert!(org.board(who)?.groups.is_empty());
    }
    assert_eq!(
        org.receive(msg("cora", "early", "查进度 #1")),
        Err(Error::NotFound)
    );
    org.receive(msg("ben", "2", "通过 #1"))?;
    assert!(org.board(&eve)?.groups.is_empty());
    assert_eq!(
        org.receive(msg("eve", "unrelated", "查进度 #1")),
        Err(Error::NotFound)
    );
    org.receive(msg("cora", "3", "完成 #1"))?;
    for who in [&alice, &ben, &cora] {
        assert_eq!(org.board(who)?.groups.len(), 1);
    }
    let mut admin = org.admin(&cookie)?;
    admin.set_project_roles(project, MemberId(2), &[Observer])?;
    admin.set_project_roles(project, MemberId(5), &[Executor])?;
    for who in [&ben, &cora, &dee, &eve] {
        assert!(org.board(who)?.groups.is_empty());
    }
    let admin = org.board(&cookie)?;
    assert_eq!(
        admin.groups[&Some(project)].tickets[0].executor.as_deref(),
        Some("cora")
    );
    Ok(())
}

#[test]
fn disabling_a_route_or_member_ends_the_session_even_after_reactivation() -> Result<(), Error> {
    let (mut org, cookie) = fixture()?;
    let alice = org.start_member_session(MemberId(1))?.expose();
    let current = org.start_member_session(MemberId(1))?.expose();
    assert!(matches!(org.board(&alice), Err(Error::Unauthorized)));
    let mut admin = org.admin(&cookie)?;
    let mut access = admin.access(QueueId(7))?;
    access.set_member(MemberId(1), false)?;
    access.set_member(MemberId(1), true)?;
    assert!(matches!(org.board(&current), Err(Error::Unauthorized)));
    let active = org.start_member_session(MemberId(1))?.expose();
    org.admin(&cookie)?
        .access(QueueId(7))?
        .set_bot(BotId(1), false)?;
    assert!(matches!(
        org.start_member_session(MemberId(1)),
        Err(Error::Unauthorized)
    ));
    org.admin(&cookie)?
        .access(QueueId(7))?
        .set_bot(BotId(1), true)?;
    assert!(matches!(org.board(&active), Err(Error::Unauthorized)));
    Ok(())
}

#[test]
fn managed_github_uses_numeric_ids_and_rechecks_grants_before_publication() -> Result<(), Error> {
    let (mut org, cookie) = fixture()?;
    org.enable_github();
    let project = ProjectId(1);
    let mut admin = org.admin(&cookie)?;
    assert_eq!(
        admin.set_repository(project, "acme/foreign"),
        Err(Error::Forbidden)
    );
    assert_eq!(
        admin.create_project(QueueId(7), "外部", "acme/foreign"),
        Err(Error::Forbidden)
    );
    admin.save_github(
        80,
        vec![
            (90, "acme/devices".to_owned()),
            (91, "acme/network".to_owned()),
        ],
    )?;
    admin.set_repository(project, "acme/devices")?;
    assert_eq!(
        admin.github_binding(project).ok_or(Error::NotFound)?.id(),
        90
    );
    org.receive(msg("alice", "new", "建单 P1 连接检查"))?;
    assert!(org.github_ready().is_none());
    org.receive(msg("ben", "approve", "通过 #1"))?;
    let job = org
        .claim_issue(project, "acme/devices")?
        .ok_or(Error::NotFound)?;
    assert!(org.check_issue_grant(&job).is_ok());
    org.revoke_github(80, Some(&[90]));
    assert!(org.github_binding(project).is_none());
    assert_eq!(org.check_issue_grant(&job), Err(Error::Forbidden));
    assert_eq!(org.authorize_creation(&job), Err(Error::Forbidden));
    org.admin(&cookie)?
        .save_github(80, vec![(90, "acme/devices".to_owned())])?;
    // A grant renewed while a job is in flight cannot revive that job.
    assert_eq!(org.resolve_issue(job, Some(789))?, None);
    assert!(org.next_notice(BotId(1)).is_none());
    let mut admin = org.admin(&cookie)?;
    admin.verify_issue(TicketId(1), 789)?;
    let job = org
        .claim_issue(project, "acme/devices")?
        .ok_or(Error::NotFound)?;
    assert_eq!(org.resolve_issue(job, Some(789))?, Some(789));
    assert!(org.next_notice(BotId(1)).is_some());
    org.revoke_github(80, None);
    assert!(org.next_notice(BotId(1)).is_none());
    Ok(())
}
