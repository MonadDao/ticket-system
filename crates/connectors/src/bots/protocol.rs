//! Platform control frames. Raw event bodies still go through Installation authorization.
use std::time::{SystemTime, UNIX_EPOCH};

use prost::Message as Proto;
use serde_json::{Value, json};
use ticket_application::{Error, Platform};
use tokio_tungstenite::tungstenite::Message;

use crate::{field, require};

use super::gateway::DeliveryStatus;

pub(super) const TOPIC: &str = "/v1.0/im/bot/messages/get";
pub(super) const LIMIT: usize = 64 * 1024;

pub(super) enum Packet {
    Event(Vec<u8>, Option<Message>),
    Send(Message),
    Receipt(String, DeliveryStatus),
    Alive,
    ProviderEvent,
    Ignore,
}

pub(super) fn text(data: Value) -> Message {
    Message::Text(data.to_string().into())
}

pub(super) fn heartbeat(platform: Platform, service: i32, id: &str) -> Message {
    match platform {
        Platform::WeCom => text(json!({"cmd":"ping","headers":{"req_id":id}})),
        Platform::DingTalk => Message::Ping(Default::default()),
        Platform::Feishu => Frame {
            service,
            headers: vec![Header {
                key: "type".into(),
                value: "ping".into(),
            }],
            ..Default::default()
        }
        .message(),
    }
}

pub(super) fn wecom(data: &[u8]) -> Result<Packet, Error> {
    let v: Value = serde_json::from_slice(data).map_err(|_| Error::Invalid)?;
    match v.get("cmd").and_then(Value::as_str) {
        Some("aibot_msg_callback") => Ok(Packet::Event(data.to_vec(), None)),
        Some("aibot_event_callback")
            if v.pointer("/body/event/eventtype") == Some(&json!("disconnected_event")) =>
        {
            Err(Error::Unavailable)
        }
        Some("aibot_event_callback") => Ok(Packet::ProviderEvent),
        Some(_) => Ok(Packet::Ignore),
        None => {
            let status = match v["errcode"].as_i64().ok_or(Error::Invalid)? {
                0 => DeliveryStatus::Accepted,
                -1 | 45009 => DeliveryStatus::Retry,
                _ => DeliveryStatus::Rejected,
            };
            Ok(Packet::Receipt(
                field(&v, "/headers/req_id")?.to_owned(),
                status,
            ))
        }
    }
}

