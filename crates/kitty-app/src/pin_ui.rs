//! 钉图浮窗：无边框窗口显示一张图片，按住拖动移动，滚轮缩放，双击 / Esc 关闭。
//!
//! 注意：GNOME Wayland（mutter）没有 xdg-shell 置顶请求，GPUI 也没有置顶 API，
//! 所以钉图窗口**无法保证总在最前**（已知限制，见 ADR-0009 / README）。

use crate::screenshot_ui::persist_frame_in;
use crate::style;
use gpui::prelude::*;
use gpui::{
    actions, div, img, px, size, App, CursorStyle, FocusHandle, Focusable, KeyBinding, MouseButton,
    MouseDownEvent, ObjectFit, ScrollEvent, Window,
};
use kitty_core::config::Language;
use kitty_core::i18n;
use kitty_core::screenshot::{read_png_file, ScreenshotStore};
use std::path::PathBuf;

actions!(pin, [Dismiss, SaveAs]);

/// 注册钉图浮窗的按键绑定（键盘上下文 `Pin`）。
pub fn bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("escape", Dismiss, Some("Pin")),
        KeyBinding::new("ctrl-s", SaveAs, Some("Pin")),
    ]
}

pub struct PinView {
    path: PathBuf,
    width: f32,
    height: f32,
    zoom: f32,
    lang: Language,
    focus_handle: FocusHandle,
}

impl PinView {
    pub fn new(path: PathBuf, zoom: f32, window: &mut Window, cx: &mut App) -> Self {
        let frame = read_png_file(&path).ok();
        let width = frame.as_ref().map(|f| f.width.max(1) as f32).unwrap_or(200.0);
        let height = frame.as_ref().map(|f| f.height.max(1) as f32).unwrap_or(200.0);
        let cfg = kitty_core::config::load();
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        PinView {
            path,
            width,
            height,
            zoom,
            lang: cfg.language,
            focus_handle,
        }
    }

    fn fit_window(&self, window: &mut Window) {
        let w = (self.width * self.zoom).max(60.0);
        let h = (self.height * self.zoom).max(40.0);
        window.resize(size(px(w), px(h)));
    }

    fn dismiss(&mut self, _: &Dismiss, window: &mut Window, _cx: &mut gpui::Context<Self>) {
        window.remove_window();
    }

    fn save_as(&mut self, _: &SaveAs, _window: &mut Window, cx: &mut gpui::Context<Self>) {
        let cfg = kitty_core::config::load();
        let result = read_png_file(&self.path).and_then(|frame| {
            let store = ScreenshotStore::open_default()?;
            persist_frame_in(&store, &cfg, &frame, "screen", "pin").map(|(p, _)| p)
        });
        let msg = match result {
            Ok(path) => {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                i18n::t("pin.saved", cfg.language)
                    .replace("{name}", &name)
                    .to_string()
            }
            Err(e) => i18n::t("pin.save_failed", cfg.language)
                .replace("{msg}", &e)
                .to_string(),
        };
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(msg.clone()));
        let _ = std::process::Command::new("notify-send")
            .arg("Kitty Tools")
            .arg(msg)
            .status();
        let _ = self.lang;
    }

    fn on_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        if event.click_count >= 2 {
            window.remove_window();
            return;
        }
        let _ = cx;
        window.start_window_move();
    }

    fn on_scroll(
        &mut self,
        event: &ScrollEvent,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let dy = event.delta.pixel_delta(px(1.0)).y.as_f32();
        let factor = if dy > 0.0 { 1.1 } else { 1.0 / 1.1 };
        let next = (self.zoom * factor).clamp(0.1, 4.0);
        if (next - self.zoom).abs() > 0.001 {
            self.zoom = next;
            self.fit_window(window);
            cx.notify();
        }
    }
}

impl Focusable for PinView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl gpui::Render for PinView {
    fn render(&mut self, _window: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let _ = &self.lang;
        div()
            .id("pin-root")
            .key_context("Pin")
            .track_focus(&self.focus_handle)
            .size_full()
            .overflow_hidden()
            .cursor(CursorStyle::PointingHand)
            .shadow(style::floating_shadow())
            .child(
                img(self.path.clone())
                    .size_full()
                    .object_fit(ObjectFit::Fill),
            )
            .on_action(cx.listener(Self::dismiss))
            .on_action(cx.listener(Self::save_as))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, event: &MouseDownEvent, window, cx| {
                    view.on_down(event, window, cx);
                }),
            )
            .on_scroll(cx.listener(|view, event: &ScrollEvent, window, cx| {
                view.on_scroll(event, window, cx);
            }))
    }
}

