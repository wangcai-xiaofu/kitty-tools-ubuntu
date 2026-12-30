//! 数据目录与文件路径。
//!
//! 约定：所有用户数据放 `~/.config/kittytools/`（`$XDG_CONFIG_HOME/kittytools`），
//! 与 PLAN 中 P1 的 `~/.config/kittytools/scripts` 保持一致。

use std::path::PathBuf;

/// 配置根目录：`$XDG_CONFIG_HOME/kittytools`，缺省 `~/.config/kittytools`。
pub fn config_dir() -> PathBuf {
    match std::env::var_os("XDG_CONFIG_HOME") {
        Some(p) if !p.is_empty() => PathBuf::from(p).join("kittytools"),
        _ => home_dir().join(".config").join("kittytools"),
    }
}

/// 主配置文件路径。
pub fn config_file() -> PathBuf {
    config_dir().join("config.json")
}

/// 启动器使用记录：`~/.config/kittytools/launcher-usage.json`。
pub fn launcher_usage_file() -> PathBuf {
    config_dir().join("launcher-usage.json")
}

/// 汇率缓存：`~/.config/kittytools/rates.json`。
pub fn rates_file() -> PathBuf {
    config_dir().join("rates.json")
}

/// 脚本命令目录：`~/.config/kittytools/scripts`（PLAN P1）。
pub fn scripts_dir() -> PathBuf {
    config_dir().join("scripts")
}

/// 剪贴板 SQLite 数据库：`~/.config/kittytools/clipboard.db`（PLAN P2）。
pub fn clipboard_db_file() -> PathBuf {
    config_dir().join("clipboard.db")
}

/// 翻译历史与生词本 SQLite 数据库：`~/.config/kittytools/translate.db`（PLAN P3）。
pub fn translate_db_file() -> PathBuf {
    config_dir().join("translate.db")
}

/// 截图历史 SQLite 数据库：`~/.config/kittytools/screenshots.db`（PLAN P4）。
pub fn screenshots_db_file() -> PathBuf {
    config_dir().join("screenshots.db")
}

/// 截图缩略图目录：`~/.config/kittytools/screenshots/thumbs`。
pub fn screenshots_thumbs_dir() -> PathBuf {
    config_dir().join("screenshots").join("thumbs")
}

/// 标注编辑器保存的「原始底图」目录：`~/.config/kittytools/screenshots/bases`。
///
/// 标注结果写进历史 PNG 后，重编辑需要一张未标注的底图；这里按历史条目 id 存一份副本。
pub fn screenshots_annotate_bases_dir() -> PathBuf {
    config_dir().join("screenshots").join("bases")
}

/// 截图默认保存目录：`~/Pictures/KittyTools`（用户可在设置页改）。
pub fn screenshots_default_dir() -> PathBuf {
    home_dir().join("Pictures").join("KittyTools")
}

/// 剪贴板图片目录：`~/.config/kittytools/clipboard/images`。
pub fn clipboard_images_dir() -> PathBuf {
    config_dir().join("clipboard").join("images")
}

/// 用户级 autostart desktop 文件：覆盖系统级 `/etc/xdg/autostart` 同名文件。
pub fn autostart_file() -> PathBuf {
    home_dir()
        .join(".config")
        .join("autostart")
        .join("kittytools.desktop")
}

/// 用户级数据目录：`$XDG_DATA_HOME`，缺省 `~/.local/share`。
pub fn data_dir() -> PathBuf {
    match std::env::var_os("XDG_DATA_HOME") {
        Some(p) if !p.is_empty() => PathBuf::from(p),
        _ => home_dir().join(".local").join("share"),
    }
}

/// 用户级扩展目录：`~/.local/share/gnome-shell/extensions`。
pub fn extension_user_dir() -> PathBuf {
    data_dir().join("gnome-shell").join("extensions")
}

/// 用户级 D-Bus 激活服务文件：`~/.local/share/dbus-1/services/org.kittytools.Daemon.service`。
pub fn dbus_service_file() -> PathBuf {
    data_dir()
        .join("dbus-1")
        .join("services")
        .join("org.kittytools.Daemon.service")
}

/// 家目录；`$HOME` 缺失时回退到空路径（调用方自行处理错误）。
pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autostart_file_shape() {
        let p = autostart_file();
        assert_eq!(p.file_name().unwrap(), "kittytools.desktop");
        assert!(p.to_string_lossy().contains("autostart"));
    }

    #[test]
    fn dbus_service_file_shape() {
        let p = dbus_service_file();
        assert_eq!(p.file_name().unwrap(), "org.kittytools.Daemon.service");
        assert!(p.to_string_lossy().contains("dbus-1"));
    }

    #[test]
    fn config_file_ends_with_kittytools_dir() {
        let p = config_file();
        assert_eq!(p.file_name().unwrap(), "config.json");
        assert_eq!(p.parent().unwrap().file_name().unwrap(), "kittytools");
    }

    #[test]
    fn launcher_data_paths() {
        assert_eq!(launcher_usage_file().file_name().unwrap(), "launcher-usage.json");
        assert_eq!(rates_file().file_name().unwrap(), "rates.json");
        assert_eq!(scripts_dir().file_name().unwrap(), "scripts");
        assert_eq!(clipboard_db_file().file_name().unwrap(), "clipboard.db");
        assert_eq!(clipboard_images_dir().file_name().unwrap(), "images");
        assert_eq!(screenshots_db_file().file_name().unwrap(), "screenshots.db");
        assert_eq!(screenshots_thumbs_dir().file_name().unwrap(), "thumbs");
        assert_eq!(screenshots_default_dir().file_name().unwrap(), "KittyTools");
        assert_eq!(
            screenshots_annotate_bases_dir().file_name().unwrap(),
            "bases"
        );
    }
}
