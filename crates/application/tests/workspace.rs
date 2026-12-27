//! Cold-start recovery through the trusted storage boundary.

use ticket_application::{
    BotId, Error, Incoming, MemberId, NoticeKind, OrgId, Organization, Platform, ProjectId,
    ProjectRole::{Executor, Requester, Reviewer},
    QueueId, RelationAction, Scope, Status, TicketId, TokenId,
};

fn event<'a>(sender: &'a str, message: &'a str, text: &'a str) -> Incoming<'a> {
    Incoming {
        platform: Platform::WeCom,
        app: "app",
        chat: "room",
        sender,
        message,
        mentioned: true,
        text,
    }
}

fn fixture(repository: &str) -> Result<(Organization, String), Error> {
    let (mut org, cookie) = Organization::provision(OrgId(1), &[QueueId(7)])?;
    if !repository.is_empty() {
        org.enable_github();
        org.admin(cookie.expose())?
            .save_github(1, vec![(2, repository.to_owned())])?;
    }
    let mut admin = org.admin(cookie.expose())?;
    let mut queue = admin.access(QueueId(7))?;
    let bot = queue.add_bot(Platform::WeCom, "app", "room")?;
    let writer = queue.add_member(bot, "writer")?;
    let reviewer = queue.add_member(bot, "reviewer")?;
    let owner = queue.add_member(bot, "owner")?;
    let project = admin.create_project(QueueId(7), "门户", repository)?;
    admin.set_project_roles(project, writer, &[Requester])?;
    admin.set_project_roles(project, reviewer, &[Reviewer])?;
    admin.set_project_roles(project, owner, &[Executor])?;
    org.receive(event("writer", "first", "建单 P1 导出 \"列表\""))?;
    org.receive(event("reviewer", "approve", "通过 #1"))?;
    Ok((org, cookie.expose().to_owned()))
}

#[test]
fn expired_and_incomplete_token_records_fail_closed() -> Result<(), Error> {
    let (mut org, cookie) = fixture("")?;
    let token = org
        .admin(&cookie)?
        .issue_project(ProjectId(1), &[Scope::TicketsRead])?
        .expose();
    let mut snapshot = org.workspace_data()?;
    let mut context: serde_json::Value =
        serde_json::from_str(&snapshot.context).map_err(|_| Error::Invalid)?;
    let record = &mut context["tokens"][0];
    let project = record
        .as_object_mut()
        .and_then(|r| r.remove("project"))
        .ok_or(Error::Invalid)?;
    let (mut restored, _) = Organization::provision(OrgId(1), &[QueueId(7)])?;
    snapshot.context = context.to_string();
    assert_eq!(restored.restore_workspace(&snapshot), Err(Error::Invalid));
    context["tokens"][0]["project"] = project;
    context["tokens"][0]["expires_at"] = serde_json::json!(std::time::UNIX_EPOCH);
    snapshot.context = context.to_string();
    restored.restore_workspace(&snapshot)?;
    assert!(matches!(restored.bearer(&token), Err(Error::Unauthorized)));
    Ok(())
}

#[test]
fn managed_chat_routes_require_a_live_deployment_after_restart() -> Result<(), Error> {
    let (mut org, _) = fixture("")?;
    org.register_deployment(Platform::WeCom, "app")?;
    let data = org.workspace_data()?;
    let (mut restored, cookie) = Organization::provision(OrgId(1), &[QueueId(7)])?;
    restored.restore_workspace(&data)?;
    assert!(restored.pending(BotId(1)).is_none());
    let query = || event("writer", "check", "查进度 #1");
    assert_eq!(restored.receive(query()), Err(Error::Forbidden));
    let id = restored.register_deployment(Platform::WeCom, "app")?;
    restored
        .admin(cookie.expose())?
        .set_deployment(id, 0, true)?;
    let run = restored.deployment(id)?.run().ok_or(Error::NotFound)?;
    run.report(&mut restored, ticket_application::LinkState::Online)?;
    assert_eq!(restored.receive(query())?.status, Status::InProgress);
    assert!(restored.pending(BotId(1)).is_some());
    Ok(())
}

