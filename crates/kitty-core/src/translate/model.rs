//! 翻译请求 / 错误 / 流式译文清洗。

use super::language::Lang;

/// 一次翻译请求（`from` 为 None 表示服务自行识别源语言）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslateRequest {
    pub text: String,
    pub from: Option<Lang>,
    pub to: Lang,
}

impl TranslateRequest {
    pub fn new(text: impl Into<String>, from: Option<Lang>, to: Lang) -> Self {
        TranslateRequest {
            text: text.into(),
            from,
            to,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// 配置 / 用法问题（橙色提示，引导改设置）。
    Config,
    /// 网络不可用 / 超时。
    Network,
    /// 服务返回错误或格式不对。
    Service,
}

/// 翻译错误。`message` 是 i18n key，`detail` 只放 HTTP 状态码这类安全信息；
/// 红线：错误文案与日志里不得出现请求 URL、请求头或密钥。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslateError {
    pub kind: ErrorKind,
    pub message: &'static str,
    pub detail: String,
}

impl TranslateError {
    pub fn config(message: &'static str) -> Self {
        TranslateError {
            kind: ErrorKind::Config,
            message,
            detail: String::new(),
        }
    }

    pub fn network() -> Self {
        TranslateError {
            kind: ErrorKind::Network,
            message: "translate.error.network",
            detail: String::new(),
        }
    }

    pub fn service(message: &'static str) -> Self {
        TranslateError {
            kind: ErrorKind::Service,
            message,
            detail: String::new(),
        }
    }

    pub fn http_status(code: u16) -> Self {
        TranslateError {
            kind: ErrorKind::Service,
            message: "translate.error.http_status",
            detail: code.to_string(),
        }
    }

    pub fn empty() -> Self {
        TranslateError::service("translate.error.empty")
    }

    /// 给界面的文本：i18n 文案（`{detail}` 替换成状态码）。
    pub fn display(&self, ui: crate::config::Language) -> String {
        let text = crate::i18n::t(self.message, ui);
        if self.detail.is_empty() {
            text.to_string()
        } else {
            text.replace("{detail}", &self.detail)
        }
    }
}

/// 流式译文累积与清洗（照参考 `StreamingText` 精简）：
/// 去掉开头的 `…`（开标签可能被拆在多个增量里，凑齐前先不显示）；
/// 去掉模型照抄出来的 `<原文>` / `</原文>`（首尾及凑了一半的半截标签）；完成后去掉外层引号。
#[derive(Debug, Default, Clone)]
pub struct StreamingText {
    raw: String,
}

const SOURCE_OPEN: &str = "<原文>";
const SOURCE_CLOSE: &str = "</原文>";

impl StreamingText {
    pub fn append(&mut self, delta: &str) {
        self.raw.push_str(delta);
    }

    pub fn raw(&self) -> &str {
        &self.raw
    }

    /// 当前可显示的译文；还在思考段里时返回空。
    pub fn visible(&self) -> String {
        let trimmed = self.raw.trim_start();
        let body: &str = if trimmed.starts_with("<think>") {
            match trimmed.find("</think>") {
                Some(end) => &trimmed[end + "</think>".len()..],
                None => return String::new(),
            }
        } else if !trimmed.is_empty() && "<think>".starts_with(trimmed) {
            return String::new();
        } else {
            trimmed
        };
        strip_source_tags(body.trim())
    }

    /// 还在开头的 <think> 段里（开标签可能还没凑齐），没有可显示的正文。
    pub fn is_thinking(&self) -> bool {
        let trimmed = self.raw.trim_start();
        if trimmed.is_empty() {
            return false;
        }
        if trimmed.starts_with("<think>") {
            return !trimmed.contains("</think>");
        }
        "<think>".starts_with(trimmed)
    }

    /// 完成后的最终译文：再去掉外层引号。
    pub fn final_text(&self) -> String {
        let text = self.visible();
        for (open, close) in [("\"", "\""), ("“", "”"), ("「", "」")] {
            if text.chars().count() >= 2 && text.starts_with(open) && text.ends_with(close) {
                let inner = &text[open.len()..text.len() - close.len()];
                if !inner.contains(close) {
                    return inner.trim().to_string();
                }
            }
        }
        text
    }
}

fn strip_source_tags(text: &str) -> String {
    let mut out = text;
    if out.starts_with(SOURCE_OPEN) {
        out = &out[SOURCE_OPEN.len()..];
    } else if !out.is_empty() && SOURCE_OPEN.starts_with(out) {
        return String::new();
    }
    if out.ends_with(SOURCE_CLOSE) {
        out = &out[..out.len() - SOURCE_CLOSE.len()];
    } else {
        let start = out.len().saturating_sub(SOURCE_CLOSE.len() - 1);
        for cut in start..out.len() {
            if out.is_char_boundary(cut) && SOURCE_CLOSE.starts_with(&out[cut..]) {
                out = &out[..cut];
                break;
            }
        }
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaming_strips_thinking_and_tags() {
        let mut t = StreamingText::default();
        t.append("<thi");
        assert_eq!(t.visible(), "");
        t.append("nk>hmm</think>");
        assert_eq!(t.visible(), "");
        t.append(" <原文>你好</原文>");
        assert_eq!(t.visible(), "你好");
        assert!(!t.is_thinking());
    }

    #[test]
    fn streaming_strips_partial_tags() {
        assert_eq!(strip_source_tags("<原"), "");
        assert_eq!(strip_source_tags("译文</原"), "译文");
        assert_eq!(strip_source_tags("<原文>你好</原文>"), "你好");
    }

    #[test]
    fn final_strips_quotes() {
        let mut t = StreamingText::default();
        t.append("\"Hello\"");
        assert_eq!(t.final_text(), "Hello");
        let mut t = StreamingText::default();
        t.append("「你好」");
        assert_eq!(t.final_text(), "你好");
    }

    #[test]
    fn error_display_uses_detail() {
        let e = TranslateError::http_status(500);
        assert_eq!(
            e.display(crate::config::Language::En),
            "Service returned an error (HTTP 500)"
        );
        assert_eq!(
            e.display(crate::config::Language::ZhHans),
            "服务返回错误（HTTP 500）"
        );
    }
}
