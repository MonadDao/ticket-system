use std::collections::BTreeMap;

use leptos::prelude::*;
use ticket_application::{
    Admin, BotId, DeepSeekKey, Error, MemberId, ModelChange, ModelName, OrgId, Platform, QueueId,
    Scope, TokenId,
};
use trillium::{Conn, Headers};

use crate::{
    Organizations,
    http::{self, Failure, Response, single},
    page::document,
    ui::{self, Variant},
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

fn settings(org: OrgId, admin: &Admin<'_>, persistent_models: bool) -> String {
    let has_models = admin.models().len() != 0;
    let github = admin.github_enabled();
    let content = view! {
        <main class=ui::CONTAINER>
            <header class="space-y-3 pt-6 pb-5 wrap-anywhere sm:pt-9 sm:pb-7">
                <a class="inline-flex items-center gap-2 text-sm font-medium text-primary hover:underline" href=format!("/o/{}",org.0)>
                    {ui::mark()}"返回工单管理"
                </a>
                <h1 class=ui::H1>{format!("{} 的集成设置", admin.organization_name())}</h1>
            </header>
            <div class="grid min-w-0 gap-5 pb-16 lg:grid-cols-[12rem_minmax(0,1fr)] lg:gap-9">
                <nav class="flex flex-wrap gap-1 self-start text-sm font-medium text-muted-foreground lg:sticky lg:top-5 lg:flex-col" aria-label="设置导航">
                    <a class=NAV_LINK href="#projects">"项目与角色"</a>
                    <a class=NAV_LINK href="#bots">"机器人部署"</a>
                    {has_models.then(|| view! { <a class=NAV_LINK href="#models">"模型"</a> })}
                    {github.then(|| view! { <a class=NAV_LINK href="#github">"GitHub"</a> })}
                    <a class=NAV_LINK href="#tokens">"API 与 Token"</a>
                </nav>
                <div class="min-w-0 space-y-6 wrap-anywhere">
                    {crate::projects::settings(admin)}
                    <section id="bots" class=ui::SECTION>
                        {crate::deployments::settings(admin)}
                        {group_routes(admin)}
                    </section>
                    {has_models.then(|| model_settings(admin, persistent_models))}
                    {github.then(|| crate::github::settings(org, admin))}
                    {token_settings(org, admin)}
                </div>
            </div>
        </main>
    };
    document("组织集成设置", content)
}

const NAV_LINK: &str = "rounded-md px-3 py-2.5 hover:bg-accent hover:text-accent-foreground focus-visible:bg-accent focus-visible:text-accent-foreground";

pub(super) fn queue_field(admin: &Admin<'_>, label: &'static str) -> impl IntoView + use<> {
    let queues = admin
        .queues()
        .map(|q| view! { <option value=q.0>{q.0}</option> })
        .collect_view();
    ui::field(label, ui::select("queue", queues))
}

fn group_routes(admin: &Admin<'_>) -> impl IntoView + use<> {
    let csrf = admin.csrf().to_owned();
    let bots = admin.bots().map(|bot| {
        let (action, label) = if bot.enabled { ("disable_bot", "停用群") } else { ("enable_bot", "启用群") };
        let members = admin.members().filter(|m| m.bot == bot.id).map(|m| {
            let (change, caption) = if m.active { ("disable_member", "停用成员") } else { ("enable_member", "恢复成员") };
            view! {
                <li>
                    <form class="flex flex-wrap items-center justify-between gap-2 py-2" method="post">
                        <span class="min-w-0">{m.sender.clone()}</span>
                        <input type="hidden" name="csrf" value=csrf.clone()/>
                        <input type="hidden" name="queue" value=bot.queue.0/>
                        <input type="hidden" name="id" value=m.id.0/>
                        {ui::labelled_action(change, caption, Variant::Ghost, format!("{caption} {}", m.sender))}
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
            <li class="space-y-2 py-4 first:pt-0 last:pb-0">
                <form class="flex flex-wrap items-center justify-between gap-3" method="post">
                    <span class="min-w-0 font-medium">{format!("#{} · {} · {} · {} · 队列 {}", bot.id.0, crate::deployments::platform_label(bot.platform), bot.app, bot.chat, bot.queue.0)}</span>
                    <input type="hidden" name="csrf" value=csrf.clone()/>
                    <input type="hidden" name="queue" value=bot.queue.0/>
                    <input type="hidden" name="id" value=bot.id.0/>
                    {ui::labelled_action(action, label, Variant::Outline, format!("{label} {}", bot.chat))}
                </form>
                <details class="space-y-3">
                    <summary class=ui::SUMMARY>"聊天成员"</summary>
                    <ul class="divide-y divide-border text-sm empty:hidden">{members}</ul>
                    <form class=ui::FORM method="post">
                        <input type="hidden" name="csrf" value=csrf.clone()/>
                        <input type="hidden" name="queue" value=bot.queue.0/>
                        <input type="hidden" name="id" value=bot.id.0/>
                        {ui::field(identity, view! { <input class=ui::INPUT name="sender" maxlength="256" required/> })}
                        {ui::action("add_member", "添加普通成员", Variant::Primary)}
                    </form>
                </details>
            </li>
        }
    }).collect_view();
    view! {
        <div class="space-y-4 border-t border-border pt-5">
            <h3 class=ui::H3>"群与聊天成员"</h3>
            {bots.is_empty().then(|| view! { <p class=ui::HELP>"绑定群后，可在这里添加聊天成员。"</p> })}
            <ul class="divide-y divide-border empty:hidden">{bots}</ul>
            {admin.deployments().next().is_none().then(|| external_route(admin))}
        </div>
    }
}

fn external_route(admin: &Admin<'_>) -> impl IntoView + use<> {
    let platforms = view! {
        <option value="wecom">"企业微信"</option>
        <option value="feishu">"飞书"</option>
        <option value="dingtalk">"钉钉"</option>
    };
    view! {
        <details class="space-y-3">
            <summary class=ui::SUMMARY>"为外部接入的应用添加群绑定"</summary>
            <p class=ui::HELP>"只创建群绑定，不会自动部署应用。这里只填写应用标识和群 ID，请勿填写密钥或 Webhook 地址。"</p>
            <p class=ui::HELP>"企业微信填 Bot ID，飞书填 tenant_key/app_id，钉钉填 corp_id/robot_code。"</p>
            <form class="grid min-w-0 gap-3 sm:grid-cols-2" method="post">
                <input type="hidden" name="csrf" value=admin.csrf().to_owned()/>
                {ui::field("平台", ui::select("platform", platforms))}
                {ui::field("应用标识", view! { <input class=ui::INPUT required name="app" maxlength="256"/> })}
                {ui::field("群 ID", view! { <input class=ui::INPUT required name="chat" maxlength="256"/> })}
                {queue_field(admin, "受理队列")}
                <div class="sm:col-span-2">{ui::action("add_bot", "添加群绑定", Variant::Primary)}</div>
            </form>
        </details>
    }
}

fn token_settings(org: OrgId, admin: &Admin<'_>) -> impl IntoView + use<> {
    let csrf = admin.csrf().to_owned();
    let tokens = admin.tokens().map(|token| {
        let boundary = token.project.map_or_else(|| format!("队列 {}",token.queue.0),|p|format!("项目 P{}",p.0));
        let names = token.scopes.iter().map(|s| s.name()).collect::<Vec<_>>().join(", ");
        let active = token.active();
        let revoke = active.then(|| view! {
            <form method="post">
                <input type="hidden" name="csrf" value=csrf.clone()/>
                <input type="hidden" name="id" value=token.id.0/>
                {ui::labelled_action("revoke", "撤销", Variant::Danger, format!("撤销 Token #{}", token.id.0))}
            </form>
        });
        view! {
            <li class="flex flex-wrap items-center justify-between gap-2 py-3 text-sm">
                <div class="min-w-0 space-y-1">
                    <p class="flex flex-wrap items-center gap-2 font-medium">
                        {format!("#{} · {}", token.id.0, boundary)}
                        {if active { ui::badge("有效", ui::Tone::Success) } else { ui::badge("已失效", ui::Tone::Neutral) }}
                    </p>
                    <p class="font-mono text-xs leading-5 text-muted-foreground">{names}</p>
                </div>
                {revoke}
            </li>
        }
    }).collect_view();
    let scopes = Scope::ALL
        .into_iter()
        .map(|scope| ui::check(scope.name(), scope.name(), false))
        .collect_view();
    view! {
        <section id="tokens" class=ui::SECTION>
            <div class="flex flex-wrap items-center justify-between gap-2">
                <h2 class=ui::H2>"API 与管理 Token"</h2>
                {ui::link(crate::openapi::reference_path(org), "OpenAPI 接口文档", Variant::Outline)}
            </div>
            <p class=ui::HELP>"队列 Token 不授予项目工单权限。项目 Token 在对应项目下创建。"</p>
            <ul class="divide-y divide-border border-y border-border empty:hidden">{tokens}</ul>
            <form class="grid min-w-0 gap-5 justify-items-start" method="post" autocomplete="off">
                <input type="hidden" name="csrf" value=csrf/>
                <div class="w-full max-w-sm">{queue_field(admin, "授权队列")}</div>
                <fieldset class="w-full min-w-0">
                    <legend class="mb-2 text-sm font-medium">"选择所需权限"</legend>
                    <div class="grid gap-x-4 gap-y-3 sm:grid-cols-3">{scopes}</div>
                </fieldset>
                <p class=ui::HELP>"有效期 30 天。创建后只显示一次，请保存到密钥管理服务。"</p>
                {ui::action("issue", "创建 Token", Variant::Primary)}
            </form>
        </section>
    }
}

fn model_settings(admin: &Admin<'_>, persistent: bool) -> impl IntoView + use<> {
    let current = admin.issue_model();
    let credential = (persistent && admin.allows_deepseek()).then(|| view! {
        <div class="space-y-3 border-t border-border pt-4">
            <p class=ui::HELP>{if admin.deepseek_configured() { "DeepSeek 密钥已配置" } else { "DeepSeek 密钥未配置" }}</p>
            <form class=ui::FORM method="post" autocomplete="off">
                <input type="hidden" name="csrf" value=admin.csrf().to_owned()/>
                {ui::field("新的 DeepSeek 密钥", view! {
                    <input class=ui::INPUT name="api_key" type="password" required maxlength="4096" autocomplete="new-password"/>
                })}
                {ui::action("replace_deepseek_key", "保存密钥", Variant::Outline)}
            </form>
        </div>
    });
    let options = admin
        .models()
        .map(|model| {
            let name = model.as_str().to_owned();
            let value = name.clone();
            let selected = current == Some(model);
            view! { <option value=value selected=selected>{name}</option> }
        })
        .collect_view();
    view! {
        <section id="models" class=ui::SECTION>
            <h2 class=ui::H2>"模型"</h2>
            <form class=ui::FORM method="post">
                <input type="hidden" name="csrf" value=admin.csrf().to_owned()/>
                {ui::field("GitHub Issue 查重模型", ui::select("model", view! {
                    <option value="" selected=current.is_none()>"使用部署默认模型"</option>
                    {options}
                }))}
                {ui::action("set_issue_model", "保存模型", Variant::Primary)}
            </form>
            {credential}
        </section>
    }
}

pub(crate) async fn show(conn: Conn) -> Conn {
    let result = (|| {
        let org = OrgId(http::number(&conn, "org")?);
        let state = http::state::<Organizations>(&conn)?;
        let page = state.with_org(org, |tenant| {
            Ok(settings(
                org,
                &tenant.admin(session_cookie(conn.request_headers())?)?,
                state.persistent_models(),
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
        "start_deployment" | "stop_deployment" | "start_wecom_group_discovery" | "bind_group" => {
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
    let path = format!("/o/{id}/settings/integrations");
    if let Some(change) = model_change(&mut fields)? {
        let csrf = take(&mut fields, "csrf")?;
        complete(&fields)?;
        state
            .change_model(OrgId(id), session_cookie(headers)?, &csrf, change)
            .await?;
        return Ok(Response::redirect(format!("{path}#models")));
    }
    let section = match fields.get("action").map(String::as_str) {
        Some(
            "create_project" | "rename_project" | "set_repository" | "set_roles" | "verify_issue",
        ) => "#projects",
        Some(
            "start_deployment"
            | "stop_deployment"
            | "start_wecom_group_discovery"
            | "bind_group"
            | "add_bot"
            | "enable_bot"
            | "disable_bot"
            | "add_member"
            | "enable_member"
            | "disable_member",
        ) => "#bots",
        Some("revoke") => "#tokens",
        _ => "",
    };
    let receipt = state.with_org(OrgId(id), |org| {
        apply(&mut org.admin(session_cookie(headers)?)?, fields)
    })?;
    match receipt {
        Some(value) => {
            let page = view! {
                <main class="mx-auto max-w-xl px-4 py-12 sm:py-24">
                    <div class=ui::SECTION>
                        <h1 class=ui::H1>"请立即保存管理 Token"</h1>
                        <p class=ui::HELP>"离开后无法再次查看。请勿将它发到聊天群。"</p>
                        <p class="rounded-md border border-border bg-muted p-4 font-mono text-sm leading-6 break-all select-all">
                            <code>{value}</code>
                        </p>
                        <nav class="flex flex-wrap gap-2" aria-label="Token 操作">
                            {ui::link(format!("{path}#tokens"), "返回 Token 管理", Variant::Primary)}
                            {ui::link(crate::openapi::reference_path(OrgId(id)), "OpenAPI 接口文档", Variant::Outline)}
                        </nav>
                    </div>
                </main>
            };
            Ok(Response::html(document("保存管理 Token", page)))
        }
        None => Ok(Response::redirect(format!("{path}{section}"))),
    }
}

fn model_change(fields: &mut Fields) -> Result<Option<ModelChange>, Error> {
    let change = match fields.get("action").map(String::as_str) {
        Some("set_issue_model") => {
            let model = take(fields, "model")?;
            let model = (!model.is_empty())
                .then(|| ModelName::try_from(model.as_str()))
                .transpose()?;
            ModelChange::Select(model)
        }
        Some("replace_deepseek_key") => {
            ModelChange::ReplaceDeepSeekKey(DeepSeekKey::try_from(take(fields, "api_key")?)?)
        }
        _ => return Ok(None),
    };
    let _action = take(fields, "action")?;
    Ok(Some(change))
}
