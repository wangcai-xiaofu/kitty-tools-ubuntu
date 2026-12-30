//! 启动器匹配与排序（纯函数，配单测）。
//!
//! 移植自参考仓库 `LauncherMatch.swift`：查询按空白分词，每个词都要命中某个名字（AND），各词取最好的一档、
//! 整体取最差的那个词：完全相同 100 > 名字开头 80 > 词首 60 > 首字母缩写开头 50 > 子串 40。
//! 最终分 = 匹配分 ×（1 + 0.5·f/(f+3) + a/(a+0.5)），f / a 是全局 / 同查询的使用分。
//! 同分时：priority（系统命令、脚本最后）→ 标题短的在前 → 原顺序。

use super::items::{Kind, LauncherItem};

/// 折叠：全角转半角、去变音符、转小写。
pub fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        let normalized = match ch {
            '\u{3000}' => ' ',
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(ch as u32 - 0xFEE0).unwrap_or(ch),
            _ => ch,
        };
        let normalized = strip_diacritic(normalized);
        for lc in normalized.to_lowercase() {
            out.push(lc);
        }
    }
    out
}

fn strip_diacritic(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
        'ç' => 'c',
        'è' | 'é' | 'ê' | 'ë' => 'e',
        'ì' | 'í' | 'î' | 'ï' => 'i',
        'ñ' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
        'ù' | 'ú' | 'û' | 'ü' => 'u',
        'ý' | 'ÿ' => 'y',
        _ => c,
    }
}

/// 首字母缩写：按空格 / 标点 / 驼峰分词取首字母（AppCleaner → ac，Visual Studio Code → vsc）。
pub fn initials(name: &str) -> String {
    let mut result = String::new();
    let mut previous: Option<char> = None;
    for ch in name.chars() {
        let is_word = ch.is_alphanumeric();
        let prev_is_word = previous.map(|p| p.is_alphanumeric()).unwrap_or(false);
        let camel = ch.is_uppercase() && previous.map(|p| p.is_lowercase()).unwrap_or(false);
        if is_word && (!prev_is_word || camel) {
            result.push(ch);
        }
        previous = Some(ch);
    }
    fold(&result)
}

/// 查询粗筛：每个词都是某个名字的子串，或者（≥ 2 字时）某个首字母缩写的开头。
pub fn may_match(tokens: &[String], item: &LauncherItem) -> bool {
    tokens.iter().all(|token| {
        item.names.iter().any(|name| name.contains(token.as_str()))
            || (token.chars().count() >= 2
                && item.initials.iter().any(|ini| ini.starts_with(token.as_str())))
    })
}

/// 至少 2 个字（1 个字母命中太多）；含非 ASCII（中文）时 1 个字就够。
pub fn is_long_enough(query: &str) -> bool {
    let text = query.trim();
    text.chars().count() >= 2 || text.chars().any(|c| !c.is_ascii())
}

/// 关键词提示行匹配结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptMatch {
    Exact,
    Partial,
}

/// 关键词提示行：整个是关键词 = exact；关键词 / 别名 / 全拼的开头 = partial。
/// 关键词与别名都应是折叠后、不带空白的形式。
pub fn prompt_match(query: &str, keywords: &[String], aliases: &[String]) -> Option<PromptMatch> {
    let text: String = fold(query).chars().filter(|c| !c.is_whitespace()).collect();
    if text.is_empty() {
        return None;
    }
    if keywords.iter().any(|k| k == &text) {
        return Some(PromptMatch::Exact);
    }
    if !is_long_enough(&text) {
        return None;
    }
    if keywords
        .iter()
        .chain(aliases.iter())
        .any(|k| k.starts_with(text.as_str()))
    {
        return Some(PromptMatch::Partial);
    }
    None
}

