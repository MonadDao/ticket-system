# 单节点 K3s 试点

[工作负载](workload.yaml)在 `ticket-system` 命名空间运行一份应用。网页监听 Pod 内的 `127.0.0.1:35127`，通过受信任的 HTTPS 代理和 Kubernetes 端口转发访问。企业微信机器人从应用直接连接企微的官方长连接地址。

在 Linux amd64 的 Ubuntu 22.04 构建环境执行 `cargo build --locked --release -p ticket-server`。以 [Dockerfile](Dockerfile) 和生成的 `ticket-server` 二进制为镜像上下文构建 `localhost/ticket-system:trial`。用 `docker save localhost/ticket-system:trial | k3s ctr images import -` 导入本节点，然后用 `k3s kubectl apply -f deploy/k3s/workload.yaml` 部署。更新时为新镜像使用新标签并更新 Deployment 引用。

发布前在开发机或 CI 按[组件文档](../../docs/web.md#构建与发布)执行 `cargo verify styles-check`。同步构建源码时保留 `crates/web/styles/generated/workspace.css`，Rust 将其嵌入服务。镜像无需 Tailwind CLI 或单独的静态目录。切换后检查登录页和它引用的 `/assets/workspace-<sha256>.css` 均返回 200，核对样式摘要与发布产物一致。

在节点的 `/var/lib/ticket-system/credentials` 安装私有配置、三个独立的受限数据库连接串（[工单](../../docs/workspace.md)、模型和平台登录）、现有模型加密密钥和机器人凭据。目录权限为 `0700`，文件为 `0600`，属主为 `10001:10001`。所需文件名见 [Deployment](workload.yaml)。服务配置使用 [机器人部署文档](../../docs/bots.md)中的格式，设置 `listen` 为 `127.0.0.1:35127`，为需要随服务启动的组织设置 `auto_start_bots`。连接串的 Unix Socket 目录为 `/run/ticket-system-postgres`。

在节点预留 UID 和 GID `10001`，创建同编号的 `ticket-system` 服务用户和组。服务用户使用 `/usr/sbin/nologin`。在 `/etc/ticket-system-postgres.env` 设置 `POSTGRES_UPSTREAM`，值为同节点的共享 PostgreSQL 私有地址及端口。通过 Docker 任务的实际地址确认目标实例。Docker 任务重新分配地址时，更新该值并重启转发服务。

将 [Socket 单元](ticket-system-postgres.socket)和[转发服务单元](ticket-system-postgres.service)安装到 `/etc/systemd/system` 后，运行 `systemctl daemon-reload` 和 `systemctl enable --now ticket-system-postgres.socket`。Unix Socket 只对应用 UID 开放，后端使用现有的受限 PostgreSQL 角色。

工单服务通过 `TICKET_WORKSPACE_DATABASE_URL_FILE` 读取私有目录中的 `workspace-database-url`。Pod 重建时从 PostgreSQL 恢复群绑定、项目、成员、工单、关联、管理 Token 摘要、去重记录和待发通知。服务按启动配置建立机器人连接，重新签发组织管理员交接会话。模型、平台管理员和平台会话使用各自的数据库角色。
