# 多组织工单系统架构评审

[单进程联调服务](bots.md)已组装三种平台长连接、组织首页、集成设置、平台登录和管理 API。试点使用 [PostgreSQL 工单存储](workspace.md)。真实群组验收、OIDC 和生产迁移仍待完成。

首版以企业微信、飞书和钉钉机器人为主要入口。平台超级管理员负责开通组织，各组织管理自己的机器人、成员、队列和 API 凭据。聊天用来建单、查进度与接收状态变化，组织后台按项目管理工单和配置，管理 API 面向外部自动化。

## 首版架构决策

采用 **Cargo workspace 模块化单体**。一个同源站点，平台管理与组织工作台共用部署，分开路由、权限凭证和数据访问入口。Trillium 负责 HTTP 路由，Leptos 将已授权的页面模型渲染为 HTML。PostgreSQL 负责事务和组织数据行隔离。主流程使用普通链接和表单。复杂交互可逐个组件演进，不改变用例和授权接口。

| 设计入口 | 需要确定的事项 |
| --- | --- |
| [项目与 GitHub Issue](projects.md) | 多项目、角色兼任与禁止自审、AI 查重、私有仓库绑定、执行人改派与完成通知 |
| [机器人与组织管理 API](integrations.md) | 三个平台的安装身份、群和成员绑定、Token 权限表、消息去重与状态回推 |
| [前端与组件系统](web.md) | shadcn/ui、T3 Turbo 与 Rust 的边界，Tailwind 构建、主题、组件接口、工作台布局和 Islands 试点 |
| [组织开通与工单流程](workflows.md) | 路由和权限、首任管理员激活、数据约束、撤权与关单的事务顺序、交付验收 |
| [自动化测试](testing.md) | 一键检查、数据库隔离、CI、失败复现与后续端到端验收 |
| [仓库开发规范](../AGENTS.md) | 编程代理的修改范围、Rust 禁用项、安全规则和验证要求 |

