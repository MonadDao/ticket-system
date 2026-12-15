//! Synthetic provider envelopes. These exercise parsing, not live platform credentials.
use serde_json::{Value, json};
use ticket_application::{BotId, Error, OrgId, Organization, Platform, QueueId, TicketId};
use ticket_connectors::{Connection, Installation};

fn exercise(
    platform: Platform,
    binding: &str,
    connection: Connection<'_>,
    data: Value,
    denied: Value,
) -> Result<(), Box<dyn std::error::Error>> {
    let (mut org, cookie) = Organization::provision(OrgId(1), &[QueueId(1)])?;
    let mut admin = org.admin(cookie.expose())?;
    let mut queue = admin.access(QueueId(1))?;
    let bot = queue.add_bot(platform, binding, "room")?;
    queue.add_member(bot, "alice")?;
    let install = Installation::new(OrgId(1), connection);
    let other = Installation::new(OrgId(2), connection);
    let frame = serde_json::to_vec(&data)?;
    assert_eq!(other.receive(&mut org, &frame), Err(Error::Forbidden));
    assert_eq!(
        install.receive(&mut org, &serde_json::to_vec(&denied)?),
        Err(Error::Forbidden)
    );
    assert_eq!(install.receive(&mut org, &frame)?.ticket, TicketId(1));
    assert_eq!(install.receive(&mut org, &frame)?.ticket, TicketId(1));
    org.admin(cookie.expose())?
        .access(QueueId(1))?
        .close_ticket(TicketId(1), 1)?;
    assert!(other.next_push(&org, bot).is_none());
    let push = install.next_push(&org, bot).ok_or(Error::NotFound)?;
    let expected = "工单 #1 · 已关闭";
    let body = match platform {
        Platform::WeCom => {
            json!({"chatid":"room","msgtype":"markdown","markdown":{"content":expected}})
        }
        Platform::Feishu => {
            json!({"receive_id":"room","msg_type":"text","content":r#"{"text":"工单 #1 · 已关闭"}"#})
        }
        Platform::DingTalk => {
            json!({"robotCode":"a","openConversationId":"room","msgKey":"sampleText","msgParam":r#"{"content":"工单 #1 · 已关闭"}"#})
        }
    };
    assert_eq!(push.body, body);
    org.acknowledge(push.receipt);
    assert!(install.next_push(&org, bot).is_none());
    Ok(())
}

#[test]
fn wecom_group_callback_rejects_private_messages() -> Result<(), Box<dyn std::error::Error>> {
    let data = json!({"cmd":"aibot_msg_callback","body":{
        "aibotid":"a","chattype":"group","chatid":"room","msgid":"1",
        "from":{"userid":"alice"},"msgtype":"text","text":{"content":"建单 登录失败"}
    }});
    let mut denied = data.clone();
    denied["body"]["chattype"] = json!("single");
    exercise(
        Platform::WeCom,
        "a",
        Connection::WeComMentions { bot_id: "a" },
        data,
        denied,
    )
}

#[test]
fn feishu_checks_structured_mention_and_strips_only_its_key()
-> Result<(), Box<dyn std::error::Error>> {
    let data = json!({"schema":"2.0","header":{
        "app_id":"a","tenant_key":"t","event_type":"im.message.receive_v1"
    },"event":{
        "sender":{"sender_type":"user","sender_id":{"open_id":"alice"},"tenant_key":"t"},
        "message":{"message_id":"1","chat_id":"room","chat_type":"group","message_type":"text",
            "content":r#"{"text":"@_user_1 建单 登录失败"}"#,
            "mentions":[{"id":{"open_id":"bot"},"key":"@_user_1"}]}
    }});
    let mut denied = data.clone();
    denied["event"]["message"]["mentions"][0]["id"]["open_id"] = json!("someone_else");
    exercise(
        Platform::Feishu,
        "t/a",
        Connection::Feishu {
            app_id: "a",
            tenant: "t",
            bot_open_id: "bot",
        },
        data,
        denied,
    )
}

#[test]
fn dingtalk_checks_at_flag_and_staff_identity() -> Result<(), Box<dyn std::error::Error>> {
    let data = json!({
        "robotCode":"a","chatbotCorpId":"t","senderCorpId":"t","conversationType":"2",
        "msgtype":"text","isInAtList":true,"conversationId":"room","senderStaffId":"alice",
        "senderId":"u","chatbotUserId":"bot","msgId":"1","text":{"content":" 建单 登录失败"}
    });
    let mut denied = data.clone();
    denied["isInAtList"] = json!(false);
    exercise(
        Platform::DingTalk,
        "t/a",
        Connection::DingTalk {
            robot_code: "a",
            corp_id: "t",
        },
        data,
        denied,
    )
}

#[test]
fn identical_app_ids_in_distinct_platform_tenants_do_not_share_pushes() -> Result<(), Error> {
    let (mut org, cookie) = Organization::provision(OrgId(1), &[QueueId(1)])?;
    let mut admin = org.admin(cookie.expose())?;
    let mut queue = admin.access(QueueId(1))?;
    let id = queue.add_bot(Platform::DingTalk, "first/a", "room")?;
    queue.add_member(id, "alice")?;
    let incoming = ticket_application::Incoming {
        platform: Platform::DingTalk,
        app: "first/a",
        chat: "room",
        sender: "alice",
        message: "m",
        mentioned: true,
        text: "建单 设备故障",
    };
    org.receive(incoming)?;
    org.admin(cookie.expose())?
        .access(QueueId(1))?
        .close_ticket(TicketId(1), 1)?;
    let other = Installation::new(
        OrgId(1),
        Connection::DingTalk {
            robot_code: "a",
            corp_id: "other",
        },
    );
    let original = Installation::new(
        OrgId(1),
        Connection::DingTalk {
            robot_code: "a",
            corp_id: "first",
        },
    );
    assert!(original.next_push(&org, BotId(1)).is_some());
    assert!(other.next_push(&org, BotId(1)).is_none());
    Ok(())
}

#[test]
fn a_managed_installation_cannot_use_a_disconnected_or_stopped_route() -> Result<(), Error> {
    use ticket_application::LinkState;
    let (mut org, cookie) = Organization::provision(OrgId(1), &[QueueId(7)])?;
    let id = org.register_deployment(Platform::WeCom, "a")?;
    let mut admin = org.admin(cookie.expose())?;
    let mut queue = admin.access(QueueId(7))?;
    let bot = queue.add_bot(Platform::WeCom, "a", "room")?;
    queue.add_member(bot, "alice")?;
    let install = Installation::new(OrgId(1), Connection::WeComMentions { bot_id: "a" });
    let bytes=br#"{"cmd":"aibot_msg_callback","body":{"aibotid":"a","chattype":"group","chatid":"room","msgid":"m","from":{"userid":"alice"},"msgtype":"text","text":{"content":"\u5efa\u5355 test"}}}"#;
    assert_eq!(install.receive(&mut org, bytes), Err(Error::Forbidden));
    org.admin(cookie.expose())?.set_deployment(id, 0, true)?;
    assert_eq!(install.receive(&mut org, bytes), Err(Error::Forbidden));
    org.deployment(id)?
        .run()
        .ok_or(Error::NotFound)?
        .report(&mut org, LinkState::Online)?;
    let reply = install.receive(&mut org, bytes)?;
    org.admin(cookie.expose())?
        .access(QueueId(7))?
        .close_ticket(reply.ticket, 1)?;
    assert!(install.next_push(&org, bot).is_some());
    org.admin(cookie.expose())?.set_deployment(id, 1, false)?;
    assert_eq!(install.receive(&mut org, bytes), Err(Error::Forbidden));
    assert!(install.next_push(&org, bot).is_none());
    Ok(())
}
