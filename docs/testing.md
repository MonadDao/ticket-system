# 自动化测试与合并检查

## 现在可以运行

在仓库根目录执行。开发机和 CI 共用 [Rust 验证入口](../tools/xtask/src/main.rs)和 Rust 1.100.1 工具链。本地使用 macOS 和 PostgreSQL 15，CI 目标为 Linux、PostgreSQL 18 和 19。数据库运行器使用 Unix 套接字，须以非 root 用户执行。

| 命令 | 范围 |
| --- | --- |
| `cargo verify` | 先执行快速检查，再启动隔离的 PostgreSQL 运行数据库测试。任一阶段失败都返回非零退出码。脚本和样式重建单独检查。 |
| `cargo verify fast` | 工作区依赖方向、清单继承、格式、Clippy、API 文档构建与链接检查、Rust 测试与 rustdoc 正反编译样例。无需数据库。 |
| `cargo verify scripts` | 使用 actionlint 和 ShellCheck 检查工作流和内联命令，对独立 Bash 脚本检查头部、语法与 ShellCheck 规则。依赖安装说明见[协作规范](../CONTRIBUTING.md)。 |
| `cargo verify styles` | 使用[固定版本的 Tailwind CLI](web.md#构建与发布)从本地主题、Basecoat 子集和 Rust 视图生成压缩 CSS。 |
| `cargo verify styles-check` | 只读重建，产物缺失、版本错误、残留资源引用或字节不一致时失败。 |
| `cargo check --workspace --locked --all-targets` | 检查当前工具链下的所有 Cargo 目标。CI 额外在工作区声明的最低 Rust 版本上执行。 |
| `cargo verify db` | 执行数据库契约、组织工单恢复、关联回滚、双连接并发、模型设置持久化及平台账号 seed。通过真实 HTTP 和 PostgreSQL 验证平台登录、Cookie 轮换、退出和撤权。无需 Docker、已有数据库或 `DATABASE_URL`。 |
| `cargo test --locked -p ticket-domain --test close_ticket` | 只跑关单集成测试。用 `PROPTEST_CASES=4096` 增加属性测试轮数。 |
| `cargo test --locked -p ticket-web --test ticket_heading` | 只跑 Leptos 服务端组件测试。 |
| `cargo test --locked -p ticket-web --test styles` | 核对生产 CSS 选择器、各页引用、表单控件、内容摘要和缓存策略。 |
| `cargo test --locked -p ticket-web --test integrations` | Trillium 内存 HTTP 请求覆盖首页分组与计数、项目筛选、仓库绑定、成员审批、管理 API、OpenAPI 路由与权限、跨组织凭据、CSRF、越权和撤销。 |
| `cargo test --locked -p ticket-application` | 聊天命令、权限、重复投递、过期、跨组织回执和权限类型编译反例。 |
| `cargo test --locked -p ticket-connectors --lib github` | 检查仓库筛选、单仓库令牌约束、Webhook 签名、Issue 查重和创建失败后的人工核实。 |
| `cargo test --locked -p ticket-server` | 验证三个组织各自只配置一个平台、无机器人组织、跨组织应用重复、配置与密钥隔离、GitHub 安装跨组织绑定、重复撤权投递与授权状态竞争。 |
| `cargo test --locked -p ticket-connectors --lib bots` | 企业微信内存 WebSocket 收发与群识别、飞书 Protobuf 控制与确认帧、钉钉 Stream 消息、端点限制及发送回执。 |
| `cargo test --locked -p ticket-connectors --test events` | 三个平台的合成事件、会话归属和实际回推请求体。无需平台账号。 |
| `cargo test --locked -p ticket-application --test projects` | 多项目角色、普通项目直接指派、改绑保护、禁止自审、改派后的历史可见性、完成通知和会话撤销。 |
| `cargo test --locked -p ticket-domain --test project_flow` | 项目工单不能跳过审查、重复流转或重新执行驳回工单。 |

数据库工具默认来自 `pg_config --bindir`。可用 `TICKET_PG_BIN` 指定同一版本的 `initdb`、`pg_ctl`、`postgres`、`psql` 与 `pgbench` 所在目录。缺少工具时明确失败。运行器清空子进程环境，使用独立的私有目录和本地套接字，关闭 TCP 监听。成功或正常报错时停止并清理实例。若停止失败会保留路径供排查。强制终止进程可能绕过清理。

## 已经自动化的回归

| 测试位置 | 发现的问题 |
| --- | --- |
| [工作区规则](../tools/xtask/src/policy.rs) | 成员漏继承 `edition`、`rust-version`、`license`、`publish` 或 lint，降低 `unsafe_code`，违反本地 crate 依赖方向，领域层引入未审查的依赖。检查 Cargo 元数据中的真实包名，包含重命名、构建和条件依赖。 |
| [脚本规则](../tools/xtask/src/scripts.rs) | 解释器错误、CRLF、严格模式缺失或启用过晚。CI 的独立作业还执行工作流和 Bash 静态分析。 |
| [领域规则](../crates/domain/src/tickets.rs) | 非正版本号、版本溢出时的部分更新、外部代码直接写入状态、传入未校验的裸整数。正向调用与 `compile_fail` 成对执行。 |
| [关单与重试](../crates/domain/tests/close_ticket.rs) | 首次成功只加一个版本，旧版本和重复提交不得改变结果。[proptest](https://docs.rs/proptest/latest/proptest/) 随机生成包含有效和无效版本的请求序列，失败时缩减到便于复现的输入。 |
| [页面渲染](../crates/web/tests/ticket_heading.rs) | 标题被解释成 HTML、状态文字缺失、状态和样式错配。直接渲染 Leptos 组件。 |
| [全站样式](../crates/web/tests/styles.rs) · [构建验证](../tools/xtask/src/styles.rs) | 六种状态或响应式布局未编译、同源 CSS 引用遗漏、内联样式、错误缓存、过期产物与错误编译器。 |
| [平台样例](../crates/connectors/tests/events.rs) · [聊天工单](../crates/application/tests/chat.rs) | 错误平台租户、私聊或错误 @ 对象、重复建单、越权查询、撤权后投递、其他组织同编号回执错误确认。 |
| [管理接口](../crates/web/tests/integrations.rs) | Cookie 混用、重复认证头、跨站请求、伪造管理员、过期版本、撤销后继续使用 Token。 |
| [HTTP 兼容性](../crates/web/tests/integrations.rs) · [正文读取](../crates/web/src/http.rs) | HEAD、405、精确路径匹配、8 KiB JSON 边界、原始字节与分块正文限长。 |
| [租户隔离](../tests/postgres/isolation.sql) | 上下文缺失、事务提交或回滚后残留、跨组织读写及关联、审计写失败时工单未回滚。 |
| [并发事务](../tests/postgres/concurrent.sql) 与 [结果断言](../tests/postgres/verify.sql) | 两人各自撤权导致组织失去管理员、同时关单导致重复变更或多写审计、另一组织的数据受到影响。 |

**数据库的验证边界**。当前由 [schema.sql](../tests/postgres/schema.sql) 创建简化测试表，建表账号与业务账号分离。并发测试使用 [pgbench](https://www.postgresql.org/docs/current/pgbench.html) 的两个客户端，并用 [pg_blocking_pids](https://www.postgresql.org/docs/current/functions-info.html) 确认另一个连接正在等待。固定的 15 秒语句超时会使缺少竞争的样例失败。[工单工作区](workspace.md)、组织模型和平台登录另行应用实际迁移，通过受限角色执行 SQLx 集成测试。工作区用独立服务实例验证重启恢复、并发竞争和撤权，并通过审计约束注入一次关联写入失败。

## CI 与失败处理

[GitHub Actions 配置](../.github/workflows/verify.yml) 在 PR、合并队列、推送 main、手动执行及每日定时触发。脚本、Rust、两版 PostgreSQL 和 [RustSec 公告扫描](https://github.com/RustSec/rustsec/tree/main/cargo-audit) 并行。Rust 作业先校验独立 Tailwind CLI 的 SHA-256，再运行 `cargo verify styles-check`、快速检查和 release 构建。每日任务将属性测试从 256 组增至 4096 组。手动与每日执行还生成 [cargo-llvm-cov](https://github.com/taiki-e/cargo-llvm-cov) 的领域与页面覆盖率摘要。覆盖率辅助定位漏测分支，不能证明越权路径安全。

- 在 [GitHub Actions](https://github.com/MonadDao/ticket-system/actions/workflows/verify.yml) 查看运行记录。`ticket-system-required` 汇总脚本、Rust、数据库矩阵和公告扫描的结果，任一前置作业失败、跳过或取消都不能通过。定时覆盖率不参与 PR 门禁。要强制执行合并检查，维护者需在服务端将汇总作业设为必需检查，详见[协作规范](../CONTRIBUTING.md)。
- 属性测试失败时先保留最小输入和失败种子。关单测试在本地写入 `crates/domain/tests/close_ticket.proptest-regressions`，修复时提交有价值的种子，并把安全相关反例写成命名回归用例。远程临时环境的种子从作业输出取回。
- 禁止通过自动重试将失败变绿。数据库失败先看具体阶段和 SQL 行号。锁等待超时要同时检查竞争是否发生、事务是否真正阻塞。测试日志只使用合成账号和工单，禁止上传真实 Cookie、OIDC 回调、数据库备份或未脱敏的浏览器录制。
- 复现缺陷时先添加会失败的回归测试，验证其能暴露问题，修复后运行同一测试及完整检查。报告执行环境、失败用例、修复和未覆盖项。

## 随产品代码接入

| 接入时机 | 选择与验收 |
| --- | --- |
| 完整服务装配 | 用 `trillium_testing::TestServer` 执行实际的处理链。接入生产存储后，用同一 HTTP 入口验证数据库副作用。按[业务流程](workflows.md)维护允许与拒绝场景。 |
| 机器人真实连接 | 用独立测试租户检查平台授权、重连、回调重投、群成员身份、拒绝伪造来源、限流和送达确认。基于内存的样例没有覆盖网络或持久化。 |
| SQLx 存储 | 在隔离集群内为并行测试分配独立库。[sqlx::test](https://docs.rs/sqlx/latest/sqlx/attr.test.html) 的建库连接只用于准备，业务另建受限连接池。将池大小设为一验证上下文复用，至少两个连接验证竞争。再做空库迁移、旧版升级、离线查询元数据校验。 |
| OIDC 和会话 | [wiremock](https://docs.rs/wiremock/latest/wiremock/) 替代外部依赖，覆盖签名与密钥轮换、state 和 nonce 重放、过期、错误受众、回调失败、退出与撤权。发布前在隔离身份服务中验证真实 MFA。 |
| 可启动的工作台 | 用 Rust [thirtyfour](https://docs.rs/thirtyfour/latest/thirtyfour/) 驱动 WebDriver。PR 跑无脚本主流程，定时扩展到 Firefox、窄屏、键盘操作、跨标签页组织切换和生产 CSS。用真实页面验证按钮隐藏，另外直接提交请求验证服务端拒绝。 |
| 测试规模增长 | 采用 [cargo-nextest](https://nexte.st/docs/running/) 做测试进程隔离和分组，保留独立 `cargo test --workspace --locked --doc`。定期用 [cargo-mutants](https://mutants.rs/) 检验授权和状态机的测试能否发现条件被删除或反转。 |

优先补齐平台身份无工单权限、同一账号在不同组织有不同权限、撤权后旧会话、错误账号领取邀请、相同请求重复开通、并发关单和最后管理员保护。拒绝场景同时检查响应内容、数据及审计副作用。预期值独立于被测授权函数。
