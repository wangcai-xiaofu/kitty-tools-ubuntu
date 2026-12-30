//! 剪贴板隐私过滤：来源应用排除 + 明显密钥/卡号识别。
//! 规则照 macOS 参考 `ClipboardFilter.swift`，全部是纯函数，便于单测。

/// 采集时的来源窗口信息（尽力而为，Wayland 下可能为空）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Source {
    pub app_id: String,
    pub title: String,
}

impl Source {
    pub fn new(app_id: impl Into<String>, title: impl Into<String>) -> Self {
        Source {
            app_id: app_id.into(),
            title: title.into(),
        }
    }
}

/// 默认排除的密码管理器（Linux 上按 app_id / 标题启发式匹配）。
pub fn default_excluded() -> &'static [&'static str] {
    &[
        "org.keepassxc.KeePassXC",
        "com.bitwarden.desktop",
        "com.1password.1password",
        "com.onepassword.OnePassword",
        "org.gnome.seahorse.Application",
        "org.gnome.World.Passwords",
        "com.enpass.Enpass",
        "com.lastpass.LastPass",
        "com.dashlane.Dashlane",
        "me.proton.Pass",
        "net.antelle.keeweb",
    ]
}

/// 标题里出现这些词也按密码管理器跳过（窗口标题启发式）。
const TITLE_KEYWORDS: &[&str] = &[
    "keepass",
    "bitwarden",
    "1password",
    "onepassword",
    "seahorse",
    "密码和密钥",
    "passwords",
    "lastpass",
    "dashlane",
    "proton pass",
    "enpass",
    "keeweb",
];

/// 合并内置密码管理器列表与配置里的额外排除项。
pub fn excluded_list(extra: &[String]) -> Vec<String> {
    let mut out: Vec<String> = default_excluded()
        .iter()
        .map(|s| s.to_string())
        .collect();
    out.extend(extra.iter().cloned());
    out
}

/// 来源是否应跳过。`excluded` 里的条目按 app_id 精确（忽略大小写）匹配；
/// 默认密码管理器列表额外对窗口标题做关键字启发式匹配。
pub fn is_excluded(source: &Source, excluded: &[&str]) -> bool {
    let app_id = source.app_id.trim();
    let title = source.title.to_lowercase();
    for entry in excluded {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        if app_id.eq_ignore_ascii_case(entry) {
            return true;
        }
        let is_default = default_excluded()
            .iter()
            .any(|d| d.eq_ignore_ascii_case(entry));
        if is_default {
            let lower = entry.to_lowercase();
            if app_id.to_lowercase().contains(&lower) || title.contains(&lower) {
                return true;
            }
        }
    }
    for kw in TITLE_KEYWORDS {
        if title.contains(kw) {
            return true;
        }
    }
    let lower = app_id.to_lowercase();
    for kw in TITLE_KEYWORDS {
        if lower.contains(kw) {
            return true;
        }
    }
    false
}

/// 文本是否看起来是敏感内容（密钥、卡号、私钥等）。
pub fn looks_sensitive(text: &str) -> bool {
    if text.len() < 8 {
        return false;
    }
    // 上限 5 MB：超长内容不做扫描（也避免大段文本卡住采集线程）
    if text.len() > 5 * 1024 * 1024 {
        return false;
    }
    let bytes = text.as_bytes();
    if looks_like_card_number(text) {
        return true;
    }
    let text_lower = text.to_lowercase();
    // OpenAI / Anthropic 等 sk- 前缀：大小写不敏感，词边界，后面 ≥20 且含数字
    if scan_sk(&text_lower) {
        return true;
    }
    if scan_bearer(&text_lower) {
        return true;
    }
    if has_private_key_block(bytes) {
        return true;
    }
    if scan_fixed_prefixes(bytes) {
        return true;
    }
    if scan_jwt(bytes) {
        return true;
    }
    false
}

fn is_word_boundary(bytes: &[u8], idx: usize) -> bool {
    if idx == 0 {
        return true;
    }
    let prev = bytes[idx - 1];
    !(prev.is_ascii_alphanumeric() || prev == b'_')
}

fn is_token_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'-' || c == b'_'
}

