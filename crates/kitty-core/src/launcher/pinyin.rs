//! 拼音辅助：中文名转全拼与首字母（用于匹配与提示）。

use pinyin::ToPinyin;

/// 返回 (全拼, 首字母)；不含汉字时返回 None。
/// 非汉字字符原样（小写）保留进两个串，方便 `百度网盘` → `baiduwangpan`。
pub fn pinyin(text: &str) -> Option<(String, String)> {
    let mut full = String::new();
    let mut initials = String::new();
    let mut has_han = false;
    for ch in text.chars() {
        if let Some(py) = ch.to_pinyin() {
            full.push_str(py.plain());
            initials.push_str(py.first_letter());
            has_han = true;
        } else if ch.is_alphanumeric() {
            let lower = ch.to_lowercase().collect::<String>();
            full.push_str(&lower);
            initials.push_str(&lower);
        }
    }
    if has_han {
        Some((full, initials))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinyin_full_and_initials() {
        let (full, ini) = pinyin("计算器").unwrap();
        assert_eq!(full, "jisuanqi");
        assert_eq!(ini, "jsq");
    }

    #[test]
    fn pinyin_mixed_ascii() {
        let (full, ini) = pinyin("百度网盘").unwrap();
        assert_eq!(full, "baiduwangpan");
        assert_eq!(ini, "bdwp");
        assert!(pinyin("Firefox").is_none());
    }
}
