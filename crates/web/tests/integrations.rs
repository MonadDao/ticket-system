//! Exercise the real HTTP router, including browser/API isolation and revocation.
use http::{Method, Request, StatusCode};
use ticket_application::{BotId, Incoming, OrgId, Organization, Platform, QueueId, Scope};
use ticket_web::{Organizations, workspace};
use trillium::Handler;
use trillium_router::Router;
use trillium_testing::{ConnTest, TestServer};

type TestResult<T> = Result<T, Box<dyn std::error::Error>>;

const PAGE: &str = "/o/1/settings/integrations";
const ORIGIN: &str = "https://tickets.example";

#[tokio::test]
async fn route_matching_preserves_methods_and_numeric_parameters() -> TestResult<()> {
    let (org, session) = Organization::provision(OrgId(1), &[QueueId(7)])?;
    let server = test_server(Organizations::new(ORIGIN, vec![org])?).await;

    server
        .build("HEAD", "/o/%31")
        .with_request_header("cookie", format!("__Host-ticket={}", session.expose()))
        .await
        .assert_ok()
        .assert_body("")
        .assert_header("content-type", "text/html; charset=utf-8");
    server.get("/o/invalid").await.assert_status(400);
    for path in ["/o/1/", "/o/1/tickets/", "/o/1/unknown"] {
        server
            .get(path)
            .await
            .assert_status(404)
            .assert_header("cache-control", "private, no-store");
    }
    let response = server.build("OPTIONS", "/o/1").await;
    response
        .assert_status(405)
        .assert_header("x-content-type-options", "nosniff");
    let allow = response
        .response_headers()
        .get_str("allow")
        .ok_or("missing Allow")?;
    assert_eq!(
        allow
            .split(',')
            .map(str::trim)
            .collect::<std::collections::BTreeSet<_>>(),
        ["GET", "HEAD"].into()
    );
    Ok(())
}

#[tokio::test]
async fn management_json_honors_the_existing_body_limit() -> TestResult<()> {
    let (mut org, session) = Organization::provision(OrgId(1), &[QueueId(7)])?;
    let token = org
        .admin(session.expose())?
        .issue(QueueId(7), &[Scope::TicketsCreate])?
        .expose();
    let state = Organizations::new(ORIGIN, vec![org])?;
    let server = test_server(state.clone()).await;
    let input = r#"{"title":"合成工单"}"#;
    let exact_limit = format!("{input}{}", " ".repeat(8192 - input.len()));

    for (body, status) in [(exact_limit.clone(), 201), (format!("{exact_limit} "), 422)] {
        server
            .post("/api/v1/orgs/1/tickets")
            .with_request_header("authorization", format!("Bearer {token}"))
            .with_request_header("content-type", "application/vnd.ticket+json")
            .with_body(body)
            .await
            .assert_status(status);
    }
    state.with_org(OrgId(1), |org| {
        assert_eq!(
            org.audit()
                .iter()
                .filter(|entry| entry.action == "ticket.create")
                .count(),
            1
        );
        Ok(())
    })?;
    Ok(())
}

