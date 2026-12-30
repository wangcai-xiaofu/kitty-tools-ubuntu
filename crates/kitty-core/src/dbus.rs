//! D-Bus 接口契约常量。
//!
//! 唯一契约来源是 `docs/dbus-api.md`，本文件是其代码镜像。改动接口前先改文档。

/// 会话总线上的服务名。daemon 通过持有该名字实现单实例。
pub const SERVICE_NAME: &str = "org.kittytools.Daemon";
/// 对象路径。
pub const OBJECT_PATH: &str = "/org/kittytools/Daemon";
/// 主接口名。
pub const INTERFACE_NAME: &str = "org.kittytools.Daemon";
/// GNOME 扩展私有对象所在的总线名（daemon 通过它让扩展抓屏）。
pub const EXTENSION_BUS_NAME: &str = "org.kittytools.Extension";
/// GNOME 扩展私有对象路径。
pub const EXTENSION_OBJECT_PATH: &str = "/org/kittytools/Extension";
/// GNOME 扩展私有接口名。
pub const EXTENSION_INTERFACE_NAME: &str = "org.kittytools.Extension";
/// StatusNotifierItem 的注册路径（托盘）。
pub const SNI_PATH: &str = "/org/kittytools/StatusNotifierItem";
/// StatusNotifierItem 在 StatusNotifierWatcher 上的对象路径。
pub const SNI_WATCHER_PATH: &str = "/StatusNotifierWatcher";
/// 托盘菜单（com.canonical.dbusmenu）对象路径。
pub const MENU_PATH: &str = "/org/kittytools/Menu";
/// 菜单接口名。
pub const MENU_INTERFACE: &str = "com.canonical.dbusmenu";

/// 动作标识：后续阶段的功能入口。P0 只有 launcher 与 open-window。
pub mod action {
    /// 呼出启动器（P1 实现，P0 仅登记）。
    pub const LAUNCHER: &str = "launcher";
    /// 打开主窗口（骨架窗口）。
    pub const OPEN_WINDOW: &str = "open-window";
    /// 呼出（或收起）剪贴板与片段面板（P2）。
    pub const CLIPBOARD: &str = "clipboard";
    /// 打开翻译浮窗（P3）。
    pub const TRANSLATE: &str = "translate";
    /// 交互式截图（P4，走 XDG portal 的 Screenshot）。
    pub const SCREENSHOT: &str = "screenshot";
    /// 打开（或收起）截图历史面板（P4）。
    pub const SCREENSHOT_HISTORY: &str = "screenshot-history";
    /// 交互式 OCR：抓整屏冻结帧 → 选区 → 识别文字（P4 补充）。
    pub const OCR: &str = "ocr";
    /// 退出常驻进程。
    pub const QUIT: &str = "quit";
}

/// 热键登记的默认 id：扩展注册快捷键时使用。
pub const DEFAULT_HOTKEY_ID: &str = "default";

/// 版本信息：随 daemon 二进制编译。
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