默认采用正式版，保留一条独立的兼容性测试路径。当前以 [Leptos 0.8.23](https://docs.rs/crate/leptos/0.8.23) 为候选，计划在试验分支用 [0.9 发布候选版](https://github.com/leptos-rs/leptos/releases) 编译相同页面。正式发布后优先复核上游支持窗口、宏生成代码、转义和表单回归，再更新锁文件。组织管理 JSON API 使用 `/api/v1/orgs/{org}`，与页面共用业务规则，分别认证。平台消息由独立适配器校验和转换。

## 未来两年的 LLM 编程选型

假设不同模型会在全新会话中独立完成日常改动。以能否定位现有实现、用一条命令复现、在本机快速发现错误、在合并前阻止权限回归作为选择标准。两年内保持业务边界与检查入口稳定，工具链和依赖按安全支持周期升级。下列内容是目标架构，已接入的检查以自动化测试文档为准。

| 决策 | 给编程代理的明确入口 | 出错时如何发现 |
| --- | --- | --- |
| Trillium 显式路由，Leptos 负责渲染 | 一个操作一个可搜索的用例名，表单和管理 API 调用同一用例 | HTTP 测试对照路由、身份、目标组织和预期结果 |
| SQLx + 手写 SQL 迁移 | 查询与同名用例对应，提交离线查询元数据 | 编译验证固定查询的参数与返回列，真实 PostgreSQL 验证行权限和并发语义 |
| Rust 私有字段、不同权限类型、穷尽匹配 | 新状态或新操作在一个定义处声明，权限分支显式列举 | 编译器指出遗漏的分支，正反编译测试检查接口是否被放宽 |
| Tailwind + Basecoat + 本地组件 | 页面调用已有组件，通过枚举选择样式，主题值集中定义 | 生产 CSS 构建后验证状态样式、键盘操作和不同角色的页面 |

### 一条可复用的实现路径

以 `close_ticket` 作为贯穿各层的工单参考用例。保持同一业务词汇，按以下顺序定位。纯样式修改通常只触及 Web 层。

1. `web/src/tickets/close_ticket.rs` 解析路径和表单，向用例传递已验证的成员身份、工单 ID 与预期版本，将结果映射为 HTTP 响应。
2. `application/src/tickets/close_ticket.rs` 定义输入、所需权限、错误类型和原子操作要求。
3. `domain/src/tickets.rs` 定义状态转换和规则，用普通 Rust 测试覆盖合法与非法转换。
4. `postgres/src/tickets/close_ticket.rs` 在事务中读取最新权限、应用领域规则、更新版本和写审计。
5. `apps/server/tests/close_ticket.rs` 从真实 HTTP 入口验证结果和数据库副作用。

以上路径省略了库路径前的 `crates/`，描述目标分层。当前可从 [API](../crates/web/src/api.rs) 追踪到[队列授权与关单](../crates/application/src/operations.rs)、[状态转换](../crates/domain/src/tickets.rs)和[平台回推](../crates/connectors/src/lib.rs)。[工单数据库](workspace.md)通过组织修订号复核授权所用的状态，并在同一事务提交业务变化和审计。领域测试可独立运行。

### 代理上下文与反馈

- 根 `AGENTS.md` 在脚手架落地后只放可运行命令、目录导航、参考用例和关键限制。具体接口由代码和 rustdoc 描述，权限行为由测试矩阵表达。规则变动和对应实现一起提交。代理使用锁文件对应版本的文档。
- crate 名统一用 `ticket-*`。首个反馈用 `cargo test --locked -p ticket-domain`，权限接口用 `cargo test --locked -p ticket-application --doc`，关单集成测试用 `cargo test --locked -p ticket-web --test integrations admin_configures_chat_then_api_closes_and_revocation_takes_effect`。CI 和本地复用相同入口，失败信息给出用例、角色、组织和实际结果。
- 为每次并行运行分配隔离的临时数据库，迁移账号和受限应用账号分开。固定样例包含两个组织、同一用户在两边的不同角色、组织内未获队列权限的成员、无组织关系的平台管理员。测试数据使用虚构身份。代理读取的工单、附件、日志和报错按不可信输入处理，开发环境仅提供测试凭据。
- 让测试能单独发现错误。权限预期由独立样例给出，禁止调用被测权限函数生成预期结果。CI 对新增路由要求补齐允许和拒绝用例。权限、RLS、数据迁移、认证、CI、lint 豁免及其验收用例的变更要求独立审查。合并检查由受保护的配置执行。

### 如何判断选型是否继续适合

在首个可运行版本建立固定任务集。更换模型、框架大版本或每季度复测时，从同一提交的干净副本开始，统一工具权限、预算和初始数据。每个候选重复运行，保留独立的验收结果。先看安全回归，再看任务完成率、首次有效反馈耗时、修正轮数和人工复审成本。

| 代表任务 | 独立验收 |
| --- | --- |
| 增加工单优先级筛选 | 权限范围内的列表、计数、分页一致，切换组织无数据残留 |
| 新增重新开单 | 合法转换成功，越权拒绝，过期版本冲突，审计只写一次 |
| 调整组织管理员撤权流程 | 旧会话的下一次请求失去权限，并发操作保留至少一名管理员 |
| 调整状态标签和表单错误 | 复用共享组件，生产样式完整，键盘可操作，输入安全转义 |

若新的页面方案能在相同任务上稳定降低修改成本，并通过相同的授权和浏览器验收，再重新评审。当前没有针对这个项目的跨模型胜率数据。

参考 [编程代理的仓库设计实践](https://openai.com/index/harness-engineering/)、[仓库上下文文件实证研究](https://arxiv.org/abs/2602.11988)、[OWASP 授权回归测试](https://cheatsheetseries.owasp.org/cheatsheets/Authorization_Regression_Testing_Cheat_Sheet.html)。

## 选型与取舍

| 位置 | 首版选择 | 判断依据和代价 |
| --- | --- | --- |
| HTTP | Trillium 1.5、Trillium Router、Tokio | 使用显式方法和路径，统一限长解析和响应头，按路由验证会话、CSRF 与操作范围。 |
| 页面 | Leptos 0.8 正式版，服务端渲染 | 用 Rust 类型表达组件属性、操作和状态。首版按 HTML 表单设计，HTTP 处理器先取授权数据，组件同步渲染。 |
| 样式 | Tailwind CSS 4.3、Basecoat 1.4 Vega 纯 CSS、本地 Leptos 组件 | 采用 shadcn/ui 的语义变量和组件源码管理方式。独立 CLI 构建，显式扫描 Rust 视图目录，枚举映射到完整类名。核心流程可禁用脚本验收。 |
| 数据 | PostgreSQL、SQLx 0.9 | 试点使用参数绑定的 `query` 和 `query_as` 等接口，迁移作为表结构来源。通过受限角色和隔离数据库验证事务、组织隔离与审计。 |
| 登录 | 平台本地账号及 PostgreSQL 会话，组织使用试点会话 | 平台账号用 Argon2id 验证密码。生产计划接入 OIDC 和 MFA，自托管候选 Rauthy。组织、角色、邀请和工单权限由本系统维护。 |

自有应用逻辑用 Rust，样式、迁移和外部身份服务分别管理。Tailwind 是构建工具。首版不需要浏览器端 WASM。若新增实时队列或批量编辑，先在一个组件验证水合、包体、键盘交互和 CSP，再扩展范围。任何新增的 Leptos server function 都按独立 HTTP 端点登记和验权。Leptos 上游只为最新发布版提供安全更新，升级要跑完整回归。

参考 [Leptos SSR](https://book.leptos.dev/ssr/index.html)、[服务端函数](https://book.leptos.dev/server/25_server_functions.html)、[安全支持政策](https://github.com/leptos-rs/leptos/blob/main/SECURITY.md)、[Basecoat 构建](https://basecoatui.com/installation/)、[Tailwind 源码扫描](https://tailwindcss.com/docs/detecting-classes-in-source-files)、[SQLx 查询宏](https://docs.rs/sqlx/latest/sqlx/macro.query.html)。

按 [PostgreSQL 支持周期](https://www.postgresql.org/support/versioning/)，18 系列的维护期覆盖未来两年。以其为生产候选，同时用 19 系列验证迁移、SQLx 元数据、RLS、并发和备份恢复。应用部署只承诺已完成验收的数据库版本。

## Cargo workspace

```text
apps/server/             进程入口、配置、路由装配
crates/domain/           业务 ID、状态机、权限规则、领域错误
crates/application/      组织、成员和工单用例，定义需要原子完成的存储操作
crates/connectors/       平台长连接、状态回推和 GitHub Issue 同步
crates/postgres/         SQLx、事务和行级安全上下文
crates/postgres/migrations/  模型设置、平台管理员、平台会话与工单存储迁移
crates/postgres/seeds/   首位平台管理员初始化
crates/auth/             随机凭据、摘要及平台密码验证
crates/web/              Trillium 处理器、页面模型和 Leptos 页面
crates/web/src/ui/       Leptos 基础组件、表单控件、按钮和状态变体
crates/web/styles/       Tailwind 入口、语义主题、Basecoat Vega 子集和嵌入式 CSS 产物
tools/xtask/             Rust 验证命令、工作区规则、隔离数据库运行器
tests/postgres/          PostgreSQL 行级隔离、事务和并发契约
deploy/k3s/              单节点试点工作负载、镜像和数据库套接字配置
```

依赖方向由 Cargo 清单约束。箭头指向被依赖方。

```text
server → web, connectors, auth, application, postgres
connectors → application
web → application
postgres → application, domain, auth
application → domain, auth
auth → 身份协议和会话库
domain → 业务值类型所需的最小依赖
```

CI 解析 `cargo metadata --locked --format-version 1 --no-deps`，按上述方向校验 workspace 直接依赖，同时检查重命名依赖、构建依赖和条件依赖。领域层禁用 Web、数据库及异步运行时依赖。Web 层只接收用例返回的页面数据，连接池和数据库行类型留在存储层。平台、组织、工单先按模块划分，共用一个部署单元。通用按钮、表格、表单错误和状态样式放在 `web` 内，第二个应用出现时再提取共享 crate。[Cargo metadata](https://doc.rust-lang.org/cargo/commands/cargo-metadata.html)

由 `auth` 定义会话存取接口，`postgres` 实现，`server` 组装。会话中间件向请求注入 `auth` 签发的身份。应用层接收该身份并分别校验平台权限和组织成员关系，对外提供 `PlatformAdmin` 和 `OrgMember` 两种类型。字段私有，只有完成校验的代码可以构造，禁止从请求反序列化。创建组织要求 `&PlatformAdmin`，查询工单要求 `&OrgMember` 和 `TicketId`。调用者无法把裸 `OrgId` 或平台身份当成成员凭证传入。上下文只在当前请求有效，写入时仍在事务中复核最新权限。

## HTTP 入口与故障处理

- [服务装配](../apps/server/src/main.rs) 将响应策略、可信应用状态和 Trillium 路由放在同一处理链。响应钩子为页面、API、Webhook 和路由错误设置 CSP、禁用缓存等安全头。[请求解析](../crates/web/src/http.rs) 将管理 JSON 和组织表单限制在 8 KiB，GitHub 安装表单限制在 2 MiB。GitHub Webhook 限制在 1 MiB 并保留原始字节用于验签。中间件接口见 [Trillium Handler](https://docs.trillium.rs/trillium/trait.Handler.html)。
- `GET /auth/login` 启动 OIDC，`GET /auth/callback` 消费一次性登录状态，`POST /auth/logout` 校验 CSRF 并撤销会话。登录回调使用专属校验逻辑。平台、组织和邀请入口共用已验证身份，分别构建所需的权限上下文。
- 生产 HTTP 追踪只允许记录路由模板、方法、请求 ID、状态、耗时和稳定错误码。反向代理也须关闭原始查询串和敏感请求头记录。监控连接池等待、超时、拒绝、冲突和审计写失败次数。指标标签不含组织、用户和工单 ID。参见 [OWASP 日志实践](https://cheatsheetseries.owasp.org/cheatsheets/Logging_Cheat_Sheet.html)。
- 会话存储或授权查询不可用时拒绝受保护访问并返回 503。请求超时后不得推断事务已回滚。建组织用原请求标识查结果，关单重新读取资源版本。数据库迁移由单独部署步骤执行，服务账号无 DDL 权限。就绪检查验证可连接且迁移版本兼容，存活检查不返回依赖细节。

## 身份与授权

以下为建议的最小权限默认值。允许一人加入多组织、每组织多名管理员。组织管理与工单处理分别授予权限。

| 身份 | 授权范围 |
| --- | --- |
| 平台超级管理员 | 创建组织、指定首任管理员、查看开通状态。平台角色本身没有组织工单读取权。 |
| 组织管理员 | 查看本组织全部工单，维护项目、成员邀请、撤权、组织角色和设置。需要处理工单时另授处理权限，禁止自行提权。 |
| 工单处理人 | 在授权队列查看、指派和流转工单。 |
| 普通成员 | 建单，查看或评论自己提交或明确获准参与的工单。 |
| 聊天成员 | 在已绑定的会话内按项目授予提出人、审查人、执行人和完成通知人。无项目队列只允许建单与本人查询。 |
| 组织管理 Token | 在授权队列内管理机器人、普通成员和非项目工单。项目 Token 只允许指定项目的建单或查询。禁止授予角色或签发凭据。 |

首位平台管理员由部署方通过[本地账号 seed](workflows.md#初始化首位平台超级管理员)创建，使用带随机盐的 Argon2id 密码哈希。平台角色单独存储，组织角色编辑接口只接受组织角色枚举。生产登录仍计划校验 MFA，OIDC 接入使用授权码流程、PKCE S256、一次性 state 和 nonce，固定可信 issuer 与回调地址，校验签名、算法、受众、有效期和 nonce。服务端 HTTP 客户端关闭自动重定向。

[Better Auth](https://better-auth.com/docs/introduction) 的 [Organization 插件](https://better-auth.com/docs/plugins/organization) 可参考其邀请、成员与团队概念。直接采用会引入 TypeScript 服务与额外的权限数据归属问题。本方案把登录、MFA 和账号恢复交给 OIDC 提供方，本地保留唯一的组织权限来源。接入时按提供方文档配置可信 MFA 声明和有效时长，缺少可靠证明时禁止管理操作。

浏览器持有 `__Host-` 前缀的随机会话 Cookie，设置 Secure、HttpOnly、SameSite=Lax、Path=/，省略 Domain。登录和提权时更换会话 ID，退出时在服务端撤销。按顶层 GET 回调设计。业务写入校验 CSRF token 和请求来源。会话只标识用户，每次请求从本地授权数据读取当前权限。跨标签页切换组织时，以请求路径指定目标，服务端重新核验。用户内容按文本转义，禁止把工单正文传给 `inner_html`。

开通组织时，同一事务创建待激活组织、绑定目标身份的一次性限时邀请以及平台审计记录。受邀人完成身份验证并主动接受后，同一事务消费邀请、授予组织管理员权限并启用组织。邀请链接的 GET 仅显示确认页。移除、停用或降级管理员都先锁定同一组织行，锁定后再检查操作者和剩余有效管理员，保证已启用组织至少有一名管理员。

参见 [OIDC Core](https://openid.net/specs/openid-connect-core-1_0.html#ClaimStability)、[RFC 9700](https://www.rfc-editor.org/rfc/rfc9700.html)、[OWASP 会话管理](https://cheatsheetseries.owasp.org/cheatsheets/Session_Management_Cheat_Sheet.html)、[OWASP 授权](https://cheatsheetseries.owasp.org/cheatsheets/Authorization_Cheat_Sheet.html)。

## 组织隔离与事务

- 全局表保存用户、外部身份、平台角色和组织目录。成员关系使用 `(org_id, user_id)` 唯一键。组织角色按成员关系分配。工单在组织内有唯一编号。评论和附件通过 `(org_id, ticket_id)` 复合外键引用工单，受理人通过该组织的成员关系引用。历史成员用停用状态保留。
- 将组织路径解析、成员校验和业务访问分成两个权限范围。先用只允许查询本人关系的入口解析有效成员身份，得到经校验的组织 ID。业务表启用并强制 PostgreSQL RLS，读写策略分别覆盖 `USING` 和 `WITH CHECK`。运行角色既非表所有者，也无超级用户、`BYPASSRLS`、DDL、TRUNCATE 权限。平台开通使用仅具备开通所需权限的入口。
- 组织事务开始时用参数化 `set_config('app.org_id', $1, true)` 在当前事务设置上下文。策略对缺失、空值默认拒绝。所有业务查询使用同一事务连接并显式限定组织。RLS 防范遗漏过滤条件，应用仍须验证上下文来源及对象权限。唯一约束和外键检查可绕过 RLS，对外统一处理跨组织错误。
- 列表、计数、搜索、导出在查询阶段限制可见范围。附件私有存储，下载前重新检查所属工单权限。后台任务显式携带组织及执行身份。运行日志排除 Cookie、令牌、授权码和正文。

以关单为例，服务端先校验会话和 CSRF。应用用例要求在事务内确认有效成员、队列权限和允许的状态转换。对影响授权的成员记录加共享锁，撤权也锁同一记录并遵循统一顺序。存储层按组织、工单、队列、当前状态和预期版本条件更新。成功时版本递增并写审计，一起提交。资源不可见返回 404，可见但无操作权限返回 403，有操作权限但版本冲突返回 409，审计写入失败回滚业务操作。

参见 [多租户安全](https://cheatsheetseries.owasp.org/cheatsheets/Multi_Tenant_Security_Cheat_Sheet.html)、[PostgreSQL RLS](https://www.postgresql.org/docs/current/ddl-rowsecurity.html)、[事务局部设置](https://www.postgresql.org/docs/current/sql-set.html)、[行锁](https://www.postgresql.org/docs/current/explicit-locking.html)。

## Rust 强制规则

使用 Edition 2024、虚拟工作区和 resolver 3，提交根 `Cargo.lock`。生效配置以[工作区清单](../Cargo.toml)为准，成员清单可参考[领域 crate](../crates/domain/Cargo.toml)。

工作区和开发工具链统一使用 Rust 1.100.1。CI 从 Cargo 元数据读取唯一的最低支持版本（MSRV），用该版本检查所有成员与目标。提高 MSRV 时，同步更新根清单、`rust-toolchain.toml`、CI 与开发环境说明。参见 [Cargo 的 rust-version 约定](https://doc.rust-lang.org/cargo/reference/rust-version.html)。

每个成员都要继承以下配置。

```toml
[package]
edition.workspace = true
rust-version.workspace = true
publish.workspace = true

[lints]
workspace = true
```

1. 自有代码全面禁止 `unsafe`，覆盖库、二进制、构建脚本、测试和示例。CI 解析 Cargo 识别的每个工作区成员清单确认继承。审查时还需留意未纳入工作区的 crate。拒绝擅自改变 lint 等级、编译包装器或使用 `--cap-lints` 降级。外部依赖、宏和构建脚本另行审查。
2. 生产路径用 `Result` 和类型化错误。禁止手写 `unwrap`、`expect`、`panic!`、`todo!`、`unimplemented!`、`dbg!`。测试优先使用断言与返回 `Result`。确需放宽的非安全 Clippy 规则使用最小范围的 `#[expect(..., reason = "...")]` 并审查原因。禁止文件级批量豁免。
3. 对用户输入用 `TryFrom` 校验，ID 用独立类型，角色和状态用枚举。外部数据优先用 `.get()`、受检算术和显式错误处理。Clippy 只检查特定写法，仍需测试越界、溢出、解析、异常依赖响应和并发。
4. 数据库记录和密钥类型不直接序列化到页面。日志字段使用允许列表。异步任务显式处理完成、失败和取消，禁止跨网络等待持有同步锁。

参见 [Cargo 继承规则](https://doc.rust-lang.org/cargo/reference/workspaces.html#the-lints-table)、[rustc lint 等级](https://doc.rust-lang.org/rustc/lints/levels.html)、[Clippy 规则组](https://doc.rust-lang.org/clippy/lints.html)、[Cargo 构建配置](https://doc.rust-lang.org/cargo/reference/profiles.html)。

### Rust API 评审

以 [Rust API Guidelines](https://rust-lang.github.io/api-guidelines/checklist.html) 为审查依据。参考 [Cargo](https://github.com/rust-lang/cargo/blob/master/Cargo.toml) 和 [rust-analyzer](https://github.com/rust-lang/rust-analyzer/blob/master/Cargo.toml) 在工作区集中管理 lint 的实践。下表中具体的禁用项和类型约定属于本项目决策。

| 检查点 | 项目做法 | 验证方式 |
| --- | --- | --- |
| 类型与转换 | 用[独立类型](https://rust-lang.github.io/api-guidelines/type-safety.html)表示正数版本。外部整数先经 [`TryFrom`](https://doc.rust-lang.org/std/convert/trait.TryFrom.html) 校验。不得用强制转换静默截断版本和 ID。 | 边界测试、错误类型编译反例、Clippy 转换检查 |
| 所有权 | 只读访问使用借用，变更需要独占借用。小型值如 `TicketVersion` 可复制。可变的 `TicketState` 只在测试需要对照变更前后时显式复制。 | 编译器检查借用，审查额外分配与快照用途 |
| 错误契约 | 业务失败用可匹配的枚举或结构体，实现 [`Error`](https://doc.rust-lang.org/std/error/trait.Error.html)。CLI 在边界追加诊断上下文。领域层不包含 HTTP 状态码或数据库错误文本。 | 正向文档示例使用 `?` 传播错误，测试断言具体变体及失败后状态 |
| 可见性与文档 | 默认私有，用最小可见范围共享。公开 API 说明行为、边界和可能失败的条件。公开的可失败函数写 `# Errors`。 | `missing_docs`、`unreachable_pub`、[rustdoc 链接检查](https://doc.rust-lang.org/rustdoc/lints.html)和文档测试 |

### 约束验证记录

迁移前的验证使用 Rust 1.92.0 和独立的最小 workspace。当前工作区通过 `cargo verify fast` 在固定工具链上执行 Clippy 和编译反例。

| 用例 | 实测结果 |
| --- | --- |
| 安全代码及集成测试 | 通过 |
| 自有 unsafe 函数、代码块、集成测试和 build.rs 中的 unsafe | 编译失败 |
| 局部 allow(unsafe_code) | 编译失败，E0453 |
| 成员漏写 lint 继承 | 普通检查放行，额外的 Clippy `-F unsafe-code` 拦截 |
| 特性开关内的违规代码 | 默认检查放行，启用该特性后拦截 |
| unwrap 和用 let _ 丢弃 Result | Clippy 拦截 |
| 外部依赖提供的宏内部包含 unsafe | 调用方的 forbid 和 Clippy 均放行该样例 |

另用最小示例验证权限接口。一个 `no_run` 示例要求管理员可以调用创建组织接口，两个 `compile_fail` 示例要求普通成员不能调用、外部调用者不能直接构造管理员。初始 3 项通过。将参数放宽为泛型并公开管理员字段后，代码仍可构建，两个反向测试均按预期报错。把反向样例与使用同一接口的正向样例配对，降低因导入错误或接口改名而误判的风险。实际身份是否有效、撤权是否及时仍由集成测试验证。[rustdoc 测试](https://doc.rust-lang.org/rustdoc/write-documentation/documentation-tests.html)

### 合并和发布条件

本地执行 `cargo verify`。[GitHub Actions](../.github/workflows/verify.yml) 将快速检查和数据库测试分开运行，并配置 release 构建、公告检查和定时覆盖率报告。模型配置已接入 SQLx 参数绑定查询，由数据库作业验证真实迁移和读写。实际测试范围及后续扩展见[自动化测试](testing.md)。以下为完整应用的发布目标。

- CI 单独验证工具链、成员继承和依赖方向。默认配置、实际发布配置、受支持的可选特性分开检查。覆盖部署目标和 release 专属代码。增加浏览器构建时，单独检查 WASM 目标和依赖树。静态检查和单元测试离线读取提交的 SQLx 元数据，SQLx 校验使用迁移后的临时 PostgreSQL。
- 当前 CI 配置用 [cargo-audit](https://github.com/RustSec/rustsec/tree/main/cargo-audit) 检查公告。后续用 [cargo-deny](https://embarkstudios.github.io/cargo-deny/) 管理来源和许可证，必要时用 [cargo-vet](https://mozilla.github.io/cargo-vet/) 记录人工审查。复核锁文件、新增过程宏及构建脚本。安全例外须有受影响路径分析、责任人和到期时间。
- 使用真实 PostgreSQL 和受限运行角色验证跨组织读写、缺失上下文、连接池复用、跨租户外键、同一账号多组织不同角色、超级管理员无工单权限、撤权后旧会话、并发移除最后管理员、邀请重放、并发关单以及审计失败回滚。
- 以 [OWASP ASVS 5.0 Level 2](https://asvs.owasp.org/) 为首版安全验收目标，为适用条款记录测试或审查证据。浏览器验证禁用脚本后的核心流程、键盘焦点、表单错误、租户标识和生产 CSS。

## 落地前必须验证的两项兼容性

1. 模型配置使用 SQLx 0.9。升级时，按实际锁文件复测工作区最低版本及日常工具链。参见 [SQLx 清单](https://docs.rs/crate/sqlx/latest/source/Cargo.toml)、[Rust 发布记录](https://doc.rust-lang.org/releases.html)。
2. 通用 OIDC 候选 `openidconnect 4.1.0` 要求 `rsa ^0.9.2`，RustSec 公告的修补范围从 0.10.0 开始。该公告涉及 RSA 私钥运算，单纯公钥验签不能据此判定为可利用。确定客户端前检查实际锁文件和密钥用途，优先选择已消除该依赖问题的版本。若只接 Rauthy，可单独验证其专用客户端。发布前需完成公告处置和登录、密钥轮换、注销联调。参见 [OIDC 依赖](https://docs.rs/crate/openidconnect/latest)、[RustSec 公告](https://rustsec.org/advisories/RUSTSEC-2023-0071.html)、[Rauthy 客户端](https://docs.rs/rauthy-client/latest/rauthy_client/)。
