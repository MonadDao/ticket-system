//! Cross-tenant and replay behavior, independent of HTTP and platform SDKs.
use ticket_application::{
    Actor, BotId, Error, Incoming, MemberId, OrgId, Organization, Platform, QueueId, Scope,
    TicketId, TokenId,
};

fn binding(platform: Platform) -> &'static str {
    match platform {
        Platform::WeCom => "app-A",
        Platform::Feishu | Platform::DingTalk => "tenant/app-A",
    }
}

fn message<'a>(platform: Platform, id: &'a str, text: &'a str) -> Incoming<'a> {
    Incoming {
        platform,
        app: binding(platform),
        chat: "room",
        sender: "alice",
        message: id,
        mentioned: true,
        text,
    }
}

fn setup(platform: Platform, org_id: u64) -> Result<(Organization, String), Error> {
    let (mut org, cookie) = Organization::provision(OrgId(org_id), &[QueueId(1), QueueId(2)])?;
    let mut admin = org.admin(cookie.expose())?;
    let mut queue = admin.access(QueueId(1))?;
    assert_eq!(
        queue.add_bot(platform, binding(platform), "room")?,
        BotId(1)
    );
    assert_eq!(queue.add_member(BotId(1), "alice")?, MemberId(1));
    queue.add_member(BotId(1), "bob")?;
    let key = admin.issue(
        QueueId(1),
        &[
            Scope::TicketsRead,
            Scope::TicketsClose,
            Scope::MembersWrite,
            Scope::BotsWrite,
        ],
    )?;
    Ok((org, key.expose()))
}

#[test]
fn each_transport_creates_once_and_notifies_the_original_conversation() -> Result<(), Error> {
    for platform in [Platform::WeCom, Platform::Feishu, Platform::DingTalk] {
        let (mut org, token) = setup(platform, 1)?;
        for _ in 0..2 {
            let result = org.receive(message(platform, "m1", "建单 打印机故障"))?;
            assert_eq!(result.to_string(), "工单 #1 · 待处理");
        }
        assert_eq!(
            org.audit()
                .iter()
                .filter(|e| e.action == "ticket.create")
                .count(),
            1
        );
        let other = Incoming {
            sender: "bob",
            ..message(platform, "m2", "查进度 #1")
        };
        assert_eq!(org.receive(other), Err(Error::NotFound));
        let ticket = TicketId(1);
        let mut api = org.bearer(&token)?;
        assert_eq!(api.ticket(ticket)?.title, "打印机故障");
        api.close_ticket(ticket, 1)?;
        assert_eq!(api.close_ticket(ticket, 1), Err(Error::Conflict));
        let (event, bot, notice) = org.pending(BotId(1)).ok_or(Error::NotFound)?;
        assert_eq!(
            (bot.app.as_str(), bot.chat.as_str()),
            (binding(platform), "room")
        );
        assert_eq!(notice.to_string(), "工单 #1 · 已关闭");
        assert_eq!(org.receive(message(platform, "m3", "查进度 #1"))?, notice);
        assert_eq!(
            org.receive(message(platform, "m1", "建单 打印机故障"))?,
            notice
        );
        assert_eq!(org.pending(BotId(1)).map(|p| p.0), Some(event));
        org.acknowledge(event);
        assert!(org.pending(BotId(1)).is_none());
        let closed: Vec<_> = org
            .audit()
            .iter()
            .filter(|e| e.action == "ticket.close")
            .collect();
        assert_eq!(closed.len(), 1);
        assert_eq!(closed[0].actor, Actor::Token(TokenId(1)));
    }
    Ok(())
}