fn scan_sk(lower: &str) -> bool {
    let bytes = lower.as_bytes();
    let mut i = 0;
    while i + 3 <= bytes.len() {
        if &bytes[i..i + 3] == b"sk-" && is_word_boundary(bytes, i) {
            let start = i + 3;
            let mut end = start;
            while end < bytes.len() && is_token_char(bytes[end]) {
                end += 1;
            }
            let token = &bytes[start..end];
            if token.len() >= 20
                && token.iter().any(|c| c.is_ascii_digit())
                && token.iter().any(|c| c.is_ascii_alphabetic())
            {
                return true;
            }
            i = end.max(i + 1);
            continue;
        }
        i += 1;
    }
    false
}

fn scan_bearer(lower: &str) -> bool {
    let bytes = lower.as_bytes();
    let needle = b"bearer ";
    let mut i = 0;
    while i + needle.len() <= bytes.len() {
        if &bytes[i..i + needle.len()] == needle && is_word_boundary(bytes, i) {
            let start = i + needle.len();
            let mut end = start;
            while end < bytes.len() && is_token_char(bytes[end]) {
                end += 1;
            }
            let token = &bytes[start..end];
            if token.len() >= 24
                && token.iter().any(|c| c.is_ascii_digit())
                && token.iter().any(|c| c.is_ascii_alphabetic())
            {
                return true;
            }
            i = end.max(i + 1);
            continue;
        }
        i += 1;
    }
    false
}

fn looks_like_card_number(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }
    if !trimmed
        .bytes()
        .all(|c| c.is_ascii_digit() || c == b' ' || c == b'-')
    {
        return false;
    }
    let digits: Vec<u32> = trimmed
        .bytes()
        .filter(|c| c.is_ascii_digit())
        .map(|c| (c - b'0') as u32)
        .collect();
    if digits.len() < 13 || digits.len() > 19 {
        return false;
    }
    // Luhn
    let mut sum = 0u32;
    let mut double = false;
    for d in digits.iter().rev() {
        let mut v = *d;
        if double {
            v *= 2;
            if v > 9 {
                v -= 9;
            }
        }
        sum += v;
        double = !double;
    }
    sum % 10 == 0
}

fn has_private_key_block(bytes: &[u8]) -> bool {
    let needle = b"-----BEGIN ";
    let suffix = b"PRIVATE KEY-----";
    let mut i = 0;
    while i + needle.len() <= bytes.len() {
        if &bytes[i..i + needle.len()] == needle && is_word_boundary(bytes, i) {
            // 在后续 60 字节内找 "PRIVATE KEY-----"
            let end = (i + 64).min(bytes.len());
            let window = &bytes[i..end];
            if window
                .windows(suffix.len())
                .any(|w| w == suffix)
            {
                return true;
            }
        }
        i += 1;
    }
    false
}

struct PrefixRule {
    prefix: &'static [u8],
    min_len: usize,
    max_len: usize,
    /// 只允许字母数字（允许 `-`/`_` 的另行标记）
    allow_dash: bool,
}

const PREFIX_RULES: &[PrefixRule] = &[
    PrefixRule { prefix: b"ghp_", min_len: 36, max_len: 255, allow_dash: false },
    PrefixRule { prefix: b"gho_", min_len: 36, max_len: 255, allow_dash: false },
    PrefixRule { prefix: b"ghu_", min_len: 36, max_len: 255, allow_dash: false },
    PrefixRule { prefix: b"ghs_", min_len: 36, max_len: 255, allow_dash: false },
    PrefixRule { prefix: b"ghr_", min_len: 36, max_len: 255, allow_dash: false },
    PrefixRule { prefix: b"github_pat_", min_len: 60, max_len: 255, allow_dash: true },
    PrefixRule { prefix: b"AKIA", min_len: 16, max_len: 16, allow_dash: false },
    PrefixRule { prefix: b"xoxb-", min_len: 10, max_len: 255, allow_dash: true },
    PrefixRule { prefix: b"xoxp-", min_len: 10, max_len: 255, allow_dash: true },
    PrefixRule { prefix: b"xoxa-", min_len: 10, max_len: 255, allow_dash: true },
    PrefixRule { prefix: b"xoxr-", min_len: 10, max_len: 255, allow_dash: true },
    PrefixRule { prefix: b"xoxs-", min_len: 10, max_len: 255, allow_dash: true },
    PrefixRule { prefix: b"AIza", min_len: 35, max_len: 35, allow_dash: true },
    PrefixRule { prefix: b"sk_live_", min_len: 24, max_len: 255, allow_dash: false },
    PrefixRule { prefix: b"sk_test_", min_len: 24, max_len: 255, allow_dash: false },
    PrefixRule { prefix: b"rk_live_", min_len: 24, max_len: 255, allow_dash: false },
    PrefixRule { prefix: b"rk_test_", min_len: 24, max_len: 255, allow_dash: false },
    PrefixRule { prefix: b"glpat-", min_len: 20, max_len: 255, allow_dash: true },
    PrefixRule { prefix: b"npm_", min_len: 36, max_len: 255, allow_dash: false },
    PrefixRule { prefix: b"hf_", min_len: 34, max_len: 255, allow_dash: false },
];

