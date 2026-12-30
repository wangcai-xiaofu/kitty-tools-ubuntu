# Wayland 可行性验证

P0 要求先验证四件事，结论决定 P1 之后所有阶段的实现路径。本文记录每项实验的
做法、判定标准、当前状态与失败兜底。

| # | 实验 | 工具 | 状态 |
|---|---|---|---|
| 1 | GPUI 无边框全屏覆盖层 + 键盘输入 | `cargo run --bin wayland-probe` | ✅ 已在 GNOME 50.1 Wayland 会话实测通过 |
| 2 | GNOME Shell 扩展加载 + 全局快捷键 → D-Bus | `kittytools install-extension` + `gnome-extensions enable` | ✅ 已实测（真实会话按键 `Super+W` / `Super+Space` 触发 `TriggerAction`，自动拉起 daemon 并弹窗） |
| 3 | 截图 portal | `cargo run --bin portal-probe -- screenshot` | ✅ 实测通过（改用 `Screenshot(interactive=true)`，见下） |
| 4 | 录屏 portal（ScreenCast + PipeWire） | `cargo run --bin portal-probe -- screencast` | ✅ 实测通过（1 条流，1920×1080） |

> 实测环境：Ubuntu 26.04（开发机）+ GNOME Shell 50.1 + Wayland 会话（`wayland-0`），
> xdg-desktop-portal 1.21.1 / portal-gnome 50.0 / portal-gtk 1.15.3。

## 构建环境结论（已实测）

- 工具链：Rust stable。`gpui 0.3.0` 的 `gpui-macros` 使用了 `trim_prefix_suffix`
  等较新的标准库 API，在 Rust 1.98.1 上报 `E0658 unstable library feature`；
  升级到 **Rust 1.101.0** 后通过。
- `gpui 0.3.0` 本身不含平台后端：Linux 需要额外依赖 `gpui_platform`（内部拉
  `gpui_platform_linux` + `gpui_renderer_wgpu`），启动方式是
  `gpui_platform::application().run(...)`，不是 `gpui::Application::new()`。
- 本阶段只启用 `gpui_platform` 的 `wayland` feature。`x11` feature 需要
  `libxkbcommon-x11-dev`（本机只有运行时 `libxkbcommon-x11.so.0`，没有 `.so`
  链接符号，开启会报 `unable to find library -lxkbcommon-x11`）。P0 目标是
  Wayland，X11 兼容留后续阶段；需要时在 `crates/kitty-app/Cargo.toml` 的
  `gpui_platform` features 里加上 `"x11"` 并安装 `libxkbcommon-x11-dev`。
- `gpui 0.2.2`（老版本，自带 `blade` 渲染与 Wayland 后端）在 libc ≥ 0.2.192 下
  会因 `xattr 0.2.3` 找不到 `libc::ENOATTR` 而编译失败，而 libc 0.2.190 以下又
  不满足 `getrandom 0.4` 的要求，所以不选 0.2.x。
- 系统库：编译期需要 `libdbus-1-dev`、`libwayland-dev`、`libxkbcommon-dev`、
  `libfontconfig-dev`、`libfreetype-dev`；运行时需要 `libvulkan1`（已装，含
  lavapipe 软件渲染）。wgpu 运行时动态加载 vulkan，编译期缺 `libvulkan-dev`
  不影响构建（已实测通过）；若将来需要 `ash`/验证层，再装 `libvulkan-dev`。

## 实验 1：GPUI 无边框全屏覆盖层 + 键盘输入

```bash
cargo run --release --bin wayland-probe
```

程序行为：打开一个客户端装饰、背景透明的 `Fullscreen` 窗口（`WindowKind::Normal`，
`WindowBackgroundAppearance::Transparent`，`WindowDecorations::Client`），铺一层
半透明底色 + 提示文案，绑定 `Escape` → `QuitOverlay` → `cx.quit()`。

判定标准：

1. 窗口铺满整块显示器、无标题栏与边框；
2. 键盘聚焦在窗口上时按 `ESC` 能退出（说明 Wayland 键盘输入可用）；
3. GNOME 顶栏/概览不遮挡内容，退出后无残留窗口。

