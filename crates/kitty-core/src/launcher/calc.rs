//! 启动器计算器（纯函数，配单测），移植自参考仓库 `Calculator.swift`：
//! + - * /、mod、^ / **（幂，右结合）、括号、一元负号、sqrt abs round floor ceil sin cos tan log ln exp、
//! 常量 pi e、0x / 0b / 0o 字面量；% 是百分号（200*15%=30、100+10%=110、50%=0.5）。
//! 顺序：单位换算 → 进制 → 汇率 → 算式。

use super::rates::Rates;
use crate::config::Language;
use std::collections::HashMap;
use std::sync::OnceLock;

/// 计算结果：界面大字、粘贴 / 写回的原值、右侧小字、是否 Tab 写回。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Result {
    pub display: String,
    pub payload: String,
    pub note: Option<String>,
    pub writes_back: bool,
}

/// 总入口：单位换算 → 进制 → 汇率 → 算式。
pub fn result_for(query: &str, rates: Option<&Rates>, lang: Language) -> Option<Result> {
    if let Some(r) = convert(query, lang) {
        return Some(r);
    }
    if let Some(r) = convert_radix(query) {
        return Some(r);
    }
    if let Some(r) = super::rates::result(query, rates, lang) {
        return Some(r);
    }
    if !looks_like_math(query) {
        return None;
    }
    let value = evaluate(query)?;
    let payload = format_number(value, false);
    let display = format_number(value, true);
    Some(Result {
        display,
        payload,
        note: None,
        writes_back: true,
    })
}

/// 中文输入法的全角符号归一：全角 → 半角、× ✕ 换 *、÷ 换 /、去掉数字之间千分位逗号。
pub fn normalize(query: &str) -> String {
    let mut half = String::with_capacity(query.len());
    for ch in query.chars() {
        let c = match ch {
            '\u{3000}' => ' ',
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(ch as u32 - 0xFEE0).unwrap_or(ch),
            _ => ch,
        };
        half.push(c);
    }
    let replaced = half.replace(['×', '✕'], "*").replace('÷', "/");
    // 去掉数字之间的千分位逗号（半角或全角）
    let chars: Vec<char> = replaced.chars().collect();
    let mut out = String::with_capacity(replaced.len());
    for (i, &c) in chars.iter().enumerate() {
        if (c == ',' || c == '，')
            && i > 0
            && chars[i - 1].is_ascii_digit()
            && chars.get(i + 1).map(|n| n.is_ascii_digit()).unwrap_or(false)
        {
            continue;
        }
        out.push(c);
    }
    out
}

/// 看着像算式才进解析器（避免把日期等当算式）。
pub fn looks_like_math(query: &str) -> bool {
    let text = normalize(query.trim());
    let count = text.chars().count();
    if count < 3 {
        return false;
    }
    if !text
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || " +-*/%.()^".contains(c))
    {
        return false;
    }
    let lower = text.to_lowercase();
    let has_number = text.chars().any(|c| c.is_ascii_digit())
        || lower.contains("pi")
        || lower.contains('e');
    if !has_number {
        return false;
    }
    let has_operator = text.chars().any(|c| "+-*/%^".contains(c));
    let has_call = has_function_call(&lower);
    let has_mod = lower.contains("mod");
    let radix_literal = is_radix_literal(&lower);
    if !(has_operator || has_call || has_mod || radix_literal) {
        return false;
    }
    // 「2024-01-01」这类日期不当算式
    if is_date_like(&text) {
        return false;
    }
    true
}

fn has_function_call(lower: &str) -> bool {
    let bytes: Vec<char> = lower.chars().collect();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_alphabetic() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                i += 1;
            }
            let mut j = i;
            while j < bytes.len() && bytes[j].is_whitespace() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == '(' && j > start {
                return true;
            }
        } else {
            i += 1;
        }
    }
    false
}

fn is_date_like(text: &str) -> bool {
    let parts: Vec<&str> = text.split('-').collect();
    if parts.len() != 3 {
        return false;
    }
    let digits = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
    digits(parts[0])
        && digits(parts[1])
        && digits(parts[2])
        && (2..=4).contains(&parts[0].len())
        && parts[1].len() <= 2
        && parts[2].len() <= 4
}

