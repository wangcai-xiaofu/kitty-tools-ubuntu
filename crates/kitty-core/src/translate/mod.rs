//! 翻译核心：语言、请求/错误模型、HTTP 传输、服务拼装解析、短时缓存、历史库。
//!
//! 精简版只支持简体中文 + 英文；并发与 UI 状态由 `kitty-app` 的翻译浮窗负责，
//! 这里提供单个服务的执行函数（可用 mock 传输测试）。

pub mod cache;
pub mod http;
pub mod language;
pub mod model;
pub mod providers;
pub mod store;

pub use cache::TranslateCache;
pub use http::{
    cancel, is_cancelled, CancelFlag, CurlTransport, Flow, HttpRequest, NoopTransport, Transport,
    TransportError,
};
pub use language::{detect, preferred_pair, resolve, Lang, Plan};
pub use model::{ErrorKind, StreamingText, TranslateError, TranslateRequest};
pub use providers::{ALL_SERVICES, BILIBILI, DEFAULT_SERVICES, MICROSOFT, YOUDAO};
pub use store::{TranslateStore, TranslationEntry};

/// 单个服务推给界面的事件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderEvent {
    /// 流式增量（`text` 是当前完整可见译文）。
    Delta {
        provider: String,
        text: String,
        thinking: bool,
    },
    /// 完成（完整译文）。
    Done { provider: String, text: String },
    /// 结果被截断：照常显示，但不写历史、不自动复制、不替换原文。
    Truncated { provider: String, text: String },
    /// 失败。
    Failed {
        provider: String,
        error: TranslateError,
    },
}

/// 按启用列表过滤出已知服务（保持配置顺序）。
pub fn enabled_services(config: &crate::config::TranslateConfig) -> Vec<String> {
    config
        .enabled_services
        .iter()
        .filter(|id| providers::is_known(id))
        .cloned()
        .collect()
}

/// 主结果候选：第一个非词典服务。
pub fn is_primary_candidate(provider: &str) -> bool {
    !providers::is_dictionary(provider)
}

fn map_transport_error(err: TransportError) -> TranslateError {
    if err.network {
        TranslateError::network()
    } else if let Some(code) = err.status {
        TranslateError::http_status(code)
    } else {
        TranslateError::service("translate.error.service")
    }
}

