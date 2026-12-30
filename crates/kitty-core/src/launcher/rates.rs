//! 启动器里的汇率换算：解析「100 usd to cny」「100 美元 转 人民币」「$100 in jpy」「美元兑人民币」，
//! 用本地缓存的汇率表换算；缓存过期时后台用 `curl` 取一份（失败静默，继续用缓存）。

use super::calc::{self, Result};
use crate::config::Language;
use crate::storage;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

/// 汇率表：1 USD 换 rates[代码] 那么多。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Rates {
    pub date: String,
    pub fetched_at: f64,
    pub rates: HashMap<String, f64>,
}

/// 缓存多久后后台刷新（数据源一天一更）。
const MAX_AGE: f64 = 6.0 * 3600.0;

impl Rates {
    pub fn load() -> Option<Rates> {
        let text = fs::read_to_string(storage::rates_file()).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path = storage::rates_file();
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        fs::write(&tmp, text)?;
        fs::rename(&tmp, &path)?;
        Ok(())
    }

    pub fn is_stale(&self, now: f64) -> bool {
        let age = now - self.fetched_at;
        !(0.0..MAX_AGE).contains(&age)
    }

    /// 从 USD 基准表换算。
    pub fn convert(&self, amount: f64, from: &str, to: &str) -> Option<f64> {
        let from_rate = if from == "USD" {
            1.0
        } else {
            *self.rates.get(from)?
        };
        let to_rate = if to == "USD" {
            1.0
        } else {
            *self.rates.get(to)?
        };
        if from_rate <= 0.0 {
            return None;
        }
        Some(amount / from_rate * to_rate)
    }
}

/// 解析一次换算请求。
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub amount: f64,
    pub amount_given: bool,
    pub from: String,
    pub to: Option<String>,
}

/// 常见货币：(代码, 中文名, 英文名, 符号/别名列表)。
/// 表外的货币仍可写大写三字母代码（只要汇率表里有）。
const CURRENCIES: &[(&str, &str, &str, &[&str])] = &[
    ("USD", "美元", "US Dollar", &["usd", "美元", "美金", "刀", "$", "us$", "usdollar"]),
    ("CNY", "人民币", "Chinese Yuan", &["cny", "rmb", "人民币", "元", "块", "¥", "￥"]),
    ("EUR", "欧元", "Euro", &["eur", "欧元", "€"]),
    ("JPY", "日元", "Japanese Yen", &["jpy", "日元", "日圆", "円", "¥jpy"]),
    ("GBP", "英镑", "British Pound", &["gbp", "英镑", "£"]),
    ("HKD", "港币", "Hong Kong Dollar", &["hkd", "港币", "港元", "hk$"]),
    ("TWD", "新台币", "New Taiwan Dollar", &["twd", "新台币", "台币", "nt$"]),
    ("KRW", "韩元", "South Korean Won", &["krw", "韩元", "韩币", "₩"]),
    ("AUD", "澳元", "Australian Dollar", &["aud", "澳元", "澳币", "a$"]),
    ("CAD", "加元", "Canadian Dollar", &["cad", "加元", "加币", "c$"]),
    ("SGD", "新加坡元", "Singapore Dollar", &["sgd", "新加坡元", "新币", "s$"]),
    ("CHF", "瑞士法郎", "Swiss Franc", &["chf", "瑞士法郎", "瑞郎"]),
    ("RUB", "卢布", "Russian Ruble", &["rub", "卢布", "₽"]),
    ("INR", "印度卢比", "Indian Rupee", &["inr", "卢比", "印度卢比", "₹"]),
    ("THB", "泰铢", "Thai Baht", &["thb", "泰铢", "฿"]),
    ("MYR", "马来西亚林吉特", "Malaysian Ringgit", &["myr", "林吉特", "马币"]),
    ("IDR", "印尼盾", "Indonesian Rupiah", &["idr", "印尼盾", "印尼卢比"]),
    ("PHP", "菲律宾比索", "Philippine Peso", &["php", "菲律宾比索"]),
    ("VND", "越南盾", "Vietnamese Dong", &["vnd", "越南盾"]),
    ("NZD", "新西兰元", "New Zealand Dollar", &["nzd", "新西兰元", "纽币"]),
    ("SEK", "瑞典克朗", "Swedish Krona", &["sek", "瑞典克朗"]),
    ("NOK", "挪威克朗", "Norwegian Krone", &["nok", "挪威克朗"]),
    ("DKK", "丹麦克朗", "Danish Krone", &["dkk", "丹麦克朗"]),
    ("PLN", "波兰兹罗提", "Polish Zloty", &["pln", "兹罗提"]),
    ("TRY", "土耳其里拉", "Turkish Lira", &["try", "里拉", "土耳其里拉"]),
    ("BRL", "巴西雷亚尔", "Brazilian Real", &["brl", "雷亚尔"]),
    ("MXN", "墨西哥比索", "Mexican Peso", &["mxn", "墨西哥比索"]),
    ("ZAR", "南非兰特", "South African Rand", &["zar", "兰特"]),
    ("AED", "阿联酋迪拉姆", "UAE Dirham", &["aed", "迪拉姆"]),
    ("SAR", "沙特里亚尔", "Saudi Riyal", &["sar", "里亚尔"]),
    ("ILS", "以色列谢克尔", "Israeli Shekel", &["ils", "谢克尔"]),
    ("CZK", "捷克克朗", "Czech Koruna", &["czk", "捷克克朗"]),
    ("HUF", "匈牙利福林", "Hungarian Forint", &["huf", "福林"]),
    ("UAH", "乌克兰格里夫纳", "Ukrainian Hryvnia", &["uah", "格里夫纳"]),
    ("KZT", "哈萨克斯坦坚戈", "Kazakhstani Tenge", &["kzt", "坚戈"]),
];

