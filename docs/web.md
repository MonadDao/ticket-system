# 工单工作台与组件系统

2026-12-15 · [架构提案](architecture.md) 的前端设计。已有[组织首页](../crates/web/src/board.rs)、[组织集成设置表单](../crates/web/src/admin.rs)、[工单标题与状态组件](../crates/web/src/tickets.rs)和[真实路由回归测试](../crates/web/tests/integrations.rs)。其余页面与样式工具链仍在规划。

## 已实现的组织首页

`GET /o/{org}` 从[应用层](../crates/application/src/board.rs)读取当前会话授权后的分组。管理员查看全部，普通成员仅看[本人参与的工单](projects.md#组织首页)。项目和状态筛选可以组合。工单行使用原生 `details` 展开，成员可通过有版本校验的表单审查或完成。窄屏显示项目与状态导航、编号、标题和状态，展开后显示人员和操作。管理员可从分组跳到对应的项目设置。

当前 [workspace.css](../crates/web/styles/workspace.css) 由 Trillium 在 `/assets/workspace.css` 提供。CSP 只允许同源样式，页面无需脚本、远程字体或第三方资源。样式随二进制编译，目前和页面一样禁用缓存。运行 `cargo run --locked -p ticket-web --example board` 可使用[合成数据](../crates/web/examples/board.rs)通过内存 HTTP 输出完整首页 HTML。样式链接指向同源路由，示例无需开放端口或访问外部服务。

## 如何在 Leptos 中使用 shadcn/ui

目标采用 **Leptos SSR + Tailwind CSS 4 + Basecoat Vega 的 CSS + 仓库内 Rust 组件**。业务页面只依赖自己的组件接口。组件负责输出语义 HTML，样式层可以独立升级或替换。应用代码使用 Rust，页面首版无需 React、Node 服务、Basecoat JS 或浏览器端 WASM。

| 参考项目 | 采用的部分 | 保留的边界 |
| --- | --- | --- |
| [shadcn/ui](https://ui.shadcn.com/docs)、[主题约定](https://ui.shadcn.com/docs/theming) | 组件源码归项目维护，前景与背景使用配对的语义变量 | TSX、Radix 的行为和焦点管理无法直接移植到 Leptos。只借用外观不会自动获得无障碍支持。 |
| [T3 Turbo 的 UI 包](https://github.com/t3-oss/create-t3-turbo/blob/main/packages/ui/package.json)、[共享主题](https://github.com/t3-oss/create-t3-turbo/blob/main/tooling/tailwind/theme.css) | 主题只有一个入口，组件按名字导出，业务按需组合 | 首版只有一个站点，组件先放在 `web/src/ui`，不引入 React 包管理工作区。 |
| [Basecoat](https://basecoatui.com/installation/)、[Vega 主题](https://basecoatui.com/customization/) | 用 CSS 覆盖按钮、输入框、表格等基础外观 | 只启用无脚本可用的部分。交互下拉框、命令面板等单独评审。 |
| [Rust/UI 的 Leptos 仓库](https://github.com/rust-ui/leptos-ui)、[leptos-shadcn-ui](https://docs.rs/crate/leptos-shadcn-ui/0.9.0/features) | 作为复杂组件的候选实现与可访问性审查样本 | 前者[工作区配置](https://github.com/rust-ui/leptos-ui/blob/main/Cargo.toml)启用了 Leptos nightly，后者 0.9.0 有 97 个默认特性。逐组件验证 stable、SSR、禁用默认特性后的依赖和键盘行为，避免直接引入整套依赖。 |

接收第三方组件时，记录固定版本或提交、来源、许可证和本地修改。对生成的 Rust、宏、外部资源、脚本及依赖逐项审查。禁止让远程 registry 在构建阶段改写源码。升级先跑组件样例，再跑业务流程。

## 页面和状态归属

后续的完整工作台采用平台和组织两套布局。平台页顶栏标明「平台管理」，只列组织名称、开通状态、首任管理员邀请状态及允许的操作。组织工作台始终显示当前组织名、当前队列与操作者身份。跨组织切换时只跳到目标组织首页，重新获取导航、计数与权限。放弃旧组织的工单 ID、分页游标和筛选参数。

| 页面 | 主要操作 | 窄屏、键盘和异常处理 |
| --- | --- | --- |
| 平台开通 | 选择已验证账号，核对组织和首任管理员，提交后查看待激活状态 | 确认页复述目标组织与脱敏身份。重试带原请求标识，邀请过期可重新签发。 |
| 我的工单与队列 | 左侧导航，顶部筛选，表格展示编号、标题、状态、负责人、更新时间 | 标题为普通链接。窄屏保留编号、标题和状态，次要信息换行。区分无工单、筛选无结果、加载失败。 |
| 工单详情 | 主栏为正文和时间线，侧栏为负责人、状态和允许的操作 | 窄屏按阅读顺序单列。版本冲突展示最新状态和重新核对入口，禁止自动重放修改。 |
| 组织成员 | 查看成员、指定角色和队列、撤权 | 确认页复述组织、目标成员与权限变化。遇到最后一位管理员约束时给出可操作的解释。 |
| [组织集成设置](integrations.md) | 绑定平台应用、群和队列，维护普通聊天成员，按权限签发和撤销 Token | 原生表单与折叠列表，凭据仅创建时显示一次，停用保留原绑定。 |
| [项目与角色](projects.md) | 在集成设置页创建和重命名项目、指定执行人、维护兼任角色与完成通知人、核实已有 Issue | 设置页展示项目编号、私有仓库和当前执行人。成员表单逐人保存，项目 Token 与队列 Token 分开签发。 |

组织由路径指定。筛选与游标由 GET 参数表达，导航可以后退。敏感检索词不写入 URL 或访问日志。表单草稿留在当前页面，首版不写入浏览器持久化存储。角色、版本和计数以服务端为准。受保护页面发送 `Cache-Control: private, no-store`。接入静态构建后计划按内容哈希命名样式文件并长期缓存。

## 组件契约

以下组件路径为规划，均以 `crates/web/src/` 为根。当前页面共用 HTML 文档与样式入口。依赖方向为「页面 → 业务组件 → 基础组件」。基础组件不读取会话、请求、数据库或工单权限。

| 位置 | 接口示例 | 约束 |
| --- | --- | --- |
| `ui/` | `Button`、`Field`、`NativeSelect`、`Alert`、`Pagination` | 用枚举选择外观、尺寸与按钮类型，默认 `type="button"`，表单显式指定提交。导航用链接。 |
| `layouts/` | `PlatformShell`、`OrgShell` | 组织布局要求已校验的组织展示信息。平台布局没有工单导航。 |
| `tickets/components/` | `TicketStatusBadge`、`QueueFilter`、`CloseTicketForm` | 用封闭枚举映射状态与完整样式。关单表单只接收目标路径、版本、CSRF 等必要字段。 |
| `tickets/`、`organizations/` | `TicketDetailPage`、`CreateOrganizationPage` | 处理器调用用例并组装专用页面模型。可见操作来自用例返回值，提交时再次授权。 |

例如，基础按钮将 `ButtonVariant::Outline` 映射到 [Basecoat 的 `class="btn" data-variant="outline"`](https://basecoatui.com/components/button/)。状态标签由业务层配对文字和颜色。下例的 `Status` 代表页面展示类型，状态变体增加时，编译器应指出未覆盖的分支。

```rust
use leptos::prelude::*;

#[derive(Clone, Copy)]
pub enum Status {
    Open,
    Closed,
}

#[component]
pub fn TicketStatusBadge(status: Status) -> impl IntoView {
    let (label, class) = match status {
        Status::Open => ("待处理", "bg-status-open text-status-open-fg"),
        Status::Closed => ("已关闭", "bg-status-closed text-status-closed-fg"),
    };
    view! { <span class=class>{label}</span> }
}
```

工单标题和正文以文本节点渲染。服务端生成同源操作路径，表单中不接收角色或任意回跳地址。禁止在隐藏 DOM、序列化页面模型或浏览器日志中附带不可见工单、内部备注或授权凭证。

### SSR 验证记录

迁移前的独立 SSR 样例使用 Rust 1.92.0、Edition 2024 和 Leptos 0.8.23，并设置 `unsafe_code = "forbid"`。样例将标签、标题和按钮组合成一行，通过 `view!` 和 `.to_html()` 检查以下输出。当前的转义和状态样式验证见 [ticket_heading.rs](../crates/web/tests/ticket_heading.rs)。

- 标题 `<script>1</script>` 变成 `&lt;script&gt;1&lt;/script&gt;`，没有生成可执行的脚本标签。
- 打开状态输出配对的背景和文字类名，关闭状态输出「已关闭」。按钮保留 `class="btn"` 和 `data-variant="outline"`。
- 一项 SSR 测试及严格 Clippy 检查通过。此处验证的是组件渲染和自有代码约束。第三方宏内部行为、整页 CSP、身份验证及数据库集成仍需单独验收。

## 样式构建

`crates/web/styles/app.css` 的目标配置如下。构建准备阶段按固定摘要提供本地依赖，保留上游许可证。仅对 `src` 中的静态类名进行业务扫描。升级时检查第三方 CSS 内嵌的额外来源与资源引用。

```css
@import "tailwindcss" source(none);
@import "./vendor/basecoat.bundle.css";
@import "./theme.css";
@source "../src";
```

在 `theme.css` 中覆盖 Vega 的 `--background`、`--foreground`、`--primary`、`--ring` 等变量，业务状态单独命名。由服务端在根元素选择明暗主题。禁止组织上传 CSS、拼接动态类名或在页面散布颜色值。参考 [Tailwind 源码扫描](https://tailwindcss.com/docs/detecting-classes-in-source-files) 与 [主题映射](https://tailwindcss.com/docs/theme)。

```css
:root {
  --status-open: #e0f2fe;
  --status-open-fg: #075985;
  --status-closed: #f1f5f9;
  --status-closed-fg: #334155;
}

html.dark {
  --status-open: #082f49;
  --status-open-fg: #bae6fd;
  --status-closed: #1e293b;
  --status-closed-fg: #e2e8f0;
}

@theme inline {
  --color-status-open: var(--status-open);
  --color-status-open-fg: var(--status-open-fg);
  --color-status-closed: var(--status-closed);
  --color-status-closed-fg: var(--status-closed-fg);
}
```

### CSS 验证记录

用 Tailwind CLI 4.3.5 的 npm 发行包和 Basecoat 1.4.6 的 `dist/basecoat.bundle.css` 构建上述主题与一个 Rust 行组件，提取到了四个状态类、按钮和布局类。压缩后的 CSS 为 310,438 字节，gzip 后为 32,964 字节。全量 Vega 还保留了未使用的日历和组合框选择器。`@source` 限制扫描范围，无法裁剪所有供应商规则。上线前用独立 CLI 重跑同一用例，记录整站压缩大小及差异。该试验未验证浏览器绘制或最终性能。

上例四组不透明前景与背景的对比度按 [WCAG 2.2](https://www.w3.org/TR/WCAG22/#contrast-minimum) 公式计算，浅色为 6.59 和 9.45，深色为 10.46 和 11.87。实际验收还需覆盖明暗模式、焦点、错误、禁用状态与缩放后的布局。

## 渐进交互和验收

1. **首版 SSR**。链接、GET 筛选、原生选择框、POST 表单和独立确认页。Trillium 处理器先完成授权，再调用 Leptos 渲染。无脚本页面从 `default-src 'none'; style-src 'self'; img-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'` 开始验证 [CSP](https://cheatsheetseries.owasp.org/cheatsheets/Content_Security_Policy_Cheat_Sheet.html)。登录通过同源入口重定向到已配置的身份服务，实际浏览器验证[表单与重定向](https://developer.mozilla.org/en-US/docs/Web/HTTP/Reference/Headers/Content-Security-Policy/form-action)。
2. **首个可选增强**。队列批量勾选需要即时计数时，试验 [Leptos Islands](https://docs.rs/leptos/0.8.23/leptos/attr.island.html)。保留原生复选框、分页和表单提交。增强组件只操作本页已授权的选择项。每个提交的工单都需复核组织、队列与版本。先验证禁用脚本、加载失败与水合失败时仍能完成操作。
3. **构建隔离**。启用 Islands 时把需要在浏览器执行的代码移到独立组件 crate，分别构建服务端和 WASM 目标。禁止把 `web` 整体编译到浏览器。检查依赖树与序列化属性，排除 SQLx、OIDC、密钥和服务端权限类型。独立评审 WASM 加载脚本、CSP 及冷启动成本。不要让两个库控制同一段 DOM。
4. **组件回归**。测试专用样例页覆盖所有变体。CI 从生产 CSS 验证所需选择器，浏览器检查表单关联标签、错误摘要锚点、键盘顺序、可见焦点、减少动态效果、320 CSS 像素布局、状态文字与截断长标题。业务验收还要直接提交隐藏的操作，确认服务端拒绝。样例页不进生产路由。
