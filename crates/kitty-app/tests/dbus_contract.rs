//! D-Bus 契约集成测试（对应 `docs/dbus-api.md`）。
//!
//! 需要会话总线；没有总线时跳过并打印原因。推荐运行方式：
//!
//! ```bash
//! dbus-run-session -- cargo test -p kitty-app
//! ```

use kitty_app::dbus_server::{DaemonEvent, DaemonInterface};
use kitty_core::dbus;
use std::time::Duration;

fn session_conn() -> Option<zbus::blocking::Connection> {
    match zbus::blocking::Connection::session() {
        Ok(conn) => Some(conn),
        Err(e) => {
            eprintln!("跳过 D-Bus 集成测试（没有会话总线）: {e}");
            None
        }
    }
}

#[test]
fn ping_register_and_trigger_over_bus() {
    let Some(service) = session_conn() else {
        return;
    };
    let (tx, rx) = std::sync::mpsc::channel();
    service
        .object_server()
        .at(dbus::OBJECT_PATH, DaemonInterface::new(tx))
        .expect("注册 DaemonInterface");
    let dest = service.unique_name().expect("unique name").to_string();

    let client = session_conn().expect("client conn");

    // Ping -> 版本号
    let reply = client
        .call_method(
            Some(dest.as_str()),
            dbus::OBJECT_PATH,
            Some(dbus::INTERFACE_NAME),
            "Ping",
            &(),
        )
        .expect("Ping");
    let version: String = reply.body().deserialize().expect("Ping 返回字符串");
    assert_eq!(version, dbus::VERSION);

    // RegisterHotkey：幂等，返回 true
    for _ in 0..2 {
        let reply = client
            .call_method(
                Some(dest.as_str()),
                dbus::OBJECT_PATH,
                Some(dbus::INTERFACE_NAME),
                "RegisterHotkey",
                &(dbus::action::LAUNCHER, dbus::DEFAULT_HOTKEY_ID),
            )
            .expect("RegisterHotkey");
        let ok: bool = reply.body().deserialize().expect("RegisterHotkey 返回 bool");
        assert!(ok);
    }

    // TriggerAction -> 转发到事件通道
    client
        .call_method(
            Some(dest.as_str()),
            dbus::OBJECT_PATH,
            Some(dbus::INTERFACE_NAME),
            "TriggerAction",
            &(dbus::action::OPEN_WINDOW, dbus::DEFAULT_HOTKEY_ID),
        )
        .expect("TriggerAction");
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(2)).expect("收到事件"),
        DaemonEvent::OpenWindow
    );

    // TriggerAction(translate) -> 空文本翻译请求
    client
        .call_method(
            Some(dest.as_str()),
            dbus::OBJECT_PATH,
            Some(dbus::INTERFACE_NAME),
            "TriggerAction",
            &(dbus::action::TRANSLATE, dbus::DEFAULT_HOTKEY_ID),
        )
        .expect("TriggerAction(translate)");
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(2)).expect("收到事件"),
        DaemonEvent::TranslateRequested {
            text: String::new()
        }
    );

    // TranslateText -> 带文本翻译请求
    client
        .call_method(
            Some(dest.as_str()),
            dbus::OBJECT_PATH,
            Some(dbus::INTERFACE_NAME),
            "TranslateText",
            &("hello",),
        )
        .expect("TranslateText");
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(2)).expect("收到事件"),
        DaemonEvent::TranslateRequested {
            text: "hello".to_string()
        }
    );

    // TriggerAction(screenshot) / (screenshot-history)
    client
        .call_method(
            Some(dest.as_str()),
            dbus::OBJECT_PATH,
            Some(dbus::INTERFACE_NAME),
            "TriggerAction",
            &(dbus::action::SCREENSHOT, dbus::DEFAULT_HOTKEY_ID),
        )
        .expect("TriggerAction(screenshot)");
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(2)).expect("收到事件"),
        DaemonEvent::TakeScreenshot
    );
    client
        .call_method(
            Some(dest.as_str()),
            dbus::OBJECT_PATH,
            Some(dbus::INTERFACE_NAME),
            "TriggerAction",
            &(dbus::action::SCREENSHOT_HISTORY, dbus::DEFAULT_HOTKEY_ID),
        )
        .expect("TriggerAction(screenshot-history)");
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(2)).expect("收到事件"),
        DaemonEvent::OpenScreenshotHistory
    );

    // 冻结帧与失败上报（自定义选区 / 长截图流程）
    client
        .call_method(
            Some(dest.as_str()),
            dbus::OBJECT_PATH,
            Some(dbus::INTERFACE_NAME),
            "FrozenCapture",
            &("screen", "", "/tmp/frozen.png", 1920i32, 1080i32),
        )
        .expect("FrozenCapture");
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(2)).expect("收到事件"),
        DaemonEvent::FrozenCapture {
            kind: "screen".into(),
            session: String::new(),
            path: "/tmp/frozen.png".into(),
            width: 1920,
            height: 1080,
        }
    );
    client
        .call_method(
            Some(dest.as_str()),
            dbus::OBJECT_PATH,
            Some(dbus::INTERFACE_NAME),
            "CaptureFailed",
            &("long", "抓冻结帧失败"),
        )
        .expect("CaptureFailed");
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(2)).expect("收到事件"),
        DaemonEvent::CaptureFailed {
            kind: "long".into(),
            message: "抓冻结帧失败".into(),
        }
    );

    // 长截图三件套
    client
        .call_method(
            Some(dest.as_str()),
            dbus::OBJECT_PATH,
            Some(dbus::INTERFACE_NAME),
            "LongScreenshotFrame",
            &("s1", "/tmp/frame-0.png", 1280i32, 720i32),
        )
        .expect("LongScreenshotFrame");
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(2)).expect("收到事件"),
        DaemonEvent::LongShotFrame {
            session: "s1".into(),
            path: "/tmp/frame-0.png".into(),
            width: 1280,
            height: 720,
        }
    );
    client
        .call_method(
            Some(dest.as_str()),
            dbus::OBJECT_PATH,
            Some(dbus::INTERFACE_NAME),
            "LongScreenshotFinish",
            &("s1",),
        )
        .expect("LongScreenshotFinish");
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(2)).expect("收到事件"),
        DaemonEvent::LongShotFinish {
            session: "s1".into()
        }
    );
    client
        .call_method(
            Some(dest.as_str()),
            dbus::OBJECT_PATH,
            Some(dbus::INTERFACE_NAME),
            "LongScreenshotCancel",
            &("s2",),
        )
        .expect("LongScreenshotCancel");
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(2)).expect("收到事件"),
        DaemonEvent::LongShotCancel {
            session: "s2".into()
        }
    );

    // 未知 action 不报错
    client
        .call_method(
            Some(dest.as_str()),
            dbus::OBJECT_PATH,
            Some(dbus::INTERFACE_NAME),
            "TriggerAction",
            &("no-such-action", "x"),
        )
        .expect("未知 action 不应报错");
    assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
}

