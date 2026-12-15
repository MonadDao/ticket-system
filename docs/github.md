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

将 GitHub 下载的完整私钥写入 `private_key_pem`，在 JSON 字符串内用 `\n` 表示换行。模型由本机 Ollama 的 `127.0.0.1:11434` 提供。反向代理保留 OAuth 回调的查询参数，访问日志排除原始查询串、Cookie、请求头和正文。

1. 在「集成设置 → GitHub」打开 GitHub 安装页，选择指定仓库。
2. 回到后台点击「连接已安装的 GitHub 应用」，点击「前往 GitHub 授权」完成用户验证。核对仓库后确认安装。页面只列出用户有管理权限且应用已获授权的仓库。
3. 在「项目与角色」选择仓库。普通项目选择无仓库。开发项目审查通过后，后台查重并关联或创建 Issue。
4. 关联成功后机器人私信指定执行人。查重不确定、创建响应丢失或权限检查失败时，可在后台提交已有 Issue 编号进行只读核实。

## 撤销与运行边界

- 每次领取已审查工单后，服务端用 GitHub App 私钥签发 JWT，并换取单仓库安装令牌。查重和人工核实使用只读令牌，确认创建时才签发写入令牌。令牌仅用于当前任务。[安装令牌](https://docs.github.com/en/apps/creating-github-apps/authenticating-with-a-github-app/generating-an-installation-access-token-for-a-github-app)
- Webhook 对原始请求字节校验 HMAC-SHA256，去重最近 4096 条撤权投递。移除仓库权限、暂停或卸载安装时暂停对应任务。已发到 GitHub 的请求无法撤回。重新授权后从后台连接同一仓库，保留已有工单绑定。[Webhook 验签](https://docs.github.com/en/webhooks/using-webhooks/validating-webhook-deliveries)
- 后台的「断开连接」撤销本系统的授权。若要撤销 GitHub 侧的安装，使用 GitHub 的应用管理界面。参考服务使用内存组织、安装授权和回执，重启后需重新连接。上线仍需持久化、可续期管理员会话和真实应用联调。Issue 关闭、重开及评论的双向同步待接入。