pub(super) fn ding(data: &[u8]) -> Result<Packet, Error> {
    let v: Value = serde_json::from_slice(data).map_err(|_| Error::Invalid)?;
    let topic = field(&v, "/headers/topic")?;
    let kind = field(&v, "/type")?;
    if kind == "SYSTEM" && topic == "disconnect" {
        return Err(Error::Unavailable);
    }
    let id = field(&v, "/headers/messageId")?;
    let ack = |body: &str| {
        text(json!({
            "code":200,"message":"OK","headers":{"messageId":id,"contentType":"application/json"},"data":body
        }))
    };
    match (kind, topic) {
        ("SYSTEM", "ping") => Ok(Packet::Send(ack(v["data"].as_str().unwrap_or("{}")))),
        ("CALLBACK", TOPIC) => Ok(Packet::Event(
            field(&v, "/data")?.as_bytes().to_vec(),
            Some(ack(r#"{"response":"OK"}"#)),
        )),
        _ => Ok(Packet::Ignore),
    }
}

// Feishu Pbbp2 field numbers follow the platform's ws/pbbp2.pb.go schema.
#[derive(Clone, PartialEq, Proto)]
struct Header {
    #[prost(string, required, tag = "1")]
    key: String,
    #[prost(string, required, tag = "2")]
    value: String,
}

#[derive(Clone, PartialEq, Proto)]
struct Frame {
    #[prost(uint64, required, tag = "1")]
    sequence: u64,
    #[prost(uint64, required, tag = "2")]
    log: u64,
    #[prost(int32, required, tag = "3")]
    service: i32,
    #[prost(int32, required, tag = "4")]
    method: i32,
    #[prost(message, repeated, tag = "5")]
    headers: Vec<Header>,
    #[prost(string, tag = "6")]
    encoding: String,
    #[prost(string, tag = "7")]
    payload_type: String,
    #[prost(bytes = "vec", tag = "8")]
    payload: Vec<u8>,
    #[prost(string, tag = "9")]
    log_new: String,
}

impl Frame {
    fn header(&self, key: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|h| h.key == key)
            .map(|h| h.value.as_str())
    }
    fn message(self) -> Message {
        Message::Binary(self.encode_to_vec().into())
    }
}

pub(super) fn feishu(data: &[u8], service: i32) -> Result<Packet, Error> {
    let mut frame = Frame::decode(data).map_err(|_| Error::Invalid)?;
    require(frame.service == service)?;
    match (frame.method, frame.header("type")) {
        (0, Some("pong")) => Ok(Packet::Alive),
        (1, Some("event")) => {
            // This adapter accepts only small, unfragmented text commands.
            if frame.header("sum").is_some_and(|s| s != "1")
                || frame.header("seq").is_some_and(|s| s != "0")
            {
                return Ok(Packet::Ignore);
            }
            let payload = std::mem::replace(&mut frame.payload, br#"{"code":200}"#.to_vec());
            frame.headers.push(Header {
                key: "biz_rt".to_owned(),
                value: "0".to_owned(),
            });
            Ok(Packet::Event(payload, Some(frame.message())))
        }
        _ => Ok(Packet::Ignore),
    }
}

pub(super) fn fresh(platform: Platform, bytes: &[u8]) -> bool {
    let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
        return false;
    };
    let Ok(data) = serde_json::from_slice::<Value>(bytes) else {
        return false;
    };
    let path = match platform {
        Platform::WeCom => "/body/create_time",
        Platform::Feishu => "/event/message/create_time",
        Platform::DingTalk => "/createAt",
    };
    let Some(raw) = data.pointer(path) else {
        // WeCom marks this field optional. The authenticated live stream and
        // persistent-in-process message ID check are still mandatory.
        return platform == Platform::WeCom;
    };
    let Some(timestamp) = raw.as_u64().or_else(|| raw.as_str()?.parse().ok()) else {
        return false;
    };
    let seconds = if timestamp > 10_000_000_000 {
        timestamp / 1000
    } else {
        timestamp
    };
    seconds.abs_diff(now.as_secs()) <= 300
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feishu_binary_ack_preserves_correlation_and_excludes_payload() -> Result<(), Error> {
        let event = Frame {
            sequence: 123,
            log: 42,
            service: 87,
            method: 1,
            headers: vec![Header {
                key: "type".into(),
                value: "event".into(),
            }],
            payload: b"event".to_vec(),
            ..Default::default()
        };
        let data = event.encode_to_vec();
        assert!(feishu(&data, 88).is_err());
        let Packet::Event(body, Some(Message::Binary(response))) = feishu(&data, 87)? else {
            return Err(Error::Invalid);
        };
        assert_eq!(body, b"event");
        let ack = Frame::decode(response).map_err(|_| Error::Invalid)?;
        assert_eq!((ack.log, ack.sequence), (42, 123));
        assert_eq!(ack.payload, br#"{"code":200}"#);
        Ok(())
    }

    #[test]
    fn ding_stream_checks_topic_and_replies_to_pings() -> Result<(), Error> {
        let frame = |kind: &str, topic: &str| {
            json!({"type":kind,"headers":{"messageId":"m","topic":topic},"data":"{}"}).to_string()
        };
        assert!(matches!(
            ding(frame("CALLBACK", "other").as_bytes())?,
            Packet::Ignore
        ));
        assert!(matches!(
            ding(frame("SYSTEM", "ping").as_bytes())?,
            Packet::Send(_)
        ));
        let Packet::Event(body, Some(Message::Text(ack))) =
            ding(frame("CALLBACK", TOPIC).as_bytes())?
        else {
            return Err(Error::Invalid);
        };
        assert_eq!(body, b"{}");
        assert!(ack.contains(r#""messageId":"m""#));
        assert!(ack.contains(r#""code":200"#));
        Ok(())
    }

    #[test]
    fn stale_messages_and_delivery_results_are_distinguished() -> Result<(), Error> {
        assert!(!fresh(Platform::DingTalk, br#"{"createAt":0}"#));
        assert!(!fresh(Platform::Feishu, br#"{}"#));
        assert!(!fresh(Platform::WeCom, br#"{"body":{"create_time":1}}"#));
        assert!(matches!(
            wecom(br#"{"headers":{"req_id":"send-1"},"errcode":40014}"#)?,
            Packet::Receipt(id, DeliveryStatus::Rejected) if id == "send-1"
        ));
        assert!(matches!(
            wecom(br#"{"headers":{"req_id":"send-2"},"errcode":45009}"#)?,
            Packet::Receipt(id, DeliveryStatus::Retry) if id == "send-2"
        ));
        Ok(())
    }
}
