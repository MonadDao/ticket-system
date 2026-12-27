use super::*;
use serde_json::json;
use ticket_application::{DeploymentId, LinkState};
use trillium_testing::TestServer;

mod workspace_restart;
mod workspace_rollback;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[tokio::test]
#[ignore = "cargo verify db provisions platform accounts and roles in an isolated cluster"]
async fn platform_login_with_postgres_is_isolated_and_revocable() -> TestResult {
    use sqlx::{Connection, PgConnection};
    use trillium::Status;

    let socket = env::var("TICKET_TEST_PG_SOCKET")?;
    let dsn = |user| format!("postgresql://{user}@localhost/postgres?host={socket}");
    assert!(matches!(
        PostgresPlatformAuth::connect(&dsn("test_owner")).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        PostgresPlatformAuth::connect(&dsn("ticket_model_app")).await,
        Err(Error::Forbidden) | Err(Error::Unavailable)
    ));
    let mut owner = PgConnection::connect(&dsn("test_owner")).await?;
    let (_, login_secret) = ticket_auth::Verifier::issue().map_err(|_| Error::Unavailable)?;
    let password = login_secret.expose();
    let hash = hash_platform_password(password)?;
    sqlx::query(
        "UPDATE ticket_platform.platform_admins SET password_hash = $1 WHERE username = 'admin'",
    )
    .bind(&hash)
    .execute(&mut owner)
    .await?;
    let mut configured = config();
    configured["organizations"][0]["name"] = json!("合成试点组织");
    let mut server = Server::configure(&serde_json::to_vec(&configured)?, None).await?;
    let org_cookie = server
        .sessions
        .get(&OrgId(1))
        .ok_or(Error::NotFound)?
        .expose();
    let store = PostgresPlatformAuth::connect(&dsn("ticket_platform_web")).await?;
    server.platform = Some(platform::Platform::new(store, server.registry.clone())?);
    let http = TestServer::new(server.http_app()).await;
    let origin = "https://tickets.example";
    let directory = "/platform/organizations";
    let login = |from, name, password| {
        http.post("/platform/login")
            .with_request_header("origin", from)
            .with_request_header("content-type", "application/x-www-form-urlencoded")
            .with_body(format!("username={name}&password={password}"))
    };
    let read_directory = |cookie| http.get(directory).with_request_header("cookie", cookie);
    let logout = |cookie, from, csrf| {
        http.post("/platform/logout")
            .with_request_header("cookie", cookie)
            .with_request_header("origin", from)
            .with_request_header("content-type", "application/x-www-form-urlencoded")
            .with_body(format!("csrf={csrf}"))
    };

    http.get("/platform/login").await.assert_ok();
    http.get(directory).await.assert_status(Status::SeeOther);
    read_directory(format!("__Host-ticket={org_cookie}"))
        .await
        .assert_status(Status::SeeOther);
    login("https://other.example", "admin", password)
        .await
        .assert_status(Status::Forbidden);
    let wrong = login(origin, "admin", "synthetic-incorrect-password").await;
    wrong.assert_status(Status::Unauthorized);
    assert!(wrong.response_headers().get_str("set-cookie").is_none());
    let unknown = login(origin, "absent", password).await;
    unknown.assert_status(Status::Unauthorized);
    assert_eq!(wrong.body_bytes(), unknown.body_bytes());

    let signed_in = login(origin, "admin", password).await;
    signed_in
        .assert_status(Status::SeeOther)
        .assert_header("location", directory);
    let issued = signed_in
        .response_headers()
        .get_str("set-cookie")
        .ok_or(Error::NotFound)?;
    for flag in [
        "__Host-ticket-platform=",
        "Path=/",
        "HttpOnly",
        "Secure",
        "SameSite=Strict",
        "Max-Age=1800",
    ] {
        assert!(issued.contains(flag));
    }
    let cookie = issued.split(';').next().ok_or(Error::Invalid)?.to_owned();
    let portal = read_directory(cookie.clone()).await;
    portal
        .assert_ok()
        .assert_header("cache-control", "private, no-store");
    let page = std::str::from_utf8(portal.body_bytes())?;
    assert!(page.contains("合成试点组织"));
    assert!(!page.contains(org_cookie));
    let csrf = page
        .split_once("name=\"csrf\" value=\"")
        .and_then(|(_, rest)| rest.split('"').next())
        .ok_or(Error::NotFound)?;
    http.get("/o/1")
        .with_request_header("cookie", cookie.clone())
        .await
        .assert_status(Status::Unauthorized);
    read_directory(format!("{cookie}; {cookie}"))
        .await
        .assert_status(Status::SeeOther);
    logout(cookie.clone(), "https://other.example", csrf)
        .await
        .assert_status(Status::Forbidden);
    logout(cookie.clone(), origin, "wrong")
        .await
        .assert_status(Status::Forbidden);
    read_directory(cookie.clone()).await.assert_ok();
    logout(cookie.clone(), origin, csrf)
        .await
        .assert_status(Status::SeeOther);
    read_directory(cookie).await.assert_status(Status::SeeOther);

    let session = login(origin, "admin", password).await;
    session.assert_status(Status::SeeOther);
    let cookie = session
        .response_headers()
        .get_str("set-cookie")
        .and_then(|value| value.split(';').next())
        .ok_or(Error::NotFound)?
        .to_owned();
    let rotated = login(origin, "admin", password)
        .with_request_header("cookie", cookie.clone())
        .await;
    rotated.assert_status(Status::SeeOther);
    read_directory(cookie).await.assert_status(Status::SeeOther);
    let rotated_cookie = rotated
        .response_headers()
        .get_str("set-cookie")
        .and_then(|value| value.split(';').next())
        .ok_or(Error::NotFound)?
        .to_owned();
    read_directory(rotated_cookie.clone()).await.assert_ok();
    sqlx::query("UPDATE ticket_platform.platform_admins SET revoked_at = CURRENT_TIMESTAMP")
        .execute(&mut owner)
        .await?;
    read_directory(rotated_cookie.clone())
        .await
        .assert_status(Status::SeeOther);
    login(origin, "admin", password)
        .await
        .assert_status(Status::Unauthorized);
    sqlx::query("UPDATE ticket_platform.platform_admins SET revoked_at = NULL")
        .execute(&mut owner)
        .await?;
    read_directory(rotated_cookie)
        .await
        .assert_status(Status::SeeOther);
    sqlx::query("UPDATE ticket_platform.platform_admins SET revoked_at = CURRENT_TIMESTAMP")
        .execute(&mut owner)
        .await?;
    Ok(())
}

