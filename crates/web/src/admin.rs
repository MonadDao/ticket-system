use std::collections::BTreeMap;

use leptos::prelude::*;
use ticket_application::{Admin, BotId, Error, MemberId, OrgId, Platform, QueueId, Scope, TokenId};
use trillium::{Conn, Headers};

use crate::{
    Organizations,
    http::{self, Failure, Response, single},
    page::document,
};

/// Read one browser session from the secure host cookie.
///
/// # Errors
/// Rejects missing or ambiguous cookie headers.
pub fn session_cookie(headers: &Headers) -> Result<&str, Error> {
    let mut sessions = single(headers, "cookie")
        .ok_or(Error::Unauthorized)?
        .split(';')
        .filter_map(|s| s.trim().strip_prefix("__Host-ticket="));
    let value = sessions.next().ok_or(Error::Unauthorized)?;
    if sessions.next().is_some() {
        return Err(Error::Unauthorized);
    }
    Ok(value)
}

fn settings(org: OrgId, admin: &Admin<'_>) -> String {
    let csrf = admin.csrf().to_owned();
    let queues = || {
        admin
            .queues()
            .map(|q| view! { <option value=q.0>{q.0}</option> })
            .collect_view()
    };
    let bots = admin.bots().map(|bot| {
        let (action, label) = if bot.enabled { ("disable_bot", "停用群") } else { ("enable_bot", "启用群") };
        let members = admin.members().filter(|m| m.bot == bot.id).map(|m| {
            let (change, caption) = if m.active { ("disable_member", "停用成员") } else { ("enable_member", "恢复成员") };
            view! {
                <li>
                    <form method="post">
                        {m.sender.clone()}
                        <input type="hidden" name="csrf" value=csrf.clone()/>
                        <input type="hidden" name="queue" value=bot.queue.0/>
                        <input type="hidden" name="id" value=m.id.0/>
                        <button type="submit" name="action" value=change>{caption}</button>
                    </form>
                </li>
            }
        }).collect_view();
        let identity = match bot.platform {
            Platform::WeCom => "企业微信 userid",
            Platform::Feishu => "飞书 open_id",
            Platform::DingTalk => "钉钉 senderStaffId",
        };
        view! {
            <li>
                <span>{format!("#{} · {} · {} · {} · 队列 {}", bot.id.0, crate::deployments::platform_label(bot.platform), bot.app, bot.chat, bot.queue.0)}</span>
                <form method="post">
                    <input type="hidden" name="csrf" value=csrf.clone()/>
                    <input type="hidden" name="queue" value=bot.queue.0/>
                    <input type="hidden" name="id" value=bot.id.0/>
                    <button type="submit" name="action" value=action>{label}</button>
                </form>
                <details>
                    <summary>"聊天成员"</summary>
                    <ul>{members}</ul>
                    <form method="post">
                        <input type="hidden" name="csrf" value=csrf.clone()/>
                        <input type="hidden" name="queue" value=bot.queue.0/>
                        <input type="hidden" name="id" value=bot.id.0/>
                        <label>{identity}<input name="sender" maxlength="256" required/></label>
                        <button type="submit" name="action" value="add_member">"添加普通成员"</button>
                    </form>
                </details>
            </li>
        }
    }).collect_view();
    let tokens = admin.tokens().map(|token| {
        let boundary = token.project.map_or_else(|| format!("队列 {}",token.queue.0),|p|format!("项目 P{}",p.0));
        let names = token.scopes.iter().map(|s| s.name()).collect::<Vec<_>>().join(", ");
        let revoke = token.active().then(|| view! {
            <form method="post">
                <input type="hidden" name="csrf" value=csrf.clone()/>
                <input type="hidden" name="id" value=token.id.0/>
                <button type="submit" name="action" value="revoke">"撤销"</button>
            </form>
        });
        view! {
            <li>
                {format!("#{} · {} · {} · {}", token.id.0, boundary, names, if token.active() { "有效" } else { "已失效" })}
                {revoke}
            </li>
        }
    }).collect_view();
    let scopes = Scope::ALL
        .into_iter()
        .map(|scope| {
            view! {
                <label><input type="checkbox" name=scope.name() value="yes"/>{scope.name()}</label>
            }
        })
        .collect_view();
    let content = view! {
        <main class="settings">
            <a href=format!("/o/{}",org.0)>"← 返回工单管理"</a>
            <h1>{format!("组织 {} 的集成设置", org.0)}</h1>
            <nav aria-label="设置导航"><a href="#projects">"项目与角色"</a><a href="#bots">"机器人部署"</a>{admin.github_enabled().then(||view!{<a href="#github">"GitHub"</a>})}<a href="#tokens">"管理 Token"</a></nav>
            {admin.github_enabled().then(||crate::github::settings(org, admin))}
            {crate::projects::settings(admin)}
            <section id="bots">
                {crate::deployments::settings(admin)}
                <h3 class="routes-title">"群与聊天成员"</h3>
                <ul>{bots}</ul>
                {admin.deployments().next().is_none().then(|| view! {
                <details><summary>"为外部接入的应用添加群绑定"</summary>
                <p>"只创建群绑定，不会自动部署应用。这里只填写应用标识和群 ID，请勿填写密钥或 Webhook 地址。"</p>
                <p>"企业微信填 Bot ID，飞书填 tenant_key/app_id，钉钉填 corp_id/robot_code。"</p>
                <form method="post">
                    <input type="hidden" name="csrf" value=csrf.clone()/>
                    <label>"平台"<select name="platform">
                        <option value="wecom">"企业微信"</option>
                        <option value="feishu">"飞书"</option>
                        <option value="dingtalk">"钉钉"</option>
                    </select></label>
                    <label>"应用标识"<input required name="app" maxlength="256"/></label>
                    <label>"群 ID"<input required name="chat" maxlength="256"/></label>
                    <label>"受理队列"<select name="queue">{queues()}</select></label>
                    <button type="submit" name="action" value="add_bot">"添加群绑定"</button>
                </form></details>
                })}
            </section>
            <section id="tokens">
                <h2>"管理 Token"</h2>
                <p>"队列 Token 不授予项目工单权限。项目 Token 在对应项目下创建。"</p>
                <ul>{tokens}</ul>
                <form method="post" autocomplete="off">
                    <input type="hidden" name="csrf" value=csrf/>
                    <label>"授权队列"<select name="queue">{queues()}</select></label>
                    <fieldset><legend>"选择所需权限"</legend>{scopes}</fieldset>
                    <p>"有效期 30 天。创建后只显示一次，请保存到密钥管理服务。"</p>
                    <button type="submit" name="action" value="issue">"创建 Token"</button>
                </form>
            </section>
        </main>
    };
    document("组织集成设置", content)
}

