use leptos::prelude::*;
use ticket_application::{Admin, Error, MemberId, ProjectId, ProjectRole, Scope, TicketId};

use crate::{
    admin::{Fields, complete, number, queue_field, take},
    ui::{self, Variant},
};

fn role_label(role: ProjectRole) -> &'static str {
    match role {
        ProjectRole::Requester => "提出人",
        ProjectRole::Reviewer => "审查人",
        ProjectRole::Executor => "指定执行人",
        ProjectRole::Observer => "完成通知人",
    }
}

fn repository_select(
    admin: &Admin<'_>,
    current: Option<&str>,
    active: Option<u64>,
) -> impl IntoView + use<> {
    if !admin.github_enabled() {
        return view! {
            <input class=ui::INPUT name="repository" maxlength="140" placeholder="owner/repo" value=current.map(str::to_owned)/>
        }
        .into_any();
    }
    let options = admin
        .github_repositories()
        .map(|repo| {
            let selected = active == Some(repo.id());
            view! { <option value=repo.id() selected=selected>{repo.name().to_owned()}</option> }
        })
        .collect_view();
    let missing = current
        .filter(|_| active.is_none())
        .map(|name| view! { <option disabled selected>{format!("{name}（授权不可用）")}</option> });
    ui::select(
        "repository",
        view! {
            <option value="" selected=current.is_none()>"无仓库（普通项目）"</option>{missing}{options}
        },
    )
    .into_any()
}

pub(crate) fn settings(admin: &Admin<'_>) -> impl IntoView + use<> {
    let csrf = admin.csrf().to_owned();
    let projects = admin.projects().map(|p| {
        let assignments = admin.members().filter_map(|member| {
            let bot = admin.bots().find(|b| b.id == member.bot && b.queue == p.queue)?;
            let identity = format!("{} · {} · {}",bot.platform.name(),bot.chat,member.sender);
            let roles = ProjectRole::ALL.into_iter().map(|role| {
                let checked = p.roles(member.id).any(|r| r == role);
                ui::check(role.name(), role_label(role), checked)
            }).collect_view();
            Some(view! {
                <li class="py-4 last:pb-0"><form method="post">
                    <input type="hidden" name="csrf" value=csrf.clone()/>
                    <input type="hidden" name="project" value=p.id.0/>
                    <input type="hidden" name="member" value=member.id.0/>
                    <fieldset class="min-w-0">
                        <legend class="mb-3 max-w-full text-sm font-medium">{identity}</legend>
                        <div class="flex flex-wrap items-center justify-between gap-3">
                            <div class="grid grid-cols-2 gap-x-5 gap-y-3 sm:flex sm:flex-wrap">{roles}</div>
                            {ui::labelled_action("set_roles", "保存角色", Variant::Outline, format!("保存角色 · P{} · {}", p.id.0, member.sender))}
                        </div>
                    </fieldset>
                </form></li>
            })
        }).collect_view();
        let executor = p.executor().and_then(|id|admin.members().find(|m|m.id==id))
            .map(|m|m.sender.as_str()).unwrap_or("未指定").to_owned();
        let kind = p.repository.as_ref().map_or_else(|| "普通项目".to_owned(),|repo|format!("开发项目 · 私有仓库 {repo}"));
        let blocked = admin.github_enabled() && p.repository.is_some() && admin.github_binding(p.id).is_none();
        let manual = admin.unresolved().filter(|(_,project)| *project == p.id).map(|(ticket,_)| view!{
            <form class=ui::FORM method="post">
                <input type="hidden" name="csrf" value=csrf.clone()/>
                <input type="hidden" name="ticket" value=ticket.0/>
                {ui::field(format!("工单 #{} 待核实，输入本仓库已有 Issue 编号",ticket.0), view! {
                    <input class=ui::INPUT name="number" type="number" min="1" required/>
                })}
                {ui::action("verify_issue", "核实并关联", Variant::Primary)}
            </form>
        }).collect_view();
        view! {
            <article id=format!("project-{}",p.id.0) class="min-w-0 scroll-mt-5 space-y-4 border-t border-border pt-5 target:border-primary">
                <header class="space-y-1">
                    <h3 class=ui::H3>{format!("P{} · {}",p.id.0,p.name)}</h3>
                    <p class=ui::HELP>{format!("{kind} · 队列 {} · 执行人 {}",p.queue.0,executor)}</p>
                </header>
                {blocked.then(|| ui::alert("仓库授权不可用，Issue 任务已暂停。请到 GitHub 设置恢复授权。"))}
                <form class=ui::FORM method="post">
                    <input type="hidden" name="csrf" value=csrf.clone()/>
                    <input type="hidden" name="project" value=p.id.0/>
                    {ui::field("项目名称", view! {
                        <input class=ui::INPUT required name="name" value=p.name.clone() maxlength="80"/>
                    })}
                    {ui::labelled_action("rename_project", "重命名", Variant::Outline, format!("重命名项目 P{}", p.id.0))}
                </form>
                <form class=ui::FORM method="post">
                    <input type="hidden" name="csrf" value=csrf.clone()/>
                    <input type="hidden" name="project" value=p.id.0/>
                    {ui::field("GitHub 私有仓库（选填）", repository_select(
                        admin, p.repository.as_deref(), admin.github_binding(p.id).map(ticket_application::GithubRepository::id)
                    ))}
                    {ui::labelled_action("set_repository", "保存仓库", Variant::Outline, format!("保存仓库 · P{}", p.id.0))}
                </form>
                {manual}
                <details class="space-y-3">
                    <summary class=ui::SUMMARY>"成员角色与完成通知"</summary>
                    <p class=ui::HELP>"允许兼任，不能审查本人提出的工单。指定新执行人会转交本项目全部执行中的工单。取消全部勾选可撤权。"</p>
                    {assignments.is_empty().then(|| view! {
                        <p class=ui::HELP>"该队列还没有聊天成员。"<a class="text-primary underline underline-offset-4" href="#bots">"前往添加成员"</a></p>
                    })}
                    <ul class="divide-y divide-border empty:hidden">{assignments}</ul>
                </details>
                <details class="space-y-3">
                    <summary class=ui::SUMMARY>"创建项目 Token"</summary>
                    <form class="flex flex-wrap items-center gap-4" method="post" autocomplete="off">
                        <input type="hidden" name="csrf" value=csrf.clone()/>
                        <input type="hidden" name="project" value=p.id.0/>
                        {ui::check("tickets:read", "查询此项目工单", false)}
                        {ui::check("tickets:create", "提交此项目工单", false)}
                        {ui::labelled_action("issue_project", "创建项目 Token", Variant::Primary, format!("创建项目 Token · P{}", p.id.0))}
                    </form>
                </details>
            </article>
        }
    }).collect_view();
    view! {
        <section id="projects" class=ui::SECTION>
            <h2 class=ui::H2>"项目与角色"</h2>
            <div class="space-y-1">
                <p class=ui::HELP>"填写私有仓库即为开发项目，审查通过后先关联 GitHub Issue。留空或清空即为普通项目，审查通过后直接指派执行人。"</p>
                <p class=ui::HELP>"设置对下次审查生效。还有工单等待关联 Issue 时，请先完成关联再更换仓库。"</p>
            </div>
            <form class=ui::FORM method="post">
                <input type="hidden" name="csrf" value=csrf/>
                {ui::field("项目名称", view! { <input class=ui::INPUT name="name" required maxlength="80"/> })}
                {ui::field("GitHub 私有仓库（选填）", repository_select(admin,None,None))}
                {queue_field(admin, "受理队列")}
                {ui::action("create_project", "创建项目", Variant::Primary)}
            </form>
            {projects}
        </section>
    }
}

