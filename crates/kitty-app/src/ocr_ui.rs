//! OCR 结果窗：只读显示 `tesseract` 识别出的文本，支持 Ctrl+C 复制全文。

use crate::style;
use crate::style::{
    BRAND, BRAND_INK, CARD_BG, DIVIDER, ERROR, MUTED, ON_BRAND, RADIUS_CONTROL, RADIUS_PANEL,
    SWITCH_OFF, TEXT,
};
use gpui::prelude::*;
use gpui::{
    actions, div, px, rgb, AnimationExt, App, ClipboardItem, Context, FocusHandle, Focusable,
    KeyBinding, Window,
};
use kitty_core::config::Language;
use kitty_core::i18n;
use kitty_core::screenshot::{recognize_file, recognize_frame, Frame, OcrResult};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

actions!(ocr_window, [CopyAll, Dismiss]);

/// 注册 OCR 结果窗的按键绑定（键盘上下文 `Ocr`）。
pub fn bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("escape", Dismiss, Some("Ocr")),
        KeyBinding::new("ctrl-c", CopyAll, Some("Ocr")),
    ]
}

enum State {
    Running,
    Done(OcrResult),
    Failed(String),
}

enum OcrInput {
    File(PathBuf),
    Frame(Frame),
}

pub struct OcrView {
    lang: Language,
    state: State,
    rx: Option<Receiver<Result<OcrResult, String>>>,
    status: Option<String>,
    focus_handle: FocusHandle,
    fulltext: String,
}

impl OcrView {
    pub fn new(path: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::new_with(OcrInput::File(path), window, cx)
    }

    pub fn new_frame(frame: Frame, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::new_with(OcrInput::Frame(frame), window, cx)
    }

    fn new_with(input: OcrInput, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let cfg = kitty_core::config::load();
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let result = match input {
                OcrInput::File(path) => recognize_file(&path),
                OcrInput::Frame(frame) => recognize_frame(&frame),
            };
            let _ = tx.send(result.map_err(|e| e.to_string()));
        });
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(120))
                .await;
            let done = this.update(cx, |view, cx| {
                let Some(rx) = &view.rx else {
                    return true;
                };
                match rx.try_recv() {
                    Ok(Ok(result)) => {
                        view.fulltext = result.text.clone();
                        view.state = State::Done(result);
                        view.rx = None;
                        cx.notify();
                        true
                    }
                    Ok(Err(e)) => {
                        view.rx = None;
                        if e.contains("未安装") {
                            view.state = State::Failed(i18n::t("ocr.missing", cfg.language).to_string());
                        } else if e.contains("语言包") {
                            view.state = State::Failed(i18n::t("ocr.missing", cfg.language).to_string());
                        } else {
                            view.state = State::Failed(
                                i18n::t("ocr.failed", cfg.language).replace("{msg}", &e),
                            );
                        }
                        cx.notify();
                        true
                    }
                    Err(mpsc::TryRecvError::Empty) => false,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        view.rx = None;
                        view.state = State::Failed(
                            i18n::t("ocr.failed", cfg.language).replace("{msg}", "ocr"),
                        );
                        cx.notify();
                        true
                    }
                }
            });
            match done {
                Ok(true) => break,
                Ok(false) => continue,
                Err(_) => break,
            }
        })
        .detach();
        OcrView {
            lang: cfg.language,
            state: State::Running,
            rx: Some(rx),
            status: None,
            focus_handle,
            fulltext: String::new(),
        }
    }

    fn copy_all(&mut self, _: &CopyAll, _window: &mut Window, cx: &mut Context<Self>) {
        if self.fulltext.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(self.fulltext.clone()));
        self.status = Some(i18n::t("ocr.copied", self.lang).to_string());
        cx.notify();
    }

    fn dismiss(&mut self, _: &Dismiss, window: &mut Window, _cx: &mut Context<Self>) {
        window.remove_window();
    }
}

impl Focusable for OcrView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl gpui::Render for OcrView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = self.lang;
        let body = match &self.state {
            State::Running => div()
                .text_size(px(14.0))
                .text_color(rgb(MUTED))
                .child(i18n::t("ocr.running", lang).to_string())
                .into_any_element(),
            State::Failed(msg) => div()
                .text_size(px(14.0))
                .text_color(rgb(ERROR))
                .child(msg.clone())
                .into_any_element(),
            State::Done(result) if result.text.trim().is_empty() => div()
                .text_size(px(14.0))
                .text_color(rgb(MUTED))
                .child(i18n::t("ocr.empty", lang).to_string())
                .into_any_element(),
            State::Done(result) => div()
                .text_size(px(14.0))
                .line_height(px(22.0))
                .text_color(rgb(TEXT))
                .child(result.text.clone())
                .into_any_element(),
        };
        let can_copy = !self.fulltext.is_empty();
        let status = self
            .status
            .clone()
            .unwrap_or_else(|| i18n::t("ocr.hint", lang).to_string());
        div()
            .key_context("Ocr")
            .track_focus(&self.focus_handle)
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(rgb(CARD_BG))
            .rounded(px(RADIUS_PANEL))
            .border_1()
            .border_color(rgb(DIVIDER))
            .shadow(style::panel_shadow())
            .overflow_hidden()
            .child(
                div()
                    .h(px(40.0))
                    .px(px(14.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(rgb(DIVIDER))
                    .child(
                        div()
                            .text_size(px(14.0))
                            .text_color(rgb(TEXT))
                            .child(i18n::t("ocr.title", lang).to_string()),
                    )
                    .child(
                        div()
                            .id("ocr-copy")
                            .px(px(10.0))
                            .h(px(26.0))
                            .rounded(px(RADIUS_CONTROL))
                            .flex()
                            .items_center()
                            .bg(rgb(if can_copy { BRAND } else { SWITCH_OFF }))
                            .text_color(rgb(ON_BRAND))
                            .text_size(px(12.0))
                            .cursor(gpui::CursorStyle::PointingHand)
                            .when(can_copy, |el| {
                                el.hover(|s| s.bg(rgb(BRAND_INK)))
                            })
                            .child(i18n::t("ocr.copy", lang).to_string())
                            .on_click(cx.listener(|view, _: &gpui::ClickEvent, window, cx| {
                                view.copy_all(&CopyAll, window, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .id("ocr-body")
                    .flex_1()
                    .w_full()
                    .overflow_y_scroll()
                    .px(px(16.0))
                    .py(px(12.0))
                    .child(body),
            )
            .on_action(cx.listener(Self::copy_all))
            .on_action(cx.listener(Self::dismiss))
            .child(style::footbar(
                div().text_color(rgb(MUTED)).child(status),
                style::keycap("Ctrl+C", true),
            ))
            .with_animation("ocr-panel-in", style::fade_in(), |el, t| {
                el.opacity(t).top(px((1.0 - t) * 6.0))
            })
    }
}