/// 中文货币名（结果右侧小字用）。
pub fn display_name(code: &str, lang: Language) -> String {
    for (c, zh, en, _) in CURRENCIES {
        if *c == code {
            return match lang {
                Language::ZhHans => zh.to_string(),
                Language::En => en.to_string(),
            };
        }
    }
    code.to_string()
}

fn common_codes() -> Vec<&'static str> {
    CURRENCIES.iter().map(|(c, _, _, _)| *c).collect()
}

/// 货币叫法 → 大写 ISO 代码。`confident`：小写三字母只有常用货币才算（避免把英文单词当货币）。
fn currency(token: &str) -> Option<(String, bool)> {
    let text = token.trim();
    if text.is_empty() {
        return None;
    }
    let lower = text.to_lowercase();
    for (code, _zh, _en, aliases) in CURRENCIES {
        if aliases.iter().any(|a| *a == lower) {
            // 大写代码或别名：confident
            return Some(((*code).to_string(), true));
        }
    }
    // 表外：恰好三字母按大写 ISO 代码试
    if text.len() == 3 && text.chars().all(|c| c.is_ascii_alphabetic()) {
        let code = text.to_uppercase();
        let upper = text.chars().all(|c| c.is_ascii_uppercase());
        let confident = upper || common_codes().contains(&code.as_str());
        return Some((code, confident));
    }
    None
}

/// 按连接词拆分查询，解析为 Request；不是汇率换算时返回 None。
pub fn request(query: &str) -> Option<Request> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return None;
    }
    let cleaned = clean(trimmed);
    let (text, asks_rate) = (cleaned.0.as_str(), cleaned.1);
    if text.is_empty() {
        return None;
    }
    if !text.to_lowercase().chars().any(|c| c.is_ascii_digit()) && !asks_rate && !mentions_currency(text)
    {
        return None;
    }
    // 连接词（长的在前）
    let connectors = [
        "换算成", "轉換成", "转换成", "兑换成", "兌換成", "换成", "換成", "转成", "轉成", "兑换",
        "兌換", "换算", "換算", "折合", "等于多少", "等於多少", "等于", "等於", "是多少", "多少",
        " to ", " in ", " into ", " as ", "对", "對", "换", "換", "转", "轉", "兑", "兌", "合",
        "=", "->", "→", "/",
    ];
    let lower_text = text.to_lowercase();
    for conn in connectors {
        let mut search_from = 0;
        while let Some(found) = lower_text[search_from..].find(conn) {
            let pos = search_from + found;
            // 从 text 对应位置切（lowercase 可能改变字节长度，这里只对 ASCII 连接词走到这里没问题；
            // 中文连接词长度一致）
            let left = &text[..pos];
            let right = &text[pos + conn.len()..];
            if let Some(req) = pair(left, right) {
                return Some(req);
            }
            search_from = pos + conn.len();
        }
    }
    // 空格隔开的两种货币：「usd cny」「100 usd cny」
    if let Some(space) = text.rfind(char::is_whitespace) {
        if let Some(req) = pair(&text[..space], &text[space + 1..]) {
            return Some(req);
        }
    }
    // 只有一边：换算成本机货币（CNY；本来就是 CNY 时换 USD）
    let side = parse_side(text)?;
    if side.0.is_none() && !(asks_rate && side.1) {
        return None;
    }
    Some(Request {
        amount: side.2.unwrap_or(1.0),
        amount_given: side.2.is_some(),
        from: side.0.unwrap_or_default(),
        to: None,
    })
}

