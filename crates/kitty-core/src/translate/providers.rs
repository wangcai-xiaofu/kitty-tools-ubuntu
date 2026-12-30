//! 免费翻译服务（精简版：微软 Edge、哔哩哔哩 Index、有道词典）。
//!
//! 只拼请求与解析响应，不在这里做网络 IO（走 `http::Transport`）。

use super::http::HttpRequest;
use super::language::Lang;
use super::model::{TranslateError, TranslateRequest};

pub const MICROSOFT: &str = "microsoft";
pub const BILIBILI: &str = "bilibili";
pub const YOUDAO: &str = "youdao";

/// 默认启用的服务（顺序即卡片顺序）。
pub const DEFAULT_SERVICES: [&str; 3] = [MICROSOFT, BILIBILI, YOUDAO];

/// 内置服务列表（顺序即卡片顺序）。
pub const ALL_SERVICES: [&str; 3] = [MICROSOFT, BILIBILI, YOUDAO];

pub fn is_known(id: &str) -> bool {
    ALL_SERVICES.contains(&id)
}

pub fn display_name(id: &str, ui: crate::config::Language) -> &'static str {
    match id {
        MICROSOFT => "Microsoft",
        BILIBILI => match ui {
            crate::config::Language::ZhHans => "哔哩哔哩",
            crate::config::Language::En => "Bilibili",
        },
        YOUDAO => match ui {
            crate::config::Language::ZhHans => "有道词典",
            crate::config::Language::En => "Youdao Dictionary",
        },
        _ => "Unknown",
    }
}

/// 是否词典卡（只看单词 / 短语，不作主结果、不进静默替换）。
pub fn is_dictionary(id: &str) -> bool {
    id == YOUDAO
}

fn microsoft_code(lang: Lang) -> &'static str {
    match lang {
        Lang::ZhHans => "zh-Hans",
        Lang::En => "en",
    }
}

/// 微软 Edge 免费翻译：`POST https://edge.microsoft.com/translate/translatetext`。
pub fn microsoft_request(req: &TranslateRequest) -> HttpRequest {
    // 源语言未知时不能传 `from=auto-detect`（Edge 会回 400），直接省略该参数让它自动识别。
    let from_param = match req.from {
        Some(lang) => format!("&from={}", microsoft_code(lang)),
        None => String::new(),
    };
    let url = format!(
        "https://edge.microsoft.com/translate/translatetext?isEnterpriseClient=false{from_param}&to={}",
        microsoft_code(req.to)
    );
    let body = serde_json::json!([req.text]).to_string();
    HttpRequest {
        method: "POST",
        url,
        headers: vec![
            ("Content-Type".into(), "application/json".into()),
            ("Accept".into(), "application/json".into()),
        ],
        body: Some(body),
        timeout_secs: 20,
        streaming: false,
    }
}

