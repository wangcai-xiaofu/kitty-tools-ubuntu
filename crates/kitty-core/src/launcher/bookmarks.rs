//! 浏览器书签（Chromium 系，含 Helium）：读各配置的 `Bookmarks` / `AccountBookmarks` JSON，
//! 生成可搜索的 URL 条目。
//!
//! 数据目录：`$XDG_CONFIG_HOME`（缺省 `~/.config`）下的浏览器目录，扫 `Default` 与 `Profile *`。
//! 文件修改时间做签名缓存，未变化就不重读；同一网址只留一条。

use super::items::{Kind, LauncherItem, Run};
use super::pinyin::pinyin;
use crate::config::Language;
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// 支持的 Chromium 系浏览器数据目录（相对 `~/.config`）与显示名。
const BROWSERS: &[(&str, &str)] = &[
    ("net.imput.helium", "Helium"),
    ("chromium", "Chromium"),
    ("google-chrome", "Chrome"),
    ("BraveSoftware/Brave-Browser", "Brave"),
    ("microsoft-edge", "Edge"),
];

const BOOKMARK_FILES: &[&str] = &["Bookmarks", "AccountBookmarks"];

/// 一条书签。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bookmark {
    pub title: String,
    pub url: String,
}

/// 解析出来的全部书签（连同所属浏览器）。
pub struct Bookmarks {
    /// (浏览器显示名, 书签)
    entries: Vec<(String, Bookmark)>,
    signature: Vec<(PathBuf, Option<SystemTime>)>,
}

impl Bookmarks {
    pub fn empty() -> Self {
        Bookmarks {
            entries: Vec::new(),
            signature: Vec::new(),
        }
    }

    /// 文件没变就复用，变了才重读。
    pub fn refresh(&mut self) {
        let root = config_root();
        self.refresh_in(&root);
    }

    pub fn refresh_in(&mut self, config_root: &Path) {
        let files = bookmark_files_in(config_root);
        let signature: Vec<(PathBuf, Option<SystemTime>)> = files
            .iter()
            .map(|(path, _)| (path.clone(), mtime(path)))
            .collect();
        if self.signature == signature {
            return;
        }
        self.signature = signature;
        self.entries.clear();
        for (path, browser) in &files {
            let Ok(text) = fs::read_to_string(path) else {
                continue;
            };
            for bookmark in parse(&text) {
                self.entries.push(((*browser).to_string(), bookmark));
            }
        }
    }

    /// 生成启动器条目（跨浏览器同一网址去重，保留先读到的）。
    pub fn items(&self, lang: Language) -> Vec<LauncherItem> {
        let mut seen: HashSet<String> = HashSet::new();
        let mut out: Vec<LauncherItem> = Vec::new();
        for (browser, bookmark) in &self.entries {
            if !seen.insert(bookmark.url.clone()) {
                continue;
            }
            out.push(item(bookmark, browser, lang));
        }
        out
    }
}

/// 用户配置根目录：`$XDG_CONFIG_HOME`，缺省 `~/.config`。
fn config_root() -> PathBuf {
    match std::env::var_os("XDG_CONFIG_HOME") {
        Some(p) if !p.is_empty() => PathBuf::from(p),
        _ => crate::storage::home_dir().join(".config"),
    }
}

fn mtime(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// 列出所有存在的书签文件及其浏览器显示名。
fn bookmark_files_in(config_root: &Path) -> Vec<(PathBuf, &'static str)> {
    let mut out: Vec<(PathBuf, &'static str)> = Vec::new();
    for (rel, browser) in BROWSERS {
        let dir = config_root.join(rel);
        if !dir.is_dir() {
            continue;
        }
        let mut profiles: Vec<PathBuf> = vec![dir.join("Default")];
        if let Ok(read) = fs::read_dir(&dir) {
            let mut extra: Vec<PathBuf> = read
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("Profile "))
                })
                .collect();
            extra.sort();
            profiles.extend(extra);
        }
        for profile in profiles {
            for name in BOOKMARK_FILES {
                let path = profile.join(name);
                if path.is_file() {
                    out.push((path, browser));
                }
            }
        }
    }
    out
}

/// 解析 Chromium 系 Bookmarks JSON → 书签列表（只收 http/https）。
pub fn parse(text: &str) -> Vec<Bookmark> {
    let Ok(json) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let mut out: Vec<Bookmark> = Vec::new();
    if let Some(roots) = json.get("roots").and_then(Value::as_object) {
        for key in ["bookmark_bar", "other", "synced"] {
            if let Some(root) = roots.get(key) {
                walk(root, &mut out);
            }
        }
    }
    out
}

fn walk(node: &Value, out: &mut Vec<Bookmark>) {
    if node.get("type").and_then(Value::as_str) == Some("url") {
        if let Some(url) = node.get("url").and_then(Value::as_str) {
            if is_web(url) {
                let name = node.get("name").and_then(Value::as_str).unwrap_or(url);
                out.push(Bookmark {
                    title: name.to_string(),
                    url: url.to_string(),
                });
            }
        }
    }
    if let Some(children) = node.get("children").and_then(Value::as_array) {
        for child in children {
            walk(child, out);
        }
    }
}

