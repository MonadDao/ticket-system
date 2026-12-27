use leptos::prelude::*;
use ticket_application::{Admin, Deployment, DeploymentId, Error, LinkState, Platform, QueueId};

use crate::{
    admin::{Fields, complete, number, queue_field, take},
    ui::{self, Tone, Variant},
};

pub(crate) fn platform_label(platform: Platform) -> &'static str {
    match platform {
        Platform::WeCom => "企业微信",
        Platform::Feishu => "飞书",
        Platform::DingTalk => "钉钉",
    }
}

fn diagnostics(app: &Deployment) -> impl IntoView + use<> {
    let stats = app.wecom_traffic();
    view! {
        <details class="space-y-3">
            <summary class=ui::SUMMARY>"企业微信连接诊断"</summary>
            <dl class="grid grid-cols-[minmax(0,1fr)_auto] gap-x-5 gap-y-2 rounded-md bg-muted px-4 py-3 text-sm tabular-nums sm:grid-cols-[1fr_auto_1fr_auto] sm:gap-x-8 [&>dt]:text-muted-foreground [&>dd]:font-medium">
                <dt>"已确认心跳"</dt><dd data-wecom-heartbeats>{stats.heartbeats}</dd>
                <dt>"用户消息回调"</dt><dd data-wecom-messages>{stats.messages}</dd>
                <dt>"其他企微事件"</dt><dd data-wecom-events>{stats.events}</dd>
                <dt>"未识别帧"</dt><dd data-wecom-ignored>{stats.ignored}</dd>
            </dl>
        </details>
    }
}

fn discovery(app: &Deployment, csrf: &str) -> impl IntoView + use<> {
    let candidates = app
        .wecom_group_candidates()
        .map(|(chat, sender)| {
            view! {
                <li class="py-2 text-sm">"群 ID " <code data-wecom-chat>{chat.to_owned()}</code>
                    " · 发送者 " <code data-wecom-sender>{sender.to_owned()}</code>
                </li>
            }
        })
        .collect_view();
    let waiting = candidates.is_empty() && app.wecom_discovery_has_activity();
    view! {
        <details class="space-y-3" open=app.wecom_discovery_active()>
            <summary class=ui::SUMMARY>"识别待绑定的群和成员"</summary>
            {app.wecom_discovery_active().then(|| view! {
                <p class=ui::HELP data-wecom-discovery-active>"群里正常 @机器人 建单即可。核对候选后绑定群，再添加成员。"</p>
            })}
            {(!candidates.is_empty()).then(|| view! { <ul class="divide-y divide-border">{candidates}</ul> })}
            {waiting.then(|| view! {
                <p class=ui::HELP>"应用已收到消息回调，正在等待待绑定成员的群建单消息。"</p>
            })}
            <form method="post">
                <input type="hidden" name="csrf" value=csrf.to_owned()/>
                <input type="hidden" name="deployment" value=app.id().0/>
                {ui::action("start_wecom_group_discovery", "开启一小时群识别", Variant::Outline)}
            </form>
        </details>
    }
}