fn is_radix_literal(lower: &str) -> bool {
    let chars: Vec<char> = lower.chars().collect();
    for i in 0..chars.len() {
        if chars[i] == '0'
            && i + 1 < chars.len()
            && matches!(chars[i + 1], 'x' | 'b' | 'o')
            && (i == 0 || !chars[i - 1].is_ascii_alphanumeric())
        {
            return true;
        }
    }
    false
}

/// 解析算式；解析失败或结果非有限数时返回 None。
pub fn evaluate(input: &str) -> Option<f64> {
    let normalized = normalize(input).to_lowercase();
    let replaced = normalized.replace("**", "^").replace("mod", "|");
    let chars: Vec<char> = replaced.chars().filter(|c| !c.is_whitespace()).collect();
    let mut parser = Parser { chars, index: 0 };
    let value = parser.expression()?;
    if !parser.is_at_end() || !value.is_finite() {
        return None;
    }
    Some(value)
}

struct Parser {
    chars: Vec<char>,
    index: usize,
}

impl Parser {
    fn is_at_end(&self) -> bool {
        self.index >= self.chars.len()
    }

    fn current(&self) -> Option<char> {
        self.chars.get(self.index).copied()
    }

    fn eat(&mut self, ch: char) -> bool {
        if self.current() == Some(ch) {
            self.index += 1;
            true
        } else {
            false
        }
    }

    fn expression(&mut self) -> Option<f64> {
        let mut value = self.term()?.0;
        while let Some(op) = self.current() {
            if op != '+' && op != '-' {
                break;
            }
            self.index += 1;
            let (rhs, is_percent) = self.term()?;
            let amount = if is_percent { value * rhs } else { rhs };
            value = if op == '+' { value + amount } else { value - amount };
        }
        Some(value)
    }

    fn term(&mut self) -> Option<(f64, bool)> {
        let (mut value, mut is_percent) = self.factor()?;
        while let Some(op) = self.current() {
            if !"*/|".contains(op) {
                break;
            }
            self.index += 1;
            let rhs = self.factor()?.0;
            is_percent = false;
            match op {
                '*' => value *= rhs,
                '/' => value /= rhs,
                _ => value = value % rhs,
            }
        }
        Some((value, is_percent))
    }

    fn factor(&mut self) -> Option<(f64, bool)> {
        let value = self.unary()?;
        if self.current() == Some('%') {
            let next = self.index + 1;
            let is_percent_follow =
                next >= self.chars.len() || "+-*/^|)".contains(self.chars[next]);
            if is_percent_follow {
                self.index = next;
                return Some((value / 100.0, true));
            }
        }
        Some((value, false))
    }

    fn unary(&mut self) -> Option<f64> {
        if self.eat('-') {
            return self.unary().map(|v| -v);
        }
        if self.eat('+') {
            return self.unary();
        }
        self.power()
    }

    fn power(&mut self) -> Option<f64> {
        let base = self.primary()?;
        if !self.eat('^') {
            return Some(base);
        }
        self.unary().map(|exp| base.powf(exp))
    }

    fn primary(&mut self) -> Option<f64> {
        if self.eat('(') {
            let value = self.expression()?;
            return if self.eat(')') { Some(value) } else { None };
        }
        if self.current().map(|c| c.is_ascii_alphabetic()).unwrap_or(false) {
            return self.named();
        }
        self.number()
    }

    fn named(&mut self) -> Option<f64> {
        let mut name = String::new();
        while let Some(c) = self.current() {
            if c.is_ascii_alphabetic() {
                name.push(c);
                self.index += 1;
            } else {
                break;
            }
        }
        match name.as_str() {
            "pi" => return Some(std::f64::consts::PI),
            "e" => return Some(std::f64::consts::E),
            _ => {}
        }
        let function: fn(f64) -> f64 = match name.as_str() {
            "sqrt" => f64::sqrt,
            "abs" => f64::abs,
            "round" => f64::round,
            "floor" => f64::floor,
            "ceil" => f64::ceil,
            "sin" => f64::sin,
            "cos" => f64::cos,
            "tan" => f64::tan,
            "log" => f64::log10,
            "ln" => f64::ln,
            "exp" => f64::exp,
            _ => return None,
        };
        if !self.eat('(') {
            return None;
        }
        let arg = self.expression()?;
        if !self.eat(')') {
            return None;
        }
        Some(function(arg))
    }

