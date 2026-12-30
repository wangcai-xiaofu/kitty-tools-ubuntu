# ADR-0006：设置窗口与快捷键按键录制

- 状态：已采纳
- 日期：2026-12-25
- 相关：ADR-0001、ADR-0002、ADR-0004、ADR-0005

## 背景

早期 `Super+W` 呼出一个几乎空白的主窗口，设置项只能改 `config.json`。
需要给用户一个真正的配置界面，同时解决两个问题：快捷键如何随时修改并立即
生效，以及界面如何保持简单、与启动器/剪贴板面板风格一致。

## 决策

1. **移除 `Super+W` 主窗口**：
   - 扩展的 `HOTKEYS` 与 GSettings schema 只保留 `hotkey-launcher`、
     `hotkey-clipboard`；删除 `hotkey-open-window`（metadata version 2）。
   - D-Bus `TriggerAction(open-window)` 保留，语义改为打开设置页。
   - 启动器内置条目改为「Kitty Tools 设置」，搜索别名包含「设置/settings/选项」；
     设置页唯一入口是启动器与托盘/D-Bus。

2. **设置窗口（GPUI，独立窗口）**：
   - 860×620 居中，app_id `kittytools-settings`，`WindowDecorations::Client`
     使用自绘标题栏；左侧 210px 分页栏（通用/启动器/剪贴板/关于），内容区可
     滚动，底部 32px 状态栏。
   - 浅色 macOS 系统设置风格：浅灰底 `#f5f5f7`、侧栏 `#ececf0`、白卡片、
     蓝色强调 `#007aff`；红黄绿圆点为真实按钮，分别调用
     `remove_window` / `minimize_window` / `zoom_window`，标题栏空白处调用
     `start_window_move` 拖动窗口；启动器与剪贴板面板同步换成同一浅色风格。
   - 只放现有且确实能生效的配置：语言、开机自启、快捷键、扩展状态/重装、
     退出、面板宽度/位置、自定义搜索引擎、保留天数/立即清理、额外排除应用、
     版本与文件路径。`appearance` 字段暂不接 UI；不做外观主题。
   - 配置写回沿用 `config::save()` + 更新共享 `Rc<RefCell<Config>>` 热生效；
     清理保留期在修改后立即执行 `enforce_retention`。
   - 从启动器进入设置页时，启动器延迟约 500ms 关闭，借其输入 serial 让设置窗
     拿到 `xdg_activation_v1` token；纯 D-Bus 触发在 Wayland 下只能 attention，
     属协议限制，记为已知限制。

3. **快捷键录制**：
   - 快捷键唯一事实来源仍是 GSettings（`org.kittytools.extension`），读写由
     `kitty_core::hotkeys` 调 `gsettings` 子进程完成，不引入 glib-rs。
   - 点击快捷键输入框进入录制态：根元素 key context 从 `Settings` 切到
     `Settings Recording`，同时屏蔽普通文本动作与 IME 文本替换；在
     `on_key_down` 里直接读 `KeyDownEvent.keystroke`。
   - 只接受带修饰键的组合或 F1–F24；裸 `Esc` 取消录制；修饰符顺序固定为
     `<Super><Control><Alt><Shift>`，键名用 GTK keysym 命名；成功即写 GSettings，
     扩展监听 key 变化后立即重绑，无需重新登录。
   - 保留「应用」按钮以兼容直接编辑输入框文本的旧路径；录制成功时自动应用。

4. **验证**：
   - 快捷键格式化/过滤有单测；真机验证过 `Ctrl+Shift+K`、`Super+Space`、
     `Super+Alt+V`、`Super+Shift+V` 的录制与即时生效，录制中 `Esc` 取消。
   - 面板宽度/位置、语言、四页导航、扩展状态、底栏等在真机目视检查通过。