失败时的兜底（按顺序尝试）：

- 若全屏被 GNOME 拒绝（Wayland 下 `xdg_toplevel.set_fullscreen` 一般可行）：改用
  `WindowBounds::Windowed(显示器尺寸)` + `WindowDecorations::Client`。
- 若 `Transparent` 背景不支持：改不透明背景，只验证全屏 + 键盘。
- 若 GPUI 的 Wayland 后端在 GNOME 50 上不可用（连接不上 display / 崩溃）：
  记录日志与 `RUST_LOG=debug` 输出，P1 浮窗改用 `xdg-shell` 直接实现或退到
  GTK4（`gtk4-layer-shell` 不可得时用普通全屏窗口），并在本文件记录原因。
- 若键盘输入拿不到焦点：改用 GNOME Shell 扩展侧监听按键并回调 D-Bus（扩展在
  GNOME 里始终能拿到键盘事件，代价是必须先在扩展里注册）。

### 实测结果

- 窗口创建成功：`wayland-probe` 在 GNOME 50.1 Wayland 会话里打开全屏覆盖层，
  打印 `全屏覆盖层已打开，按 ESC 退出` 后保持运行。
- 键盘输入可用：用 `ydotool key 1:1 1:0`（ESC）后进程自行退出（两次均如此）。
- 后续补充（P1 实测）：GNOME Shell（mutter 50.1）**不支持
  `zwlr_layer_shell_v1`**，GPUI 的 `WindowKind::LayerShell` 报
  `Compositor doesn't support zwlr_layer_shell_v1`。
- P1 改用「显示器尺寸的 `Windowed` 窗口 + `WindowDecorations::Client` +
  `WindowBackgroundAppearance::Transparent`」做透明覆盖层（实测面板可见且桌面
  透出）；用 `Fullscreen` 反而整屏变黑（mutter 对全屏窗口做直出，忽略 alpha）。
- 结论：GPUI 0.3 + wgpu（Vulkan/lavapipe）在 GNOME 50 Wayland 上可用，P1 已按
  「普通窗口模拟覆盖层」实现启动器面板。

## 实验 2：GNOME Shell 扩展加载 + 全局快捷键 → D-Bus

```bash
# 1. 确认扩展文件与 schema 就绪
glib-compile-schemas extension/kittytools@kitty.tools/schemas
glib-compile-schemas --strict --dry-run extension/kittytools@kitty.tools/schemas

# 2. 安装并启用扩展（复制到用户目录）
kittytools install-extension     # 或：gnome-extensions enable kittytools@kitty.tools

# 3. 观察 D-Bus 调用（另开一个终端）
dbus-monitor --session "interface='org.kittytools.Daemon'"

# 4. 按 Super+Space / Super+W，应看到 TriggerAction 调用；
#    若 daemon 未运行，D-Bus 按服务文件自动拉起 /usr/bin/kittytools daemon。
```

判定标准：

1. `gnome-extensions info kittytools@kitty.tools` 显示 `State: ENABLED`；
2. 按 `Super+Space` 时 `dbus-monitor` 出现
   `TriggerAction("launcher", "hotkey-launcher")`；
3. 扩展启用时出现一次 `RegisterHotkey`，且 `gnome-extensions info` 的 `Enabled`
   不报 schema 缺失；
4. `journalctl --user -b /bin/gnome-shell | grep KittyTools` 有启用日志（含当前
   窗口数，来自 `listWindowTitles()`）。

失败时的兜底：

- schema 找不到：确认 `gschemas.compiled` 已生成在扩展目录的 `schemas/` 下，
  且 `metadata.json` 的 `settings-schema` 与 XML 的 `id` 一致。
- `addKeybinding` 不生效：检查键位是否被 GNOME 自带快捷键占用（`Super+Space`
  默认是输入法切换），必要时在 GSettings 里换成 `<Super>Return` 并记录。
- 无法自动拉起 daemon：在扩展里先 `Gio.DBus.session.call` 一个
  `StartServiceByName`，或由用户手动启动 `kittytools daemon`。

