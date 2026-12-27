# 机器人、组织后台与管理 API

成员可在群里操作，或在[组织首页](projects.md#组织首页)查看本人相关工单。组织管理员查看本组织全部工单并配置接入和授权，外部系统按授权队列调用 API。平台超级管理员没有组织工单权限。

每个组织只需配置所选应用，见[平台准备、部署、启停与连接状态](bots.md)。管理员可通过组织首页的「机器人部署」直接管理应用和群绑定。

## 项目与普通队列

组织管理员在同一设置页创建多个[项目](projects.md)，指定执行人、角色和完成通知人。普通项目通过审查后直接执行。配置了私有仓库的开发项目先关联 GitHub Issue。每个项目可单独签发创建或查询工单的 Token，禁止直接关单。项目由凭据确定。工单查询结果的 `project_id` 和 `issue_number` 分别标明归属和已关联的 Issue 编号，无对应数据时为 null。

以下流程适用于未设置项目的普通队列。

1. 组织管理员在 `/o/1/settings/integrations` 添加已经接入的机器人，绑定一个群和受理队列。在「聊天成员」中按平台用户 ID 添加普通成员。
2. 成员发送 `@服务台 建单 打印机离线`。已认证的连接确定组织和应用。服务端检查群、成员和消息 ID，返回 `工单 #1 · 待处理`。标题必须是 1 至 160 个字符的单行文本。
3. 原成员在原群发送 `@服务台 查进度 #1`。其他人即使知道编号也不能查这张工单。消息文本中的身份、角色、链接和操作指令不会改变授权。
4. 集成服务用具有 `tickets:read` 和 `tickets:close` 的 Token 读取工单，再提交当前版本关单。审计记录 Token 编号。已关闭或版本过期返回 409。
5. 状态变化产生一条待发通知。原连接生成 `工单 #1 · 已关闭` 的平台请求体。成功确认后移除待发通知。群里不回显标题、描述、人员信息和凭据。

**当前实现边界**　以上流程可以用进程内 [HTTP 测试](../crates/web/tests/integrations.rs) 和[平台样例](../crates/connectors/tests/events.rs) 分段复现。[参考服务](../apps/server/src/main.rs)可在回环地址运行管理后台和三个平台的长连接任务。尚未在真实群组测试。群绑定、成员、Token 摘要、工单、关联、审计、去重记录和通知已接入[工单数据库](workspace.md)。重启后组织浏览器会话失效，管理 Token 沿用原有效期与撤权状态。

## 平台配置

| 平台 | 后台的应用标识 `app` | 群 `chat` 与成员 `sender` | 处理条件 |
| --- | --- | --- | --- |
| [企业微信智能机器人](https://github.com/WecomTeam/aibot-node-sdk) `wecom` | Bot ID | `chatid`、`from.userid` | 专用的群 @ 订阅，只处理 `aibot_msg_callback` 群文本。该帧没有独立的 @ 标志，不能把群全量消息交给此适配器。 |
| [飞书应用机器人](https://open.feishu.cn/document/server-docs/im-v1/message/events/receive) `feishu` | `tenant_key/app_id` | `chat_id`、`sender_id.open_id` | 订阅 `im.message.receive_v1`，检查组织、用户消息和指向本机器人 open_id 的结构化提及。 |
| [钉钉企业内部机器人](https://github.com/open-dingtalk/dingtalk-stream-sdk-go/blob/main/chatbot/model.go) `dingtalk` | `corp_id/robot_code` | `conversationId`、`senderStaffId` | 处理 Stream 机器人事件的 data 内容，校验企业、群聊、@ 标志并排除机器人自己。 |

`app` 和 `chat` 是路由标识。平台凭据必须保存在按组织和安装隔离的服务端密钥库里。禁止填写群 Webhook、密钥或回调 URL。同一个群和应用在一个组织内只允许绑定一次。停用后保留绑定。迁移到新群需要新建路由和成员关系，旧工单不会跟随新群。

[平台适配器](../crates/connectors/src/lib.rs) 只消费可信连接交来的数据。宿主按已认证安装选择 `OrgId` 和 `Connection`，再调用 `Installation::receive`。不能用事件字段创建连接配置，也不能把此函数直接包装成匿名 HTTP 回调。[长连接任务](../crates/connectors/src/bots.rs)在认证后校验应用、消息时间和部署版本，由应用层复核群与成员并按消息 ID 去重。长连接断线后重新认证。平台要求的快速确认、重试与业务提交分别处理。

## 组织管理 Token

[集成设置页](../crates/web/src/admin.rs) 使用独立的管理员会话，写表单检查固定 HTTPS Origin 和 CSRF。测试宿主用 `Organization::provision` 初始化空组织和可委派的队列，获得一次 30 分钟的测试会话。没有对外开放的初始化接口。生产服务应完成 OIDC、管理员 MFA、成员资格及可委派权限复核后再建立会话。

每枚 Token 只属于一个组织和一个队列。管理员显式勾选权限，至少选一项。写权限不隐含读权限。Token 有效期 30 天，撤销后下一次调用立即拒绝。轮换时先创建最小权限的新 Token，切换调用方并验证后撤销旧 Token。

- [凭据实现](../crates/auth/src/lib.rs) 使用系统随机源生成 256 位秘密，存储 SHA-256 摘要并做恒定时间比较。创建响应仅一次展示明文，返回 `Cache-Control: private, no-store`。遗失时撤销重发。
- 管理 API 只认 `Authorization: Bearer <token>`。禁止通过查询参数、Cookie 或聊天消息传入。调用方通过密钥管理服务安全注入请求头，日志不得保留请求头、消息体和原始查询串。
- 管理 Token 无法创建组织、授予管理员、编辑队列权限、签发其他 Token 或读取平台密钥。普通成员绑定与管理员身份隔离。服务端根据 Token 决定队列和审计身份，拒绝客户端额外提交的角色、组织、队列和操作者字段。

### HTTP 接口

组织管理员从「工单管理 → API 与 Token」创建或撤销 Token，并打开接口参考 `/o/{org}/settings/integrations/api`。该页可下载 OpenAPI 3.1 JSON，路径为 `/o/{org}/settings/integrations/api/openapi.json`。下载文件可导入 API 客户端，调用时通过请求头单独配置 Bearer Token。文档包含当前服务地址、路径参数、请求与响应结构以及每项操作的权限，且仅接受本组织管理员网页登录会话。

[路由](../crates/web/src/api.rs) 统一前缀为 `/api/v1/orgs/{org}`。JSON 写入使用 `Content-Type: application/json`。请求体上限 8 KiB。以下 ID 为示例。

| 请求 | 所需权限 | 请求体或结果 |
| --- | --- | --- |
| `GET /bots` | `bots:read` | 本队列的路由列表，含停用项。enabled 表示群绑定，连接状态在组织后台单独显示 |
| `POST /bots` | `bots:write` | `{"platform":"feishu","app":"t/demo","chat":"room"}` |
| `PATCH /bots/1` | `bots:write` | `{"enabled":false}`，传 true 恢复 |
| `GET /members` | `members:read` | 本队列的普通聊天成员列表 |
| `POST /members` | `members:write` | `{"bot_id":1,"sender":"alice"}` |
| `PATCH /members/1` | `members:write` | `{"enabled":false}`，传 true 恢复 |
| `POST /tickets` | `tickets:create` | `{"title":"打印机离线"}`，由当前 Token 建单，不伪造群聊来源 |
| `GET /tickets/1` | `tickets:read` | `{"id":1,"title":"打印机离线","status":"open","version":1,"project_id":null,"issue_number":null}` |
| `POST /tickets/1/close` | `tickets:close` | `{"version":1}`，仅由聊天发起的工单有原群回推目的地 |

创建返回 201 和编号，更新及关单成功返回 204。业务错误包括凭据无效或已撤销 401、权限不足 403、对象不可见 404、冲突 409、输入无效 422、内部状态不可用 503。

建议 API 建单时发送唯一的 `Idempotency-Key` 请求头，限 1 至 128 个 ASCII 字母、数字、点、连字符或下划线。使用相同 Token 和相同键重试时，标题去除首尾空白后相同就返回原创建结果，换标题则返回 409。不同 Token 独立计数。省略该头会新建工单。平台重投按组织、路由和消息 ID 去重。

## 送达与生产验收

- `Installation::next_push` 只选取当前组织、平台、安装和原会话的未确认通知。返回企业微信主动发送帧的消息体、[飞书发送消息](https://open.feishu.cn/document/server-docs/im-v1/message/create)的群消息体或[钉钉群消息](https://s.apifox.cn/apidoc/docs-site/467052/api-140274320)请求体。发送目标固定使用平台服务，不能从回调或用户输入读取目的 URL。
- 宿主在释放组织锁后发送。仅在平台明确成功时传原回执给 `Organization::acknowledge`。回执包含组织、路由、成员、工单与版本。失败保留待发记录，每次发送前重新校验。停用成员或路由取消未发送记录，恢复后不重放。已发送到网络的消息无法撤回。
- 生产接入时，消息收件表以 `(org_id, bot_id, message_id)` 去重，API 建单以 `(org_id, token_id, request_key)` 去重，通知表以 `(org_id, bot_id, ticket_id, version)` 去重。用相同 PostgreSQL 事务复核授权、写工单、审计和通知，强制 RLS 及带组织的复合外键。另需实现并发领取租约、退避、死信、审计补发和队列限流。送达确认可能丢失，不能承诺外部平台恰好发送一次。
- 上线前使用三个独立测试应用检查真机群聊提及、签名或长连接认证、权限撤销、密钥轮换、群成员退出、重连重投、平台限流与主动推送。只使用合成工单，不把真实凭据写入仓库或测试输出。
