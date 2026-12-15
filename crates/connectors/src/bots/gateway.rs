//! Credential exchange and provider-specific delivery. No destination comes from a group message.
use std::time::{Duration, Instant};

use reqwest::{Client, RequestBuilder, Url};
use serde_json::{Value, json};
use ticket_application::{Error, Platform};

use super::{Credentials, protocol};
use crate::{field, require};

const FEISHU_OPEN: &str = "https://open.feishu.cn/callback/ws/endpoint";
const FEISHU_TOKEN: &str = "https://open.feishu.cn/open-apis/auth/v3/tenant_access_token/internal";
const FEISHU_GROUP: &str =
    "https://open.feishu.cn/open-apis/im/v1/messages?receive_id_type=chat_id";
const FEISHU_DIRECT: &str =
    "https://open.feishu.cn/open-apis/im/v1/messages?receive_id_type=open_id";
const DING_OPEN: &str = "https://api.dingtalk.com/v1.0/gateway/connections/open";
const DING_TOKEN: &str = "https://api.dingtalk.com/v1.0/oauth2/accessToken";
const DING_GROUP: &str = "https://api.dingtalk.com/v1.0/robot/groupMessages/send";
const DING_DIRECT: &str = "https://api.dingtalk.com/v1.0/robot/oToMessages/batchSend";

pub(super) struct Endpoint {
    pub url: Url,
    pub service: i32,
    pub heartbeat: Duration,
}

pub(super) struct Token {
    secret: String,
    expires: Instant,
}

impl Token {
    pub(super) fn expired(&self) -> bool {
        Instant::now() >= self.expires
    }
}

pub(super) fn client() -> Result<Client, Error> {
    Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5))
        .user_agent("ticket-system/0.1")
        .build()
        .map_err(|_| Error::Unavailable)
}

