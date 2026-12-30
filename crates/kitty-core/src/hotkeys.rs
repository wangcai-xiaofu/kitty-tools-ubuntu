//! 全局快捷键的 GSettings 读写（schema 由 GNOME 扩展提供）。
//!
//! 快捷键的唯一事实来源是 GSettings schema `org.kittytools.extension`；
//! 设置页通过本模块读取并修改各功能的全局快捷键。

use crate::storage;
use std::path::PathBuf;
use std::process::Command;

pub const SCHEMA_ID: &str = "org.kittytools.extension";
pub const KEY_LAUNCHER: &str = "hotkey-launcher";
pub const KEY_CLIPBOARD: &str = "hotkey-clipboard";
/// 翻译快捷键的 GSettings key（翻译选中文字）。
pub const KEY_TRANSLATE: &str = "hotkey-translate";
/// 翻译浮窗快捷键的 GSettings key（直接打开输入翻译）。
pub const KEY_TRANSLATE_PANEL: &str = "hotkey-translate-panel";
/// 截图快捷键的 GSettings key（P4）。
pub const KEY_SCREENSHOT: &str = "hotkey-screenshot";
/// 长截图快捷键的 GSettings key（P4）。
pub const KEY_LONG_SCREENSHOT: &str = "hotkey-long-screenshot";
/// OCR 选区快捷键的 GSettings key。
pub const KEY_OCR: &str = "hotkey-ocr";

const EXTENSION_UUID: &str = "kittytools@kitty.tools";

/// 查找已编译的扩展 schema 目录。
pub fn schema_dir() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(dir) = std::env::var("GSETTINGS_SCHEMA_DIR") {
        if !dir.is_empty() {
            candidates.push(PathBuf::from(dir));
        }
    }
    candidates.push(
        storage::extension_user_dir()
            .join(EXTENSION_UUID)
            .join("schemas"),
    );
    candidates.push(
        PathBuf::from("/usr/share/gnome-shell/extensions")
            .join(EXTENSION_UUID)
            .join("schemas"),
    );
    if let Ok(exe) = std::env::current_exe() {
        if let Some(prefix) = exe.parent().and_then(|p| p.parent()) {
            candidates.push(
                prefix
                    .join("share")
                    .join("gnome-shell")
                    .join("extensions")
                    .join(EXTENSION_UUID)
                    .join("schemas"),
            );
        }
    }
    candidates
        .into_iter()
        .find(|p| p.join("gschemas.compiled").is_file())
}

fn run_gsettings(args: &[&str]) -> Result<String, String> {
    let mut command = Command::new("gsettings");
    command.args(args);
    if let Some(dir) = schema_dir() {
        command.env("GSETTINGS_SCHEMA_DIR", dir);
    }
    let output = command
        .output()
        .map_err(|e| format!("无法运行 gsettings: {e}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    } else {
        let err = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(if err.is_empty() {
            format!("gsettings 退出码 {}", output.status)
        } else {
            err
        })
    }
}

/// 读取某个快捷键 key 的字符串数组（GVariant `as`）。
pub fn get(key: &str) -> Result<Vec<String>, String> {
    let text = run_gsettings(&["get", SCHEMA_ID, key])?;
    parse_variant_array(&text)
        .ok_or_else(|| format!("无法解析 gsettings 输出: {text}"))
}

/// 写入某个快捷键 key；空数组表示解绑。
pub fn set(key: &str, values: &[String]) -> Result<(), String> {
    let variant = format_variant_array(values)?;
    run_gsettings(&["set", SCHEMA_ID, key, &variant])?;
    Ok(())
}

/// 把用户输入（逗号分隔）拆成快捷键列表。
pub fn split_list(input: &str) -> Vec<String> {
    input
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// 解析 `gsettings get` 输出的字符串数组，例如 `['<Super>space']`。
pub fn parse_variant_array(text: &str) -> Option<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    let mut chars = text.chars().peekable();
    let mut in_bracket = false;
    while let Some(c) = chars.next() {
        if c == '[' {
            in_bracket = true;
        } else if c == ']' {
            if in_bracket {
                return Some(out);
            }
        } else if in_bracket && (c == '\'' || c == '"') {
            let quote = c;
            let mut item = String::new();
            let mut closed = false;
            while let Some(ch) = chars.next() {
                if ch == '\\' {
                    if let Some(escaped) = chars.next() {
                        match escaped {
                            'n' => item.push('\n'),
                            't' => item.push('\t'),
                            other => item.push(other),
                        }
                    }
                } else if ch == quote {
                    closed = true;
                    break;
                } else {
                    item.push(ch);
                }
            }
            if !closed {
                return None;
            }
            out.push(item);
        }
    }
    None
}

/// 生成 GVariant `as` 字面量；字符串里的引号/反斜杠会被拒绝。
pub fn format_variant_array(values: &[String]) -> Result<String, String> {
    if values.is_empty() {
        return Ok("@as []".to_string());
    }
    let mut cleaned: Vec<String> = Vec::new();
    for value in values {
        let v = value.trim();
        if v.is_empty() {
            return Err("快捷键不能为空".to_string());
        }
        if v.chars()
            .any(|c| c == '\'' || c == '"' || c == '\\' || c.is_control())
        {
            return Err(format!("快捷键包含非法字符: {v}"));
        }
        cleaned.push(v.to_string());
    }
    let body = cleaned
        .iter()
        .map(|v| format!("'{v}'"))
        .collect::<Vec<_>>()
        .join(", ");
    Ok(format!("[{body}]"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_single_and_multiple() {
        assert_eq!(
            parse_variant_array("['<Super>space']"),
            Some(vec!["<Super>space".to_string()])
        );
        assert_eq!(
            parse_variant_array("['<Super>space', '<Super><Shift>k']"),
            Some(vec![
                "<Super>space".to_string(),
                "<Super><Shift>k".to_string()
            ])
        );
        assert_eq!(parse_variant_array("@as []"), Some(Vec::new()));
    }

    #[test]
    fn parse_rejects_unclosed() {
        assert_eq!(parse_variant_array("['<Super>space'"), None);
        assert_eq!(parse_variant_array("not an array"), None);
    }

    #[test]
    fn format_roundtrip() {
        let values = vec!["<Super>space".to_string(), "<Super><Shift>v".to_string()];
        let text = format_variant_array(&values).unwrap();
        assert_eq!(text, "['<Super>space', '<Super><Shift>v']");
        assert_eq!(parse_variant_array(&text), Some(values));
        assert_eq!(format_variant_array(&[]).unwrap(), "@as []");
    }

    #[test]
    fn format_rejects_quotes() {
        assert!(format_variant_array(&["<Super>'x".to_string()]).is_err());
        assert!(format_variant_array(&["<Super>\\x".to_string()]).is_err());
        assert!(format_variant_array(&["  ".to_string()]).is_err());
    }

    #[test]
    fn split_comma_list() {
        assert_eq!(
            split_list(" <Super>space , <Super><Shift>v , "),
            vec!["<Super>space".to_string(), "<Super><Shift>v".to_string()]
        );
        assert!(split_list("  ").is_empty());
    }
}