#[test]
fn denied_contexts_cannot_create_read_replay_or_receive_a_push() -> Result<(), Error> {
    let (mut org, key) = setup(Platform::Feishu, 1)?;
    let incoming = || message(Platform::Feishu, "m", "建单 VPN");
    let before = org.audit().len();
    for invalid in [
        Incoming {
            mentioned: false,
            ..incoming()
        },
        Incoming {
            sender: "mallory",
            ..incoming()
        },
        Incoming {
            chat: "other",
            ..incoming()
        },
        Incoming {
            app: "other",
            ..incoming()
        },
        Incoming {
            platform: Platform::DingTalk,
            ..incoming()
        },
    ] {
        assert_eq!(org.receive(invalid), Err(Error::Forbidden));
    }
    assert_eq!(org.audit().len(), before);
    org.receive(incoming())?;
    assert_eq!(
        org.receive(Incoming {
            sender: "bob",
            ..incoming()
        }),
        Err(Error::Forbidden)
    );
    org.bearer(&key)?.close_ticket(TicketId(1), 1)?;
    org.bearer(&key)?.set_member(MemberId(1), false)?;
    assert_eq!(org.receive(incoming()), Err(Error::Forbidden));
    assert!(org.pending(BotId(1)).is_none());
    org.bearer(&key)?.set_member(MemberId(1), true)?;
    assert!(org.pending(BotId(1)).is_none());
    org.receive(message(Platform::Feishu, "m2", "建单 网络"))?;
    org.bearer(&key)?.close_ticket(TicketId(2), 1)?;
    org.bearer(&key)?.set_bot(BotId(1), false)?;
    assert_eq!(org.receive(incoming()), Err(Error::Forbidden));
    assert!(org.pending(BotId(1)).is_none());
    Ok(())
}

#[test]
fn tenants_with_the_same_external_ids_cannot_share_tokens_receipts_or_acks() -> Result<(), Error> {
    let (mut a, key_a) = setup(Platform::WeCom, 1)?;
    let (mut b, key_b) = setup(Platform::WeCom, 2)?;
    assert!(matches!(b.bearer(&key_a), Err(Error::Unauthorized)));
    for (org, token) in [(&mut a, &key_a), (&mut b, &key_b)] {
        let reply = org.receive(message(Platform::WeCom, "m1", "建单 开通账号"))?;
        assert_eq!(reply.ticket, TicketId(1));
        org.bearer(token)?.close_ticket(reply.ticket, 1)?;
    }
    let (event, _, _) = a.pending(BotId(1)).ok_or(Error::NotFound)?;
    b.acknowledge(event);
    assert!(b.pending(BotId(1)).is_some());
    Ok(())
}

#[test]
fn queue_bound_management_cannot_cross_routes_or_elevate_permissions() -> Result<(), Error> {
    let (mut org, cookie) = Organization::provision(OrgId(1), &[QueueId(1), QueueId(2)])?;
    let mut admin = org.admin(cookie.expose())?;
    assert!(admin.issue(QueueId(1), &[]).is_err());
    assert!(admin.issue(QueueId(3), &[Scope::BotsRead]).is_err());
    let mut one = admin.access(QueueId(1))?;
    assert_eq!(
        one.add_bot(
            Platform::WeCom,
            "https://example.invalid/hook?key=private",
            "room"
        ),
        Err(Error::Invalid)
    );
    assert_eq!(
        one.add_bot(Platform::Feishu, "A", "room"),
        Err(Error::Invalid)
    );
    let bot = one.add_bot(Platform::Feishu, "t/A", "B")?;
    let member = one.add_member(bot, "alice")?;
    let ticket = one.create_ticket("secret")?;
    let token = admin.issue(QueueId(2), &Scope::ALL)?.expose();
    let mut two = org.bearer(&token)?;
    assert!(two.bots()?.is_empty());
    assert!(two.members()?.is_empty());
    assert_eq!(two.set_bot(bot, false), Err(Error::NotFound));
    assert_eq!(two.add_member(bot, "mallory"), Err(Error::NotFound));
    assert_eq!(two.set_member(member, false), Err(Error::NotFound));
    assert!(matches!(two.ticket(ticket), Err(Error::NotFound)));
    assert_eq!(two.close_ticket(ticket, 1), Err(Error::NotFound));
    Ok(())
}
