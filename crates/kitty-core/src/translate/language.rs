//! 翻译语言（精简版：只支持简体中文 + 英文）。
//!
//! 规则照参考 `Language.swift` 精简：
//! - 源语言 = 自动检测或固定；目标语言 = 自动或固定；设置里只有第一 / 第二语言；
//! - 目标「自动」：原文是第一语言就译成第二语言，否则译成第一语言；
//! - 源自动、固定目标正好是原文语言：改按「自动」译，并标 `fell_back`；
//! - 源和目标都固定且相同：目标按「自动」处理。

use serde::{Deserialize, Serialize};
use std::fmt;

/// 翻译语言：只保留简体中文与英文。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Lang {
    #[serde(rename = "zh-Hans")]
    ZhHans,
    #[serde(rename = "en")]
    En,
}

impl Lang {
    pub const ALL: [Lang; 2] = [Lang::ZhHans, Lang::En];

    /// 存库 / 发给服务用的语言码。
    pub fn code(self) -> &'static str {
        match self {
            Lang::ZhHans => "zh-Hans",
            Lang::En => "en",
        }
    }

    pub fn parse_code(text: &str) -> Option<Lang> {
        match text.trim() {
            "zh-Hans" | "zh-hans" | "zh" | "zh-CN" => Some(Lang::ZhHans),
            "en" | "en-US" | "en-GB" => Some(Lang::En),
            _ => None,
        }
    }

    /// 界面上的语言名（跟界面语言）。
    pub fn title(self, ui: crate::config::Language) -> &'static str {
        match (self, ui) {
            (Lang::ZhHans, crate::config::Language::ZhHans) => "简体中文",
            (Lang::ZhHans, crate::config::Language::En) => "Simplified Chinese",
            (Lang::En, _) => "English",
        }
    }

    /// 浮窗顶栏胶囊里的短语言名。
    pub fn short_title(self, ui: crate::config::Language) -> &'static str {
        match (self, ui) {
            (Lang::ZhHans, crate::config::Language::En) => "Chinese",
            (Lang::ZhHans, crate::config::Language::ZhHans) => "中文",
            (Lang::En, _) => "English",
        }
    }

    /// 中文提示词里用的语言名（固定中文，不跟界面语言变）。
    pub fn chinese_name(self) -> &'static str {
        match self {
            Lang::ZhHans => "简体中文",
            Lang::En => "英文",
        }
    }
}

impl fmt::Display for Lang {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl From<crate::config::Language> for Lang {
    fn from(l: crate::config::Language) -> Self {
        match l {
            crate::config::Language::ZhHans => Lang::ZhHans,
            crate::config::Language::En => Lang::En,
        }
    }
}

/// 本地检测原文语种：汉字够多 → 中文；有拉丁字母 → 英文；纯数字符号 → 未知。
pub fn detect(text: &str) -> Option<Lang> {
    let sample: String = text.chars().take(2000).collect();
    let han = sample.chars().filter(|c| is_han(*c)).count();
    let latin = sample.chars().filter(|c| c.is_ascii_alphabetic()).count();
    if han == 0 && latin == 0 {
        return None;
    }
    if han > 0 && han * 2 >= latin {
        Some(Lang::ZhHans)
    } else {
        Some(Lang::En)
    }
}

fn is_han(c: char) -> bool {
    matches!(c as u32, 0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0xF900..=0xFAFF)
}

/// 一次翻译的方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    /// 发给服务的源语言：用户固定了才有；自动时交给服务自己识别（本地检测只用来定目标和显示）。
    pub from: Option<Lang>,
    pub to: Lang,
    /// 源自动、选的固定目标正好是原文语言，改按「自动」译了。
    pub fell_back: bool,
}

/// 解析源 / 目标方向。`source`: None = 自动；`target`: None = 自动。
pub fn resolve(
    source: Option<Lang>,
    target: Option<Lang>,
    detected: Option<Lang>,
    first: Lang,
    second: Lang,
) -> Plan {
    let original = source.or(detected);
    let auto = if original == Some(first) {
        second
    } else {
        first
    };
    let Some(target) = target else {
        return Plan {
            from: source,
            to: auto,
            fell_back: false,
        };
    };
    if Some(target) == source {
        return Plan {
            from: source,
            to: auto,
            fell_back: false,
        };
    }
    if source.is_none() && original == Some(target) {
        return Plan {
            from: None,
            to: auto,
            fell_back: true,
        };
    }
    Plan {
        from: source,
        to: target,
        fell_back: false,
    }
}

/// 第一 / 第二语言：两个选成同一种时第二语言退回另一种。
pub fn preferred_pair(first: Lang, second: Lang) -> (Lang, Lang) {
    if second == first {
        let fallback = if first == Lang::En {
            Lang::ZhHans
        } else {
            Lang::En
        };
        (first, fallback)
    } else {
        (first, second)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_chinese_and_english() {
        assert_eq!(detect("你好，世界"), Some(Lang::ZhHans));
        assert_eq!(detect("请帮我 review 一下这个 PR"), Some(Lang::ZhHans));
        assert_eq!(detect("Hello world"), Some(Lang::En));
        assert_eq!(detect("12345 !?"), None);
        assert_eq!(detect(""), None);
    }

    #[test]
    fn resolve_auto_target() {
        let p = resolve(None, None, Some(Lang::ZhHans), Lang::ZhHans, Lang::En);
        assert_eq!(p, Plan { from: None, to: Lang::En, fell_back: false });
        let p = resolve(None, None, Some(Lang::En), Lang::ZhHans, Lang::En);
        assert_eq!(p, Plan { from: None, to: Lang::ZhHans, fell_back: false });
        let p = resolve(None, None, None, Lang::ZhHans, Lang::En);
        assert_eq!(p, Plan { from: None, to: Lang::ZhHans, fell_back: false });
    }

    #[test]
    fn resolve_fixed_and_fallback() {
        let p = resolve(Some(Lang::ZhHans), Some(Lang::En), None, Lang::ZhHans, Lang::En);
        assert_eq!(p, Plan { from: Some(Lang::ZhHans), to: Lang::En, fell_back: false });
        // 源自动、目标正好是原文语言 → 退回自动并标记
        let p = resolve(None, Some(Lang::ZhHans), Some(Lang::ZhHans), Lang::ZhHans, Lang::En);
        assert_eq!(p, Plan { from: None, to: Lang::En, fell_back: true });
        // 源和目标相同 → 目标按自动
        let p = resolve(Some(Lang::En), Some(Lang::En), None, Lang::ZhHans, Lang::En);
        assert_eq!(p, Plan { from: Some(Lang::En), to: Lang::ZhHans, fell_back: false });
    }

    #[test]
    fn pair_falls_back_when_equal() {
        assert_eq!(preferred_pair(Lang::ZhHans, Lang::ZhHans), (Lang::ZhHans, Lang::En));
        assert_eq!(preferred_pair(Lang::En, Lang::En), (Lang::En, Lang::ZhHans));
        assert_eq!(preferred_pair(Lang::En, Lang::ZhHans), (Lang::En, Lang::ZhHans));
    }

    #[test]
    fn serde_and_codes() {
        let json = serde_json::to_string(&Lang::ZhHans).unwrap();
        assert_eq!(json, "\"zh-Hans\"");
        assert_eq!(Lang::parse_code("en"), Some(Lang::En));
        assert_eq!(Lang::parse_code("zh-Hans"), Some(Lang::ZhHans));
        assert_eq!(Lang::parse_code("ja"), None);
    }
}