fn scan_fixed_prefixes(bytes: &[u8]) -> bool {
    for rule in PREFIX_RULES {
        let plen = rule.prefix.len();
        let mut i = 0;
        while i + plen <= bytes.len() {
            if &bytes[i..i + plen] == rule.prefix && is_word_boundary(bytes, i) {
                let start = i + plen;
                let mut end = start;
                while end < bytes.len() {
                    let c = bytes[end];
                    let ok = if rule.allow_dash {
                        c.is_ascii_alphanumeric() || c == b'-' || c == b'_'
                    } else {
                        c.is_ascii_alphanumeric()
                    };
                    if ok {
                        end += 1;
                    } else {
                        break;
                    }
                }
                let len = end - start;
                if len >= rule.min_len && len <= rule.max_len {
                    return true;
                }
                i = end.max(i + 1);
                continue;
            }
            i += 1;
        }
    }
    false
}

fn scan_jwt(bytes: &[u8]) -> bool {
    let prefix = b"eyJ";
    let mut i = 0;
    while i + prefix.len() <= bytes.len() {
        if &bytes[i..i + prefix.len()] == prefix && is_word_boundary(bytes, i) {
            let mut pos = i + prefix.len();
            // header 剩余
            let h_start = pos;
            while pos < bytes.len() && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'-' || bytes[pos] == b'_') {
                pos += 1;
            }
            if pos - h_start < 6 || pos >= bytes.len() || bytes[pos] != b'.' {
                i += 1;
                continue;
            }
            pos += 1;
            let p_start = pos;
            while pos < bytes.len() && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'-' || bytes[pos] == b'_') {
                pos += 1;
            }
            if pos - p_start < 6 || pos >= bytes.len() || bytes[pos] != b'.' {
                i += 1;
                continue;
            }
            pos += 1;
            let s_start = pos;
            while pos < bytes.len() && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'-' || bytes[pos] == b'_') {
                pos += 1;
            }
            if pos - s_start >= 6 {
                return true;
            }
        }
        i += 1;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn excluded(app: &str, title: &str) -> bool {
        is_excluded(&Source::new(app, title), default_excluded())
    }

    #[test]
    fn card_numbers() {
        assert!(looks_sensitive("4111 1111 1111 1111"));
        assert!(looks_sensitive("4111-1111-1111-1111"));
        assert!(!looks_sensitive("1234567890123456"));
        assert!(!looks_sensitive("order 4111111111111111"));
        assert!(!looks_sensitive(&"4111 1111 1111 1111 ".repeat(10)));
    }

    #[test]
    fn api_keys() {
        assert!(looks_sensitive("SK-ABCDEFGHIJ0123456789xyz"));
        assert!(looks_sensitive("sk-proj-Ab3dEf6hIj9kLmN0pQrStUvWx"));
        assert!(looks_sensitive("key: sk-ant-api03-AbC123dEf456GhI789jKl"));
        assert!(!looks_sensitive("sk-short1"));
        assert!(!looks_sensitive("desk-organizer-product-description-long"));
        assert!(!looks_sensitive("task-2024-roadmap-planning-document-v2"));
    }

    #[test]
    fn bearer_tokens() {
        assert!(looks_sensitive(
            "Authorization: Bearer eyJhbGciOiJIUzI1NiIsInR5cCI6"
        ));
        assert!(!looks_sensitive("Bearer abc123"));
        assert!(!looks_sensitive(
            "OAuth uses a bearer token in the Authorization header; this paragraph explains why."
        ));
    }

    #[test]
    fn ordinary_text() {
        assert!(!looks_sensitive("你好，世界"));
        assert!(!looks_sensitive(&"中文剪贴板内容".repeat(500)));
    }

    #[test]
    fn known_secret_formats() {
        let hits: Vec<String> = vec![
            format!("token: ghp_{}", "a1B2".repeat(9)),
            format!("github_pat_{}", "Ab3_".repeat(16)),
            "AKIAIOSFODNN7EXAMPLE".to_string(),
            "xoxb-1234567890-abcdefghij".to_string(),
            format!("AIza{}", "Sy_-9".repeat(7)),
            "-----BEGIN RSA PRIVATE KEY-----\nMIIEow...".to_string(),
            "-----BEGIN PRIVATE KEY-----".to_string(),
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U".to_string(),
            format!("密钥ghp_{}", "a1B2".repeat(9)),
        ];
        for text in &hits {
            assert!(looks_sensitive(text), "should hit: {text}");
        }
        let misses = [
            "ghp_ 开头的 token 是 GitHub 的个人访问令牌",
            "ghp_short123",
            "AKIA 开头的是 AWS 的访问密钥",
            "xoxb-short",
            "BEGIN PRIVATE KEY 是私钥文件的开头",
            "eyJ 开头的一般是 JWT",
        ];
        for text in misses {
            assert!(!looks_sensitive(text), "should miss: {text}");
        }
        let xghp = format!("xghp_{}", "a1B2".repeat(9));
        assert!(!looks_sensitive(&xghp));
    }

    #[test]
    fn more_known_secret_formats() {
        let stripe = "a1B2".repeat(6);
        let hits = vec![
            format!("sk_live_{stripe}"),
            format!("sk_test_{stripe}"),
            format!("rk_live_{stripe}"),
            format!("rk_test_{stripe}"),
            format!("STRIPE_KEY=sk_live_{stripe}xyz"),
            format!("glpat-{}", "aB3_".repeat(5)),
            format!("token=npm_{}", "a1B2".repeat(9)),
            format!("hf_{}kLmN", "aBcDeFgHiJ".repeat(3)),
            format!("密钥hf_{}kLmN", "aBcDeFgHiJ".repeat(3)),
        ];
        for text in &hits {
            assert!(looks_sensitive(text), "should hit: {text}");
        }
        let misses = vec![
            "sk_live_ 开头的是 Stripe 的正式密钥".to_string(),
            "sk_test_short123".to_string(),
            format!("ask_live_{stripe}"),
            format!("sk_prod_{stripe}"),
            "glpat- 开头的是 GitLab 的个人令牌".to_string(),
            "glpat-short".to_string(),
            "npm_config_cache".to_string(),
            "npm_package_name".to_string(),
            format!("npm_{}", "a1".repeat(10)),
            "hf_hub_download".to_string(),
            "hf_model_name_for_tests".to_string(),
            format!("hf_{}", "a1".repeat(16)),
        ];
        for text in &misses {
            assert!(!looks_sensitive(text), "should miss: {text}");
        }
    }

    #[test]
    fn large_text_stays_fast() {
        let prose = "The night light was high, though the thought of ghosts ghostly eyJ xox AKIA. "
            .repeat(13_000);
        assert!(!looks_sensitive(&prose));
        assert!(looks_sensitive(&format!(
            "{prose}ghp_{}",
            "a1B2".repeat(9)
        )));
    }

    #[test]
    fn excluded_apps() {
        let excluded = ["com.apple.Passwords", "Code"];
        assert!(is_excluded(
            &Source::new("com.apple.Passwords", ""),
            &excluded
        ));
        assert!(!is_excluded(
            &Source::new("com.apple.dt.Xcode", ""),
            &excluded
        ));
        assert!(!is_excluded(
            &Source::new("com.microsoft.VSCode", ""),
            &excluded
        ));
        assert!(!is_excluded(&Source::new("", ""), &excluded));
    }

    #[test]
    fn password_managers_are_excluded() {
        assert!(excluded("org.keepassxc.KeePassXC", "Passwords"));
        assert!(excluded("com.bitwarden.desktop", "Bitwarden"));
        assert!(excluded("", "Bitwarden - 登录项"));
        assert!(excluded("org.gnome.seahorse.Application", "密码和密钥"));
        assert!(!excluded("net.imput.helium", "GitLab"));
        assert!(!excluded("", "一篇讲密码管理器的文章"));
        // 不能因为默认列表里的 .desktop / .Application 后缀误伤普通窗口
        assert!(!excluded("gjs", "Desktop Icons 1"));
        assert!(!excluded("net.imput.helium", "Application Launcher"));
        assert!(!excluded("net.imput.helium", "compass"));
    }
}