    fn number(&mut self) -> Option<f64> {
        if self.current() == Some('0')
            && self.index + 1 < self.chars.len()
            && matches!(self.chars[self.index + 1], 'x' | 'b' | 'o')
        {
            let radix = match self.chars[self.index + 1] {
                'x' => 16,
                'b' => 2,
                _ => 8,
            };
            self.index += 2;
            let mut digits = String::new();
            while let Some(c) = self.current() {
                if c.is_digit(radix) {
                    digits.push(c);
                    self.index += 1;
                } else {
                    break;
                }
            }
            if digits.is_empty() {
                return None;
            }
            return u128::from_str_radix(&digits, radix)
                .ok()
                .map(|v| v as f64);
        }
        let mut text = String::new();
        while let Some(c) = self.current() {
            if c.is_ascii_digit() || c == '.' {
                text.push(c);
                self.index += 1;
            } else {
                break;
            }
        }
        // 科学计数：e 后面紧跟数字（或正负号加数字）才算指数
        if !text.is_empty() && self.current() == Some('e') {
            let mut end = self.index + 1;
            if end < self.chars.len() && matches!(self.chars[end], '+' | '-') {
                end += 1;
            }
            if end < self.chars.len() && self.chars[end].is_ascii_digit() {
                for c in &self.chars[self.index..end] {
                    text.push(*c);
                }
                self.index = end;
                while let Some(c) = self.current() {
                    if c.is_ascii_digit() {
                        text.push(c);
                        self.index += 1;
                    } else {
                        break;
                    }
                }
            }
        }
        text.parse::<f64>().ok()
    }
}

/// 数字格式化：能精确表示的整数（≤ 2^53）原样；太大太小用科学计数；其余最多 12 位有效数字、去末尾 0。
pub fn format_number(value: f64, grouped: bool) -> String {
    if value == value.round() && value.abs() <= 9_007_199_254_740_992.0 {
        let n = value as i64;
        return group_int(&n.to_string(), grouped);
    }
    let abs = value.abs();
    if abs >= 1e15 || abs < 1e-9 {
        return format!("{:.*e}", 11, value);
    }
    let s = format_sig(value, 12);
    group_decimal(&s, grouped)
}

fn format_sig(value: f64, sig: usize) -> String {
    if value == 0.0 {
        return "0".to_string();
    }
    let abs = value.abs();
    let exp = abs.log10().floor() as i32;
    let decimals = ((sig as i32 - 1 - exp).max(0)) as usize;
    let rounded = format!("{:.*}", decimals, value);
    trim_decimal(&rounded)
}

