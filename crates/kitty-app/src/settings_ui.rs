//! 设置窗口（GPUI）：通用 / 启动器 / 剪贴板与片段 / 关于。
//! 只暴露当前确实能生效的配置项；配置写入 `~/.config/kittytools/config.json`，
//! 全局快捷键读写 GNOME 扩展的 GSettings schema。

use crate::autostart;
use crate::dbus_server::DaemonEvent;
use crate::ext_install;
use crate::style::{
    self, BG, BRAND, BRAND_INK, BUTTON_BG, CARD_BG, DIM, DIVIDER, ERROR, FIELD_BORDER, HOVER_FILL,
    INPUT_BG, MUTED, ON_BRAND, SELECTION_BG, SEG_BG, SEG_HOVER, SIDEBAR_ACTIVE, SIDEBAR_BG, SIDEBAR_HOVER,
    SUCCESS, SWITCH_OFF, TEXT, TEXT_SECONDARY,
};
use gpui::prelude::*;
use gpui::{
    actions, div, fill, hsla, point, px, relative, rgb, size, AnimationExt, AnyElement, App, Bounds,
    BoxShadow, ClipboardItem, Context, CursorStyle, Div, Element, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, FocusHandle, Focusable, FontWeight, GlobalElementId, InspectorElementId,
    KeyBinding, KeyDownEvent, LayoutId, MouseButton, MouseDownEvent, Pixels, Point, ShapedLine,
    SharedString, Stateful, Style, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window,
};
use kitty_core::clipboard::ClipboardStore;
use kitty_core::config::{self, Config, CustomEngine, Language};
use kitty_core::dbus;
use kitty_core::hotkeys;
use kitty_core::i18n;
use kitty_core::translate::Lang;
use kitty_core::storage;
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::mpsc::{self, Sender};

actions!(
    settings,
    [
        Dismiss,
        Enter,
        Backspace,
        Delete,
        Left,
        Right,
        Home,
        End,
        SelectAll,
        Paste,
        Copy,
        Cut,
        FocusSearch,
    ]
);

/// 注册设置窗口需要的按键绑定（键盘上下文 `Settings`）。
pub fn bindings() -> Vec<KeyBinding> {
    // 录制快捷键时上下文是 `Settings Recording`，上述编辑绑定必须让位给录制逻辑。
    vec![
        KeyBinding::new("escape", Dismiss, Some("Settings && !Recording")),
        KeyBinding::new("enter", Enter, Some("Settings && !Recording")),
        KeyBinding::new("backspace", Backspace, Some("Settings && !Recording")),
        KeyBinding::new("delete", Delete, Some("Settings && !Recording")),
        KeyBinding::new("left", Left, Some("Settings && !Recording")),
        KeyBinding::new("right", Right, Some("Settings && !Recording")),
        KeyBinding::new("home", Home, Some("Settings && !Recording")),
        KeyBinding::new("end", End, Some("Settings && !Recording")),
        KeyBinding::new("ctrl-a", SelectAll, Some("Settings && !Recording")),
        KeyBinding::new("ctrl-v", Paste, Some("Settings && !Recording")),
        KeyBinding::new("ctrl-c", Copy, Some("Settings && !Recording")),
        KeyBinding::new("ctrl-x", Cut, Some("Settings && !Recording")),
        KeyBinding::new("ctrl-f", FocusSearch, Some("Settings && !Recording")),
    ]
}

fn is_hotkey_field(field: FieldId) -> bool {
    matches!(
        field,
        FieldId::HotkeyLauncher
            | FieldId::HotkeyClipboard
            | FieldId::HotkeyTranslate
            | FieldId::HotkeyTranslatePanel
            | FieldId::HotkeyScreenshot
            | FieldId::HotkeyLongScreenshot
            | FieldId::HotkeyOcr
    )
}

fn other_lang(lang: Lang) -> Lang {
    match lang {
        Lang::ZhHans => Lang::En,
        Lang::En => Lang::ZhHans,
    }
}

/// 把 GPUI 的按键名转成 GTK/GNOME 加速键可接受的 keysym 名。
fn gtk_key_name(key: &str) -> Option<String> {
    let lower = key.to_ascii_lowercase();
    let mapped = match lower.as_str() {
        "enter" | "return" => "Return",
        "escape" | "esc" => "Escape",
        "backspace" => "BackSpace",
        "delete" | "del" => "Delete",
        "tab" => "Tab",
        "space" | " " => "space",
        "left" => "Left",
        "right" => "Right",
        "up" => "Up",
        "down" => "Down",
        "home" => "Home",
        "end" => "End",
        "insert" => "Insert",
        "pageup" => "Page_Up",
        "pagedown" => "Page_Down",
        "print" => "Print",
        "menu" => "Menu",
        "pause" => "Pause",
        "," | "comma" => "comma",
        "." | "period" => "period",
        "/" | "slash" => "slash",
        ";" | "semicolon" => "semicolon",
        "'" | "apostrophe" => "apostrophe",
        "[" | "bracketleft" => "bracketleft",
        "]" | "bracketright" => "bracketright",
        "\\" | "backslash" => "backslash",
        "`" | "grave" => "grave",
        "-" | "minus" => "minus",
        "=" | "equal" => "equal",
        "!" | "exclam" => "exclam",
        "\"" | "quotedbl" => "quotedbl",
        "#" | "numbersign" => "numbersign",
        "$" | "dollar" => "dollar",
        "%" | "percent" => "percent",
        "&" | "ampersand" => "ampersand",
        "(" | "parenleft" => "parenleft",
        ")" | "parenright" => "parenright",
        "*" | "asterisk" => "asterisk",
        "+" | "plus" => "plus",
        ":" | "colon" => "colon",
        "<" | "less" => "less",
        ">" | "greater" => "greater",
        "?" | "question" => "question",
        "@" | "at" => "at",
        "^" | "asciicircum" => "asciicircum",
        "_" | "underscore" => "underscore",
        "{" | "braceleft" => "braceleft",
        "}" | "braceright" => "braceright",
        "|" | "bar" => "bar",
        "~" | "asciitilde" => "asciitilde",
        "shift" | "control" | "ctrl" | "alt" | "super" | "meta" | "cmd" | "platform"
        | "function" | "fn" => return None,
        _ => {
            let is_function_key = lower.len() >= 2
                && lower.starts_with('f')
                && lower[1..].chars().all(|c| c.is_ascii_digit());
            if is_function_key {
                return Some(lower.to_ascii_uppercase());
            }
            if key.chars().count() == 1 && key.chars().all(|c| c.is_ascii_alphanumeric()) {
                return Some(lower);
            }
            if !lower.is_empty()
                && lower
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                return Some(lower);
            }
            return None;
        }
    };
    Some(mapped.to_string())
}

fn shortcut_from_parts(
    key: &str,
    control: bool,
    alt: bool,
    shift: bool,
    platform: bool,
) -> Option<String> {
    let key_name = gtk_key_name(key)?;
    let is_function_key = key_name.len() >= 2
        && key_name.starts_with('F')
        && key_name[1..].chars().all(|c| c.is_ascii_digit());
    if !(control || alt || shift || platform) && !is_function_key {
        return None;
    }
    let mut out = String::new();
    if platform {
        out.push_str("<Super>");
    }
    if control {
        out.push_str("<Control>");
    }
    if alt {
        out.push_str("<Alt>");
    }
    if shift {
        out.push_str("<Shift>");
    }
    out.push_str(&key_name);
    Some(out)
}

// 浅色 macOS 系统设置风格配色，统一取设计系统令牌（`crate::style`）。

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    General,
    Launcher,
    Clipboard,
    Translate,
    Screenshot,
    Help,
    About,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FieldId {
    HotkeyLauncher,
    HotkeyClipboard,
    HotkeyTranslate,
    HotkeyTranslatePanel,
    HotkeyScreenshot,
    HotkeyLongScreenshot,
    HotkeyOcr,
    ScreenshotDir,
    ExcludedInput,
    EngineName,
    EngineKeyword,
    EngineUrl,
    Search,
}

#[derive(Debug, Clone, Default)]
struct InputState {
    content: String,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
}

impl InputState {
    fn set(&mut self, text: String) {
        let end = text.len();
        self.content = text;
        self.selected_range = end..end;
        self.selection_reversed = false;
        self.marked_range = None;
    }
    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }
    fn previous_boundary(&self, offset: usize) -> usize {
        self.content[..offset]
            .char_indices()
            .next_back()
            .map(|(i, _)| i)
            .unwrap_or(0)
    }
    fn next_boundary(&self, offset: usize) -> usize {
        match self.content[offset..].chars().next() {
            Some(c) => offset + c.len_utf8(),
            None => self.content.len(),
        }
    }
    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;
        for ch in self.content.chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }
        utf8_offset
    }
    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;
        for ch in self.content.chars() {
            if utf8_count >= offset {
                break;
            }
            utf8_count += ch.len_utf8();
            utf16_offset += ch.len_utf16();
        }
        utf16_offset
    }
    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }
    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range_utf16.start)..self.offset_from_utf16(range_utf16.end)
    }
    fn replace(&mut self, range: Range<usize>, new_text: &str) -> usize {
        self.content = format!(
            "{}{}{}",
            &self.content[..range.start],
            new_text,
            &self.content[range.end..]
        );
        let caret = range.start + new_text.len();
        self.selected_range = caret..caret;
        self.selection_reversed = false;
        self.marked_range = None;
        caret
    }
}

pub struct SettingsView {
    config: Config,
    shared_config: Rc<RefCell<Config>>,
    store: Rc<RefCell<ClipboardStore>>,
    events: Sender<DaemonEvent>,
    focus_handle: FocusHandle,
    tab: SettingsTab,
    active_field: Option<FieldId>,
    hotkey_launcher: InputState,
    hotkey_clipboard: InputState,
    hotkey_translate: InputState,
    hotkey_translate_panel: InputState,
    hotkey_screenshot: InputState,
    hotkey_long_screenshot: InputState,
    hotkey_ocr: InputState,
    screenshot_dir: InputState,
    dir_choosing: bool,
    excluded_input: InputState,
    engine_name: InputState,
    engine_keyword: InputState,
    engine_url: InputState,
    search: InputState,
    status: Option<String>,
    status_is_error: bool,
    ext_running: bool,
    ext_status: Option<String>,
    last_layout: Option<ShapedLine>,
    last_bounds: Option<Bounds<Pixels>>,
}

