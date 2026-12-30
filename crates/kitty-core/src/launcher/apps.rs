//! 应用目录：扫描 `.desktop` 文件，解析名称 / Exec / 拼音，生成可启动的条目。
//!
//! 目录来源：`$XDG_DATA_HOME/applications`（默认 `~/.local/share/applications`）
//! + `$XDG_DATA_DIRS/applications`（默认 `/usr/local/share:/usr/share`），前者优先。
//! 扫描结果按目录 mtime 做签名缓存，面板打开时目录没变就不重扫。

use super::items::{Kind, LauncherItem, Run};
use super::matcher::initials;
use super::pinyin::pinyin;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// 解析出来的一个 `.desktop` 条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopEntry {
    pub desktop_id: String,
    pub name: String,
    pub name_zh: Option<String>,
    pub generic: Option<String>,
    pub comment: Option<String>,
    pub exec: Vec<String>,
    pub terminal: bool,
    pub icon: Option<String>,
}

/// 一个应用目录的扫描结果，带签名。
pub struct Catalog {
    pub apps: Vec<LauncherItem>,
    signature: Vec<(PathBuf, Option<SystemTime>)>,
}

impl Catalog {
    pub fn empty() -> Self {
        Catalog {
            apps: Vec::new(),
            signature: Vec::new(),
        }
    }

    /// 扫描所有应用目录。
    pub fn scan() -> Self {
        let dirs = application_dirs();
        let signature = dir_signature(&dirs);
        let apps = scan_dirs(&dirs);
        Catalog { apps, signature }
    }

    /// 目录没变就复用；变了或还没扫过才重扫。
    pub fn refresh(&mut self) {
        let dirs = application_dirs();
        let signature = dir_signature(&dirs);
        if self.signature != signature || (self.apps.is_empty() && !dirs.is_empty()) {
            self.apps = scan_dirs(&dirs);
            self.signature = signature;
        }
    }
}

/// 应用目录列表（用户目录在前）。
pub fn application_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(xdg).join("applications"));
    } else {
        dirs.push(
            crate::storage::home_dir()
                .join(".local")
                .join("share")
                .join("applications"),
        );
    }
    let data_dirs = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| {
        "/usr/local/share:/usr/share".to_string()
    });
    for part in data_dirs.split(':').filter(|p| !p.is_empty()) {
        dirs.push(Path::new(part).join("applications"));
    }
    dirs
}

fn dir_signature(dirs: &[PathBuf]) -> Vec<(PathBuf, Option<SystemTime>)> {
    dirs.iter()
        .map(|d| {
            let mtime = fs::metadata(d).and_then(|m| m.modified()).ok();
            (d.clone(), mtime)
        })
        .collect()
}

/// 扫描给定目录（测试可注入）。
pub fn scan_dirs(dirs: &[PathBuf]) -> Vec<LauncherItem> {
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut items: Vec<LauncherItem> = Vec::new();
    for dir in dirs {
        let mut files = walk_desktop_files(dir);
        files.sort();
        for file in files {
            let Ok(text) = fs::read_to_string(&file) else {
                continue;
            };
            let Some(entry) = parse_desktop(&text, &desktop_id_for(dir, &file)) else {
                continue;
            };
            if !seen_ids.insert(entry.desktop_id.clone()) {
                continue;
            }
            if let Some(item) = entry_to_item(entry, &file) {
                items.push(item);
            }
        }
    }
    items.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
    items
}

fn walk_desktop_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(read) = fs::read_dir(dir) else {
        return out;
    };
    for entry in read.flatten() {
        let path = entry.path();
        if path.is_dir() {
            // 子目录（如 ~/.local/share/applications/wine/）也扫一层
            out.extend(walk_desktop_files(&path));
        } else if path.extension().and_then(|e| e.to_str()) == Some("desktop") {
            out.push(path);
        }
    }
    out
}

fn desktop_id_for(dir: &Path, file: &Path) -> String {
    let rel = file.strip_prefix(dir).unwrap_or(file);
    rel.to_string_lossy().replace('/', "-")
}