fn mentions_currency(text: &str) -> bool {
    // 粗略判断：任一货币名/代码/符号出现在文本里
    let lower = text.to_lowercase();
    for (code, _zh, _en, aliases) in CURRENCIES {
        if aliases.iter().any(|a| lower.contains(a)) || lower.contains(&code.to_lowercase()) {
            return true;
        }
    }
    false
}

fn clean(query: &str) -> (String, bool) {
    let mut text = calc::normalize(query);
    for filler in ["请问", "可以", "大概", "大约", "现在", "今天", "能", "的", "呢", "吗", "?"] {
        text = text.replace(filler, "");
    }
    let mut text = text.trim().to_string();
    let before = text.clone();
    for prefix in ["汇率", "匯率"] {
        if let Some(rest) = text.strip_prefix(prefix) {
            text = rest.trim_start().to_string();
        }
    }
    for suffix in ["汇率", "匯率", "exchange rate", "exchange rates", "rate", "rates", "汇率"] {
        if text.to_lowercase().ends_with(suffix) {
            text = text[..text.len() - suffix.len()].trim_end().to_string();
            break;
        }
    }
    for suffix in ["多少钱", "是多少", "等于多少", "等於多少", "多少", "等于", "等於", "="] {
        if text.ends_with(suffix) {
            text = text[..text.len() - suffix.len()].trim_end().to_string();
            break;
        }
    }
    let asks = text != before;
    (text.trim().to_string(), asks)
}

/// (代码, confident, 金额)
type Side = (Option<String>, bool, Option<f64>);

fn pair(left: &str, right: &str) -> Option<Request> {
    let right = right.trim();
    let right = right
        .strip_prefix("多少")
        .or_else(|| right.strip_prefix("成"))
        .unwrap_or(right)
        .trim();
    let (to, to_confident) = currency(right)?;
    let side = parse_side(left)?;
    let (Some(from), from_confident, amount) = (side.0, side.1, side.2) else {
        return None;
    };
    if amount.is_none() && (!from_confident || !to_confident) {
        return None;
    }
    Some(Request {
        amount: amount.unwrap_or(1.0),
        amount_given: amount.is_some(),
        from,
        to: Some(to),
    })
}

fn parse_side(text: &str) -> Option<Side> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    // 只有货币
    if let Some((code, confident)) = currency(text) {
        return Some((Some(code), confident, None));
    }
    // 货币在前：「usd 100」「$100」「US$100」「¥100」
    let split_at = text
        .char_indices()
        .find(|(_, c)| c.is_ascii_digit() || *c == '(')
        .map(|(i, _)| i);
    if let Some(i) = split_at {
        if i > 0 {
            let name = text[..i].trim();
            let value_part = text[i..].trim();
            if let Some((code, _)) = currency(name) {
                if let Some(value) = value(value_part) {
                    return Some((Some(code), true, Some(value)));
                }
            }
        }
        // 金额在前
        let end = text
            .char_indices()
            .find(|(_, c)| !"0123456789. +-*/()%^".contains(*c))
            .map(|(i, _)| i)
            .unwrap_or(text.len());
        if end > 0 {
            let amount_text = &text[..end];
            let name = text[end..].trim();
            if !name.is_empty() {
                // 先整体当货币（「1 mop」是澳门元）
                if let Some((code, _)) = currency(name) {
                    if let Some(value) = value(amount_text) {
                        return Some((Some(code), true, Some(value)));
                    }
                }
                // 再拆倍数：k / w / 万 / 千 / m / 亿
                let mut chars = name.chars();
                if let Some(first) = chars.next() {
                    if multiplier(first).is_some() {
                        let rest = &name[first.len_utf8()..];
                        if let Some((code, _)) = currency(rest.trim()) {
                            if let Some(v) = value(&format!("{amount_text}{first}")) {
                                return Some((Some(code), true, Some(v)));
                            }
                        }
                    }
                }
            }
        }
    }
    None
}