impl SettingsView {
    pub fn new(
        shared_config: Rc<RefCell<Config>>,
        store: Rc<RefCell<ClipboardStore>>,
        events: Sender<DaemonEvent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let config = shared_config.borrow().clone();
        let focus_handle = cx.focus_handle();
        cx.observe_window_activation(window, |_view, window, cx| {
            if window.is_window_active() {
                crate::ime::switch_english_after_focus(cx);
            }
        })
        .detach();
        window.focus(&focus_handle, cx);
        let launcher_values = hotkeys::get(hotkeys::KEY_LAUNCHER)
            .unwrap_or_else(|_| vec!["<Super>space".to_string()]);
        let clipboard_values = hotkeys::get(hotkeys::KEY_CLIPBOARD)
            .unwrap_or_else(|_| vec!["<Super><Shift>v".to_string()]);
        let mut hotkey_launcher = InputState::default();
        hotkey_launcher.set(launcher_values.join(", "));
        let mut hotkey_clipboard = InputState::default();
        hotkey_clipboard.set(clipboard_values.join(", "));
        let translate_values = hotkeys::get(hotkeys::KEY_TRANSLATE)
            .unwrap_or_else(|_| vec!["<Super><Shift>t".to_string()]);
        let mut hotkey_translate = InputState::default();
        hotkey_translate.set(translate_values.join(", "));
        let translate_panel_values = hotkeys::get(hotkeys::KEY_TRANSLATE_PANEL)
            .unwrap_or_else(|_| vec!["<Super><Shift>i".to_string()]);
        let mut hotkey_translate_panel = InputState::default();
        hotkey_translate_panel.set(translate_panel_values.join(", "));
        let screenshot_values = hotkeys::get(hotkeys::KEY_SCREENSHOT)
            .unwrap_or_else(|_| vec!["<Super><Shift>s".to_string()]);
        let mut hotkey_screenshot = InputState::default();
        hotkey_screenshot.set(screenshot_values.join(", "));
        let longshot_values = hotkeys::get(hotkeys::KEY_LONG_SCREENSHOT)
            .unwrap_or_else(|_| vec!["<Super><Shift>l".to_string()]);
        let mut hotkey_long_screenshot = InputState::default();
        hotkey_long_screenshot.set(longshot_values.join(", "));
        let ocr_values = hotkeys::get(hotkeys::KEY_OCR)
            .unwrap_or_else(|_| vec!["<Super><Shift>o".to_string()]);
        let mut hotkey_ocr = InputState::default();
        hotkey_ocr.set(ocr_values.join(", "));
        let mut screenshot_dir = InputState::default();
        screenshot_dir.set(config.screenshot.save_dir.clone());
        SettingsView {
            config,
            shared_config,
            store,
            events,
            focus_handle,
            tab: SettingsTab::General,
            active_field: None,
            hotkey_launcher,
            hotkey_clipboard,
            hotkey_translate,
            hotkey_translate_panel,
            hotkey_screenshot,
            hotkey_long_screenshot,
            hotkey_ocr,
            screenshot_dir,
            dir_choosing: false,
            excluded_input: InputState::default(),
            engine_name: InputState::default(),
            engine_keyword: InputState::default(),
            engine_url: InputState::default(),
            search: InputState::default(),
            status: None,
            status_is_error: false,
            ext_running: false,
            ext_status: None,
            last_layout: None,
            last_bounds: None,
        }
    }

    fn lang(&self) -> Language {
        self.config.language
    }

    fn info(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.status = Some(message.into());
        self.status_is_error = false;
        cx.notify();
    }

    fn fail(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.status = Some(message.into());
        self.status_is_error = true;
        cx.notify();
    }

    fn persist(&mut self, cx: &mut Context<Self>) -> bool {
        match config::save(&self.config) {
            Ok(()) => {
                *self.shared_config.borrow_mut() = self.config.clone();
                true
            }
            Err(e) => {
                let lang = self.lang();
                self.fail(
                    format!("{}: {e}", i18n::t("settings.save_failed", lang)),
                    cx,
                );
                false
            }
        }
    }

    fn set_tab(&mut self, tab: SettingsTab, window: &mut Window, cx: &mut Context<Self>) {
        self.tab = tab;
        self.active_field = None;
        self.status = None;
        self.status_is_error = false;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn state(&self, field: FieldId) -> &InputState {
        match field {
            FieldId::HotkeyLauncher => &self.hotkey_launcher,
            FieldId::HotkeyClipboard => &self.hotkey_clipboard,
            FieldId::HotkeyTranslate => &self.hotkey_translate,
            FieldId::HotkeyTranslatePanel => &self.hotkey_translate_panel,
            FieldId::HotkeyScreenshot => &self.hotkey_screenshot,
            FieldId::HotkeyLongScreenshot => &self.hotkey_long_screenshot,
            FieldId::HotkeyOcr => &self.hotkey_ocr,
            FieldId::ScreenshotDir => &self.screenshot_dir,
            FieldId::ExcludedInput => &self.excluded_input,
            FieldId::EngineName => &self.engine_name,
            FieldId::EngineKeyword => &self.engine_keyword,
            FieldId::EngineUrl => &self.engine_url,
            FieldId::Search => &self.search,
        }
    }

    fn state_mut(&mut self, field: FieldId) -> &mut InputState {
        match field {
            FieldId::HotkeyLauncher => &mut self.hotkey_launcher,
            FieldId::HotkeyClipboard => &mut self.hotkey_clipboard,
            FieldId::HotkeyTranslate => &mut self.hotkey_translate,
            FieldId::HotkeyTranslatePanel => &mut self.hotkey_translate_panel,
            FieldId::HotkeyScreenshot => &mut self.hotkey_screenshot,
            FieldId::HotkeyLongScreenshot => &mut self.hotkey_long_screenshot,
            FieldId::HotkeyOcr => &mut self.hotkey_ocr,
            FieldId::ScreenshotDir => &mut self.screenshot_dir,
            FieldId::ExcludedInput => &mut self.excluded_input,
            FieldId::EngineName => &mut self.engine_name,
            FieldId::EngineKeyword => &mut self.engine_keyword,
            FieldId::EngineUrl => &mut self.engine_url,
            FieldId::Search => &mut self.search,
        }
    }

    fn active_state(&self) -> Option<&InputState> {
        self.active_field.map(|field| self.state(field))
    }

    fn active_state_mut(&mut self) -> Option<&mut InputState> {
        let field = self.active_field?;
        Some(self.state_mut(field))
    }

    fn input_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.status = None;
        self.status_is_error = false;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn on_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(field) = self.active_field else {
            return;
        };
        if !is_hotkey_field(field) {
            return;
        }
        cx.stop_propagation();
        if event.is_held {
            return;
        }
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        if key.eq_ignore_ascii_case("escape") && !mods.modified() {
            self.active_field = None;
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
            return;
        }
        let Some(shortcut) = shortcut_from_parts(
            key,
            mods.control,
            mods.alt,
            mods.shift,
            mods.platform,
        ) else {
            return;
        };
        self.state_mut(field).set(shortcut);
        self.active_field = None;
        window.notify_text_input_changed(&self.focus_handle);
        let gsetting_key = match field {
            FieldId::HotkeyLauncher => hotkeys::KEY_LAUNCHER,
            FieldId::HotkeyClipboard => hotkeys::KEY_CLIPBOARD,
            FieldId::HotkeyTranslate => hotkeys::KEY_TRANSLATE,
            FieldId::HotkeyTranslatePanel => hotkeys::KEY_TRANSLATE_PANEL,
            FieldId::HotkeyScreenshot => hotkeys::KEY_SCREENSHOT,
            FieldId::HotkeyLongScreenshot => hotkeys::KEY_LONG_SCREENSHOT,
            FieldId::HotkeyOcr => hotkeys::KEY_OCR,
            _ => return,
        };
        self.apply_hotkey(gsetting_key, field, cx);
    }

    fn on_background_down(
        &mut self,
        _: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_field = None;
        window.focus(&self.focus_handle, cx);
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn on_field_down(
        &mut self,
        field: FieldId,
        _: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_field = Some(field);
        window.focus(&self.focus_handle, cx);
        window.notify_text_input_changed(&self.focus_handle);
        cx.stop_propagation();
        cx.notify();
    }

    fn move_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        if let Some(st) = self.active_state_mut() {
            st.selected_range = offset..offset;
            st.selection_reversed = false;
        }
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        let Some(st) = self.active_state() else {
            return;
        };
        let target = if st.selected_range.is_empty() {
            st.previous_boundary(st.cursor_offset())
        } else {
            st.selected_range.start
        };
        self.move_to(target, window, cx);
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        let Some(st) = self.active_state() else {
            return;
        };
        let target = if st.selected_range.is_empty() {
            st.next_boundary(st.selected_range.end)
        } else {
            st.selected_range.end
        };
        self.move_to(target, window, cx);
    }

    fn home(&mut self, _: &Home, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_field.is_some() {
            self.move_to(0, window, cx);
        }
    }

    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(st) = self.active_state() {
            let end = st.content.len();
            self.move_to(end, window, cx);
        }
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(st) = self.active_state_mut() {
            let end = st.content.len();
            st.selected_range = 0..end;
            st.selection_reversed = false;
        }
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        let Some(st) = self.active_state_mut() else {
            return;
        };
        if st.selected_range.is_empty() {
            let cur = st.cursor_offset();
            let prev = st.previous_boundary(cur);
            if prev == cur {
                window.play_system_bell();
                return;
            }
            st.selected_range = prev..cur;
            st.selection_reversed = false;
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        let Some(st) = self.active_state_mut() else {
            return;
        };
        if st.selected_range.is_empty() {
            let cur = st.cursor_offset();
            let next = st.next_boundary(cur);
            if next == cur {
                window.play_system_bell();
                return;
            }
            st.selected_range = cur..next;
            st.selection_reversed = false;
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_field.is_none() {
            return;
        }
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let text = text.replace(['\n', '\r'], " ");
            self.replace_text_in_range(None, &text, window, cx);
        }
    }

