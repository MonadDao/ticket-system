//! Render the real organization home with synthetic data, without a server or network.
use axum::{
    body::{Body, to_bytes},
    http::Request,
};
use ticket_application::{
    Error, Incoming, OrgId, Organization, Platform,
    ProjectRole::{Executor, Requester, Reviewer},
    QueueId,
};
use ticket_web::{Organizations, integration_router};
use tower::ServiceExt;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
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

    let router = integration_router(Organizations::new("https://demo.example", vec![org])?);
    let request = Request::builder()
        .uri("/o/1")
        .header("cookie", format!("__Host-ticket={}", cookie.expose()))
        .body(Body::empty())?;
    let response = router.oneshot(request).await?;
    if !response.status().is_success() {
        return Err(Error::Unavailable.into());
    }
    let html = String::from_utf8(to_bytes(response.into_body(), 65536).await?.to_vec())?;
    if html.contains(cookie.expose()) || html.contains("name=\"csrf\"") {
        return Err(Error::Forbidden.into());
    }
    println!("{html}");
    Ok(())
}
