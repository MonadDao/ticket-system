use leptos::prelude::*;
use ticket_application::{Admin, DeploymentId, Error, LinkState, Platform, QueueId};

use crate::admin::{Fields, complete, number, take};

pub(crate) fn platform_label(platform: Platform) -> &'static str {
    match platform {
        Platform::WeCom => "企业微信",
        Platform::Feishu => "飞书",
        Platform::DingTalk => "钉钉",
    }
}

pub(crate) fn settings(admin: &Admin<'_>) -> impl IntoView + use<> {
    let show = |platform| {
        admin.deployments().next().is_none()
            || admin.deployments().any(|app| app.platform() == platform)
    };
    let apps = admin.deployments().map(|app| {
        let (label, class) = match app.state() {
            LinkState::Stopped => ("未部署", ""),
            LinkState::Queued => ("等待连接", ""),
            LinkState::Connecting => ("连接中", ""),
            LinkState::Online => ("已连接", "online"),
            LinkState::Retrying => ("连接异常，自动重试中", "delayed"),
            LinkState::Stale => ("状态已过期，请检查服务", "delayed"),
        };
        let (action, caption, button) = if app.run().is_some() {
            ("stop_deployment", "停止部署", "secondary")
        } else {
            ("start_deployment", "部署机器人", "")
        };
        let count = admin.bots().filter(|bot| {
            bot.enabled && bot.platform == app.platform() && bot.app == app.app()
        }).count();
        let queues = admin.queues().map(|q| view! { <option value=q.0>{q.0}</option> }).collect_view();
        let id = app.id().0;
        let csrf = admin.csrf().to_owned();
        view! {
            <article class="installation">
                <div class="deployment">
                    <div><h3>{platform_label(app.platform())}<span class=class>{label}</span></h3>
                    <p>{format!("{} · 已启用 {count} 个群", app.app())}</p></div>
                    <form method="post">
                        <input type="hidden" name="csrf" value=csrf.clone()/>
                        <input type="hidden" name="deployment" value=id/>
                        <input type="hidden" name="revision" value=app.revision()/>
                        <button type="submit" class=button name="action" value=action>{caption}</button>
                    </form>
                </div>
                <form method="post">
                    <input type="hidden" name="csrf" value=csrf/>
                    <input type="hidden" name="deployment" value=id/>
                    <label>"群 ID"<input required name="chat" maxlength="256"/></label>
                    <label>"受理队列"<select name="queue">{queues}</select></label>
                    <button type="submit" name="action" value="bind_group">"绑定群"</button>
                </form>
            </article>
        }
    }).collect_view();
    view! {
        <div class="deployment-heading">
            <h2>"机器人部署"</h2><form method="get" action="#bots"><button type="submit">"刷新状态"</button></form>
        </div>
        <p>"按需部署本组织的应用。一个应用可绑定多个群，停止部署会同时断开这些群的连接。"</p>
        {admin.deployments().next().is_none().then(||view! {
            <p class="unconfigured">"本组织还没有可部署的应用。请让服务管理员在启动服务时加载所选平台的凭据。"</p>
        })}
        {apps}
        <details id="bot-help">
            <summary>"平台准备与授权"</summary>
            {show(Platform::WeCom).then(|| view! { <p>"企业微信 · 创建智能机器人，开启 API 长连接，只接收群内 @ 消息。"</p> })}
            {show(Platform::Feishu).then(|| view! { <p>"飞书 · 创建企业自建应用，启用机器人，使用长连接订阅 im.message.receive_v1，并开通收发消息权限。"</p> })}
            {show(Platform::DingTalk).then(|| view! { <p>"钉钉 · 创建企业内部机器人，开启 Stream 模式，开通群消息与单聊消息权限。"</p> })}
            <p>"将机器人加入目标群，绑定群和受理队列，再添加允许操作的聊天成员。密钥仅由服务端保存。"</p>
        </details>
    }
}

pub(crate) fn change(admin: &mut Admin<'_>, action: &str, mut fields: Fields) -> Result<(), Error> {
    let id = DeploymentId(number(&mut fields, "deployment")?);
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