#[test]
fn daemon_binary_serves_bus_name_and_quits() {
    let Some(check) = session_conn() else {
        return;
    };
    drop(check);

    let exe = env!("CARGO_BIN_EXE_kittytools");
    let mut child = std::process::Command::new(exe)
        .arg("daemon")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("启动 kittytools daemon");

    let client = zbus::blocking::Connection::session().expect("client conn");
    // 等 daemon 抢到总线名（最多约 5 秒）
    let mut pong = None;
    for _ in 0..50 {
        std::thread::sleep(Duration::from_millis(100));
        let call = client.call_method(
            Some(dbus::SERVICE_NAME),
            dbus::OBJECT_PATH,
            Some(dbus::INTERFACE_NAME),
            "Ping",
            &(),
        );
        if let Ok(reply) = call {
            if let Ok(version) = reply.body().deserialize::<String>() {
                pong = Some(version);
                break;
            }
        }
    }
    assert_eq!(pong.as_deref(), Some(dbus::VERSION), "daemon 应响应 Ping");

    // TriggerAction(quit) 让 daemon 退出；进程可能在回复前就退出（NoReply），忽略错误。
    let _ = client.call_method(
        Some(dbus::SERVICE_NAME),
        dbus::OBJECT_PATH,
        Some(dbus::INTERFACE_NAME),
        "TriggerAction",
        &(dbus::action::QUIT, dbus::DEFAULT_HOTKEY_ID),
    );

    let mut exited = false;
    for _ in 0..50 {
        if let Ok(Some(_)) = child.try_wait() {
            exited = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if !exited {
        let _ = child.kill();
        let _ = child.wait();
    }
    assert!(exited, "daemon 应在 quit 后退出");
}