fn multiplier(c: char) -> Option<f64> {
    match c {
        'k' | 'K' | '千' => Some(1e3),
        'w' | 'W' | '万' => Some(1e4),
        'm' | 'M' => Some(1e6),
        '亿' => Some(1e8),
        _ => None,
    }
}

fn value(text: &str) -> Option<f64> {
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    if !compact.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    let (body, scale) = match compact.chars().last() {
        Some(c) if multiplier(c).is_some() && !compact.ends_with(|ch: char| ch.is_ascii_digit()) => {
            (&compact[..compact.len() - c.len_utf8()], multiplier(c).unwrap())
        }
        _ => (compact.as_str(), 1.0),
    };
    let v = calc::evaluate(body)?;
    Some(v * scale)
}

/// 把一次请求算成结果（汇率表由调用方给；没有表时返回 None）。
pub fn result(query: &str, rates: Option<&Rates>, lang: Language) -> Option<Result> {
    let req = request(query)?;
    let rates = rates?;
    let home = "CNY";
    let to = match &req.to {
        Some(t) => t.clone(),
        None => {
            if req.from == home {
                "USD".to_string()
            } else {
                home.to_string()
            }
        }
    };
    let converted = rates.convert(req.amount, &req.from, &to)?;
    if !converted.is_finite() {
        return None;
    }
    let value_text = if req.amount_given {
        format_money(converted, &to)
    } else {
        format_rate(converted)
    };
    let display = format!("{value_text} {to}");
    let note = format!(
        "{} · {} 汇率",
        display_name(&to, lang),
        short_date(&rates.date)
    );
    Some(Result {
        display,
        payload: format!("{value_text} {to}"),
        note: Some(note),
        writes_back: true,
    })
}

fn decimals_for(code: &str) -> usize {
    match code {
        "JPY" | "KRW" | "VND" | "IDR" | "CLP" => 0,
        _ => 2,
    }
}

fn format_money(value: f64, code: &str) -> String {
    if value != 0.0 && value.abs() < 1.0 {
        let s = format_sig_local(value, 4);
        return s;
    }
    let decimals = decimals_for(code);
    let s = format!("{value:.decimals$}");
    group_number(&trim_zero_decimal(&s))
}

fn format_rate(value: f64) -> String {
    let s = format!("{value:.4}");
    trim_zero_decimal(&s)
}

/// 千分位分组。
fn group_number(text: &str) -> String {
    let (int_part, frac) = match text.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (text, None),
    };
    let negative = int_part.starts_with('-');
    let digits = int_part.trim_start_matches('-');
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    let grouped = if negative { format!("-{out}") } else { out };
    match frac {
        Some(f) => format!("{grouped}.{f}"),
        None => grouped,
    }
}

fn format_sig_local(value: f64, sig: usize) -> String {
    let abs = value.abs();
    if abs == 0.0 {
        return "0".to_string();
    }
    if abs >= 1e15 || abs < 1e-9 {
        return format!("{:.*e}", sig - 1, value);
    }
    let exp = abs.log10().floor() as i32;
    let decimals = ((sig as i32 - 1 - exp).max(0)) as usize;
    let s = format!("{value:.decimals$}");
    trim_zero_decimal(&s)
}

fn trim_zero_decimal(s: &str) -> String {
    if !s.contains('.') {
        return s.to_string();
    }
    let t = s.trim_end_matches('0').trim_end_matches('.');
    if t.is_empty() {
        "0".to_string()
    } else {
        t.to_string()
    }
}

fn short_date(date: &str) -> String {
    if date.len() >= 10 {
        date[5..10].to_string()
    } else {
        date.to_string()
    }
}

/// 后台刷新汇率缓存：缓存过期或缺失时用 `curl` 取一份（5 秒超时）；失败静默。
pub fn maybe_refresh_async() {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    let needs = match Rates::load() {
        Some(r) => r.is_stale(now),
        None => true,
    };
    if !needs {
        return;
    }
    std::thread::spawn(|| {
        if let Some(table) = fetch_table() {
            let _ = table.save();
        }
    });
}

