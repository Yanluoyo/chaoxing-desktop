# DESIGN.md — Chaoxing Desktop UI 设计规范

本项目桌面 UI 遵循 **emilkowalski/skills**（`emil-design-eng`、`apple-design`、`choreograph`、`ask-sonner`、`pick-ui-library`）规范。
构建或修改 UI 前先阅读本文件。

## 技术栈与组件原语

- 组件源码在 `ui-src/src/`（React 19），通过 `node build.mjs`（esbuild）打包为 `ui/app.js` 单文件，由 Tauri 内嵌，**不依赖任何运行时外部 CDN / npm 服务**。
- 无样式可访问性原语统一使用 **Base UI**（`@base-ui/react`：`Tabs`、`Switch`、`Checkbox`、`Slider`、`Tooltip`），不要手写 `<div>` 模拟开关或缺少键盘焦点管理的弹层。
- 通知使用 **Sonner**，根节点只挂载一个 `<Toaster />`（`theme` 显式跟随当前浅/深主题），异步操作用 `toast.promise`。
- 动态数字使用 **NumberFlow**（`update(value)`）。
- 图标使用 `lucide-react`（15–16px，`strokeWidth` 1.8 左右），不用彩色圆点或 emoji 代替图标。

## 曲线与时长 Token

只使用 `styles.css` `:root` 中定义的曲线令牌，不自行发明 `cubic-bezier`：
- `--ease-out: cubic-bezier(0.23, 1, 0.32, 1)`
- `--ease-in-out: cubic-bezier(0.77, 0, 0.175, 1)`
- `--ease-drawer: cubic-bezier(0.32, 0.72, 0, 1)`

- UI 过渡控制在 300ms 内（常规 140–220ms）。
- 按钮按压反馈：`:active` `transform: scale(0.97)`，`140–160ms var(--ease-out)`，反馈发生在按下瞬间。

## 按钮与控件风格（扁平，无立体感）

- 按钮、开关、滑块、输入框、分段选择器**一律扁平**：不使用投影、外发光阴影或立体浮雕边框（用户明确要求「不要有这种立体感」）。
- 按钮区分层级只靠扁平底色与 1px hairline 边框（主按钮实心、次按钮透明/hover 浅灰填充）；按压反馈仅用 `:active { transform: scale(0.97) }`。
- 卡片表面同样只用 `0.5px` hairline 分隔（`--shadow-card`），不叠加大模糊半径的浮起阴影。
- 深浅色切换统一走 `handleThemeChange`（View Transitions API 圆形扩散 `clip-path`，从点击点展开；屏幕内空间扩散属于 moving/morphing，使用 `--ease-in-out` `cubic-bezier(0.77, 0, 0.175, 1)` 与 `400ms`，`prefers-reduced-motion` 下降级为 180ms 淡入淡出；连续快速点击必须可打断且不产生未捕获 Promise 拒绝）。

## Never Ship（禁止项）

- **禁止** `transition: all` 或不写属性的 `transition`；显式列出 `background-color` / `color` / `transform` / `box-shadow` / `opacity`。
- **禁止** `ease-in` 用在 UI 入场；**禁止** `scale(0)` 入场（弹层用 `scale(0.97)`）。
- **禁止** 在 Toast 或频繁触发的开关上用 `@keyframes`（用 CSS transition 以便可中断和重定向）。
- **禁止** 动画 `width`/`height`/`margin`/`padding`：进度条用 `transform: scaleX(...)`（`transform-origin: left`）。
- **禁止** 未门控的 `:hover` 动效：所有 `:hover` 放在 `@media (hover: hover) and (pointer: fine)` 中。
- **禁止** 高频操作或标签页内容加 stagger / 位移动画：标签页切换只做短 crossfade（140ms opacity），侧边栏用单个滑动指示器（`Tabs.Indicator`）表达空间连续性。
- **禁止** 给组件传非字符串的 `aria-label` / `label`（Base UI 内部会对 label 调 `.trim()`，传 React 节点会崩溃）。需要在行标签里放徽标时，用 `SwitchRow` 的 `badge` 属性。

## 材质、排版与可访问性

- 半透明工具栏/侧栏使用 `backdrop-filter: blur(20px–24px) saturate(180%)`；分隔用 0.5px hairline + 多层柔和阴影（`--shadow-card`），不要堆叠多层卡片边框。
- 字号与字距挂钩：页面大标题 `20px` `letter-spacing: -0.025em`，正文 `13px` 接近 `0`，小号辅助文字 `11–12px` 可微正字距；数字开启 `tabular-nums`。
- 浅色与深色双主题成对维护 token（`[data-theme="dark"]`），修改背景色时必须确认文字与状态色在两种主题下对比度足够。
- 每次新增动画必须同时提供 `@media (prefers-reduced-motion: reduce)` 降级（位移改为纯透明度过渡，并完整重写 `transition` 列表），以及 `prefers-reduced-transparency` / `prefers-contrast: more` 下的实色背景兜底。
