//! XDG Desktop Portal 的最小封装（P4）：交互式截图 + 目录选择器。
//!
//! - 截图：`org.freedesktop.portal.Screenshot.Screenshot(interactive = true)`，
//!   GNOME 50 没有 `InteractiveScreenshot`，只能这样弹它自己的选区界面。
//! - 目录：`org.freedesktop.portal.FileChooser.OpenFile(directory = true)`。
//!
//! 两个调用都会阻塞等用户在桌面里操作完，调用方应放到后台线程。

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};
use zbus::blocking::{Connection, MessageIterator};
use zbus::zvariant::{ObjectPath, OwnedValue, Value};

const PORTAL_DEST: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";

/// 截图请求的失败原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PortalError {
    /// 用户取消。
    Cancelled,
    /// 其他失败。
    Failed(String),
}

impl std::fmt::Display for PortalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PortalError::Cancelled => write!(f, "用户取消"),
            PortalError::Failed(e) => write!(f, "{e}"),
        }
    }
}

fn session_conn() -> Result<Connection, String> {
    Connection::session().map_err(|e| format!("连接会话总线失败: {e}"))
}

fn token(prefix: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("kittytools_{prefix}_{nanos}")
}

/// 按 portal 规范计算可预测的请求对象路径。
fn request_path(conn: &Connection, token: &str) -> String {
    let sender = conn
        .unique_name()
        .map(|n| n.to_string())
        .unwrap_or_default()
        .trim_start_matches(':')
        .replace('.', "_");
    format!("{PORTAL_PATH}/request/{sender}/{token}")
}

/// 在发出请求方法前先建好 Response 订阅。
fn subscribe_response(conn: &Connection, token: &str) -> Result<MessageIterator, String> {
    let path = request_path(conn, token);
    let rule = format!(
        "type='signal',sender='{PORTAL_DEST}',interface='org.freedesktop.portal.Request',member='Response',path='{path}'"
    );
    MessageIterator::for_match_rule(rule.as_str(), conn, Some(8))
        .map_err(|e| format!("订阅 Response 信号失败: {e}"))
}

/// 等待 Response 信号，返回 (code, results)。
fn await_response(iter: &mut MessageIterator) -> Result<(u32, HashMap<String, OwnedValue>), String> {
    let msg = iter
        .next()
        .ok_or_else(|| "信号流结束".to_string())?
        .map_err(|e| format!("接收信号失败: {e}"))?;
    let body = msg.body();
    body.deserialize::<(u32, HashMap<String, OwnedValue>)>()
        .map_err(|e| format!("解析 Response 失败: {e}"))
}

fn options(pairs: Vec<(&str, OwnedValue)>) -> HashMap<String, OwnedValue> {
    pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

fn v_str(s: &str) -> OwnedValue {
    OwnedValue::try_from(Value::from(s.to_string())).expect("string")
}

fn v_bool(b: bool) -> OwnedValue {
    OwnedValue::try_from(Value::from(b)).expect("bool")
}

fn result_str(results: &HashMap<String, OwnedValue>, key: &str) -> Option<String> {
    results
        .get(key)
        .and_then(|v| String::try_from(v.try_clone().ok()?).ok())
}

/// 把 `file://` URI 转成本地路径（做百分号解码）。
pub fn file_uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let path_part = match rest.find('/') {
        Some(0) => rest,
        Some(idx) => &rest[idx..],
        None => return None,
    };
    let mut bytes: Vec<u8> = Vec::with_capacity(path_part.len());
    let raw = path_part.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%' && i + 2 < raw.len() {
            let hex = std::str::from_utf8(&raw[i + 1..i + 3]).ok();
            if let Some(v) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                bytes.push(v);
                i += 3;
                continue;
            }
        }
        bytes.push(raw[i]);
        i += 1;
    }
    Some(PathBuf::from(String::from_utf8_lossy(&bytes).to_string()))
}

/// 弹出 GNOME 的交互式截图界面；返回 portal 写出的 PNG 路径。
pub fn request_screenshot_interactive() -> Result<PathBuf, PortalError> {
    let conn = session_conn().map_err(PortalError::Failed)?;
    let token = token("shot");
    let mut iter = subscribe_response(&conn, &token).map_err(PortalError::Failed)?;
    let opts = options(vec![
        ("handle_token", v_str(&token)),
        ("modal", v_bool(true)),
        ("interactive", v_bool(true)),
    ]);
    let msg = conn
        .call_method(
            Some(PORTAL_DEST),
            PORTAL_PATH,
            Some("org.freedesktop.portal.Screenshot"),
            "Screenshot",
            &("", opts),
        )
        .map_err(|e| PortalError::Failed(format!("调用 Screenshot 失败: {e}")))?;
    {
        let body = msg.body();
        let _handle: ObjectPath = body
            .deserialize()
            .map_err(|e| PortalError::Failed(format!("解析请求对象路径失败: {e}")))?;
    }
    let (code, results) = await_response(&mut iter).map_err(PortalError::Failed)?;
    if code == 1 {
        return Err(PortalError::Cancelled);
    }
    if code != 0 {
        return Err(PortalError::Failed(format!("portal 返回错误（code={code}）")));
    }
    let uri = result_str(&results, "uri")
        .ok_or_else(|| PortalError::Failed("portal 结果缺少 uri".to_string()))?;
    file_uri_to_path(&uri)
        .ok_or_else(|| PortalError::Failed(format!("无法解析截图 URI: {uri}")))
}

/// 弹出目录选择器；用户取消返回 `Ok(None)`。
pub fn pick_folder(title: &str) -> Result<Option<PathBuf>, String> {
    let conn = session_conn()?;
    let token = token("folder");
    let mut iter = subscribe_response(&conn, &token)?;
    let opts = options(vec![
        ("handle_token", v_str(&token)),
        ("directory", v_bool(true)),
        ("multiple", v_bool(false)),
    ]);
    let msg = conn
        .call_method(
            Some(PORTAL_DEST),
            PORTAL_PATH,
            Some("org.freedesktop.portal.FileChooser"),
            "OpenFile",
            &("", title, opts),
        )
        .map_err(|e| format!("调用 FileChooser 失败: {e}"))?;
    {
        let body = msg.body();
        let _handle: ObjectPath = body
            .deserialize()
            .map_err(|e| format!("解析请求对象路径失败: {e}"))?;
    }
    let (code, results) = await_response(&mut iter)?;
    if code == 1 {
        return Ok(None);
    }
    if code != 0 {
        return Err(format!("FileChooser 返回错误（code={code}）"));
    }
    let Some(value) = results.get("uris") else {
        return Ok(None);
    };
    let uris: Vec<String> = value
        .try_clone()
        .ok()
        .and_then(|v| Vec::<String>::try_from(v).ok())
        .unwrap_or_default();
    Ok(uris.first().and_then(|u| file_uri_to_path(u)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_to_path_decodes_percent() {
        assert_eq!(
            file_uri_to_path("file:///home/u/Pictures/Screenshot.png"),
            Some(PathBuf::from("/home/u/Pictures/Screenshot.png"))
        );
        assert_eq!(
            file_uri_to_path("file:///home/u/My%20Shots/a%2Bb.png"),
            Some(PathBuf::from("/home/u/My Shots/a+b.png"))
        );
        assert_eq!(file_uri_to_path("/plain/path"), None);
    }

    #[test]
    fn token_is_unique() {
        let a = token("shot");
        let b = token("shot");
        assert_ne!(a, b);
        assert!(a.starts_with("kittytools_shot_"));
    }
}