    fn copy(&mut self, _: &Copy, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(st) = self.active_state() else {
            return;
        };
        if !st.selected_range.is_empty() {
            let text = st.content[st.selected_range.clone()].to_string();
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        let Some(st) = self.active_state() else {
            return;
        };
        if st.selected_range.is_empty() {
            return;
        }
        let text = st.content[st.selected_range.clone()].to_string();
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.replace_text_in_range(None, "", window, cx);
    }

    fn dismiss(&mut self, _: &Dismiss, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_field == Some(FieldId::Search) {
            self.search.set(String::new());
            self.active_field = None;
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
            return;
        }
        window.remove_window();
    }

    fn focus_search(&mut self, _: &FocusSearch, window: &mut Window, cx: &mut Context<Self>) {
        self.active_field = Some(FieldId::Search);
        window.focus(&self.focus_handle, cx);
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn enter(&mut self, _: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        match self.active_field {
            Some(FieldId::HotkeyLauncher) => {
                self.apply_hotkey(hotkeys::KEY_LAUNCHER, FieldId::HotkeyLauncher, cx)
            }
            Some(FieldId::HotkeyClipboard) => {
                self.apply_hotkey(hotkeys::KEY_CLIPBOARD, FieldId::HotkeyClipboard, cx)
            }
            Some(FieldId::HotkeyTranslate) => {
                self.apply_hotkey(hotkeys::KEY_TRANSLATE, FieldId::HotkeyTranslate, cx)
            }
            Some(FieldId::HotkeyTranslatePanel) => self.apply_hotkey(
                hotkeys::KEY_TRANSLATE_PANEL,
                FieldId::HotkeyTranslatePanel,
                cx,
            ),
            Some(FieldId::HotkeyScreenshot) => {
                self.apply_hotkey(hotkeys::KEY_SCREENSHOT, FieldId::HotkeyScreenshot, cx)
            }
            Some(FieldId::HotkeyLongScreenshot) => self.apply_hotkey(
                hotkeys::KEY_LONG_SCREENSHOT,
                FieldId::HotkeyLongScreenshot,
                cx,
            ),
            Some(FieldId::HotkeyOcr) => {
                self.apply_hotkey(hotkeys::KEY_OCR, FieldId::HotkeyOcr, cx)
            }
            Some(FieldId::ScreenshotDir) => self.apply_screenshot_dir(cx),
            Some(FieldId::ExcludedInput) => self.add_excluded_app(window, cx),
            Some(FieldId::EngineName) | Some(FieldId::EngineKeyword) | Some(FieldId::EngineUrl) => {
                self.add_engine(window, cx)
            }
            // 搜索框回车不提交配置。
            Some(FieldId::Search) => {}
            None => {}
        }
    }

    // —— 配置修改动作 ——

    fn set_language(&mut self, lang: Language, cx: &mut Context<Self>) {
        if self.config.language == lang {
            return;
        }
        self.config.language = lang;
        if self.persist(cx) {
            let msg = i18n::t("settings.saved", lang).to_string();
            self.info(msg, cx);
        }
    }

    fn set_autostart(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.config.autostart == enabled {
            return;
        }
        let result = if enabled {
            autostart::enable()
        } else {
            autostart::disable()
        };
        let lang = self.lang();
        match result {
            Ok(()) => {
                self.config.autostart = enabled;
                *self.shared_config.borrow_mut() = self.config.clone();
                let msg = i18n::t("settings.saved", lang).to_string();
                self.info(msg, cx);
            }
            Err(e) => {
                let msg = format!("{}: {e}", i18n::t("settings.autostart.failed", lang));
                self.fail(msg, cx);
            }
        }
    }

    fn apply_hotkey(&mut self, key: &str, field: FieldId, cx: &mut Context<Self>) {
        let values = hotkeys::split_list(&self.state(field).content);
        let lang = self.lang();
        match hotkeys::set(key, &values) {
            Ok(()) => {
                let msg = i18n::t("settings.hotkey.applied", lang).to_string();
                self.info(msg, cx);
            }
            Err(e) => {
                let msg = format!("{}: {e}", i18n::t("settings.hotkey.failed", lang));
                self.fail(msg, cx);
            }
        }
    }

    fn apply_screenshot_dir(&mut self, cx: &mut Context<Self>) {
        let lang = self.lang();
        let raw = self.screenshot_dir.content.trim().to_string();
        let normalized = if raw.is_empty() {
            String::new()
        } else {
            match crate::screenshot_ui::validate_save_dir(&raw) {
                Ok(dir) => dir.to_string_lossy().to_string(),
                Err(e) => {
                    let msg = format!(
                        "{}: {e}",
                        i18n::t("settings.screenshot.dir.invalid", lang)
                    );
                    self.fail(msg, cx);
                    return;
                }
            }
        };
        if self.config.screenshot.save_dir == normalized {
            let msg = i18n::t("settings.screenshot.dir.applied", lang).to_string();
            self.info(msg, cx);
            return;
        }
        self.config.screenshot.save_dir = normalized.clone();
        self.screenshot_dir.set(normalized);
        if self.persist(cx) {
            let msg = i18n::t("settings.screenshot.dir.applied", lang).to_string();
            self.info(msg, cx);
        }
    }

    fn reset_screenshot_dir(&mut self, cx: &mut Context<Self>) {
        self.screenshot_dir.set(String::new());
        if self.config.screenshot.save_dir.is_empty() {
            cx.notify();
            return;
        }
        self.config.screenshot.save_dir.clear();
        if self.persist(cx) {
            let lang = self.lang();
            let msg = i18n::t("settings.screenshot.dir.applied", lang).to_string();
            self.info(msg, cx);
        }
    }

    fn choose_screenshot_dir(&mut self, cx: &mut Context<Self>) {
        if self.dir_choosing {
            return;
        }
        self.dir_choosing = true;
        let lang = self.lang();
        let title = i18n::t("settings.screenshot.dir.choose", lang).to_string();
        let pending = i18n::t("settings.screenshot.dir.choosing", lang).to_string();
        self.info(pending, cx);
        let (tx, rx) = mpsc::channel::<Result<Option<std::path::PathBuf>, String>>();
        std::thread::spawn(move || {
            let _ = tx.send(crate::portal::pick_folder(&title));
        });
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(100))
                .await;
            match rx.try_recv() {
                Ok(result) => {
                    let _ = this.update(cx, |view, cx| {
                        view.dir_choosing = false;
                        match result {
                            Ok(Some(path)) => {
                                view.screenshot_dir
                                    .set(path.to_string_lossy().to_string());
                                view.apply_screenshot_dir(cx);
                            }
                            Ok(None) => {
                                view.status = None;
                                cx.notify();
                            }
                            Err(e) => {
                                let lang = view.lang();
                                let msg = format!(
                                    "{}: {e}",
                                    i18n::t("settings.screenshot.dir.choose_failed", lang)
                                );
                                view.fail(msg, cx);
                            }
                        }
                    });
                    break;
                }
                Err(mpsc::TryRecvError::Empty) => continue,
                Err(mpsc::TryRecvError::Disconnected) => {
                    let _ = this.update(cx, |view, cx| {
                        view.dir_choosing = false;
                        cx.notify();
                    });
                    break;
                }
            }
        })
        .detach();
    }

    fn set_panel_width(&mut self, width: u32, cx: &mut Context<Self>) {
        if (self.config.launcher.panel_width - width as f64).abs() < 0.5 {
            return;
        }
        self.config.launcher.panel_width = width as f64;
        if self.persist(cx) {
            let msg = i18n::t("settings.saved", self.lang()).to_string();
            self.info(msg, cx);
        }
    }

    fn set_panel_position(&mut self, position: &str, cx: &mut Context<Self>) {
        if self.config.launcher.panel_position == position {
            return;
        }
        self.config.launcher.panel_position = position.to_string();
        if self.persist(cx) {
            let msg = i18n::t("settings.saved", self.lang()).to_string();
            self.info(msg, cx);
        }
    }

    fn add_engine(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.engine_name.content.trim().to_string();
        let keyword = self.engine_keyword.content.trim().to_string();
        let url_template = self.engine_url.content.trim().to_string();
        let lang = self.lang();
        if name.is_empty() || keyword.is_empty() || url_template.is_empty() {
            let msg = i18n::t("settings.launcher.engine.invalid", lang).to_string();
            self.fail(msg, cx);
            return;
        }
        if self
            .config
            .launcher
            .web_search_engines
            .iter()
            .any(|e| e.keyword.eq_ignore_ascii_case(&keyword))
        {
            let msg = i18n::t("settings.launcher.engine.duplicate", lang).to_string();
            self.fail(msg, cx);
            return;
        }
        let mut serial = kitty_core::launcher::now() as u64;
        let id = loop {
            let candidate = format!("custom-{serial}");
            if !self
                .config
                .launcher
                .web_search_engines
                .iter()
                .any(|e| e.id == candidate)
            {
                break candidate;
            }
            serial += 1;
        };
        self.config
            .launcher
            .web_search_engines
            .push(CustomEngine {
                id,
                name,
                keyword,
                url_template,
            });
        if self.persist(cx) {
            self.engine_name.set(String::new());
            self.engine_keyword.set(String::new());
            self.engine_url.set(String::new());
            self.active_field = None;
            window.notify_text_input_changed(&self.focus_handle);
            let msg = i18n::t("settings.launcher.engine.added", lang).to_string();
            self.info(msg, cx);
        }
    }

    fn remove_engine(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.config.launcher.web_search_engines.len() {
            return;
        }
        self.config.launcher.web_search_engines.remove(index);
        if self.persist(cx) {
            let msg = i18n::t("settings.launcher.engine.removed", self.lang()).to_string();
            self.info(msg, cx);
        }
    }

    fn set_retention(&mut self, days: u32, cx: &mut Context<Self>) {
        if self.config.clipboard.retention_days == days {
            return;
        }
        self.config.clipboard.retention_days = days;
        if self.persist(cx) {
            let now = kitty_core::launcher::now();
            let _ = self.store.borrow_mut().enforce_retention(now, days);
            let msg = i18n::t("settings.saved", self.lang()).to_string();
            self.info(msg, cx);
        }
    }

    fn set_show_preview(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.config.clipboard.show_preview == on {
            return;
        }
        self.config.clipboard.show_preview = on;
        if self.persist(cx) {
            let msg = i18n::t("settings.saved", self.lang()).to_string();
            self.info(msg, cx);
        }
    }

    fn set_translate_first(&mut self, value: Lang, cx: &mut Context<Self>) {
        if self.config.translate.first_lang == value {
            return;
        }
        self.config.translate.first_lang = value;
        // 两个语言不能相同，自动对调第二语言。
        if self.config.translate.second_lang == value {
            self.config.translate.second_lang = other_lang(value);
        }
        if self.persist(cx) {
            let msg = i18n::t("settings.saved", self.lang()).to_string();
            self.info(msg, cx);
        }
    }

    fn set_translate_second(&mut self, value: Lang, cx: &mut Context<Self>) {
        if self.config.translate.second_lang == value {
            return;
        }
        self.config.translate.second_lang = value;
        if self.config.translate.first_lang == value {
            self.config.translate.first_lang = other_lang(value);
        }
        if self.persist(cx) {
            let msg = i18n::t("settings.saved", self.lang()).to_string();
            self.info(msg, cx);
        }
    }

    fn set_translate_source(&mut self, value: Option<Lang>, cx: &mut Context<Self>) {
        if self.config.translate.source_lang == value {
            return;
        }
        self.config.translate.source_lang = value;
        if self.persist(cx) {
            let msg = i18n::t("settings.saved", self.lang()).to_string();
            self.info(msg, cx);
        }
    }

    fn set_translate_target(&mut self, value: Option<Lang>, cx: &mut Context<Self>) {
        if self.config.translate.target_lang == value {
            return;
        }
        self.config.translate.target_lang = value;
        if self.persist(cx) {
            let msg = i18n::t("settings.saved", self.lang()).to_string();
            self.info(msg, cx);
        }
    }

    fn toggle_translate_service(&mut self, id: &str, cx: &mut Context<Self>) {
        let enabled = self
            .config
            .translate
            .enabled_services
            .iter()
            .any(|s| s == id);
        if enabled {
            if self.config.translate.enabled_services.len() <= 1 {
                let lang = self.lang();
                let msg = i18n::t("settings.translate.need_service", lang).to_string();
                self.fail(msg, cx);
                return;
            }
            self.config
                .translate
                .enabled_services
                .retain(|s| s != id);
        } else {
            // 保持统一顺序：Microsoft → 哔哩哔哩 → 有道。
            let mut next: Vec<String> = kitty_core::translate::ALL_SERVICES
                .iter()
                .filter(|s| {
                    **s == id
                        || self
                            .config
                            .translate
                            .enabled_services
                            .iter()
                            .any(|x| x == *s)
                })
                .map(|s| s.to_string())
                .collect();
            next.dedup();
            self.config.translate.enabled_services = next;
        }
        if self.persist(cx) {
            let msg = i18n::t("settings.saved", self.lang()).to_string();
            self.info(msg, cx);
        }
    }

    fn set_copy_to_translate(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.config.translate.copy_to_translate == enabled {
            return;
        }
        self.config.translate.copy_to_translate = enabled;
        if self.persist(cx) {
            let msg = i18n::t("settings.saved", self.lang()).to_string();
            self.info(msg, cx);
        }
    }

    fn set_translate_panel_width(&mut self, width: u32, cx: &mut Context<Self>) {
        if (self.config.translate.panel_width - width as f64).abs() < 0.5 {
            return;
        }
        self.config.translate.panel_width = width as f64;
        if self.persist(cx) {
            let msg = i18n::t("settings.saved", self.lang()).to_string();
            self.info(msg, cx);
        }
    }

    fn set_translate_font_size(&mut self, size: u32, cx: &mut Context<Self>) {
        if (self.config.translate.font_size - size as f64).abs() < 0.5 {
            return;
        }
        self.config.translate.font_size = size as f64;
        if self.persist(cx) {
            let msg = i18n::t("settings.saved", self.lang()).to_string();
            self.info(msg, cx);
        }
    }

    fn cleanup_retention(&mut self, cx: &mut Context<Self>) {
        let now = kitty_core::launcher::now();
        let days = self.config.clipboard.retention_days;
        let lang = self.lang();
        let result = { self.store.borrow_mut().enforce_retention(now, days) };
        match result {
            Ok(count) => {
                let msg = i18n::t("settings.clipboard.cleaned", lang)
                    .replace("{count}", &count.to_string());
                self.info(msg, cx);
            }
            Err(e) => {
                let msg = format!("{}: {e}", i18n::t("settings.clipboard.cleanup.failed", lang));
                self.fail(msg, cx);
            }
        }
    }

    fn add_excluded_app(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.excluded_input.content.trim().to_string();
        if value.is_empty() {
            return;
        }
        let lang = self.lang();
        if self
            .config
            .clipboard
            .excluded_apps
            .iter()
            .any(|a| a.eq_ignore_ascii_case(&value))
        {
            let msg = i18n::t("settings.clipboard.excluded.exists", lang).to_string();
            self.fail(msg, cx);
            return;
        }
        self.config.clipboard.excluded_apps.push(value);
        if self.persist(cx) {
            self.excluded_input.set(String::new());
            self.active_field = None;
            window.notify_text_input_changed(&self.focus_handle);
            let msg = i18n::t("settings.clipboard.excluded.added", lang).to_string();
            self.info(msg, cx);
        }
    }

    fn remove_excluded_app(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.config.clipboard.excluded_apps.len() {
            return;
        }
        self.config.clipboard.excluded_apps.remove(index);
        if self.persist(cx) {
            let msg = i18n::t("settings.clipboard.excluded.removed", self.lang()).to_string();
            self.info(msg, cx);
        }
    }

    fn install_extension(
        &mut self,
        _: &gpui::ClickEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.ext_running {
            return;
        }
        self.ext_running = true;
        self.ext_status = Some(i18n::t("settings.extension.installing", self.lang()).to_string());
        cx.notify();
        let task = cx.background_executor().spawn(async move { ext_install::install() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |view, cx| {
                view.ext_running = false;
                let lang = view.lang();
                view.ext_status = Some(match result {
                    Ok(note) => format!("{}\n{note}", i18n::t("settings.extension.done", lang)),
                    Err(e) => format!("{}: {e}", i18n::t("settings.extension.failed", lang)),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn quit_app(&mut self, _: &gpui::ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let _ = self.events.send(DaemonEvent::Quit);
        cx.quit();
    }

    fn on_traffic_close(
        &mut self,
        _: &gpui::ClickEvent,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        window.remove_window();
    }

    fn on_traffic_minimize(
        &mut self,
        _: &gpui::ClickEvent,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        window.minimize_window();
    }

    fn on_traffic_zoom(
        &mut self,
        _: &gpui::ClickEvent,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        window.zoom_window();
    }

    fn on_titlebar_down(
        &mut self,
        _: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.start_window_move();
        cx.stop_propagation();
    }

    // —— 绘制辅助 ——

    fn card(&self) -> Div {
        div()
            .p_4()
            .rounded(px(style::RADIUS_CARD))
            .bg(rgb(CARD_BG))
            .border_1()
            .border_color(rgb(DIVIDER))
            .shadow(vec![BoxShadow::new(
                px(0.0),
                px(1.0),
                hsla(0.0, 0.0, 0.0, 0.05),
            )
            .blur_radius(px(2.0))])
            .flex()
            .flex_col()
            .gap_3()
            .w_full()
    }

    fn row_card(&self) -> Div {
        div()
            .rounded(px(style::RADIUS_CARD))
            .bg(rgb(CARD_BG))
            .border_1()
            .border_color(rgb(DIVIDER))
            .shadow(vec![BoxShadow::new(
                px(0.0),
                px(1.0),
                hsla(0.0, 0.0, 0.0, 0.05),
            )
            .blur_radius(px(2.0))])
            .flex()
            .flex_col()
            .overflow_hidden()
            .w_full()
    }

    fn section_title(&self, key: &'static str, lang: Language) -> Div {
        div()
            .text_size(px(13.0))
            .font_weight(FontWeight::BOLD)
            .text_color(rgb(TEXT))
            .child(i18n::t(key, lang))
    }

    fn hint_text(&self, text: impl Into<SharedString>) -> Div {
        div()
            .text_xs()
            .text_color(rgb(MUTED))
            .child(text.into())
    }

    fn segmented(&self, children: Vec<AnyElement>) -> Div {
        div()
            .flex()
            .items_center()
            .gap(px(2.0))
            .p(px(2.0))
            .rounded(px(16.0))
            .bg(rgb(SEG_BG))
            .children(children)
    }

    fn row_label(&self, label: impl Into<SharedString>) -> Div {
        div()
            .text_sm()
            .text_color(rgb(TEXT))
            .child(label.into())
    }

    fn switch(
        &self,
        id: &'static str,
        on: bool,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        div()
            .id(id)
            .w(px(44.0))
            .h(px(26.0))
            .p(px(2.0))
            .rounded(px(13.0))
            .flex()
            .items_center()
            .when(on, |el| el.justify_end())
            .when(!on, |el| el.justify_start())
            .bg(rgb(if on { BRAND } else { SWITCH_OFF }))
            .cursor(CursorStyle::PointingHand)
            .child(
                div()
                    .size(px(22.0))
                    .rounded(px(11.0))
                    .bg(rgb(BG))
                    .shadow(vec![BoxShadow::new(
                        px(0.0),
                        px(1.0),
                        hsla(0.0, 0.0, 0.0, 0.25),
                    )
                    .blur_radius(px(2.0))]),
            )
            .on_click(cx.listener(move |this, _: &gpui::ClickEvent, window, cx| {
                on_click(this, window, cx);
            }))
            .into_any_element()
    }

    fn choice_button(
        &self,
        id: &'static str,
        label: impl Into<SharedString>,
        selected: bool,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        div()
            .id(id)
            .h(px(26.0))
            .px_3()
            .rounded(px(6.0))
            .flex()
            .items_center()
            .justify_center()
            .text_sm()
            .text_color(rgb(if selected { TEXT } else { TEXT_SECONDARY }))
            .bg(rgb(if selected { BG } else { SEG_BG }))
            .when(selected, |el| {
                el.shadow(vec![BoxShadow::new(
                    px(0.0),
                    px(1.0),
                    hsla(0.0, 0.0, 0.0, 0.16),
                )
                .blur_radius(px(3.0))])
            })
            .cursor(CursorStyle::PointingHand)
            .hover(move |s| s.bg(rgb(if selected { BG } else { SEG_HOVER })))
            .child(label.into())
            .on_click(cx.listener(move |this, _: &gpui::ClickEvent, window, cx| {
                on_click(this, window, cx);
            }))
            .into_any_element()
    }

    fn action_button_label(
        &self,
        id: &'static str,
        label: impl Into<SharedString>,
        primary: bool,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .h(px(32.0))
            .px_3()
            .rounded(px(style::RADIUS_CONTROL))
            .flex()
            .items_center()
            .justify_center()
            .text_sm()
            .text_color(rgb(if primary { ON_BRAND } else { TEXT }))
            .bg(rgb(if primary { BRAND } else { BUTTON_BG }))
            .border_1()
            .border_color(rgb(if primary { BRAND } else { FIELD_BORDER }))
            .cursor(CursorStyle::PointingHand)
            .hover(move |s| s.bg(rgb(if primary { BRAND_INK } else { HOVER_FILL })))
            .child(label.into())
    }

    fn text_field(
        &self,
        field: FieldId,
        placeholder: SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let focused = self.active_field == Some(field);
        div()
            .h(px(36.0))
            .px_3()
            .rounded(px(style::RADIUS_CONTROL))
            .bg(rgb(INPUT_BG))
            .border_1()
            .border_color(rgb(if focused { BRAND } else { FIELD_BORDER }))
            .flex()
            .items_center()
            .text_color(rgb(TEXT))
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    this.on_field_down(field, event, window, cx);
                }),
            )
            .child(
                div()
                    .w_full()
                    .line_height(px(22.0))
                    .text_size(px(14.0))
                    .child(FieldElement {
                        view: cx.entity(),
                        field,
                        placeholder,
                    }),
            )
            .into_any_element()
    }

    fn labeled_field(
        &self,
        label_key: &'static str,
        field: FieldId,
        placeholder_key: &'static str,
        lang: Language,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .w_full()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(i18n::t(label_key, lang)),
            )
            .child(self.text_field(
                field,
                SharedString::from(i18n::t(placeholder_key, lang)),
                cx,
            ))
            .into_any_element()
    }

    fn hotkey_row(
        &self,
        id: &'static str,
        label_key: &'static str,
        field: FieldId,
        key: &'static str,
        lang: Language,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let placeholder = SharedString::from(if self.active_field == Some(field) {
            i18n::t("settings.hotkey.recording", lang)
        } else {
            i18n::t("settings.hotkey.not_set", lang)
        });
        div()
            .flex()
            .items_center()
            .gap_3()
            .w_full()
            .child(
                div()
                    .w(px(150.0))
                    .text_sm()
                    .text_color(rgb(TEXT))
                    .child(i18n::t(label_key, lang)),
            )
            .child(div().flex_1().child(self.text_field(field, placeholder, cx)))
            .child(
                self.action_button_label(id, i18n::t("settings.hotkey.apply", lang), false)
                    .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _window, cx| {
                        this.apply_hotkey(key, field, cx);
                    })),
            )
            .into_any_element()
    }

    // —— 各页渲染 ——

    fn render_general(&mut self, lang: Language, cx: &mut Context<Self>) -> AnyElement {
        let mut col = div().flex().flex_col().gap_4().w_full();

        // 语言 + 开机自启
        let mut lang_choices: Vec<AnyElement> = Vec::new();
        for (lang_value, key, id) in [
            (Language::ZhHans, "settings.language.zh", "lang-zh"),
            (Language::En, "settings.language.en", "lang-en"),
        ] {
            let selected = self.config.language == lang_value;
            lang_choices.push(self.choice_button(
                id,
                i18n::t(key, lang),
                selected,
                cx,
                move |this, _window, cx| this.set_language(lang_value, cx),
            ));
        }
        let language_row = div()
            .flex()
            .items_center()
            .justify_between()
            .w_full()
            .child(self.row_label(i18n::t("settings.language", lang)))
            .child(self.segmented(lang_choices));
        let autostart_row = div()
            .flex()
            .items_center()
            .justify_between()
            .w_full()
            .child(self.row_label(i18n::t("settings.autostart", lang)))
            .child(self.switch(
                "autostart-toggle",
                self.config.autostart,
                cx,
                |this, _window, cx| {
                    let next = !this.config.autostart;
                    this.set_autostart(next, cx);
                },
            ));
        col = col.child(
            self.row_card()
                .child(
                    div()
                        .px_4()
                        .py_3()
                        .border_b_1()
                        .border_color(rgb(DIVIDER))
                        .child(language_row),
                )
                .child(div().px_4().py_3().child(autostart_row)),
        );

        // 全局快捷键
        let hotkey_card = self
            .card()
            .child(self.section_title("settings.hotkeys", lang))
            .child(self.hotkey_row(
                "apply-launcher",
                "settings.hotkey.launcher",
                FieldId::HotkeyLauncher,
                hotkeys::KEY_LAUNCHER,
                lang,
                cx,
            ))
            .child(self.hotkey_row(
                "apply-clipboard",
                "settings.hotkey.clipboard",
                FieldId::HotkeyClipboard,
                hotkeys::KEY_CLIPBOARD,
                lang,
                cx,
            ))
            .child(self.hotkey_row(
                "apply-translate-panel",
                "settings.hotkey.translate_panel",
                FieldId::HotkeyTranslatePanel,
                hotkeys::KEY_TRANSLATE_PANEL,
                lang,
                cx,
            ))
            .child(self.hotkey_row(
                "apply-translate",
                "settings.hotkey.translate",
                FieldId::HotkeyTranslate,
                hotkeys::KEY_TRANSLATE,
                lang,
                cx,
            ))
            .child(self.hint_text(i18n::t("settings.hotkey.hint", lang)));
        col = col.child(hotkey_card);

        // GNOME 扩展
        let extension_installed = storage::extension_user_dir()
            .join(ext_install::EXTENSION_UUID)
            .join("metadata.json")
            .is_file();
        let status_key = if extension_installed {
            "settings.extension.installed"
        } else {
            "settings.extension.missing"
        };
        let install_label = if self.ext_running {
            i18n::t("settings.extension.installing", lang)
        } else {
            i18n::t("settings.extension.install", lang)
        };
        let mut ext_card = self
            .card()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .w_full()
                    .child(self.section_title("settings.extension", lang))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .size(px(8.0))
                                    .rounded(px(4.0))
                                    .bg(rgb(if extension_installed { SUCCESS } else { ERROR })),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(TEXT))
                                    .child(i18n::t(status_key, lang)),
                            ),
                    ),
            )
            .child(
                self.action_button_label("ext-install", install_label, false)
                    .w_full()
                    .on_click(cx.listener(Self::install_extension)),
            )
            .child(self.hint_text(i18n::t("settings.extension.hint", lang)));
        if let Some(text) = self.ext_status.clone() {
            ext_card = ext_card.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(text),
            );
        }
        col = col.child(ext_card);

        // 退出
        let quit_card = self
            .card()
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(TEXT))
                    .child(i18n::t("settings.quit", lang)),
            )
            .child(self.hint_text(i18n::t("settings.quit.hint", lang)))
            .child(
                self.action_button_label("quit-app", i18n::t("settings.quit", lang), false)
                    .w_full()
                    .text_color(rgb(ERROR))
                    .on_click(cx.listener(Self::quit_app)),
            );
        col = col.child(quit_card);

        col.into_any_element()
    }

    fn render_launcher(&mut self, lang: Language, cx: &mut Context<Self>) -> AnyElement {
        let mut col = div().flex().flex_col().gap_4().w_full();

        // 面板宽度
        let mut width_choices: Vec<AnyElement> = Vec::new();
        for width in [600u32, 720, 840, 960] {
            let selected = (self.config.launcher.panel_width - width as f64).abs() < 0.5;
            let id: &'static str = match width {
                600 => "width-600",
                720 => "width-720",
                840 => "width-840",
                _ => "width-960",
            };
            width_choices.push(self.choice_button(
                id,
                format!("{width} px"),
                selected,
                cx,
                move |this, _window, cx| this.set_panel_width(width, cx),
            ));
        }
        col = col.child(
            self.row_card().child(
                div()
                    .px_4()
                    .py_3()
                    .flex()
                    .items_center()
                    .justify_between()
                    .w_full()
                    .child(self.row_label(i18n::t("settings.launcher.width", lang)))
                    .child(self.segmented(width_choices)),
            ),
        );

        // 面板位置
        let position_choices: Vec<AnyElement> = vec![
            self.choice_button(
                "position-top",
                i18n::t("settings.launcher.position.top", lang),
                self.config.launcher.panel_position == "top",
                cx,
                |this, _window, cx| this.set_panel_position("top", cx),
            ),
            self.choice_button(
                "position-center",
                i18n::t("settings.launcher.position.center", lang),
                self.config.launcher.panel_position == "center",
                cx,
                |this, _window, cx| this.set_panel_position("center", cx),
            ),
        ];
        col = col.child(
            self.row_card().child(
                div()
                    .px_4()
                    .py_3()
                    .flex()
                    .items_center()
                    .justify_between()
                    .w_full()
                    .child(self.row_label(i18n::t("settings.launcher.position", lang)))
                    .child(self.segmented(position_choices)),
            ),
        );

        // 自定义搜索引擎
        let mut engines_card = self
            .card()
            .child(self.section_title("settings.launcher.engines", lang));
        if self.config.launcher.web_search_engines.is_empty() {
            engines_card = engines_card
                .child(self.hint_text(i18n::t("settings.launcher.engines.empty", lang)));
        } else {
            let engines = self.config.launcher.web_search_engines.clone();
            for (index, engine) in engines.iter().enumerate() {
                let row = div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .w_full()
                    .py_1()
                    .child(
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(rgb(TEXT))
                                    .child(format!("{}  ({})", engine.name, engine.keyword)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child(engine.url_template.clone()),
                            ),
                    )
                    .child(
                        self.action_button_label(
                            "engine-remove",
                            i18n::t("settings.launcher.engine.remove", lang),
                            false,
                        )
                        .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _window, cx| {
                            this.remove_engine(index, cx);
                        })),
                    );
                engines_card = engines_card.child(row);
            }
        }
        engines_card = engines_card
            .child(self.labeled_field(
                "settings.launcher.engine.name",
                FieldId::EngineName,
                "settings.launcher.engine.name",
                lang,
                cx,
            ))
            .child(self.labeled_field(
                "settings.launcher.engine.keyword",
                FieldId::EngineKeyword,
                "settings.launcher.engine.keyword",
                lang,
                cx,
            ))
            .child(self.labeled_field(
                "settings.launcher.engine.url",
                FieldId::EngineUrl,
                "settings.launcher.engine.url",
                lang,
                cx,
            ))
            .child(
                self.action_button_label(
                    "engine-add",
                    i18n::t("settings.launcher.engine.add", lang),
                    true,
                )
                .w_full()
                .on_click(cx.listener(|this, _: &gpui::ClickEvent, window, cx| {
                    this.add_engine(window, cx);
                })),
            );
        col = col.child(engines_card);

        col = col.child(self.hint_text(i18n::t("settings.launcher.takes_effect", lang)));
        col.into_any_element()
    }

    fn render_clipboard(&mut self, lang: Language, cx: &mut Context<Self>) -> AnyElement {
        let mut col = div().flex().flex_col().gap_4().w_full();

        // 保留历史
        let mut retention_choices: Vec<AnyElement> = Vec::new();
        for days in [7u32, 30, 90, 0] {
            let selected = self.config.clipboard.retention_days == days;
            let id: &'static str = match days {
                7 => "retention-7",
                30 => "retention-30",
                90 => "retention-90",
                _ => "retention-0",
            };
            let label = if days == 0 {
                i18n::t("settings.clipboard.retention.permanent", lang).to_string()
            } else {
                i18n::t("settings.clipboard.retention.days", lang).replace("{days}", &days.to_string())
            };
            retention_choices.push(self.choice_button(
                id,
                label,
                selected,
                cx,
                move |this, _window, cx| this.set_retention(days, cx),
            ));
        }
        let show_preview_row = div()
            .px_4()
            .py_3()
            .border_t_1()
            .border_color(rgb(DIVIDER))
            .flex()
            .items_center()
            .justify_between()
            .w_full()
            .child(self.row_label(i18n::t("settings.clipboard.show_preview", lang)))
            .child(self.switch(
                "show-preview-toggle",
                self.config.clipboard.show_preview,
                cx,
                |this, _window, cx| {
                    let next = !this.config.clipboard.show_preview;
                    this.set_show_preview(next, cx);
                },
            ));
        let retention_card = self
            .row_card()
            .child(
                div()
                    .px_4()
                    .py_3()
                    .flex()
                    .items_center()
                    .justify_between()
                    .w_full()
                    .child(self.row_label(i18n::t("settings.clipboard.retention", lang)))
                    .child(self.segmented(retention_choices)),
            )
            .child(show_preview_row)
            .child(
                div()
                    .px_4()
                    .py_3()
                    .border_t_1()
                    .border_color(rgb(DIVIDER))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        self.action_button_label(
                            "cleanup-now",
                            i18n::t("settings.clipboard.cleanup", lang),
                            false,
                        )
                        .w_full()
                        .on_click(cx.listener(|this, _: &gpui::ClickEvent, _window, cx| {
                            this.cleanup_retention(cx);
                        })),
                    )
                    .child(self.hint_text(i18n::t("settings.clipboard.hint", lang))),
            );
        col = col.child(retention_card);

        // 额外排除应用
        let mut excluded_card = self
            .card()
            .child(self.section_title("settings.clipboard.excluded", lang));
        if self.config.clipboard.excluded_apps.is_empty() {
            excluded_card = excluded_card
                .child(self.hint_text(i18n::t("settings.clipboard.excluded.empty", lang)));
        } else {
            let apps = self.config.clipboard.excluded_apps.clone();
            for (index, app_id) in apps.iter().enumerate() {
                let row = div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .w_full()
                    .child(
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .text_sm()
                            .text_color(rgb(TEXT))
                            .child(app_id.clone()),
                    )
                    .child(
                        self.action_button_label(
                            "excluded-remove",
                            i18n::t("settings.clipboard.excluded.remove", lang),
                            false,
                        )
                        .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _window, cx| {
                            this.remove_excluded_app(index, cx);
                        })),
                    );
                excluded_card = excluded_card.child(row);
            }
        }
        excluded_card = excluded_card
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .w_full()
                    .child(div().flex_1().child(self.text_field(
                        FieldId::ExcludedInput,
                        SharedString::from(i18n::t(
                            "settings.clipboard.excluded.placeholder",
                            lang,
                        )),
                        cx,
                    )))
                    .child(
                        self.action_button_label(
                            "excluded-add",
                            i18n::t("settings.clipboard.excluded.add", lang),
                            true,
                        )
                        .on_click(cx.listener(|this, _: &gpui::ClickEvent, window, cx| {
                            this.add_excluded_app(window, cx);
                        })),
                    ),
            );
        col = col.child(excluded_card);

        col.into_any_element()
    }

    fn render_translate(&mut self, lang: Language, cx: &mut Context<Self>) -> AnyElement {
        let mut col = div().flex().flex_col().gap_4().w_full();

        // 第一 / 第二语言
        let mut first_choices: Vec<AnyElement> = Vec::new();
        let mut second_choices: Vec<AnyElement> = Vec::new();
        for (value, id_first, id_second) in [
            (Lang::ZhHans, "tr-first-zh", "tr-second-zh"),
            (Lang::En, "tr-first-en", "tr-second-en"),
        ] {
            let label = value.title(lang);
            first_choices.push(self.choice_button(
                id_first,
                label,
                self.config.translate.first_lang == value,
                cx,
                move |this, _window, cx| this.set_translate_first(value, cx),
            ));
            second_choices.push(self.choice_button(
                id_second,
                label,
                self.config.translate.second_lang == value,
                cx,
                move |this, _window, cx| this.set_translate_second(value, cx),
            ));
        }
        let languages_card = self
            .card()
            .child(self.section_title("settings.translate.languages", lang))
            .child(
                self.row_card()
                    .child(
                        div()
                            .px_4()
                            .py_3()
                            .flex()
                            .items_center()
                            .justify_between()
                            .w_full()
                            .child(self.row_label(i18n::t(
                                "settings.translate.first_lang",
                                lang,
                            )))
                            .child(self.segmented(first_choices)),
                    )
                    .child(
                        div()
                            .px_4()
                            .py_3()
                            .border_t_1()
                            .border_color(rgb(DIVIDER))
                            .flex()
                            .items_center()
                            .justify_between()
                            .w_full()
                            .child(self.row_label(i18n::t(
                                "settings.translate.second_lang",
                                lang,
                            )))
                            .child(self.segmented(second_choices)),
                    ),
            );
        col = col.child(languages_card);

        // 源 / 目标语言
        let mut source_choices: Vec<AnyElement> = Vec::new();
        let mut target_choices: Vec<AnyElement> = Vec::new();
        let auto_label = i18n::t("settings.translate.auto", lang).to_string();
        source_choices.push(self.choice_button(
            "tr-src-auto",
            auto_label.clone(),
            self.config.translate.source_lang.is_none(),
            cx,
            move |this, _window, cx| this.set_translate_source(None, cx),
        ));
        target_choices.push(self.choice_button(
            "tr-dst-auto",
            auto_label,
            self.config.translate.target_lang.is_none(),
            cx,
            move |this, _window, cx| this.set_translate_target(None, cx),
        ));
        for (value, id_src, id_dst) in [
            (Lang::ZhHans, "tr-src-zh", "tr-dst-zh"),
            (Lang::En, "tr-src-en", "tr-dst-en"),
        ] {
            let label = value.short_title(lang);
            source_choices.push(self.choice_button(
                id_src,
                label,
                self.config.translate.source_lang == Some(value),
                cx,
                move |this, _window, cx| this.set_translate_source(Some(value), cx),
            ));
            target_choices.push(self.choice_button(
                id_dst,
                label,
                self.config.translate.target_lang == Some(value),
                cx,
                move |this, _window, cx| this.set_translate_target(Some(value), cx),
            ));
        }
        let direction_card = self
            .card()
            .child(
                self.row_card()
                    .child(
                        div()
                            .px_4()
                            .py_3()
                            .flex()
                            .items_center()
                            .justify_between()
                            .w_full()
                            .child(self.row_label(i18n::t(
                                "settings.translate.source_lang",
                                lang,
                            )))
                            .child(self.segmented(source_choices)),
                    )
                    .child(
                        div()
                            .px_4()
                            .py_3()
                            .border_t_1()
                            .border_color(rgb(DIVIDER))
                            .flex()
                            .items_center()
                            .justify_between()
                            .w_full()
                            .child(self.row_label(i18n::t(
                                "settings.translate.target_lang",
                                lang,
                            )))
                            .child(self.segmented(target_choices)),
                    ),
            );
        col = col.child(direction_card);

        // 服务开关
        let mut service_rows: Vec<AnyElement> = Vec::new();
        for (index, id) in kitty_core::translate::ALL_SERVICES.iter().enumerate() {
            let enabled = self
                .config
                .translate
                .enabled_services
                .iter()
                .any(|s| s == id);
            let label_key: &'static str = match *id {
                kitty_core::translate::MICROSOFT => "settings.translate.service.microsoft",
                kitty_core::translate::BILIBILI => "settings.translate.service.bilibili",
                _ => "settings.translate.service.youdao",
            };
            let toggle_id: &'static str = match *id {
                kitty_core::translate::MICROSOFT => "svc-microsoft",
                kitty_core::translate::BILIBILI => "svc-bilibili",
                _ => "svc-youdao",
            };
            let row = div()
                .px_4()
                .py_3()
                .flex()
                .items_center()
                .justify_between()
                .w_full()
                .child(self.row_label(i18n::t(label_key, lang)))
                .child(self.switch(toggle_id, enabled, cx, move |this, _window, cx| {
                    this.toggle_translate_service(id, cx)
                }));
            if index == 0 {
                service_rows.push(row.into_any_element());
            } else {
                service_rows.push(
                    div()
                        .w_full()
                        .border_t_1()
                        .border_color(rgb(DIVIDER))
                        .child(row)
                        .into_any_element(),
                );
            }
        }
        let services_card = self
            .card()
            .child(self.section_title("settings.translate.services", lang))
            .children(service_rows)
            .child(self.hint_text(i18n::t(
                "settings.translate.service.youdao.hint",
                lang,
            )));
        col = col.child(services_card);

        // 复制即译
        let copy_card = self.row_card().child(
            div()
                .px_4()
                .py_3()
                .flex()
                .items_center()
                .justify_between()
                .w_full()
                .child(self.row_label(i18n::t(
                    "settings.translate.copy_to_translate",
                    lang,
                )))
                .child(self.switch(
                    "copy-to-translate",
                    self.config.translate.copy_to_translate,
                    cx,
                    |this, _window, cx| {
                        let next = !this.config.translate.copy_to_translate;
                        this.set_copy_to_translate(next, cx);
                    },
                )),
        );
        col = col.child(copy_card);

        // 浮窗样式
        let mut width_choices: Vec<AnyElement> = Vec::new();
        for (width, id) in [(480u32, "tr-width-480"), (560, "tr-width-560"), (640, "tr-width-640")] {
            width_choices.push(self.choice_button(
                id,
                format!("{width}"),
                (self.config.translate.panel_width - width as f64).abs() < 0.5,
                cx,
                move |this, _window, cx| this.set_translate_panel_width(width, cx),
            ));
        }
        let mut font_choices: Vec<AnyElement> = Vec::new();
        for (size, id) in [(13u32, "tr-font-13"), (15, "tr-font-15"), (17, "tr-font-17")] {
            font_choices.push(self.choice_button(
                id,
                format!("{size}"),
                (self.config.translate.font_size - size as f64).abs() < 0.5,
                cx,
                move |this, _window, cx| this.set_translate_font_size(size, cx),
            ));
        }
        let panel_card = self
            .card()
            .child(self.section_title("settings.translate.panel", lang))
            .child(
                self.row_card()
                    .child(
                        div()
                            .px_4()
                            .py_3()
                            .flex()
                            .items_center()
                            .justify_between()
                            .w_full()
                            .child(self.row_label(i18n::t(
                                "settings.translate.panel_width",
                                lang,
                            )))
                            .child(self.segmented(width_choices)),
                    )
                    .child(
                        div()
                            .px_4()
                            .py_3()
                            .border_t_1()
                            .border_color(rgb(DIVIDER))
                            .flex()
                            .items_center()
                            .justify_between()
                            .w_full()
                            .child(self.row_label(i18n::t(
                                "settings.translate.font_size",
                                lang,
                            )))
                            .child(self.segmented(font_choices)),
                    ),
            )
            .child(self.hint_text(i18n::t("settings.translate.hint", lang)));
        col = col.child(panel_card);

        col.into_any_element()
    }

    fn render_screenshot(&mut self, lang: Language, cx: &mut Context<Self>) -> AnyElement {
        let mut col = div().flex().flex_col().gap_4().w_full();

        // 快捷键
        let hotkeys_card = self
            .card()
            .child(self.section_title("settings.hotkeys", lang))
            .child(self.hotkey_row(
                "apply-screenshot",
                "settings.hotkey.screenshot",
                FieldId::HotkeyScreenshot,
                hotkeys::KEY_SCREENSHOT,
                lang,
                cx,
            ))
            .child(self.hotkey_row(
                "apply-long-screenshot",
                "settings.hotkey.long_screenshot",
                FieldId::HotkeyLongScreenshot,
                hotkeys::KEY_LONG_SCREENSHOT,
                lang,
                cx,
            ))
            .child(self.hotkey_row(
                "apply-ocr",
                "settings.hotkey.ocr",
                FieldId::HotkeyOcr,
                hotkeys::KEY_OCR,
                lang,
                cx,
            ))
            .child(self.hint_text(i18n::t("settings.hotkey.hint", lang)));
        col = col.child(hotkeys_card);

        // 保存位置
        let default_display = storage::screenshots_default_dir().display().to_string();
        let current_display = if self.screenshot_dir.content.trim().is_empty() {
            default_display.clone()
        } else {
            self.screenshot_dir.content.trim().to_string()
        };
        let placeholder = SharedString::from(if self.screenshot_dir.content.is_empty() {
            i18n::t("settings.screenshot.dir.placeholder", lang).to_string()
        } else {
            self.screenshot_dir.content.clone()
        });
        let field_focused = self.active_field == Some(FieldId::ScreenshotDir);
        let dir_input = div()
            .h(px(36.0))
            .px_3()
            .flex_1()
            .rounded(px(style::RADIUS_CONTROL))
            .bg(rgb(INPUT_BG))
            .border_1()
            .border_color(rgb(if field_focused { BRAND } else { FIELD_BORDER }))
            .flex()
            .items_center()
            .text_color(rgb(TEXT))
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.on_field_down(FieldId::ScreenshotDir, event, window, cx);
                }),
            )
            .child(
                div()
                    .w_full()
                    .line_height(px(22.0))
                    .text_size(px(14.0))
                    .child(FieldElement {
                        view: cx.entity(),
                        field: FieldId::ScreenshotDir,
                        placeholder,
                    }),
            );
        let buttons = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                self.action_button_label(
                    "screenshot-dir-choose",
                    i18n::t("settings.screenshot.dir.choose", lang),
                    false,
                )
                .on_click(cx.listener(|this, _: &gpui::ClickEvent, _window, cx| {
                    this.choose_screenshot_dir(cx);
                })),
            )
            .child(
                self.action_button_label(
                    "screenshot-dir-apply",
                    i18n::t("settings.screenshot.dir.apply", lang),
                    true,
                )
                .on_click(cx.listener(|this, _: &gpui::ClickEvent, _window, cx| {
                    this.apply_screenshot_dir(cx);
                })),
            )
            .child(
                self.action_button_label(
                    "screenshot-dir-reset",
                    i18n::t("settings.screenshot.dir.reset", lang),
                    false,
                )
                .on_click(cx.listener(|this, _: &gpui::ClickEvent, _window, cx| {
                    this.reset_screenshot_dir(cx);
                })),
            );
        let dir_card = self
            .card()
            .child(self.section_title("settings.screenshot.dir", lang))
            .child(
                self.row_card()
                    .child(
                        div()
                            .px_4()
                            .py_3()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .w_full()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .w_full()
                                    .child(dir_input)
                                    .child(buttons),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child(format!(
                                        "{}: {current_display}",
                                        i18n::t("settings.screenshot.dir", lang)
                                    )),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child(i18n::t("settings.screenshot.dir.hint", lang)),
                            ),
                    ),
            );
        col = col.child(dir_card);

        col.into_any_element()
    }

    /// 使用说明页的单张卡片：标题 + 若干条要点。
    fn help_card(
        &self,
        title_key: &'static str,
        item_keys: &[&'static str],
        lang: Language,
    ) -> AnyElement {
        let mut card = self.card().child(self.section_title(title_key, lang));
        for key in item_keys {
            card = card.child(
                div()
                    .flex()
                    .items_start()
                    .gap_2()
                    .w_full()
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(MUTED))
                            .child("•"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .text_color(rgb(TEXT))
                            .child(i18n::t(*key, lang)),
                    ),
            );
        }
        card.into_any_element()
    }

    fn render_help(&self, lang: Language, cx: &mut Context<Self>) -> AnyElement {
        let _ = cx;
        let mut col = div().flex().flex_col().gap_4().w_full();
        col = col.child(self.hint_text(i18n::t("help.intro", lang)));
        col = col.child(self.help_card(
            "help.shortcuts.title",
            &[
                "help.shortcuts.hotkeys",
                "help.shortcuts.settings",
                "help.shortcuts.launcher",
            ],
            lang,
        ));
        col = col.child(self.help_card(
            "help.clipboard.title",
            &[
                "help.clipboard.record",
                "help.clipboard.keys",
                "help.clipboard.edit",
            ],
            lang,
        ));
        col = col.child(self.help_card(
            "help.translate.title",
            &["help.translate.use", "help.translate.keys"],
            lang,
        ));
        col = col.child(self.help_card(
            "help.screenshot.title",
            &[
                "help.screenshot.use",
                "help.screenshot.after",
                "help.screenshot.annotate",
                "help.screenshot.extra",
            ],
            lang,
        ));
        col = col.child(self.help_card(
            "help.long.title",
            &["help.long.use", "help.long.after"],
            lang,
        ));
        col = col.child(self.help_card(
            "help.history.title",
            &["help.history.use"],
            lang,
        ));
        col = col.child(self.help_card(
            "help.ocr.title",
            &["help.ocr.use", "help.ocr.result", "help.ocr.deps"],
            lang,
        ));
        col = col.child(self.help_card(
            "help.system.title",
            &["help.system.ext", "help.system.limits", "help.system.tray"],
            lang,
        ));
        col.into_any_element()
    }

    fn render_about(&mut self, lang: Language, cx: &mut Context<Self>) -> AnyElement {
        let mut col = div().flex().flex_col().gap_4().w_full();
        let mut about_card = self.card().child(
            div()
                .text_xl()
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(TEXT))
                .child("Kitty Tools"),
        );
        let rows = [
            (
                "settings.about.version",
                dbus::VERSION.to_string(),
            ),
            (
                "settings.about.config",
                storage::config_file().display().to_string(),
            ),
            (
                "settings.about.database",
                storage::clipboard_db_file().display().to_string(),
            ),
            (
                "settings.about.images",
                storage::clipboard_images_dir().display().to_string(),
            ),
        ];
        for (key, value) in rows {
            about_card = about_card.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(i18n::t(key, lang)),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(TEXT))
                            .child(value),
                    ),
            );
        }
        col = col.child(about_card);
        col = col.child(
            self.action_button_label("about-close", i18n::t("settings.close", lang), false)
                .on_click(cx.listener(|_this, _: &gpui::ClickEvent, window, _cx| {
                    window.remove_window();
                })),
        );
        col.into_any_element()
    }

    fn tab_button(
        &self,
        tab: SettingsTab,
        id: &'static str,
        label_key: &'static str,
        lang: Language,
        highlight: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = self.tab == tab;
        let (icon, icon_bg) = match tab {
            SettingsTab::General => ("⚙", style::FAMILY_URL),
            SettingsTab::Launcher => ("⌕", style::FAMILY_LAUNCHER),
            SettingsTab::Clipboard => ("▤", style::FAMILY_CLIPBOARD),
            SettingsTab::Translate => ("译", style::FAMILY_TRANSLATE),
            SettingsTab::Screenshot => ("截", style::FAMILY_SCREENSHOT),
            // 帮助页使用本地装饰色（家族色里无对应紫）。
            SettingsTab::Help => ("?", 0x5e5ce6),
            SettingsTab::About => ("i", style::FAMILY_GENERAL),
        };
        div()
            .id(id)
            .relative()
            .h(px(36.0))
            .px_2()
            .rounded(px(8.0))
            .flex()
            .items_center()
            .gap_2()
            .text_sm()
            .font_weight(if highlight {
                FontWeight::SEMIBOLD
            } else if active {
                FontWeight::MEDIUM
            } else {
                FontWeight::NORMAL
            })
            .text_color(rgb(if highlight {
                BRAND_INK
            } else if active {
                TEXT
            } else {
                TEXT_SECONDARY
            }))
            .bg(rgb(if active { SIDEBAR_ACTIVE } else { SIDEBAR_BG }))
            .cursor(CursorStyle::PointingHand)
            .hover(move |s| s.bg(rgb(if active { SIDEBAR_ACTIVE } else { SIDEBAR_HOVER })))
            .child(
                div()
                    .size(px(21.0))
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgb(icon_bg))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(ON_BRAND))
                    .child(icon),
            )
            .child(i18n::t(label_key, lang))
            .when(active, |el| {
                el.child(
                    div()
                        .absolute()
                        .left(px(0.0))
                        .top(px(10.0))
                        .w(px(3.0))
                        .h(px(16.0))
                        .rounded(px(2.0))
                        .bg(rgb(BRAND)),
                )
            })
            .on_click(cx.listener(move |this, _: &gpui::ClickEvent, window, cx| {
                this.set_tab(tab, window, cx);
            }))
            .into_any_element()
    }

    fn search_field(&self, lang: Language, cx: &mut Context<Self>) -> AnyElement {
        let focused = self.active_field == Some(FieldId::Search);
        div()
            .h(px(32.0))
            .px_2()
            .rounded(px(style::RADIUS_CONTROL))
            .bg(rgb(INPUT_BG))
            .border_1()
            .border_color(rgb(if focused { BRAND } else { FIELD_BORDER }))
            .flex()
            .items_center()
            .gap_1()
            .text_color(rgb(TEXT))
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.on_field_down(FieldId::Search, event, window, cx);
                }),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child("⌕"),
            )
            .child(
                div()
                    .flex_1()
                    .line_height(px(20.0))
                    .text_size(px(13.0))
                    .child(FieldElement {
                        view: cx.entity(),
                        field: FieldId::Search,
                        placeholder: SharedString::from(
                            i18n::t("settings.search.placeholder", lang).to_string(),
                        ),
                    }),
            )
            .into_any_element()
    }

    fn render_sidebar(&self, lang: Language, cx: &mut Context<Self>) -> AnyElement {
        let query = self.search.content.trim().to_lowercase();
        let tabs: [(SettingsTab, &'static str, &'static str); 7] = [
            (SettingsTab::General, "tab-general", "settings.tab.general"),
            (SettingsTab::Launcher, "tab-launcher", "settings.tab.launcher"),
            (SettingsTab::Clipboard, "tab-clipboard", "settings.tab.clipboard"),
            (SettingsTab::Translate, "tab-translate", "settings.tab.translate"),
            (SettingsTab::Screenshot, "tab-screenshot", "settings.tab.screenshot"),
            (SettingsTab::Help, "tab-help", "settings.tab.help"),
            (SettingsTab::About, "tab-about", "settings.tab.about"),
        ];
        let matched: Vec<(SettingsTab, &'static str, &'static str)> = tabs
            .into_iter()
            .filter(|(_, _, key)| {
                query.is_empty() || i18n::t(key, lang).to_lowercase().contains(&query)
            })
            .collect();
        div()
            .w(px(210.0))
            .h_full()
            .flex()
            .flex_col()
            .gap_1()
            .p_3()
            .bg(rgb(SIDEBAR_BG))
            .border_r_1()
            .border_color(rgb(DIVIDER))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .h(px(24.0))
                    .child(
                        div()
                            .id("traffic-close")
                            .size(px(16.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor(CursorStyle::PointingHand)
                            .on_click(cx.listener(Self::on_traffic_close))
                            // macOS 交通灯装饰色（非主题语义色）。
                            .child(div().size(px(12.0)).rounded(px(6.0)).bg(rgb(0xff5f57))),
                    )
                    .child(
                        div()
                            .id("traffic-minimize")
                            .size(px(16.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor(CursorStyle::PointingHand)
                            .on_click(cx.listener(Self::on_traffic_minimize))
                            // macOS 交通灯装饰色（非主题语义色）。
                            .child(div().size(px(12.0)).rounded(px(6.0)).bg(rgb(0xfebc2e))),
                    )
                    .child(
                        div()
                            .id("traffic-zoom")
                            .size(px(16.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor(CursorStyle::PointingHand)
                            .on_click(cx.listener(Self::on_traffic_zoom))
                            // macOS 交通灯装饰色（非主题语义色）。
                            .child(div().size(px(12.0)).rounded(px(6.0)).bg(rgb(0x28c840))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(Self::on_titlebar_down),
                            ),
                    ),
            )
            .child(
                div()
                    .px_2()
                    .pt_4()
                    .pb_3()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_titlebar_down))
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(TEXT))
                            .child("Kitty Tools"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .pt_1()
                            .child(format!("v{}", dbus::VERSION)),
                    ),
            )
            .child(self.search_field(lang, cx))
            .when(matched.is_empty(), |el| {
                el.child(
                    div()
                        .py_2()
                        .flex()
                        .justify_center()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(i18n::t("settings.search.empty", lang)),
                )
            })
            .children(matched.into_iter().map(|(tab, id, key)| {
                let highlight = !query.is_empty();
                self.tab_button(tab, id, key, lang, highlight, cx)
            }))
            .into_any_element()
    }

    fn current_title_key(&self) -> &'static str {
        match self.tab {
            SettingsTab::General => "settings.tab.general",
            SettingsTab::Launcher => "settings.tab.launcher",
            SettingsTab::Clipboard => "settings.tab.clipboard",
            SettingsTab::Translate => "settings.tab.translate",
            SettingsTab::Screenshot => "settings.tab.screenshot",
            SettingsTab::Help => "settings.tab.help",
            SettingsTab::About => "settings.tab.about",
        }
    }

    fn sync_field_layout(
        &mut self,
        field: FieldId,
        line: ShapedLine,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
    ) {
        if self.active_field == Some(field) {
            self.last_layout = Some(line);
            self.last_bounds = Some(bounds);
        }
    }
}

