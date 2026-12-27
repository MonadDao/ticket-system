//! The same compiled, script-free stylesheet must reach every SSR entry point.

use sha2::{Digest, Sha256};
use ticket_application::{OrgId, Organization, QueueId};
use ticket_web::{
    Organizations, github_connect, github_selection, platform_directory, platform_login, workspace,
};
use trillium_router::Router;
use trillium_testing::TestServer;

const CSS: &str = include_str!("../styles/generated/workspace.css");

#[test]
fn production_bundle_covers_controls_states_and_responsive_layouts() {
    assert!(CSS.starts_with("/*! tailwindcss v4.3.5 |"));
    for selector in [
        ".btn[data-variant=primary]",
        ".btn[data-variant=outline]",
        ".btn[data-variant=ghost]",
        ".btn[data-variant=destructive]",
        "select.select",
        ".input",
        ".label",
        ".alert",
        ".table th",
        ".badge",
        "[aria-current=page]",
        "--ticket-columns:",
        "grid-template-columns:var(--ticket-columns)",
        "group-open",
        "prefers-reduced-motion:reduce",
        "prefers-color-scheme:dark",
        "focus-visible",
    ] {
        assert!(
            CSS.contains(selector),
            "missing compiled rule for {selector}"
        );
    }
    for tone in ["open", "review", "rejected", "issue", "active", "closed"] {
        assert!(CSS.contains(&format!(".bg-status-{tone}{{")));
        assert!(CSS.contains(&format!(".text-status-{tone}-fg{{")));
    }
    for forbidden in [
        "@apply",
        "@import",
        "@tailwind",
        "@source",
        "url(",
        ".calendar",
    ] {
        assert!(!CSS.contains(forbidden), "unexpected {forbidden} in bundle");
    }
}

fn check_document(html: &str, path: &str) {
    assert_eq!(html.matches("rel=\"stylesheet\"").count(), 1);
    assert!(html.contains(&format!("href=\"{path}\"")));
    for forbidden in ["<script", "<style", " style="] {
        assert!(!html.contains(forbidden));
    }
    for button in html.split("<button ").skip(1) {
        let tag = button.split('>').next().unwrap_or_default();
        assert!(tag.contains("type=\"submit\""));
        assert!(tag.contains("class=\"btn "));
        assert!(tag.contains("data-variant="));
    }
    for link in html.split("<a ").skip(1) {
        let tag = link.split('>').next().unwrap_or_default();
        if tag.contains("class=\"btn") {
            assert!(tag.contains("data-variant="));
        }
    }
    for control in html.split("<input ").skip(1) {
        let tag = control.split('>').next().unwrap_or_default();
        if tag.contains("type=\"checkbox\"") {
            assert!(tag.contains("accent-primary"));
        } else if !tag.contains("type=\"hidden\"") {
            assert!(tag.contains("class=\"input "));
        }
    }
    for select in html.split("<select ").skip(1) {
        assert!(
            select
                .split('>')
                .next()
                .unwrap_or_default()
                .contains("class=\"select ")
        );
    }
}

#[tokio::test]
async fn only_the_content_addressed_bundle_is_public() -> Result<(), Box<dyn std::error::Error>> {
    let (mut tenant, cookie) = Organization::provision(OrgId(1), &[QueueId(7)])?;
    let mut admin = tenant.admin(cookie.expose())?;
    let csrf = admin.csrf().to_owned();
    let mut access = admin.access(QueueId(7))?;
    access.create_ticket("导出接口")?;
    access.create_ticket("导出页面")?;
    let orgs = Organizations::new("https://localhost", vec![tenant])?.with_trial_handoff()?;
    let server = TestServer::new(workspace(orgs, Router::new())).await;
    let path = format!("/assets/workspace-{:x}.css", Sha256::digest(CSS.as_bytes()));
    for page in [
        "/o/1",
        "/o/1/tickets",
        "/o/1?ticket=1",
        "/o/1/sign-in",
        "/o/1/settings/integrations",
        "/o/1/settings/integrations/api",
    ] {
        let response = server
            .get(page)
            .with_request_header("cookie", format!("__Host-ticket={}", cookie.expose()))
            .await;
        response
            .assert_ok()
            .assert_header("cache-control", "private, no-store");
        check_document(std::str::from_utf8(response.body_bytes())?, &path);
    }
    let receipt = server
        .post("/o/1/settings/integrations")
        .with_request_header("cookie", format!("__Host-ticket={}", cookie.expose()))
        .with_request_header("origin", "https://localhost")
        .with_request_header("content-type", "application/x-www-form-urlencoded")
        .with_body(format!(
            "csrf={csrf}&action=issue&queue=7&tickets%3Aread=yes"
        ))
        .await;
    receipt
        .assert_ok()
        .assert_header("cache-control", "private, no-store");
    check_document(std::str::from_utf8(receipt.body_bytes())?, &path);
    for html in [
        platform_login(Some("登录失败")),
        platform_directory(
            "admin".into(),
            "csrf".into(),
            vec![(OrgId(1), "测试".into())],
        ),
        github_connect("https://github.com/".into()),
        github_selection(
            OrgId(1),
            "csrf".into(),
            "proof".into(),
            vec![(2, vec!["test/repo".into()])],
        ),
    ] {
        check_document(&html, &path);
    }
    let css = server.get(&path).await;
    css.assert_ok()
        .assert_header("content-type", "text/css; charset=utf-8")
        .assert_header("cache-control", "public, max-age=31536000, immutable");
    assert!(css.body_bytes() == CSS.as_bytes());
    server
        .build("HEAD", &path)
        .await
        .assert_ok()
        .assert_body("")
        .assert_header("cache-control", "public, max-age=31536000, immutable");
    server
        .post(&path)
        .await
        .assert_status(405)
        .assert_header("cache-control", "private, no-store");
    server
        .get("/assets/workspace.css")
        .await
        .assert_ok()
        .assert_header("cache-control", "private, no-store");
    server
        .get("/assets/workspace-unknown.css")
        .await
        .assert_status(404)
        .assert_header("cache-control", "private, no-store");
    Ok(())
}
