//! 主界面窗口（P1）：快捷入口 + 最近记录卡片 + 快捷键提示。
//!
//! 所有数据在 `new` 时查一次数据库/GSettings，渲染只读内存，不每帧查询。

use crate::dbus_server::DaemonEvent;
use crate::style::{
    self, BG, BRAND, BRAND_INK, BUTTON_BG, CARD_BG, DIVIDER, HOVER_FILL, MUTED, ON_BRAND,
    RADIUS_CARD, RADIUS_CONTROL, TEXT, TEXT_SECONDARY,
};
use gpui::prelude::*;
use gpui::{div, px, rgb, AnimationExt, Context, Window};
use kitty_core::clipboard::{ClipKind, ClipboardStore, Scope};
use kitty_core::config::Language;
use kitty_core::hotkeys;
use kitty_core::i18n;
use kitty_core::screenshot::ScreenshotStore;
use kitty_core::translate::TranslateStore;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::Sender;

/// 最近记录每张卡片显示的条数。
const RECENT_LIMIT: usize = 3;

/// 一条记录：主文本 + 次要信息。
type RecentRow = (String, String);

pub struct MainWindow {
    lang: Language,
    events: Sender<DaemonEvent>,
    clipboard: Vec<RecentRow>,
    screenshots: Vec<RecentRow>,
    translations: Vec<RecentRow>,
    shortcuts: Vec<RecentRow>,
}

impl MainWindow {
    pub fn new(
        lang: Language,
        clipboard_store: Rc<RefCell<ClipboardStore>>,
        screenshot_store: Rc<RefCell<ScreenshotStore>>,
        translate_store: Rc<RefCell<TranslateStore>>,
        events: Sender<DaemonEvent>,
    ) -> Self {
        let clipboard = recent_clipboard(&clipboard_store.borrow(), lang);
        let screenshots = recent_screenshots(&screenshot_store.borrow(), lang);
        let translations = recent_translations(&translate_store.borrow());
        MainWindow {
            lang,
            events,
            clipboard,
            screenshots,
            translations,
            shortcuts: shortcut_rows(lang),
        }
    }

    fn send(&mut self, event: DaemonEvent) {
        let _ = self.events.send(event);
    }
}

/// 剪贴板最近 3 条（`clips` 自带 `LIMIT 500`，这里只取前 3）。
fn recent_clipboard(store: &ClipboardStore, lang: Language) -> Vec<RecentRow> {
    let clips = match store.clips(Scope::All, "") {
        Ok(list) => list,
        Err(e) => {
            eprintln!("kittytools: 读取剪贴板最近记录失败: {e}");
            Vec::new()
        }
    };
    clips
        .iter()
        .take(RECENT_LIMIT)
        .map(|clip| {
            let primary = match clip.text.as_deref() {
                Some(text) if !text.trim().is_empty() => one_line(text),
                _ => match clip.kind {
                    ClipKind::Image => i18n::t("clipboard.image", lang).to_string(),
                    ClipKind::Text => String::new(),
                },
            };
            let secondary = clip
                .source_title
                .clone()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| clip.source.clone())
                .map(|s| one_line(&s))
                .unwrap_or_default();
            (primary, secondary)
        })
        .collect()
}

/// 截图最近 3 条（`list` 走 `LIMIT`，这里直接传 3）。
fn recent_screenshots(store: &ScreenshotStore, lang: Language) -> Vec<RecentRow> {
    let entries = match store.list("", RECENT_LIMIT) {
        Ok(list) => list,
        Err(e) => {
            eprintln!("kittytools: 读取截图最近记录失败: {e}");
            Vec::new()
        }
    };
    entries
        .iter()
        .take(RECENT_LIMIT)
        .map(|entry| {
            let kind = if entry.kind == "long" {
                i18n::t("screenshot.long_image", lang)
            } else {
                i18n::t("screenshot.image", lang)
            };
            let secondary = if entry.source.trim().is_empty() {
                kind.to_string()
            } else {
                format!("{kind} · {}", one_line(&entry.source))
            };
            (one_line(&entry.file_name), secondary)
        })
        .collect()
}

/// 翻译最近 3 条（`list` 自带 `LIMIT 500`，这里只取前 3）。
fn recent_translations(store: &TranslateStore) -> Vec<RecentRow> {
    let entries = match store.list("", false) {
        Ok(list) => list,
        Err(e) => {
            eprintln!("kittytools: 读取翻译最近记录失败: {e}");
            Vec::new()
        }
    };
    entries
        .iter()
        .take(RECENT_LIMIT)
        .map(|entry| (one_line(&entry.source), one_line(&entry.result)))
        .collect()
}