struct FieldElement {
    view: Entity<SettingsView>,
    field: FieldId,
    placeholder: SharedString,
}

struct FieldPrepaint {
    line: Option<ShapedLine>,
    cursor: Option<gpui::PaintQuad>,
    selection: Option<gpui::PaintQuad>,
}

impl Element for FieldElement {
    type RequestLayoutState = ();
    type PrepaintState = FieldPrepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = window.line_height().into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let view = self.view.read(cx);
        let state = view.state(self.field);
        let content = SharedString::from(state.content.clone());
        let placeholder = self.placeholder.clone();
        let selected_range = state.selected_range.clone();
        let cursor = state.cursor_offset();
        let marked_range = state.marked_range.clone();
        let active = view.active_field == Some(self.field);
        let style = window.text_style();

        let (display_text, text_color): (SharedString, gpui::Hsla) = if content.is_empty() {
            (placeholder, rgb(DIM).into())
        } else {
            (content.clone(), style.color)
        };

        let run = TextRun {
            len: display_text.len(),
            font: style.font(),
            color: text_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = if let Some(marked) = marked_range.as_ref() {
            vec![
                TextRun {
                    len: marked.start,
                    ..run.clone()
                },
                TextRun {
                    len: marked.end.saturating_sub(marked.start),
                    underline: Some(UnderlineStyle {
                        color: Some(run.color),
                        thickness: px(1.0),
                        wavy: false,
                    }),
                    ..run.clone()
                },
                TextRun {
                    len: display_text.len().saturating_sub(marked.end),
                    ..run
                },
            ]
            .into_iter()
            .filter(|r| r.len > 0)
            .collect()
        } else {
            vec![run]
        };

        let font_size = style.font_size.to_pixels(window.rem_size());
        let line = window
            .text_system()
            .shape_line(display_text, font_size, &runs, None);

        let cursor_pos = line.x_for_index(cursor);
        let (selection, cursor_quad) = if !active {
            (None, None)
        } else if content.is_empty() {
            (
                None,
                Some(fill(
                    Bounds::new(
                        point(bounds.left(), bounds.top()),
                        size(px(2.0), bounds.bottom() - bounds.top()),
                    ),
                    rgb(BRAND),
                )),
            )
        } else if selected_range.is_empty() {
            (
                None,
                Some(fill(
                    Bounds::new(
                        point(bounds.left() + cursor_pos, bounds.top()),
                        size(px(2.0), bounds.bottom() - bounds.top()),
                    ),
                    rgb(BRAND),
                )),
            )
        } else {
            (
                Some(fill(
                    Bounds::from_corners(
                        point(
                            bounds.left() + line.x_for_index(selected_range.start),
                            bounds.top(),
                        ),
                        point(
                            bounds.left() + line.x_for_index(selected_range.end),
                            bounds.bottom(),
                        ),
                    ),
                    rgb(SELECTION_BG),
                )),
                None,
            )
        };
        FieldPrepaint {
            line: Some(line),
            cursor: cursor_quad,
            selection,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (focus_handle, is_active) = {
            let view = self.view.read(cx);
            (view.focus_handle.clone(), view.active_field == Some(self.field))
        };
        if is_active {
            window.handle_input(
                &focus_handle,
                ElementInputHandler::new(bounds, self.view.clone()),
                cx,
            );
        }
        if let Some(selection) = prepaint.selection.take() {
            window.paint_quad(selection);
        }
        let line = prepaint.line.take().unwrap();
        line.paint(
            bounds.origin,
            window.line_height(),
            TextAlign::Left,
            None,
            window,
            cx,
        )
        .ok();
        if is_active && focus_handle.is_focused(window) {
            if let Some(cursor) = prepaint.cursor.take() {
                window.paint_quad(cursor);
            }
        }
        self.view.update(cx, |view, _cx| {
            view.sync_field_layout(self.field, line, bounds, window);
        });
    }
}

impl EntityInputHandler for SettingsView {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let st = self.active_state()?;
        let range = st.range_from_utf16(&range_utf16);
        actual_range.replace(st.range_to_utf16(&range));
        Some(st.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let st = self.active_state()?;
        Some(UTF16Selection {
            range: st.range_to_utf16(&st.selected_range),
            reversed: st.selection_reversed,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(st) = self.active_state_mut() {
            st.selected_range = st.range_from_utf16(&range_utf16);
            st.selection_reversed = false;
        }
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn text_length_utf16(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<usize> {
        Some(self.active_state()?.content.encode_utf16().count())
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        let st = self.active_state()?;
        st.marked_range.as_ref().map(|r| st.range_to_utf16(r))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(st) = self.active_state_mut() {
            st.marked_range = None;
        }
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_field.is_some_and(is_hotkey_field) {
            return;
        }
        let Some(st) = self.active_state() else {
            return;
        };
        let range = range_utf16
            .as_ref()
            .map(|r| st.range_from_utf16(r))
            .or_else(|| st.marked_range.clone())
            .unwrap_or_else(|| st.selected_range.clone());
        if let Some(st) = self.active_state_mut() {
            st.replace(range, new_text);
        }
        self.input_changed(window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_field.is_some_and(is_hotkey_field) {
            return;
        }
        let Some(st) = self.active_state() else {
            return;
        };
        let range = range_utf16
            .as_ref()
            .map(|r| st.range_from_utf16(r))
            .or_else(|| st.marked_range.clone())
            .unwrap_or_else(|| st.selected_range.clone());
        let insertion_start_utf16 = st.offset_to_utf16(range.start);
        if let Some(st) = self.active_state_mut() {
            st.content = format!(
                "{}{}{}",
                &st.content[..range.start],
                new_text,
                &st.content[range.end..]
            );
            if new_text.is_empty() {
                st.marked_range = None;
            } else {
                st.marked_range = Some(range.start..range.start + new_text.len());
            }
            let inserted_len_utf16 = new_text.encode_utf16().count();
            st.selected_range = new_selected_range_utf16
                .map(|selected| {
                    st.range_from_utf16(
                        &(insertion_start_utf16 + selected.start.min(inserted_len_utf16)
                            ..insertion_start_utf16 + selected.end.min(inserted_len_utf16)),
                    )
                })
                .unwrap_or_else(|| {
                    let caret = range.start + new_text.len();
                    caret..caret
                });
            st.selection_reversed = false;
        }
        self.input_changed(window, cx);
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let st = self.active_state()?;
        let last_layout = self.last_layout.as_ref()?;
        if last_layout.text.as_ref() != st.content.as_str() {
            return None;
        }
        let range = st.range_from_utf16(&range_utf16);
        Some(Bounds::from_corners(
            point(
                bounds.left() + last_layout.x_for_index(range.start),
                bounds.top(),
            ),
            point(
                bounds.left() + last_layout.x_for_index(range.end),
                bounds.bottom(),
            ),
        ))
    }

    fn selection_bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(range_utf16, bounds, window, cx)
            .into_iter()
            .collect()
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let st = self.active_state()?;
        let line_point = self.last_bounds?.localize(&point)?;
        let last_layout = self.last_layout.as_ref()?;
        if last_layout.text.as_ref() != st.content.as_str() {
            return None;
        }
        let utf8_index = last_layout.closest_index_for_x(line_point.x);
        Some(st.offset_to_utf16(utf8_index))
    }
}

impl Focusable for SettingsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = self.lang();
        let title = i18n::t(self.current_title_key(), lang);
        let content = match self.tab {
            SettingsTab::General => self.render_general(lang, cx),
            SettingsTab::Launcher => self.render_launcher(lang, cx),
            SettingsTab::Clipboard => self.render_clipboard(lang, cx),
            SettingsTab::Translate => self.render_translate(lang, cx),
            SettingsTab::Screenshot => self.render_screenshot(lang, cx),
            SettingsTab::Help => self.render_help(lang, cx),
            SettingsTab::About => self.render_about(lang, cx),
        };
        // 切换页签时内容淡入（每个页签独立动画 id，切页即重新播放）。
        let fade_id: &'static str = match self.tab {
            SettingsTab::General => "settings-content-general-in",
            SettingsTab::Launcher => "settings-content-launcher-in",
            SettingsTab::Clipboard => "settings-content-clipboard-in",
            SettingsTab::Translate => "settings-content-translate-in",
            SettingsTab::Screenshot => "settings-content-screenshot-in",
            SettingsTab::Help => "settings-content-help-in",
            SettingsTab::About => "settings-content-about-in",
        };
        let content = div()
            .with_animation(fade_id, style::fade_in(), |el, t| el.opacity(t))
            .child(content);
        let status_text = self
            .status
            .clone()
            .unwrap_or_else(|| format!("Kitty Tools v{}", dbus::VERSION));
        let status_color = if self.status.is_some() && self.status_is_error {
            ERROR
        } else {
            MUTED
        };
        div()
            .id("settings-root")
            .size_full()
            .flex()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .key_context(if self
                .active_field
                .is_some_and(is_hotkey_field)
            {
                "Settings Recording"
            } else {
                "Settings"
            })
            .track_focus(&self.focus_handle)
            .cursor(CursorStyle::Arrow)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_action(cx.listener(Self::dismiss))
            .on_action(cx.listener(Self::enter))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::focus_search))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_background_down))
            .child(self.render_sidebar(lang, cx))
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .pt(px(22.0))
                            .px_5()
                            .pb(px(6.0))
                            .flex()
                            .items_center()
                            .text_size(px(21.0))
                            .font_weight(FontWeight::BOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .id("settings-content")
                            .flex_1()
                            .overflow_y_scroll()
                            .px_5()
                            .pb_4()
                            .pt_2()
                            .child(content),
                    )
                    .child(
                        div()
                            .h(px(32.0))
                            .px_5()
                            .flex()
                            .items_center()
                            .text_xs()
                            .text_color(rgb(status_color))
                            .child(status_text),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::shortcut_from_parts;

    #[test]
    fn shortcut_formats_common_combinations() {
        assert_eq!(
            shortcut_from_parts("space", false, false, false, true).as_deref(),
            Some("<Super>space")
        );
        assert_eq!(
            shortcut_from_parts("v", false, false, true, true).as_deref(),
            Some("<Super><Shift>v")
        );
        assert_eq!(
            shortcut_from_parts("enter", true, true, false, false).as_deref(),
            Some("<Control><Alt>Return")
        );
        assert_eq!(
            shortcut_from_parts("f5", false, false, false, false).as_deref(),
            Some("F5")
        );
    }

    #[test]
    fn shortcut_requires_modifier_or_function_key() {
        assert_eq!(shortcut_from_parts("a", false, false, false, false), None);
        assert_eq!(shortcut_from_parts("shift", false, false, true, false), None);
    }
}