### 实测结果

- **正在运行的 GNOME Shell 不会重新扫描新拷贝的扩展目录**：`install-extension`
  把文件拷到 `~/.local/share/gnome-shell/extensions/kittytools@kitty.tools` 后，
  `gnome-extensions enable` 报「扩展不存在」，即使把 uuid 写进
  `org.gnome.shell enabled-extensions` 也不生效（Shell 的 ExtensionManager 只在
  启动时扫描）。Wayland 会话下无法单独重启 Shell，**必须重新登录会话**；重新
  登录后已写入 `enabled-extensions` 的扩展会自动加载。
- 用隔离的 headless GNOME Shell 验证扩展本身（`gnome-shell --headless --wayland
  --no-x11 --virtual-monitor 1280x800 --unsafe-mode`，配 `dbus-run-session` 和临时
  `XDG_RUNTIME_DIR`/`XDG_CONFIG_HOME`）全部通过：
  - `gnome-extensions info` → `已启用: 是`，`状态: ACTIVE`；
  - Shell 内 `Main.wm._allowedKeybindings` 出现 `hotkey-launcher`、`hotkey-open-window`；
  - `dbus-monitor` 看到 2 次 `RegisterHotkey`（action `launcher`/`open-window`）
    和 1 次 `TriggerAction`（从扩展回调发出）；
  - 触发后 Shell 窗口列表出现 `Kitty Tools|kittytools`（GPUI 骨架窗口成功映射）；
  - 无 StatusNotifierWatcher 时 daemon 只打印提示，不影响其余功能。
- 真实会话实测（2026-12-25）：按 `Super+W` 时 `dbus-monitor` 出现
  `TriggerAction("open-window", "hotkey-open-window")` 并弹出主窗口；`Super+Space`
  出现 `TriggerAction("launcher", "hotkey-launcher")`。daemon 不在运行时由用户级
  服务文件 `~/.local/share/dbus-1/services/org.kittytools.Daemon.service`（`install-extension`
  写入，Exec 指向当前可执行文件）自动拉起，并继承图形环境变量。
- **踩过的坑（重要）**：schema 里快捷键键类型必须写 `type="as"`（字符串数组），
  不能写 `type="s"`。`Main.wm.addKeybinding` 最终由 mutter 用 `g_settings_get_strv()`
  读键值；类型不对时它得到 `null`，**不报错也不抓键**（`addKeybinding` 仍返回有效
  action，`_allowedKeybindings` 仍为 3），但真实按键永远不触发。
  （运行时症状：`get_value(...).print(true)` 输出 `'<Super>w'` 而非 `['<Super>w']`，
  `get_strv(...)` 返回 `null`。）

## 实验 3：截图 portal

```bash
cargo run --release --bin portal-probe -- info        # 先确认 portal 在线与版本
cargo run --release --bin portal-probe -- screenshot
```

程序行为：订阅 `org.freedesktop.portal.Request.Response`，调
`org.freedesktop.portal.Screenshot.Screenshot`（`handle_token` + `modal: true` +
`interactive: true`），等待响应并打印 `uri`。

判定标准：GNOME 弹出系统截图界面；确认后 portal 返回 `Response`（code=0）并
带 `uri`（`file://...png`），且文件存在可读。

失败时的兜底：

- 返回 code=1（用户取消）时按正常路径处理，不算失败。
- 若 `Screenshot` 也不可用：P4 降级为「系统截图快捷键 + 监视截图目录」。

### 实测结果

- **GNOME 50 的 portal 没有 `InteractiveScreenshot`**：`Screenshot` 接口只实现
  `Screenshot` 与 `PickColor` 两个方法，调 `InteractiveScreenshot` 返回
  `UnknownMethod`（portal 版本号虽然报 2）。因此探针改用
  `Screenshot(interactive=true)`，由 GNOME 自己弹截图/选区界面。
- 实测：`Screenshot(interactive=true)` 弹出 GNOME 截图 UI，拖出选区并按 Enter
  后返回 `Response(0, {uri: file:///home/<user>/截图 2026-12-25 12-52-55.png})`，
  文件已生成（30 KB）。P4/P5 的截图路线按 `Screenshot(interactive=true)` 实现。

