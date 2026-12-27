//! Server-rendered organization home, ticket links and member decisions.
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
    relations,
    tickets::{TicketStatusBadge, status_name},
    ui::{self, Variant},
};

const STAGES: [(Status, &str); 6] = [
    (Status::PendingReview, "待审查"),
    (Status::AwaitingIssue, "待关联 Issue"),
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
    ticket: Option<u64>,
}

struct BoardPage {
    org: OrgId,
    board: Board,
    focused: Option<TicketId>,
    editor: Option<relations::Editor>,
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
    let filters = http::query::<Filters>(conn).map_err(|_| Error::Invalid)?;
    let focused = filters.ticket.map(TicketId);
    let (board, editor) = state.with_org(org, |tenant| {
        let cookie = session_cookie(conn.request_headers())?;
        let board = tenant.board(cookie)?;
        let editor = match focused {
            Some(id) if board.member.is_none() => {
                Some(relations::Editor::new(&tenant.admin(cookie)?, id)?)
            }
            _ => None,
        };
        Ok((board, editor))
    })?;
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
    let page = BoardPage {
        org,
        board,
        focused,
        editor,
    };
    render(&page, filters.project, status).map(Response::html)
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
        Icon::Ticket => ui::TICKET_PATH,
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
        <svg aria-hidden="true" class="shrink-0" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
            <path d=path/>
        </svg>
    }
}

fn project_icon(development: bool) -> Icon {
    if development {
        Icon::Code
    } else {
        Icon::Folder
    }
}

fn project_number(key: Option<ProjectId>) -> u64 {
    key.map_or(0, |id| id.0)
}

fn masthead(org: OrgId, board: &Board) -> impl IntoView + use<> {
    let viewer = board.member.as_deref().unwrap_or("组织管理员");
    let initial = viewer.chars().next().map(|c| c.to_string());
    view! {
        <header class="border-b border-border bg-card">
            <div class=ui::CONTAINER>
                <div class="flex min-h-15 flex-wrap items-center gap-x-3 gap-y-2 py-3 sm:gap-x-5">
                    <a class="inline-flex shrink-0 items-center gap-2 rounded-md text-lg font-bold tracking-tight"
                        href=url(org,None,None)>
                        {ui::mark()}
                        <span class="sr-only sm:not-sr-only">"MonaDao"</span>
                    </a>
                    <span class="min-w-0 flex-1 basis-24 border-s border-border ps-3 text-sm font-medium wrap-anywhere sm:ps-5">
                        {board.organization_name.clone()}
                    </span>
                    <span class="ms-auto inline-flex min-w-0 items-center gap-2 text-sm wrap-anywhere">
                        <span aria-hidden="true" class="hidden size-8 shrink-0 place-items-center rounded-full bg-accent font-semibold text-accent-foreground sm:grid">
                            {initial}
                        </span>
                        {viewer.to_owned()}
                    </span>
                </div>
            </div>
        </header>
    }
}

fn project_filter(
    href: String,
    current: bool,
    glyph: Icon,
    name: String,
    count: usize,
) -> impl IntoView {
    const LINK: &str = "flex min-h-10 min-w-0 items-center gap-2 rounded-lg px-3 py-2 text-sm font-medium text-muted-foreground \
        hover:bg-muted hover:text-foreground aria-[current=page]:bg-accent aria-[current=page]:font-semibold \
        aria-[current=page]:text-accent-foreground [&>small]:ms-auto [&>small]:ps-1 [&>small]:tabular-nums";
    view! {
        <a class=LINK href=href aria-current=current.then_some("page")>
            {icon(glyph)}
            <span class="min-w-0 wrap-anywhere">{name}</span><small>{count}</small>
        </a>
    }
}