#[test]
fn restore_keeps_history_but_rotates_browser_identity() -> Result<(), Error> {
    let (mut org, cookie) = fixture("")?;
    let member_cookie = org.start_member_session(MemberId(1))?.expose();
    let mut admin = org.admin(&cookie)?;
    let token = admin
        .issue_project(ProjectId(1), &[Scope::TicketsCreate])?
        .expose();
    let disabled = admin.issue(QueueId(7), &[Scope::BotsRead])?.expose();
    admin.revoke(TokenId(2))?;
    let second = org
        .bearer(&token)?
        .create_ticket_once("id-key", "导出接口")?;
    org.admin(&cookie)?
        .change_relation(second, TicketId(1), 0, RelationAction::Link)?;
    let data = org.workspace_data()?;
    assert_eq!(data.relations, [(1, 2)]);
    for secret in [&cookie, &token, &disabled, &member_cookie] {
        assert!(!data.context.contains(secret));
        assert!(!data.tickets.contains(secret));
    }
    let (mut restored, admin) = Organization::provision(OrgId(1), &[QueueId(7)])?;
    restored.restore_workspace(&data)?;
    assert!(restored.workspace_data()? == data);
    assert!(matches!(restored.admin(&cookie), Err(Error::Unauthorized)));
    assert!(matches!(
        restored.board(&member_cookie),
        Err(Error::Unauthorized)
    ));
    assert!(matches!(
        restored.bearer(&disabled),
        Err(Error::Unauthorized)
    ));
    assert_eq!(
        restored.admin(admin.expose())?.relation_revision(second)?,
        1
    );
    assert_eq!(
        restored
            .bearer(&token)?
            .create_ticket_once("id-key", "导出接口")?,
        second
    );
    let original = restored.receive(event("writer", "first", "建单 P1 导出 \"列表\""))?;
    assert_eq!(original.ticket, TicketId(1));
    assert_eq!(original.status, Status::InProgress);
    let (delivery, _, _) = restored.pending(BotId(1)).ok_or(Error::NotFound)?;
    assert_eq!(delivery.member, MemberId(1));
    let (notice, _, recipient, _) = restored.next_notice(BotId(1)).ok_or(Error::NotFound)?;
    assert_eq!(notice.kind, NoticeKind::Assigned);
    assert_eq!(recipient, "owner");
    restored.acknowledge_notice(notice);
    restored.acknowledge(delivery);
    let (mut next, _) = Organization::provision(OrgId(1), &[QueueId(7)])?;
    next.restore_workspace(&restored.workspace_data()?)?;
    assert!(next.pending(BotId(1)).is_none());
    assert!(next.next_notice(BotId(1)).is_none());
    let complete = next.receive(event("owner", "finish", "完成 #1"))?;
    assert_eq!(complete.status, Status::Closed);
    let (mut last, _) = Organization::provision(OrgId(1), &[QueueId(7)])?;
    last.restore_workspace(&next.workspace_data()?)?;
    let (notice, _, _, _) = last.next_notice(BotId(1)).ok_or(Error::NotFound)?;
    assert_eq!(notice.kind, NoticeKind::Completed);
    assert_eq!(last.restore_workspace(&data), Err(Error::Conflict));
    Ok(())
}

#[test]
fn recovery_quarantines_interrupted_jobs_and_requires_a_new_github_grant() -> Result<(), Error> {
    let (mut org, _) = fixture("acme/private")?;
    let project = ProjectId(1);
    let job = org
        .claim_issue(project, "acme/private")?
        .ok_or(Error::NotFound)?;
    let checking = org.workspace_data()?;
    org.authorize_creation(&job)?;
    for snapshot in [checking, org.workspace_data()?] {
        let (mut restored, cookie) = Organization::provision(OrgId(1), &[QueueId(7)])?;
        restored.restore_workspace(&snapshot)?;
        assert_eq!(restored.audit().len(), 1);
        assert_eq!(restored.audit()[0].action, "issue.interrupted");
        assert_eq!(
            restored.admin(cookie.expose())?.unresolved().next(),
            Some((TicketId(1), project))
        );
        assert!(matches!(
            restored.claim_issue(project, "acme/private"),
            Err(Error::Forbidden)
        ));
        restored.enable_github();
        assert!(restored.github_binding(project).is_none());
        let mut admin = restored.admin(cookie.expose())?;
        admin.save_github(1, vec![(2, "acme/private".to_owned())])?;
        assert!(restored.claim_issue(project, "acme/private")?.is_none());
    }
    Ok(())
}

#[test]
fn invalid_snapshots_do_not_publish_partial_state() -> Result<(), Error> {
    let (org, _) = fixture("")?;
    let data = org.workspace_data()?;
    for (org_id, queue) in [(2, 7), (1, 8)] {
        let (mut other, _) = Organization::provision(OrgId(org_id), &[QueueId(queue)])?;
        assert_eq!(other.restore_workspace(&data), Err(Error::Invalid));
    }
    let (mut restored, _) = Organization::provision(OrgId(1), &[QueueId(7)])?;
    let empty = restored.workspace_data()?;
    let mut broken = org.workspace_data()?;
    broken.relations.push((1, 2));
    assert_eq!(restored.restore_workspace(&broken), Err(Error::Invalid));
    assert!(restored.workspace_data()? == empty);
    for (field, value) in [("org_id", 2), ("id", 3), ("version", 999), ("reviewer", 1)] {
        let mut broken = org.workspace_data()?;
        let mut rows: serde_json::Value =
            serde_json::from_str(&broken.tickets).map_err(|_| Error::Invalid)?;
        rows[0][field] = serde_json::json!(value);
        broken.tickets = rows.to_string();
        assert_eq!(restored.restore_workspace(&broken), Err(Error::Invalid));
        assert!(restored.workspace_data()? == empty);
    }
    restored.restore_workspace(&data)?;
    assert!(restored.workspace_data()? == data);
    Ok(())
}
