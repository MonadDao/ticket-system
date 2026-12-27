# 组织开通与工单流程

[架构提案](architecture.md) 的实施设计。平台管理员可登录并查看组织目录。[机器人和管理 API](integrations.md) 与[组织首页](projects.md#组织首页)共用 [PostgreSQL 工单存储](workspace.md)。正式成员登录、组织开通和独立详情页仍在规划。回归见[自动化测试](testing.md)。

## 首版业务假设

- 一名用户可以加入多个组织。一个已启用组织可以有多位管理员，至少保留一位有效管理员。组织管理、队列处理、普通成员的本人访问权限分别计算。
- 平台超级管理员使用已绑定的账号开通组织，可以查看开通结果。平台角色不隐含组织成员身份。组织管理员如果也要处理队列，需要由另一名有权操作者授权，禁止自行增加权限。
- 首任管理员先登录一次，建立由 `(issuer, subject)` 唯一识别的本地账号。无组织账号只能访问自己的账号和邀请。平台管理员通过准确账号标识指定受邀人。首版用站内邀请，链接只定位记录，不能凭链接领取角色。暂不支持仅凭邮箱邀请未注册人。
- [项目工单](projects.md) 审查通过后进入执行中，绑定仓库的开发项目须先经过待关联 Issue 阶段。驳回直接终止。多个项目可共用队列，角色逐项目授予。普通队列保留 `Open` 和 `Closed` 两个状态，只有非项目工单可直接关单。

## HTTP 契约

| 已实现入口 | 必要条件和结果 |
| --- | --- |
| `GET /o/{org}`、`GET /o/{org}/tickets` | 组织管理员查看本组织全部工单，成员仅查看参与的工单。支持项目与状态筛选，`?ticket=12` 展开可见的 #12 和相关任务。 |
| `POST /o/{org}/tickets/{id}/relations` | 组织管理员添加或解除[任务关联](projects.md#任务关联)。校验来源、会话、CSRF、两端工单及关联版本，成功后 303 返回展开的工单。 |
| `POST /o/{org}/tickets/{id}/decision` | 成员审查、驳回或完成。复核项目角色、工单版本与指派配置版本。成功后 303 到首页对应工单。 |
| `GET /o/{org}/settings/integrations`、`POST /o/{org}/settings/integrations` | 本组织管理员配置项目、群、成员和管理 Token。 |
| `GET /o/{org}/settings/integrations/api`、`GET /o/{org}/settings/integrations/api/openapi.json` | 本组织管理员查看管理 API 文档或下载 OpenAPI JSON。 |
| `GET /o/{org}/sign-in`、`POST /o/{org}/sign-in` | 仅为显式启用的本机试点交换私有的一次性组织会话码。 |
| `GET /platform/login`、`POST /platform/login`、`POST /platform/logout`、`GET /platform/organizations` | 可选的试点平台密码登录与组织目录，使用独立的平台会话。 |
| [GitHub 授权与 Webhook](github.md) | 由组织管理员发起授权，GitHub Webhook 通过签名校验后处理撤权。 |
| [管理 API](integrations.md#http-接口) | 依据管理 Token 的组织、队列和显式权限执行操作。 |

### 规划中的入口

| 入口 | 用例 | 必要条件和结果 |
| --- | --- | --- |
| `GET /platform/organizations/new` | `new_organization` | 平台管理员且已满足 MFA。只返回开通所需的表单数据。 |
| `POST /platform/organizations` | `create_organization` | 平台管理员，接收名称、目标账号 ID 与请求标识。成功后 303 到开通详情。 |
| `GET /platform/organizations/{org_id}` | `get_provisioning` | 平台管理员，只见开通状态。 |
| `POST /platform/organizations/{org_id}/invitation/replace` | `replace_invitation` | 仅待激活的组织可操作。锁定组织，废止旧邀请并签发新邀请，记录变更。 |
| `GET /me/invitations`、`GET /me/invitations/{id}` | `list_invitations`、`show_invitation` | 仅展示本人的邀请。预览或刷新不会激活组织。 |
| `POST /me/invitations/{id}/accept` | `accept_invitation` | 目标账号完成 MFA 并主动确认。成功后 303 到新组织首页。 |
| `GET /o/{org_id}/members` | `list_members` | 成员目录管理页要求本组织管理员。 |
| `POST /o/{org_id}/members/{user_id}/revoke-admin` | `revoke_admin` | 本组织管理员，撤销后仍有有效管理员。 |
| `POST /o/{org_id}/tickets` | `create_ticket` | 服务端填写提交人并校验目标队列是否接受该成员提交。 |
| `GET /o/{org_id}/tickets/{ticket_id}` | `get_ticket` | 检查工单归属及对象可见性。只返回允许的字段与可执行操作。 |
| `POST /o/{org_id}/tickets/{ticket_id}/close` | `close_ticket` | 有该队列处理权，工单为打开状态且预期版本相符。成功后 303 到详情。 |

浏览器业务 POST 均需要有效会话、来源和 CSRF 校验。表单使用明确的输入类型，拒绝未知字段。路径指定目标组织，服务端解析成员资格，禁止表单覆盖操作者、组织、角色或授权结果。当前未登录的页面 GET 返回 401，接入登录服务后将进入登录流程，过期会话的业务 POST 返回 401，禁止登录后自动重放。管理 API 仅接受 Bearer 凭据，平台消息只接受经过认证的连接，三者不互相回退。

已认证但不能访问平台功能或对可见对象无操作权时返回 403。组织或对象不可见时统一返回 404。表单字段错误返回 422 并保留可安全回显的输入。对仍有操作权的用户，过期版本或违反业务约束返回 409。错误响应不含原始 SQL、凭证、他组织标识和内部堆栈。

## 数据归属与约束

以下列出实现需要保留的关键列与约束。全局账号与业务记录通过稳定的内部 ID 关联，身份提供方返回的邮箱只用于展示和联系。

| 范围 | 关系 | 不变量 |
| --- | --- | --- |
| 身份 | `users`、`external_identities`、`sessions` | 外部身份唯一键为 `(issuer, subject)`。会话可单独撤销，不缓存组织角色。 |
| 平台 | `platform_admins`、`organizations`、`provisioning_requests` | 组织状态为 `Pending` 或 `Active`。请求唯一键为 `(actor_id, request_id)`，保存规范化输入摘要及结果 ID。 |
| 首次激活 | `bootstrap_invitations` | 关联组织和目标账号，保存有效期、消费和作废时间。对未消费且未作废的邀请按组织建部分唯一索引。重发前显式作废旧记录，包括已过期记录。 |
| 组织 | `memberships`、`org_admins` | 成员主键 `(org_id, user_id)`，管理员引用同一复合键。停用保留历史关系。角色生效要求账号、组织和成员均有效。 |
| 队列 | `queues`、`queue_grants` | 队列唯一键 `(org_id, queue_id)`。授权同时引用同组织的队列和成员，禁止跨组织指派。 |
| 工单 | `tickets`、`ticket_participants` | 主键 `(org_id, ticket_id)`，另设组织内唯一展示编号。提交人、队列、参与人均使用带组织的复合外键。版本为正 `bigint`，从 1 开始，每次变更递增。 |
| 审计 | `platform_events`、`org_events` | 分别记录操作者、动作、目标、请求 ID、时间和必要的变更摘要。运行账号无更新和删除权限，禁止附带正文、令牌和完整表单。 |

应用按用途持有开通、会话和组织业务的受限存储接口。开通入口只能执行指定的组织和首任管理员操作，不授予其工单读取权。对尚无成员身份的用户，使用按本人身份查询和领取邀请的独立入口，不能通过临时伪造 `OrgMember` 绕过检查。迁移账号不进入运行时。

### 初始化首位平台超级管理员

先确认 PostgreSQL 集群中已创建无登录角色 `ticket_model_app`。即使试点未启用模型设置，平台管理员和会话迁移也会显式撤销该角色的访问权。新集群可由部署方执行 `CREATE ROLE ticket_model_app NOLOGIN`。已有该角色时直接复用。

由迁移账号在事务中应用[平台管理员迁移](../crates/postgres/migrations/0002_platform_admin.sql)后，用本地账号引导首位超管。部署方生成独立的随机初始密码，写入仅本人可读的私有文件。哈希命令读取该文件，生成带随机盐的 Argon2id 哈希。数据库只保存用户名和哈希。

用部署账号连接工单系统数据库。设好 `TICKET_PLATFORM_ADMIN_PASSWORD_FILE` 后，使用以下方式将哈希直接交给 seed。

```sh
admin_hash=$(cargo run --quiet --locked -p ticket-server -- --hash-platform-admin-password) &&
  TICKET_PLATFORM_ADMIN_USERNAME=admin TICKET_PLATFORM_ADMIN_HASH="$admin_hash" \
  psql -X -f crates/postgres/seeds/first_platform_admin.sql
unset admin_hash
```

Seed 将账号与审计写入同一事务。相同用户名重复执行保留原密码。其他用户名或已撤销的授权会拒绝重新 seed。运行模型的数据库角色无权读取或写入平台账号。

### 平台网页登录

1. 部署方创建 `ticket_platform_web` 无登录角色。创建专用登录角色继承它，禁止继承数据库所有者和 `ticket_model_app`。由迁移账号在事务内应用[平台会话迁移](../crates/postgres/migrations/0003_platform_sessions.sql)。
2. 在私有文件中提供平台专用连接串，以 `TICKET_PLATFORM_DATABASE_URL_FILE` 指定路径。通过与 `origin` 一致的可信 HTTPS 入口打开 `/platform/login`，使用已 seed 的用户名和密码进入组织目录。
3. 平台会话有效期 30 分钟，使用独立的 `__Host-ticket-platform` Cookie。退出、修改账号凭据或撤权使旧会话失效。每个试点进程每分钟最多处理 12 次登录尝试，同时最多执行 2 次密码校验。

试点目录列出已配置的组织编号和名称。生产 MFA、组织开通和首任管理员邀请仍待接入。

### 路径一 · 从开通到生效

1. `create_organization` 在事务中重新确认平台资格和目标账号。先占用请求唯一键。同一操作者、相同标识和相同输入返回原组织。相同标识换目标或名称返回 409。创建待激活组织、首任邀请和平台审计，全部成功才提交。
2. `accept_invitation` 只从当前登录账号可见的邀请解析组织。按组织、邀请的顺序加排他行锁，再检查目标、MFA、组织状态、到期时间和消费状态。消费邀请、写成员与管理员、启用组织、写审计在同一事务完成。任一失败全部回滚。并发重发和接受共用相同的锁顺序，旧邀请不得激活第二次。
3. 接受后轮换会话，旧会话不得继承新增的管理权。设计实现时在同一事务撤销旧会话或提升账号会话版本，要求重新完成绑定新版本的认证。若响应丢失，重新登录可从组织列表恢复，不能再靠邀请提权。
4. `revoke_admin`、成员停用和退出组织共用同一组织行锁。采用 [READ COMMITTED](https://www.postgresql.org/docs/current/transaction-iso.html) 时，先单独执行 `SELECT … FOR UPDATE` 锁定组织，再用下一条语句获取新快照，复核操作者和剩余有效管理员数。影响多个组织的账号停用按组织 ID 排序加锁。获知外部身份服务强制停用唯一管理员时，撤销本地会话，冻结该组织的管理操作并触发人工恢复。接入前确认停用事件如何同步及最长延迟。恢复流程必须另行审查与审计，不授予平台通用工单读取权。

### 路径二 · 从列表到关单

表单中的版本号先通过 [`TicketVersion::try_from`](../crates/domain/src/tickets.rs) 校验。零、负数或不能解析为 `i64` 的值属于字段错误，返回 422。已授权用户提交的有效版本与当前记录不符时返回 409。读取数据库时若发现非法版本，应报告内部数据异常并停止变更。

1. `web` 解析路径与输入。应用层验证用户和成员关系，再按操作和资源授权。列表与计数在数据库使用相同的可见范围。分页以 `(updated_at, ticket_id)` 为稳定排序键，游标校验组织、排序与筛选条件。每页重新授权。
2. `application` 定义一次完整关单的原子操作。存储实现开启事务，在同一连接以参数化的 `set_config('app.org_id', $1, true)` 绑定已验证的组织，事务内复查会话、组织、成员和队列授权。按一致顺序锁定影响授权的记录，最后锁定工单。若队列在锁定前变化，放弃旧授权并重新校验。
3. 领域层判断状态转换。持有权限时，按组织、工单 ID、队列、原状态、预期版本做条件更新，递增版本并写组织审计。更新行数必须等于一。竞争失败不追加成功事件，审计失败回滚。先提交再发出重定向，不在事务内调用外部服务。
4. 撤权方按相同顺序取得冲突锁。撤权先提交则旧请求必须被拒绝。关单先取得必要锁则可先完成，审计保留两次操作的顺序。禁止先放行操作，再用后台任务补权限检查。

### PostgreSQL 的第二道防线

对工单等业务表启用 `ENABLE ROW LEVEL SECURITY` 与 `FORCE ROW LEVEL SECURITY`。受限运行角色不能拥有表、绕过 RLS 或修改策略。下例表达同一组织内的读写边界。对象可见性仍由授权用例和查询条件限制。

```sql
CREATE POLICY ticket_org ON tickets FOR ALL TO ticket_app
USING (org_id = NULLIF(current_setting('app.org_id', true), '')::uuid)
WITH CHECK (org_id = NULLIF(current_setting('app.org_id', true), '')::uuid);
```

缺失或空上下文不能匹配任何组织。自定义设置可以由具备 SQL 执行能力的角色改变，不能把设置值本身视为身份证明。所有请求值需要绑定参数，用户不能提供任意 SQL 或数据库连接。另见 [PostgreSQL 行策略](https://www.postgresql.org/docs/current/ddl-rowsecurity.html)、[配置函数](https://www.postgresql.org/docs/current/functions-admin.html)、[复合外键](https://www.postgresql.org/docs/current/ddl-constraints.html)、[并发行锁](https://www.postgresql.org/docs/current/explicit-locking.html)。

### 已验证的数据库行为

- 在独立 PostgreSQL 14.18 和 15.13 临时实例，用两张样例表、两个组织和非所有者角色验证了无上下文读不到数据、A 只能读 A、越界更新影响零行、跨组织插入及换租户被拒、复合外键拒绝错误归属。用同一连接提交、切换组织再回滚，两次事务结束后均读不到业务数据。
- 在 15.13 用两个 `pgbench` 客户端同时尝试各自撤销自己的管理员角色。起初两位管理员，组织行加锁后再按剩余人数条件删除，最终保留一位。两个客户端随后用同一版本尝试关闭同一工单，条件更新的返回行驱动审计插入，最终版本只增加一次，只有一条事件。
- 实验使用本机已有版本和简化表，未覆盖所有并发顺序。正式验收需在目标版本上用真实迁移、SQLx 连接池、受限角色及 HTTP 入口复测。

## 实施顺序与完成条件

| 阶段 | 验收结果 |
| --- | --- |
| 1 · 工程与登录 | 锁定兼容工具链，完成 OIDC 依赖审查。CI 能拒绝漏继承 lint、跨层依赖和自有 unsafe。验证登录、退出、MFA 及无组织账号。 |
| 2 · 组织开通 | 两个组织同时开通。重复提交不重复建组织，邀请被错误用户访问、过期、重发、并发接受均可验证。平台身份无法读取工单。 |
| 3 · 首个工单闭环 | 组织配置机器人与聊天成员，按队列签发 Token。用专用测试群验证 @建单、进度查询、管理 API 关单和原群通知。覆盖跨平台同 ID、重复投递、撤权、令牌过期、推送失败恢复、无脚本表单与审计回滚。 |
| 4 · 上线前 | 补齐组织内成员邀请、角色授予和队列管理用例，移除对夹具的依赖。用真实连接池测试并发撤权、并发关单和最后管理员保护。演练恢复、迁移、备份还原及审计检索。 |

每一阶段的安全回归均是下一阶段的前置检查。试验性的交互和框架升级按相同验收路径独立评估。
