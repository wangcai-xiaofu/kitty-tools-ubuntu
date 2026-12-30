//! daemon 调用 GNOME 扩展私有 D-Bus 对象（`org.kittytools.Extension`）。
//!
//! 扩展负责抓屏（`Shell.Screenshot` 内部 API 只能在扩展进程里用），
//! daemon 只发指令；扩展不在线时返回错误，由调用方决定回退或提示。

use kitty_core::dbus;

const EXTENSION_IFACE: &str = "org.kittytools.Extension";
const EXTENSION_PATH: &str = "/org/kittytools/Extension";

fn call(method: &str, body: &(impl serde::Serialize + zbus::zvariant::DynamicType)) -> Result<(), String> {
    let conn = zbus::blocking::Connection::session()
        .map_err(|e| format!("连接会话总线失败: {e}"))?;
    conn.call_method(
        Some(dbus::EXTENSION_BUS_NAME),
        EXTENSION_PATH,
        Some(EXTENSION_IFACE),
        method,
        body,
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// 让扩展抓一张整屏冻结帧；kind 为 `screen` 或 `long`。
pub fn start_capture(kind: &str) -> Result<(), String> {
    call("StartCapture", &(kind,))
}

/// 让扩展开始按固定选区连续抓帧（每帧在扩展侧裁剪成选区大小）。
pub fn start_long_shot(
    session: &str,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    image_width: i32,
    image_height: i32,
) -> Result<(), String> {
    call(
        "StartLongShot",
        &(session, x, y, width, height, image_width, image_height),
    )
}

/// 让扩展结束并丢弃长截图会话。
pub fn cancel_long_shot(session: &str) -> Result<(), String> {
    call("CancelLongShot", &(session,))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_capture_without_extension_fails_gracefully() {
        // 没有会话总线时也必须返回 Err 而不是 panic。
        let _ = start_capture("screen");
    }
}