/// 执行单个服务的翻译，把过程事件推给 `emit`。被取消时不推任何最终结果。
pub fn run_provider(
    provider: &str,
    req: &TranslateRequest,
    transport: &dyn Transport,
    cancelled: &(dyn Fn() -> bool + Sync),
    emit: &mut dyn FnMut(ProviderEvent),
) {
    let id = provider.to_string();
    match provider {
        YOUDAO => {
            if !providers::is_word_like(&req.text) {
                return;
            }
            let http = providers::youdao_request(&req.text);
            let response = transport.send(&http, &mut |_| {
                if cancelled() {
                    Flow::Abort
                } else {
                    Flow::Continue
                }
            });
            if cancelled() {
                return;
            }
            match response.map_err(map_transport_error).and_then(|b| providers::parse_youdao(&b)) {
                Ok(text) => emit(ProviderEvent::Done { provider: id, text }),
                Err(error) => emit(ProviderEvent::Failed {
                    provider: id,
                    error,
                }),
            }
        }
        MICROSOFT => {
            let http = providers::microsoft_request(req);
            let response = transport.send(&http, &mut |_| {
                if cancelled() {
                    Flow::Abort
                } else {
                    Flow::Continue
                }
            });
            if cancelled() {
                return;
            }
            match response
                .map_err(map_transport_error)
                .and_then(|b| providers::parse_microsoft(&b))
            {
                Ok(text) => emit(ProviderEvent::Done { provider: id, text }),
                Err(error) => emit(ProviderEvent::Failed {
                    provider: id,
                    error,
                }),
            }
        }
        BILIBILI => {
            let http = providers::bilibili_request(req, true);
            let mut streaming = StreamingText::default();
            let mut last_visible = String::new();
            let mut truncated = false;
            let response = transport.send(&http, &mut |line| {
                if cancelled() {
                    return Flow::Abort;
                }
                if let Some((delta, _finished, cut)) = providers::parse_bilibili_sse_line(line) {
                    if cut {
                        truncated = true;
                    }
                    if !delta.is_empty() {
                        streaming.append(&delta);
                        let visible = streaming.visible();
                        if visible != last_visible {
                            last_visible = visible.clone();
                            emit(ProviderEvent::Delta {
                                provider: id.clone(),
                                text: visible,
                                thinking: streaming.is_thinking(),
                            });
                        }
                    }
                }
                if cancelled() {
                    Flow::Abort
                } else {
                    Flow::Continue
                }
            });
            if cancelled() {
                return;
            }
            match response {
                Err(err) => emit(ProviderEvent::Failed {
                    provider: id,
                    error: map_transport_error(err),
                }),
                Ok(_) => {
                    let text = streaming.final_text();
                    if truncated {
                        emit(ProviderEvent::Truncated { provider: id, text });
                    } else if text.is_empty() {
                        emit(ProviderEvent::Failed {
                            provider: id,
                            error: TranslateError::empty(),
                        });
                    } else {
                        emit(ProviderEvent::Done { provider: id, text });
                    }
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct MockTransport {
        mode: u8,
        calls: AtomicUsize,
    }

    impl Transport for MockTransport {
        fn send(
            &self,
            request: &HttpRequest,
            on_line: &mut dyn FnMut(&str) -> Flow,
        ) -> Result<String, TransportError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            match self.mode {
                0 => Err(TransportError::network()),
                1 => Ok(r#"[{"translations":[{"text":"你好"}]}]"#.to_string()),
                _ => {
                    let lines = [
                        r#"data: {"choices":[{"delta":{"content":"<原文>Hel"},"finish_reason":null}]}"#,
                        r#"data: {"choices":[{"delta":{"content":"lo</原文>"},"finish_reason":"stop"}]}"#,
                        "data: [DONE]",
                    ];
                    for line in lines {
                        let _ = on_line(line);
                    }
                    let _ = &request.url;
                    Ok(String::new())
                }
            }
        }
    }

    #[test]
    fn network_failure_maps_to_network_error() {
        let t = MockTransport {
            mode: 0,
            calls: AtomicUsize::new(0),
        };
        let req = TranslateRequest::new("hi", None, Lang::ZhHans);
        let mut events = Vec::new();
        run_provider(MICROSOFT, &req, &t, &|| false, &mut |e| events.push(e));
        assert_eq!(events.len(), 1);
        match &events[0] {
            ProviderEvent::Failed { error, .. } => {
                assert_eq!(error.kind, ErrorKind::Network);
                assert_eq!(error.message, "translate.error.network");
            }
            other => panic!("expected failed, got {other:?}"),
        }
    }

    #[test]
    fn microsoft_success() {
        let t = MockTransport {
            mode: 1,
            calls: AtomicUsize::new(0),
        };
        let req = TranslateRequest::new("hello", None, Lang::ZhHans);
        let mut events = Vec::new();
        run_provider(MICROSOFT, &req, &t, &|| false, &mut |e| events.push(e));
        assert_eq!(
            events,
            vec![ProviderEvent::Done {
                provider: MICROSOFT.into(),
                text: "你好".into()
            }]
        );
    }

    #[test]
    fn bilibili_streams_and_strips_tags() {
        let t = MockTransport {
            mode: 2,
            calls: AtomicUsize::new(0),
        };
        let req = TranslateRequest::new("hello", None, Lang::ZhHans);
        let mut events = Vec::new();
        run_provider(BILIBILI, &req, &t, &|| false, &mut |e| events.push(e));
        assert_eq!(
            events,
            vec![
                ProviderEvent::Delta {
                    provider: BILIBILI.into(),
                    text: "Hel".into(),
                    thinking: false
                },
                ProviderEvent::Delta {
                    provider: BILIBILI.into(),
                    text: "Hello".into(),
                    thinking: false
                },
                ProviderEvent::Done {
                    provider: BILIBILI.into(),
                    text: "Hello".into()
                }
            ]
        );
    }

    #[test]
    fn cancelled_provider_emits_nothing() {
        let t = MockTransport {
            mode: 1,
            calls: AtomicUsize::new(0),
        };
        let req = TranslateRequest::new("hello", None, Lang::ZhHans);
        let mut events = Vec::new();
        run_provider(MICROSOFT, &req, &t, &|| true, &mut |e| events.push(e));
        assert!(events.is_empty());
    }

    #[test]
    fn youdao_skips_non_words() {
        let t = MockTransport {
            mode: 0,
            calls: AtomicUsize::new(0),
        };
        let req = TranslateRequest::new(
            "this is a very long sentence that is definitely not a single word or short phrase",
            None,
            Lang::ZhHans,
        );
        let mut events = Vec::new();
        run_provider(YOUDAO, &req, &t, &|| false, &mut |e| events.push(e));
        assert!(events.is_empty());
        assert_eq!(t.calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn enabled_services_filters_unknown() {
        let mut cfg = crate::config::TranslateConfig::default();
        cfg.enabled_services = vec!["bilibili".into(), "bogus".into(), "microsoft".into()];
        assert_eq!(enabled_services(&cfg), vec!["bilibili".to_string(), "microsoft".to_string()]);
        assert!(is_primary_candidate(MICROSOFT));
        assert!(!is_primary_candidate(YOUDAO));
    }
}
