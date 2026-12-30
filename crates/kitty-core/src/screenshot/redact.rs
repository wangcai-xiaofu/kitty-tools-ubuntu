//! 一键自动打码：在 OCR 识别出的文字行里找手机号、邮箱、银行卡号、身份证号，
//! 给出要打码的字符范围（重叠合并），再换算成 OCR 词框对应的矩形。
//!
//! 纯函数，配单测；识别（tesseract）在 [`super::ocr`] 里。

use super::ocr::OcrLine;

/// 一行文字里要打码的字符范围（`[start, end)`，按 `char` 下标，按出现顺序、已合并重叠）。
pub fn ranges(text: &str) -> Vec<(usize, usize)> {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let mut found: Vec<(usize, usize)> = Vec::new();

    // 邮箱：找 @，向左收 local，向右收 domain
    for i in 0..n {
        if chars[i] != '@' {
            continue;
        }
        let mut start = i;
        while start > 0 && is_local_char(chars[start - 1]) {
            start -= 1;
        }
        let mut end = i + 1;
        while end < n && (chars[end].is_ascii_alphanumeric() || chars[end] == '.' || chars[end] == '-') {
            end += 1;
        }
        // 去掉尾部非域名的标点（句号等）
        while end > i + 1 && matches!(chars[end - 1], '.' | '-') {
            end -= 1;
        }
        if start == i || end <= i + 1 {
            continue;
        }
        let local: String = chars[start..i].iter().collect();
        let domain: String = chars[i + 1..end].iter().collect();
        if !local.chars().any(|c| c.is_ascii_alphanumeric()) {
            continue;
        }
        let labels: Vec<&str> = domain.split('.').collect();
        if labels.len() < 2 {
            continue;
        }
        let tld = labels[labels.len() - 1];
        if tld.len() < 2 || !tld.chars().all(|c| c.is_ascii_alphabetic()) {
            continue;
        }
        // 图片资源名 icon@2x.png 不算邮箱
        if is_asset_domain(labels[0]) {
            continue;
        }
        found.push((start, end));
    }

    // 手机号 / 银行卡 / 身份证：数字串里找
    let mut i = 0;
    while i < n {
        if !chars[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < n && chars[j].is_ascii_digit() {
            j += 1;
        }
        let run = &chars[i..j];
        // 手机号（1[3-9] + 9 位）
        if run.len() == 11 && run[0] == '1' && ('3'..='9').contains(&run[1]) {
            found.push((i, j));
        }
        // 银行卡（15–19 位，号段 + Luhn）
        if (15..=19).contains(&run.len()) {
            let digits: Vec<u32> = run.iter().map(|c| c.to_digit(10).unwrap_or(0)).collect();
            if is_card_number(&digits) {
                found.push((i, j));
            }
        }
        i = j;
    }

    // 身份证：17 位数字 + 校验位（0-9 / X）
    for i in 0..n {
        if i + 18 > n {
            break;
        }
        if i > 0 && chars[i - 1].is_ascii_alphanumeric() {
            continue;
        }
        if i + 18 < n && chars[i + 18].is_ascii_alphanumeric() {
            continue;
        }
        let slice = &chars[i..i + 18];
        if slice[..17].iter().all(|c| c.is_ascii_digit())
            && (slice[17].is_ascii_digit() || slice[17] == 'X' || slice[17] == 'x')
            && is_id_number(slice)
        {
            found.push((i, i + 18));
        }
    }

    merge_ranges(found)
}

fn is_local_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '%' | '+' | '-')
}

/// `2x`、`3x` 这类后缀是图片资源名的倍率，不是邮箱域名。
fn is_asset_domain(label: &str) -> bool {
    let bytes = label.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    i >= 1 && &label[i..] == "x"
}

/// 银行卡：15–19 位，卡组织号段开头，过 Luhn。
pub fn is_card_number(digits: &[u32]) -> bool {
    if !(15..=19).contains(&digits.len()) {
        return false;
    }
    let first = digits[0];
    let prefix: u32 = digits
        .iter()
        .take(4)
        .fold(0, |acc, d| acc * 10 + *d);
    let recognized = (3..=6).contains(&first) || (2221..=2720).contains(&prefix);
    recognized && passes_luhn(digits)
}

pub fn passes_luhn(digits: &[u32]) -> bool {
    let mut sum = 0u32;
    let len = digits.len();
    for (idx, d) in digits.iter().enumerate() {
        let from_right = len - idx;
        if from_right % 2 == 0 {
            let dbl = d * 2;
            sum += if dbl > 9 { dbl - 9 } else { dbl };
        } else {
            sum += d;
        }
    }
    sum % 10 == 0
}

/// 身份证：地区码、出生日期、校验位都对得上。
fn is_id_number(chars: &[char]) -> bool {
    if chars.len() != 18 {
        return false;
    }
    let mut digits: Vec<u32> = Vec::with_capacity(17);
    for c in &chars[..17] {
        match c.to_digit(10) {
            Some(d) => digits.push(d),
            None => return false,
        }
    }
    // 地区码
    let region = digits[0] * 10 + digits[1];
    let region_ok = (11..=65).contains(&region) || matches!(region, 71 | 81 | 82 | 91);
    if !region_ok {
        return false;
    }
    // 出生日期
    let year = digits[6] * 1000 + digits[7] * 100 + digits[8] * 10 + digits[9];
    let month = digits[10] * 10 + digits[11];
    let day = digits[12] * 10 + digits[13];
    if !(1900..=2099).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return false;
    }
    // 校验位
    const WEIGHTS: [u32; 17] = [7, 9, 10, 5, 8, 4, 2, 1, 6, 3, 7, 9, 10, 5, 8, 4, 2];
    const CHECK: [char; 11] = ['1', '0', 'X', '9', '8', '7', '6', '5', '4', '3', '2'];
    let sum: u32 = digits.iter().zip(WEIGHTS.iter()).map(|(d, w)| d * w).sum();
    let expected = CHECK[(sum % 11) as usize];
    let actual = chars[17].to_ascii_uppercase();
    expected == actual
}