fn render(
    page: &BoardPage,
    selected: Option<u64>,
    stage: Option<Status>,
) -> Result<String, Failure> {
    let org = page.org;
    let board = &page.board;
    let admin = board.member.is_none();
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
            project_filter(
                url(org, number, stage),
                selected == number,
                project_icon(group.development),
                group.name.clone(),
                group.tickets.len(),
            )
        })
        .collect_view();
    let selected_group = |key| selected.is_none_or(|n| n == project_number(key));
    let visible = |row: &BoardTicket| stage.is_none_or(|s| row.status == s);
    if let Some(id) = page.focused
        && !board
            .groups
            .iter()
            .filter(|(key, _)| selected_group(**key))
            .flat_map(|(_, group)| &group.tickets)
            .any(|row| row.id == id && visible(row))
    {
        return Err(Error::NotFound.into());
    }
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
                <a class="inline-flex min-h-10 items-center gap-1.5 border-b-2 border-transparent py-2 text-sm font-medium text-muted-foreground
                    hover:border-border hover:text-foreground aria-[current=page]:border-primary aria-[current=page]:font-semibold aria-[current=page]:text-primary
                    [&>small]:rounded-md [&>small]:bg-muted [&>small]:px-1.5 [&>small]:py-0.5 [&>small]:text-xs [&>small]:tabular-nums aria-[current=page]:[&>small]:bg-accent"
                    href=url(org, selected, filter) aria-current=(stage == filter).then_some("page")>
                    {label}<small>{total}</small>
                </a>
            })
        })
        .collect_view();
    let empty = count_stage(stage) == 0;
    let groups = board
        .groups
        .iter()
        .filter(|(key, _)| selected_group(**key))
        .filter_map(|(&key, group)| {
            let rows = group
                .tickets
                .iter()
                .filter(|row| visible(row))
                .map(|row| ticket_row(page, row))
                .collect_view();
            (!rows.is_empty()).then(|| project_group(org, key, group, rows, admin))
        })
        .collect_view();
    let title = format!("工单管理 · {}", board.organization_name);
    let content = view! {
        <a class="sr-only focus:not-sr-only focus:fixed focus:start-3 focus:top-3 focus:z-10 focus:rounded-md focus:bg-card focus:p-3"
            href="#tickets">"跳到工单列表"</a>
        {masthead(org, board)}
        <main class=ui::CONTAINER>
            <div class="flex flex-wrap items-center gap-3 py-5 sm:py-7">
                <h1 class=ui::H1>"工单管理"</h1>
                <span class=ui::HELP>{scope}</span>
                {admin.then(|| view! {
                    <nav class="flex w-full flex-wrap items-center justify-between gap-2 text-sm max-sm:[&_svg]:hidden sm:ms-auto sm:w-auto sm:gap-5" aria-label="组织设置">
                        <a class="py-2 text-muted-foreground hover:text-primary hover:underline" href=format!("{settings}#bots")>"机器人部署"</a>
                        <a class="py-2 text-muted-foreground hover:text-primary hover:underline" href=format!("{settings}#tokens")>"API 与 Token"</a>
                        <a class=ui::BUTTON data-variant=Variant::Primary.name() href=format!("{settings}#projects")>
                            {icon(Icon::Settings)}"项目设置"
                        </a>
                    </nav>
                })}
            </div>
            <div class="grid items-start gap-4 pb-14 lg:grid-cols-[13rem_minmax(0,1fr)] lg:gap-8">
                <nav class="flex min-w-0 flex-wrap gap-1 lg:grid lg:grid-cols-1" aria-label="按项目筛选">
                    <h2 class="sr-only px-3 py-2 text-sm font-semibold text-muted-foreground lg:not-sr-only">"项目"</h2>
                    {project_filter(url(org, None, stage), selected.is_none(), Icon::Grid, "全部项目".to_owned(), count)}
                    {project_links}
                </nav>
                <div class="min-w-0 space-y-5" id="tickets" tabindex="-1">
                    <nav class="flex flex-wrap items-center gap-x-4 border-b border-border sm:gap-x-6" aria-label="按状态筛选">{stages}</nav>
                    {groups}
                    {empty.then(|| view! {
                        <div class="grid justify-items-center gap-3 rounded-xl border border-dashed border-border bg-card px-4 py-14 text-center">
                            <span class="text-primary [&>svg]:size-9">{icon(Icon::Ticket)}</span>
                            <h2 class=ui::H2>{if stage.is_some() { "当前筛选下没有工单" } else if selected.is_some() { "这个项目还没有工单" } else if admin { "组织还没有工单" } else { "暂无与你相关的工单" }}</h2>
                            {stage.is_some().then(|| ui::link(url(org, selected, None), "查看全部状态", Variant::Outline))}
                            {(admin && count == 0 && stage.is_none()).then(|| ui::link(format!("{settings}#projects"), "配置项目与成员角色", Variant::Primary))}
                        </div>
                    })}
                </div>
            </div>
        </main>
    };
    Ok(document(title, content))
}

fn project_group<Rows: IntoView>(
    org: OrgId,
    key: Option<ProjectId>,
    group: &BoardGroup,
    rows: Rows,
    admin: bool,
) -> impl IntoView + use<Rows> {
    let kind = if group.development {
        "开发项目"
    } else {
        "普通项目"
    };
    let settings = key.filter(|_| admin).map(|id| {
        let href = format!("/o/{}/settings/integrations#project-{}", org.0, id.0);
        view! {
            <a class="ms-auto shrink-0 px-1 py-1.5 text-sm font-medium text-primary hover:underline"
                href=href aria-label=format!("设置项目 {}",group.name)>"设置"</a>
        }
    });
    view! {
        <section class="min-w-0 rounded-xl border border-border bg-card [--ticket-columns:3.5rem_minmax(0,1fr)_9.5rem_repeat(2,minmax(0,0.32fr))_1rem]">
            <div class="flex items-center gap-2 px-3 py-3 sm:gap-3 sm:px-5">
                <span class="grid size-8 shrink-0 place-items-center rounded-lg bg-accent text-accent-foreground">
                    {icon(project_icon(group.development))}
                </span>
                <div class="flex min-w-0 flex-wrap items-baseline gap-x-3 gap-y-0.5 wrap-anywhere">
                    <h2 class="text-base font-semibold">{group.name.clone()}</h2>
                    {key.map(|id|view! {
                        <span class="text-xs text-muted-foreground">{format!("P{} · {kind}",id.0)}</span>
                    })}
                </div>
                {settings}
            </div>
            <div class="hidden gap-x-3 border-t border-border bg-muted/60 px-5 py-2 text-xs font-medium text-muted-foreground md:grid md:grid-cols-(--ticket-columns)" aria-hidden="true">
                <span>"编号"</span><span>"工单标题"</span><span>"状态"</span><span>"提出人"</span><span>"执行人"</span>
            </div>
            {rows}
        </section>
    }
}

