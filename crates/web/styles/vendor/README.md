# 第三方样式

[Basecoat CSS 1.4.6](https://github.com/hunvreus/basecoat) 使用 [MIT 许可证](LICENSE.basecoat)。取自 [basecoat-css-1.4.6.tgz](https://registry.npmjs.org/basecoat-css/-/basecoat-css-1.4.6.tgz)，包完整性为 `sha512-WHrnN3Is1YqjBqX27Sd0IGLE6kXJ6rfdhZiWwheuugLIlX2kzwLXBYwbikFeQl8q/EF4POjix+WNwYBdvfAVaw==`。

[basecoat-vega.css](basecoat-vega.css) 收录 `dist/components/` 下的 `button.css`、`input.css`、`native-select.css`、`label.css`、`table.css`、`badge.css`、`alert.css`，以及 `dist/styles/vega.css` 中对应的样式块。去除多余空白，按组件层合并。项目在本地维护以下修改。

- 使用 `appearance-auto` 保留系统下拉箭头，移除内嵌背景图和定位规则，水平间距改为 `px-2.5`。复选框由 [Leptos 控件](../../src/ui/controls.rs) 输出原生标记。
- 主按钮悬停背景的不透明度从 80% 提高到 90%，保证浅色背景上文字清晰。
- [主题](../theme.css) 和[入口](../app.css) 由本项目维护。省略整包扫描、插件、脚本、日历、组合框和其他未使用组件。

[Tailwind CSS 4.3.5](https://github.com/tailwindlabs/tailwindcss/releases/tag/v4.3.5) 使用 [MIT 许可证](LICENSE.tailwindcss)。独立 CLI 提供基础样式与工具类。升级时核对发布摘要和许可，复查样式来源与引用，按[组件文档](../../../../docs/web.md)重建并验证产物。
