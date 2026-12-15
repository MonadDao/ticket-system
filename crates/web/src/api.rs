use axum::Json;
use axum::extract::{Path, State, rejection::JsonRejection};
use axum::http::{HeaderMap, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use ticket_application::{Access, BotId, Error, MemberId, OrgId, Platform, TicketId};

use crate::integrations::{Failure, Organizations, single};

type Body<T> = Result<Json<T>, JsonRejection>;
type Response = Result<Json<Value>, Failure>;

fn authorized<T>(
    state: &Organizations,
    id: u64,
    headers: &HeaderMap,
    action: impl FnOnce(&mut Access<'_>) -> Result<T, Error>,
) -> Result<T, Failure> {
    let token = single(headers, "authorization")
        .and_then(|v| v.strip_prefix("Bearer "))
        .ok_or(Error::Unauthorized)?;
    Ok(state.with_org(OrgId(id), |org| action(&mut org.bearer(token)?))?)
}

pub(crate) async fn bots(
    State(state): State<Organizations>,
    Path(org): Path<u64>,
    headers: HeaderMap,
) -> Response {
    authorized(&state, org, &headers, |access| {
        Ok(Json(Value::Array(access.bots()?.into_iter().map(|b| json!({
            "id": b.id.0, "platform": b.platform.name(), "app": b.app, "chat": b.chat, "enabled": b.enabled
        })).collect())))
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NewBot {
    platform: String,
    app: String,
    chat: String,
}

pub(crate) async fn add_bot(
    State(state): State<Organizations>,
    Path(org): Path<u64>,
    headers: HeaderMap,
    input: Body<NewBot>,
) -> Result<(StatusCode, Json<Value>), Failure> {
    authorized(&state, org, &headers, |access| {
        let Json(bot) = input.map_err(|_| Error::Invalid)?;
        let id = access.add_bot(
            Platform::try_from(bot.platform.as_str())?,
            &bot.app,
            &bot.chat,
        )?;
        Ok((StatusCode::CREATED, Json(json!({"id": id.0}))))
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Enabled {
    enabled: bool,
}

pub(crate) async fn set_bot(
    State(state): State<Organizations>,
    Path((org, id)): Path<(u64, u64)>,
    headers: HeaderMap,
    input: Body<Enabled>,
) -> Result<StatusCode, Failure> {
    authorized(&state, org, &headers, |access| {
        access.set_bot(BotId(id), input.map_err(|_| Error::Invalid)?.enabled)?;
        Ok(StatusCode::NO_CONTENT)
    })
}

pub(crate) async fn members(
    State(state): State<Organizations>,
    Path(org): Path<u64>,
    headers: HeaderMap,
) -> Response {
    authorized(&state, org, &headers, |access| {
        Ok(Json(Value::Array(
            access
                .members()?
                .into_iter()
                .map(|m| {
                    json!({
                        "id": m.id.0, "bot_id": m.bot.0, "sender": m.sender, "enabled": m.active
                    })
                })
                .collect(),
        )))
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NewMember {
    bot_id: u64,
    sender: String,
}

pub(crate) async fn add_member(
    State(state): State<Organizations>,
    Path(org): Path<u64>,
    headers: HeaderMap,
    input: Body<NewMember>,
) -> Result<(StatusCode, Json<Value>), Failure> {
    authorized(&state, org, &headers, |access| {
        let Json(member) = input.map_err(|_| Error::Invalid)?;
        let id = access.add_member(BotId(member.bot_id), &member.sender)?;
        Ok((StatusCode::CREATED, Json(json!({"id": id.0}))))
    })
}

pub(crate) async fn set_member(
    State(state): State<Organizations>,
    Path((org, id)): Path<(u64, u64)>,
    headers: HeaderMap,
    input: Body<Enabled>,
) -> Result<StatusCode, Failure> {
    authorized(&state, org, &headers, |access| {
        access.set_member(MemberId(id), input.map_err(|_| Error::Invalid)?.enabled)?;
        Ok(StatusCode::NO_CONTENT)
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NewTicket {
    title: String,
}

pub(crate) async fn create_ticket(
    State(state): State<Organizations>,
    Path(org): Path<u64>,
    headers: HeaderMap,
    input: Body<NewTicket>,
) -> Result<(StatusCode, Json<Value>), Failure> {
    authorized(&state, org, &headers, |access| {
        let Json(ticket) = input.map_err(|_| Error::Invalid)?;
        let id = if headers.contains_key("idempotency-key") {
            let key = single(&headers, "idempotency-key").ok_or(Error::Invalid)?;
            access.create_ticket_once(key, &ticket.title)?
        } else {
            access.create_ticket(&ticket.title)?
        };
        Ok((StatusCode::CREATED, Json(json!({"id": id.0, "version": 1}))))
    })
}

pub(crate) async fn ticket(
    State(state): State<Organizations>,
    Path((org, id)): Path<(u64, u64)>,
    headers: HeaderMap,
) -> Response {
    authorized(&state, org, &headers, |access| {
        let ticket = access.ticket(TicketId(id))?;
        Ok(Json(
            json!({"id": id, "title": ticket.title, "status": ticket.status, "version": ticket.version,
                "project_id": ticket.project.map(|p| p.0), "issue_number": ticket.issue}),
        ))
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Close {
    version: i64,
}

pub(crate) async fn close_ticket(
    State(state): State<Organizations>,
    Path((org, id)): Path<(u64, u64)>,
    headers: HeaderMap,
    input: Body<Close>,
) -> Result<StatusCode, Failure> {
    authorized(&state, org, &headers, |access| {
        access.close_ticket(TicketId(id), input.map_err(|_| Error::Invalid)?.version)?;
        Ok(StatusCode::NO_CONTENT)
    })
}