fn decision_form(
    org: OrgId,
    row: &BoardTicket,
    task: BoardTask,
    csrf: &str,
) -> impl IntoView + use<> {
    let buttons = match task {
        BoardTask::Review { can_approve } => view! {
            {ui::action("reject", "驳回", Variant::Outline)}
            {(!can_approve).then_some("请先联系管理员指定执行人")}
            {can_approve.then(|| ui::action("approve", "通过审查", Variant::Primary))}
        }
        .into_any(),
        BoardTask::Finish => ui::action("finish", "标记完成", Variant::Primary).into_any(),
    };
    view! {
        <form class="flex w-full flex-wrap items-center gap-2 sm:ms-auto sm:w-auto"
            method="post" action=format!("/o/{}/tickets/{}/decision",org.0,row.id.0)>
            <input type="hidden" name="csrf" value=csrf.to_owned()/>
            <input type="hidden" name="version" value=row.version/>
            <input type="hidden" name="routing" value=row.routing_revision/>
            {buttons}
        </form>
    }
}

fn participant(label: &'static str, name: &str) -> impl IntoView + use<> {
    view! {
        <span class="col-span-full hidden min-w-0 text-sm wrap-anywhere group-open/ticket:block md:col-span-1 md:block">
            <span class="text-muted-foreground md:sr-only">{label}</span>
            {name.to_owned()}
        </span>
    }
}

fn ticket_row(page: &BoardPage, row: &BoardTicket) -> impl IntoView + use<> {
    let org = page.org;
    let focused = page.focused == Some(row.id);
    let editor = page.editor.as_ref().filter(|_| focused);
    let related = (page.board.member.is_none() || !row.related.is_empty())
        .then(|| relations::section(org, &page.board, row, editor));
    let form = row
        .task
        .zip(page.board.csrf())
        .map(|(task, csrf)| decision_form(org, row, task, csrf));
    view! {
        <details class="group/ticket scroll-mt-5 border-t border-border last:rounded-b-xl open:bg-accent/25 target:inset-ring-2 target:inset-ring-primary"
            id=format!("ticket-{}",row.id.0) open=focused>
            <summary class="grid cursor-pointer list-none grid-cols-[minmax(0,1fr)_auto_1rem] items-center gap-x-2 gap-y-2 px-3 py-3.5
                hover:bg-muted/60 focus-visible:-outline-offset-2 group-last/ticket:rounded-b-xl sm:px-5 md:grid-cols-(--ticket-columns) md:gap-x-3
                [&::-webkit-details-marker]:hidden">
                <span class="text-sm text-muted-foreground tabular-nums wrap-anywhere">{format!("#{}",row.id.0)}</span>
                <span class="col-span-full row-start-2 min-w-0 font-medium wrap-anywhere md:col-span-1 md:col-start-2 md:row-start-1">
                    {row.task.map(|task|view! {
                        <em class="me-2 inline-block text-xs font-semibold text-primary not-italic">{match task {
                            BoardTask::Review { .. } => "待我审查",
                            BoardTask::Finish => "待我执行",
                        }}</em>
                    })}
                    {row.title.clone()}
                    {(!row.related.is_empty()).then(|| view! {
                        <small data-link-count class="ms-2 inline-block rounded-md bg-accent px-1.5 py-0.5 text-xs text-accent-foreground">
                            {format!("关联 {}", row.related.len())}
                        </small>
                    })}
                </span>
                <span class="col-start-2 row-start-1 justify-self-start md:col-start-3">
                    <TicketStatusBadge status=row.status/>
                </span>
                {participant("提出人 ", &row.requester)}
                {participant("执行人 ", row.executor.as_deref().unwrap_or("—"))}
                <span class="col-start-3 row-start-1 text-muted-foreground motion-safe:transition-transform group-open/ticket:rotate-90 md:col-start-6 [&>svg]:size-4">
                    {icon(Icon::Chevron)}
                </span>
            </summary>
            <div class="flex flex-wrap items-center gap-x-5 gap-y-3 px-3 pb-4 text-sm text-muted-foreground wrap-anywhere sm:px-5">
                <span>{format!("队列 {}",row.queue.0)}</span>
                <span>{format!("审查人 {}", row.reviewer.as_deref().unwrap_or("—"))}</span>
                <span>{format!("版本 {}", row.version)}</span>
                {form}
            </div>
            {related}
        </details>
    }
}
