use leptos::prelude::*;
use serde::Deserialize;
use ticket_application::{Error, OrgId};
use trillium::Conn;

use crate::{
    Organizations,
    http::{self, Response},
    layouts,
    page::document,
    ui::{self, Variant},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Handoff {
    code: String,
}

pub(crate) async fn show(conn: Conn) -> Conn {
    let result = http::number(&conn, "org").map(|org| {
        let form = view! {
            <form class="grid min-w-0 gap-4" method="post" action=format!("/o/{org}/sign-in") autocomplete="off">
                {ui::field("从本机私有交接文件读取的一次性会话码", view! {
                    <input class=ui::INPUT name="code" type="password" maxlength="43" required/>
                })}
                {ui::submit("进入组织后台", Variant::Primary)}
            </form>
        };
        let page = layouts::access(format!("组织 {org} · 试点登录"), form);
        Response::html(document("组织试点登录", page))
    });
    Response::send(conn, result)
}

pub(crate) async fn claim(mut conn: Conn) -> Conn {
    let result = async {
        let org = OrgId(http::number(&conn, "org")?);
        let input: Handoff = http::form(&mut conn, 1024).await?;
        let tenant = http::state::<Organizations>(&conn)?;
        if http::single(conn.request_headers(), "origin") != Some(tenant.origin()) {
            return Err(Error::Forbidden.into());
        }
        let session = tenant.with_org(org, |org| org.claim_admin_handoff(&input.code))?;
        conn.response_headers_mut().insert(
            "set-cookie",
            format!(
                "__Host-ticket={}; Path=/; Secure; HttpOnly; SameSite=Lax",
                session.expose()
            ),
        );
        Ok(Response::redirect(format!(
            "/o/{}/settings/integrations#tokens",
            org.0
        )))
    }
    .await;
    Response::send(conn, result)
}
