//! Per-connection heartbeat, event acknowledgement and outbox delivery.
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use ticket_application::{Delivery, Error, LinkState, Notice, Platform};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::time::{Instant, MissedTickBehavior, interval, timeout};
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};

use super::{
    BotWorker, Live, gateway,
    protocol::{self, Packet, text, wecom},
};

async fn write<S: AsyncRead + AsyncWrite + Unpin>(
    socket: &mut WebSocketStream<S>,
    message: Message,
) -> Result<(), Error> {
    timeout(Duration::from_secs(5), socket.send(message))
        .await
        .map_err(|_| Error::Unavailable)?
        .map_err(|_| Error::Unavailable)
}

pub(super) async fn subscribe<S: AsyncRead + AsyncWrite + Unpin>(
    socket: &mut WebSocketStream<S>,
    id: &str,
    secret: &str,
) -> Result<(), Error> {
    let frame = text(json!({
        "cmd": "aibot_subscribe",
        "headers": {"req_id": "subscribe"},
        "body": {"bot_id": id, "secret": secret}
    }));
    write(socket, frame).await?;
    loop {
        match socket.next().await {
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
            Some(Ok(Message::Text(data))) => {
                return match wecom(data.as_bytes())? {
                    Packet::Receipt(key) if key == "subscribe" => Ok(()),
                    _ => Err(Error::Unauthorized),
                };
            }
            _ => return Err(Error::Unauthorized),
        }
    }
}

#[derive(Clone, Copy)]
enum Receipt {
    Group(Delivery),
    Private(Notice),
}

struct Outbound {
    receipt: Option<Receipt>,
    body: Value,
}

struct Sending {
    id: String,
    receipt: Receipt,
    since: Instant,
}

impl Live<'_> {
    fn next_outbound(&self, offset: &mut usize) -> Result<Option<Outbound>, Error> {
        self.with_org(|org| {
            let routes = self.run.routes(org)?;
            for route in routes
                .iter()
                .cycle()
                .skip(*offset % routes.len().max(1))
                .take(routes.len())
            {
                *offset = offset.wrapping_add(1);
                if let Some(dm) = self.installation.next_direct(org, *route) {
                    return Ok(Some(Outbound {
                        receipt: Some(Receipt::Private(dm.receipt)),
                        body: dm.body,
                    }));
                }
                if let Some(push) = self.installation.next_push(org, *route) {
                    return Ok(Some(Outbound {
                        receipt: Some(Receipt::Group(push.receipt)),
                        body: push.body,
                    }));
                }
            }
            Ok(None)
        })
    }

    fn confirm(&self, receipt: Receipt) -> Result<(), Error> {
        self.with_org(|org| {
            match receipt {
                Receipt::Group(d) => org.acknowledge(d),
                Receipt::Private(n) => org.acknowledge_notice(n),
            }
            Ok(())
        })
    }

    fn process(&self, platform: Platform, bytes: &[u8]) -> Result<Option<Outbound>, Error> {
        if !protocol::fresh(platform, bytes) {
            return Ok(None);
        }
        self.with_org(|org| match self.installation.dispatch(org, bytes) {
            Ok((reply, chat)) => Ok(Some(Outbound {
                receipt: None,
                body: self.installation.group_body(&chat, reply),
            })),
            Err(Error::Unavailable) => Err(Error::Unavailable),
            Err(
                Error::Invalid
                | Error::Forbidden
                | Error::Unauthorized
                | Error::NotFound
                | Error::Conflict,
            ) => Ok(None),
        })
    }
}

fn packet(message: Message, platform: Platform, service: i32) -> Result<Packet, Error> {
    match message {
        Message::Close(_) => Err(Error::Unavailable),
        Message::Ping(_) | Message::Pong(_) => Ok(Packet::Alive),
        Message::Text(data) if platform == Platform::WeCom => wecom(data.as_bytes()),
        Message::Text(data) if platform == Platform::DingTalk => protocol::ding(data.as_bytes()),
        Message::Binary(data) if platform == Platform::Feishu => protocol::feishu(&data, service),
        Message::Text(_) | Message::Binary(_) | Message::Frame(_) => Ok(Packet::Ignore),
    }
}

