use serde::Deserialize;
use serde_json::{Value, json};
use ticket_application::{Access, BotId, Error, MemberId, OrgId, Platform, TicketId};
use trillium::{Conn, Status};

use crate::{
    Organizations,
    http::{Failure, Response, json_body, number, single, state},
};

fn authorized<T>(
    conn: &Conn,
    org: u64,
    action: impl FnOnce(&mut Access<'_>) -> Result<T, Error>,
) -> Result<T, Failure> {
    let state = state::<Organizations>(conn)?;
    let token = single(conn.request_headers(), "authorization")
        .and_then(|v| v.strip_prefix("Bearer "))
        .ok_or(Error::Unauthorized)?;
    Ok(state.with_org(OrgId(org), |tenant| action(&mut tenant.bearer(token)?))?)
}

pub(crate) async fn bots(conn: Conn) -> Conn {
    let result = number(&conn, "org").and_then(|org| {
        authorized(&conn, org, |access| {
            let bots = access.bots()?.into_iter().map(|b| json!({
                "id": b.id.0, "platform": b.platform.name(), "app": b.app, "chat": b.chat, "enabled": b.enabled
            }));
            Ok(Response::json(Status::Ok, Value::Array(bots.collect())))
        })
    });
    Response::send(conn, result)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewBot {
    platform: String,
    app: String,
    chat: String,
}

pub(crate) async fn add_bot(mut conn: Conn) -> Conn {
    let result = async {
        let org = number(&conn, "org")?;
        let input = json_body::<NewBot>(&mut conn).await;
        authorized(&conn, org, |access| {
            let bot = input?;
            let id = access.add_bot(
                Platform::try_from(bot.platform.as_str())?,
                &bot.app,
                &bot.chat,
            )?;
            Ok(Response::json(Status::Created, json!({"id": id.0})))
        })
    }
    .await;
    Response::send(conn, result)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Enabled {
    enabled: bool,
}

pub(crate) async fn set_bot(mut conn: Conn) -> Conn {
    let result = async {
        let org = number(&conn, "org")?;
        let id = BotId(number(&conn, "id")?);
        let input = json_body::<Enabled>(&mut conn).await;
        authorized(&conn, org, |access| {
            access.set_bot(id, input?.enabled)?;
            Ok(Response::empty(Status::NoContent))
        })
    }
    .await;
    Response::send(conn, result)
}

pub(crate) async fn members(conn: Conn) -> Conn {
    let result = number(&conn, "org").and_then(|org| {
        authorized(&conn, org, |access| {
            let members = access.members()?.into_iter().map(|m| {
                json!({ "id": m.id.0, "bot_id": m.bot.0, "sender": m.sender, "enabled": m.active })
            });
            Ok(Response::json(Status::Ok, Value::Array(members.collect())))
        })
    });
    Response::send(conn, result)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewMember {
    bot_id: u64,
    sender: String,
}

pub(crate) async fn add_member(mut conn: Conn) -> Conn {
    let result = async {
        let org = number(&conn, "org")?;
        let input = json_body::<NewMember>(&mut conn).await;
        authorized(&conn, org, |access| {
            let member = input?;
            let id = access.add_member(BotId(member.bot_id), &member.sender)?;
            Ok(Response::json(Status::Created, json!({"id": id.0})))
        })
    }
    .await;
    Response::send(conn, result)
}

pub(crate) async fn set_member(mut conn: Conn) -> Conn {
    let result = async {
        let org = number(&conn, "org")?;
        let id = MemberId(number(&conn, "id")?);
        let input = json_body::<Enabled>(&mut conn).await;
        authorized(&conn, org, |access| {
            access.set_member(id, input?.enabled)?;
            Ok(Response::empty(Status::NoContent))
        })
    }
    .await;
    Response::send(conn, result)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewTicket {
    title: String,
}

pub(crate) async fn create_ticket(mut conn: Conn) -> Conn {
    let result = async {
        let org = number(&conn, "org")?;
        let input = json_body::<NewTicket>(&mut conn).await;
        authorized(&conn, org, |access| {
            let ticket = input?;
            let headers = conn.request_headers();
            let id = if headers.has_header("idempotency-key") {
                let key = single(headers, "idempotency-key").ok_or(Error::Invalid)?;
                access.create_ticket_once(key, &ticket.title)?
            } else {
                access.create_ticket(&ticket.title)?
            };
            Ok(Response::json(
                Status::Created,
                json!({"id": id.0, "version": 1}),
            ))
        })
    }
    .await;
    Response::send(conn, result)
}

pub(crate) async fn ticket(conn: Conn) -> Conn {
    let result = (|| {
        let org = number(&conn, "org")?;
        let id = number(&conn, "id")?;
        authorized(&conn, org, |access| {
            let ticket = access.ticket(TicketId(id))?;
            Ok(Response::json(
                Status::Ok,
                json!({"id": id, "title": ticket.title, "status": ticket.status, "version": ticket.version,
                    "project_id": ticket.project.map(|p| p.0), "issue_number": ticket.issue}),
            ))
        })
    })();
    Response::send(conn, result)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Close {
    version: i64,
}

pub(crate) async fn close_ticket(mut conn: Conn) -> Conn {
    let result = async {
        let org = number(&conn, "org")?;
        let id = TicketId(number(&conn, "id")?);
        let input = json_body::<Close>(&mut conn).await;
        authorized(&conn, org, |access| {
            access.close_ticket(id, input?.version)?;
            Ok(Response::empty(Status::NoContent))
        })
    }
    .await;
    Response::send(conn, result)
}