fn merge_ranges(mut ranges: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    ranges.sort_by_key(|r| (r.0, r.1));
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (start, end) in ranges {
        if let Some(last) = merged.last_mut() {
            if start <= last.1 {
                if end > last.1 {
                    last.1 = end;
                }
                continue;
            }
        }
        merged.push((start, end));
    }
    merged
}

/// 按 OCR 行算出要加马赛克的矩形（像素坐标，四周各留 4px）。
pub fn redact_rects(lines: &[OcrLine]) -> Vec<(f32, f32, f32, f32)> {
    let mut rects: Vec<(f32, f32, f32, f32)> = Vec::new();
    for line in lines {
        // 拼行文本，同时记录每个词占用的字符范围
        let mut text = String::new();
        let mut word_ranges: Vec<(usize, usize)> = Vec::new();
        for w in &line.words {
            let t = w.text.trim();
            if t.is_empty() {
                continue;
            }
            let mut start = text.chars().count();
            if !text.is_empty() {
                let prev = text.chars().last().unwrap_or(' ');
                let next = t.chars().next().unwrap_or(' ');
                let ascii_word = |c: char| c.is_ascii_alphanumeric() || c == '%' || c == '\'';
                if ascii_word(prev) && ascii_word(next) {
                    text.push(' ');
                    start += 1;
                }
            }
            text.push_str(t);
            let end = text.chars().count();
            word_ranges.push((start, end));
        }
        if text.is_empty() {
            continue;
        }
        for (rs, re) in ranges(&text) {
            let mut min_x = f32::MAX;
            let mut min_y = f32::MAX;
            let mut max_x = f32::MIN;
            let mut max_y = f32::MIN;
            let mut any = false;
            for (idx, (ws, we)) in word_ranges.iter().enumerate() {
                if *we > rs && *ws < re {
                    let w = &line.words[idx];
                    min_x = min_x.min(w.left);
                    min_y = min_y.min(w.top);
                    max_x = max_x.max(w.left + w.width);
                    max_y = max_y.max(w.top + w.height);
                    any = true;
                }
            }
            if !any {
                continue;
            }
            let pad = 4.0;
            rects.push((
                (min_x - pad).max(0.0),
                (min_y - pad).max(0.0),
                (max_x - min_x) + pad * 2.0,
                (max_y - min_y) + pad * 2.0,
            ));
        }
    }
    rects
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spans(text: &str) -> Vec<String> {
        let chars: Vec<char> = text.chars().collect();
        ranges(text)
            .into_iter()
            .map(|(a, b)| chars[a..b].iter().collect())
            .collect()
    }

    #[test]
    fn finds_email_and_skips_asset_names() {
        assert_eq!(
            spans("联系 user.name@example.com 谢谢"),
            vec!["user.name@example.com"]
        );
        let got = spans("icon@2x.png 和 AppIcon@3x.png");
        assert!(got.is_empty(), "got={got:?}");
        assert!(spans("a@b").is_empty());
    }

    #[test]
    fn finds_mobile_and_not_timestamps() {
        assert_eq!(spans("电话 13812345678。"), vec!["13812345678"]);
        assert!(spans("订单 202612281234567890").is_empty());
        assert!(spans("编号 138123456789").is_empty());
    }

    #[test]
    fn finds_valid_id_number_only() {
        assert_eq!(spans("身份证 11010519491231002X"), vec!["11010519491231002X"]);
        // 校验位错的不要
        assert!(spans("110105194912310021").is_empty());
        // 出生月份非法
        assert!(spans("11010519491331002X").is_empty());
    }

    #[test]
    fn finds_card_numbers_with_luhn() {
        assert_eq!(spans("卡号 4111 1111 1111 1111"), Vec::<String>::new());
        assert_eq!(spans("卡号 4111111111111111 请查收"), vec!["4111111111111111"]);
        // 19 位银联
        assert_eq!(spans("6222021234567890128"), vec!["6222021234567890128"]);
        // Luhn 不过
        assert!(spans("4111111111111112").is_empty());
        // 1 开头时间戳不算卡号
        assert!(!is_card_number(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 0, 1, 2, 3, 4, 5, 6]));
    }

    #[test]
    fn merges_overlapping_matches() {
        // 18 位身份证同时可能被当卡号匹配时，只输出一个合并范围
        let r = ranges("11010519491231002X");
        assert_eq!(r.len(), 1);
        assert_eq!(r[0], (0, 18));
    }

    #[test]
    fn rects_follow_word_boxes() {
        use super::super::ocr::OcrBox;
        let line = OcrLine {
            index: 0,
            words: vec![
                OcrBox {
                    text: "电话".into(),
                    left: 10.0,
                    top: 20.0,
                    width: 40.0,
                    height: 20.0,
                    conf: 90.0,
                    line: 0,
                },
                OcrBox {
                    text: "13812345678".into(),
                    left: 55.0,
                    top: 20.0,
                    width: 110.0,
                    height: 20.0,
                    conf: 90.0,
                    line: 0,
                },
            ],
        };
        let rects = redact_rects(&[line]);
        assert_eq!(rects.len(), 1);
        assert_eq!(rects[0], (51.0, 16.0, 118.0, 28.0));
    }
}