fn fetch_table() -> Option<Rates> {
    let urls = [
        "https://cdn.jsdelivr.net/npm/@fawazahmed0/currency-api@latest/v1/currencies/usd.json",
        "https://latest.currency-api.pages.dev/v1/currencies/usd.json",
    ];
    for url in urls {
        let output = std::process::Command::new("curl")
            .args(["-sL", "--max-time", "5", url])
            .output()
            .ok()?;
        if !output.status.success() {
            continue;
        }
        let body = String::from_utf8_lossy(&output.stdout);
        if let Some(table) = parse_table(&body) {
            return Some(table);
        }
    }
    None
}

/// 解析 currency-api 的响应：`{"date":"2026-...","usd":{"cny":7.1,...}}`。
pub fn parse_table(body: &str) -> Option<Rates> {
    let json: serde_json::Value = serde_json::from_str(body).ok()?;
    let date = json.get("date")?.as_str()?.to_string();
    let map = json.get("usd")?.as_object()?;
    let mut rates = HashMap::new();
    rates.insert("USD".to_string(), 1.0);
    for (k, v) in map {
        if let Some(v) = v.as_f64() {
            rates.insert(k.to_uppercase(), v);
        }
    }
    let fetched_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    Some(Rates {
        date,
        fetched_at,
        rates,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_rates() -> Rates {
        let mut rates = HashMap::new();
        rates.insert("USD".to_string(), 1.0);
        rates.insert("CNY".to_string(), 7.0);
        rates.insert("JPY".to_string(), 150.0);
        rates.insert("EUR".to_string(), 0.9);
        Rates {
            date: "2026-12-25".to_string(),
            fetched_at: 0.0,
            rates,
        }
    }

    fn conv(q: &str) -> Option<String> {
        result(q, Some(&test_rates()), Language::ZhHans).map(|r| r.display)
    }

    #[test]
    fn parse_common_requests() {
        let r = request("100 usd to cny").unwrap();
        assert_eq!(r.from, "USD");
        assert_eq!(r.to.as_deref(), Some("CNY"));
        assert_eq!(r.amount, 100.0);

        let r = request("100 美元 转 人民币").unwrap();
        assert_eq!(r.from, "USD");
        assert_eq!(r.to.as_deref(), Some("CNY"));

        let r = request("$100 in jpy").unwrap();
        assert_eq!(r.from, "USD");
        assert_eq!(r.to.as_deref(), Some("JPY"));
        assert_eq!(r.amount, 100.0);

        let r = request("美元兑人民币").unwrap();
        assert_eq!(r.from, "USD");
        assert_eq!(r.to.as_deref(), Some("CNY"));
        assert!(!r.amount_given);

        let r = request("100万日元是多少人民币").unwrap();
        assert_eq!(r.from, "JPY");
        assert_eq!(r.amount, 1_000_000.0);

        let r = request("1.5k usd").unwrap();
        assert_eq!(r.from, "USD");
        assert_eq!(r.amount, 1500.0);
        assert_eq!(r.to, None);

        assert!(request("firefox").is_none());
        assert!(request("1+2").is_none());
    }

    #[test]
    fn conversion_results() {
        assert_eq!(conv("100 usd to cny").as_deref(), Some("700 CNY"));
        assert_eq!(conv("700 cny in usd").as_deref(), Some("100 USD"));
        assert_eq!(conv("100 usd to jpy").as_deref(), Some("15,000 JPY"));
        let r = result("100 usd to cny", Some(&test_rates()), Language::ZhHans).unwrap();
        assert_eq!(r.note.as_deref(), Some("人民币 · 12-25 汇率"));
        // 只写一边：换成 CNY（本来就是 CNY 时换 USD）
        assert_eq!(conv("100 usd").as_deref(), Some("700 CNY"));
        assert_eq!(conv("700 cny").as_deref(), Some("100 USD"));
    }

    #[test]
    fn parse_currency_api_table() {
        let body = r#"{"date":"2026-12-24","usd":{"cny":7.1,"eur":0.92}}"#;
        let table = parse_table(body).unwrap();
        assert_eq!(table.date, "2026-12-24");
        assert_eq!(table.rates["CNY"], 7.1);
        assert_eq!(table.rates["USD"], 1.0);
    }

    #[test]
    fn stale_check() {
        let mut r = test_rates();
        r.fetched_at = 1000.0;
        assert!(r.is_stale(1000.0 + 7.0 * 3600.0));
        assert!(!r.is_stale(1000.0 + 3600.0));
    }
}
