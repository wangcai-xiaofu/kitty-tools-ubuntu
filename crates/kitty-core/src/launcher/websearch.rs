//! 网页搜索：内置搜索引擎预设，支持「关键词 空格 内容」直达；
//! 关键词只写一半时给提示行（Tab 补全）；没有本地结果时给一条兜底搜索行。

use super::items::{Kind, LauncherItem, Run};
use super::matcher::fold;
use crate::config::{CustomEngine, Language};

/// 一个搜索引擎。`url` 里的 `{query}` 会替换成 URL 编码后的查询词；不含 `{query}` 的是快捷链接。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Engine {
    pub id: String,
    pub name: String,
    pub keyword: String,
    pub url: String,
    pub default_on: bool,
}

struct Preset {
    id: &'static str,
    name: &'static str,
    keyword: &'static str,
    url: &'static str,
    default_on: bool,
}

/// 13 个内置引擎，前 8 个默认启用。
const PRESETS: &[Preset] = &[
    Preset { id: "google", name: "Google", keyword: "g", url: "https://www.google.com/search?q={query}", default_on: true },
    Preset { id: "baidu", name: "百度", keyword: "bd", url: "https://www.baidu.com/s?wd={query}", default_on: true },
    Preset { id: "bing", name: "必应", keyword: "bing", url: "https://www.bing.com/search?q={query}", default_on: true },
    Preset { id: "duckduckgo", name: "DuckDuckGo", keyword: "ddg", url: "https://duckduckgo.com/?q={query}", default_on: true },
    Preset { id: "github", name: "GitHub", keyword: "gh", url: "https://github.com/search?q={query}", default_on: true },
    Preset { id: "youtube", name: "YouTube", keyword: "yt", url: "https://www.youtube.com/results?search_query={query}", default_on: true },
    Preset { id: "zhihu", name: "知乎", keyword: "zh", url: "https://www.zhihu.com/search?type=content&q={query}", default_on: true },
    Preset { id: "bilibili", name: "哔哩哔哩", keyword: "bili", url: "https://search.bilibili.com/all?keyword={query}", default_on: true },
    Preset { id: "taobao", name: "淘宝", keyword: "tb", url: "https://s.taobao.com/search?q={query}", default_on: false },
    Preset { id: "jd", name: "京东", keyword: "jd", url: "https://search.jd.com/Search?keyword={query}", default_on: false },
    Preset { id: "wikipedia", name: "维基百科", keyword: "wiki", url: "https://zh.wikipedia.org/w/index.php?search={query}", default_on: false },
    Preset { id: "npm", name: "npm", keyword: "npm", url: "https://www.npmjs.com/search?q={query}", default_on: false },
    Preset { id: "stackoverflow", name: "Stack Overflow", keyword: "so", url: "https://stackoverflow.com/search?q={query}", default_on: false },
];

/// 全部可用的引擎：内置 + 配置里自定义的（自定义的默认启用）。
pub fn engines(custom: &[CustomEngine]) -> Vec<Engine> {
    let mut out: Vec<Engine> = PRESETS
        .iter()
        .map(|p| Engine {
            id: p.id.to_string(),
            name: p.name.to_string(),
            keyword: p.keyword.to_string(),
            url: p.url.to_string(),
            default_on: p.default_on,
        })
        .collect();
    for c in custom {
        if c.id.is_empty() || c.keyword.is_empty() || c.url_template.is_empty() {
            continue;
        }
        out.push(Engine {
            id: c.id.clone(),
            name: c.name.clone(),
            keyword: c.keyword.clone(),
            url: c.url_template.clone(),
            default_on: true,
        });
    }
    out
}

/// 默认启用的引擎（内置里 default_on 的 + 自定义）。
pub fn enabled_engines(custom: &[CustomEngine]) -> Vec<Engine> {
    engines(custom)
        .into_iter()
        .filter(|e| e.default_on)
        .collect()
}

/// 兜底搜索引擎：中文环境百度，其余 Google。
pub fn fallback_url(lang: Language, query: &str) -> String {
    let template = match lang {
        Language::ZhHans => "https://www.baidu.com/s?wd={query}",
        Language::En => "https://www.google.com/search?q={query}",
    };
    fill(template, query)
}

pub fn fallback_name(lang: Language) -> &'static str {
    match lang {
        Language::ZhHans => "百度",
        Language::En => "Google",
    }
}

/// 把模板里的 `{query}` 换成 URL 编码后的查询词；模板不含 `{query}` 时原样返回（快捷链接）。
pub fn fill(template: &str, query: &str) -> String {
    if template.contains("{query}") {
        template.replace("{query}", &encode(query))
    } else {
        template.to_string()
    }
}

