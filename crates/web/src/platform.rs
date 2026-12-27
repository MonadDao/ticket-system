use leptos::prelude::*;
use ticket_application::OrgId;

use crate::{
    layouts,
    page::document,
    ui::{self, Variant},
};

/// Render the local platform administrator sign-in form.
#[must_use]
pub fn platform_login(message: Option<&str>) -> String {
    let form = view! {
        <form class="grid min-w-0 gap-4" method="post" action="/platform/login">
            {message.map(|message| ui::alert(message.to_owned()))}
            {ui::field("用户名", view! {
                <input class=ui::INPUT name="username" autocomplete="username" maxlength="64" required/>
            })}
            {ui::field("密码", view! {
                <input class=ui::INPUT type="password" name="password" autocomplete="current-password" required/>
            })}
            {ui::submit("登录", Variant::Primary)}
        </form>
    };
    document("平台管理登录", layouts::access("平台管理登录", form))
}

/// Render the organization directory for the authenticated platform administrator.
#[must_use]
pub fn platform_directory(
    username: String,
    csrf: String,
    organizations: Vec<(OrgId, String)>,
) -> String {
    let count = organizations.len();
    let rows = organizations
        .into_iter()
        .map(|(id, name)| {
            view! {
                <tr>
                    <td><span class="whitespace-normal text-muted-foreground tabular-nums wrap-anywhere">{id.0}</span></td>
                    <td><span class="font-medium whitespace-normal wrap-anywhere">{name}</span></td>
                </tr>
            }
        })
        .collect_view();
    document(
        "平台管理",
        view! {
            <main class=layouts::CONTENT>
                <header class="flex flex-wrap items-center justify-between gap-4">
                    <div class="flex items-center gap-3">
                        {ui::mark()} <h1 class=ui::H1>"平台管理"</h1>
                    </div>
                    <form class="flex min-w-0 items-center gap-3" method="post" action="/platform/logout">
                        <span class="min-w-0 text-sm text-muted-foreground wrap-anywhere">{username}</span>
                        <input type="hidden" name="csrf" value=csrf/>
                        {ui::submit("退出登录", Variant::Outline)}
                    </form>
                </header>
                <section class=ui::SECTION>
                    <div class="flex items-baseline gap-2">
                        <h2 id="directory" class=ui::H2>"组织目录"</h2>
                        <span class="text-sm text-muted-foreground tabular-nums">{format!("共 {count} 个组织")}</span>
                    </div>
                    <div class="overflow-x-auto">
                        <table class=ui::TABLE aria-labelledby="directory">
                            <thead><tr>
                                <th class="w-24 sm:w-40" scope="col">"组织编号"</th>
                                <th scope="col">"组织名称"</th>
                            </tr></thead>
                            <tbody>{rows}</tbody>
                        </table>
                    </div>
                    {(count == 0).then(|| view! { <p class=ui::HELP>"暂无已开通的组织。"</p> })}
                </section>
            </main>
        },
    )
}