/// 多行文本压成单行（配合 `.truncate()`）。
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 实际生效的全局快捷键（读 GSettings，读不到用默认值），取 4 条常用动作。
fn shortcut_rows(lang: Language) -> Vec<RecentRow> {
    let items = [
        (hotkeys::KEY_LAUNCHER, "settings.hotkey.launcher", "<Super>space"),
        (hotkeys::KEY_CLIPBOARD, "settings.hotkey.clipboard", "<Super><Shift>v"),
        (hotkeys::KEY_TRANSLATE, "settings.hotkey.translate", "<Super><Shift>t"),
        (hotkeys::KEY_SCREENSHOT, "settings.hotkey.screenshot", "<Super><Shift>s"),
    ];
    items
        .iter()
        .map(|(key, label_key, fallback)| {
            let values = hotkeys::get(key).unwrap_or_else(|_| vec![fallback.to_string()]);
            let mut accels: Vec<String> = Vec::new();
            for value in &values {
                let shown = accel_to_display(value);
                if !shown.is_empty() {
                    accels.push(shown);
                }
            }
            let keys = if accels.is_empty() {
                i18n::t("settings.hotkey.not_set", lang).to_string()
            } else {
                accels.join(" / ")
            };
            (i18n::t(label_key, lang).to_string(), keys)
        })
        .collect()
}

/// GSettings 加速键（如 `<Super><Shift>v`）转显示文本（`Super+Shift+V`）。
fn accel_to_display(accel: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut rest = accel.trim();
    while let Some(start) = rest.find('<') {
        let Some(end) = rest[start..].find('>') else {
            break;
        };
        let modifier = &rest[start + 1..start + end];
        parts.push(modifier_name(modifier));
        rest = &rest[start + end + 1..];
    }
    if !rest.is_empty() {
        parts.push(key_name(rest));
    }
    parts.join("+")
}

fn modifier_name(modifier: &str) -> String {
    match modifier.to_ascii_lowercase().as_str() {
        "super" | "meta" => "Super".to_string(),
        "shift" => "Shift".to_string(),
        "ctrl" | "control" | "primary" => "Ctrl".to_string(),
        "alt" | "mod1" => "Alt".to_string(),
        other => other.to_string(),
    }
}

fn key_name(key: &str) -> String {
    let lower = key.to_ascii_lowercase();
    match lower.as_str() {
        "space" => "Space".to_string(),
        // F1..F12 这类功能键直接大写
        other
            if other.len() >= 2
                && other.starts_with('f')
                && other[1..].chars().all(|c| c.is_ascii_digit()) =>
        {
            other.to_ascii_uppercase()
        }
        other if other.chars().count() == 1 => other.to_ascii_uppercase(),
        other => other.to_string(),
    }
}

/// 快捷入口按钮：`(id, 文案, 事件, 是否主按钮)`。
fn quick_actions(lang: Language) -> Vec<(&'static str, String, DaemonEvent, bool)> {
    vec![
        (
            "main-action-launcher",
            i18n::t("settings.hotkey.launcher", lang).to_string(),
            DaemonEvent::OpenLauncher,
            true,
        ),
        (
            "main-action-clipboard",
            i18n::t("settings.tab.clipboard", lang).to_string(),
            DaemonEvent::OpenClipboard,
            false,
        ),
        (
            "main-action-translate",
            i18n::t("settings.tab.translate", lang).to_string(),
            DaemonEvent::TranslateRequested {
                text: String::new(),
            },
            false,
        ),
        (
            "main-action-screenshot-history",
            i18n::t("launcher.action.screenshot_history", lang).to_string(),
            DaemonEvent::OpenScreenshotHistory,
            false,
        ),
        (
            "main-action-settings",
            i18n::t("settings.title", lang).to_string(),
            DaemonEvent::OpenWindow,
            false,
        ),
    ]
}

