use super::*;
use serde_json::json;
use ticket_application::{DeploymentId, LinkState};
use trillium_testing::TestServer;

type TestResult = Result<(), Box<dyn std::error::Error>>;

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
    let server = Server::configure(&serde_json::to_vec(&config())?)?;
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

#[test]
fn duplicate_streams_unknown_fields_and_exposed_listeners_are_rejected() -> TestResult {
    let mut shared = config();
    shared["organizations"][3]["bots"] = shared["organizations"][0]["bots"].clone();
    assert!(matches!(
        Server::configure(&serde_json::to_vec(&shared)?),
        Err(Error::Conflict)
    ));
    let mut public = config();
    public["listen"] = json!("0.0.0.0:3500");
    assert!(matches!(
        Server::configure(&serde_json::to_vec(&public)?),
        Err(Error::Invalid)
    ));
    let mut invalid = config();
    invalid["organizations"][0]["bots"][0]["url"] = json!("https://example.org");
    assert!(matches!(
        Server::configure(&serde_json::to_vec(&invalid)?),
        Err(Error::Invalid)
    ));
    Ok(())
}

#[test]
fn wecom_credentials_can_be_loaded_from_private_files() -> TestResult {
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
    let server = Server::configure(&config)?;
    server.registry.with_org(OrgId(1), |org| {
        let app = org.deployment(DeploymentId(1))?;
        assert_eq!(app.app(), "test-wecom-bot");
        assert_eq!(app.state(), LinkState::Stopped);
        Ok(())
    })?;

    std::fs::set_permissions(&secret_path, std::fs::Permissions::from_mode(0o644))?;
    assert!(matches!(Server::configure(&config), Err(Error::Forbidden)));
    Ok(())
}
