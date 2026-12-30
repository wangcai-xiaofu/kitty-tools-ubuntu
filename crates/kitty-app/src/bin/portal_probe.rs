//! portal-probe：XDG Desktop Portal 最小验证（Wayland 可行性验证实验 3 / 4）。
//!
//! 子命令：
//! - `info`：检查 org.freedesktop.portal.Desktop 是否在线，并读取 Screenshot / ScreenCast 版本
//! - `screenshot`：调 Screenshot(interactive=true) 弹 GNOME 选区/截图界面，打印结果文件 URI
//! - `screencast`：创建 ScreenCast 会话选整屏（monitor），打印流数量与尺寸，随后关闭会话
//!
//! 说明：需要在 GNOME Wayland 桌面会话里运行（当前 tty 环境只能 `info` 会失败）。

use std::collections::HashMap;
use zbus::blocking::{Connection, MessageIterator};
use zbus::zvariant::{ObjectPath, OwnedValue, Value};

const PORTAL_DEST: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("info") | None => info(),
        Some("screenshot") => screenshot(args.iter().any(|a| a == "--full") == false),
        Some("screencast") => screencast(),
        Some(other) => Err(format!("未知子命令: {other}")),
    };
    match result {
        Ok(()) => {}
        Err(e) => {
            eprintln!("portal-probe: {e}");
            std::process::exit(1);
        }
    }
}

fn session_conn() -> Result<Connection, String> {
    Connection::session().map_err(|e| format!("连接会话总线失败: {e}"))
}

/// 读取某接口的 version 属性。
fn portal_version(conn: &Connection, interface: &str) -> Result<u32, String> {
    let reply = conn
        .call_method(
            Some(PORTAL_DEST),
            PORTAL_PATH,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(interface, "version"),
        )
        .map_err(|e| format!("读取 {interface}.version 失败: {e}"))?;
    let body = reply.body();
    let value: OwnedValue = body.deserialize().map_err(|e| format!("解析失败: {e}"))?;
    u32::try_from(value).map_err(|e| format!("version 类型不是 u32: {e}"))
}

