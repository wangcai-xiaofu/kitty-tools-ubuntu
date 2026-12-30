//! D-Bus 服务：`org.kittytools.Daemon`（契约见 `docs/dbus-api.md`）。
//!
//! 常驻进程在后台线程里跑 zbus blocking；本接口只做登记与转发，
//! 需要 UI 响应的事件经 `std::sync::mpsc` 发给主线程（GPUI）。

use kitty_core::dbus;
use std::sync::mpsc::Sender;
use std::sync::Mutex;

/// 后台线程发给主线程的事件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DaemonEvent {
    /// 打开设置窗口（托盘 / 启动器 / TriggerAction("open-window"|"settings")）。
    OpenWindow,
    /// 打开主界面窗口（托盘图标点击 / ShowMain / TriggerAction("main")）。
    OpenMain,
    /// 呼出（或收起）启动器面板。
    OpenLauncher,
    /// 呼出（或收起）剪贴板与片段面板。
    OpenClipboard,
    /// 扩展上报了一次剪贴板变化（kind = text/image，图片 payload 为 base64）。
    ClipboardCaptured {
        kind: String,
        payload: String,
        source: String,
        title: String,
    },
    /// 打开翻译浮窗并翻译给定文本（空串 = 打开输入翻译）。
    TranslateRequested {
        text: String,
    },
    /// 交互式截图（P4，走 XDG portal）。
    TakeScreenshot,
    /// 交互式 OCR：抓冻结帧 → 选区 → 识别文字。
    TakeOcr,
    /// 打开截图历史面板（P4）。
    OpenScreenshotHistory,
    /// 长截图的一帧（扩展已把聚焦窗口内容存成 PNG）。
    LongShotFrame {
        session: String,
        path: String,
        width: u32,
        height: u32,
    },
    /// 长截图结束（正常结束 = 保存拼接结果）。
    LongShotFinish { session: String },
    /// 长截图取消（用户切走焦点、窗口关闭或超时）。
    LongShotCancel { session: String },
    /// 扩展抓到了整屏冻结帧，等待用户拖选区域（kind = screen / long）。
    FrozenCapture {
        kind: String,
        session: String,
        path: String,
        width: u32,
        height: u32,
    },
    /// 扩展抓帧失败（kind = screen / long）。
    CaptureFailed { kind: String, message: String },
    /// 选区确认（UI 线程内部事件）。
    SelectionConfirmed {
        kind: String,
        session: String,
        path: String,
        image_width: u32,
        image_height: u32,
        rect: (u32, u32, u32, u32),
    },
    /// 选区取消（UI 线程内部事件）。
    SelectionCancelled {
        kind: String,
        session: String,
        path: String,
    },
    /// 关闭选区窗口（截图失败等收尾，UI 线程内部事件）。
    CloseSelect,
    /// 打开标注编辑器（截图完成后自动打开，或历史面板 Ctrl+E 重新编辑）。
    OpenAnnotate {
        path: String,
        base_path: String,
        history_id: Option<i64>,
        annotations: String,
    },
    /// 打开 OCR 结果窗并识别指定图片。
    OpenOcrWindow { path: String },
    /// 打开 OCR 结果窗并识别内存里的选区裁剪图（OCR 快捷键用）。
    OpenOcrFrame { frame: kitty_core::screenshot::Frame },
    /// 打开钉图浮窗显示指定图片。
    OpenPin { path: String },
    /// 退出常驻进程。
    Quit,
}

/// 已登记的热键（扩展调 RegisterHotkey 记录，P0 只保存不使用）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RegisteredHotkey {
    pub action: String,
    pub id: String,
}

/// D-Bus 接口实现体。所有状态用 Mutex 包住，供后台线程与测试共享。
pub struct DaemonInterface {
    events: Sender<DaemonEvent>,
    hotkeys: Mutex<Vec<RegisteredHotkey>>,
}

impl DaemonInterface {
    pub fn new(events: Sender<DaemonEvent>) -> Self {
        DaemonInterface {
            events,
            hotkeys: Mutex::new(Vec::new()),
        }
    }