#[tokio::test]
#[ignore = "cargo verify db provisions the restricted role in an isolated PostgreSQL cluster"]
async fn postgres_model_settings_survive_restart() -> TestResult {
    use trillium::Status;

    let socket = env::var("TICKET_TEST_PG_SOCKET")?;
    let dsn = format!("postgresql://ticket_model_app@localhost/postgres?host={socket}");
    let owner_dsn = format!("postgresql://test_owner@localhost/postgres?host={socket}");
    let test_key = [42; 32];
    let store = Arc::new(PostgresModels::connect(&dsn, Some(&test_key)).await?);
    assert!(matches!(
        PostgresModels::connect(&owner_dsn, Some(&test_key)).await,
        Err(Error::Forbidden)
    ));
    let mut value = config();
    value["organizations"][0]["models"] =
        json!(["local-test", "rollback-test", "deepseek/test-model"]);
    value["organizations"][0]["model"] = json!("local-test");
    value["organizations"][1]["models"] = json!(["local-two"]);
    value["organizations"][1]["model"] = json!("local-two");
    let config = serde_json::to_vec(&value)?;
    let server = Server::configure(&config, Some(store)).await?;
    let org = OrgId(1);
    let cookie = server.sessions.get(&org).ok_or(Error::NotFound)?.expose();
    let csrf = server
        .registry
        .with_org(org, |org| Ok(org.admin(cookie)?.csrf().to_owned()))?;
    let http = TestServer::new(server.http_app()).await;
    let form = |id, csrf: &str, fields| {
        http.post(&format!("/o/{id}/settings/integrations"))
            .with_request_header("origin", "https://tickets.example")
            .with_request_header("content-type", "application/x-www-form-urlencoded")
            .with_request_header("cookie", format!("__Host-ticket={cookie}"))
            .with_body(format!("csrf={csrf}&{fields}"))
    };
    let rotation = "action=replace_deepseek_key&api_key=synthetic-rotated-key";
    form(2, &csrf, rotation)
        .await
        .assert_status(Status::Unauthorized);
    form(1, "incorrect", rotation)
        .await
        .assert_status(Status::Forbidden);
    form(1, &csrf, rotation)
        .await
        .assert_status(Status::SeeOther);
    for _ in 0..2 {
        form(
            1,
            &csrf,
            "action=set_issue_model&model=deepseek%2Ftest-model",
        )
        .await
        .assert_status(Status::SeeOther);
    }
    form(1, &csrf, "action=set_issue_model&model=outside-catalog")
        .await
        .assert_status(Status::Forbidden);
    form(1, &csrf, "action=set_issue_model&model=rollback-test")
        .await
        .assert_status(Status::ServiceUnavailable);
    drop(http);
    drop(server);

    let boot = value["organizations"][0]
        .as_object_mut()
        .ok_or(Error::Invalid)?;
    let _catalog_seed = boot.remove("models");
    let _model_seed = boot.remove("model");
    let config = serde_json::to_vec(&value)?;
    let store = Arc::new(PostgresModels::connect(&dsn, Some(&test_key)).await?);
    let restarted = Server::configure(&config, Some(store.clone())).await?;
    let cookie = restarted
        .sessions
        .get(&org)
        .ok_or(Error::NotFound)?
        .expose();
    restarted.registry.with_org(org, |org| {
        let admin = org.admin(cookie)?;
        assert_eq!(
            admin.issue_model().map(ModelName::as_str),
            Some("deepseek/test-model")
        );
        assert!(admin.deepseek_configured());
        Ok(())
    })?;
    let restored = store.restore(org, None, None, None).await?;
    assert_eq!(
        restored.deepseek_key.as_ref().map(DeepSeekKey::expose),
        Some("synthetic-rotated-key")
    );
    let without_grant = store.restore(OrgId(2), Some(&[]), None, None).await?;
    assert!(without_grant.catalog.is_empty());
    assert!(without_grant.model.is_none());
    let http = TestServer::new(restarted.http_app()).await;
    let response = http
        .get("/o/1/settings/integrations")
        .with_request_header("cookie", format!("__Host-ticket={cookie}"))
        .await;
    response.assert_ok();
    let page = std::str::from_utf8(response.body_bytes())?;
    assert!(page.contains("DeepSeek 密钥已配置"));
    assert!(!page.contains("synthetic-rotated-key"));
    Ok(())
}