pub(super) async fn serve<S: AsyncRead + AsyncWrite + Unpin>(
    worker: &BotWorker,
    live: &Live<'_>,
    socket: &mut WebSocketStream<S>,
    endpoint: &gateway::Endpoint,
) -> Result<(), Error> {
    let platform = worker.stream_key().0;
    let mut ping = interval(endpoint.heartbeat);
    let mut tick = interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    ping.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut sending: Option<Sending> = None;
    let mut counter = 0u64;
    let mut offset = 0;
    let mut last_seen = Instant::now();
    let mut token = if platform == Platform::WeCom {
        None
    } else {
        Some(gateway::token(&worker.http, &worker.credentials).await?)
    };
    live.report(LinkState::Online)?;
    loop {
        if token.as_ref().is_some_and(gateway::Token::expired) {
            token = Some(gateway::token(&worker.http, &worker.credentials).await?);
        }
        let outbound = tokio::select! {
            _ = ping.tick() => {
                live.check()?;
                write(socket, protocol::heartbeat(platform, endpoint.service)).await?;
                None
            },
            _ = tick.tick() => {
                if last_seen.elapsed() > endpoint.heartbeat * 3
                    || sending.as_ref().is_some_and(|s| s.since.elapsed() > Duration::from_secs(15))
                {
                    return Err(Error::Unavailable);
                }
                if sending.is_none() { live.next_outbound(&mut offset)? } else { None }
            },
            message = socket.next() => {
                let frame = message.ok_or(Error::Unavailable)?.map_err(|_| Error::Unavailable)?;
                let packet = packet(frame, platform, endpoint.service)?;
                last_seen = Instant::now();
                live.report(LinkState::Online)?;
                match packet {
                    Packet::Alive | Packet::Ignore => None,
                    Packet::Send(response) => {
                        write(socket, response).await?;
                        None
                    }
                    Packet::Receipt(id) => {
                        if sending.as_ref().is_some_and(|s| s.id == id)
                            && let Some(sent) = sending.take()
                        {
                            live.confirm(sent.receipt)?;
                        }
                        None
                    }
                    Packet::Event(bytes, ack) => {
                        let reply = live.process(platform, &bytes)?;
                        if let Some(response) = ack { write(socket, response).await?; }
                        reply
                    }
                }
            },
        };
        if let Some(outbound) = outbound {
            live.check()?;
            if let Some(access) = &token {
                let direct = matches!(outbound.receipt, Some(Receipt::Private(_)));
                gateway::send(&worker.http, platform, access, direct, &outbound.body).await?;
                if let Some(receipt) = outbound.receipt {
                    live.confirm(receipt)?;
                }
            } else {
                counter = counter.checked_add(1).ok_or(Error::Unavailable)?;
                let id = format!("send-{counter}");
                let frame = text(json!({
                    "cmd": "aibot_send_msg", "headers": {"req_id": id}, "body": outbound.body
                }));
                write(socket, frame).await?;
                if let Some(receipt) = outbound.receipt {
                    sending = Some(Sending {
                        id,
                        receipt,
                        since: Instant::now(),
                    });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Installation;
    use std::sync::Mutex;
    use ticket_application::{BotId, DeploymentId, OrgId, Organization, QueueId, TicketId};
    use tokio::io::DuplexStream;
    use tokio_tungstenite::tungstenite::protocol::Role;

    async fn frame(socket: &mut WebSocketStream<DuplexStream>) -> Result<Value, Error> {
        loop {
            let Some(Ok(Message::Text(m))) = socket.next().await else {
                return Err(Error::Invalid);
            };
            let data: Value = serde_json::from_str(&m).map_err(|_| Error::Invalid)?;
            if data["cmd"] != "ping" {
                return Ok(data);
            }
        }
    }

    #[tokio::test]
    async fn authenticated_socket_roundtrip_requires_matching_ack_and_live_generation()
    -> Result<(), Error> {
        let (mut org, cookie) = Organization::provision(OrgId(1), &[QueueId(1)])?;
        let worker = BotWorker::install(
            &mut org,
            br#"{"platform":"wecom","bot_id":"robot","secret":"synthetic"}"#,
        )?;
        let mut admin = org.admin(cookie.expose())?;
        let mut route = admin.access(QueueId(1))?;
        let bot = route.add_bot(Platform::WeCom, "robot", "room")?;
        route.add_member(bot, "alice")?;
        admin.set_deployment(DeploymentId(1), 0, true)?;
        let tenant = Mutex::new(org);
        let run = worker.current(&tenant)?.ok_or(Error::NotFound)?;
        let live = Live {
            tenant: &tenant,
            run,
            installation: Installation::new(OrgId(1), worker.credentials.connection()),
        };
        let endpoint = gateway::open(&worker.http, &worker.credentials).await?;
        live.report(LinkState::Connecting)?;
        let (left, right) = tokio::io::duplex(8192);
        let mut local = WebSocketStream::from_raw_socket(left, Role::Client, None).await;
        let mut peer = WebSocketStream::from_raw_socket(right, Role::Server, None).await;
        let client = async {
            subscribe(&mut local, "robot", "synthetic").await?;
            serve(&worker, &live, &mut local, &endpoint).await
        };
        let provider = async {
            let auth = frame(&mut peer).await?;
            assert_eq!(auth["cmd"], "aibot_subscribe");
            assert_eq!(auth["body"]["bot_id"], "robot");
            let ack = |id: &Value| text(json!({"headers":{"req_id":id},"errcode":0}));
            write(&mut peer, ack(&auth["headers"]["req_id"])).await?;
            let event = json!({"cmd":"aibot_msg_callback","body":{
                "aibotid":"robot","chattype":"group","chatid":"room","msgid":"m1",
                "from":{"userid":"alice"},"msgtype":"text","text":{"content":"建单 打印机"}
            }});
            for _ in 0..2 {
                write(&mut peer, text(event.clone())).await?;
                let reply = frame(&mut peer).await?;
                assert_eq!(reply["body"]["chatid"], "room");
                assert_eq!(reply["body"]["markdown"]["content"], "工单 #1 · 待处理");
            }
            live.with_org(|org| {
                assert_eq!(
                    org.audit()
                        .iter()
                        .filter(|a| a.action == "ticket.create")
                        .count(),
                    1
                );
                org.admin(cookie.expose())?
                    .access(QueueId(1))?
                    .close_ticket(TicketId(1), 1)
            })?;
            let push = frame(&mut peer).await?;
            assert_eq!(push["body"]["markdown"]["content"], "工单 #1 · 已关闭");
            write(&mut peer, ack(&json!("unrelated"))).await?;
            write(&mut peer, text(event.clone())).await?;
            let _reply = frame(&mut peer).await?;
            live.with_org(|org| {
                assert!(org.pending(BotId(1)).is_some());
                Ok(())
            })?;
            write(&mut peer, ack(&push["headers"]["req_id"])).await?;
            write(&mut peer, text(event.clone())).await?;
            let _reply = frame(&mut peer).await?;
            live.with_org(|org| {
                assert!(org.pending(bot).is_none());
                org.admin(cookie.expose())?
                    .set_deployment(DeploymentId(1), 1, false)
            })?;
            write(&mut peer, text(event)).await?;
            Ok::<(), Error>(())
        };
        let (socket_result, peer_result) = timeout(Duration::from_secs(5), async {
            tokio::join!(client, provider)
        })
        .await
        .map_err(|_| Error::Unavailable)?;
        peer_result?;
        assert_eq!(socket_result, Err(Error::Forbidden));
        Ok(())
    }
}
