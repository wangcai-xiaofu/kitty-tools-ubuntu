//! 开机自启：写/删用户级 `~/.config/autostart/kittytools.desktop`，并同步 config.json。
//!
//! 系统级 `/etc/xdg/autostart/kittytools.desktop` 由 deb 安装；用户级同名文件存在时覆盖它。

use kitty_core::config;
use kitty_core::storage;
use std::fs;
use std::io;
use std::path::Path;

/// desktop 文件内容。`Exec` 用当前可执行文件路径（开发环境也能自启）。
pub fn desktop_entry(exec: &str) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=Kitty Tools\nName[zh_CN]=Kitty Tools\nComment=Kitty Tools daemon\nComment[zh_CN]=Kitty Tools 常驻进程\nExec={exec}\nIcon=kittytools\nTerminal=false\nX-GNOME-Autostart-enabled=true\n"
    )
}

/// 写 autostart 文件并置 config.autostart = true。
pub fn enable() -> io::Result<()> {
    let exec = std::env::current_exe()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|_| "/usr/bin/kittytools".to_string());
    enable_at(&storage::autostart_file(), &exec)?;
    let mut cfg = config::load();
    cfg.autostart = true;
    config::save(&cfg).map_err(|e| io::Error::other(e.to_string()))?;
    Ok(())
}

/// 删 autostart 文件并置 config.autostart = false。
pub fn disable() -> io::Result<()> {
    disable_at(&storage::autostart_file())?;
    let mut cfg = config::load();
    cfg.autostart = false;
    config::save(&cfg).map_err(|e| io::Error::other(e.to_string()))?;
    Ok(())
}

/// 写 autostart 文件到指定路径（测试用）。
pub fn enable_at(path: &Path, exec: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(path, desktop_entry(exec))
}

/// 删除指定位置的 autostart 文件；不存在不算错（测试用）。
pub fn disable_at(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_entry_has_required_fields() {
        let text = desktop_entry("/usr/bin/kittytools");
        assert!(text.contains("[Desktop Entry]"));
        assert!(text.contains("Type=Application"));
        assert!(text.contains("Exec=/usr/bin/kittytools"));
        assert!(text.contains("Icon=kittytools"));
        assert!(text.contains("X-GNOME-Autostart-enabled=true"));
    }

    #[test]
    fn enable_then_disable_at_path() {
        let dir = std::env::temp_dir().join("kitty-autostart-test");
        let path = dir.join("kittytools.desktop");
        enable_at(&path, "/usr/bin/kittytools").unwrap();
        assert!(path.exists());
        assert!(fs::read_to_string(&path).unwrap().contains("Exec=/usr/bin/kittytools"));
        disable_at(&path).unwrap();
        assert!(!path.exists());
        // 重复删除不报错
        disable_at(&path).unwrap();
        let _ = fs::remove_dir_all(&dir);
    }
}