/// URL 百分号编码（保留 `-_.~`，其余按 UTF-8 字节转 %XX）。
pub fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.as_bytes() {
        let b = *byte;
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// 关键词直达：`关键词 空格 内容`。返回 (引擎下标, 内容)。
pub fn parse(query: &str, engines: &[Engine]) -> Option<(usize, String)> {
    let trimmed = query.trim();
    let (keyword, rest) = trimmed.split_once(char::is_whitespace)?;
    let rest = rest.trim();
    if rest.is_empty() {
        return None;
    }
    let kw = keyword.to_lowercase();
    engines.iter().position(|e| e.keyword.to_lowercase() == kw).map(|i| (i, rest.to_string()))
}

/// 只写了关键词（或关键词的开头）：给出提示行，Tab 补全成「关键词 」。
pub fn prompts(query: &str, engines: &[Engine]) -> Vec<LauncherItem> {
    let text: String = fold(query).chars().filter(|c| !c.is_whitespace()).collect();
    if text.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for engine in engines {
        let keyword = fold(&engine.keyword);
        let name = fold(&engine.name);
        let exact = text == keyword || text == name;
        let partial = !exact
            && text.chars().count() >= (if text.is_ascii() { 2 } else { 1 })
            && (keyword.starts_with(&text)
                || name.starts_with(&text)
                || super::pinyin::pinyin(&engine.name)
                    .map(|(full, ini)| full.starts_with(&text) || ini.starts_with(&text))
                    .unwrap_or(false));
        if !exact && !partial {
            continue;
        }
        let completion = format!("{} ", engine.keyword);
        let mut item = LauncherItem::new(Kind::Prompt, engine.id.clone(), format!("{} · {}", engine.name, engine.keyword))
            .subtitle(format!("{} {query}", engine.keyword))
            .completion(completion)
            .with_names(&[&engine.keyword, &engine.name]);
        if exact {
            // 已经写完整关键词：下一行是兜底搜索，直接给一行「在 XX 搜索」
            item = item.subtitle(format!("{} {}", engine.keyword, "…"));
        }
        out.push(item);
    }
    out
}

/// 关键词直达的结果行。
pub fn direct_item(engine: &Engine, query: &str) -> LauncherItem {
    let url = fill(&engine.url, query);
    let is_search = engine.url.contains("{query}");
    let title = if is_search {
        format!("用 {} 搜索 “{}”", engine.name, query)
    } else {
        format!("打开 {}（{}）", engine.name, engine.keyword)
    };
    let mut item = LauncherItem::new(Kind::Search, url.clone(), title)
        .subtitle(format!("{} · {}", engine.keyword, engine.name))
        .run(Run::OpenUrl(url))
        .with_names(&[&engine.keyword, &engine.name]);
    item.initials = vec![fold(&engine.keyword)];
    item
}

/// 没有本地结果时的兜底行。
pub fn fallback_item(query: &str, lang: Language) -> LauncherItem {
    let url = fallback_url(lang, query);
    let name = fallback_name(lang);
    let title = match lang {
        Language::ZhHans => format!("用 {name} 搜索 “{query}”"),
        Language::En => format!("Search {name} for “{query}”"),
    };
    LauncherItem::new(Kind::Search, url.clone(), title)
        .subtitle(url.clone())
        .run(Run::OpenUrl(url))
        .with_names(&[query])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defaults() -> Vec<Engine> {
        enabled_engines(&[])
    }

    #[test]
    fn preset_counts() {
        assert_eq!(engines(&[]).len(), 13);
        assert_eq!(defaults().len(), 8);
    }

    #[test]
    fn parse_keyword_direct() {
        let e = defaults();
        let (idx, rest) = parse("gh rust lang", &e).unwrap();
        assert_eq!(e[idx].id, "github");
        assert_eq!(rest, "rust lang");
        assert!(parse("gh", &e).is_none());
        assert!(parse("unknown foo", &e).is_none());
        // 未启用的引擎不算
        assert!(parse("tb 键盘", &e).is_none());
    }

    #[test]
    fn direct_item_url_is_encoded() {
        let e = defaults();
        let (idx, rest) = parse("bd 中文 搜索", &e).unwrap();
        let item = direct_item(&e[idx], &rest);
        let Some(Run::OpenUrl(url)) = item.run else {
            panic!("expected OpenUrl");
        };
        assert!(url.starts_with("https://www.baidu.com/s?wd="));
        assert!(url.contains("%E4%B8%AD%E6%96%87"));
        assert!(url.contains("%20"));
    }

    #[test]
    fn prompts_and_fallback() {
        let e = defaults();
        // 完整关键词本身也给提示行（Tab 补全成「g 」）
        let g = prompts("g", &e);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].completion.as_deref(), Some("g "));
        // 单字母开头不再匹配其他引擎
        assert!(prompts("k", &e).is_empty());
        let p = prompts("gh", &e);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].completion.as_deref(), Some("gh "));
        let p = prompts("git", &e);
        assert_eq!(p.len(), 1);
        let zh = prompts("百", &e);
        assert_eq!(zh.len(), 1);
        assert_eq!(zh[0].completion.as_deref(), Some("bd "));
        let fb = fallback_item("hello world", Language::ZhHans);
        let Some(Run::OpenUrl(url)) = fb.run else {
            panic!("expected OpenUrl");
        };
        assert!(url.starts_with("https://www.baidu.com/s?wd=hello%20world"));
    }

    #[test]
    fn custom_engine_is_enabled() {
        let custom = vec![CustomEngine {
            id: "kagi".into(),
            name: "Kagi".into(),
            keyword: "k".into(),
            url_template: "https://kagi.com/search?q={query}".into(),
        }];
        let e = enabled_engines(&custom);
        assert_eq!(e.len(), 9);
        let (idx, rest) = parse("k rust", &e).unwrap();
        assert_eq!(e[idx].name, "Kagi");
        assert_eq!(rest, "rust");
    }
}