/// 查询切成词（折叠、去首尾空白）。
pub fn tokens(query: &str) -> Vec<String> {
    fold(query.trim())
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

/// 匹配分；0 表示不匹配。
pub fn score(query: &str, item: &LauncherItem) -> f64 {
    score_names(query, &item.names, &item.initials)
}

/// 只给名字与首字母的匹配分。
pub fn score_names(query: &str, names: &[String], initials: &[String]) -> f64 {
    let whole = fold(query.trim());
    if whole.is_empty() {
        return 0.0;
    }
    let parts: Vec<&str> = whole.split_whitespace().collect();
    let per_token = parts
        .iter()
        .map(|t| tier(t, names, initials))
        .fold(f64::INFINITY, f64::min);
    let per_token = if per_token.is_finite() { per_token } else { 0.0 };
    if parts.len() > 1 {
        tier(&whole, names, initials).max(per_token)
    } else {
        per_token
    }
}

fn tier(token: &str, names: &[String], initials: &[String]) -> f64 {
    let mut best: f64 = 0.0;
    for name in names {
        if name == token {
            return 100.0;
        }
        if name.starts_with(token) {
            best = best.max(80.0);
        } else if best < 60.0 && name.contains(token) {
            let word_start = name
                .split(|c: char| !c.is_alphanumeric())
                .any(|word| word.starts_with(token));
            best = best.max(if word_start { 60.0 } else { 40.0 });
        }
    }
    if best < 50.0
        && token.chars().count() >= 2
        && initials.iter().any(|ini| ini.starts_with(token))
    {
        best = 50.0;
    }
    best
}

/// 同分时的先后：系统命令、脚本、以及内置「退出」动作排最后。
pub fn priority(item: &LauncherItem) -> u8 {
    match item.kind {
        Kind::System | Kind::Script => 1,
        Kind::Action if item.target == "quit" => 1,
        _ => 0,
    }
}

/// 匹配分乘上使用加成。
pub fn weighted(match_score: f64, global: f64, query: f64) -> f64 {
    match_score * (1.0 + 0.5 * global / (global + 3.0) + query / (query + 0.5))
}

/// 匹配、加使用加成、排序。boost 返回 (全局使用分, 同查询使用分)，都已衰减到当前时刻。
pub fn rank<F>(items: &[LauncherItem], query: &str, boost: F) -> Vec<LauncherItem>
where
    F: Fn(&LauncherItem) -> (f64, f64),
{
    let mut scored: Vec<(usize, &LauncherItem, f64)> = items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            let m = score(query, item);
            if m <= 0.0 {
                return None;
            }
            let (f, a) = boost(item);
            Some((index, item, weighted(m, f, a)))
        })
        .collect();
    scored.sort_by(|(ia, a, sa), (ib, b, sb)| {
        sb.partial_cmp(sa)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| priority(a).cmp(&priority(b)))
            .then_with(|| a.title.chars().count().cmp(&b.title.chars().count()))
            .then_with(|| ia.cmp(ib))
    });
    scored.into_iter().map(|(_, item, _)| item.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::items::LauncherItem;

    fn app(title: &str, names: &[&str], initials_: &[&str]) -> LauncherItem {
        let mut item = LauncherItem::new(Kind::App, title, title);
        item.names = names.iter().map(|n| fold(n)).collect();
        item.initials = initials_.iter().map(|s| s.to_string()).collect();
        item
    }

    #[test]
    fn fold_width_and_case() {
        assert_eq!(fold("ＦｉｒｅＦｏｘ"), "firefox");
        assert_eq!(fold("Café"), "cafe");
    }

    #[test]
    fn initials_from_words_and_camel() {
        assert_eq!(initials("Visual Studio Code"), "vsc");
        assert_eq!(initials("AppCleaner"), "ac");
    }

    #[test]
    fn tier_ordering() {
        let item = app("Visual Studio Code", &["visual studio code"], &["vsc"]);
        assert_eq!(score("visual studio code", &item), 100.0);
        assert_eq!(score("vis", &item), 80.0);
        assert_eq!(score("studio", &item), 60.0);
        assert_eq!(score("vsc", &item), 50.0);
        assert_eq!(score("code", &item), 60.0);
        assert_eq!(score("zzz", &item), 0.0);
    }

    #[test]
    fn multi_token_and_matching() {
        let item = app("Visual Studio Code", &["visual studio code"], &[]);
        assert_eq!(score("visual code", &item), 60.0);
        assert_eq!(score("vis code", &item), 60.0);
        assert_eq!(score("visual zzz", &item), 0.0);
    }

    #[test]
    fn prompt_match_exact_and_partial() {
        let kw = vec!["kill".to_string()];
        let alias = vec!["进程".to_string(), "jincheng".to_string()];
        assert_eq!(prompt_match("kill", &kw, &alias), Some(PromptMatch::Exact));
        assert_eq!(prompt_match("ki", &kw, &alias), Some(PromptMatch::Partial));
        // 英文单字母不算 partial
        assert_eq!(prompt_match("k", &kw, &alias), None);
        // 中文一个字就算
        assert_eq!(prompt_match("进", &kw, &alias), Some(PromptMatch::Partial));
        assert_eq!(prompt_match("jinc", &kw, &alias), Some(PromptMatch::Partial));
        assert_eq!(prompt_match("", &kw, &alias), None);
    }

    #[test]
    fn weighted_boost() {
        // 没用过：×1
        assert!((weighted(80.0, 0.0, 0.0) - 80.0).abs() < 1e-9);
        // 同查询用过一次：+0.67 左右，压过全局用得再多（最多 +0.5）
        let once = weighted(80.0, 0.0, 1.0);
        let global_many = weighted(80.0, 1e9, 0.0);
        assert!(once > global_many);
    }

    #[test]
    fn rank_puts_system_after_app_on_tie() {
        let mut app_item = app("Slack", &["slack"], &["s"]);
        app_item.kind = Kind::App;
        let mut sys_item = app("睡眠", &["睡眠", "sleep"], &["sm"]);
        sys_item.kind = Kind::System;
        let ranked = rank(&[sys_item, app_item], "s", |_| (0.0, 0.0));
        // 两个都是前缀 80 分，同分时 App 排在系统命令前面。
        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].title, "Slack");
        assert_eq!(ranked[1].title, "睡眠");
    }

    #[test]
    fn rank_filters_and_orders_by_score() {
        let chrome = app("Google Chrome", &["google chrome", "chrome"], &["gc"]);
        let calculator = app("计算器", &["计算器", "calculator"], &["jsq"]);
        let ranked = rank(&[chrome, calculator], "calc", |_| (0.0, 0.0));
        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].title, "计算器");
    }

    #[test]
    fn may_match_coarse_filter() {
        let item = app("Visual Studio Code", &["visual studio code"], &["vsc"]);
        assert!(may_match(&tokens("vsc"), &item));
        assert!(may_match(&tokens("studio"), &item));
        assert!(!may_match(&tokens("zz"), &item));
    }
}
