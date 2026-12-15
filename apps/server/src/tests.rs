use super::*;
use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use serde_json::json;
use ticket_application::{DeploymentId, LinkState};
use tower::ServiceExt;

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
    let router = integration_router(server.registry.clone());
    let names = ["first", "company/second", "corp/third"];
    for (&id, cookie) in &server.sessions {
        let req = Request::builder()
            .uri(format!("/o/{}/settings/integrations", id.0))
            .header("cookie", format!("__Host-ticket={}", cookie.expose()))
            .body(Body::empty())?;
        let response = router.clone().oneshot(req).await?;
        assert_eq!(response.status(), StatusCode::OK);
        let page = String::from_utf8(to_bytes(response.into_body(), 65536).await?.to_vec())?;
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