pub(crate) async fn show(conn: Conn) -> Conn {
    let result = (|| {
        let org = OrgId(http::number(&conn, "org")?);
        let state = http::state::<Organizations>(&conn)?;
        let page = state.with_org(org, |tenant| {
            Ok(settings(
                org,
                &tenant.admin(session_cookie(conn.request_headers())?)?,
            ))
        })?;
        Ok(Response::html(page))
    })();
    Response::send(conn, result)
}

pub(crate) type Fields = BTreeMap<String, String>;

pub(crate) fn take(fields: &mut Fields, name: &str) -> Result<String, Error> {
    fields.remove(name).ok_or(Error::Invalid)
}

pub(crate) fn number(fields: &mut Fields, name: &str) -> Result<u64, Error> {
    take(fields, name)?.parse().map_err(|_| Error::Invalid)
}

pub(crate) fn complete(fields: &Fields) -> Result<(), Error> {
    if fields.is_empty() {
        Ok(())
    } else {
        Err(Error::Invalid)
    }
}

fn apply(admin: &mut Admin<'_>, mut fields: Fields) -> Result<Option<String>, Error> {
    if take(&mut fields, "csrf")? != admin.csrf() {
        return Err(Error::Forbidden);
    }
    let action = take(&mut fields, "action")?;
    match action.as_str() {
        "create_project" | "rename_project" | "set_repository" | "set_roles" | "issue_project"
        | "verify_issue" => {
            return crate::projects::change(admin, &action, fields);
        }
        "start_deployment" | "stop_deployment" | "bind_group" => {
            crate::deployments::change(admin, &action, fields)?
        }
        "add_bot" => {
            let platform = Platform::try_from(take(&mut fields, "platform")?.as_str())?;
            let app = take(&mut fields, "app")?;
            let chat = take(&mut fields, "chat")?;
            let queue = QueueId(number(&mut fields, "queue")?);
            complete(&fields)?;
            admin.access(queue)?.add_bot(platform, &app, &chat)?;
        }
        "enable_bot" | "disable_bot" => {
            let id = BotId(number(&mut fields, "id")?);
            let queue = QueueId(number(&mut fields, "queue")?);
            complete(&fields)?;
            admin.access(queue)?.set_bot(id, action == "enable_bot")?;
        }
        "add_member" => {
            let id = BotId(number(&mut fields, "id")?);
            let queue = QueueId(number(&mut fields, "queue")?);
            let sender = take(&mut fields, "sender")?;
            complete(&fields)?;
            admin.access(queue)?.add_member(id, &sender)?;
        }
        "enable_member" | "disable_member" => {
            let id = MemberId(number(&mut fields, "id")?);
            let queue = QueueId(number(&mut fields, "queue")?);
            complete(&fields)?;
            admin
                .access(queue)?
                .set_member(id, action == "enable_member")?;
        }
        "issue" => {
            let queue = QueueId(number(&mut fields, "queue")?);
            let mut scopes = Vec::new();
            for scope in Scope::ALL {
                if let Some(value) = fields.remove(scope.name()) {
                    if value != "yes" {
                        return Err(Error::Invalid);
                    }
                    scopes.push(scope);
                }
            }
            complete(&fields)?;
            return Ok(Some(admin.issue(queue, &scopes)?.expose()));
        }
        "revoke" => {
            let id = TokenId(number(&mut fields, "id")?);
            complete(&fields)?;
            admin.revoke(id)?;
        }
        _ => return Err(Error::Invalid),
    }
    Ok(None)
}

