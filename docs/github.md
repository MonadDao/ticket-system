# 私有仓库与 GitHub Issue

组织管理员在「集成设置 → GitHub」连接自己的安装。一个 GitHub 安装只关联一个工单组织，各项目按仓库数字 ID 绑定。

## GitHub App 设置

在 GitHub.com 注册应用。跨 GitHub 组织使用时设为 Public，安装时选择 **Only select repositories**。仓库须为私有、未归档并启用 Issues。连接用户需有对应仓库的管理权限。组织策略要求审批时，由有权的 GitHub 管理员批准安装。[安装说明](https://docs.github.com/en/apps/using-github-apps/installing-a-github-app-from-a-third-party)

| 设置 | 值 |
| --- | --- |
| Repository permissions | Issues 读写、Metadata 只读 |
| Callback URL | `https://tickets.example/integrations/github/callback` |
| Request user authorization during installation | 关闭。连接时从工单后台发起带 PKCE 的独立用户授权。 |
| Webhook URL | `https://tickets.example/integrations/github/webhook` |
| Webhook secret | 生成独立随机值，至少 32 字节 |
| 事件 | 安装及仓库授权变更。可订阅仓库事件以便停用已公开、归档、删除、转移或改名的仓库。 |

Issues 写权限也可修改已有 Issue。工单系统当前只读取和创建。仓库内容、Pull Requests、Actions 和 Administration 保持无权限。[Issue 权限](https://docs.github.com/en/rest/issues/issues)

## 启动与授权

在[联调服务私有配置](bots.md#2-用服务端私有配置启动)顶层加入以下对象。回调和 Webhook 使用与 `origin` 对应的 HTTPS 地址。配置文件仅运行账号可读。

```json
{
  "github": {
    "slug": "example-ticket-system",
    "client_id": "Iv23example",
    "client_secret": "replace-from-private-store",
    "private_key_pem": "replace-with-the-github-app-rsa-pem",
    "webhook_secret": "replace-with-at-least-32-random-bytes",
    "model": "your-local-model"
  }
}
```

将 GitHub 下载的完整私钥写入 `private_key_pem`，在 JSON 字符串内用 `\n` 表示换行。`github.model` 是部署默认的查重模型。反向代理保留 OAuth 回调的查询参数，访问日志排除原始查询串、Cookie、请求头和正文。

1. 在「集成设置 → GitHub」打开 GitHub 安装页，选择指定仓库。
2. 回到后台点击「连接已安装的 GitHub 应用」，点击「前往 GitHub 授权」完成用户验证。核对仓库后确认安装。页面只列出用户有管理权限且应用已获授权的仓库。
3. 在「项目与角色」选择仓库。普通项目选择无仓库。开发项目审查通过后，后台查重并关联或创建 Issue。
4. 关联成功后机器人私信指定执行人。查重不确定、创建响应丢失或权限检查失败时，可在后台提交已有 Issue 编号进行只读核实。

## 为组织选择模型

首次配置时，服务管理员在 `organizations` 的对应条目中提供获准使用的模型。`model` 是首次初始化的选择，必须在同一条目的 `models` 中。启用 PostgreSQL 后可省略这两项，由数据库恢复模型目录和管理员选择。部署再次显式提供 `models` 时，会替换数据库里的授权目录。用空数组可以撤销全部自定义模型。下例名称和模型名为占位值。

```json
{
  "id": 1,
  "name": "示例组织",
  "queues": [7],
  "models": ["local-model:small", "local-model:large"],
  "model": "local-model:small"
}
```

组织管理员在「集成设置 → 模型」切换本组织的查重模型，也可以选择「使用部署默认模型」。省略 `models` 和 `model` 的旧配置继续使用 `github.model`。启用 PostgreSQL 后，选择和变更审计在同一事务保存，重启恢复已保存的选择。部署移除目录中的某个模型后，该组织使用部署默认模型，直到管理员重新选择。

本地模型使用 `127.0.0.1:11434` 的 Ollama。启动 Ollama 时设置 `OLLAMA_NO_CLOUD=1`。[Ollama 本地模式](https://docs.ollama.com/faq#how-can-i-disable-ollamas-cloud-features)

接入 DeepSeek 时，在获准使用外部推理的组织条目中加入带 `deepseek/` 前缀的官方模型 ID。启用 PostgreSQL 与部署加密密钥后，组织管理员可在同一页面设置或更换本组织的 API Key。页面只显示配置状态。部署可选用 `deepseek_api_key_file` 从私有文件首次导入已有凭据。导入后可移除该字段。

```json
{
  "id": 2,
  "queues": [8],
  "models": ["local-model:small", "deepseek/deepseek-flash"],
  "model": "deepseek/deepseek-flash",
  "deepseek_api_key_file": "/run/ticket/private/org-2/deepseek-key"
}
```

选择 DeepSeek 时，已通过审查的工单标题、候选 Issue 编号和标题会发送到官方 API。该请求使用本组织的独立 Key。切换模型或轮换密钥后，已领取任务的后续外部请求转人工核实。已发出的请求无法撤回。鉴权、超时或 JSON 解析失败同样转人工核实。[DeepSeek JSON 模式](https://api-docs.deepseek.com/guides/json_mode/)

### 配置模型数据库

1. 在专用数据库创建 `ticket_model_app` 角色，使用专用登录角色继承它。登录角色应无超级用户、建库、建角色或绕过 RLS 权限，也不能继承迁移账号。由迁移账号依次在事务内执行[模型迁移](../crates/postgres/migrations/0001_model_settings.sql)和[平台管理员迁移](../crates/postgres/migrations/0002_platform_admin.sql)，再[初始化首位平台超级管理员](workflows.md#初始化首位平台超级管理员)。
2. 将连接串放入运行账号的私有文件，用 `TICKET_MODEL_DATABASE_URL_FILE` 指定文件路径。支持 Unix 套接字和带服务器证书验证的 TCP 连接。应用启动时检查运行角色和行级安全策略。
3. DeepSeek 部署另用 `TICKET_MODEL_KEY_FILE` 指定一个包含 **32 字节随机二进制值**的私有文件。将此加密密钥与数据库备份分别保管。数据库存储带组织标识认证的 AES-256-GCM 密文。更新 API Key 使用后台的「保存密钥」。
4. 可在启动前运行 `cargo run --locked -p ticket-server -- --seed-model-settings`，读取 `TICKET_SERVER_CONFIG` 并初始化模型目录、选择和可选的旧凭据。该命令不会启动 HTTP 或机器人。重复执行保留已保存的模型选择和已更新的凭据，显式提供的模型目录仍按授权规则同步。

运行服务必须配置[工单库](workspace.md)。未配置模型数据库时，仅模型选择沿用启动配置。数据库模式下，保存失败会暂停该组织领取新的 Issue 任务，并拒绝旧任务的后续外部请求。成功重新保存设置或恢复数据库后重启服务可恢复。

## 撤销与运行边界

- 每次领取已审查工单后，服务端用 GitHub App 私钥签发 JWT，并换取单仓库安装令牌。查重和人工核实使用只读令牌，确认创建时才签发写入令牌。令牌仅用于当前任务。[安装令牌](https://docs.github.com/en/apps/creating-github-apps/authenticating-with-a-github-app/generating-an-installation-access-token-for-a-github-app)
- Webhook 对原始请求字节校验 HMAC-SHA256，去重最近 4096 条撤权投递。移除仓库权限、暂停或卸载安装时暂停对应任务。已发到 GitHub 的请求无法撤回。重新授权后从后台连接同一仓库，保留已有工单绑定。[Webhook 验签](https://docs.github.com/en/webhooks/using-webhooks/validating-webhook-deliveries)
- 后台的「断开连接」撤销本系统的授权。若要撤销 GitHub 侧的安装，使用 GitHub 的应用管理界面。工单与 Issue 状态已保存。安装授权重启后需重新连接，创建中断的工单转人工核实。上线仍需可续期管理员会话和真实应用联调。Issue 关闭、重开及评论的双向同步待接入。