## 实验 4：ScreenCast portal + PipeWire

```bash
cargo run --release --bin portal-probe -- screencast
```

程序行为：`CreateSession` → `SelectSources(types=1 整屏, cursor_mode=1)` → `Start`
→ 打印 `streams` 的 PipeWire node id 与 `size` → `Session.Close`。

判定标准：GNOME 弹出「共享屏幕」对话框；选择整屏并允许后，`Start` 返回至少一条
stream，带 PipeWire `node_id` 与 `size`；会话关闭后无残留提示。

失败时的兜底：

- 若 `SelectSources`/`Start` 返回 code=1 或空 `streams`：记录 portal 版本与错误
  信息，P4 冻结屏改用「系统截图」路线（见实验 3 兜底），P5 录屏改用
  `org.freedesktop.portal.ScreenCast` 的对话框版本（`types=2` 窗口）再试。
- 取到的 `node_id` 说明 PipeWire 链路已打通；P4/P5 再引入 PipeWire 客户端读帧。

### 实测结果

- 实测通过：`CreateSession` → `SelectSources`（`session_handle` 必须是 `o` 类型，
  不能包成 variant，否则 portal 报 `(va{sv}) does not match expected type (oa{sv})`）
  → `Start` → GNOME 弹「共享屏幕」对话框，确认后返回 1 条 stream：
  `PipeWire node id = 111, size = (1920, 1080)`，随后 `Session.Close` 成功，无残留提示。
- 对话框窗口会失败地关联父窗口（`Failed to associate portal window with parent
  window`，因探针没传 parent_window）并抢不到键盘焦点，需要先点击对话框再确认；
  P4/P5 实现时最好传 parent_window 或用 XDG_ACTIVATION_TOKEN。

## P2 剪贴板监听补充实测（2026-12-25）

- `Meta.Selection.owner-changed`（`SELECTION_CLIPBOARD`）在 GNOME 50.1 可用：
  扩展监听后用 `St.Clipboard.get_mimetypes()` 判断 `image/png` 或
  `text/plain*`，再 `get_content`/`get_text` 读取并经 D-Bus `RecordClipboard`
  上报。隔离 headless GNOME Shell 中通过 `org.gnome.Shell.Eval` 调用
  `St.Clipboard.set_text`/`set_content` 验证文本与 PNG 均能入库（图片 320×180）。
- **踩过的坑（重要）**：
  - 隐私过滤早期对默认 app_id 额外做「点号后短名」匹配，`com.bitwarden.desktop`
    的短名 `desktop` 误伤了标题含 `Desktop` 的普通窗口；已移除短名回退，只保留
    app_id 精确匹配 + 标题/关键词启发式，并补了回归单测。
  - GNOME 50 内置 `Super+V` 是通知托盘（`toggle-message-tray`），与剪贴板面板
    默认快捷键冲突；`hotkey-clipboard` 默认改为 `<Super><Shift>v`。
  - 真机写回使用 `wl-copy`（`--type text/plain` / `image/png`），写回前
    `suppress_own_write` 抑制 5 秒内同 payload 的重新采集；真机重复写回后面板
    条目数不增加。
- 已知限制：Wayland 下不用 XDG RemoteDesktop portal 注入 Ctrl+V，写回后只提示
  用户手动粘贴；扩展 JS 更新在当前会话中无法热重载（`ReloadExtension` 未实现），
  需重新登录会话。

## 后续阶段依赖关系

| 阶段 | 依赖的实验 | 若失败 |
|---|---|---|
| P1 启动器浮窗 | 1、2 | 已实现：全屏透明普通窗口（mutter 无 layer-shell，见 ADR-0004） |
| P2 剪贴板 | 2（扩展 `St.Clipboard`） | 已实现：扩展监听 + `wl-copy` 写回（不注入粘贴） |
| P4 截图 | 3、4 | 系统截图快捷键 + 目录监听 |
| P5 录屏 | 4 | 仅录音 / 延后 |