fn is_web(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

/// 去掉协议和参数（参与匹配）：`https://a.com/b?c` → `a.com/b`。
pub fn bare(url: &str) -> String {
    let mut text = url;
    for scheme in ["https://", "http://"] {
        if let Some(rest) = text.strip_prefix(scheme) {
            text = rest;
            break;
        }
    }
    let end = text.find(['?', '#']).unwrap_or(text.len());
    text[..end].to_string()
}

/// 取主机名（不含端口；IPv6 保留方括号）。
pub fn host(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let authority = rest.split(['/', '?', '#']).next()?;
    let authority = authority.rsplit_once('@').map(|(_, h)| h).unwrap_or(authority);
    if authority.starts_with('[') {
        return authority
            .find(']')
            .map(|end| authority[..=end].to_string());
    }
    Some(authority.split(':').next().unwrap_or(authority).to_string())
}

fn subtitle(browser: &str, host: &str, lang: Language) -> String {
    crate::i18n::t("launcher.bookmark.subtitle", lang)
        .replace("{browser}", browser)
        .replace("{host}", host)
}

/// 书签 → 启动器条目（首字母 / 标题 / 拼音 / 去掉协议的网址参与匹配）。
pub fn item(bookmark: &Bookmark, browser: &str, lang: Language) -> LauncherItem {
    let host = host(&bookmark.url).unwrap_or_else(|| bookmark.url.clone());
    let title = if bookmark.title.trim().is_empty() {
        host.clone()
    } else {
        bookmark.title.trim().to_string()
    };
    let bare_url = bare(&bookmark.url);
    let mut item = LauncherItem::new(Kind::Url, bookmark.url.clone(), title.clone())
        .subtitle(subtitle(browser, &host, lang))
        .run(Run::OpenUrl(bookmark.url.clone()))
        .with_names(&[title.as_str(), bare_url.as_str()]);
    if let Some((full, initials)) = pinyin(&title) {
        item = item.with_names(&[full.as_str()]).with_initials(&[initials]);
    }
    item
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "kitty-bookmarks-{}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_nested_roots_and_skips_non_web() {
        let json = r#"{
          "roots": {
            "bookmark_bar": {
              "type": "folder",
              "children": [
                {"type": "url", "name": "GitLab", "url": "http://git.etledu.com/"},
                {"type": "folder", "children": [
                  {"type": "url", "name": "博奥OA", "url": "https://oa.etledu.com/index.html#/login"}
                ]}
              ]
            },
            "other": {
              "type": "folder",
              "children": [
                {"type": "url", "name": "脚本", "url": "javascript:void(0)"}
              ]
            }
          }
        }"#;
        let list = parse(json);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].title, "GitLab");
        assert_eq!(list[1].url, "https://oa.etledu.com/index.html#/login");
    }

    #[test]
    fn bare_and_host() {
        assert_eq!(bare("https://oa.etledu.com/index.html#/login"), "oa.etledu.com/index.html");
        assert_eq!(bare("http://a.com/b?c=1"), "a.com/b");
        assert_eq!(host("https://oa.etledu.com/index.html").as_deref(), Some("oa.etledu.com"));
        assert_eq!(host("http://localhost:8080/x").as_deref(), Some("localhost"));
    }

    #[test]
    fn item_matches_title_pinyin_and_url() {
        let bookmark = Bookmark {
            title: "博奥OA".to_string(),
            url: "https://oa.etledu.com/index.html#/login".to_string(),
        };
        let item = item(&bookmark, "Helium", Language::ZhHans);
        assert_eq!(item.kind, Kind::Url);
        assert_eq!(item.title, "博奥OA");
        assert_eq!(item.subtitle, "书签 · Helium · oa.etledu.com");
        assert_eq!(item.run, Some(Run::OpenUrl(bookmark.url.clone())));
        assert!(item.names.contains(&"boaooa".to_string()));
        assert!(item.names.contains(&"oa.etledu.com/index.html".to_string()));
        assert!(item.initials.contains(&"baoa".to_string()));
    }

    #[test]
    fn refresh_reads_helium_profiles_and_dedups() {
        let root = temp_dir("refresh");
        let profile = root.join("net.imput.helium").join("Default");
        fs::create_dir_all(&profile).unwrap();
        fs::write(
            profile.join("Bookmarks"),
            r#"{"roots":{"bookmark_bar":{"children":[
                {"type":"url","name":"GitLab","url":"http://git.etledu.com/"}
            ]}}}"#,
        )
        .unwrap();
        let mut store = Bookmarks::empty();
        store.refresh_in(&root);
        let items = store.items(Language::En);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].subtitle, "Bookmark · Helium · git.etledu.com");
        // 签名没变：重复刷新不清空
        store.refresh_in(&root);
        assert_eq!(store.items(Language::En).len(), 1);
        let _ = fs::remove_dir_all(&root);
    }
}