fn submitted_repository(admin: &Admin<'_>, input: String) -> Result<String, Error> {
    if !admin.github_enabled() || input.is_empty() {
        return Ok(input);
    }
    let id: u64 = input.parse().map_err(|_| Error::Invalid)?;
    admin
        .github_repositories()
        .find(|repo| repo.id() == id)
        .map(|repo| repo.name().to_owned())
        .ok_or(Error::Forbidden)
}

fn checked(fields: &mut Fields, name: &str) -> Result<bool, Error> {
    match fields.remove(name).as_deref() {
        None => Ok(false),
        Some("yes") => Ok(true),
        _ => Err(Error::Invalid),
    }
}

pub(crate) fn change(
    admin: &mut Admin<'_>,
    action: &str,
    mut fields: Fields,
) -> Result<Option<String>, Error> {
    match action {
        "create_project" => {
            let queue = ticket_application::QueueId(number(&mut fields, "queue")?);
            let name = take(&mut fields, "name")?;
            let repository =
                submitted_repository(admin, fields.remove("repository").unwrap_or_default())?;
            complete(&fields)?;
            admin.create_project(queue, &name, &repository)?;
        }
        "set_repository" => {
            let id = ProjectId(number(&mut fields, "project")?);
            let repository = submitted_repository(admin, take(&mut fields, "repository")?)?;
            complete(&fields)?;
            admin.set_repository(id, &repository)?;
        }
        "rename_project" => {
            let id = ProjectId(number(&mut fields, "project")?);
            let name = take(&mut fields, "name")?;
            complete(&fields)?;
            admin.rename_project(id, &name)?;
        }
        "set_roles" => {
            let project = ProjectId(number(&mut fields, "project")?);
            let member = MemberId(number(&mut fields, "member")?);
            let mut roles = Vec::new();
            for role in ProjectRole::ALL {
                if checked(&mut fields, role.name())? {
                    roles.push(role);
                }
            }
            complete(&fields)?;
            admin.set_project_roles(project, member, &roles)?;
        }
        "issue_project" => {
            let project = ProjectId(number(&mut fields, "project")?);
            let mut scopes = Vec::new();
            for scope in [Scope::TicketsRead, Scope::TicketsCreate] {
                if checked(&mut fields, scope.name())? {
                    scopes.push(scope);
                }
            }
            complete(&fields)?;
            return Ok(Some(admin.issue_project(project, &scopes)?.expose()));
        }
        "verify_issue" => {
            let id = TicketId(number(&mut fields, "ticket")?);
            let number = number(&mut fields, "number")?;
            complete(&fields)?;
            admin.verify_issue(id, number)?;
        }
        _ => return Err(Error::Invalid),
    }
    Ok(None)
}
