# GLOSSARY

kitty-tools Ubuntu 版的领域术语表。只收术语，不写实现细节。

| 术语 | 含义 |
|---|---|
| **Daemon** | 常驻进程（`org.kittytools.Daemon`）。开机自启，持有会话总线上的同名总线名，因此总线名即单实例锁。 |
| **骨架窗口** | P0 的 GPUI 最小窗口，用于验证 UI 技术栈可用；不是设置页，也不承载业务功能。 |
| **扩展** | GNOME Shell 扩展 `kittytools@kitty.tools`（GJS）。负责注册全局快捷键、回调 Daemon、以及（后续阶段）窗口信息与剪贴板监听。 |
| **动作（action）** | 一个可被触发的能力标识，如 `launcher`、`open-window`。快捷键与托盘菜单都触发动作。 |
| **热键登记（RegisterHotkey）** | 扩展在启用时向 Daemon 报告「某动作由某个键位键名（GSettings key）承载」。P0 只记录不使用。键位本身以扩展的 GSettings schema 为唯一事实来源。 |
| **触发（TriggerAction）** | 扩展在快捷键按下时调用 Daemon 的回调入口，携带动作名与热键 id。 |
| **托盘项** | 通过 StatusNotifierItem 协议注册给 StatusNotifierWatcher 的图标与菜单。 |
| **探针（probe）** | 独立小二进制，用于验证一项 Wayland 能力是否可用（`wayland-probe`、`portal-probe`）。 |
| **配置** | `~/.config/kittytools/config.json`，带 `schemaVersion` 的 JSON。 |
| **autostart 文件** | 决定 Daemon 是否登录后自启的 desktop 文件。系统级在 `/etc/xdg/autostart/`，用户级覆盖写 `~/.config/autostart/kittytools.desktop`。 |
