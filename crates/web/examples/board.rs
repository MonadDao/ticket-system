//! Render a real workspace page with synthetic data, without a server or network.
use ticket_application::{
    Error, Incoming, OrgId, Organization, Platform,
    ProjectRole::{Executor, Requester, Reviewer},
    QueueId, RelationAction, TicketId,
};
use ticket_web::{Organizations, workspace};
use trillium_router::Router;
use trillium_testing::TestServer;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let page = std::env::args().nth(1);
    let path = match page.as_deref() {
        Some("login") => {
            println!("{}", ticket_web::platform_login(None));
            return Ok(());
        }
        Some("directory") => {
            let directory = ticket_web::platform_directory(
                "admin".into(),
                "demo-only".into(),
                vec![(OrgId(1), "演示组织".into())],
            );
            println!("{directory}");
            return Ok(());
        }
        Some("github") => {
            let selection = ticket_web::github_selection(
                OrgId(1),
                "demo-only".into(),
                "demo-only".into(),
                vec![(1, vec!["example/mobile".into()])],
            );
            println!("{selection}");
            return Ok(());
        }
        Some("handoff") => "/o/1/sign-in",
        Some("settings") => "/o/1/settings/integrations",
        Some("api") => "/o/1/settings/integrations/api",
        Some("relations") => "/o/1?ticket=1",
        Some("board") | None => "/o/1",
        _ => return Err(Error::Invalid.into()),
    };
    let queue = QueueId(1);
    let (mut org, cookie) = Organization::provision(OrgId(1), &[queue])?;
    let mut admin = org.admin(cookie.expose())?;
    let mut access = admin.access(queue)?;
    let bot = access.add_bot(Platform::WeCom, "demo", "demo")?;
    let author = access.add_member(bot, "林夏")?;
    let second = access.add_member(bot, "周明")?;
    let reviewer = access.add_member(bot, "陈晓")?;
    let dev = access.add_member(bot, "许言")?;
    let support = access.add_member(bot, "姜宁")?;
    let app = admin.create_project(queue, "移动客户端", "example/mobile")?;
    let office = admin.create_project(queue, "办公支持", "")?;
    for (project, executor) in [(app, dev), (office, support)] {
        admin.set_project_roles(project, author, &[Requester])?;
        admin.set_project_roles(project, second, &[Requester])?;
        admin.set_project_roles(project, reviewer, &[Reviewer])?;
        admin.set_project_roles(project, executor, &[Executor])?;
    }
    for (i, (sender, text)) in [
        ("林夏", "建单 P1 修复切换组织后消息数未刷新"),
        ("陈晓", "通过 #1"),
        ("周明", "建单 P2 开通设计团队的共享目录"),
        ("陈晓", "通过 #2"),
        ("姜宁", "完成 #2"),
        ("周明", "建单 P1 支持从通知跳转到工单详情"),
        ("陈晓", "通过 #3"),
        ("林夏", "建单 P2 更换三楼会议室投屏设备"),
        ("陈晓", "通过 #4"),
        ("林夏", "建单 P1 优化弱网下的附件上传进度"),
        ("周明", "建单 P2 申请两台外接显示器"),
    ]
    .into_iter()
    .enumerate()
    {
        org.receive(Incoming {
            platform: Platform::WeCom,
            app: "demo",
            chat: "demo",
            sender,
            message: &i.to_string(),
            mentioned: true,
            text,
        })?;
    }
    let job = org
        .claim_issue(app, "example/mobile")?
        .ok_or(Error::NotFound)?;
    org.resolve_issue(job, Some(12))?;

    org.register_deployment(Platform::WeCom, "demo")?;
    let mut admin = org.admin(cookie.expose())?;
    admin.change_relation(TicketId(1), TicketId(3), 0, RelationAction::Link)?;
    let csrf = admin.csrf().to_owned();
    let orgs = Organizations::new("https://localhost", vec![org])?.with_trial_handoff()?;
    let server = TestServer::new(workspace(orgs, Router::new())).await;
    let response = server
        .get(path)
        .with_request_header("cookie", format!("__Host-ticket={}", cookie.expose()))
        .await;
    if response.status() != trillium::Status::Ok {
        return Err(Error::Unavailable.into());
    }
    let html = std::str::from_utf8(response.body_bytes())?.replace(&csrf, "demo-only");
    if html.contains(cookie.expose()) || html.contains(&csrf) {
        return Err(Error::Forbidden.into());
    }
    println!("{html}");
    Ok(())
}
