//! 常驻进程：D-Bus 服务（`org.kittytools.Daemon`）+ 托盘（SNI）+ GPUI 主循环。
//!
//! 单实例靠抢占总线名 `org.kittytools.Daemon`；抢不到就打印提示后退出。

use crate::dbus_server::{DaemonEvent, DaemonInterface};
use crate::sni;
use crate::ui;
use kitty_core::clipboard::ClipboardStore;
use kitty_core::screenshot::ScreenshotStore;
use kitty_core::translate::TranslateStore;
use kitty_core::config;
use kitty_core::dbus;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc;

/// 启动常驻进程；正常情况下只在退出时返回。
pub fn run() -> Result<(), String> {
    let conn = zbus::blocking::Connection::session()
        .map_err(|e| format!("连接会话总线失败: {e}"))?;

    match conn.request_name(dbus::SERVICE_NAME) {
        Ok(()) => {}
        Err(zbus::Error::NameTaken) => {
            println!("kittytools 已在运行（{}），本次退出", dbus::SERVICE_NAME);
            return Ok(());
        }
        Err(e) => {
            return Err(format!("申请 D-Bus 名 {} 失败: {e}", dbus::SERVICE_NAME));
        }
    }

    let cfg = config::load();
    let (tx, rx) = mpsc::channel::<DaemonEvent>();
    let opened = ClipboardStore::open_default().unwrap_or_else(|e| {
        eprintln!("kittytools: 打开剪贴板数据库失败（使用内存库）: {e}");
        ClipboardStore::open_in_memory(&std::env::temp_dir().join("kittytools-clip-images"))
            .expect("创建内存剪贴板库失败")
    });
    let clipboard_store = Rc::new(RefCell::new(opened));
    let opened_translate = TranslateStore::open_default().unwrap_or_else(|e| {
        eprintln!("kittytools: 打开翻译历史数据库失败（使用内存库）: {e}");
        TranslateStore::open_in_memory().expect("创建内存翻译历史库失败")
    });
    let translate_store = Rc::new(RefCell::new(opened_translate));
    let opened_screenshots = ScreenshotStore::open_default().unwrap_or_else(|e| {
        eprintln!("kittytools: 打开截图历史数据库失败（使用内存库）: {e}");
        ScreenshotStore::open_in_memory().expect("创建内存截图历史库失败")
    });
    let screenshot_store = Rc::new(RefCell::new(opened_screenshots));

    conn.object_server()
        .at(dbus::OBJECT_PATH, DaemonInterface::new(tx.clone()))
        .map_err(|e| format!("注册 {} 失败: {e}", dbus::OBJECT_PATH))?;
    conn.object_server()
        .at(dbus::SNI_PATH, sni::SniInterface::new(tx.clone()))
        .map_err(|e| format!("注册托盘对象失败: {e}"))?;
    conn.object_server()
        .at(
            dbus::MENU_PATH,
            sni::MenuInterface::new(tx.clone(), cfg.language),
        )
        .map_err(|e| format!("注册托盘菜单失败: {e}"))?;

    if let Err(e) = sni::register_with_watcher(&conn) {
        println!("kittytools: 未找到 StatusNotifierWatcher（GNOME 需启用 AppIndicator 扩展），托盘图标暂不显示: {e}");
    }

    if has_display() {
        ui::run(rx, tx, clipboard_store, translate_store, screenshot_store);
    } else {
        headless_loop(rx, clipboard_store);
    }
    Ok(())
}

fn has_display() -> bool {
    ["WAYLAND_DISPLAY", "DISPLAY"]
        .iter()
        .any(|k| std::env::var(k).map(|v| !v.is_empty()).unwrap_or(false))
}

/// 没有图形会话时仍然提供 D-Bus 服务（便于 tty 下测试与后台运行）。
fn headless_loop(
    events: mpsc::Receiver<DaemonEvent>,
    clipboard_store: Rc<RefCell<ClipboardStore>>,
) {
    println!("kittytools: 未检测到图形会话（WAYLAND_DISPLAY / DISPLAY），以无界面模式运行");
    for event in events {
        match event {
            DaemonEvent::Quit => break,
            DaemonEvent::OpenWindow
            | DaemonEvent::OpenMain
            | DaemonEvent::OpenLauncher
            | DaemonEvent::OpenClipboard
            | DaemonEvent::TranslateRequested { .. }
            | DaemonEvent::TakeScreenshot
            | DaemonEvent::TakeOcr
            | DaemonEvent::OpenScreenshotHistory
            | DaemonEvent::LongShotFrame { .. }
            | DaemonEvent::LongShotFinish { .. }
            | DaemonEvent::LongShotCancel { .. }
            | DaemonEvent::FrozenCapture { .. }
            | DaemonEvent::CaptureFailed { .. }
            | DaemonEvent::SelectionConfirmed { .. }
            | DaemonEvent::SelectionCancelled { .. }
            | DaemonEvent::CloseSelect
            | DaemonEvent::OpenAnnotate { .. }
            | DaemonEvent::OpenOcrWindow { .. }
            | DaemonEvent::OpenOcrFrame { .. }
            | DaemonEvent::OpenPin { .. } => {
                println!("kittytools: 无图形会话，忽略打开窗口/启动器/剪贴板/翻译/截图请求");
            }
            DaemonEvent::ClipboardCaptured {
                kind,
                payload,
                source,
                title,
            } => {
                let clip_config = config::load();
                let result = crate::clipboard_ui::record_capture(
                    &mut clipboard_store.borrow_mut(),
                    &clip_config,
                    &kind,
                    &payload,
                    &source,
                    &title,
                );
                println!("kittytools: 剪贴板采集结果: {result:?}");
            }
        }
    }
}
