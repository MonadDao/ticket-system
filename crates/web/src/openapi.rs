use leptos::prelude::*;
use serde_json::{Map, Value, json};
use ticket_application::{OrgId, Platform};
use trillium::{Conn, Status};

use crate::{
    Organizations,
    admin::session_cookie,
    api::{Contract, Operation},
    http::{Failure, Response, WORKSPACE_BODY_LIMIT, number, state},
    layouts,
    page::document,
    ui::{self, Variant},
};

pub(crate) fn reference_path(org: OrgId) -> String {
    format!("/o/{}/settings/integrations/api", org.0)
}

fn authorized_org(conn: &Conn) -> Result<(OrgId, &str), Failure> {
    let org = OrgId(number(conn, "org")?);
    let state = state::<Organizations>(conn)?;
    let cookie = session_cookie(conn.request_headers())?;
    state.with_org(org, |tenant| tenant.admin(cookie).map(|_| ()))?;
    Ok((org, state.origin()))
}

pub(crate) async fn reference(conn: Conn) -> Conn {
    let result = authorized_org(&conn).map(|(org, origin)| {
        let operations = Operation::ALL.into_iter().map(|operation| {
            let contract = operation.contract();
            let method = contract.method.as_str();
            let path = contract.path().replace("{org}", &org.0.to_string());
            view! {
                <tr>
                    <td>
                        <code class="text-xs">
                            <span class="inline-block w-11 font-semibold text-primary">{method}</span> " "
                            <span class="whitespace-normal wrap-anywhere">{path}</span>
                        </code>
                    </td>
                    <td>{contract.summary}</td>
                    <td><code class="rounded-md bg-muted px-2 py-1 text-xs">{contract.scope.name()}</code></td>
                </tr>
            }
        }).collect_view();
        let page = view! {
            <main class=layouts::CONTENT>
                {ui::link(format!("/o/{}/settings/integrations#tokens", org.0), "← 管理 Token", Variant::Ghost)}
                <header class="flex flex-wrap items-center justify-between gap-3">
                    <h1 class=ui::H1>"组织管理 API"</h1>
                    <nav aria-label="OpenAPI 文件">
                        <a class=ui::BUTTON data-variant=Variant::Outline.name() href=format!("{}/openapi.json", reference_path(org)) download="ticket-management-openapi.json">
                            "下载 OpenAPI JSON"
                        </a>
                    </nav>
                </header>
                <section class=ui::SECTION aria-label="调用说明">
                    <dl class="grid min-w-0 gap-x-5 gap-y-2 text-sm sm:grid-cols-[auto_minmax(0,1fr)]">
                        <dt class="text-muted-foreground">"服务地址"</dt>
                        <dd class="wrap-anywhere"><code>{origin.to_owned()}</code></dd>
                        <dt class="text-muted-foreground">"请求头"</dt>
                        <dd class="wrap-anywhere"><code>"Authorization: Bearer <token>"</code></dd>
                    </dl>
                    <p class=ui::HELP>"JSON 写入上限 8 KiB。建单可用 " <code>"Idempotency-Key"</code> " 防止重试时重复创建。"</p>
                    <div class="overflow-x-auto rounded-lg border border-border focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-primary"
                        role="region" aria-label="接口与权限" tabindex="0">
                        <div class="min-w-[38rem]">
                            <table class=ui::TABLE aria-label="组织管理接口">
                                <thead><tr>
                                    <th scope="col">"接口"</th>
                                    <th scope="col">"操作"</th>
                                    <th scope="col">"所需权限"</th>
                                </tr></thead>
                                <tbody>{operations}</tbody>
                            </table>
                        </div>
                    </div>
                </section>
            </main>
        };
        Response::html(document("组织管理 API", page))
    });
    Response::send(conn, result)
}

pub(crate) async fn specification(conn: Conn) -> Conn {
    let result = authorized_org(&conn)
        .map(|(org, origin)| Response::json(Status::Ok, specification_json(org, origin)));
    Response::send(conn, result)
}

fn specification_json(org: OrgId, origin: &str) -> Value {
    let mut paths = Map::new();
    for operation in Operation::ALL {
        let contract = operation.contract();
        let path = paths.entry(contract.path()).or_insert_with(|| json!({}));
        path[contract.method.as_str().to_ascii_lowercase()] =
            operation_json(operation, &contract, org);
    }
    json!({
        "openapi": "3.1.1",
        "info": {
            "title": "工单系统组织管理 API",
            "version": "v1",
            "description": format!("Token 限定在签发组织及所选队列或项目。项目 Token 只支持建单和查询。JSON 请求体最大 {WORKSPACE_BODY_LIMIT} 字节。")
        },
        "servers": [{"url": origin}],
        "security": [{"ManagementToken": []}],
        "paths": paths,
        "components": {
            "securitySchemes": {"ManagementToken": {"type": "http", "scheme": "bearer"}},
            "schemas": schemas()
        }
    })
}

