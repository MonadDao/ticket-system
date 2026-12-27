# 工单数据库

网页、管理 API、聊天机器人和 GitHub 后台任务共享同一个组织工作区。正常启动时必须提供 `TICKET_WORKSPACE_DATABASE_URL_FILE`。缺少文件、数据库不可用、权限不合规或存量数据校验失败时，服务拒绝启动。单独运行模型初始化或平台密码哈希命令无需连接工单库。

## 部署

1. 在专用工单数据库创建无登录组 `ticket_workspace_app`。部署账号在事务中应用[工单迁移](../crates/postgres/migrations/0004_workspace.sql)，建表账号与运行账号分离。
2. 单独创建登录账号并授予该组及工单库的 CONNECT 权限。禁止赋予超级用户、建库、建角色、复制或绕过 RLS 的权限。不得继承表属主、平台登录或模型存储角色。使用部署环境的凭据管理流程设置登录凭据。
3. 用权限为 `0600` 或 `0400` 的私有文件提供完整 PostgreSQL URL。Unix Socket 模式在 URL 查询串使用 `host=/run/ticket-system-postgres`。TCP 使用完整 TLS 验证。只在环境变量中传文件路径，见 [K3s 配置](../deploy/k3s/workload.yaml)。
4. 首次启动按可信配置中的组织编号和队列初始化。再次启动对照原组织和队列集合恢复数据。不要复用组织编号，队列集合有变更时先做受控的数据迁移。旧内存版本没有导出接口，切换前须确认旧数据的处理方式。

## 写入与恢复

| 表 | 持久内容 |
| --- | --- |
| `ticket_workspace.organizations` | 组织修订号及带格式版本的 JSONB，含队列、群绑定、成员、项目、角色、Token 校验摘要及有效期、撤权、去重回执、关联版本和待发通知 |
| `ticket_workspace.tickets` | 每张工单一行，保留状态、版本、参与人、仓库标识、Issue 及同步阶段 |
| `ticket_workspace.relations` | 每对工单按小编号在前存一条记录，两个复合外键约束同一组织 |
| `ticket_workspace.audit` | 每次提交按修订号和顺序追加操作元数据，服务账号无权读取或改写历史 |

[工作区入口](../crates/application/src/persistence.rs)在进程中保留组织工作集。成功读取前校验数据库修订号，写入通过[存储适配器](../crates/postgres/src/workspace.rs)在同一事务内核对修订号、更新业务记录和追加审计。每个事务在当前连接设置组织上下文，四张表都强制启用 RLS。冲突写入不会覆盖其他提交。写入结果无法确认时停止使用该组织的工作集，排查数据库后重新启动，从已提交的数据恢复。通过原请求标识查询或重投建单，避免生成新的工单。

重启会重新签发组织管理员试点会话。旧浏览器会话、群识别候选、在线状态、连接计数和 GitHub 安装授权不从工单库恢复。机器人凭据由宿主提供，是否自动连接取决于 `auto_start_bots`。重新授权 GitHub 后才可继续处理受限仓库。中断的 Issue 查找或创建转人工核实。平台送达确认可能丢失，通知可能重发。

当前按组织生成完整写入快照，数据库只更新发生变化的工单和关联。部署保持单实例，使用 Recreate 更新。大组织的写入成本、通知的跨进程领取和多副本缓存同步仍需单独验证。运行 `cargo verify db` 可在隔离集群复现[重启与并发](../apps/server/src/tests/workspace_restart.rs)、[审计失败回滚](../apps/server/src/tests/workspace_rollback.rs)和[跨组织隔离](../tests/postgres/workspace_isolation.sql)。
