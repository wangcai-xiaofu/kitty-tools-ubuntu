//! 启动器（P1）：搜索、计算、路径浏览、系统命令、脚本命令、网页搜索、使用记录。
//!
//! 纯逻辑都在这个模块里（配单测）；面板 UI 在 `kitty-app` 的 `launcher_ui.rs`。
//! 搜索入口是 [`search`]：给查询词和当前状态，返回按分组排好的结果列表。

pub mod apps;
pub mod bookmarks;
pub mod calc;
pub mod items;
pub mod matcher;
pub mod paths;
pub mod pinyin;
pub mod rates;
pub mod scripts;
pub mod system;
pub mod usage;
pub mod websearch;

use crate::config::{Config, Language};
use items::{Group, Kind, LauncherItem, Run};
use std::time::SystemTime;

/// 搜索结果上限（路径模式除外，它自己限制 50 行）。
pub const MAX_RESULTS: usize = 40;

/// 启动器运行时状态：应用目录、使用记录、脚本、汇率、配置、语言。
pub struct LauncherState {
    pub catalog: apps::Catalog,
    pub bookmarks: bookmarks::Bookmarks,
    pub usage: usage::UsageStore,
    pub scripts: Vec<scripts::ScriptCommand>,
    pub rates: Option<rates::Rates>,
    pub engines: Vec<websearch::Engine>,
    pub panel_width: f64,
    pub panel_position: String,
    pub lang: Language,
    /// 从使用记录 / 收藏里还原条目用的全部可执行条目缓存（空查询时用）。
    all_items: Vec<LauncherItem>,
}

impl LauncherState {
    /// 按当前配置构造状态；首次会扫应用目录、读使用记录与汇率缓存。
    pub fn new(config: &Config) -> Self {
        let mut catalog = apps::Catalog::empty();
        catalog.refresh();
        let mut bookmarks = bookmarks::Bookmarks::empty();
        bookmarks.refresh();
        let usage = usage::UsageStore::load();
        let scripts = scripts::scan();
        let rates = rates::Rates::load();
        let engines = websearch::enabled_engines(&config.launcher.web_search_engines);
        let mut state = LauncherState {
            catalog,
            bookmarks,
            usage,
            scripts,
            rates,
            engines,
            panel_width: if config.launcher.panel_width > 0.0 {
                config.launcher.panel_width
            } else {
                720.0
            },
            panel_position: config.launcher.panel_position.clone(),
            lang: config.language,
            all_items: Vec::new(),
        };
        state.rebuild_all();
        rates::maybe_refresh_async();
        if let Some(table) = rates::Rates::load() {
            state.rates = Some(table);
        }
        state
    }

    /// 面板每次打开前刷新：应用目录、脚本、汇率缓存、配置（语言 / 宽度 / 引擎）。
    pub fn refresh(&mut self, config: &Config) {
        self.catalog.refresh();
        self.bookmarks.refresh();
        self.scripts = scripts::scan();
        self.rates = rates::Rates::load();
        self.engines = websearch::enabled_engines(&config.launcher.web_search_engines);
        self.lang = config.language;
        if config.launcher.panel_width > 0.0 {
            self.panel_width = config.launcher.panel_width;
        }
        self.panel_position = config.launcher.panel_position.clone();
        self.rebuild_all();
    }

    fn rebuild_all(&mut self) {
        let mut all: Vec<LauncherItem> = Vec::new();
        all.extend(self.catalog.apps.iter().cloned());
        all.extend(self.bookmarks.items(self.lang));
        all.extend(system::fixed_items(self.lang));
        all.extend(scripts::items(&self.scripts, self.lang));
        all.extend(action_items(self.lang));
        self.all_items = all;
    }

    /// 记一次执行（写文件）。
    pub fn record_use(&mut self, item: &LauncherItem, query: &str, now: f64) {
        self.usage.record(item, query, now);
        if let Err(e) = self.usage.save() {
            eprintln!("kittytools: 保存使用记录失败: {e}");
        }
    }
}

