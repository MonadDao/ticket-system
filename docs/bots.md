# 按组织部署机器人

组织可以只使用企业微信、飞书或钉钉中的一个，也可以暂不接入。只给这个组织配置实际使用的应用。配置多个应用时，每个应用单独部署。一个应用的所有已绑定群共用一条连接。组织管理员可以在后台停止整个应用，也可以单独停用某个群。

**当前可用于隔离联调。** [参考服务](../apps/server/src/main.rs)在单进程内运行组织后台、管理 API 和出站连接。请先配置[工单数据库](workspace.md)。工单、群、成员、待发通知和去重记录在重启后恢复。实时连接状态和群识别候选只在进程内保留。重启会恢复配置文件里的组织、队列和可选应用。默认由管理员部署机器人。受信任的启动配置可为指定组织设置 `"auto_start_bots": true`，由进程启动时发起连接。[组织模型设置](github.md#配置模型数据库)可使用 PostgreSQL 持久化。启用 [GitHub App 配置](github.md)后，入口会启动 Issue 后台任务。请使用测试租户和合成工单。单节点部署见 [K3s 试点](../deploy/k3s/README.md)。

## 1. 只准备所选平台

| 选用的平台 | 需要准备的企业应用 | 对应配置项 |
| --- | --- | --- |
| [企业微信智能机器人](https://github.com/WecomTeam/aibot-node-sdk) | 创建智能机器人并启用 API 长连接。使用只接收群内提及的配置，允许机器人主动发消息。 | `platform` 为 `wecom`，提供 `bot_id`、`secret` |
| [飞书自建应用](https://open.feishu.cn/document/server-docs/im-v1/message/events/receive) | 启用机器人，在事件订阅中使用长连接接收 `im.message.receive_v1`。授予接收群内提及及[发送消息](https://open.feishu.cn/document/server-docs/im-v1/message/create)权限，按平台要求发布。 | `platform` 为 `feishu`，提供 `tenant_key`、`app_id`、`app_secret`、机器人自身的 `bot_open_id` |
| [钉钉企业内部机器人](https://github.com/open-dingtalk/dingtalk-stream-sdk-python) | 启用 Stream，订阅 `/v1.0/im/bot/messages/get`，授权群消息和工作通知或单聊消息发送。 | `platform` 为 `dingtalk`，提供 `corp_id`、`robot_code`、`client_id`、`client_secret` |

应用由组织在平台侧创建、授权并加入目标群。服务只向官方端点建立出站连接，无需暴露机器人回调地址。群 Webhook 和组织管理 Token 都不能作为安装凭据。当前支持企业微信公有云、飞书国内自建应用和钉钉企业内部应用。私有化域名及 Lark 国际版暂未接入。

## 2. 用服务端私有配置启动

适用于 macOS 或 Linux。在仓库外的可信私有目录中，通过密钥管理系统提供 `ticket-server.private.json`，仅允许运行账号读取，例如权限 `0400` 或 `0600`。下例的组织 1 只用飞书，组织 2 没有接入任何平台。所有示例标识和凭据均为占位值。

```json
{
  "origin": "https://tickets.example",
  "listen": "127.0.0.1:3800",
  "organizations": [
    {
      "id": 1,
      "queues": [7],
      "bots": [
        {
          "platform": "feishu",
          "tenant_key": "example_tenant",
          "app_id": "cli_example",
          "app_secret": "replace-from-private-store",
          "bot_open_id": "ou_example"
        }
      ]
    },
    { "id": 2, "queues": [9] }
  ]
}
```

使用企业微信或钉钉时，将上例 `bots` 数组中的对象换成对应的一项即可。

```json
{ "platform": "wecom", "bot_id": "example_bot", "secret": "replace-from-private-store" }
```

```json
{ "platform": "dingtalk", "corp_id": "example_corp", "robot_code": "example_robot", "client_id": "example_client", "client_secret": "replace-from-private-store" }
```

企业微信也可使用独立的凭据文件。两个文件各包含一行对应的值，仅允许运行账号读取。

```json
{ "platform": "wecom", "bot_id_file": "/run/ticket/private/wecom-bot-id", "secret_file": "/run/ticket/private/wecom-secret" }
```

`origin` 使用浏览器实际访问的 HTTPS 来源，不带路径或末尾斜杠。服务只监听回环地址，前面应配置可信 HTTPS 反向代理，限制允许的主机名，保留浏览器 Origin。不得记录 Cookie、Authorization、原始查询串或请求体。平台的 Bot ID、App ID 或 Client ID 在同一进程中不能重复订阅。非法字段、重复应用、非回环监听或配置文件权限过宽会阻止启动。

每个组织可设置 `name` 作为后台和工单首页的显示名称。路由和授权仍以 `id` 为准。省略名称时显示组织编号。组织的[模型配置](github.md#为组织选择模型)也放在对应 `organizations` 条目里。

```sh
TICKET_SERVER_CONFIG=/run/ticket/private/ticket-server.private.json \
TICKET_WORKSPACE_DATABASE_URL_FILE=/run/ticket/private/workspace-database-url \
TICKET_SESSION_DIR=/run/ticket/private/trial-1 \
cargo run --locked -p ticket-server
```

环境变量只传路径。`TICKET_SESSION_DIR` 必须指向可信私有父目录下尚不存在的新目录。启动时创建权限为 `0700` 的目录和权限为 `0600` 的每组织一次性会话交接文件，如 `1.admin-session`。文件内容为 30 分钟的管理员 Cookie 值，服务器不在日志中打印。仅由受信任的联调宿主在对应 HTTPS 站点设置 `__Host-ticket`，带 `Secure`、`HttpOnly`、`Path=/` 和 `SameSite=Lax`，不设 Domain。交接后安全清理文件。不得把目录映射到静态站点、发送给聊天群或提交到 Git。会话到期后没有自动续期。未接入生产身份认证前不应向公网开放。

本机浏览器可在私有配置中启用 `"trial_org_handoff": true`，要求 `origin` 为 `https://localhost` 或 `https://127.0.0.1`，可指定本机端口。打开 `/o/1/sign-in`，输入本组织交接文件的内容。成功后原值立即失效，浏览器进入「API 与 Token」，会话沿用原到期时间。

## 3. 在组织后台启停

1. 进入「工单管理 → 机器人部署」，或打开 `/o/1/settings/integrations#bots`。仅显示本组织已配置的应用。未配置的平台无需填写任何字段。
2. 在应用下填写群 ID，选择受理队列并绑定。展开「聊天成员」，按[各平台的成员标识](integrations.md#平台配置)添加允许操作的账号。多个群可共用同一应用。需要项目审查时另行[配置项目角色](projects.md)。
3. 点击「部署机器人」并刷新状态。如果平台要求先建立长连接才能保存订阅，可以先部署，再绑定群。企业微信已连接时，组织管理员可在「识别待绑定的群和成员」开启一小时群识别。成员在目标群正常发送 `@机器人 建单 测试工单`。后台列出待确认的群和发送者 ID，供管理员核对并授权。识别过程只保留候选 ID，不保存消息正文或自动授权。
4. 使用测试群中的授权成员发送 `@机器人 建单 测试工单`。已配置项目的队列使用 `@机器人 建单 P1 测试工单`。用 `@机器人 查进度 #1` 验证查询，再验证状态回推和个人通知。
5. 点击「停止部署」会让旧连接失去处理权限，并中断连接与重试。已绑定群和成员保留。重启应用后，仍获授权的待发通知可能继续投递。若要撤销某个群的访问并取消该群未发通知，使用「停用群」。已经交给平台的消息无法撤回。

| 状态 | 含义 |
| --- | --- |
| 未部署 | 已提供凭据，尚未发起连接或已停止。 |
| 等待连接、连接中 | 已提交部署请求，等待进程处理或正在握手。 |
| 已连接 | 连接已建立并完成对应的认证。 |
| 连接异常，自动重试中 | 检查网络、平台凭据、机器人权限、订阅及是否存在重复连接。重试间隔从 1 秒增加到最多 60 秒。 |
| 状态已过期 | 连接任务超过 150 秒未更新状态。检查服务运行情况。 |

企业微信的「连接诊断」分别统计确认的心跳、用户消息回调、其他事件和未识别帧。用户消息在群和成员权限检查前计数。诊断只保留计数，停止部署时清零。

## 验证范围

- [部署控制](../crates/application/src/deployment.rs)按组织、应用、部署版本校验。停用后重新部署不会复用旧版本。管理 Token 可以按队列管理群和成员，不能启停应用、读取凭据或修改平台端点。未注册任何应用的测试宿主仍可用已有的可信消息适配接口。
- [平台连接](../crates/connectors/src/bots.rs)使用 TLS、固定的凭据交换地址和受限 WebSocket 域名。按官方 SDK 的[企业微信认证与回执](https://github.com/WecomTeam/aibot-node-sdk/blob/main/src/ws.ts)、[飞书二进制帧](https://github.com/larksuite/oapi-sdk-go/blob/v3_main/ws/pbbp2.pb.go)、[钉钉 Stream](https://github.com/open-dingtalk/dingtalk-stream-sdk-python/blob/main/dingtalk_stream/stream.py)分别处理认证、心跳和确认。只接受小于等于 64 KiB 的单条消息，飞书暂不拼接多个业务分片。只处理群文本提及。时间戳允许与服务相差 5 分钟，企业微信可省略时间戳，此时仍按消息 ID 去重。
- 自动化覆盖三家平台的合成消息、协议帧和鉴权边界，企业微信另有内存 WebSocket 往返测试。尚未使用真实应用验证网络、权限和消息送达。群回推和个人通知在确认送达或明确拒收后结束，拒收写入审计。限流和网络故障触发重试，回执丢失可能导致重复推送。即时命令回复不持久化。生产部署还需可续期身份、机器人密钥轮换、限流及跨进程互斥。