fn entry_to_item(entry: DesktopEntry, path: &Path) -> Option<LauncherItem> {
    let exec = entry.exec.clone();
    if exec.is_empty() {
        return None;
    }
    let title = entry
        .name_zh
        .clone()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| entry.name.clone());
    if title.is_empty() {
        return None;
    }
    let mut run_args = exec;
    if entry.terminal {
        // 终端程序用 x-terminal-emulator 包一层（Ubuntu 自带 alternatives 软链）
        if Path::new("/usr/bin/x-terminal-emulator").exists() {
            let mut wrapped = vec!["/usr/bin/x-terminal-emulator".to_string(), "-e".to_string()];
            wrapped.append(&mut run_args);
            run_args = wrapped;
        }
    }
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let py = pinyin(&title).or_else(|| pinyin(&entry.name));
    let subtitle = entry
        .comment
        .clone()
        .or(entry.generic.clone())
        .unwrap_or_else(|| entry.desktop_id.clone());

    let mut names: Vec<String> = vec![title.clone(), entry.name.clone(), stem.clone()];
    if let Some(g) = entry.generic.clone() {
        names.push(g);
    }
    if let Some((full, _)) = &py {
        names.push(full.clone());
    }
    let mut ini = vec![initials(&stem), initials(&title)];
    if let Some((_, i)) = &py {
        ini.push(i.clone());
    }
    let mut item = LauncherItem::new(Kind::App, path.to_string_lossy(), title)
        .subtitle(subtitle)
        .run(Run::Spawn(run_args))
        .with_initials(&ini);
    for name in &names {
        super::items::add_unique(&mut item.names, super::matcher::fold(name));
    }
    Some(item)
}

/// 解析 `.desktop` 内容；不是 Application / 隐藏 / 缺 Exec 时返回 None。
pub fn parse_desktop(content: &str, desktop_id: &str) -> Option<DesktopEntry> {
    let mut in_main = false;
    let mut entry_type: Option<String> = None;
    let mut name: Option<String> = None;
    let mut name_zh: Option<String> = None;
    let mut generic: Option<String> = None;
    let mut comment: Option<String> = None;
    let mut exec_raw: Option<String> = None;
    let mut terminal = false;
    let mut no_display = false;
    let mut hidden = false;
    let mut icon: Option<String> = None;
    let mut try_exec: Option<String> = None;

    for raw in content.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            in_main = line == "[Desktop Entry]";
            continue;
        }
        if !in_main {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        match key {
            "Type" => entry_type = Some(value.to_string()),
            "Name" => name = Some(unescape(value)),
            "Name[zh_CN]" | "Name[zh-Hans]" | "Name[zh]" => name_zh = Some(unescape(value)),
            "GenericName[zh_CN]" | "GenericName[zh-Hans]" => {
                if generic.is_none() {
                    generic = Some(unescape(value));
                }
            }
            "GenericName" => generic = Some(unescape(value)),
            "Comment[zh_CN]" | "Comment[zh-Hans]" => {
                if comment.is_none() {
                    comment = Some(unescape(value));
                }
            }
            "Comment" => comment = Some(unescape(value)),
            "Exec" => exec_raw = Some(value.to_string()),
            "Terminal" => terminal = value.eq_ignore_ascii_case("true"),
            "NoDisplay" => no_display = value.eq_ignore_ascii_case("true"),
            "Hidden" => hidden = value.eq_ignore_ascii_case("true"),
            "Icon" => icon = Some(value.to_string()),
            "TryExec" => try_exec = Some(value.to_string()),
            _ => {}
        }
    }

    if no_display || hidden {
        return None;
    }
    if let Some(t) = &entry_type {
        if t != "Application" {
            return None;
        }
    }
    let name = name?;
    if name.is_empty() {
        return None;
    }
    if let Some(te) = &try_exec {
        if !te.is_empty() && !executable_in_path(te) {
            return None;
        }
    }
    let exec = parse_exec(exec_raw.as_deref()?);
    if exec.is_empty() {
        return None;
    }
    Some(DesktopEntry {
        desktop_id: desktop_id.to_string(),
        name,
        name_zh,
        generic,
        comment,
        exec,
        terminal,
        icon,
    })
}

