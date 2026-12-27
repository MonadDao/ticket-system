//! Read direct links on either ticket. Only the focused admin row has edit forms.

use std::collections::BTreeSet;

use leptos::prelude::*;
use serde::Deserialize;
use ticket_application::{Admin, Board, BoardTicket, Error, OrgId, RelationAction, TicketId};
use trillium::Conn;

use crate::{
    Organizations,
    admin::session_cookie,
    http::{self, Response},
    tickets::TicketStatusBadge,
    ui::{self, Variant},
};

pub(crate) fn ticket_url(org: OrgId, id: TicketId) -> String {
    format!("/o/{}?ticket={}#ticket-{}", org.0, id.0, id.0)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    csrf: String,
    revision: u64,
    related: u64,
    action: String,
}

pub(crate) async fn change_relation(mut conn: Conn) -> Conn {
    let result = async {
        let org = OrgId(http::number(&conn, "org")?);
        let source = TicketId(http::number(&conn, "id")?);
        let form = http::form::<Change>(&mut conn, http::WORKSPACE_BODY_LIMIT).await?;
        let state = http::state::<Organizations>(&conn)?;
        let headers = conn.request_headers();
        if http::single(headers, "origin") != Some(state.origin()) {
            return Err(Error::Forbidden.into());
        }
        let action = match form.action.as_str() {
            "link" => RelationAction::Link,
            "unlink" => RelationAction::Unlink,
            _ => return Err(Error::Invalid.into()),
        };
        state.with_org(org, |tenant| {
            let mut admin = tenant.admin(session_cookie(headers)?)?;
            if admin.csrf() != form.csrf {
                return Err(Error::Forbidden);
            }
            admin.change_relation(source, TicketId(form.related), form.revision, action)
        })?;
        Ok(Response::redirect(ticket_url(org, source)))
    }
    .await;
    Response::send(conn, result)
}

pub(crate) struct Editor {
    csrf: String,
    revision: u64,
}

impl Editor {
    pub(crate) fn new(admin: &Admin<'_>, id: TicketId) -> Result<Self, Error> {
        Ok(Self {
            csrf: admin.csrf().to_owned(),
            revision: admin.relation_revision(id)?,
        })
    }

    fn fields(&self) -> impl IntoView + use<> {
        view! {
            <input type="hidden" name="csrf" value=self.csrf.clone()/>
            <input type="hidden" name="revision" value=self.revision/>
        }
    }

    fn add_form(&self, path: &str, board: &Board, row: &BoardTicket) -> impl IntoView + use<> {
        let linked: BTreeSet<_> = row.related.iter().map(|other| other.id).collect();
        let groups = board
            .groups
            .values()
            .filter_map(|group| {
                let options = group
                    .tickets
                    .iter()
                    .filter(|ticket| ticket.id != row.id && !linked.contains(&ticket.id))
                    .map(|ticket| {
                        view! {
                            <option value=ticket.id.0>{format!("#{} · {}", ticket.id.0, ticket.title)}</option>
                        }
                    })
                    .collect_view();
                (!options.is_empty()).then(|| {
                    view! {
                        <optgroup label=group.name.clone()>{options}</optgroup>
                    }
                })
            })
            .collect_view();
        if groups.is_empty() {
            return view! { <p class=ui::HELP>"暂无其他可关联的工单"</p> }.into_any();
        }
        let options = view! {
            <option value="" selected disabled>"选择要关联的工单"</option>
            {groups}
        };
        view! {
            <form class="grid grid-cols-1 items-center gap-2 sm:grid-cols-[minmax(0,1fr)_auto]" method="post" action=path.to_owned()>
                {self.fields()}
                {ui::labelled_select("related", options, "选择要关联的工单")}
                {ui::action("link", "添加关联", Variant::Primary)}
            </form>
        }
        .into_any()
    }

    fn remove_form(&self, path: &str, other: TicketId) -> impl IntoView + use<> {
        view! {
            <form class="ms-auto" method="post" action=path.to_owned()>
                {self.fields()}
                <input type="hidden" name="related" value=other.0/>
                {ui::labelled_action("unlink", "解除关联", Variant::Outline, format!("解除与工单 #{} 的关联", other.0))}
            </form>
        }
    }
}

pub(crate) fn section(
    org: OrgId,
    board: &Board,
    row: &BoardTicket,
    editor: Option<&Editor>,
) -> impl IntoView + use<> {
    let manage = board.member.is_none() && editor.is_none();
    let path = format!("/o/{}/tickets/{}/relations", org.0, row.id.0);
    let links = row
        .related
        .iter()
        .map(|other| {
            view! {
                <li class="flex flex-wrap items-center gap-x-3 gap-y-2 px-3 py-2.5 text-sm wrap-anywhere">
                    <a class="min-w-0 grow basis-full py-1 font-medium text-primary underline-offset-4 hover:underline sm:basis-48"
                        href=ticket_url(org, other.id)>
                        <span class="me-2 text-muted-foreground tabular-nums">{format!("#{}", other.id.0)}</span>
                        {other.title.clone()}
                    </a>
                    <span class="min-w-0 text-xs text-muted-foreground sm:max-w-36">
                        {other.project.as_deref().unwrap_or("未归类").to_owned()}
                    </span>
                    <TicketStatusBadge status=other.status/>
                    {editor.map(|editor| editor.remove_form(&path, other.id))}
                </li>
            }
        })
        .collect_view();
    view! {
        <section class="mx-3 space-y-3 border-t border-border pt-3 pb-4 sm:mx-5">
            <header class="flex flex-wrap items-center justify-between gap-2">
                <h3 class=ui::H3>"任务关联"</h3>
                {manage.then(|| {
                    let label = if row.related.is_empty() { "关联工单" } else { "管理关联" };
                    ui::link(ticket_url(org, row.id), label, Variant::Outline)
                })}
            </header>
            {(!links.is_empty()).then(|| view! {
                <ul class="divide-y divide-border rounded-lg border border-border bg-card">{links}</ul>
            })}
            {editor.map(|editor| editor.add_form(&path, board, row))}
        </section>
    }
}
