# MonaDao Ticket System

一个用 Rust 开发的多组织工单系统。设计上，平台超级管理员负责开通组织，组织管理员只管理本组织的成员和工单。平台身份本身不授予读取组织工单的权限。

**项目处于早期开发阶段。** 目前可以运行关单规则、Leptos 服务端渲染和 PostgreSQL 租户隔离测试。HTTP 服务、登录和生产数据库迁移仍在规划中，暂时没有可部署的应用。

## 快速验证

安装 Git、Rust 1.92.0 或更高版本、rustfmt 和 Clippy。在 macOS 或 Linux 上执行以下命令即可运行不依赖数据库的检查。

```sh
git clone https://github.com/MonadDao/ticket-system.git
cd ticket-system
cargo verify fast
```

安装 PostgreSQL 服务端工具及 `pgbench` 后，用普通用户运行 `cargo verify`。它会先执行快速检查，再创建临时数据库，验证跨组织读写、审计回滚和并发冲突。无需提供已有数据库的连接信息。工具路径与单项测试见[自动化测试](docs/testing.md)。

## 从关单流程读代码

| 入口 | 可以验证什么 |
| --- | --- |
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
