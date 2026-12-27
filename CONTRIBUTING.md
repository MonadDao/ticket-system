# 工单系统协作规范

日常修改先读 [AGENTS.md](AGENTS.md) 和相关用例。按[测试说明](docs/testing.md)运行受影响的测试，提交前运行 `cargo verify`。修改脚本、验证工具或 GitHub 工作流时，另运行 `cargo verify scripts`。修改页面、组件或主题时，按[组件文档](docs/web.md)准备 Tailwind CLI，运行 `cargo verify styles` 和 `cargo verify styles-check`，将样式产物随源码一起提交。

## 脚本

| 任务 | 放置位置 | 约束 |
| --- | --- | --- |
| 可复用的构建、检查或测试步骤 | [tools/xtask](tools/xtask/src/main.rs) | 用 Rust 函数表达流程，用 `Command` 分开传参，检查退出码并提供失败阶段。新子命令要有成功和失败样例。 |
| 依赖特定环境的简短引导 | `scripts/*.sh` 或 `scripts/*.bash` | 使用 Bash，文件名用小写短横线。保持幂等，避免把业务逻辑复制到 Shell。 |
| CI 编排 | [verify.yml](.github/workflows/verify.yml) | 调用与本地相同的命令。显式使用 Bash，启用管道失败检查，多行命令加 `set -u`。 |

独立脚本使用 UTF-8、LF 和以下文件头。两行之间允许空行和注释。

```bash
#!/usr/bin/env bash
set -euo pipefail
```

- 引用变量和路径，使用数组传递多个参数。禁止 `eval`、直接执行远程下载的脚本或将不可信输入拼成命令。临时资源由创建方负责清理，重复执行不影响已有数据。
- 禁止在命令行、调试输出或 CI 日志中携带秘密。禁止在处理凭据时开启 `set -x`。数据库验证只能操作本次测试创建的实例。任何写入远程服务的任务都应独立于验证命令。
- 在 `PATH` 中提供 Git、Bash、[ShellCheck](https://github.com/koalaman/shellcheck) 和 [actionlint](https://github.com/rhysd/actionlint)。macOS 可以用 `brew install shellcheck actionlint`。CI 指定 actionlint 1.7.12。工具缺失会导致脚本检查失败。
- [检查器](tools/xtask/src/scripts.rs)检查工作流语法与其中的 Shell 片段，并对 Git 已跟踪及未忽略的新增 `.sh`、`.bash` 文件执行头部检查、`bash -n` 和 ShellCheck。静态检查不会执行脚本正文。幂等性、清理逻辑及业务副作用仍需测试或审查。

## GitHub 协作

使用短期分支和聚焦单一目的的提交。按 [PR 模板](.github/pull_request_template.md)记录影响、实际验证和回退方式。权限、RLS、迁移、认证、依赖、CI 与 lint 放宽需要独立审查。提交前查看 `git diff --cached --check` 与暂存内容，禁止提交真实凭据、客户数据和构建产物。

[工作流](.github/workflows/verify.yml)的默认令牌只有读取仓库内容的权限。外部 Actions 固定完整提交 SHA，检出代码后不保留凭据。禁止让不可信 PR 代码接触写令牌、部署环境或生产秘密。PR 标题、分支名等输入经 `env` 传递并引用变量。参考 [GitHub Actions 安全建议](https://docs.github.com/en/actions/reference/security/secure-use)。

[Dependabot](.github/dependabot.yml) 每周检查 Cargo 与 GitHub Actions 版本。升级 PR 走相同的测试和审查。工作流中通过命令安装的工具版本需要单独维护。版本更新配置、漏洞告警和安全更新分别管理。

### 维护者检查清单

以下步骤由维护者在 GitHub 上核对和启用。仓库内的分支规则模板不会自动修改服务端设置。

1. 确认默认分支为 `main`。将 Actions 默认令牌权限设置为只读，关闭 Actions 创建和批准 PR 的权限。按仓库可用功能启用依赖图、Dependabot 告警与安全更新、密钥扫描和推送保护。
2. 用一次真实 PR 确认 `ticket-system-required` 由 GitHub Actions 产生。它要求脚本检查、Rust、两版 PostgreSQL 和漏洞扫描全部成功。定时覆盖率独立运行。确认任一必需作业失败时，汇总检查也失败。
3. 在 **Settings → Rules → Rulesets** 中[导入](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/managing-rulesets/managing-rulesets-for-a-repository#importing-a-ruleset) [main 规则模板](.github/rulesets/main.json)。模板默认停用，只保护 `refs/heads/main`，禁止删除和强推，无绕过名单。要求 PR、一次独立批准、解决审查讨论、推送新变更后重新审查，以及与目标分支同步并通过必需检查。
4. 启用前核对检查名和来源应用。模板按 GitHub.com 的 GitHub Actions 应用 ID `15368` 填写。确认有第二位具备审查资格的协作者，再将规则设为 **Active**。只有一位维护者时保持停用，避免本人无法合并。可用性取决于[仓库可见性与 GitHub 套餐](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/managing-rulesets/available-rules-for-rulesets)。
5. 确认实际维护团队后添加 [CODEOWNERS](https://docs.github.com/en/repositories/managing-your-repositorys-settings-and-features/customizing-your-repository/about-code-owners)，为 `.github/`、`tools/xtask/`、权限与迁移代码指定有写权限的审查者。测试自动分配后再启用代码所有者批准。当前未预设团队或账号。
6. 用测试 PR 核验旧批准失效、失败检查阻止合并、完整通过后允许合并。只读命令 `gh api repos/{owner}/{repo}/rules/branches/main` 可用于查看匹配的有效规则。提交模板文件本身不会更改 GitHub 设置。