fn config() -> serde_json::Value {
    json!({"listen":"127.0.0.1:3500","origin":"https://tickets.example","organizations":[
        {"id":1,"queues":[7],"bots":[{"platform":"wecom","bot_id":"first","secret":"private-one"}]},
        {"id":2,"queues":[7],"bots":[{"platform":"feishu","tenant_key":"company","app_id":"second","app_secret":"private-two","bot_open_id":"ou_bot"}]},
        {"id":3,"queues":[7],"bots":[{"platform":"dingtalk","corp_id":"corp","robot_code":"third","client_id":"key","client_secret":"private-three"}]},
        {"id":4,"queues":[7]}
    ]})
}

#[tokio::test]
async fn organizations_choose_only_their_own_platform_and_start_offline() -> TestResult {
    let server = Server::configure(&serde_json::to_vec(&config())?, None).await?;
    assert_eq!(server.workers.len(), 3);
    let http = TestServer::new(server.http_app()).await;
    let names = ["first", "company/second", "corp/third"];
    for (&id, cookie) in &server.sessions {
        let response = http
            .get(&format!("/o/{}/settings/integrations", id.0))
            .with_request_header("cookie", format!("__Host-ticket={}", cookie.expose()))
            .await;
        response.assert_ok();
        let page = std::str::from_utf8(response.body_bytes())?;
        assert!(!page.contains("private-"));
        assert!(!page.contains("ou_bot"));
        assert!(!page.contains(cookie.expose()));
        for (index, name) in names.iter().enumerate() {
            assert_eq!(page.contains(name), id.0 == u64::try_from(index + 1)?);
        }
        if id == OrgId(4) {
            assert!(!page.contains("start_deployment"));
            assert!(page.contains("还没有可部署的应用"));
        } else {
            for (n, platform) in ["企业微信", "飞书", "钉钉"].iter().enumerate() {
                assert_eq!(page.contains(platform), id.0 == u64::try_from(n + 1)?);
            }
            assert!(page.contains("start_deployment"));
            assert!(!page.contains("stop_deployment"));
            server.registry.with_org(id, |org| {
                assert_eq!(org.deployment(DeploymentId(1))?.state(), LinkState::Stopped);
                Ok(())
            })?;
        }
    }
    Ok(())
}

#[tokio::test]
async fn startup_queues_only_explicitly_selected_organizations() -> TestResult {
    let mut value = config();
    value["organizations"][0]["auto_start_bots"] = json!(true);
    let server = Server::configure(&serde_json::to_vec(&value)?, None).await?;
    for (id, expected) in [
        (1, LinkState::Queued),
        (2, LinkState::Stopped),
        (3, LinkState::Stopped),
    ] {
        server.registry.with_org(OrgId(id), |org| {
            assert_eq!(org.deployment(DeploymentId(1))?.state(), expected);
            Ok(())
        })?;
    }
    Ok(())
}