fn operation_json(operation: Operation, contract: &Contract, org: OrgId) -> Value {
    let mut parameters = vec![path_parameter("org", org.0, "组织编号")];
    if contract.path.contains("{id}") {
        parameters.push(path_parameter("id", 1, "该组织内的资源编号"));
    }
    if matches!(operation, Operation::CreateTicket) {
        parameters.push(json!({
            "name": "Idempotency-Key",
            "in": "header",
            "description": "同一 Token 和请求键仅创建一次。相同键提交不同标题返回 409。",
            "schema": {"type": "string", "pattern": "^[A-Za-z0-9._-]{1,128}$"}
        }));
    }
    let mut responses = json!({
        "400": {"description": "路径中的编号无效"},
        "401": error_response("Token 缺失、无效、过期或已撤销"),
        "403": error_response("Token 权限不足"),
        "503": error_response("服务暂不可用")
    });
    if matches!(
        operation,
        Operation::AddBot
            | Operation::SetBot
            | Operation::AddMember
            | Operation::SetMember
            | Operation::CreateTicket
            | Operation::GetTicket
            | Operation::CloseTicket
    ) {
        responses["404"] = error_response("资源不存在或在授权范围外");
    }
    if matches!(
        operation,
        Operation::AddBot | Operation::AddMember | Operation::CreateTicket | Operation::CloseTicket
    ) {
        responses["409"] = error_response("资源或请求状态冲突");
    }
    let mut success = json!({"description": match contract.success {
        Status::Created => "返回资源编号",
        Status::NoContent => "操作完成",
        _ => "返回查询结果",
    }});
    if let Some(schema) = contract.output {
        success["content"] = content(schema);
    }
    responses[u16::from(contract.success).to_string()] = success;
    let mut result = json!({
        "operationId": contract.id,
        "summary": contract.summary,
        "description": format!("所需 Token 权限：{}", contract.scope.name()),
        "x-required-scope": contract.scope.name(),
        "parameters": parameters,
        "responses": responses
    });
    if let Some(schema) = contract.input {
        result["requestBody"] = json!({"required": true, "content": content(schema)});
        result["responses"]["422"] = error_response("JSON 请求无效或超过大小限制");
    }
    result
}

fn path_parameter(name: &str, example: u64, description: &str) -> Value {
    json!({
        "name": name, "in": "path", "required": true, "description": description,
        "schema": {"type": "integer", "minimum": 0}, "example": example
    })
}

fn schema_ref(schema: &str) -> Value {
    json!({"$ref": format!("#/components/schemas/{schema}")})
}

fn content(schema: &str) -> Value {
    json!({"application/json": {"schema": schema_ref(schema)}})
}

fn error_response(description: &str) -> Value {
    json!({"description": description, "content": content("Error")})
}

fn object(properties: Value) -> Value {
    let required: Vec<&str> = properties
        .as_object()
        .into_iter()
        .flatten()
        .map(|(key, _)| key.as_str())
        .collect();
    json!({"type": "object", "required": required, "additionalProperties": false, "properties": properties})
}

fn schemas() -> Value {
    let id = json!({"type": "integer", "minimum": 1});
    let optional_id = json!({"type": ["integer", "null"], "minimum": 1});
    let version = json!({"type": "integer", "format": "int64", "minimum": 1});
    let platform = json!({"type": "string", "enum": [Platform::WeCom.name(), Platform::Feishu.name(), Platform::DingTalk.name()]});
    let identifier = json!({"type": "string", "minLength": 1, "maxLength": 256, "description": "限 256 个 UTF-8 字节，无空白、控制字符或 ? # : & < >。"});
    let title = json!({"type": "string", "minLength": 1, "maxLength": 160, "description": "去除首尾空白后的单行标题。"});
    let enabled = json!({"type": "boolean"});
    json!({
        "NewBot": object(json!({"platform": platform, "app": identifier, "chat": identifier})),
        "Bot": object(json!({"id": id, "platform": platform, "app": identifier, "chat": identifier, "enabled": enabled})),
        "Bots": {"type": "array", "items": schema_ref("Bot")},
        "NewMember": object(json!({"bot_id": id, "sender": identifier})),
        "Member": object(json!({"id": id, "bot_id": id, "sender": identifier, "enabled": enabled})),
        "Members": {"type": "array", "items": schema_ref("Member")},
        "Enabled": object(json!({"enabled": enabled})),
        "NewTicket": object(json!({"title": title})),
        "Ticket": object(json!({
            "id": id, "title": title, "version": version,
            "status": {"type": "string", "enum": ["open", "pending_review", "rejected", "awaiting_issue", "in_progress", "closed"]},
            "project_id": optional_id, "issue_number": optional_id
        })),
        "CloseTicket": object(json!({"version": version})),
        "CreatedResource": object(json!({"id": id})),
        "CreatedTicket": object(json!({"id": id, "version": version})),
        "Error": object(json!({"error": {"type": "string"}}))
    })
}
