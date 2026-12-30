//! `kittytools install-extension`：把扩展复制到用户目录并启用，
//! 同时写用户级 D-Bus 激活服务（daemon 未运行时扩展调 D-Bus 会自动拉起）。
//!
//! 扩展源目录查找顺序：
//! 1. deb 安装位置 `/usr/share/gnome-shell/extensions/kittytools@kitty.tools`
//! 2. 可执行文件同前缀 `../share/gnome-shell/extensions/kittytools@kitty.tools`
//! 3. 开发仓库相对路径（从当前目录向上找 `extension/kittytools@kitty.tools`）

use kitty_core::storage;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const EXTENSION_UUID: &str = "kittytools@kitty.tools";

/// 安装扩展：复制文件 + 编译 schema + gnome-extensions enable（尽力而为）。
pub fn install() -> Result<String, String> {
    let src = find_extension_source().ok_or("找不到扩展源目录（是否已安装 deb 或在仓库根目录运行？）")?;
    let dst = storage::extension_user_dir().join(EXTENSION_UUID);
    copy_extension(&src, &dst).map_err(|e| format!("复制扩展失败: {e}"))?;

    let mut notes: Vec<String> = vec![format!("扩展已复制到 {}", dst.display())];

    let schemas = dst.join("schemas");
    if schemas.exists() {
        match Command::new("glib-compile-schemas")
            .arg(&schemas)
            .status()
        {
            Ok(s) if s.success() => {}
            Ok(s) => notes.push(format!("glib-compile-schemas 退出码: {s}")),
            Err(e) => notes.push(format!("glib-compile-schemas 未运行: {e}")),
        }
    }

    match Command::new("gnome-extensions").arg("enable").arg(EXTENSION_UUID).status() {
        Ok(s) if s.success() => notes.push(format!("已启用 {EXTENSION_UUID}")),
        Ok(s) => notes.push(format!(
            "gnome-extensions enable 退出码: {s}；请重新登录会话后重试"
        )),
        Err(e) => notes.push(format!("gnome-extensions 不可用: {e}")),
    }

    match install_dbus_service() {
        Ok(path) => notes.push(format!("D-Bus 激活服务已写入 {}", path.display())),
        Err(e) => notes.push(format!("D-Bus 激活服务未写入: {e}")),
    }

    Ok(notes.join("\n"))
}

/// 写用户级 D-Bus 激活服务文件；Exec 指向当前可执行文件的绝对路径。
pub fn write_dbus_service_at(path: &Path, exec: &Path) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let content = format!(
        "[D-BUS Service]\nName=org.kittytools.Daemon\nExec={} daemon\n",
        exec.display()
    );
    fs::write(path, content)
}

/// 安装用户级 D-Bus 激活服务（`~/.local/share/dbus-1/services/org.kittytools.Daemon.service`）。
pub fn install_dbus_service() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("无法取得可执行文件路径: {e}"))?;
    let path = storage::dbus_service_file();
    write_dbus_service_at(&path, &exe).map_err(|e| format!("写 {} 失败: {e}", path.display()))?;
    Ok(path)
}

/// 查找扩展源目录。
pub fn find_extension_source() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    candidates.push(PathBuf::from("/usr/share/gnome-shell/extensions").join(EXTENSION_UUID));
    if let Ok(exe) = std::env::current_exe() {
        if let Some(prefix) = exe.parent().and_then(|p| p.parent()) {
            candidates.push(
                prefix
                    .join("share")
                    .join("gnome-shell")
                    .join("extensions")
                    .join(EXTENSION_UUID),
            );
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        let mut dir = Some(cwd.as_path());
        while let Some(d) = dir {
            candidates.push(d.join("extension").join(EXTENSION_UUID));
            dir = d.parent();
        }
    }
    // 候选目录可能正好就是安装目标本身（例如从 ~/.local/bin/kittytools 运行时
    // 拼出的 ~/.local/share/gnome-shell/extensions/...），自拷贝会把文件截断成 0 字节。
    let dst = storage::extension_user_dir().join(EXTENSION_UUID);
    let dst_canon = dst.canonicalize().ok();
    candidates.into_iter().find(|p| {
        if !p.is_dir() {
            return false;
        }
        match (&dst_canon, p.canonicalize().ok()) {
            (Some(a), Some(b)) => a != &b,
            _ => true,
        }
    })
}

/// 递归复制目录（覆盖已存在文件）。
pub fn copy_extension(src: &Path, dst: &Path) -> io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        // 源和目标指向同一文件时跳过，避免 fs::copy 把文件截断成 0 字节。
        if let (Ok(a), Ok(b)) = (from.canonicalize(), to.canonicalize()) {
            if a == b {
                continue;
            }
        }
        if entry.file_type()?.is_dir() {
            copy_extension(&from, &to)?;
        } else {
            fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_dbus_service_writes_exec() {
        let base = std::env::temp_dir().join("kitty-dbus-service-test");
        let _ = fs::remove_dir_all(&base);
        let path = base.join("dbus-1/services/org.kittytools.Daemon.service");
        write_dbus_service_at(&path, Path::new("/usr/bin/kittytools")).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("Name=org.kittytools.Daemon"));
        assert!(text.contains("Exec=/usr/bin/kittytools daemon"));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn copy_extension_same_dir_keeps_content() {
        let base = std::env::temp_dir().join("kitty-ext-same-test");
        let dir = base.join("ext");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("metadata.json"), "{\"version\": 5}").unwrap();
        copy_extension(&dir, &dir).unwrap();
        assert_eq!(fs::read_to_string(dir.join("metadata.json")).unwrap(), "{\"version\": 5}");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn copy_extension_copies_tree() {
        let base = std::env::temp_dir().join("kitty-ext-copy-test");
        let src = base.join("src");
        let dst = base.join("dst");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(src.join("schemas")).unwrap();
        fs::write(src.join("metadata.json"), "{}").unwrap();
        fs::write(src.join("schemas/org.kittytools.extension.gschema.xml"), "<schema/>").unwrap();
        copy_extension(&src, &dst).unwrap();
        assert!(dst.join("metadata.json").exists());
        assert!(dst.join("schemas/org.kittytools.extension.gschema.xml").exists());
        let _ = fs::remove_dir_all(&base);
    }
}