pub(crate) async fn change(mut conn: Conn) -> Conn {
    let result = change_settings(&mut conn).await;
    Response::send(conn, result)
}

async fn change_settings(conn: &mut Conn) -> Result<Response, Failure> {
    let id = http::number(conn, "org")?;
    let pairs = http::form::<Vec<(String, String)>>(conn, http::WORKSPACE_BODY_LIMIT).await;
    let state = http::state::<Organizations>(conn)?;
    let headers = conn.request_headers();
    if single(headers, "origin") != Some(state.origin()) {
        return Err(Error::Forbidden.into());
    }
    let mut fields = Fields::new();
    for (key, value) in pairs.map_err(|_| Error::Invalid)? {
        if fields.insert(key, value).is_some() {
            return Err(Error::Invalid.into());
        }
    }
    let project_action = matches!(
        fields.get("action").map(String::as_str),
        Some("create_project" | "rename_project" | "set_repository" | "set_roles" | "verify_issue")
    );
    let bot_action = matches!(
        fields.get("action").map(String::as_str),
        Some(
            "start_deployment"
                | "stop_deployment"
                | "bind_group"
                | "add_bot"
                | "enable_bot"
                | "disable_bot"
                | "add_member"
                | "enable_member"
                | "disable_member"
        )
    );
    let secret = state.with_org(OrgId(id), |org| {
        apply(&mut org.admin(session_cookie(headers)?)?, fields)
    })?;
    let path = format!("/o/{id}/settings/integrations");
    if let Some(value) = secret {
        let page = view! {
            <main class="settings">
                <h1>"请立即保存管理 Token"</h1>
                <p>"离开后无法再次查看。请勿将它发到聊天群。"</p>
                <code>{value}</code>
                <a href=path>"返回集成设置"</a>
            </main>
        };
        return Ok(Response::html(document("保存管理 Token", page)));
    }
    if bot_action {
        return Ok(Response::redirect(format!("{path}#bots")));
    }
    if project_action {
        return Ok(Response::redirect(format!("{path}#projects")));
    }
    Ok(Response::redirect(path))
}
