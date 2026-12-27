use serde::Deserialize;
use serde_json::{Value, json};
use ticket_application::{Access, BotId, Error, MemberId, OrgId, Platform, Scope, TicketId};
use trillium::{Conn, Handler, Method, Status};
use trillium_router::Router;

use crate::{
    Organizations,
    http::{Failure, Response, json_body, number, single, state},
};

const PREFIX: &str = "/api/v1/orgs/{org}";

#[derive(Clone, Copy)]
pub(crate) enum Operation {
    ListBots,
    AddBot,
    SetBot,
    ListMembers,
    AddMember,
    SetMember,
    CreateTicket,
    GetTicket,
    CloseTicket,
}

pub(crate) struct Contract {
    pub method: Method,
    pub path: &'static str,
    pub id: &'static str,
    pub summary: &'static str,
    pub scope: Scope,
    pub input: Option<&'static str>,
    pub success: Status,
    pub output: Option<&'static str>,
}

impl Operation {
    pub(crate) const ALL: [Self; 9] = [
        Self::ListBots,
        Self::AddBot,
        Self::SetBot,
        Self::ListMembers,
        Self::AddMember,
        Self::SetMember,
        Self::CreateTicket,
        Self::GetTicket,
        Self::CloseTicket,
    ];

    pub(crate) fn contract(self) -> Contract {
        use Method::{Get, Patch, Post};
        use Scope::{
            BotsRead, BotsWrite, MembersRead, MembersWrite, TicketsClose, TicketsCreate,
            TicketsRead,
        };
        use Status::{Created, NoContent, Ok};

        let (method, path, id, summary, scope, input, success, output) = match self {
            Self::ListBots => (
                Get,
                "/bots",
                "listBots",
                "列出队列群绑定",
                BotsRead,
                None,
                Ok,
                Some("Bots"),
            ),
            Self::AddBot => (
                Post,
                "/bots",
                "addBot",
                "添加群绑定",
                BotsWrite,
                Some("NewBot"),
                Created,
                Some("CreatedResource"),
            ),
            Self::SetBot => (
                Patch,
                "/bots/{id}",
                "setBot",
                "启用或停用群绑定",
                BotsWrite,
                Some("Enabled"),
                NoContent,
                None,
            ),
            Self::ListMembers => (
                Get,
                "/members",
                "listMembers",
                "列出队列聊天成员",
                MembersRead,
                None,
                Ok,
                Some("Members"),
            ),
            Self::AddMember => (
                Post,
                "/members",
                "addMember",
                "添加普通聊天成员",
                MembersWrite,
                Some("NewMember"),
                Created,
                Some("CreatedResource"),
            ),
            Self::SetMember => (
                Patch,
                "/members/{id}",
                "setMember",
                "启用或停用聊天成员",
                MembersWrite,
                Some("Enabled"),
                NoContent,
                None,
            ),
            Self::CreateTicket => (
                Post,
                "/tickets",
                "createTicket",
                "创建工单",
                TicketsCreate,
                Some("NewTicket"),
                Created,
                Some("CreatedTicket"),
            ),
            Self::GetTicket => (
                Get,
                "/tickets/{id}",
                "getTicket",
                "查询工单",
                TicketsRead,
                None,
                Ok,
                Some("Ticket"),
            ),
            Self::CloseTicket => (
                Post,
                "/tickets/{id}/close",
                "closeTicket",
                "关闭非项目工单",
                TicketsClose,
                Some("CloseTicket"),
                NoContent,
                None,
            ),
        };
        Contract {
            method,
            path,
            id,
            summary,
            scope,
            input,
            success,
            output,
        }
    }
}

impl Contract {
    pub(crate) fn path(&self) -> String {
        format!("{PREFIX}{}", self.path)
    }
}

impl Handler for Operation {
    async fn run(&self, conn: Conn) -> Conn {
        match self {
            Self::ListBots => bots(conn).await,
            Self::AddBot => add_bot(conn).await,
            Self::SetBot => set_bot(conn).await,
            Self::ListMembers => members(conn).await,
            Self::AddMember => add_member(conn).await,
            Self::SetMember => set_member(conn).await,
            Self::CreateTicket => create_ticket(conn).await,
            Self::GetTicket => ticket(conn).await,
            Self::CloseTicket => close_ticket(conn).await,
        }
    }
}

pub(crate) fn routes(mut router: Router) -> Router {
    for operation in Operation::ALL {
        let contract = operation.contract();
        let path = contract
            .path()
            .replace("{org}", ":org")
            .replace("{id}", ":id");
        let methods: &[_] = match contract.method {
            Method::Get => &[Method::Get, Method::Head],
            ref method => std::slice::from_ref(method),
        };
        router = router.any(methods, path, operation);
    }
    router
}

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

async fn bots(conn: Conn) -> Conn {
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

async fn add_bot(mut conn: Conn) -> Conn {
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

async fn set_bot(mut conn: Conn) -> Conn {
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

async fn members(conn: Conn) -> Conn {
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

async fn add_member(mut conn: Conn) -> Conn {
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

async fn set_member(mut conn: Conn) -> Conn {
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

async fn create_ticket(mut conn: Conn) -> Conn {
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

async fn ticket(conn: Conn) -> Conn {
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

async fn close_ticket(mut conn: Conn) -> Conn {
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