fn info() -> Result<(), String> {
    let conn = session_conn()?;
    println!("会话总线已连接: {}", conn.unique_name().map(|n| n.to_string()).unwrap_or_default());
    println!("Screenshot portal version: {}", portal_version(&conn, "org.freedesktop.portal.Screenshot")?);
    println!("ScreenCast portal version: {}", portal_version(&conn, "org.freedesktop.portal.ScreenCast")?);
    Ok(())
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

/// 对已订阅的 iterator 等待 Response。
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

fn v_u32(v: u32) -> OwnedValue {
    OwnedValue::try_from(Value::from(v)).expect("u32")
}

fn result_str(results: &HashMap<String, OwnedValue>, key: &str) -> Option<String> {
    results.get(key).and_then(|v| String::try_from(v.try_clone().ok()?).ok())
}

fn screenshot(interactive: bool) -> Result<(), String> {
    let conn = session_conn()?;
    let token = "kittytools_probe_shot";
    let mut iter = subscribe_response(&conn, token)?;

    let opts = options(vec![
        ("handle_token", v_str(token)),
        ("modal", v_bool(true)),
        ("interactive", v_bool(interactive)),
    ]);
    // 实测 GNOME 50 的 portal 后端没有实现 InteractiveScreenshot（UnknownMethod），
    // 只有 Screenshot / PickColor；Screenshot 加 interactive=true 由 GNOME 自己弹选区/截图界面。
    let msg = conn
        .call_method(
            Some(PORTAL_DEST),
            PORTAL_PATH,
            Some("org.freedesktop.portal.Screenshot"),
            "Screenshot",
            &("", opts),
        )
        .map_err(|e| format!("调用 Screenshot 失败: {e}"))?;
    let body = msg.body();
    let handle: ObjectPath = body
        .deserialize()
        .map_err(|e| format!("解析请求对象路径失败: {e}"))?;
    println!("Screenshot 请求已发出: {handle}");

    let (code, results) = await_response(&mut iter)?;
    if code != 0 {
        return Err(format!("用户取消或失败（Response code={code}）"));
    }
    match result_str(&results, "uri") {
        Some(uri) => println!("截图文件 URI: {uri}"),
        None => println!("Response 未带 uri"),
    }
    Ok(())
}

fn screencast() -> Result<(), String> {
    let conn = session_conn()?;

    // 1. CreateSession
    let token = "kittytools_probe_create";
    let mut iter = subscribe_response(&conn, token)?;
    let opts = options(vec![
        ("handle_token", v_str(token)),
        ("session_handle_token", v_str("kittytools_probe_session")),
    ]);
    let msg = conn
        .call_method(
            Some(PORTAL_DEST),
            PORTAL_PATH,
            Some("org.freedesktop.portal.ScreenCast"),
            "CreateSession",
            &(opts,),
        )
        .map_err(|e| format!("CreateSession 调用失败: {e}"))?;
    let body = msg.body();
    let handle: ObjectPath = body
        .deserialize()
        .map_err(|e| format!("解析 CreateSession 请求路径失败: {e}"))?;
    println!("CreateSession 请求: {handle}");
    let (code, results) = await_response(&mut iter)?;
    if code != 0 {
        return Err(format!("CreateSession 失败（code={code}）"));
    }
    let session = result_str(&results, "session_handle")
        .ok_or_else(|| "CreateSession 结果缺少 session_handle".to_string())?;
    println!("会话句柄: {session}");
    let session_path = ObjectPath::try_from(session.clone())
        .map_err(|e| format!("会话句柄不是对象路径: {e}"))?;

    // 2. SelectSources：types = 1（monitor 整屏）
    let token = "kittytools_probe_select";
    let mut iter = subscribe_response(&conn, token)?;
    let opts = options(vec![
        ("handle_token", v_str(token)),
        ("types", v_u32(1)),
        ("multiple", v_bool(false)),
        ("cursor_mode", v_u32(1)),
    ]);
    conn.call_method(
        Some(PORTAL_DEST),
        PORTAL_PATH,
        Some("org.freedesktop.portal.ScreenCast"),
        "SelectSources",
        &(&session_path, opts),
    )
    .map_err(|e| format!("SelectSources 调用失败: {e}"))?;
    let (code, _) = await_response(&mut iter)?;
    if code != 0 {
        return Err(format!("SelectSources 失败（code={code}）"));
    }

    // 3. Start
    let token = "kittytools_probe_start";
    let mut iter = subscribe_response(&conn, token)?;
    let opts = options(vec![("handle_token", v_str(token))]);
    conn.call_method(
        Some(PORTAL_DEST),
        PORTAL_PATH,
        Some("org.freedesktop.portal.ScreenCast"),
        "Start",
        &(&session_path, "", opts),
    )
    .map_err(|e| format!("Start 调用失败: {e}"))?;
    let (code, results) = await_response(&mut iter)?;
    if code != 0 {
        return Err(format!("Start 失败（code={code}）"));
    }
    match results.get("streams") {
        Some(v) => {
            let streams: Vec<(u32, HashMap<String, OwnedValue>)> = v
                .try_clone()
                .ok()
                .and_then(|v| TryInto::try_into(v).ok())
                .unwrap_or_default();
            println!("流数量: {}", streams.len());
            for (node_id, props) in &streams {
                let size = props
                    .get("size")
                    .and_then(|s| s.try_clone().ok())
                    .and_then(|s| <(i32, i32)>::try_from(s).ok());
                println!("  PipeWire node id = {node_id}, size = {size:?}");
            }
        }
        None => println!("Start 结果未带 streams"),
    }

    // 4. Close
    let _ = conn.call_method(
        Some(PORTAL_DEST),
        session.as_str(),
        Some("org.freedesktop.portal.Session"),
        "Close",
        &(),
    );
    println!("会话已关闭");
    Ok(())
}