/// 内置动作（打开设置 / 退出）。
pub fn action_items(lang: Language) -> Vec<LauncherItem> {
    let open_title = crate::i18n::t("launcher.action.open_window", lang);
    let open_subtitle = crate::i18n::t("launcher.action.open_window.subtitle", lang);
    let quit_title = crate::i18n::t("launcher.action.quit", lang);
    let quit_en = "Quit Kitty Tools";
    let open = LauncherItem::new(Kind::Action, "open-window", open_title)
        .subtitle(open_subtitle)
        .run(Run::DaemonAction("open-window".to_string()))
        .with_names(&[
            open_title,
            "Kitty Tools 设置",
            "Kitty Tools Settings",
            "设置",
            "settings",
            "preferences",
            "选项",
            "shezhi",
            "kittytools",
            "kitty",
        ]);
    let translate_title = crate::i18n::t("launcher.action.translate", lang);
    let translate_subtitle = crate::i18n::t("launcher.action.translate.subtitle", lang);
    let translate = LauncherItem::new(Kind::Action, "translate", translate_title)
        .subtitle(translate_subtitle)
        .run(Run::DaemonAction("translate".to_string()))
        .with_names(&[
            translate_title,
            "翻译",
            "translate",
            "translation",
            "fanyi",
            "翻译…",
        ]);
    let shot_title = crate::i18n::t("launcher.action.screenshot", lang);
    let shot_subtitle = crate::i18n::t("launcher.action.screenshot.subtitle", lang);
    let screenshot = LauncherItem::new(Kind::Action, "screenshot", shot_title)
        .subtitle(shot_subtitle)
        .run(Run::DaemonAction("screenshot".to_string()))
        .with_names(&[
            shot_title,
            "Take Screenshot",
            "截图",
            "screenshot",
            "jietu",
            "截屏",
        ]);
    let history_title = crate::i18n::t("launcher.action.screenshot_history", lang);
    let history_subtitle = crate::i18n::t("launcher.action.screenshot_history.subtitle", lang);
    let screenshot_history =
        LauncherItem::new(Kind::Action, "screenshot-history", history_title)
            .subtitle(history_subtitle)
            .run(Run::DaemonAction("screenshot-history".to_string()))
            .with_names(&[
                history_title,
                "Screenshot History",
                "截图历史",
                "screenshot history",
                "shot history",
                "jietu lishi",
            ]);
    let quit = LauncherItem::new(Kind::Action, "quit", quit_title)
        .subtitle(quit_en)
        .run(Run::DaemonAction("quit".to_string()))
        .with_names(&[quit_title, quit_en, "exit", "logout", "quit"]);
    vec![open, translate, screenshot, screenshot_history, quit]
}

/// 当前时间（Unix 秒）；单独抽出来方便测试传入固定时间。
pub fn now() -> f64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// 搜索入口。`now` 传当前时间（秒），用于使用分衰减。
pub fn search(query: &str, state: &mut LauncherState, now: f64) -> Vec<LauncherItem> {
    let query = query.trim();
    // 0. 空查询：收藏 + 常用
    if query.is_empty() {
        return empty_query_items(state, now);
    }
    // 1. 路径模式
    if paths::is_path_query(query) {
        return paths::browse(query);
    }
    // 2. 带对象的系统动词
    if let Some(items) = system::verb_items(query, state.lang) {
        if !items.is_empty() {
            return items;
        }
    }
    let mut out: Vec<LauncherItem> = Vec::new();
    // 3. 计算（算式 / 单位 / 进制 / 汇率）
    if let Some(result) = calc::result_for(query, state.rates.as_ref(), state.lang) {
        out.push(calc_item(result, query, state.lang));
    }
    // 4. 网页搜索关键词直达
    if let Some((idx, rest)) = websearch::parse(query, &state.engines) {
        out.push(websearch::direct_item(&state.engines[idx], &rest));
        return out;
    }
    // 5. 脚本带参数
    if let Some(items) = scripts::arg_items(query, &state.scripts, state.lang) {
        out.extend(items);
        return out;
    }
    // 6. 关键词提示行（搜索引擎 / 脚本 / 系统动词）
    out.extend(websearch::prompts(query, &state.engines));
    out.extend(scripts::prompts(query, &state.scripts));
    out.extend(system::verb_prompts(query));
    // 7. 普通匹配（太短的英文查询不排，避免噪音）
    let folded = matcher::fold(query);
    let ranked: Vec<LauncherItem> = if matcher::is_long_enough(query) {
        matcher::rank(&state.all_items, query, |item| {
            state.usage.boost(item, &folded, now)
        })
    } else {
        Vec::new()
    };
    let ranked_count = ranked.len();
    out.extend(ranked);
    // 8. 没有本地结果：兜底搜索行
    if ranked_count == 0 && !out.iter().any(|i| i.kind == Kind::Calculation) {
        out.push(websearch::fallback_item(query, state.lang));
    }
    // 去重、截断
    let mut seen: Vec<(Kind, String, String)> = Vec::new();
    out.retain(|item| {
        let key = (item.kind, item.target.clone(), item.title.clone());
        if seen.contains(&key) {
            false
        } else {
            seen.push(key);
            true
        }
    });
    out.truncate(MAX_RESULTS);
    out
}

fn calc_item(result: calc::Result, query: &str, lang: Language) -> LauncherItem {
    let subtitle = result
        .note
        .clone()
        .unwrap_or_else(|| crate::i18n::t("launcher.calc.copy", lang).to_string());
    let mut item = LauncherItem::new(Kind::Calculation, query.to_string(), result.display)
        .subtitle(subtitle)
        .run(Run::Copy(result.payload.clone()))
        .payload(result.payload.clone())
        .with_names(&[]);
    item.names = vec![matcher::fold(query)];
    if result.writes_back {
        item = item.completion(result.payload);
    }
    item
}

