//! 文件路径浏览：`/` 或 `~`（也接受 `~/`）开头进路径模式，Tab 进目录、Shift+Tab 回上级。
//! 纯函数为主，列目录单独抽出来方便测试。

use super::items::{Group, Kind, LauncherItem, Run};
use std::fs;
use std::path::{Path, PathBuf};

/// 最多列出多少行。
pub const LIMIT: usize = 50;

/// 是不是路径模式（`/`、`~`、`~/...`、`./...`）。
pub fn is_path_query(query: &str) -> bool {
    let q = query.trim();
    if q.is_empty() {
        return false;
    }
    q.starts_with('/')
        || q == "~"
        || q.starts_with("~/")
        || q.starts_with("./")
        || q.starts_with("../")
}

/// 把查询里的 `~` 展开成真实路径。
pub fn expand(path: &str) -> PathBuf {
    let p = path.trim();
    if p == "~" {
        crate::storage::home_dir()
    } else if let Some(rest) = p.strip_prefix("~/") {
        crate::storage::home_dir().join(rest)
    } else if p.is_empty() {
        crate::storage::home_dir()
    } else {
        PathBuf::from(p)
    }
}

/// 路径模式的结果列表。
///
/// 查询按 `/` 分成目录部分和最后的名字过滤词：
/// - 以 `/` 或 `~/` 结尾：目录部分就是整个查询，过滤词为空，列目录内容；
/// - 否则最后一段是过滤词（列出父目录下匹配的项）。
///
/// 没打字（过滤词为空）只列可见文件；打了字就把隐藏文件也一起找。
pub fn browse(query: &str) -> Vec<LauncherItem> {
    let q = query.trim();
    if !is_path_query(q) {
        return Vec::new();
    }
    let expanded = expand(q);
    // `~` 或路径以斜杠结尾：最后一段就是目录本身，直接列内容
    let (dir, filter, dir_text) = if q == "~" {
        (expanded.clone(), String::new(), "~/".to_string())
    } else if q.ends_with('/') {
        (expanded.clone(), String::new(), q.to_string())
    } else {
        // 否则最后一段是名字过滤词，列父目录下匹配的项
        let filter = expanded
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let parent = expanded
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| expanded.clone());
        let dir_text = q.trim_end_matches(|c| c != '/').to_string();
        (parent, filter, dir_text)
    };

    let mut entries: Vec<(bool, String, PathBuf)> = Vec::new();
    let Ok(read) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let show_hidden = !filter.is_empty();
    for entry in read.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') && !show_hidden {
            continue;
        }
        if !filter.is_empty() && !name_matches(&name, &filter) {
            continue;
        }
        let path = entry.path();
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        entries.push((is_dir, name, path));
    }
    // 文件夹在前，各自按名字排序
    entries.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase())));
    entries.truncate(LIMIT);
    entries
        .into_iter()
        .map(|(is_dir, name, path)| {
            let mut title = name.clone();
            if is_dir {
                title.push('/');
            }
            let display_path = path.to_string_lossy().to_string();
            let subtitle = if is_dir {
                format!("{display_path}/")
            } else {
                display_path.clone()
            };
            let completion = if is_dir {
                Some(format!("{dir_text}{name}/"))
            } else {
                None
            };
            // 目录 Tab 补全后继续浏览；文件回车用默认程序打开
            let run = Run::OpenPath(path.to_string_lossy().to_string());
            let mut item = LauncherItem::new(Kind::Path, path.to_string_lossy(), title)
                .subtitle(subtitle)
                .run(run)
                .with_names(&[name.as_str()])
                .group(Group::Paths);
            if let Some(c) = completion {
                item = item.completion(c);
            }
            item
        })
        .collect()
}

/// 前缀匹配（大小写不敏感），过滤词为空视为匹配。
fn name_matches(name: &str, filter: &str) -> bool {
    if filter.is_empty() {
        return true;
    }
    name.to_lowercase().contains(&filter.to_lowercase())
}

/// 按 Tab 补全：沿用列表里第一项的补全值；没有补全值时返回 None。
pub fn complete(items: &[LauncherItem], index: usize) -> Option<String> {
    items.get(index).and_then(|item| item.completion.clone())
}

/// Shift+Tab：回到上级目录（保留末尾斜杠以继续列目录）。
pub fn parent_query(query: &str) -> String {
    let q = query.trim();
    if !is_path_query(q) {
        return q.to_string();
    }
    let without_slash = q.trim_end_matches('/');
    if without_slash.is_empty() || without_slash == "~" || !without_slash.contains('/') {
        return if q.starts_with('/') { "/".to_string() } else { "~/".to_string() };
    }
    let expanded = expand(without_slash);
    let parent = expanded.parent().map(Path::to_path_buf).unwrap_or(expanded);
    let text = parent.to_string_lossy().to_string();
    if let Some(home) = crate::storage::home_dir().to_str() {
        if text == home {
            return "~/".to_string();
        }
        if let Some(rest) = text.strip_prefix(&format!("{home}/")) {
            return format!("~/{rest}/");
        }
    }
    format!("{}/", text.trim_end_matches('/'))
}

/// 路径模式右下角的提示文案的 i18n key。
pub fn hint_key() -> &'static str {
    "launcher.path.hint"
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "kitty-paths-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn detects_path_queries() {
        assert!(is_path_query("/"));
        assert!(is_path_query("/etc"));
        assert!(is_path_query("~"));
        assert!(is_path_query("~/"));
        assert!(is_path_query("~/code"));
        assert!(is_path_query("./src"));
        assert!(!is_path_query("firefox"));
        assert!(!is_path_query(""));
        assert!(!is_path_query("1/2"));
    }

    #[test]
    fn browse_dirs_first_hidden_rule_and_limit() {
        let dir = temp_dir("browse");
        fs::create_dir_all(dir.join("zeta")).unwrap();
        fs::create_dir_all(dir.join("Alpha")).unwrap();
        fs::write(dir.join("note.txt"), "hi").unwrap();
        fs::write(dir.join(".hidden"), "h").unwrap();
        let base = format!("{}/", dir.to_string_lossy());
        let items = browse(&base);
        let titles: Vec<&str> = items.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(titles, vec!["Alpha/", "zeta/", "note.txt"]);
        assert_eq!(items[0].completion.as_deref(), Some(format!("{base}Alpha/").as_str()));
        // 打了字就把隐藏文件也找出来
        let items = browse(&format!("{base}.hid"));
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, ".hidden");
        // 过滤：只看父目录里匹配的项
        let items = browse(&format!("{base}ze"));
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "zeta/");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn browse_truncates_at_limit() {
        let dir = temp_dir("limit");
        for i in 0..60 {
            fs::write(dir.join(format!("f{i:02}.txt")), "x").unwrap();
        }
        let items = browse(&format!("{}/", dir.to_string_lossy()));
        assert_eq!(items.len(), LIMIT);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn complete_and_parent() {
        let dir = temp_dir("parent");
        fs::create_dir_all(dir.join("sub")).unwrap();
        let query = format!("{}/", dir.to_string_lossy());
        let items = browse(&query);
        let completed = complete(&items, 0).unwrap();
        assert!(completed.ends_with("sub/"));
        let parent = parent_query(&completed);
        assert_eq!(parent, query);
        fs::remove_dir_all(&dir).ok();
    }
}
