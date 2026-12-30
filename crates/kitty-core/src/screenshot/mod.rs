//! 截图与长截图核心：图片编解码、拼接算法、历史库、保存目录解析。
//!
//! 普通截图的选区界面由 XDG portal 提供（kitty-app 调）；长截图的抓帧由
//! GNOME Shell 扩展负责；本模块只管「帧 → PNG 文件 → 历史记录」。

pub mod image;
pub mod ocr;
pub mod redact;
pub mod store;

pub use image::{
    decode_png, encode_png, fit_within, read_png_file, thumbnail, write_png_file, Frame,
    PushOutcome, Stitcher, DEFAULT_IGNORE_RIGHT, MAX_TOTAL_HEIGHT, MIN_OVERLAP,
};
pub use ocr::{
    available_languages, build_result, parse_tsv, pick_language, recognize_file,
    recognize_frame, tesseract_args, OcrBox, OcrError, OcrLine, OcrResult,
};
pub use redact::{is_card_number, passes_luhn, ranges as redact_ranges, redact_rects};
pub use store::{
    RecordScreenshot, ScreenshotEntry, ScreenshotStore, LIST_LIMIT, MAX_ENTRIES, THUMB_SIDE,
};

use crate::config::ScreenshotConfig;
use crate::storage;
use std::path::{Path, PathBuf};

/// 默认保存目录：`~/Pictures/KittyTools`。
pub fn default_save_dir() -> PathBuf {
    storage::screenshots_default_dir()
}

/// 把用户输入的目录规整成绝对路径（展开开头的 `~`，不做任何 IO）。
///
/// 空串 = 用默认目录；相对路径或其他无法识别的输入返回错误文案。
pub fn normalize_save_dir(raw: &str) -> Result<PathBuf, String> {
    let text = raw.trim();
    if text.is_empty() {
        return Ok(default_save_dir());
    }
    let path = if text == "~" {
        storage::home_dir()
    } else if let Some(rest) = text.strip_prefix("~/") {
        storage::home_dir().join(rest)
    } else {
        PathBuf::from(text)
    };
    if !path.is_absolute() {
        return Err("保存目录必须是绝对路径（可以用 ~/ 开头）".to_string());
    }
    Ok(path)
}

/// 检查目录可用：不存在就创建，并试写一个临时文件确认可写。
pub fn ensure_writable_dir(path: &Path) -> Result<(), String> {
    std::fs::create_dir_all(path).map_err(|e| format!("创建目录失败: {e}"))?;
    let probe = path.join(format!(".kittytools-write-test-{}", std::process::id()));
    match std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            Ok(())
        }
        Err(e) => Err(format!("目录不可写: {e}")),
    }
}

/// 配置里写的保存目录是否有效（非空且可规整）。
pub fn configured_dir(config: &ScreenshotConfig) -> Option<PathBuf> {
    let raw = config.save_dir.trim();
    if raw.is_empty() {
        return None;
    }
    normalize_save_dir(raw).ok()
}

/// 实际使用的保存目录：配置有效用配置，否则用默认。
pub fn effective_save_dir(config: &ScreenshotConfig) -> PathBuf {
    configured_dir(config).unwrap_or_else(default_save_dir)
}

/// 取得可写的保存目录：优先配置目录，失败回退默认目录；都失败返回错误。
pub fn resolve_writable_dir(config: &ScreenshotConfig) -> Result<(PathBuf, bool), String> {
    if let Some(dir) = configured_dir(config) {
        if ensure_writable_dir(&dir).is_ok() {
            return Ok((dir, false));
        }
    }
    let fallback = default_save_dir();
    ensure_writable_dir(&fallback)?;
    Ok((fallback, !config.save_dir.trim().is_empty()))
}

/// 生成文件名主干，例如 `Screenshot-20261228-101530`（本地时间）。
pub fn timestamp_stem(prefix: &str, now: f64, offset_secs: i64) -> String {
    let secs = now.floor() as i64 + offset_secs;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{prefix}-{y:04}{m:02}{d:02}-{:02}{:02}{:02}",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// 在目录里找不冲突的文件名：`<stem>.png`，已存在则加 `-2`、`-3`…
pub fn unique_png_path(dir: &Path, stem: &str) -> PathBuf {
    let first = dir.join(format!("{stem}.png"));
    if !first.exists() {
        return first;
    }
    for n in 2..10_000u32 {
        let candidate = dir.join(format!("{stem}-{n}.png"));
        if !candidate.exists() {
            return candidate;
        }
    }
    dir.join(format!("{stem}-{}.png", std::process::id()))
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_expands_tilde_and_default() {
        let home = storage::home_dir();
        assert_eq!(normalize_save_dir("").unwrap(), default_save_dir());
        assert_eq!(normalize_save_dir("   ").unwrap(), default_save_dir());
        assert_eq!(
            normalize_save_dir("~/Pictures/Shots").unwrap(),
            home.join("Pictures/Shots")
        );
        assert_eq!(
            normalize_save_dir("/tmp/shots").unwrap(),
            PathBuf::from("/tmp/shots")
        );
        assert!(normalize_save_dir("relative/dir").is_err());
    }

    #[test]
    fn effective_dir_falls_back_to_default() {
        let cfg = ScreenshotConfig::default();
        assert_eq!(effective_save_dir(&cfg), default_save_dir());
        let cfg = ScreenshotConfig {
            save_dir: "/tmp/other".to_string(),
        };
        assert_eq!(effective_save_dir(&cfg), PathBuf::from("/tmp/other"));
        let cfg = ScreenshotConfig {
            save_dir: "relative".to_string(),
        };
        assert_eq!(effective_save_dir(&cfg), default_save_dir());
    }

    #[test]
    fn timestamp_stem_formats_utc() {
        // 2026-12-28 10:15:30 UTC
        let now = 1_798_452_930.0;
        assert_eq!(
            timestamp_stem("Screenshot", now, 0),
            "Screenshot-20261228-101530"
        );
    }

    #[test]
    fn unique_path_avoids_collision() {
        let dir = std::env::temp_dir().join(format!("kitty-shot-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let first = unique_png_path(&dir, "Shot-1");
        assert_eq!(first.file_name().unwrap(), "Shot-1.png");
        std::fs::write(&first, b"x").unwrap();
        let second = unique_png_path(&dir, "Shot-1");
        assert_eq!(second.file_name().unwrap(), "Shot-1-2.png");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn writable_dir_creates_missing() {
        let dir = std::env::temp_dir().join(format!("kitty-shot-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        ensure_writable_dir(&dir).unwrap();
        assert!(dir.is_dir());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
