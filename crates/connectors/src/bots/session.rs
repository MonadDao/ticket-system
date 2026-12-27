//! Per-connection heartbeat, event acknowledgement and outbox delivery.
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use ticket_application::{Delivery, Error, LinkState, Notice, Platform, WecomFrame};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::time::{Instant, MissedTickBehavior, interval, timeout};
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};

use super::{
    BotWorker, Live,
    gateway::{self, DeliveryStatus},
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
            Some(Ok(data @ (Message::Text(_) | Message::Binary(_)))) => {
                return match wecom(&data.into_data())? {
                    Packet::Receipt(key, DeliveryStatus::Accepted) if key == "subscribe" => Ok(()),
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

    fn finish_delivery(
        &self,
        receipt: Option<Receipt>,
        status: DeliveryStatus,
    ) -> Result<(), Error> {
        match (receipt, status) {
            (_, DeliveryStatus::Retry) => Err(Error::Unavailable),
            (None, _) => Ok(()),
            (Some(receipt), status) => self.with_org(|org| {
                match (receipt, status) {
                    (Receipt::Group(d), DeliveryStatus::Accepted) => org.acknowledge(d),
                    (Receipt::Private(n), DeliveryStatus::Accepted) => org.acknowledge_notice(n),
                    (Receipt::Group(d), DeliveryStatus::Rejected) => org.reject_delivery(d),
                    (Receipt::Private(n), DeliveryStatus::Rejected) => org.reject_notice(n),
                    (_, DeliveryStatus::Retry) => return Err(Error::Unavailable),
                }
                Ok(())
            }),
        }
    }

    fn process(&self, platform: Platform, bytes: &[u8]) -> Result<Option<Outbound>, Error> {
        let fresh = protocol::fresh(platform, bytes);
        self.with_org(|org| {
            if platform == Platform::WeCom {
                self.run.record_wecom_frame(org, WecomFrame::Message)?;
            }
            if !fresh {
                return Ok(None);
            }
            let result = self.installation.dispatch(org.id(), bytes, |input| {
                self.run.observe_wecom_group(org, &input)?;
                let chat = input.chat;
                let reply = org.receive(input)?;
                Ok(Some(Outbound {
                    receipt: None,
                    body: self.installation.group_body(chat, reply),
                }))
            });
            match result {
                Ok(outbound) => Ok(outbound),
                Err(Error::Unavailable) => Err(Error::Unavailable),
                Err(
                    Error::Invalid
                    | Error::Forbidden
                    | Error::Unauthorized
                    | Error::NotFound
                    | Error::Conflict,
                ) => Ok(None),
            }
        })
    }
}

fn packet(message: Message, platform: Platform, service: i32) -> Result<Packet, Error> {
    match message {
        Message::Close(_) => Err(Error::Unavailable),
        Message::Ping(_) | Message::Pong(_) => Ok(Packet::Alive),
        data @ (Message::Text(_) | Message::Binary(_)) if platform == Platform::WeCom => {
            match wecom(&data.into_data()) {
                Err(Error::Invalid) => Ok(Packet::Ignore),
                result => result,
            }
        }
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
    let mut pending_heartbeat = None;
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
                if platform == Platform::WeCom {
                    counter = counter.checked_add(1).ok_or(Error::Unavailable)?;
                    pending_heartbeat = Some(format!("ping-{counter}"));
                }
                write(socket, protocol::heartbeat(
                    platform, endpoint.service, pending_heartbeat.as_deref().unwrap_or_default(),
                )).await?;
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
                if platform != Platform::WeCom {
                    last_seen = Instant::now();
                    live.report(LinkState::Online)?;
                }
                match packet {
                    Packet::Alive => None,
                    Packet::Ignore | Packet::ProviderEvent => {
                        if platform == Platform::WeCom {
                            let kind = if matches!(packet, Packet::ProviderEvent) {
                                WecomFrame::Event
                            } else {
                                WecomFrame::Ignored
                            };
                            live.with_org(|org| live.run.record_wecom_frame(org, kind))?;
                        }
                        None
                    }
                    Packet::Send(response) => {
                        write(socket, response).await?;
                        None
                    }
                    Packet::Receipt(id, status) => {
                        if pending_heartbeat.as_deref() == Some(id.as_str()) {
                            if status != DeliveryStatus::Accepted {
                                return Err(Error::Unavailable);
                            }
                            pending_heartbeat = None;
                            last_seen = Instant::now();
                            live.with_org(|org| live.run.record_wecom_frame(org, WecomFrame::Heartbeat))?;
                            live.report(LinkState::Online)?;
                        }
                        if sending.as_ref().is_some_and(|s| s.id == id)
                            && let Some(sent) = sending.take()
                        {
                            live.finish_delivery(Some(sent.receipt), status)?;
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
                let status =
                    gateway::send(&worker.http, platform, access, direct, &outbound.body).await?;
                live.finish_delivery(outbound.receipt, status)?;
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
    use ticket_application::{
        BotId, DeploymentId, Incoming, OrgId, Organization, ProjectRole, QueueId, TicketId,
    };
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
    async fn rejected_private_notice_does_not_block_the_group_push() -> Result<(), Error> {
        let (mut org, cookie) = Organization::provision(OrgId(1), &[QueueId(1)])?;
        let worker = BotWorker::install(
            &mut org,
            br#"{"platform":"wecom","bot_id":"robot","secret":"synthetic"}"#,
        )?;
        let mut admin = org.admin(cookie.expose())?;
        let project = admin.create_project(QueueId(1), "服务台", "")?;
        let mut access = admin.access(QueueId(1))?;
        let bot = access.add_bot(Platform::WeCom, "robot", "room")?;
        let requester = access.add_member(bot, "alice")?;
        let assignee = access.add_member(bot, "ben")?;
        admin.set_project_roles(project, requester, &[ProjectRole::Requester])?;
        admin.set_project_roles(
            project,
            assignee,
            &[ProjectRole::Reviewer, ProjectRole::Executor],
        )?;
        admin.set_deployment(DeploymentId(1), 0, true)?;
        let tenant = Mutex::new(org);
        let live = Live {
            tenant: &tenant,
            run: worker.current(&tenant)?.ok_or(Error::NotFound)?,
            installation: Installation::new(OrgId(1), worker.credentials.connection()),
        };
        let endpoint = gateway::open(&worker.http, &worker.credentials).await?;
        live.report(LinkState::Connecting)?;
        live.report(LinkState::Online)?;
        live.with_org(|org| {
            for (sender, message, text) in [
                ("alice", "create", "建单 P1 打印机"),
                ("ben", "approve", "通过 #1"),
            ] {
                org.receive(Incoming {
                    platform: Platform::WeCom,
                    app: "robot",
                    chat: "room",
                    sender,
                    message,
                    mentioned: true,
                    text,
                })?;
            }
            Ok(())
        })?;
        let (left, right) = tokio::io::duplex(8192);
        let mut client = WebSocketStream::from_raw_socket(left, Role::Client, None).await;
        let mut peer = WebSocketStream::from_raw_socket(right, Role::Server, None).await;
        let provider = async {
            let dm = frame(&mut peer).await?;
            assert_eq!(dm["body"]["chatid"], "ben");
            write(
                &mut peer,
                text(json!({
                    "headers":{"req_id":dm["headers"]["req_id"]},"errcode":40003
                })),
            )
            .await?;
            let push = frame(&mut peer).await?;
            assert_eq!(push["body"]["chatid"], "room");
            assert_eq!(push["body"]["markdown"]["content"], "工单 #1 · 执行中");
            Ok(())
        };
        timeout(Duration::from_secs(4), async {
            tokio::select! {
                result = provider => result,
                result = serve(&worker, &live, &mut client, &endpoint) => result,
            }
        })
        .await
        .map_err(|_| Error::Unavailable)??;
        live.with_org(|org| {
            assert!(org.next_notice(bot).is_none());
            assert!(
                org.audit()
                    .iter()
                    .any(|event| event.action == "notice.rejected")
            );
            Ok(())
        })
    }

    #[tokio::test]
    async fn rejected_wecom_heartbeat_requires_reconnection() -> Result<(), Error> {
        let (mut org, cookie) = Organization::provision(OrgId(1), &[QueueId(1)])?;
        let worker = BotWorker::install(
            &mut org,
            br#"{"platform":"wecom","bot_id":"robot","secret":"synthetic"}"#,
        )?;
        org.admin(cookie.expose())?
            .set_deployment(DeploymentId(1), 0, true)?;
        let tenant = Mutex::new(org);
        let run = worker.current(&tenant)?.ok_or(Error::NotFound)?;
        let live = Live {
            tenant: &tenant,
            run,
            installation: Installation::new(OrgId(1), worker.credentials.connection()),
        };
        let endpoint = gateway::open(&worker.http, &worker.credentials).await?;
        let (left, right) = tokio::io::duplex(8192);
        let mut local = WebSocketStream::from_raw_socket(left, Role::Client, None).await;
        let mut peer = WebSocketStream::from_raw_socket(right, Role::Server, None).await;
        let provider = async {
            let Some(Ok(Message::Text(ping))) = peer.next().await else {
                return Err(Error::Invalid);
            };
            let ping: Value = serde_json::from_str(&ping).map_err(|_| Error::Invalid)?;
            assert_eq!(ping["cmd"], "ping");
            write(
                &mut peer,
                text(json!({
                    "headers":{"req_id":ping["headers"]["req_id"]},
                    "errcode":846609
                })),
            )
            .await
        };
        let (result, response) = timeout(Duration::from_secs(5), async {
            tokio::join!(serve(&worker, &live, &mut local, &endpoint), provider)
        })
        .await
        .map_err(|_| Error::Invalid)?;
        response?;
        assert_eq!(result, Err(Error::Unavailable));
        live.with_org(|org| {
            assert_eq!(
                org.deployment(DeploymentId(1))?.wecom_traffic().heartbeats,
                0
            );
            Ok(())
        })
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
            let accepted = ack(&auth["headers"]["req_id"]).into_data();
            write(&mut peer, Message::Binary(accepted)).await?;
            let Some(Ok(Message::Text(ping))) = peer.next().await else {
                return Err(Error::Invalid);
            };
            let ping: Value = serde_json::from_str(&ping).map_err(|_| Error::Invalid)?;
            assert_eq!(ping["cmd"], "ping");
            write(&mut peer, ack(&json!("ping-unrelated"))).await?;
            write(&mut peer, ack(&ping["headers"]["req_id"])).await?;
            write(
                &mut peer,
                text(json!({
                    "cmd":"aibot_event_callback","body":{"event":{"eventtype":"enter_chat"}}
                })),
            )
            .await?;
            write(
                &mut peer,
                Message::Binary(Vec::from(&b"bad-json"[..]).into()),
            )
            .await?;
            let event = json!({"cmd":"aibot_msg_callback","body":{
                "aibotid":"robot","chattype":"group","chatid":"room","msgid":"m1",
                "from":{"userid":"alice"},"msgtype":"text","text":{"content":"@服务台 建单 打印机"}
            }});
            for attempt in 0..2 {
                if attempt == 1 {
                    live.with_org(|org| {
                        org.admin(cookie.expose())?
                            .start_wecom_group_discovery(DeploymentId(1))
                    })?;
                    let mut probe = event.clone();
                    probe["body"]["chatid"] = json!("unbound-room");
                    probe["body"]["msgid"] = json!("probe");
                    probe["body"]["text"]["content"] = json!("@服务台 建单 待确认");
                    let mut direct = probe.clone();
                    direct["body"]["chattype"] = json!("single");
                    direct["body"]["chatid"] = json!("private");
                    write(&mut peer, text(direct)).await?;
                    write(&mut peer, text(probe)).await?;
                }
                let inbound = if attempt == 0 {
                    Message::Binary(event.to_string().into_bytes().into())
                } else {
                    text(event.clone())
                };
                write(&mut peer, inbound).await?;
                let reply = frame(&mut peer).await?;
                assert_eq!(reply["body"]["chatid"], "room");
                assert_eq!(reply["body"]["markdown"]["content"], "工单 #1 · 待处理");
            }
            live.with_org(|org| {
                let stats = org.deployment(DeploymentId(1))?.wecom_traffic();
                assert_eq!(stats.heartbeats, 1);
                assert_eq!(stats.messages, 4);
                assert_eq!(stats.events, 1);
                assert_eq!(stats.ignored, 1);
                assert_eq!(
                    org.deployment(DeploymentId(1))?
                        .wecom_group_candidates()
                        .collect::<Vec<_>>(),
                    [("unbound-room", "alice")]
                );
                assert_eq!(run.routes(org)?, [bot]);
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