/// 处理 desktop 文件里的反斜杠转义（\s \n \t \\）。
fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('s') => out.push(' '),
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('\\') => out.push('\\'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// 按 desktop 规范拆 Exec：支持单双引号、反斜杠转义，去掉 %f %u 等字段码，%% → %。
pub fn parse_exec(raw: &str) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                if c == '\\' && q == '"' {
                    if let Some(next) = chars.next() {
                        current.push(next);
                    }
                } else if c == q {
                    quote = None;
                } else {
                    current.push(c);
                }
            }
            None => match c {
                '"' | '\'' => {
                    quote = Some(c);
                    in_token = true;
                }
                '\\' => {
                    if let Some(next) = chars.next() {
                        current.push(next);
                        in_token = true;
                    }
                }
                c if c.is_whitespace() => {
                    if in_token {
                        tokens.push(std::mem::take(&mut current));
                        in_token = false;
                    }
                }
                other => {
                    current.push(other);
                    in_token = true;
                }
            },
        }
    }
    if in_token {
        tokens.push(current);
    }
    let mut out: Vec<String> = Vec::new();
    for token in tokens {
        let cleaned = token.replace("%%", "%");
        if matches!(
            cleaned.as_str(),
            "%f" | "%F" | "%u" | "%U" | "%d" | "%D" | "%n" | "%N" | "%i" | "%c" | "%k" | "%v"
                | "%m"
        ) {
            continue;
        }
        out.push(cleaned);
    }
    out
}

fn executable_in_path(name: &str) -> bool {
    if name.contains('/') {
        return Path::new(name).exists();
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            if dir.join(name).exists() {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
[Desktop Entry]
Type=Application
Name=Files
Name[zh_CN]=文件
GenericName=File Manager
Comment=Browse the file system
Exec=nautilus --new-window %U
Icon=org.gnome.Nautilus
Terminal=false
Categories=GNOME;GTK;

[Desktop Action new-window]
Name=New Window
Exec=nautilus --new-window
"#;

    #[test]
    fn parse_basic_desktop_entry() {
        let e = parse_desktop(SAMPLE, "org.gnome.Nautilus.desktop").unwrap();
        assert_eq!(e.name, "Files");
        assert_eq!(e.name_zh.as_deref(), Some("文件"));
        assert_eq!(e.generic.as_deref(), Some("File Manager"));
        assert_eq!(e.comment.as_deref(), Some("Browse the file system"));
        assert_eq!(e.exec, vec!["nautilus", "--new-window"]);
        assert!(!e.terminal);
    }

    #[test]
    fn skip_no_display_hidden_and_non_application() {
        let hidden = "[Desktop Entry]\nType=Application\nName=Hidden\nExec=foo\nNoDisplay=true\n";
        assert!(parse_desktop(hidden, "h.desktop").is_none());
        let hidden2 = "[Desktop Entry]\nType=Application\nName=Hidden\nExec=foo\nHidden=true\n";
        assert!(parse_desktop(hidden2, "h.desktop").is_none());
        let link = "[Desktop Entry]\nType=Link\nName=Site\nURL=https://example.com\n";
        assert!(parse_desktop(link, "l.desktop").is_none());
        let no_exec = "[Desktop Entry]\nType=Application\nName=NoExec\n";
        assert!(parse_desktop(no_exec, "n.desktop").is_none());
    }

    #[test]
    fn parse_exec_quotes_and_field_codes() {
        assert_eq!(
            parse_exec(r#""/usr/bin/my app" --flag %U --name="a b" 100%%"#),
            vec!["/usr/bin/my app", "--flag", "--name=a b", "100%"]
        );
        assert_eq!(
            parse_exec("sh -c 'echo hi' %F"),
            vec!["sh", "-c", "echo hi"]
        );
    }

    #[test]
    fn scan_dir_builds_items_with_pinyin() {
        let dir = std::env::temp_dir().join(format!("kitty-apps-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("calc.desktop"),
            "[Desktop Entry]\nType=Application\nName=Calculator\nName[zh_CN]=计算器\nExec=gnome-calculator\n",
        )
        .unwrap();
        fs::write(
            dir.join("skip.desktop"),
            "[Desktop Entry]\nType=Application\nName=Skip\nExec=skip\nNoDisplay=true\n",
        )
        .unwrap();
        let items = scan_dirs(&[dir.clone()]);
        assert_eq!(items.len(), 1);
        let item = &items[0];
        assert_eq!(item.title, "计算器");
        assert!(item.names.contains(&"jisuanqi".to_string()));
        assert!(item.initials.contains(&"jsq".to_string()));
        assert_eq!(item.run, Some(Run::Spawn(vec!["gnome-calculator".to_string()])));
        fs::remove_dir_all(&dir).ok();
    }
}