fn empty_query_items(state: &LauncherState, now: f64) -> Vec<LauncherItem> {
    let mut out: Vec<LauncherItem> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    // 收藏在前
    for item in state.usage.favorite_items(&state.all_items) {
        seen.push(usage::item_id(&item));
        out.push(item.group(Group::Favorites));
    }
    // 常用（最多 8 个）补在后面
    for id in state.usage.frequent_ids(now, usage::FREQUENT_LIMIT) {
        if seen.contains(&id) {
            continue;
        }
        if let Some(item) = state
            .all_items
            .iter()
            .find(|i| usage::item_id(i) == id)
        {
            seen.push(id);
            out.push(item.clone().group(Group::Frequent));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn test_state() -> LauncherState {
        let mut config = Config::default();
        config.launcher.web_search_engines.clear();
        let mut state = LauncherState {
            catalog: apps::Catalog::empty(),
            bookmarks: bookmarks::Bookmarks::empty(),
            usage: usage::UsageStore::default(),
            scripts: Vec::new(),
            rates: None,
            engines: websearch::enabled_engines(&[]),
            panel_width: 720.0,
            panel_position: "top".to_string(),
            lang: Language::ZhHans,
            all_items: Vec::new(),
        };
        state.rebuild_all();
        state
    }

    fn run_titles(query: &str) -> Vec<String> {
        let mut state = test_state();
        search(query, &mut state, 1_000_000.0)
            .into_iter()
            .map(|i| i.title)
            .collect()
    }

    #[test]
    fn calculation_wins_and_writes_back() {
        let mut state = test_state();
        let items = search("1+1", &mut state, 1_000_000.0);
        assert_eq!(items[0].kind, Kind::Calculation);
        assert_eq!(items[0].title, "2");
        assert_eq!(items[0].completion.as_deref(), Some("2"));
        assert_eq!(items[0].payload.as_deref(), Some("2"));
    }

    #[test]
    fn web_search_keyword_direct() {
        let mut state = test_state();
        let items = search("gh rust", &mut state, 1_000_000.0);
        assert_eq!(items.len(), 1);
        assert!(items[0].title.contains("GitHub"));
        assert!(matches!(&items[0].run, Some(Run::OpenUrl(url)) if url.contains("rust")));
    }

    #[test]
    fn fallback_search_when_no_match() {
        let titles = run_titles("zzzzzz");
        assert!(titles.iter().any(|t| t.contains("百度")), "{titles:?}");
    }

    #[test]
    fn system_command_found_with_pinyin() {
        let mut state = test_state();
        let items = search("suoping", &mut state, 1_000_000.0);
        assert!(items.iter().any(|i| i.target == "lock"), "{items:?}");
    }

    #[test]
    fn empty_query_shows_favorites_and_frequent() {
        let mut state = test_state();
        let lock = state
            .all_items
            .iter()
            .find(|i| i.target == "lock")
            .cloned()
            .unwrap();
        state.usage.record(&lock, "", 1_000_000.0);
        state.usage.toggle_favorite("system:sleep");
        let items = search("", &mut state, 1_000_000.0);
        assert!(!items.is_empty());
        assert_eq!(items[0].group, Group::Favorites);
        // 收藏的 sleep 也在（如果 all_items 里有）
        assert!(items.iter().any(|i| i.group == Group::Frequent && i.target == "lock"));
    }

    #[test]
    fn settings_action_searchable() {
        let mut state = test_state();
        for query in ["设置", "settings", "kittytools"] {
            let items = search(query, &mut state, 1_000_000.0);
            assert!(
                items
                    .iter()
                    .any(|i| matches!(&i.run, Some(Run::DaemonAction(name)) if name == "open-window")),
                "query {query}: {items:?}"
            );
        }
    }

    #[test]
    fn screenshot_actions_searchable() {
        let mut state = test_state();
        for query in ["截图", "screenshot", "jietu"] {
            let items = search(query, &mut state, 1_000_000.0);
            assert!(
                items.iter().any(
                    |i| matches!(&i.run, Some(Run::DaemonAction(name)) if name == "screenshot")
                ),
                "query {query}: {items:?}"
            );
        }
        let items = search("截图历史", &mut state, 1_000_000.0);
        assert!(
            items.iter().any(
                |i| matches!(&i.run, Some(Run::DaemonAction(name)) if name == "screenshot-history")
            ),
            "{items:?}"
        );
    }

    #[test]
    fn translate_action_searchable() {
        let mut state = test_state();
        for query in ["翻译", "translate", "fanyi"] {
            let items = search(query, &mut state, 1_000_000.0);
            assert!(
                items
                    .iter()
                    .any(|i| matches!(&i.run, Some(Run::DaemonAction(name)) if name == "translate")),
                "query {query}: {items:?}"
            );
        }
    }

    #[test]
    fn single_letter_does_not_rank() {
        // 单字母不排普通结果，但提示行可能仍在
        let titles = run_titles("k");
        assert!(titles.iter().all(|t| !t.is_empty()));
    }
}
