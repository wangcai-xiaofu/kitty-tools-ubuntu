//! 片段与占位符展开。
//! 支持 `{date}`、`{time}`、`{datetime}`、`{uuid}`、`{cursor}`、`{input:名称}`、`{input}`；
//! 不认识的 `{...}` 原样保留。占位符展开不引入额外依赖（本地时间用 libc）。

use std::sync::atomic::{AtomicU64, Ordering};

/// 片段输入占位符（`{input}` / `{input:名称}`）的顺序与显示名。
pub fn input_placeholders(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = body.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'{' {
            if let Some(rel) = body[i + 1..].find('}') {
                let end = i + 1 + rel;
                let inner = &body[i + 1..end];
                if inner == "input" {
                    out.push(String::new());
                } else if let Some(label) = inner.strip_prefix("input:") {
                    out.push(label.trim().to_string());
                }
                i = end + 1;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// 展开片段。`inputs` 按 `input_placeholders` 的顺序提供，缺失的按空串处理。
pub fn expand(body: &str, now: f64, uuid: &str, inputs: &[String]) -> String {
    let mut out = String::with_capacity(body.len() + 32);
    let bytes = body.as_bytes();
    let mut i = 0;
    let mut input_idx = 0usize;
    let (date, time) = local_date_time(now);
    while i < bytes.len() {
        if bytes[i] == b'{' {
            if let Some(rel) = body[i + 1..].find('}') {
                let end = i + 1 + rel;
                let inner = &body[i + 1..end];
                match inner {
                    "date" => out.push_str(&date),
                    "time" => out.push_str(&time),
                    "datetime" => {
                        out.push_str(&date);
                        out.push(' ');
                        out.push_str(&time);
                    }
                    "uuid" => out.push_str(uuid),
                    "cursor" => {}
                    "input" => {
                        if let Some(v) = inputs.get(input_idx) {
                            out.push_str(v);
                        }
                        input_idx += 1;
                    }
                    _ if inner.starts_with("input:") => {
                        if let Some(v) = inputs.get(input_idx) {
                            out.push_str(v);
                        }
                        input_idx += 1;
                    }
                    _ => out.push_str(&body[i..=end]),
                }
                i = end + 1;
                continue;
            }
        }
        let ch = body[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// 生成一个 UUID v4 字符串（读 `/dev/urandom`，失败则退回时间戳计数）。
pub fn uuid_v4() -> String {
    let mut bytes = [0u8; 16];
    let ok = std::fs::File::open("/dev/urandom")
        .and_then(|mut f| {
            use std::io::Read;
            f.read_exact(&mut bytes)
        })
        .is_ok();
    if !ok {
        static COUNTER: AtomicU64 = AtomicU64::new(1);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        let c = COUNTER.fetch_add(1, Ordering::Relaxed);
        bytes[..8].copy_from_slice(&nanos.to_le_bytes());
        bytes[8..16].copy_from_slice(&c.to_le_bytes());
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15]
    )
}

/// glibc 的 `struct tm` 布局（Linux x86_64）。
#[repr(C)]
struct Tm {
    tm_sec: i32,
    tm_min: i32,
    tm_hour: i32,
    tm_mday: i32,
    tm_mon: i32,
    tm_year: i32,
    tm_wday: i32,
    tm_yday: i32,
    tm_isdst: i32,
    tm_gmtoff: i64,
    tm_zone: *const i8,
}

extern "C" {
    fn localtime_r(t: *const i64, result: *mut Tm) -> *mut Tm;
}

/// 格式化本地时间戳（`YYYY-MM-DD HH:MM`），用于列表副标题。
pub fn format_timestamp(now: f64) -> String {
    let (date, time) = local_date_time(now);
    format!("{date} {time}")
}

fn local_date_time(now: f64) -> (String, String) {
    let secs = now as i64;
    let mut tm = Tm {
        tm_sec: 0,
        tm_min: 0,
        tm_hour: 0,
        tm_mday: 0,
        tm_mon: 0,
        tm_year: 0,
        tm_wday: 0,
        tm_yday: 0,
        tm_isdst: 0,
        tm_gmtoff: 0,
        tm_zone: std::ptr::null(),
    };
    let ptr = unsafe { localtime_r(&secs, &mut tm) };
    if ptr.is_null() {
        return (String::new(), String::new());
    }
    let date = format!("{:04}-{:02}-{:02}", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday);
    let time = format!("{:02}:{:02}", tm.tm_hour, tm.tm_min);
    (date, time)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_known_placeholders() {
        let body = "日期 {date} 时间 {time} 现在 {datetime} 标记 {cursor} 未知 {other}";
        let out = expand(body, 0.0, "abc", &[]);
        assert!(out.contains("日期 "));
        assert!(out.contains(" 时间 "));
        assert!(out.contains(" 现在 "));
        assert!(!out.contains("{date}"));
        assert!(!out.contains("{cursor}"));
        assert!(out.contains("{other}"));
        // 时间格式：HH:MM
        assert!(out.contains(":") && out.matches(':').count() >= 2);
    }

    #[test]
    fn expands_inputs_in_order() {
        let body = "你好 {input:名字}，来自 {input}，再来 {input:名字}";
        let labels = input_placeholders(body);
        assert_eq!(labels, vec!["名字".to_string(), String::new(), "名字".to_string()]);
        let out = expand(body, 0.0, "u", &["张三".into(), "北京".into(), "李四".into()]);
        assert_eq!(out, "你好 张三，来自 北京，再来 李四");
    }

    #[test]
    fn generates_uuid_v4() {
        let u = uuid_v4();
        assert_eq!(u.len(), 36);
        assert_eq!(u.as_bytes()[14], b'4');
        assert!(matches!(u.as_bytes()[19], b'8' | b'9' | b'a' | b'b'));
        assert_ne!(uuid_v4(), u);
    }

    #[test]
    fn expand_named_only_if_no_inputs_trims_label() {
        let labels = input_placeholders("{input:  名称  }{input}");
        assert_eq!(labels, vec!["名称".to_string(), String::new()]);
    }
}