pub fn parse_microsoft(body: &str) -> Result<String, TranslateError> {
    let value: serde_json::Value = serde_json::from_str(body).map_err(|_| TranslateError::empty())?;
    let text = value
        .get(0)
        .and_then(|item| item.get("translations"))
        .and_then(|list| list.get(0))
        .and_then(|t| t.get("text"))
        .and_then(|t| t.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if text.is_empty() {
        return Err(TranslateError::empty());
    }
    Ok(text)
}

/// 哔哩哔哩 Index 翻译（OpenAI 兼容 SSE 流式，公开固定 key `bili`）。
pub const BILIBILI_MODEL: &str = "Index-Translate-35B-A3B";

pub fn bilibili_request(req: &TranslateRequest, stream: bool) -> HttpRequest {
    let source_hint = req.from.map(|l| l.chinese_name()).unwrap_or("自动识别");
    let system = format!(
        "你是翻译引擎。请把 <原文> 标签里的内容翻译成{}；源语言是{}，如果原文已经是{}就保持原样。只输出译文，不要解释，不要加引号，不要重复原文标签。",
        req.to.chinese_name(),
        source_hint,
        req.to.chinese_name()
    );
    let body = serde_json::json!({
        "model": BILIBILI_MODEL,
        "max_tokens": 4096,
        "stream": stream,
        "temperature": 0.0,
        "messages": [
            { "role": "system", "content": system },
            { "role": "user", "content": format!("<原文>{}</原文>", req.text) },
        ],
        "chat_template_kwargs": { "enable_thinking": false },
    })
    .to_string();
    HttpRequest {
        method: "POST",
        url: "https://index-translate.bilibili.com/v1/chat/completions".into(),
        headers: vec![
            ("Content-Type".into(), "application/json".into()),
            ("Authorization".into(), "Bearer bili".into()),
            ("Accept".into(), "text/event-stream".into()),
        ],
        body: Some(body),
        timeout_secs: 60,
        streaming: stream,
    }
}

/// 解析一行 SSE，返回增量文本 `(delta, finished, truncated)`。
pub fn parse_bilibili_sse_line(line: &str) -> Option<(String, bool, bool)> {
    let data = line.trim().strip_prefix("data:")?.trim();
    if data.is_empty() || data == "[DONE]" {
        return Some((String::new(), true, false));
    }
    let value: serde_json::Value = serde_json::from_str(data).ok()?;
    let choice = value.get("choices")?.get(0)?;
    let finish = choice.get("finish_reason").and_then(|f| f.as_str());
    let delta = choice.get("delta")?;
    let content = delta
        .get("content")
        .and_then(|c| c.as_str())
        .unwrap_or("")
        .to_string();
    let finished = finish.is_some();
    let truncated = finish == Some("length");
    Some((content, finished, truncated))
}

/// 解析非流式响应（备用：`stream: false` 时整包 JSON）。
pub fn parse_bilibili_json(body: &str) -> Result<String, TranslateError> {
    let value: serde_json::Value = serde_json::from_str(body).map_err(|_| TranslateError::empty())?;
    let text = value
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(|c| c.as_str())
        .unwrap_or("")
        .to_string();
    let mut streaming = super::model::StreamingText::default();
    streaming.append(&text);
    let out = streaming.final_text();
    if out.is_empty() {
        return Err(TranslateError::empty());
    }
    Ok(out)
}

const YOUDAO_DICT_URL: &str = "https://dict.youdao.com/jsonapi";

/// 有道词典查词（只查单词 / 短语，免 Key）。
pub fn youdao_request(text: &str) -> HttpRequest {
    let mut url = String::from(YOUDAO_DICT_URL);
    url.push_str("?jsonversion=2&client=mobile&q=");
    url.push_str(&percent_encode(text.trim()));
    url.push_str("&le=eng&t=1");
    HttpRequest {
        method: "GET",
        url,
        headers: vec![("Accept".into(), "application/json".into())],
        body: None,
        timeout_secs: 15,
        streaming: false,
    }
}

pub fn parse_youdao(body: &str) -> Result<String, TranslateError> {
    let value: serde_json::Value = serde_json::from_str(body).map_err(|_| TranslateError::empty())?;
    // 中文 → 英文：fanyi.tran
    if let Some(tran) = value
        .get("fanyi")
        .and_then(|f| f.get("tran"))
        .and_then(|t| t.as_str())
        .filter(|t| !t.trim().is_empty())
    {
        return Ok(tran.trim().to_string());
    }
    // 英文单词 / 短语：ec.word[0].trs[].tr[].l.i[0]
    if let Some(words) = value.get("ec").and_then(|e| e.get("word")).and_then(|w| w.as_array()) {
        let mut lines: Vec<String> = Vec::new();
        for word in words {
            if let Some(trs) = word.get("trs").and_then(|t| t.as_array()) {
                for tr in trs {
                    if let Some(l) = tr.get("tr").and_then(|t| t.get(0)).and_then(|t| t.get("l")).and_then(|l| l.get("i")).and_then(|i| i.get(0)).and_then(|i| i.as_str()).filter(|s| !s.trim().is_empty()) {
                        lines.push(l.trim().to_string());
                    }
                }
            }
        }
        if !lines.is_empty() {
            return Ok(lines.join("；"));
        }
    }
    Err(TranslateError::empty())
}

/// 是否值得拿去查词典（单词 / 短语：不含换行，词数 / 字数不多）。
///
/// 中文没有空格，整句会被算成 1 个「词」，所以另外限制汉字个数（≤ 6）。
pub fn is_word_like(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.contains('\n') {
        return false;
    }
    let words = trimmed.split_whitespace().count();
    let chars = trimmed.chars().count();
    let han = trimmed.chars().filter(|c| is_han_char(*c)).count();
    if han > 0 {
        han <= 6 && chars <= 16
    } else {
        words <= 4 && chars <= 40
    }
}

fn is_han_char(c: char) -> bool {
    matches!(c as u32, 0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0xF900..=0xFAFF)
}

fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char)
            }
            b => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn microsoft_request_body_and_url() {
        let req = TranslateRequest::new("hello", Some(Lang::En), Lang::ZhHans);
        let http = microsoft_request(&req);
        assert_eq!(http.method, "POST");
        assert!(http.url.contains("from=en"));
        assert!(http.url.contains("to=zh-Hans"));
        assert_eq!(http.body.as_deref(), Some("[\"hello\"]"));
        // 源语言未知时省略 from 参数（传 auto-detect 会被 Edge 拒绝）。
        let auto = TranslateRequest::new("你好", None, Lang::En);
        let auto_http = microsoft_request(&auto);
        assert!(!auto_http.url.contains("from="));
        assert!(auto_http.url.contains("to=en"));
    }

    #[test]
    fn microsoft_parse() {
        let body = r#"[{"detectedLanguage":{"language":"en"},"translations":[{"text":"你好","to":"zh-Hans"}]}]"#;
        assert_eq!(parse_microsoft(body).unwrap(), "你好");
        assert!(parse_microsoft("{}").is_err());
    }

    #[test]
    fn bilibili_request_has_prompt_and_tags() {
        let req = TranslateRequest::new("你好", None, Lang::En);
        let http = bilibili_request(&req, true);
        let body = http.body.unwrap();
        assert!(body.contains("<原文>你好</原文>"));
        assert!(body.contains("enable_thinking"));
        assert!(body.contains("english") || body.contains("英文"));
        assert_eq!(http.headers.len(), 3);
    }

    #[test]
    fn bilibili_sse_parse() {
        let line = r#"data: {"choices":[{"delta":{"content":"Hel"},"finish_reason":null}]}"#;
        let (delta, finished, truncated) = parse_bilibili_sse_line(line).unwrap();
        assert_eq!(delta, "Hel");
        assert!(!finished);
        assert!(!truncated);
        let line = r#"data: {"choices":[{"delta":{},"finish_reason":"length"}]}"#;
        let (_, finished, truncated) = parse_bilibili_sse_line(line).unwrap();
        assert!(finished && truncated);
        assert_eq!(parse_bilibili_sse_line("data: [DONE]").unwrap(), (String::new(), true, false));
        assert!(parse_bilibili_sse_line(": keep-alive").is_none());
    }

    #[test]
    fn youdao_parse() {
        let body = r#"{"fanyi":{"tran":"Hello"}}"#;
        assert_eq!(parse_youdao(body).unwrap(), "Hello");
        let body = r#"{"ec":{"word":[{"trs":[{"tr":[{"l":{"i":["n. 苹果"]}}]}]}]}}"#;
        assert_eq!(parse_youdao(body).unwrap(), "n. 苹果");
        assert!(parse_youdao("{}").is_err());
        assert!(is_word_like("apple"));
        assert!(!is_word_like("hello world this is a long sentence with many words"));
    }

    #[test]
    fn word_like_handles_cjk() {
        assert!(is_word_like("hello"));
        assert!(is_word_like("give up"));
        assert!(is_word_like("翻译"));
        assert!(is_word_like("人工智能"));
        assert!(!is_word_like("这是一段比较长的句子，不该查词典。"));
        assert!(!is_word_like("line one\nline two"));
        assert!(!is_word_like("one two three four five"));
    }
}