fn trim_decimal(s: &str) -> String {
    if !s.contains('.') {
        return s.to_string();
    }
    let trimmed = s.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() || trimmed == "-" {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

fn group_int(text: &str, grouped: bool) -> String {
    if !grouped {
        return text.to_string();
    }
    let negative = text.starts_with('-');
    let digits = text.trim_start_matches('-');
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if negative {
        format!("-{out}")
    } else {
        out
    }
}

fn group_decimal(text: &str, grouped: bool) -> String {
    if !grouped {
        return text.to_string();
    }
    match text.split_once('.') {
        Some((int_part, frac)) => format!("{}.{}", group_int(int_part, true), frac),
        None => group_int(text, true),
    }
}

// MARK: 进制

fn convert_radix(query: &str) -> Option<Result> {
    let folded = query.to_lowercase().replace('　', " ");
    if !["hex", "bin", "oct", "dec", "进制"]
        .iter()
        .any(|k| folded.contains(k))
    {
        return None;
    }
    let text = normalize(query);
    let text = text.trim();
    let radix_words = [
        ("hex", 16),
        ("十六进制", 16),
        ("bin", 2),
        ("二进制", 2),
        ("oct", 8),
        ("八进制", 8),
        ("dec", 10),
        ("十进制", 10),
    ];
    let connectors = [" in ", " to ", " as ", "转换成", "转成", "转", "="];
    for conn in connectors {
        if let Some(pos) = text.to_lowercase().find(&conn.to_lowercase()) {
            let left = text[..pos].trim();
            let right = text[pos + conn.len()..].trim().to_lowercase();
            let Some((_, base)) = radix_words
                .iter()
                .find(|(w, _)| *w == right.as_str())
            else {
                continue;
            };
            let value = evaluate(left)?;
            if value != value.round() || value.abs() > 9_007_199_254_740_992.0 {
                return None;
            }
            let n = value as i64;
            if *base == 10 {
                let display = format_number(value, true);
                let payload = format_number(value, false);
                return Some(Result {
                    display,
                    payload,
                    note: None,
                    writes_back: true,
                });
            }
            let converted = radix_string(n, *base);
            return Some(Result {
                display: converted.clone(),
                payload: converted,
                note: None,
                writes_back: true,
            });
        }
    }
    None
}

/// 0xFF / 0b1010 / 0o17（负数带 -）。
pub fn radix_string(value: i64, base: u32) -> String {
    let prefix = match base {
        16 => "0x",
        2 => "0b",
        8 => "0o",
        _ => "",
    };
    let digits = match base {
        16 => format!("{:X}", value.unsigned_abs()),
        2 => format!("{:b}", value.unsigned_abs()),
        8 => format!("{:o}", value.unsigned_abs()),
        _ => format!("{}", value.unsigned_abs()),
    };
    format!("{}{}{}", if value < 0 { "-" } else { "" }, prefix, digits)
}

// MARK: 单位换算

#[derive(Debug, Clone, Copy)]
enum UnitKind {
    Linear(f64),
    Temperature(u8), // 0=C, 1=F, 2=K
}

#[derive(Debug, Clone, Copy)]
struct Unit {
    family: &'static str,
    symbol: &'static str,
    kind: UnitKind,
}

fn units() -> &'static HashMap<&'static str, Unit> {
    static UNITS: OnceLock<HashMap<&'static str, Unit>> = OnceLock::new();
    UNITS.get_or_init(|| {
        let mut map: HashMap<&'static str, Unit> = HashMap::new();
        let mut add = |family: &'static str,
                       symbol: &'static str,
                       kind: UnitKind,
                       names: &[&'static str]| {
            for name in names {
                map.insert(name, Unit { family, symbol, kind });
            }
        };
        // length (base: m)
        add("length", "m", UnitKind::Linear(1.0), &["m", "米", "meter", "meters", "metre", "metres"]);
        add("length", "km", UnitKind::Linear(1000.0), &["km", "公里", "千米", "kilometer", "kilometers"]);
        add("length", "cm", UnitKind::Linear(0.01), &["cm", "厘米", "公分", "centimeter", "centimeters"]);
        add("length", "mm", UnitKind::Linear(0.001), &["mm", "毫米", "millimeter", "millimeters"]);
        add("length", "µm", UnitKind::Linear(1e-6), &["µm", "μm", "um", "微米"]);
        add("length", "nm", UnitKind::Linear(1e-9), &["nm", "纳米"]);
        add("length", "mi", UnitKind::Linear(1609.344), &["mi", "mile", "miles", "英里"]);
        add("length", "ft", UnitKind::Linear(0.3048), &["ft", "foot", "feet", "英尺", "'"]);
        add("length", "in", UnitKind::Linear(0.0254), &["in", "inch", "inches", "英寸", "\""]);
        add("length", "yd", UnitKind::Linear(0.9144), &["yd", "yard", "yards", "码"]);
        add("length", "nmi", UnitKind::Linear(1852.0), &["nmi", "海里"]);
        add("length", "里", UnitKind::Linear(500.0), &["里", "华里", "li"]);
        add("length", "尺", UnitKind::Linear(1.0 / 3.0), &["尺", "市尺", "chi"]);
        add("length", "寸", UnitKind::Linear(1.0 / 30.0), &["寸", "市寸", "cun"]);

        // mass (base: kg)
        add("mass", "g", UnitKind::Linear(0.001), &["g", "克", "gram", "grams"]);
        add("mass", "kg", UnitKind::Linear(1.0), &["kg", "公斤", "千克", "kilogram", "kilograms", "kilo", "kilos"]);
        add("mass", "mg", UnitKind::Linear(1e-6), &["mg", "毫克"]);
        add("mass", "t", UnitKind::Linear(1000.0), &["t", "吨", "ton", "tons", "tonne", "tonnes"]);
        add("mass", "lb", UnitKind::Linear(0.45359237), &["lb", "lbs", "pound", "pounds", "磅"]);
        add("mass", "oz", UnitKind::Linear(0.028349523125), &["oz", "ounce", "ounces", "盎司"]);
        add("mass", "斤", UnitKind::Linear(0.5), &["斤", "市斤", "jin"]);
        add("mass", "两", UnitKind::Linear(0.05), &["两", "liang"]);

        // temperature
        add("temperature", "°C", UnitKind::Temperature(0), &["c", "°c", "℃", "celsius", "摄氏度", "摄氏", "度"]);
        add("temperature", "°F", UnitKind::Temperature(1), &["f", "°f", "℉", "fahrenheit", "华氏度", "华氏"]);
        add("temperature", "K", UnitKind::Temperature(2), &["k", "kelvin", "开尔文", "开"]);

        // data (base: byte)
        add("data", "B", UnitKind::Linear(1.0), &["b", "byte", "bytes", "字节"]);
        add("data", "bit", UnitKind::Linear(0.125), &["bit", "bits", "比特", "位"]);
        add("data", "KB", UnitKind::Linear(1e3), &["kb", "千字节"]);
        add("data", "MB", UnitKind::Linear(1e6), &["mb", "兆字节", "兆"]);
        add("data", "GB", UnitKind::Linear(1e9), &["gb", "吉字节", "g字节"]);
        add("data", "TB", UnitKind::Linear(1e12), &["tb"]);
        add("data", "PB", UnitKind::Linear(1e15), &["pb"]);
        add("data", "KiB", UnitKind::Linear(1024.0), &["kib"]);
        add("data", "MiB", UnitKind::Linear(1024.0 * 1024.0), &["mib"]);
        add("data", "GiB", UnitKind::Linear(1024.0 * 1024.0 * 1024.0), &["gib"]);
        add("data", "TiB", UnitKind::Linear(1024.0_f64.powi(4)), &["tib"]);
        add("data", "kbit", UnitKind::Linear(125.0), &["kbit", "kbps"]);
        add("data", "Mbit", UnitKind::Linear(125_000.0), &["mbit", "mbps"]);
        add("data", "Gbit", UnitKind::Linear(125_000_000.0), &["gbit", "gbps"]);

        // duration (base: s)
        add("duration", "s", UnitKind::Linear(1.0), &["s", "sec", "secs", "second", "seconds", "秒", "秒钟"]);
        add("duration", "ms", UnitKind::Linear(0.001), &["ms", "毫秒", "millisecond", "milliseconds"]);
        add("duration", "min", UnitKind::Linear(60.0), &["min", "mins", "minute", "minutes", "分钟", "分"]);
        add("duration", "h", UnitKind::Linear(3600.0), &["h", "hr", "hrs", "hour", "hours", "小时", "钟头"]);
        add("duration", "天", UnitKind::Linear(86_400.0), &["d", "day", "days", "天", "日"]);
        add("duration", "周", UnitKind::Linear(604_800.0), &["w", "wk", "week", "weeks", "周", "星期"]);

        // area (base: m²)
        add("area", "m²", UnitKind::Linear(1.0), &["m2", "m²", "sqm", "平方米", "平米"]);
        add("area", "km²", UnitKind::Linear(1e6), &["km2", "km²", "平方公里", "平方千米"]);
        add("area", "cm²", UnitKind::Linear(1e-4), &["cm2", "cm²", "平方厘米"]);
        add("area", "ft²", UnitKind::Linear(0.09290304), &["ft2", "ft²", "sqft", "平方英尺"]);
        add("area", "in²", UnitKind::Linear(0.00064516), &["in2", "in²", "平方英寸"]);
        add("area", "mi²", UnitKind::Linear(2_589_988.110336), &["mi2", "mi²", "平方英里"]);
        add("area", "ha", UnitKind::Linear(10_000.0), &["ha", "hectare", "hectares", "公顷"]);
        add("area", "ac", UnitKind::Linear(4046.8564224), &["ac", "acre", "acres", "英亩"]);
        add("area", "亩", UnitKind::Linear(2000.0 / 3.0), &["亩", "mu"]);

        // volume (base: liter)
        add("volume", "L", UnitKind::Linear(1.0), &["l", "liter", "liters", "litre", "litres", "升", "公升"]);
        add("volume", "mL", UnitKind::Linear(0.001), &["ml", "milliliter", "milliliters", "毫升"]);
        add("volume", "m³", UnitKind::Linear(1000.0), &["m3", "m³", "立方米", "方"]);
        add("volume", "cm³", UnitKind::Linear(0.001), &["cm3", "cm³", "cc", "立方厘米"]);
        add("volume", "gal", UnitKind::Linear(3.785411784), &["gal", "gallon", "gallons", "加仑"]);
        add("volume", "qt", UnitKind::Linear(0.946352946), &["qt", "quart", "quarts"]);
        add("volume", "pt", UnitKind::Linear(0.473176473), &["pt", "pint", "pints", "品脱"]);
        add("volume", "cup", UnitKind::Linear(0.2365882365), &["cup", "cups", "杯"]);
        add("volume", "fl oz", UnitKind::Linear(0.0295735295625), &["fl oz", "floz", "液盎司"]);
        add("volume", "tbsp", UnitKind::Linear(0.01478676478125), &["tbsp", "汤匙"]);
        add("volume", "tsp", UnitKind::Linear(0.00492892159375), &["tsp", "茶匙"]);

        // speed (base: m/s)
        add("speed", "m/s", UnitKind::Linear(1.0), &["m/s", "mps", "米每秒", "米/秒"]);
        add("speed", "km/h", UnitKind::Linear(1.0 / 3.6), &["km/h", "kmh", "kph", "公里每小时", "公里/小时", "千米每小时"]);
        add("speed", "mph", UnitKind::Linear(0.44704), &["mph", "英里每小时"]);
        add("speed", "kn", UnitKind::Linear(1852.0 / 3600.0), &["kn", "knot", "knots", "节"]);

        map
    })
}

fn unit(name: &str) -> Option<Unit> {
    units().get(name.trim().to_lowercase().as_str()).copied()
}

/// 只有中文名的单位在英文界面里的写法。
fn english_symbol(symbol: &str) -> &str {
    match symbol {
        "里" => "li",
        "尺" => "chi",
        "寸" => "cun",
        "斤" => "jin",
        "两" => "liang",
        "天" => "d",
        "周" => "wk",
        "亩" => "mu",
        other => other,
    }
}

fn convert(query: &str, lang: Language) -> Option<Result> {
    if !query.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    let text = normalize(query);
    let text = text.trim();
    // 左边必须有开头的数字
    let value_end = scan_number_prefix(text);
    if value_end == 0 {
        return None;
    }
    let value: f64 = text[..value_end].parse().ok()?;
    let rest = text[value_end..].trim_start();
    let connectors = [
        "转换成", "转成", "换成", " to ", " in ", " as ", "转", "=", "->", "→",
    ];
    for conn in connectors {
        let lower_rest = rest.to_lowercase();
        let Some(pos) = lower_rest.find(&conn.to_lowercase()) else {
            continue;
        };
        let from_name = rest[..pos].trim();
        let to_name = rest[pos + conn.len()..].trim();
        if from_name.is_empty() || to_name.is_empty() {
            continue;
        }
        let (Some(from), Some(to)) = (unit(from_name), unit(to_name)) else {
            continue;
        };
        if from.family != to.family {
            continue;
        }
        let converted = convert_unit(value, from, to);
        if !converted.is_finite() {
            continue;
        }
        let symbol = match lang {
            Language::En => english_symbol(to.symbol),
            Language::ZhHans => to.symbol,
        };
        let plain = quantity(converted, false);
        let display = format!("{} {}", quantity(converted, true), symbol);
        return Some(Result {
            display,
            payload: format!("{plain} {symbol}"),
            note: None,
            writes_back: true,
        });
    }
    None
}

fn scan_number_prefix(text: &str) -> usize {
    let bytes = text.as_bytes();
    let mut i = 0;
    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
        i += 1;
    }
    let mut digits = false;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
        digits = true;
    }
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
            digits = true;
        }
    }
    if !digits {
        return 0;
    }
    // 指数部分
    if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
        let mut j = i + 1;
        if j < bytes.len() && (bytes[j] == b'+' || bytes[j] == b'-') {
            j += 1;
        }
        if j < bytes.len() && bytes[j].is_ascii_digit() {
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            i = j;
        }
    }
    i
}