    /// 当前登记表快照（测试与调试用）。
    pub fn hotkeys(&self) -> Vec<RegisteredHotkey> {
        self.hotkeys.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

#[zbus::interface(name = "org.kittytools.Daemon")]
impl DaemonInterface {
    /// 探活；返回 daemon 版本号字符串。
    fn ping(&self) -> String {
        dbus::VERSION.to_string()
    }

    /// 登记一个热键（action 为动作名，id 为该动作下的实例标识）。幂等；总返回 true。
    fn register_hotkey(&self, action: String, id: String) -> bool {
        let mut guard = match self.hotkeys.lock() {
            Ok(g) => g,
            Err(_) => return false,
        };
        let hk = RegisteredHotkey { action, id };
        if !guard.contains(&hk) {
            guard.push(hk);
        }
        true
    }

    /// 由 GNOME 扩展在快捷键触发时调用；按 action 转发给 UI 线程。
    fn trigger_action(&self, action: String, id: String) {
        let event = match action.as_str() {
            dbus::action::LAUNCHER => Some(DaemonEvent::OpenLauncher),
            dbus::action::OPEN_WINDOW => Some(DaemonEvent::OpenWindow),
            // 主界面与设置：托盘菜单与主界面按钮共用。
            "main" => Some(DaemonEvent::OpenMain),
            "settings" => Some(DaemonEvent::OpenWindow),
            dbus::action::CLIPBOARD => Some(DaemonEvent::OpenClipboard),
            dbus::action::TRANSLATE => Some(DaemonEvent::TranslateRequested {
                text: String::new(),
            }),
            dbus::action::SCREENSHOT => Some(DaemonEvent::TakeScreenshot),
            dbus::action::SCREENSHOT_HISTORY => Some(DaemonEvent::OpenScreenshotHistory),
            dbus::action::OCR => Some(DaemonEvent::TakeOcr),
            dbus::action::QUIT => Some(DaemonEvent::Quit),
            other => {
                eprintln!("kittytools daemon: 未实现的 action: {other} (id={id})");
                None
            }
        };
        if let Some(ev) = event {
            let _ = self.events.send(ev);
        }
    }

    /// 打开主界面窗口（托盘菜单 / 外部脚本调用）。
    fn show_main(&self) {
        let _ = self.events.send(DaemonEvent::OpenMain);
    }

    /// 由 GNOME 扩展在剪贴板变化时调用，转发给 UI 线程做过滤与持久化。
    /// kind: "text"（payload 为正文）或 "image"（payload 为 PNG 的 base64）。
    fn record_clipboard(&self, kind: String, payload: String, source: String, title: String) {
        let _ = self.events.send(DaemonEvent::ClipboardCaptured {
            kind,
            payload,
            source,
            title,
        });
    }

    /// 扩展在翻译快捷键触发时调用：读取了主选区 / 剪贴板文本就传进来，空串打开输入翻译。
    fn translate_text(&self, text: String) {
        let _ = self
            .events
            .send(DaemonEvent::TranslateRequested { text });
    }

    /// 扩展抓到的长截图单帧（focus 窗口内容已写到 path 指向的 PNG）。
    fn long_screenshot_frame(&self, session: String, path: String, width: i32, height: i32) {
        let _ = self.events.send(DaemonEvent::LongShotFrame {
            session,
            path,
            width: width.max(0) as u32,
            height: height.max(0) as u32,
        });
    }

    /// 结束长截图并保存拼接结果。
    fn long_screenshot_finish(&self, session: String) {
        let _ = self.events.send(DaemonEvent::LongShotFinish { session });
    }

    /// 取消长截图（不落盘）。
    fn long_screenshot_cancel(&self, session: String) {
        let _ = self.events.send(DaemonEvent::LongShotCancel { session });
    }

    /// 扩展抓到了整屏冻结帧，等待用户自绘选区。
    fn frozen_capture(
        &self,
        kind: String,
        session: String,
        path: String,
        width: i32,
        height: i32,
    ) {
        let _ = self.events.send(DaemonEvent::FrozenCapture {
            kind,
            session,
            path,
            width: width.max(0) as u32,
            height: height.max(0) as u32,
        });
    }

    /// 扩展抓帧失败（无法截图时通知用户）。
    fn capture_failed(&self, kind: String, message: String) {
        let _ = self
            .events
            .send(DaemonEvent::CaptureFailed { kind, message });
    }

    /// 剪贴板变化信号（预留；当前采集走 RecordClipboard 方法调用）。
    #[zbus(signal)]
    async fn clipboard_changed(
        signal_emitter: &zbus::object_server::SignalEmitter<'_>,
        kind: &str,
        payload: &str,
    ) -> zbus::Result<()>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn register_hotkey_is_idempotent() {
        let (tx, _rx) = mpsc::channel();
        let iface = DaemonInterface::new(tx);
        assert!(iface.register_hotkey("launcher".into(), "default".into()));
        assert!(iface.register_hotkey("launcher".into(), "default".into()));
        assert_eq!(iface.hotkeys().len(), 1);
        assert!(iface.register_hotkey("open-window".into(), "tray".into()));
        assert_eq!(iface.hotkeys().len(), 2);
    }

    #[test]
    fn trigger_action_forwards_known_actions() {
        let (tx, rx) = mpsc::channel();
        let iface = DaemonInterface::new(tx);
        iface.trigger_action("open-window".into(), "default".into());
        iface.trigger_action("main".into(), "default".into());
        iface.trigger_action("settings".into(), "default".into());
        iface.trigger_action("launcher".into(), "default".into());
        iface.trigger_action("clipboard".into(), "default".into());
        iface.trigger_action("translate".into(), "default".into());
        iface.trigger_action("screenshot".into(), "default".into());
        iface.trigger_action("screenshot-history".into(), "default".into());
        iface.trigger_action("ocr".into(), "default".into());
        iface.trigger_action("quit".into(), "default".into());
        iface.trigger_action("unknown".into(), "default".into());
        assert_eq!(rx.try_recv().unwrap(), DaemonEvent::OpenWindow);
        assert_eq!(rx.try_recv().unwrap(), DaemonEvent::OpenMain);
        assert_eq!(rx.try_recv().unwrap(), DaemonEvent::OpenWindow);
        assert_eq!(rx.try_recv().unwrap(), DaemonEvent::OpenLauncher);
        assert_eq!(rx.try_recv().unwrap(), DaemonEvent::OpenClipboard);
        assert_eq!(
            rx.try_recv().unwrap(),
            DaemonEvent::TranslateRequested { text: String::new() }
        );
        assert_eq!(rx.try_recv().unwrap(), DaemonEvent::TakeScreenshot);
        assert_eq!(rx.try_recv().unwrap(), DaemonEvent::OpenScreenshotHistory);
        assert_eq!(rx.try_recv().unwrap(), DaemonEvent::TakeOcr);
        assert_eq!(rx.try_recv().unwrap(), DaemonEvent::Quit);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn show_main_forwards_event() {
        let (tx, rx) = mpsc::channel();
        let iface = DaemonInterface::new(tx);
        iface.show_main();
        assert_eq!(rx.try_recv().unwrap(), DaemonEvent::OpenMain);
    }

    #[test]
    fn translate_text_forwards_event() {
        let (tx, rx) = mpsc::channel();
        let iface = DaemonInterface::new(tx);
        iface.translate_text("hello".into());
        assert_eq!(
            rx.try_recv().unwrap(),
            DaemonEvent::TranslateRequested {
                text: "hello".into()
            }
        );
    }

    #[test]
    fn long_screenshot_events_forward() {
        let (tx, rx) = mpsc::channel();
        let iface = DaemonInterface::new(tx);
        iface.long_screenshot_frame("s1".into(), "/tmp/a.png".into(), 100, 200);
        iface.long_screenshot_finish("s1".into());
        iface.long_screenshot_cancel("s2".into());
        assert_eq!(
            rx.try_recv().unwrap(),
            DaemonEvent::LongShotFrame {
                session: "s1".into(),
                path: "/tmp/a.png".into(),
                width: 100,
                height: 200,
            }
        );
        assert_eq!(
            rx.try_recv().unwrap(),
            DaemonEvent::LongShotFinish { session: "s1".into() }
        );
        assert_eq!(
            rx.try_recv().unwrap(),
            DaemonEvent::LongShotCancel { session: "s2".into() }
        );
    }

    #[test]
    fn frozen_capture_events_forward() {
        let (tx, rx) = mpsc::channel();
        let iface = DaemonInterface::new(tx);
        iface.frozen_capture("long".into(), "s1".into(), "/tmp/f.png".into(), 1920, 1080);
        iface.capture_failed("screen".into(), "无法截图".into());
        assert_eq!(
            rx.try_recv().unwrap(),
            DaemonEvent::FrozenCapture {
                kind: "long".into(),
                session: "s1".into(),
                path: "/tmp/f.png".into(),
                width: 1920,
                height: 1080,
            }
        );
        assert_eq!(
            rx.try_recv().unwrap(),
            DaemonEvent::CaptureFailed {
                kind: "screen".into(),
                message: "无法截图".into(),
            }
        );
    }

    #[test]
    fn record_clipboard_forwards_event() {
        let (tx, rx) = mpsc::channel();
        let iface = DaemonInterface::new(tx);
        iface.record_clipboard(
            "text".into(),
            "hello".into(),
            "net.imput.helium".into(),
            "GitLab".into(),
        );
        assert_eq!(
            rx.try_recv().unwrap(),
            DaemonEvent::ClipboardCaptured {
                kind: "text".into(),
                payload: "hello".into(),
                source: "net.imput.helium".into(),
                title: "GitLab".into(),
            }
        );
    }
}