pub(crate) fn settings(admin: &Admin<'_>) -> impl IntoView + use<> {
    let show = |platform| {
        admin.deployments().next().is_none()
            || admin.deployments().any(|app| app.platform() == platform)
    };
    let apps = admin.deployments().map(|app| {
        let state = app.state();
        let (label, tone) = match state {
            LinkState::Stopped => ("未部署", Tone::Neutral),
            LinkState::Queued => ("等待连接", Tone::Neutral),
            LinkState::Connecting => ("连接中", Tone::Neutral),
            LinkState::Online => ("已连接", Tone::Success),
            LinkState::Retrying => ("连接异常，自动重试中", Tone::Warning),
            LinkState::Stale => ("状态已过期，请检查服务", Tone::Warning),
        };
        let (action, caption, button) = if app.run().is_some() {
            ("stop_deployment", "停止部署", Variant::Outline)
        } else {
            ("start_deployment", "部署机器人", Variant::Primary)
        };
        let count = admin.bots().filter(|bot| {
            bot.enabled && bot.platform == app.platform() && bot.app == app.app()
        }).count();
        let id = app.id().0;
        let csrf = admin.csrf().to_owned();
        let wecom = app.platform() == Platform::WeCom;
        let mut candidates = app.wecom_group_candidates();
        let suggested_chat = candidates.next().filter(|_| candidates.next().is_none());
        view! {
            <article class="min-w-0 space-y-4 border-t border-border pt-5">
                <div class="flex flex-wrap items-center justify-between gap-3">
                    <div class="min-w-0 space-y-1">
                        <div class="flex flex-wrap items-center gap-2">
                            <h3 class=ui::H3>{platform_label(app.platform())}</h3>
                            {ui::badge(label, tone)}
                        </div>
                        <p class=ui::HELP>{format!("{} · 已启用 {count} 个群", app.app())}</p>
                    </div>
                    <form method="post">
                        <input type="hidden" name="csrf" value=csrf.clone()/>
                        <input type="hidden" name="deployment" value=id/>
                        <input type="hidden" name="revision" value=app.revision()/>
                        {ui::action(action, caption, button)}
                    </form>
                </div>
                {wecom.then(|| diagnostics(app))}
                {(wecom && state == LinkState::Online).then(|| discovery(app, &csrf))}
                <form class=ui::FORM method="post">
                    <input type="hidden" name="csrf" value=csrf/>
                    <input type="hidden" name="deployment" value=id/>
                    {ui::field("群 ID", view! {
                        <input class=ui::INPUT required name="chat" maxlength="256" value=suggested_chat.map(|(chat, _)| chat.to_owned())/>
                    })}
                    {queue_field(admin, "受理队列")}
                    {ui::action("bind_group", "绑定群", Variant::Primary)}
                </form>
            </article>
        }
    }).collect_view();
    view! {
        <div class="flex flex-wrap items-center justify-between gap-2">
            <h2 class=ui::H2>"机器人部署"</h2>
            <form method="get" action="#bots">{ui::submit("刷新状态", Variant::Ghost)}</form>
        </div>
        <p class=ui::HELP>"按需部署本组织的应用。一个应用可绑定多个群，停止部署会同时断开这些群的连接。"</p>
        {admin.deployments().next().is_none().then(||view! {
            <p class="rounded-md bg-muted p-4 text-sm leading-6">"本组织还没有可部署的应用。请让服务管理员在启动服务时加载所选平台的凭据。"</p>
        })}
        {apps}
        <details id="bot-help" class="space-y-3">
            <summary class=ui::SUMMARY>"平台准备与授权"</summary>
            {show(Platform::WeCom).then(|| view! { <p class=ui::HELP>"企业微信 · 创建智能机器人，开启 API 长连接，只接收群内 @ 消息。"</p> })}
            {show(Platform::Feishu).then(|| view! { <p class=ui::HELP>"飞书 · 创建企业自建应用，启用机器人，使用长连接订阅 im.message.receive_v1，并开通收发消息权限。"</p> })}
            {show(Platform::DingTalk).then(|| view! { <p class=ui::HELP>"钉钉 · 创建企业内部机器人，开启 Stream 模式，开通群消息与单聊消息权限。"</p> })}
            <p class=ui::HELP>"将机器人加入目标群，绑定群和受理队列，再添加允许操作的聊天成员。密钥仅由服务端保存。"</p>
        </details>
    }
}

pub(crate) fn change(admin: &mut Admin<'_>, action: &str, mut fields: Fields) -> Result<(), Error> {
    let id = DeploymentId(number(&mut fields, "deployment")?);
    if action == "start_wecom_group_discovery" {
        complete(&fields)?;
        return admin.start_wecom_group_discovery(id);
    }
    if action == "bind_group" {
        let queue = QueueId(number(&mut fields, "queue")?);
        let chat = take(&mut fields, "chat")?;
        complete(&fields)?;
        let (platform, app) = admin
            .deployments()
            .find(|d| d.id() == id)
            .map(|d| (d.platform(), d.app().to_owned()))
            .ok_or(Error::NotFound)?;
        admin.access(queue)?.add_bot(platform, &app, &chat)?;
        return Ok(());
    }
    let revision = number(&mut fields, "revision")?;
    complete(&fields)?;
    let enabled = match action {
        "start_deployment" => true,
        "stop_deployment" => false,
        _ => return Err(Error::Invalid),
    };
    admin.set_deployment(id, revision, enabled)
}