fn convert_unit(value: f64, from: Unit, to: Unit) -> f64 {
    match (from.kind, to.kind) {
        (UnitKind::Linear(f), UnitKind::Linear(t)) => value * f / t,
        (UnitKind::Temperature(f), UnitKind::Temperature(t)) => {
            let celsius = match f {
                0 => value,
                1 => (value - 32.0) * 5.0 / 9.0,
                _ => value - 273.15,
            };
            match t {
                0 => celsius,
                1 => celsius * 9.0 / 5.0 + 32.0,
                _ => celsius + 273.15,
            }
        }
        // 同 family 保证不会有混合，兜底返回原值
        _ => value,
    }
}

/// 换算结果的数：≥1 的最多 4 位小数；小于 1 的 6 位有效数字。
fn quantity(value: f64, grouped: bool) -> String {
    let abs = value.abs();
    if abs >= 1e15 || (value != 0.0 && abs < 1e-9) {
        return format!("{:.*e}", 5, value);
    }
    let s = if abs >= 1.0 {
        trim_decimal(&format!("{value:.4}"))
    } else {
        format_sig(value, 6)
    };
    group_decimal(&s, grouped)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn calc(q: &str) -> Option<String> {
        result_for(q, None, Language::ZhHans).map(|r| r.display)
    }

    #[test]
    fn basic_arithmetic() {
        assert_eq!(calc("1+2").as_deref(), Some("3"));
        assert_eq!(calc("2*(3+4)").as_deref(), Some("14"));
        assert_eq!(calc("2^10").as_deref(), Some("1,024"));
        assert_eq!(calc("7 mod 3").as_deref(), Some("1"));
        assert_eq!(calc("-3 + 5").as_deref(), Some("2"));
        assert_eq!(calc("sqrt(16)").as_deref(), Some("4"));
    }

    #[test]
    fn percentages() {
        assert_eq!(calc("200*15%").as_deref(), Some("30"));
        assert_eq!(calc("100+10%").as_deref(), Some("110"));
        assert_eq!(calc("50%").as_deref(), Some("0.5"));
    }

    #[test]
    fn fullwidth_and_thousands() {
        assert_eq!(calc("１＋２").as_deref(), Some("3"));
        assert_eq!(calc("1,299 + 1").as_deref(), Some("1,300"));
        assert_eq!(calc("6 × 7").as_deref(), Some("42"));
        assert_eq!(calc("8 ÷ 2").as_deref(), Some("4"));
    }

    #[test]
    fn radix_literals_and_conversion() {
        assert_eq!(calc("0xff").as_deref(), Some("255"));
        assert_eq!(calc("0b1010").as_deref(), Some("10"));
        assert_eq!(calc("255 in hex").as_deref(), Some("0xFF"));
        assert_eq!(calc("255 转 二进制").as_deref(), Some("0b11111111"));
        assert_eq!(calc("0xff in dec").as_deref(), Some("255"));
        assert_eq!(calc("10 in oct").as_deref(), Some("0o12"));
    }

    #[test]
    fn units_conversion() {
        let km = result_for("10 km to mi", None, Language::ZhHans).unwrap();
        assert_eq!(km.display, "6.2137 mi");
        assert_eq!(km.payload, "6.2137 mi");
        let c = result_for("30 摄氏度 转 华氏度", None, Language::ZhHans).unwrap();
        assert_eq!(c.display, "86 °F");
        let gb = result_for("1.5GB in MB", None, Language::ZhHans).unwrap();
        assert_eq!(gb.display, "1,500 MB");
        let en = result_for("10 km to mi", None, Language::En).unwrap();
        assert_eq!(en.display, "6.2137 mi");
    }

    #[test]
    fn not_math() {
        assert!(calc("2024-01-01").is_none());
        assert!(calc("firefox").is_none());
        assert!(calc("1 +").is_none());
    }

    #[test]
    fn formats_integer_and_decimal() {
        assert_eq!(format_number(1299.0, true), "1,299");
        assert_eq!(format_number(1299.0, false), "1299");
        assert_eq!(format_number(0.5, false), "0.5");
    }
}
