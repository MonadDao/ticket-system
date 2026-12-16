# MonaDao Ticket System

面向企业微信、飞书和钉钉的多组织工单系统，用 Rust 开发。[组织首页](docs/projects.md#组织首页)按项目和状态管理工单。管理员能查看本组织全部工单，配置项目、机器人、成员角色和 API Token。成员只看到与自己相关的工单。群里用 `@机器人 建单 P1 导出失败` 提交后，普通项目审查通过即指派执行人，关联私有仓库的开发项目先匹配或创建 GitHub Issue。完成后相关人员收到通知。详见[项目工作流](docs/projects.md)。

**项目处于早期开发阶段。** [按组织部署机器人](docs/bots.md)支持只选一个平台，或暂不接入。参考服务已组装组织后台、管理 API、长连接和收发任务。数据仍在内存中，使用短期联调会话，尚未接入生产登录和持久化。三个平台未用真实账号联调。按需启用 [GitHub App 集成](docs/github.md)后，参考服务会为已授权的私有仓库运行 Issue 任务。GitHub 与本地 Ollama 当前使用模拟响应测试。

## 快速验证

安装 Git 和 rustup。仓库的 `rust-toolchain.toml` 指定 Rust 1.100.1、rustfmt 和 Clippy。在 macOS 或 Linux 上执行以下命令即可运行不依赖数据库的检查。

```sh
git clone https://github.com/MonadDao/ticket-system.git
cd ticket-system
cargo verify fast
```

安装 PostgreSQL 服务端工具及 `pgbench` 后，用普通用户运行 `cargo verify`。它会先执行快速检查，再创建临时数据库，验证跨组织读写、审计回滚和并发冲突。无需提供已有数据库的连接信息。工具路径与单项测试见[自动化测试](docs/testing.md)。

## 从功能入口读代码

| 入口 | 可以验证什么 |
| --- | --- |
| [服务入口](apps/server/src/main.rs) · [部署指南](docs/bots.md) | 加载组织和机器人配置，运行后台与连接任务。 |
| [GitHub 授权](docs/github.md) · [Issue 任务](crates/connectors/src/github/app.rs) | 按组织绑定私有仓库，审批后关联或创建 Issue。 |
| [平台消息样例](crates/connectors/tests/events.rs) · [聊天用例](crates/application/tests/chat.rs) | 群消息授权、幂等建单、本人查询和关单回推。 |
| [组织后台与 API 测试](crates/web/tests/integrations.rs) | 从后台配置群、签发 Token，再通过 API 管理成员、操作工单、验证撤权。 |
| [领域模型](crates/domain/src/tickets.rs) · [属性测试](crates/domain/tests/close_ticket.rs) | 关单时校验版本，拒绝过期和重复请求，失败后状态保持不变。 |
| [Leptos 组件](crates/web/src/tickets.rs) · [渲染测试](crates/web/tests/ticket_heading.rs) | 工单标题按纯文本转义，状态文字和样式来自同一个枚举。 |
| [数据库测试](tests/postgres) | 用简化的测试表和受限角色验证行级安全策略、最后一位管理员保护和并发关单。 |
| [工作区检查](tools/xtask/src/policy.rs) | 检查 crate 依赖方向，确保每个成员继承工作区的 `unsafe_code = "forbid"` 等规则。 |

## 设计与贡献

- [总体架构](docs/architecture.md) · [组织权限与业务流程](docs/workflows.md) · [页面与组件](docs/web.md)
- [贡献指南](CONTRIBUTING.md) · [开发规范](AGENTS.md) · [GitHub Actions](https://github.com/MonadDao/ticket-system/actions/workflows/verify.yml)

公开讨论请使用合成数据。请勿在 issue、PR 或日志里粘贴凭据、会话令牌或真实工单内容。

## 许可证

本项目采用 [MIT 许可证](LICENSE)。
