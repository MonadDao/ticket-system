use leptos::prelude::*;
use ticket_application::{Admin, Error, MemberId, ProjectId, ProjectRole, Scope, TicketId};

use crate::admin::{Fields, complete, number, take};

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
        return view! { <input name="repository" maxlength="140" placeholder="owner/repo" value=current.map(str::to_owned)/> }.into_any();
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
    view! {
        <select name="repository">
            <option value="" selected=current.is_none()>"无仓库（普通项目）"</option>{missing}{options}
        </select>
    }.into_any()
}

pub(crate) fn settings(admin: &Admin<'_>) -> impl IntoView + use<> {
    let csrf = admin.csrf().to_owned();
    let queues = admin
        .queues()
        .map(|q| view! {<option value=q.0>{q.0}</option>})
        .collect_view();
    let projects = admin.projects().map(|p| {
        let assignments = admin.members().filter_map(|member| {
            let bot = admin.bots().find(|b| b.id == member.bot && b.queue == p.queue)?;
            let identity = format!("{} · {} · {}",bot.platform.name(),bot.chat,member.sender);
            let roles = ProjectRole::ALL.into_iter().map(|role| {
                let checked = p.roles(member.id).any(|r| r == role);
                view!{ <label><input type="checkbox" checked=checked name=role.name() value="yes"/>{role_label(role)}</label> }
            }).collect_view();
            Some(view! {
                <li><form method="post">
                    <input type="hidden" name="csrf" value=csrf.clone()/>
                    <input type="hidden" name="project" value=p.id.0/>
                    <input type="hidden" name="member" value=member.id.0/>
                    <fieldset><legend>{identity}</legend>
                        {roles}
                        <button type="submit" name="action" value="set_roles">"保存角色"</button>
                    </fieldset>
                </form></li>
            })
        }).collect_view();
        let executor = p.executor().and_then(|id|admin.members().find(|m|m.id==id))
            .map(|m|m.sender.as_str()).unwrap_or("未指定").to_owned();
        let kind = p.repository.as_ref().map_or_else(|| "普通项目".to_owned(),|repo|format!("开发项目 · 私有仓库 {repo}"));
        let blocked = admin.github_enabled() && p.repository.is_some() && admin.github_binding(p.id).is_none();
        let manual = admin.unresolved().filter(|(_,project)| *project == p.id).map(|(ticket,_)| view!{
            <form method="post">
                <input type="hidden" name="csrf" value=csrf.clone()/>
                <input type="hidden" name="ticket" value=ticket.0/>
                <label>{format!("工单 #{} 待核实，输入本仓库已有 Issue 编号",ticket.0)}
                    <input name="number" type="number" min="1" required/>
                </label>
                <button type="submit" name="action" value="verify_issue">"核实并关联"</button>
            </form>
        }).collect_view();
        view! {
            <article id=format!("project-{}",p.id.0)>
                <h3>{format!("P{} · {}",p.id.0,p.name)}</h3>
                <p>{format!("{kind} · 队列 {} · 执行人 {}",p.queue.0,executor)}</p>
                {blocked.then(|| view! { <p>"仓库授权不可用，Issue 任务已暂停。请到 GitHub 设置恢复授权。"</p> })}
                <form method="post">
                    <input type="hidden" name="csrf" value=csrf.clone()/>
                    <input type="hidden" name="project" value=p.id.0/>
                    <label>"项目名称"<input required name="name" value=p.name.clone() maxlength="80"/></label>
                    <button type="submit" name="action" value="rename_project">"重命名"</button>
                </form>
                <form method="post">
                    <input type="hidden" name="csrf" value=csrf.clone()/>
                    <input type="hidden" name="project" value=p.id.0/>
                    <label>"GitHub 私有仓库（选填）"{repository_select(admin,p.repository.as_deref(),admin.github_binding(p.id).map(ticket_application::GithubRepository::id))}</label>
                    <button type="submit" name="action" value="set_repository">"保存仓库"</button>
                </form>
                {manual}
                <details>
                    <summary>"成员角色与完成通知"</summary>
                    <p>"允许兼任，不能审查本人提出的工单。指定新执行人会转交本项目全部执行中的工单。取消全部勾选可撤权。"</p>
                    <ul>{assignments}</ul>
                </details>
                <details>
                    <summary>"创建项目 Token"</summary>
                    <form method="post" autocomplete="off">
                        <input type="hidden" name="csrf" value=csrf.clone()/>
                        <input type="hidden" name="project" value=p.id.0/>
                        <label><input type="checkbox" name="tickets:read" value="yes"/>"查询此项目工单"</label>
                        <label><input type="checkbox" name="tickets:create" value="yes"/>"提交此项目工单"</label>
                        <button type="submit" name="action" value="issue_project">"创建项目 Token"</button>
                    </form>
                </details>
            </article>
        }
    }).collect_view();
    view! {
        <section id="projects">
            <h2>"项目与角色"</h2>
            <p>"填写私有仓库即为开发项目，审查通过后先关联 GitHub Issue。留空或清空即为普通项目，审查通过后直接指派执行人。"</p>
            <p>"设置对下次审查生效。还有工单等待关联 Issue 时，请先完成关联再更换仓库。"</p>
            <form method="post">
                <input type="hidden" name="csrf" value=csrf/>
                <label>"项目名称"<input name="name" required maxlength="80"/></label>
                <label>"GitHub 私有仓库（选填）"{repository_select(admin,None,None)}</label>
                <label>"受理队列"<select name="queue">{queues}</select></label>
                <button type="submit" name="action" value="create_project">"创建项目"</button>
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