#[tokio::test]
async fn retrying_a_create_is_scoped_to_the_token_and_original_input() -> TestResult<()> {
    let (mut org, session) = Organization::provision(OrgId(1), &[QueueId(7)])?;
    let mut admin = org.admin(session.expose())?;
    let first = admin.issue(QueueId(7), &[Scope::TicketsCreate])?.expose();
    let other = admin.issue(QueueId(7), &[Scope::TicketsCreate])?.expose();
    let state = Organizations::new(ORIGIN, vec![org])?;
    let router = test_server(state.clone()).await;
    let title = r#"{"title":"打印机离线"}"#;
    let request = |token: &str, body| -> TestResult<Request<Vec<u8>>> {
        let mut req = api("POST", "1/tickets", token, body)?;
        req.headers_mut()
            .insert("idempotency-key", "event-1".parse()?);
        Ok(req)
    };
    let original = send(&router, request(&first, title)?, StatusCode::CREATED).await?;
    let retry = send(&router, request(&first, title)?, StatusCode::CREATED).await?;
    assert_eq!(original, retry);
    send(
        &router,
        request(&first, r#"{"title":"修改后"}"#)?,
        StatusCode::CONFLICT,
    )
    .await?;
    let mut duplicate = request(&first, title)?;
    duplicate
        .headers_mut()
        .append("idempotency-key", "other".parse()?);
    send(&router, duplicate, StatusCode::UNPROCESSABLE_ENTITY).await?;
    let second = send(&router, request(&other, title)?, StatusCode::CREATED).await?;
    assert_ne!(original, second);
    state.with_org(OrgId(1), |org| {
        assert_eq!(
            org.audit()
                .iter()
                .filter(|e| e.action == "ticket.create")
                .count(),
            2
        );
        Ok(())
    })?;
    Ok(())
}

async fn test_server(organizations: Organizations) -> TestServer<impl Handler> {
    TestServer::new(workspace(organizations, Router::new())).await
}

async fn request(router: &TestServer<impl Handler>, req: Request<Vec<u8>>) -> ConnTest {
    let (parts, body) = req.into_parts();
    let path = parts
        .uri
        .path_and_query()
        .map_or("/", |value| value.as_str());
    let mut request = router.build(parts.method.as_str(), path);
    for name in parts.headers.keys() {
        let values = parts
            .headers
            .get_all(name)
            .iter()
            .map(|value| value.as_bytes().to_vec())
            .collect::<Vec<_>>();
        request = request.with_request_header(name.as_str().to_owned(), values);
    }
    request.with_body(body).await
}

async fn send(
    router: &TestServer<impl Handler>,
    req: Request<Vec<u8>>,
    expected: StatusCode,
) -> TestResult<String> {
    let response = request(router, req).await;
    response
        .assert_status(expected.as_u16())
        .assert_header("cache-control", "private, no-store")
        .assert_header("referrer-policy", "no-referrer")
        .assert_header("x-content-type-options", "nosniff");
    Ok(String::from_utf8(response.body_bytes().to_vec())?)
}

fn page(cookie: &str) -> http::request::Builder {
    Request::builder()
        .uri(PAGE)
        .header("cookie", format!("__Host-ticket={cookie}"))
}

fn form(cookie: &str, csrf: &str, input: &str) -> TestResult<Request<Vec<u8>>> {
    Ok(page(cookie)
        .method(Method::POST)
        .header("content-type", "application/x-www-form-urlencoded")
        .header("origin", ORIGIN)
        .body(format!("csrf={csrf}&{input}").into_bytes())?)
}

fn api(method: &str, path: &str, token: &str, input: &'static str) -> TestResult<Request<Vec<u8>>> {
    Ok(Request::builder()
        .method(method)
        .uri(format!("/api/v1/orgs/{path}"))
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(input.as_bytes().to_vec())?)
}

#[tokio::test]
async fn admin_configures_chat_then_api_closes_and_revocation_takes_effect() -> TestResult<()> {
    let (mut a, session) = Organization::provision(OrgId(1), &[QueueId(7)])?;
    let (b, _) = Organization::provision(OrgId(2), &[QueueId(7)])?;
    let cookie = session.expose();
    let csrf = a.admin(cookie)?.csrf().to_owned();
    let state = Organizations::new(ORIGIN, vec![a, b])?;
    let router = test_server(state.clone()).await;
    let settings = send(&router, page(cookie).body(Vec::new())?, StatusCode::OK).await?;
    for expected in ["企业微信", "飞书", "钉钉", "members:write", &csrf] {
        assert!(settings.contains(expected));
    }

    let add = "action=add_bot&queue=7&platform=feishu&app=t%2Fdemo&chat=room";
    send(&router, form(cookie, &csrf, add)?, StatusCode::SEE_OTHER).await?;
    for input in [
        "action=add_member&queue=7&id=1&sender=bob",
        "action=disable_member&queue=7&id=1",
        "action=enable_member&queue=7&id=1",
        "action=disable_bot&queue=7&id=1",
        "action=enable_bot&queue=7&id=1",
    ] {
        send(&router, form(cookie, &csrf, input)?, StatusCode::SEE_OTHER).await?;
    }
    let page_html = send(&router, page(cookie).body(Vec::new())?, StatusCode::OK).await?;
    assert!(page_html.contains("bob"));
    let issue = "action=issue&queue=7&members%3Awrite=yes&tickets%3Aread=yes&tickets%3Aclose=yes";
    let receipt = send(&router, form(cookie, &csrf, issue)?, StatusCode::OK).await?;
    let token = receipt
        .split_once("<code>")
        .and_then(|(_, s)| s.split_once("</code>"))
        .ok_or("missing credential")?
        .0;
    assert!(token.starts_with("tkt_1."));
    let settings = send(&router, page(cookie).body(Vec::new())?, StatusCode::OK).await?;
    assert!(!settings.contains(token));

    let add_member = r#"{"bot_id":1,"sender":"alice"}"#;
    send(
        &router,
        api("POST", "1/members", token, add_member)?,
        StatusCode::CREATED,
    )
    .await?;
    send(
        &router,
        api("POST", "2/members", token, add_member)?,
        StatusCode::UNAUTHORIZED,
    )
    .await?;
    send(
        &router,
        api("GET", "1/members", token, "")?,
        StatusCode::FORBIDDEN,
    )
    .await?;
    send(
        &router,
        api("GET", "1/bots", token, "")?,
        StatusCode::FORBIDDEN,
    )
    .await?;
    let request = r#"{"bot_id":1,"sender":"eve","role":"admin"}"#;
    send(
        &router,
        api("POST", "1/members", token, request)?,
        StatusCode::UNPROCESSABLE_ENTITY,
    )
    .await?;
    state.with_org(OrgId(1), |org| {
        org.receive(Incoming {
            platform: Platform::Feishu,
            app: "t/demo",
            chat: "room",
            sender: "alice",
            message: "m1",
            mentioned: true,
            text: "建单 VPN 连接失败",
        })
    })?;
    let ticket = send(
        &router,
        api("GET", "1/tickets/1", token, "")?,
        StatusCode::OK,
    )
    .await?;
    assert!(ticket.contains("VPN 连接失败"));
    for expected in [StatusCode::NO_CONTENT, StatusCode::CONFLICT] {
        send(
            &router,
            api("POST", "1/tickets/1/close", token, r#"{"version":1}"#)?,
            expected,
        )
        .await?;
    }
    state.with_org(OrgId(1), |org| {
        let (_, route, reply) = org
            .pending(BotId(1))
            .ok_or(ticket_application::Error::NotFound)?;
        assert_eq!(route.chat, "room");
        assert_eq!(reply.to_string(), "工单 #1 · 已关闭");
        Ok(())
    })?;
    send(
        &router,
        form(cookie, &csrf, "action=revoke&id=1")?,
        StatusCode::SEE_OTHER,
    )
    .await?;
    send(
        &router,
        api("GET", "1/tickets/1", token, "")?,
        StatusCode::UNAUTHORIZED,
    )
    .await?;
    Ok(())
}

#[tokio::test]
async fn browser_and_machine_credentials_are_not_interchangeable() -> TestResult<()> {
    let (mut org, session) = Organization::provision(OrgId(1), &[QueueId(7)])?;
    let cookie = session.expose();
    let mut admin = org.admin(cookie)?;
    let token = admin.issue(QueueId(7), &[Scope::BotsWrite])?.expose();
    let csrf = admin.csrf().to_owned();
    let state = Organizations::new(ORIGIN, vec![org])?;
    let router = test_server(state.clone()).await;
    let issue = "action=issue&queue=7&bots%3Awrite=yes";
    send(
        &router,
        form(cookie, "incorrect", issue)?,
        StatusCode::FORBIDDEN,
    )
    .await?;
    let mut cross_site = form(cookie, &csrf, issue)?;
    cross_site
        .headers_mut()
        .insert("origin", "https://untrusted.example".parse()?);
    send(&router, cross_site, StatusCode::FORBIDDEN).await?;
    send(
        &router,
        form(&token, &csrf, issue)?,
        StatusCode::UNAUTHORIZED,
    )
    .await?;
    send(
        &router,
        form(cookie, &csrf, "action=issue&queue=7&superadmin=yes")?,
        StatusCode::UNPROCESSABLE_ENTITY,
    )
    .await?;
    send(
        &router,
        api("GET", "1/bots", cookie, "")?,
        StatusCode::UNAUTHORIZED,
    )
    .await?;
    let mut req = api("GET", "1/bots", &token, "")?;
    req.headers_mut()
        .append("authorization", "Bearer invalid".parse()?);
    send(&router, req, StatusCode::UNAUTHORIZED).await?;
    let only_cookie = page(cookie).uri("/api/v1/orgs/1/bots").body(Vec::new())?;
    send(&router, only_cookie, StatusCode::UNAUTHORIZED).await?;
    state.with_org(OrgId(1), |org| {
        assert_eq!(org.audit().len(), 1);
        Ok(())
    })?;
    Ok(())
}

#[tokio::test]
async fn management_api_is_limited_to_explicit_operations() -> TestResult<()> {
    let (mut org, session) = Organization::provision(OrgId(1), &[QueueId(7)])?;
    let mut admin = org.admin(session.expose())?;
    let token = admin.issue(QueueId(7), &Scope::ALL)?.expose();
    let read = admin.issue(QueueId(7), &[Scope::TicketsRead])?.expose();
    let router = test_server(Organizations::new(ORIGIN, vec![org])?).await;
    let bot = r#"{"platform":"dingtalk","app":"t/a","chat":"room"}"#;
    let member = r#"{"bot_id":1,"sender":"alice"}"#;
    let disable = r#"{"enabled":false}"#;
    let title = r#"{"title":"重置账号"}"#;
    for (path, body) in [("1/bots", bot), ("1/members", member), ("1/tickets", title)] {
        send(
            &router,
            api("POST", path, &read, body)?,
            StatusCode::FORBIDDEN,
        )
        .await?;
        send(
            &router,
            api("POST", path, &token, body)?,
            StatusCode::CREATED,
        )
        .await?;
    }
    for path in ["1/bots/1", "1/members/1"] {
        send(
            &router,
            api("PATCH", path, &read, disable)?,
            StatusCode::FORBIDDEN,
        )
        .await?;
        send(
            &router,
            api("PATCH", path, &token, disable)?,
            StatusCode::NO_CONTENT,
        )
        .await?;
    }
    for path in ["1/bots", "1/members"] {
        let body = send(&router, api("GET", path, &token, "")?, StatusCode::OK).await?;
        assert!(body.contains(r#""enabled":false"#));
    }
    send(
        &router,
        api("POST", "1/tickets/1/close", &read, r#"{"version":1}"#)?,
        StatusCode::FORBIDDEN,
    )
    .await?;
    let body = send(
        &router,
        api("GET", "1/tickets/1", &read, "")?,
        StatusCode::OK,
    )
    .await?;
    assert!(body.contains("open"));
    Ok(())
}

#[tokio::test]
async fn project_settings_are_browser_only_and_tokens_are_project_bound() -> TestResult<()> {
    let (mut org, session) = Organization::provision(OrgId(1), &[QueueId(7)])?;
    let cookie = session.expose();
    let mut admin = org.admin(cookie)?;
    let csrf = admin.csrf().to_owned();
    let queue_token = admin.issue(QueueId(7), &Scope::ALL)?.expose();
    let state = Organizations::new(ORIGIN, vec![org])?;
    let router = test_server(state.clone()).await;
    for input in [
        "action=add_bot&queue=7&platform=wecom&app=bot&chat=room",
        "action=add_member&queue=7&id=1&sender=alice",
        "action=add_member&queue=7&id=1&sender=ben",
        "action=add_member&queue=7&id=1&sender=chen",
        "action=create_project&queue=7&name=alpha&repository=example%2Fprivate",
        "action=create_project&queue=7&name=beta&repository=example%2Fsecond",
        "action=rename_project&project=2&name=%3Cscript%3E",
        "action=set_roles&project=1&member=1&requester=yes&reviewer=yes",
        "action=set_roles&project=1&member=2&reviewer=yes",
        "action=set_roles&project=1&member=3&executor=yes",
        "action=set_roles&project=2&member=1&observer=yes",
    ] {
        send(&router, form(cookie, &csrf, input)?, StatusCode::SEE_OTHER).await?;
    }
    let html = send(&router, page(cookie).body(Vec::new())?, StatusCode::OK).await?;
    for label in [
        "P1 · alpha",
        "P2 · &lt;script&gt;",
        "提出人",
        "审查人",
        "执行人 chen",
        "完成通知人",
    ] {
        assert!(html.contains(label), "{label}");
    }
    assert!(!html.contains("<script>"));
    let grant = "action=set_roles&project=1&member=2&executor=yes";
    send(
        &router,
        form(&queue_token, &csrf, grant)?,
        StatusCode::UNAUTHORIZED,
    )
    .await?;
    send(
        &router,
        form(cookie, "wrong", grant)?,
        StatusCode::FORBIDDEN,
    )
    .await?;
    send(
        &router,
        form(
            cookie,
            &csrf,
            "action=set_roles&project=1&member=2&platform_admin=yes",
        )?,
        StatusCode::UNPROCESSABLE_ENTITY,
    )
    .await?;
    send(
        &router,
        form(
            cookie,
            &csrf,
            "action=issue_project&project=1&tickets%3Aclose=yes",
        )?,
        StatusCode::UNPROCESSABLE_ENTITY,
    )
    .await?;
    let receipt = send(
        &router,
        form(
            cookie,
            &csrf,
            "action=issue_project&project=1&tickets%3Acreate=yes&tickets%3Aread=yes",
        )?,
        StatusCode::OK,
    )
    .await?;
    let token = receipt
        .split_once("<code>")
        .and_then(|(_, s)| s.split_once("</code>"))
        .ok_or("missing token")?
        .0;
    send(
        &router,
        api(
            "POST",
            "1/tickets",
            token,
            r#"{"title":"test","project_id":2}"#,
        )?,
        StatusCode::UNPROCESSABLE_ENTITY,
    )
    .await?;
    send(
        &router,
        api("POST", "1/tickets", token, r#"{"title":"test"}"#)?,
        StatusCode::CREATED,
    )
    .await?;
    let data = send(
        &router,
        api("GET", "1/tickets/1", token, "")?,
        StatusCode::OK,
    )
    .await?;
    let ticket: serde_json::Value = serde_json::from_str(&data)?;
    assert_eq!(ticket["status"], "pending_review");
    assert_eq!(ticket["project_id"], 1);
    send(
        &router,
        api("GET", "1/tickets/1", &queue_token, "")?,
        StatusCode::NOT_FOUND,
    )
    .await?;
    send(
        &router,
        api("POST", "1/tickets/1/close", token, r#"{"version":1}"#)?,
        StatusCode::FORBIDDEN,
    )
    .await?;
    Ok(())
}

fn home(cookie: &str, path: &str) -> TestResult<Request<Vec<u8>>> {
    Ok(page(cookie).uri(path).body(Vec::new())?)
}

#[tokio::test]
async fn home_scopes_groups_counts_and_filters_before_rendering() -> TestResult<()> {
    use ticket_application::ProjectRole::{Observer, Requester};
    let (mut org, session) = Organization::provision(OrgId(1), &[QueueId(7)])?;
    let (other, _) = Organization::provision(OrgId(2), &[QueueId(7)])?;
    let cookie = session.expose();
    let mut admin = org.admin(cookie)?;
    let mut queue = admin.access(QueueId(7))?;
    let bot = queue.add_bot(Platform::WeCom, "bot", "room")?;
    let member = queue.add_member(bot, "li")?;
    queue.create_ticket("历史队列工单")?;
    let visible = admin.create_project(QueueId(7), "办公 <A>", "")?;
    let hidden = admin.create_project(QueueId(7), "内部开发", "example/secret")?;
    admin.set_project_roles(visible, member, &[Requester])?;
    admin.set_project_roles(hidden, member, &[Observer])?;
    let ordinary = admin
        .issue_project(visible, &[Scope::TicketsCreate])?
        .expose();
    let development = admin
        .issue_project(hidden, &[Scope::TicketsCreate])?
        .expose();
    org.bearer(&ordinary)?.create_ticket("他人的申请")?;
    org.bearer(&development)?
        .create_ticket("另一个项目的申请")?;
    org.receive(Incoming {
        platform: Platform::WeCom,
        app: "bot",
        chat: "room",
        sender: "li",
        message: "one",
        mentioned: true,
        text: "建单 P1 <script>打印机</script>",
    })?;
    let member_cookie = org.start_member_session(member)?.expose();
    let state = Organizations::new(ORIGIN, vec![org, other])?;
    let router = test_server(state.clone()).await;
    let admin_page = send(&router, home(cookie, "/o/1")?, StatusCode::OK).await?;
    for label in [
        "工单管理",
        "项目设置",
        "全部项目</span><small>4",
        "普通项目",
        "开发项目",
        "未归类",
        "他人的申请",
        "另一个项目的申请",
        "历史队列工单",
    ] {
        assert!(admin_page.contains(label), "{label}");
    }
    assert!(!admin_page.contains("example/secret"));
    let legacy = send(&router, home(cookie, "/o/1?project=0")?, StatusCode::OK).await?;
    assert!(legacy.contains("历史队列工单"));
    assert!(!legacy.contains("他人的申请"));
    let scoped = send(
        &router,
        home(cookie, "/o/1?project=1&status=pending_review")?,
        StatusCode::OK,
    )
    .await?;
    assert!(scoped.contains("他人的申请"));
    assert!(!scoped.contains("另一个项目的申请"));
    let user = send(
        &router,
        home(&member_cookie, "/o/1/tickets")?,
        StatusCode::OK,
    )
    .await?;
    for present in [
        "与我相关",
        "办公 &lt;A&gt;",
        "&lt;script&gt;打印机&lt;/script&gt;",
        "全部项目</span><small>1",
        "待审查<small>1",
    ] {
        assert!(user.contains(present), "{present}");
    }
    for absent in [
        "<script>",
        "他人的申请",
        "另一个项目的申请",
        "内部开发",
        "历史队列工单",
        "未归类",
        "项目设置",
        "settings/integrations",
        "通过审查",
        "project=2",
    ] {
        assert!(!user.contains(absent), "{absent}");
    }
    let empty = send(
        &router,
        home(&member_cookie, "/o/1?project=1&status=closed")?,
        StatusCode::OK,
    )
    .await?;
    assert!(empty.contains("当前筛选下没有工单"));
    assert!(!empty.contains("打印机"));
    for path in ["/o/1?project=2", "/o/1?project=0", "/o/1?project=999"] {
        send(&router, home(&member_cookie, path)?, StatusCode::NOT_FOUND).await?;
    }
    for path in [
        "/o/1?admin=true",
        "/o/1?project=1&project=2",
        "/o/1?status=unknown",
    ] {
        send(
            &router,
            home(&member_cookie, path)?,
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await?;
    }
    for (credential, path) in [
        (&member_cookie[..], "/o/2"),
        (cookie, "/o/2"),
        (&member_cookie[..], PAGE),
        (&ordinary[..], "/o/1"),
    ] {
        send(&router, home(credential, path)?, StatusCode::UNAUTHORIZED).await?;
    }
    send(
        &router,
        Request::get("/o/1").body(Vec::new())?,
        StatusCode::UNAUTHORIZED,
    )
    .await?;
    state.with_org(OrgId(1), |org| {
        org.admin(cookie)?.set_project_roles(visible, member, &[])
    })?;
    let revoked = send(&router, home(&member_cookie, "/o/1")?, StatusCode::OK).await?;
    assert!(revoked.contains("暂无与你相关的工单"));
    assert!(!revoked.contains("打印机"));
    assert!(!revoked.contains("办公"));
    Ok(())
}

#[tokio::test]
async fn repository_is_optional_and_only_admin_can_change_the_route() -> TestResult<()> {
    let (mut org, session) = Organization::provision(OrgId(1), &[QueueId(7)])?;
    let cookie = session.expose();
    let mut admin = org.admin(cookie)?;
    let csrf = admin.csrf().to_owned();
    let mut access = admin.access(QueueId(7))?;
    let bot = access.add_bot(Platform::WeCom, "bot", "room")?;
    let member = access.add_member(bot, "li")?;
    let user = org.start_member_session(member)?.expose();
    let router = test_server(Organizations::new(ORIGIN, vec![org])?).await;
    let create = "action=create_project&name=office&queue=7";
    send(&router, form(cookie, &csrf, create)?, StatusCode::SEE_OTHER).await?;
    let ordinary = send(&router, home(cookie, PAGE)?, StatusCode::OK).await?;
    assert!(ordinary.contains("普通项目 · 队列 7"));
    let set = "action=set_repository&project=1&repository=Example%2FMobile";
    send(&router, form(&user, &csrf, set)?, StatusCode::UNAUTHORIZED).await?;
    send(&router, form(cookie, "wrong", set)?, StatusCode::FORBIDDEN).await?;
    for malformed in [
        "action=set_repository&project=1",
        "action=set_repository&project=1&repository=..%2Fprivate",
        "action=set_repository&project=1&repository=&type=development",
    ] {
        send(
            &router,
            form(cookie, &csrf, malformed)?,
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await?;
    }
    send(&router, form(cookie, &csrf, set)?, StatusCode::SEE_OTHER).await?;
    let dev = send(&router, home(cookie, PAGE)?, StatusCode::OK).await?;
    assert!(dev.contains("开发项目 · 私有仓库 example/mobile"));
    send(
        &router,
        form(cookie, &csrf, "action=set_repository&project=1&repository=")?,
        StatusCode::SEE_OTHER,
    )
    .await?;
    let cleared = send(&router, home(cookie, PAGE)?, StatusCode::OK).await?;
    assert!(!cleared.contains("example/mobile"));
    assert!(cleared.contains("普通项目 · 队列 7"));
    let css = router.get("/assets/workspace.css").await;
    css.assert_ok()
        .assert_header("content-type", "text/css; charset=utf-8");
    let policy = css
        .response_headers()
        .get_str("content-security-policy")
        .ok_or("missing CSP")?;
    assert!(policy.contains("style-src 'self'"));
    assert!(policy.contains("default-src 'none'"));
    assert!(!policy.contains("unsafe-inline"));
    Ok(())
}

fn decision(cookie: &str, html: &str, action: &str) -> TestResult<Request<Vec<u8>>> {
    let field = |name: &str| -> TestResult<&str> {
        Ok(html
            .split_once(&format!("name=\"{name}\" value=\""))
            .and_then(|(_, tail)| tail.split_once('"'))
            .ok_or("missing form field")?
            .0)
    };
    let input = format!(
        "version={}&routing={}&action={action}",
        field("version")?,
        field("routing")?
    );
    let mut req = form(cookie, field("csrf")?, &input)?;
    *req.uri_mut() = "/o/1/tickets/1/decision".parse()?;
    Ok(req)
}

#[tokio::test]
async fn browser_decisions_check_origin_csrf_self_review_assignment_and_freshness() -> TestResult<()>
{
    use ticket_application::ProjectRole::{Executor, Requester, Reviewer};
    let (mut org, session) = Organization::provision(OrgId(1), &[QueueId(7)])?;
    let (other, _) = Organization::provision(OrgId(2), &[QueueId(7)])?;
    let cookie = session.expose();
    let mut admin = org.admin(cookie)?;
    let mut access = admin.access(QueueId(7))?;
    let bot = access.add_bot(Platform::WeCom, "bot", "room")?;
    let author = access.add_member(bot, "li")?;
    let reviewer = access.add_member(bot, "chen")?;
    let executor = access.add_member(bot, "lu")?;
    let project = admin.create_project(QueueId(7), "办公", "example/dev")?;
    admin.set_project_roles(project, author, &[Requester, Reviewer])?;
    admin.set_project_roles(project, reviewer, &[Reviewer])?;
    admin.set_project_roles(project, executor, &[Executor])?;
    org.receive(Incoming {
        platform: Platform::WeCom,
        app: "bot",
        chat: "room",
        sender: "li",
        message: "one",
        mentioned: true,
        text: "建单 P1 打印机",
    })?;
    let li = org.start_member_session(author)?.expose();
    let chen = org.start_member_session(reviewer)?.expose();
    let lu = org.start_member_session(executor)?.expose();
    let li_csrf = org.board(&li)?.csrf().ok_or("missing csrf")?.to_owned();
    let state = Organizations::new(ORIGIN, vec![org, other])?;
    let router = test_server(state.clone()).await;
    let own = send(&router, home(&li, "/o/1")?, StatusCode::OK).await?;
    assert!(!own.contains("通过审查"));
    let review = send(&router, home(&chen, "/o/1")?, StatusCode::OK).await?;
    assert!(review.contains("通过审查"));
    assert!(review.contains("驳回"));
    let chen_csrf = state.with_org(OrgId(1), |org| {
        Ok(org
            .board(&chen)?
            .csrf()
            .ok_or(ticket_application::Error::Unavailable)?
            .to_owned())
    })?;
    let forged = review.replacen(&chen_csrf, &li_csrf, 1);
    send(
        &router,
        decision(&li, &forged, "approve")?,
        StatusCode::FORBIDDEN,
    )
    .await?;
    send(
        &router,
        decision(&chen, &forged, "approve")?,
        StatusCode::FORBIDDEN,
    )
    .await?;
    let mut cross = decision(&chen, &review, "approve")?;
    *cross.uri_mut() = "/o/2/tickets/1/decision".parse()?;
    send(&router, cross, StatusCode::UNAUTHORIZED).await?;
    let mut foreign = decision(&chen, &review, "approve")?;
    foreign
        .headers_mut()
        .insert("origin", "https://elsewhere.example".parse()?);
    send(&router, foreign, StatusCode::FORBIDDEN).await?;
    for action in [
        "approve_direct",
        "approve&role=admin",
        "approve&action=finish",
    ] {
        send(
            &router,
            decision(&chen, &review, action)?,
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await?;
    }
    state.with_org(OrgId(1), |org| {
        org.admin(cookie)?.set_repository(project, "")
    })?;
    send(
        &router,
        decision(&chen, &review, "approve")?,
        StatusCode::CONFLICT,
    )
    .await?;
    let current = send(&router, home(&chen, "/o/1")?, StatusCode::OK).await?;
    send(
        &router,
        decision(&chen, &current, "approve")?,
        StatusCode::SEE_OTHER,
    )
    .await?;
    send(
        &router,
        decision(&chen, &current, "approve")?,
        StatusCode::CONFLICT,
    )
    .await?;
    let execution = send(&router, home(&lu, "/o/1")?, StatusCode::OK).await?;
    assert!(execution.contains("标记完成"));
    state.with_org(OrgId(1), |org| {
        org.admin(cookie)?
            .set_project_roles(project, author, &[Requester, Executor])
    })?;
    send(
        &router,
        decision(&lu, &execution, "finish")?,
        StatusCode::NOT_FOUND,
    )
    .await?;
    let reassigned = send(&router, home(&li, "/o/1")?, StatusCode::OK).await?;
    send(
        &router,
        decision(&li, &reassigned, "finish")?,
        StatusCode::SEE_OTHER,
    )
    .await?;
    let done = send(&router, home(&li, "/o/1")?, StatusCode::OK).await?;
    assert!(done.contains("已关闭"));
    assert!(!done.contains("标记完成"));
    state.with_org(OrgId(1), |org| {
        for action in ["ticket.approve", "ticket.finish"] {
            assert_eq!(org.audit().iter().filter(|e| e.action == action).count(), 1);
        }
        Ok(())
    })?;
    Ok(())
}

#[tokio::test]
async fn admin_explicitly_deploys_one_app_and_stop_revokes_old_workers() -> TestResult<()> {
    use ticket_application::{DeploymentId, Error, LinkState};
    let (mut org, session) = Organization::provision(OrgId(1), &[QueueId(7)])?;
    let (mut other, _) = Organization::provision(OrgId(2), &[QueueId(7)])?;
    let one = org.register_deployment(Platform::Feishu, "company/selected")?;
    let idle = org.register_deployment(Platform::WeCom, "idle")?;
    assert_eq!(
        org.register_deployment(Platform::WeCom, "idle"),
        Err(Error::Conflict)
    );
    assert_eq!(
        other.register_deployment(Platform::DingTalk, "other/app")?,
        one
    );
    let cookie = session.expose();
    let mut admin = org.admin(cookie)?;
    let csrf = admin.csrf().to_owned();
    let token = admin.issue(QueueId(7), &Scope::ALL)?.expose();
    let mut queue = admin.access(QueueId(7))?;
    let bot = queue.add_bot(Platform::WeCom, "idle", "room")?;
    let member = queue.add_member(bot, "li")?;
    let user = org.start_member_session(member)?.expose();
    let state = Organizations::new(ORIGIN, vec![org, other])?;
    let router = test_server(state.clone()).await;
    let start = "action=start_deployment&deployment=1&revision=0";
    let stop = "action=stop_deployment&deployment=1&revision=1";
    for denied in [&user, &token] {
        send(
            &router,
            form(denied, &csrf, start)?,
            StatusCode::UNAUTHORIZED,
        )
        .await?;
    }
    let mut cross = form(cookie, &csrf, start)?;
    *cross.uri_mut() = "/o/2/settings/integrations".parse()?;
    send(&router, cross, StatusCode::UNAUTHORIZED).await?;
    let mut forged = form(cookie, &csrf, start)?;
    forged.headers_mut().remove("origin");
    send(&router, forged, StatusCode::FORBIDDEN).await?;
    send(&router, form(cookie, "bad", start)?, StatusCode::FORBIDDEN).await?;
    for extra in [
        "&app=foreign",
        "&secret=unsafe",
        "&deployment=2",
        "&platform=dingtalk",
        "&url=example",
    ] {
        send(
            &router,
            form(cookie, &csrf, &format!("{start}{extra}"))?,
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await?;
    }
    send(
        &router,
        form(
            cookie,
            &csrf,
            "action=start_deployment&deployment=99&revision=0",
        )?,
        StatusCode::NOT_FOUND,
    )
    .await?;
    let other_platform = r#"{"platform":"dingtalk","app":"other/app","chat":"room"}"#;
    send(
        &router,
        api("POST", "1/bots", &token, other_platform)?,
        StatusCode::NOT_FOUND,
    )
    .await?;
    for group in ["room", "second"] {
        let bind = format!("action=bind_group&deployment=1&queue=7&chat={group}");
        send(&router, form(cookie, &csrf, &bind)?, StatusCode::SEE_OTHER).await?;
    }
    let before = send(&router, home(cookie, PAGE)?, StatusCode::OK).await?;
    assert!(before.contains("company/selected · 已启用 2 个群"));
    assert!(!before.contains("other/app"));
    assert!(!before.contains("已连接"));
    send(&router, form(cookie, &csrf, start)?, StatusCode::SEE_OTHER).await?;
    send(&router, form(cookie, &csrf, start)?, StatusCode::CONFLICT).await?;
    let queued = send(&router, home(cookie, PAGE)?, StatusCode::OK).await?;
    assert!(queued.contains("等待连接"));
    assert!(!queued.contains("已连接"));
    let run = state.with_org(OrgId(1), |org| {
        assert_eq!(org.deployment(idle)?.state(), LinkState::Stopped);
        let run = org.deployment(one)?.run().ok_or(Error::NotFound)?;
        assert_eq!(run.routes(org)?, [BotId(2), BotId(3)]);
        run.report(org, LinkState::Connecting)?;
        run.report(org, LinkState::Online)?;
        Ok(run)
    })?;
    state.with_org(OrgId(2), |org| {
        assert_eq!(run.report(org, LinkState::Online), Err(Error::Forbidden));
        assert_eq!(org.deployment(DeploymentId(1))?.state(), LinkState::Stopped);
        Ok(())
    })?;
    let active = send(&router, home(cookie, PAGE)?, StatusCode::OK).await?;
    assert!(active.contains("已连接"));
    send(
        &router,
        api("PATCH", "1/bots/2", &token, r#"{"enabled":false}"#)?,
        StatusCode::NO_CONTENT,
    )
    .await?;
    state.with_org(OrgId(1), |org| {
        assert_eq!(run.routes(org)?, [BotId(3)]);
        Ok(())
    })?;
    send(&router, form(cookie, &csrf, stop)?, StatusCode::SEE_OTHER).await?;
    send(
        &router,
        form(
            cookie,
            &csrf,
            "action=start_deployment&deployment=1&revision=2",
        )?,
        StatusCode::SEE_OTHER,
    )
    .await?;
    state.with_org(OrgId(1), |org| {
        assert_eq!(run.routes(org), Err(Error::Forbidden));
        assert_eq!(run.report(org, LinkState::Online), Err(Error::Forbidden));
        assert_eq!(org.deployment(one)?.state(), LinkState::Queued);
        assert_eq!(
            org.audit()
                .iter()
                .filter(|a| a.action == "deployment.start")
                .count(),
            2
        );
        assert_eq!(
            org.audit()
                .iter()
                .filter(|a| a.action == "deployment.stop")
                .count(),
            1
        );
        Ok(())
    })?;
    Ok(())
}

#[tokio::test]
async fn github_projects_accept_only_a_repository_id_verified_for_the_current_organization()
-> TestResult<()> {
    let (mut a, ca) = Organization::provision(OrgId(1), &[QueueId(7)])?;
    let (mut b, cb) = Organization::provision(OrgId(2), &[QueueId(7)])?;
    a.enable_github();
    b.enable_github();
    a.admin(ca.expose())?
        .save_github(10, vec![(15, "private/one".to_owned())])?;
    b.admin(cb.expose())?
        .save_github(20, vec![(25, "second/private".to_owned())])?;
    let csrf = a.admin(ca.expose())?.csrf().to_owned();
    let state = Organizations::new(ORIGIN, vec![a, b])?;
    let router = test_server(state.clone()).await;
    let html = send(&router, home(ca.expose(), PAGE)?, StatusCode::OK).await?;
    assert!(html.contains("private/one"));
    assert!(!html.contains("second/private"));
    for (value, status) in [
        ("25", StatusCode::FORBIDDEN),
        ("private%2Fone", StatusCode::UNPROCESSABLE_ENTITY),
        ("15", StatusCode::SEE_OTHER),
    ] {
        let body = format!("action=create_project&queue=7&name=one&repository={value}");
        send(&router, form(ca.expose(), &csrf, &body)?, status).await?;
    }
    state.with_org(OrgId(1), |org| {
        let mut admin = org.admin(ca.expose())?;
        assert_eq!(admin.projects().count(), 1);
        assert_eq!(
            admin
                .github_binding(ticket_application::ProjectId(1))
                .map(ticket_application::GithubRepository::id),
            Some(15)
        );
        admin.disconnect_github(10);
        Ok(())
    })?;
    let html = send(&router, home(ca.expose(), PAGE)?, StatusCode::OK).await?;
    assert!(html.contains("仓库授权不可用"));
    assert!(!html.contains("value=\"15\""));
    Ok(())
}