async fn request(request: RequestBuilder) -> Result<Value, Error> {
    let mut response = request.send().await.map_err(|_| Error::Unavailable)?;
    if !response.status().is_success() {
        return Err(Error::Unavailable);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Error::Unavailable)? {
        if bytes.len() + chunk.len() > protocol::LIMIT {
            return Err(Error::Invalid);
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)
}

fn socket_url(platform: Platform, raw: &str) -> Result<Url, Error> {
    let url = Url::parse(raw).map_err(|_| Error::Invalid)?;
    let host = url.host_str().ok_or(Error::Invalid)?;
    let allowed = match platform {
        Platform::WeCom => host == "openws.work.weixin.qq.com",
        Platform::Feishu => host.strip_suffix(".feishu.cn").is_some_and(|prefix| {
            !prefix.contains('.')
                && (prefix == "msg-frontier" || prefix.starts_with("msg-frontier-"))
        }),
        Platform::DingTalk => matches!(
            host,
            "wss.dingtalk.com"
                | "wss-open-connection.dingtalk.com"
                | "wss-open-connection-union.dingtalk.com"
        ),
    };
    require(
        allowed
            && url.scheme() == "wss"
            && url.port_or_known_default() == Some(443)
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none(),
    )?;
    Ok(url)
}

pub(super) async fn open(client: &Client, credentials: &Credentials) -> Result<Endpoint, Error> {
    let (url, service, interval) = match credentials {
        Credentials::WeCom { .. } => (
            socket_url(Platform::WeCom, "wss://openws.work.weixin.qq.com")?,
            0,
            30,
        ),
        Credentials::Feishu {
            app_id, app_secret, ..
        } => {
            let data = request(
                client
                    .post(FEISHU_OPEN)
                    .json(&json!({"AppID":app_id,"AppSecret":app_secret})),
            )
            .await?;
            require(data["code"] == 0)?;
            let url = socket_url(Platform::Feishu, field(&data, "/data/URL")?)?;
            let service = url
                .query_pairs()
                .find(|(key, _)| key == "service_id")
                .and_then(|(_, v)| v.parse::<i32>().ok())
                .ok_or(Error::Invalid)?;
            let interval = data["data"]["ClientConfig"]["PingInterval"]
                .as_u64()
                .unwrap_or(30)
                .clamp(5, 120);
            (url, service, interval)
        }
        Credentials::DingTalk {
            client_id,
            client_secret,
            ..
        } => {
            let data = request(client.post(DING_OPEN).json(&json!({
                "clientId":client_id, "clientSecret":client_secret,
                "subscriptions":[{"type":"CALLBACK","topic":protocol::TOPIC}],
                "ua":"ticket-system/0.1"
            })))
            .await?;
            let mut url = socket_url(Platform::DingTalk, field(&data, "/endpoint")?)?;
            require(url.query().is_none())?;
            url.query_pairs_mut()
                .append_pair("ticket", field(&data, "/ticket")?);
            (url, 0, 30)
        }
    };
    Ok(Endpoint {
        url,
        service,
        heartbeat: Duration::from_secs(interval),
    })
}

pub(super) async fn token(client: &Client, credentials: &Credentials) -> Result<Token, Error> {
    let (secret, seconds) = match credentials {
        Credentials::WeCom { .. } => return Err(Error::Invalid),
        Credentials::Feishu {
            app_id, app_secret, ..
        } => {
            let result = request(
                client
                    .post(FEISHU_TOKEN)
                    .json(&json!({"app_id":app_id,"app_secret":app_secret})),
            )
            .await?;
            require(result["code"] == 0)?;
            (
                field(&result, "/tenant_access_token")?.to_owned(),
                result["expire"].as_u64(),
            )
        }
        Credentials::DingTalk {
            client_id,
            client_secret,
            ..
        } => {
            let result = request(
                client
                    .post(DING_TOKEN)
                    .json(&json!({"appKey":client_id,"appSecret":client_secret})),
            )
            .await?;
            (
                field(&result, "/accessToken")?.to_owned(),
                result["expireIn"].as_u64(),
            )
        }
    };
    let lifetime = seconds.ok_or(Error::Invalid)?.clamp(1, 7200);
    Ok(Token {
        secret,
        expires: Instant::now() + Duration::from_secs(lifetime.saturating_sub(60)),
    })
}

pub(super) async fn send(
    client: &Client,
    platform: Platform,
    token: &Token,
    direct: bool,
    body: &Value,
) -> Result<(), Error> {
    let builder = match platform {
        Platform::WeCom => return Err(Error::Invalid),
        Platform::Feishu => client
            .post(if direct { FEISHU_DIRECT } else { FEISHU_GROUP })
            .bearer_auth(&token.secret),
        Platform::DingTalk => client
            .post(if direct { DING_DIRECT } else { DING_GROUP })
            .header("x-acs-dingtalk-access-token", &token.secret),
    };
    let result = request(builder.json(body)).await?;
    confirmed(platform, &result)
}

fn confirmed(platform: Platform, data: &Value) -> Result<(), Error> {
    match platform {
        Platform::WeCom => Err(Error::Invalid),
        Platform::Feishu => require(data["code"] == 0 && field(data, "/data/message_id").is_ok()),
        Platform::DingTalk => require(
            field(data, "/processQueryKey").is_ok()
                && ["invalidStaffIdList", "flowControlledStaffIdList"]
                    .iter()
                    .all(|k| {
                        data.get(k)
                            .is_none_or(|v| v.is_null() || v.as_array().is_some_and(Vec::is_empty))
                    }),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_only_go_to_expected_tls_origins() {
        for url in [
            "ws://msg-frontier.feishu.cn",
            "wss://msg-frontier.feishu.cn.example.org",
            "wss://msg-frontier.feishu.cn:444",
            "wss://evil@msg-frontier.feishu.cn",
            "wss://127.0.0.1",
            "wss://wss.dingtalk.com",
        ] {
            assert!(socket_url(Platform::Feishu, url).is_err());
        }
        assert!(
            socket_url(
                Platform::Feishu,
                "wss://msg-frontier-lf.feishu.cn/ws/v2?service_id=1"
            )
            .is_ok()
        );
        assert!(
            socket_url(
                Platform::DingTalk,
                "wss://wss-open-connection-union.dingtalk.com:443/connect"
            )
            .is_ok()
        );
    }

    #[test]
    fn an_http_success_alone_does_not_consume_a_receipt() {
        assert!(confirmed(Platform::Feishu, &json!({"code":0})).is_err());
        assert!(
            confirmed(
                Platform::Feishu,
                &json!({"code":0,"data":{"message_id":"m"}})
            )
            .is_ok()
        );
        assert!(
            confirmed(
                Platform::DingTalk,
                &json!({"processQueryKey":"m","invalidStaffIdList":["a"]})
            )
            .is_err()
        );
        assert!(confirmed(Platform::DingTalk, &json!({"processQueryKey":"m"})).is_ok());
    }
}
