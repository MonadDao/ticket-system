//! Server-rendered organization home and member decisions.
use leptos::prelude::*;
use serde::Deserialize;
use ticket_application::{
    Board, BoardGroup, BoardTask, BoardTicket, Error, MemberAction, OrgId, ProjectId, Status,
    TicketId,
};
use trillium::Conn;

use crate::{
    Organizations,
    admin::session_cookie,
    http::{self, Failure, Response, single},
    page::document,
    tickets::{TicketStatusBadge, status_name},
};

const STAGES: [(Status, &str); 6] = [
    (Status::PendingReview, "待审查"),
    (Status::AwaitingIssue, "待关联"),
    (Status::InProgress, "执行中"),
    (Status::Closed, "已关闭"),
    (Status::Rejected, "已驳回"),
    (Status::Open, "待处理"),
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Filters {
    // Zero selects unclassified work. No project parameter selects all groups.
    project: Option<u64>,
    status: Option<String>,
}

fn url(org: OrgId, project: Option<u64>, status: Option<Status>) -> String {
    let base = format!("/o/{}", org.0);
    match (project, status.map(status_name)) {
        (None, None) => base,
        (Some(p), None) => format!("{base}?project={p}"),
        (None, Some(s)) => format!("{base}?status={s}"),
        (Some(p), Some(s)) => format!("{base}?project={p}&status={s}"),
    }
}

pub(crate) async fn show(conn: Conn) -> Conn {
    let result = show_board(&conn);
    Response::send(conn, result)
}

fn show_board(conn: &Conn) -> Result<Response, Failure> {
    let org = OrgId(http::number(conn, "org")?);
    let state = http::state::<Organizations>(conn)?;
    let board = state.with_org(org, |tenant| {
        tenant.board(session_cookie(conn.request_headers())?)
    })?;
    let filters = http::query::<Filters>(conn).map_err(|_| Error::Invalid)?;
    let status = filters
        .status
        .as_deref()
        .map(|name| {
            STAGES
                .iter()
                .find_map(|&(status, _)| (status_name(status) == name).then_some(status))
                .ok_or(Error::Invalid)
        })
        .transpose()?;
    if let Some(project) = filters.project {
        let key = (project != 0).then_some(ProjectId(project));
        if !board.groups.contains_key(&key) {
            return Err(Error::NotFound.into());
        }
    }
    Ok(Response::html(render(org, board, filters.project, status)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Decision {
    csrf: String,
    version: i64,
    routing: usize,
    action: String,
}

pub(crate) async fn decide(mut conn: Conn) -> Conn {
    let result = decide_ticket(&mut conn).await;
    Response::send(conn, result)
}

async fn decide_ticket(conn: &mut Conn) -> Result<Response, Failure> {
    let org = http::number(conn, "org")?;
    let ticket = http::number(conn, "id")?;
    let decision = http::form::<Decision>(conn, http::WORKSPACE_BODY_LIMIT).await;
    let state = http::state::<Organizations>(conn)?;
    let headers = conn.request_headers();
    if single(headers, "origin") != Some(state.origin()) {
        return Err(Error::Forbidden.into());
    }
    let form = decision.map_err(|_| Error::Invalid)?;
    let action = match form.action.as_str() {
        "approve" => MemberAction::Approve,
        "reject" => MemberAction::Reject,
        "finish" => MemberAction::Finish,
        _ => return Err(Error::Invalid.into()),
    };
    state.with_org(OrgId(org), |tenant| {
        tenant.decide(
            session_cookie(headers)?,
            &form.csrf,
            TicketId(ticket),
            form.version,
            form.routing,
            action,
        )
    })?;
    Ok(Response::redirect(format!("/o/{org}#ticket-{ticket}")))
}

#[derive(Clone, Copy)]
enum Icon {
    Ticket,
    Grid,
    Code,
    Folder,
    Settings,
    Chevron,
}

fn icon(icon: Icon) -> impl IntoView {
    let path = match icon {
        Icon::Ticket => "M3 5h18v5a2 2 0 0 0 0 4v5H3v-5a2 2 0 0 0 0-4z M14 5v2m0 4v2m0 4v2",
        Icon::Grid => "M3 3h7v7H3z M14 3h7v7h-7z M3 14h7v7H3z M14 14h7v7h-7z",
        Icon::Code => "m7 7-5 5 5 5m10-10 5 5-5 5M14 4l-4 16",
        Icon::Folder => {
            "M3 6a2 2 0 0 1 2-2h5l2 3h7a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z M3 10h18"
        }
        Icon::Settings => {
            "M4 6h7m4 0h5M4 12h2m4 0h10M4 18h10m4 0h2M11 6a2 2 0 1 0 4 0 2 2 0 1 0-4 0M6 12a2 2 0 1 0 4 0 2 2 0 1 0-4 0M14 18a2 2 0 1 0 4 0 2 2 0 1 0-4 0"
        }
        Icon::Chevron => "m9 6 6 6-6 6",
    };
    view! {
        <svg aria-hidden="true" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
            <path d=path/>
        </svg>
    }
}

fn project_icon(development: bool) -> impl IntoView {
    if development {
        icon(Icon::Code)
    } else {
        icon(Icon::Folder)
    }
}

fn project_number(key: Option<ProjectId>) -> u64 {
    key.map_or(0, |id| id.0)
}

fn render(org: OrgId, board: Board, selected: Option<u64>, stage: Option<Status>) -> String {
    let admin = board.member.is_none();
    let viewer = board.member.as_deref().unwrap_or("组织管理员").to_owned();
    let scope = if admin {
        "组织全部工单"
    } else {
        "与我相关"
    };
    let settings = format!("/o/{}/settings/integrations", org.0);
    let count = board
        .groups
        .values()
        .map(|g| g.tickets.len())
        .sum::<usize>();
    let project_links = board
        .groups
        .iter()
        .map(|(&key, group)| {
            let number = Some(project_number(key));
            view! {
                <a href=url(org, number, stage) aria-current=(selected == number).then_some("page")>
                    {project_icon(group.development)}
                    <span>{group.name.clone()}</span><small>{group.tickets.len()}</small>
                </a>
            }
        })
        .collect_view();
    let selected_group = |key| selected.is_none_or(|n| n == project_number(key));
    let count_stage = |filter: Option<Status>| {
        board
            .groups
            .iter()
            .filter(|(key, _)| selected_group(**key))
            .flat_map(|(_, g)| g.tickets.iter())
            .filter(|t| filter.is_none_or(|s| s == t.status))
            .count()
    };
    let stages = std::iter::once((None, "全部"))
        .chain(STAGES.into_iter().map(|(s, name)| (Some(s), name)))
        .filter_map(|(filter, label)| {
            let total = count_stage(filter);
            if filter.is_some() && total == 0 && filter != stage {
                return None;
            }
            Some(view! {
                <a href=url(org, selected, filter) aria-current=(stage == filter).then_some("page")>
                    {label}<small>{total}</small>
                </a>
            })
        })
        .collect_view();
    let empty = count_stage(stage) == 0;
    let csrf = board.csrf().map(str::to_owned);
    let groups = board
        .groups
        .into_iter()
        .filter_map(|(key, mut group)| {
            if !selected_group(key) {
                return None;
            }
            group
                .tickets
                .retain(|row| stage.is_none_or(|s| row.status == s));
            (!group.tickets.is_empty())
                .then(|| project_group(org, key, group, csrf.as_deref(), admin))
        })
        .collect_view();
    let content = view! {
        <header class="mast"><div class="wrap">
            <a class="brand" href=url(org,None,None)><span>{icon(Icon::Ticket)}</span>"MonaDao"</a>
            <span class="org">{format!("组织 {}", org.0)}</span>
            <span class="viewer"><b aria-hidden="true">{viewer.chars().next().map(|c|c.to_string())}</b>{viewer}</span>
        </div></header>
        <main class="wrap workspace">
            <div class="heading">
                <h1>"工单管理"</h1><span>{scope}</span>
                {admin.then(|| view! {<nav class="manage" aria-label="组织设置">
                    <a href=format!("{settings}#bots")>"机器人部署"</a>
                    <a class="button" href=format!("{settings}#projects")>{icon(Icon::Settings)}"项目设置"</a>
                </nav>})}
            </div>
            <div class="columns">
                <nav class="projects" aria-label="按项目筛选">
                    <h2>"项目"</h2>
                    <a href=url(org, None, stage) aria-current=selected.is_none().then_some("page")>
                        {icon(Icon::Grid)}<span>"全部项目"</span><small>{count}</small>
                    </a>
                    {project_links}
                </nav>
                <div class="results">
                    <nav class="stages" aria-label="按状态筛选">{stages}</nav>
                    {groups}
                    {empty.then(|| view! {
                        <div class="empty">
                            {icon(Icon::Ticket)}
                            <h2>{if stage.is_some() { "当前筛选下没有工单" } else if selected.is_some() { "这个项目还没有工单" } else if admin { "组织还没有工单" } else { "暂无与你相关的工单" }}</h2>
                            {stage.is_some().then(|| view! { <a href=url(org,selected,None)>"查看全部状态"</a> })}
                            {(admin && count == 0 && stage.is_none()).then(|| view! { <a href=format!("{settings}#projects")>"配置项目与成员角色"</a> })}
                        </div>
                    })}
                </div>
            </div>
        </main>
    };
    document(format!("工单管理 · 组织 {}", org.0), content)
}

fn project_group(
    org: OrgId,
    key: Option<ProjectId>,
    group: BoardGroup,
    csrf: Option<&str>,
    admin: bool,
) -> impl IntoView + use<> {
    let kind = if group.development {
        "开发项目"
    } else {
        "普通项目"
    };
    let settings = key.filter(|_| admin).map(|id| {
        let href = format!("/o/{}/settings/integrations#project-{}", org.0, id.0);
        view! {<a href=href aria-label=format!("设置项目 {}",group.name)>"设置"</a>}
    });
    let rows = group
        .tickets
        .into_iter()
        .map(|row| ticket_row(org, row, csrf))
        .collect_view();
    view! {
        <section class="group">
            <div class="group-title">
                <span class=if group.development { "glyph dev" } else { "glyph" }>{project_icon(group.development)}</span>
                <h2>{group.name}</h2>
                {key.map(|id|view! {<span class="kind">{format!("P{} · {kind}",id.0)}</span>})}
                {settings}
            </div>
            <div class="line labels" aria-hidden="true">
                <span>"编号"</span><span>"工单标题"</span><span>"状态"</span><span>"提出人"</span><span>"执行人"</span>
            </div>
            {rows}
        </section>
    }
}

fn ticket_row(org: OrgId, row: BoardTicket, csrf: Option<&str>) -> impl IntoView + use<> {
    let form = row.task.zip(csrf).map(|(task, csrf)| {
        let finish = matches!(task,BoardTask::Finish);
        let review = matches!(task,BoardTask::Review { .. });
        let approve = matches!(task,BoardTask::Review { can_approve: true });
        view! {
            <form method="post" action=format!("/o/{}/tickets/{}/decision",org.0,row.id.0)>
                <input type="hidden" name="csrf" value=csrf.to_owned()/>
                <input type="hidden" name="version" value=row.version/>
                <input type="hidden" name="routing" value=row.routing_revision/>
                {review.then(|| view! { <button class="secondary" name="action" value="reject">"驳回"</button> })}
                {(review && !approve).then_some("请先联系管理员指定执行人")}
                {approve.then(|| view! { <button name="action" value="approve">"通过审查"</button> })}
                {finish.then(|| view! { <button name="action" value="finish">"标记完成"</button> })}
            </form>
        }
    });
    view! {
        <details class="ticket" id=format!("ticket-{}",row.id.0)>
            <summary class="line">
                <span class="number">{format!("#{}",row.id.0)}</span>
                <span class="subject">{row.task.map(|task|view! { <em>{match task {
                    BoardTask::Review { .. } => "待我审查",
                    BoardTask::Finish => "待我执行",
                }}</em> })}{row.title}</span>
                <TicketStatusBadge status=row.status/>
                <span class="person"><span>"提出人 "</span>{row.requester}</span>
                <span class="person"><span>"执行人 "</span>{row.executor.unwrap_or_else(||"—".to_owned())}</span>
                {icon(Icon::Chevron)}
            </summary>
            <div class="detail">
                <span>{format!("队列 {}",row.queue.0)}</span>
                <span>{format!("审查人 {}", row.reviewer.as_deref().unwrap_or("—"))}</span>
                <span>{format!("版本 {}", row.version)}</span>
                {form}
            </div>
        </details>
    }
}
