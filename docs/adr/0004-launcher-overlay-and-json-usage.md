# ADR-0004：启动器覆盖层用全屏透明普通窗口，使用记录存 JSON

- 状态：已采纳
- 日期：2026-12-25

## 背景

P1 启动器需要一个「屏幕上方居中、无边框、可键盘独占、背景透明」的浮窗。
GPUI 0.3 提供 `WindowKind::LayerShell`（映射 `zwlr_layer_shell_v1`），同时
参考实现（macOS）用 SQLite 记录启动器使用频率与收藏。

## 决策

1. **覆盖层用普通窗口模拟**：GNOME Shell（mutter 50.1）不实现
   `zwlr_layer_shell_v1`（该协议属于 wlroots 系），调用 `LayerShell` 会失败。
   改为 `WindowKind::Normal` +
   `window_bounds: Windowed(显示器尺寸)` +
   `window_decorations: Client` +
   `window_background: Transparent`，画布全屏透明、面板画在上方居中
   （`launcher.panelPosition` 为 `center` 时垂直居中）。
   行为副作用窗口会出现在 Alt+Tab/概览中，后续可用 GNOME 扩展再优化。
2. **失焦关闭**：`observe_window_activation` 在窗口激活过一次后失焦即
   `remove_window()`；`Esc`、点击面板外空白同样关闭。
3. **使用记录用 JSON**：`~/.config/kittytools/launcher-usage.json`，上限
   1024 条条目 + 1024 条查询，收藏最多 8 个；不引入 SQLite 依赖。衰减用
   指数 `score * e^(-Δt/τ)`（全局限使用 τ=14 天，查询限 28 天），不是严格
   半衰期语义。
4. **汇率缓存用 JSON**：`~/.config/kittytools/rates.json`，经 `curl` 子进程
   （5 秒超时）访问 jsDelivr 的 currency-api，失败静默用缓存；有效期 6 小时。
5. **不做图标解析**：条目图标用首字母 + 类型色块占位，减少依赖与复杂度。

## 后果

- 启动器在 GNOME 上可用，且不依赖扩展侧渲染 UI；代价是覆盖层是普通窗口，
  会进入窗口切换器。
- `Config` 因 `panel_width: f64` 只能 `PartialEq`（去掉 `Eq`）。
- 离线时货币换算只能用缓存；超过 6 小时未联网则不显示汇率结果。
