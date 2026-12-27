# 工单工作台与组件系统

所有 HTML 页面由 Trillium 处理请求、Leptos 在服务端渲染，使用同一份 Tailwind CSS 4.3.5 与 Basecoat Vega 1.4.6 样式。应用代码使用 Rust。普通 Cargo 构建可直接嵌入仓库中的样式产物，运行服务无需 Node、React、Basecoat JS 或浏览器端 WASM。

## 页面与组件

采用 [shadcn/ui](https://ui.shadcn.com/docs) 的组件源码管理方式与[语义主题](https://ui.shadcn.com/docs/theming)，参考 [T3 Turbo](https://github.com/t3-oss/create-t3-turbo/tree/main/packages/ui) 集中导出共享组件。[Basecoat Vega](https://basecoatui.com/customization/) 提供基础外观，交互由 Leptos 输出的原生 HTML 承担。项目没有引入 shadcn/ui 的 React TSX 或 Radix 运行时。

| 入口 | 已实现的界面 |
| --- | --- |
| [组织首页](../crates/web/src/board.rs) · [工单关联](../crates/web/src/relations.rs) | 按项目和状态筛选、分组计数、展开详情、审查与完成、查看和维护关联。窄屏优先展示编号、标题和状态，展开可看人员和操作。 |
| [组织设置](../crates/web/src/admin.rs) · [项目](../crates/web/src/projects.rs) · [机器人](../crates/web/src/deployments.rs) | 项目、仓库、角色与通知人，机器人部署、群和成员，模型与管理 Token。按可用功能生成导航与表单。 |
| [GitHub 授权](../crates/web/src/github.rs) · [管理 API](../crates/web/src/openapi.rs) | 连接应用、选择安装与确认仓库、浏览接口和下载 OpenAPI JSON。 |
| [平台管理](../crates/web/src/platform.rs) · [组织登录](../crates/web/src/handoff.rs) | 平台登录、组织目录、退出、组织试点登录和错误提示。平台身份不授予组织工单权限。 |

从[文档外壳](../crates/web/src/page.rs)和[布局](../crates/web/src/layouts.rs)进入页面。授权与业务状态来自应用层。页面组合业务组件，业务组件复用以下基础组件。基础组件不读取会话、请求或数据库。

- [ui](../crates/web/src/ui/mod.rs) 统一卡片、表格、标题、折叠区、提示、图标与标签。工单的六种状态由 [TicketStatusBadge](../crates/web/src/tickets.rs) 穷尽匹配到文字和 `Tone`。颜色仅作辅助。
- [controls](../crates/web/src/ui/controls.rs) 提供 `Variant`、导航链接、提交按钮、标签、文本输入、复选框和选择框。链接导航，按钮显式提交。给控件关联可见标签，紧凑布局提供可访问名称。保留原生 `details`、`select` 和复选框的键盘行为。
- [主题](../crates/web/styles/theme.css) 定义明暗两套背景、前景、焦点和业务状态色，随系统切换。布局使用完整的静态 Tailwind 类名。不要从组织输入生成 CSS、拼接类名或在页面散布颜色值。

`GET /o/{org}` 只渲染[已授权的分组和计数](../crates/application/src/board.rs)。组织管理员查看本组织，成员只看本人相关的工单。筛选通过 GET 参数表达。修改通过 POST 表单提交，由服务端复核身份、权限、CSRF 和适用的版本号。隐藏控件不能代替授权。禁止在 URL、日志或浏览器持久化存储中写入凭据、表单草稿或敏感检索词。

## 构建与发布

[入口 app.css](../crates/web/styles/app.css) 关闭自动扫描，显式扫描 `crates/web/src/**/*.rs`，只加载本地主题和[审查过的 Basecoat 子集](../crates/web/styles/vendor/README.md)。测试与示例中的类名不会使生产构建误通过。参考 [Tailwind 源码扫描](https://tailwindcss.com/docs/detecting-classes-in-source-files)。

修改页面、组件或主题时，下载 [Tailwind CLI v4.3.5](https://github.com/tailwindlabs/tailwindcss/releases/tag/v4.3.5) 对应平台的独立可执行文件。核对 SHA-256 后放入 PATH 并命名为 `tailwindcss`，也可以用 `TICKET_TAILWINDCSS` 指定可信文件的绝对路径。

| 独立 CLI | SHA-256 |
| --- | --- |
| `tailwindcss-macos-arm64` | `f3f4f5d1727e2b693b8f1c9a1492b5dd87008c86ea286bee1589cb458e6235fc` |
| `tailwindcss-linux-x64` | `e47695cee3f0d90623a91f3939b08bdee610eb5ad99340adff9d4145b284d6cc` |

```sh
cargo verify styles
cargo verify styles-check
cargo test --locked -p ticket-web --test styles --test ticket_heading --test integrations
cargo verify fast
```

[构建工具](../tools/xtask/src/styles.rs) 检查版本标识、未展开的指令和资源引用，再原子替换 [generated/workspace.css](../crates/web/styles/generated/workspace.css)。产物和源码一起提交，禁止手改产物。`styles-check` 只比较重新编译的字节，缺失或不一致会失败。[CI](../.github/workflows/verify.yml) 在 Rust 作业中校验 Linux CLI 摘要并执行该检查。`cargo verify fast` 仅用仓库内产物执行渲染和路由测试，无需安装 CLI。

Trillium 在 `/assets/workspace-<sha256>.css` 提供嵌入的样式。仅当前摘要路径的成功 GET 与 HEAD 响应允许公开缓存一年。兼容地址 `/assets/workspace.css`、业务页面与错误响应使用 `private, no-store`。[响应策略](../crates/web/src/http.rs) 只允许同源样式与表单提交，禁止内联样式、第三方脚本和外部字体。样式和应用随同一个二进制发布、回滚。

## 验收与后续扩展

运行 `cargo run --locked -p ticket-web --example board -- relations` 输出使用[合成数据](../crates/web/examples/board.rs)渲染的 HTML。可选参数为 `board`、`relations`、`settings`、`api`、`login`、`directory`、`github` 和 `handoff`。样例不开放端口，不访问真实平台。浏览器验收时将 HTML 引用的同源 CSS 地址映射到已编译产物。

- [组件与路由测试](../crates/web/tests/styles.rs) 检查同源样式、缓存边界、控件和生产选择器。[状态测试](../crates/web/tests/ticket_heading.rs) 覆盖标题转义与六种状态。[业务测试](../crates/web/tests/integrations.rs) 直接提交请求验证权限。
- 浏览器验收覆盖禁用脚本、320 像素窄屏、长标题、深浅主题、键盘顺序、可见焦点、减少动态效果和页面溢出。浏览器矩阵尚未接入 CI。
- 复杂组件逐个审查来源、许可、脚本、依赖、稳定版 Rust 兼容性与无障碍行为。若引入 [Leptos Islands](https://docs.rs/leptos/latest/leptos/attr.island.html)，先在独立组件验证批量选择与无脚本回退，分别构建服务端和 WASM，排除 SQLx、密钥和服务端权限类型，单独评审 CSP。跨组织切换重新获取导航、计数和权限，丢弃之前的工单 ID、游标与筛选条件。