fn card(title: String, rows: &[RecentRow], lang: Language) -> impl IntoElement {
    let mut body = div()
        .flex()
        .flex_col()
        .gap_2()
        .w_full()
        .min_w(px(0.0));
    if rows.is_empty() {
        body = body.child(
            div()
                .text_size(px(12.0))
                .text_color(rgb(MUTED))
                .child(i18n::t("main.empty", lang).to_string()),
        );
    } else {
        for (primary, secondary) in rows {
            let mut item = div().flex().flex_col().w_full().min_w(px(0.0));
            item = item.child(
                div()
                    .w_full()
                    .truncate()
                    .text_size(px(13.0))
                    .text_color(rgb(TEXT))
                    .child(primary.clone()),
            );
            if !secondary.is_empty() {
                item = item.child(
                    div()
                        .w_full()
                        .truncate()
                        .text_size(px(11.0))
                        .text_color(rgb(MUTED))
                        .child(secondary.clone()),
                );
            }
            body = body.child(item);
        }
    }
    div()
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .overflow_hidden()
        .p_3()
        .flex()
        .flex_col()
        .gap_2()
        .rounded(px(RADIUS_CARD))
        .bg(rgb(CARD_BG))
        .border_1()
        .border_color(rgb(DIVIDER))
        .child(
            div()
                .text_size(px(13.0))
                .text_color(rgb(TEXT_SECONDARY))
                .child(title),
        )
        .child(body)
}

impl gpui::Render for MainWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = self.lang;

        let mut actions = div().flex().flex_row().items_center().gap_2().w_full();
        for (id, label, event, primary) in quick_actions(lang) {
            let mut button = div()
                .id(id)
                .h(px(32.0))
                .px(px(14.0))
                .rounded(px(RADIUS_CONTROL))
                .flex()
                .items_center()
                .text_size(px(13.0))
                .cursor(gpui::CursorStyle::PointingHand)
                .child(label);
            if primary {
                button = button
                    .bg(rgb(BRAND))
                    .text_color(rgb(ON_BRAND))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .hover(|s| s.bg(rgb(BRAND_INK)));
            } else {
                button = button
                    .bg(rgb(BUTTON_BG))
                    .text_color(rgb(TEXT))
                    .hover(|s| s.bg(rgb(HOVER_FILL)));
            }
            actions = actions.child(button.on_click(cx.listener(
                move |view, _: &gpui::ClickEvent, _window, _cx| {
                    view.send(event.clone());
                },
            )));
        }

        let mut shortcut_rows_el = div()
            .flex()
            .flex_col()
            .gap_2()
            .w_full()
            .min_w(px(0.0));
        for (label, keys) in &self.shortcuts {
            shortcut_rows_el = shortcut_rows_el.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .w_full()
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(rgb(TEXT_SECONDARY))
                            .child(label.clone()),
                    )
                    .child(style::keycap(keys.clone(), false)),
            );
        }

        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .gap_3()
            .p(px(16.0))
            .bg(rgb(BG))
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(20.0))
                            .text_color(rgb(TEXT))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(i18n::t("app.name", lang).to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(rgb(MUTED))
                            .child(i18n::t("app.description", lang).to_string()),
                    ),
            )
            .child(actions)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_3()
                    .w_full()
                    .flex_1()
                    .min_h(px(0.0))
                    .child(card(
                        i18n::t("main.recent.clipboard", lang).to_string(),
                        &self.clipboard,
                        lang,
                    ))
                    .child(card(
                        i18n::t("main.recent.screenshot", lang).to_string(),
                        &self.screenshots,
                        lang,
                    ))
                    .child(card(
                        i18n::t("main.recent.translate", lang).to_string(),
                        &self.translations,
                        lang,
                    )),
            )
            .child(
                div()
                    .w_full()
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .rounded(px(RADIUS_CARD))
                    .bg(rgb(CARD_BG))
                    .border_1()
                    .border_color(rgb(DIVIDER))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(rgb(TEXT_SECONDARY))
                            .child(i18n::t("main.shortcuts", lang).to_string()),
                    )
                    .child(shortcut_rows_el),
            )
            .with_animation("main-window-in", style::fade_in(), |el, t| el.opacity(t))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accel_display_formats_gsettings_strings() {
        assert_eq!(accel_to_display("<Super>space"), "Super+Space");
        assert_eq!(accel_to_display("<Super><Shift>v"), "Super+Shift+V");
        assert_eq!(accel_to_display("<Control><Alt>s"), "Ctrl+Alt+S");
        assert_eq!(accel_to_display("F5"), "F5");
    }

    #[test]
    fn one_line_collapses_whitespace() {
        assert_eq!(one_line("a\n  b\tc "), "a b c");
    }
}