#[tokio::test]
async fn startup_validates_organization_model_choices() -> TestResult {
    let mut value = config();
    value["organizations"][0]["name"] = json!("合成试点组织");
    value["organizations"][0]["models"] = json!(["local-test:small", "local-test:large"]);
    value["organizations"][0]["model"] = json!("local-test:large");
    let server = Server::configure(&serde_json::to_vec(&value)?, None).await?;
    server.registry.with_org(OrgId(1), |org| {
        let session = server.sessions.get(&OrgId(1)).ok_or(Error::Unavailable)?;
        let admin = org.admin(session.expose())?;
        assert_eq!(admin.organization_name(), "合成试点组织");
        assert_eq!(
            admin.issue_model().map(ModelName::as_str),
            Some("local-test:large")
        );
        Ok(())
    })?;
    value["organizations"][0]["model"] = json!("another-model");
    assert!(matches!(
        Server::configure(&serde_json::to_vec(&value)?, None).await,
        Err(Error::Forbidden)
    ));
    Ok(())
}

#[tokio::test]
async fn deepseek_models_require_a_private_credential_for_the_same_organization() -> TestResult {
    let mut value = config();
    value["organizations"][0]["models"] = json!(["deepseek/deepseek-flash"]);
    value["organizations"][0]["model"] = json!("deepseek/deepseek-flash");
    assert!(matches!(
        Server::configure(&serde_json::to_vec(&value)?, None).await,
        Err(Error::Invalid)
    ));

    let dir = tempfile::tempdir()?;
    let path = dir.path().join("deepseek-key");
    OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&path)?
        .write_all(b"synthetic-test-key\n")?;
    value["organizations"][0]["deepseek_api_key_file"] = json!(path);
    let server = Server::configure(&serde_json::to_vec(&value)?, None).await?;
    server.registry.with_org(OrgId(1), |org| {
        let cookie = server.sessions.get(&OrgId(1)).ok_or(Error::Unavailable)?;
        assert_eq!(
            org.admin(cookie.expose())?
                .issue_model()
                .map(ModelName::as_str),
            Some("deepseek/deepseek-flash")
        );
        Ok(())
    })?;

    let mut other = value.clone();
    other["organizations"][1]["models"] = json!(["deepseek/deepseek-flash"]);
    assert!(matches!(
        Server::configure(&serde_json::to_vec(&other)?, None).await,
        Err(Error::Invalid)
    ));
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))?;
    assert!(matches!(
        Server::configure(&serde_json::to_vec(&value)?, None).await,
        Err(Error::Forbidden)
    ));
    Ok(())
}

#[tokio::test]
async fn duplicate_streams_unknown_fields_and_exposed_listeners_are_rejected() -> TestResult {
    let mut shared = config();
    shared["organizations"][3]["bots"] = shared["organizations"][0]["bots"].clone();
    assert!(matches!(
        Server::configure(&serde_json::to_vec(&shared)?, None).await,
        Err(Error::Conflict)
    ));
    let mut public = config();
    public["listen"] = json!("0.0.0.0:3500");
    assert!(matches!(
        Server::configure(&serde_json::to_vec(&public)?, None).await,
        Err(Error::Invalid)
    ));
    let mut invalid = config();
    invalid["organizations"][0]["bots"][0]["url"] = json!("https://example.org");
    assert!(matches!(
        Server::configure(&serde_json::to_vec(&invalid)?, None).await,
        Err(Error::Invalid)
    ));
    Ok(())
}

#[tokio::test]
async fn wecom_credentials_can_be_loaded_from_private_files() -> TestResult {
    let dir = tempfile::tempdir()?;
    let bot_path = dir.path().join("bot-id");
    let secret_path = dir.path().join("secret");
    for (path, bytes) in [
        (&bot_path, &b"test-wecom-bot\n"[..]),
        (&secret_path, &b"synthetic-secret"[..]),
    ] {
        OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(path)?
            .write_all(bytes)?;
    }
    let mut value = config();
    value["organizations"][0]["bots"][0] = json!({
        "platform": "wecom",
        "bot_id_file": bot_path,
        "secret_file": secret_path
    });
    let config = serde_json::to_vec(&value)?;
    let server = Server::configure(&config, None).await?;
    server.registry.with_org(OrgId(1), |org| {
        let app = org.deployment(DeploymentId(1))?;
        assert_eq!(app.app(), "test-wecom-bot");
        assert_eq!(app.state(), LinkState::Stopped);
        Ok(())
    })?;

    std::fs::set_permissions(&secret_path, std::fs::Permissions::from_mode(0o644))?;
    assert!(matches!(
        Server::configure(&config, None).await,
        Err(Error::Forbidden)
    ));
    Ok(())
}
