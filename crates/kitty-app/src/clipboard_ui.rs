//! 剪贴板历史与片段面板（GPUI 浮窗，复用启动器的面板风格）。
//! 纯逻辑（SQLite 存储、过滤、占位符）在 `kitty_core::clipboard`。

use crate::dbus_server::DaemonEvent;
use crate::style;
use gpui::prelude::*;
use gpui::{
    actions, div, fill, hsla, img, point, px, relative, rgb, size, AnimationExt, App, Bounds,
    BoxShadow, ClipboardItem, Context, CursorStyle, Element, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, FocusHandle, Focusable, FontWeight, GlobalElementId, HighlightStyle,
    InspectorElementId, KeyBinding, LayoutId, MouseButton, MouseDownEvent, ObjectFit, PaintQuad,
    Pixels, Point, ShapedLine, SharedString, SpringAnimation, Style, StyledText, TextAlign, TextRun,
    UTF16Selection, UnderlineStyle, Window,
};
use kitty_core::clipboard::filter;
use kitty_core::clipboard::snippet;
use kitty_core::clipboard::store::{Clip, ClipKind, ClipboardStore, Scope, Snippet};
use kitty_core::config::{Config, Language};
use kitty_core::translate::store::local_offset_secs;
use kitty_core::i18n;
use std::cell::RefCell;
use std::io::Write;
use std::ops::Range;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::mpsc::Sender;

actions!(
    clipboard,
    [
        Prev,
        Next,
        Confirm,
        Dismiss,
        Tab,
        ToggleFavorite,
        TogglePinned,
        Delete,
        NewSnippet,
        Actions,
        EditSnippet,
        Backspace,
        Left,
        Right,
        Home,
        End,
        SelectAll,
        Paste,
        Copy,
        Cut,
    ]
);

/// 注册剪贴板面板需要的按键绑定（键盘上下文 `Clipboard`）。
pub fn bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("up", Prev, Some("Clipboard")),
        KeyBinding::new("down", Next, Some("Clipboard")),
        KeyBinding::new("enter", Confirm, Some("Clipboard")),
        KeyBinding::new("escape", Dismiss, Some("Clipboard")),
        KeyBinding::new("tab", Tab, Some("Clipboard")),
        KeyBinding::new("shift-tab", Tab, Some("Clipboard")),
        KeyBinding::new("ctrl-d", ToggleFavorite, Some("Clipboard")),
        KeyBinding::new("ctrl-p", TogglePinned, Some("Clipboard")),
        KeyBinding::new("delete", Delete, Some("Clipboard")),
        KeyBinding::new("ctrl-n", NewSnippet, Some("Clipboard")),
        KeyBinding::new("ctrl-e", EditSnippet, Some("Clipboard")),
        KeyBinding::new("ctrl-k", Actions, Some("Clipboard")),
        KeyBinding::new("backspace", Backspace, Some("Clipboard")),
        KeyBinding::new("left", Left, Some("Clipboard")),
        KeyBinding::new("right", Right, Some("Clipboard")),
        KeyBinding::new("home", Home, Some("Clipboard")),
        KeyBinding::new("end", End, Some("Clipboard")),
        KeyBinding::new("ctrl-a", SelectAll, Some("Clipboard")),
        KeyBinding::new("ctrl-v", Paste, Some("Clipboard")),
        KeyBinding::new("ctrl-c", Copy, Some("Clipboard")),
        KeyBinding::new("ctrl-x", Cut, Some("Clipboard")),
    ]
}

// 浅色 macOS 聚焦搜索风格配色（取自设计系统）。
use crate::style::{
    BG, BRAND, BRAND_INK, CARD_BG, DIM, DIVIDER, FIELD_BORDER, HOVER_FILL, INPUT_BG, MUTED,
    SELECTED_FILL, SELECTED_MUTED, SELECTION_BG, SEG_BG, SEG_HOVER, TEXT, TEXT_SECONDARY,
};

const VISIBLE_ROWS: usize = 7;
/// 列表行高、行间距、分组标题行高（高亮块与滚动都按这些值做前缀和）。
const ROW_HEIGHT: f32 = 52.0;
const ROW_GAP: f32 = 4.0;
const GROUP_HEADER_HEIGHT: f32 = 24.0;
/// 透镜（LensView）：元信息行 22 + 底部 8。
const LENS_META_HEIGHT: f32 = 22.0;
const LENS_BOTTOM: f32 = 8.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditorField {
    Name,
    Body,
}

#[derive(Debug, Clone)]
enum Mode {
    List,
    Editor {
        edit_id: Option<String>,
        focus: EditorField,
    },
    Input {
        snippet: Snippet,
        labels: Vec<String>,
        index: usize,
        values: Vec<String>,
    },
}

#[derive(Debug, Clone)]
enum Entry {
    Clip(Clip),
    Snippet(Snippet),
}

/// 动作菜单（Ctrl+K）里的一项；标签与快捷键提示按当前条目决定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MenuAction {
    Copy,
    Favorite,
    Unfavorite,
    Pin,
    Unpin,
    Delete,
    EditSnippet,
    NewSnippet,
}

impl MenuAction {
    fn label(self, lang: Language) -> String {
        let key = match self {
            MenuAction::Copy => "clipboard.action.copy",
            MenuAction::Favorite => "clipboard.action.favorite",
            MenuAction::Unfavorite => "clipboard.action.unfavorite",
            MenuAction::Pin => "clipboard.action.pin",
            MenuAction::Unpin => "clipboard.action.unpin",
            MenuAction::Delete => "clipboard.action.delete",
            MenuAction::EditSnippet => "clipboard.snippet.edit",
            MenuAction::NewSnippet => "clipboard.action.new_snippet",
        };
        i18n::t(key, lang).to_string()
    }

    /// 已有的同名快捷键（没有的不写）。
    fn hint(self) -> Option<&'static str> {
        match self {
            MenuAction::Copy => Some("↵"),
            MenuAction::Favorite | MenuAction::Unfavorite => Some("Ctrl+D"),
            MenuAction::Pin | MenuAction::Unpin => Some("Ctrl+P"),
            MenuAction::Delete => Some("Del"),
            MenuAction::EditSnippet => Some("Ctrl+E"),
            MenuAction::NewSnippet => Some("Ctrl+N"),
        }
    }
}

/// 透镜正文的类型（决定正文高度与画法）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LensForm {
    Text,
    Code,
    Color,
    Link,
    Image,
}

#[derive(Debug, Clone, Copy)]
struct LensSpec {
    form: LensForm,
    body_h: f32,
}

/// 列表里的一行：分组标题或条目。
enum RenderRow {
    Header(String),
    Entry(usize, Entry),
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

/// 剪贴板面板根视图；同时是文本输入实体（搜索 / 片段编辑 / 占位符输入）。
pub struct ClipboardPanel {
    store: Rc<RefCell<ClipboardStore>>,
    config: Config,
    _events: Sender<DaemonEvent>,
    focus_handle: FocusHandle,
    scope: Scope,
    entries: Vec<Entry>,
    selected: usize,
    scroll_top: usize,
    status: Option<String>,
    /// 动作菜单（Ctrl+K）
    menu_open: bool,
    menu_index: usize,
    /// 本地时区偏移（秒），构造时读一次，用来算分组日期
    tz_offset: i64,
    mode: Mode,
    search: InputState,
    editor_name: InputState,
    editor_body: InputState,
    snippet_input: InputState,
    last_layout: Option<ShapedLine>,
    last_bounds: Option<Bounds<Pixels>>,
    last_field: Option<FieldId>,
    last_field_layout: Option<ShapedLine>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FieldId {
    Search,
    EditorName,
    EditorBody,
    SnippetInput,
}

impl ClipboardPanel {
    pub fn new(
        store: Rc<RefCell<ClipboardStore>>,
        events: Sender<DaemonEvent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let config = kitty_core::config::load();
        let was_active = Rc::new(std::cell::Cell::new(window.is_window_active()));
        cx.observe_window_activation(window, move |_panel, window, cx| {
            if window.is_window_active() {
                crate::ime::switch_english_after_focus(cx);
                was_active.set(true);
            } else if was_active.get() {
                window.remove_window();
            }
        })
        .detach();
        let retention = config.clipboard.retention_days;
        let extra = filter::excluded_list(&config.clipboard.excluded_apps);
        let extra_refs: Vec<&str> = extra.iter().map(String::as_str).collect();
        {
            let mut store = store.borrow_mut();
            let _ = store.enforce_retention(kitty_core::launcher::now(), retention);
            let _ = extra_refs;
        }
        let mut panel = ClipboardPanel {
            store,
            config,
            _events: events,
            focus_handle: cx.focus_handle(),
            scope: Scope::All,
            entries: Vec::new(),
            selected: 0,
            scroll_top: 0,
            status: None,
            menu_open: false,
            menu_index: 0,
            tz_offset: local_offset_secs(),
            mode: Mode::List,
            search: InputState::default(),
            editor_name: InputState::default(),
            editor_body: InputState::default(),
            snippet_input: InputState::default(),
            last_layout: None,
            last_bounds: None,
            last_field: None,
            last_field_layout: None,
        };
        panel.reload(cx);
        panel
    }

    fn lang(&self) -> Language {
        self.config.language
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let query = self.search.content.clone();
        let scope = self.scope;
        let result = {
            let store = self.store.borrow();
            if scope == Scope::Snippets {
                store.snippets(&query).map(|list| {
                    list.into_iter().map(Entry::Snippet).collect::<Vec<_>>()
                })
            } else {
                store.clips(scope, &query).map(|list| {
                    list.into_iter().map(Entry::Clip).collect::<Vec<_>>()
                })
            }
        };
        self.entries = match result {
            Ok(entries) => entries,
            Err(e) => {
                eprintln!("kittytools: 读取剪贴板失败: {e}");
                Vec::new()
            }
        };
        if self.selected >= self.entries.len() {
            self.selected = self.entries.len().saturating_sub(1);
        }
        if self.scroll_top > self.selected {
            self.scroll_top = self.selected;
        }
        // 菜单项依赖当前条目，重载后夹紧下标
        let menu_len = self.menu_actions().len();
        if self.menu_index >= menu_len {
            self.menu_index = 0;
        }
        cx.notify();
    }

    fn set_scope(&mut self, scope: Scope, window: &mut Window, cx: &mut Context<Self>) {
        self.scope = scope;
        self.selected = 0;
        self.scroll_top = 0;
        self.status = None;
        self.menu_open = false;
        self.reload(cx);
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn active_state(&self) -> &InputState {
        match &self.mode {
            Mode::List => &self.search,
            Mode::Editor {
                focus: EditorField::Name,
                ..
            } => &self.editor_name,
            Mode::Editor {
                focus: EditorField::Body,
                ..
            } => &self.editor_body,
            Mode::Input { .. } => &self.snippet_input,
        }
    }

    fn active_state_mut(&mut self) -> &mut InputState {
        match &mut self.mode {
            Mode::List => &mut self.search,
            Mode::Editor {
                focus: EditorField::Name,
                ..
            } => &mut self.editor_name,
            Mode::Editor {
                focus: EditorField::Body,
                ..
            } => &mut self.editor_body,
            Mode::Input { .. } => &mut self.snippet_input,
        }
    }

    fn active_field(&self) -> FieldId {
        match &self.mode {
            Mode::List => FieldId::Search,
            Mode::Editor {
                focus: EditorField::Name,
                ..
            } => FieldId::EditorName,
            Mode::Editor {
                focus: EditorField::Body,
                ..
            } => FieldId::EditorBody,
            Mode::Input { .. } => FieldId::SnippetInput,
        }
    }

    fn input_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.mode {
            Mode::List => {
                self.selected = 0;
                self.scroll_top = 0;
                self.status = None;
                self.menu_open = false;
                self.reload(cx);
            }
            _ => {
                self.status = None;
                cx.notify();
            }
        }
        window.notify_text_input_changed(&self.focus_handle);
    }

    /// 单个条目在列表里占据的高度（分组标题 + 行 + 展开的透镜 + 间距）。
    fn block_height(&self, idx: usize) -> f32 {
        let Some(entry) = self.entries.get(idx) else {
            return 0.0;
        };
        let mut h = ROW_HEIGHT + ROW_GAP;
        let new_day = idx == 0
            || local_day(entry_time(entry), self.tz_offset)
                != local_day(entry_time(&self.entries[idx - 1]), self.tz_offset);
        if new_day {
            h += GROUP_HEADER_HEIGHT + ROW_GAP;
        }
        if self.config.clipboard.show_preview && idx == self.selected {
            h += lens_total(lens_spec(entry, self.config.clipboard.image_rows));
        }
        h
    }

    /// 按前缀和调 scroll_top：从 scroll_top 到选中行（含展开的透镜）的累计高度不超预算。
    fn ensure_visible(&mut self) {
        let budget = VISIBLE_ROWS as f32 * (ROW_HEIGHT + ROW_GAP) + GROUP_HEADER_HEIGHT + ROW_GAP;
        if self.selected < self.scroll_top {
            self.scroll_top = self.selected;
        }
        let last = self.selected.min(self.entries.len().saturating_sub(1));
        let mut total = 0.0f32;
        for i in self.scroll_top..=last {
            total += self.block_height(i);
        }
        while total > budget && self.scroll_top < self.selected {
            total -= self.block_height(self.scroll_top);
            self.scroll_top += 1;
        }
    }

    // —— 键盘动作 ——

    fn prev(&mut self, _: &Prev, _window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.mode, Mode::List) || self.entries.is_empty() {
            return;
        }
        if self.menu_open {
            if self.menu_index > 0 {
                self.menu_index -= 1;
            }
            cx.notify();
            return;
        }
        if self.selected > 0 {
            self.selected -= 1;
        }
        self.ensure_visible();
        self.status = None;
        cx.notify();
    }

    fn next(&mut self, _: &Next, _window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.mode, Mode::List) || self.entries.is_empty() {
            return;
        }
        if self.menu_open {
            if self.menu_index + 1 < self.menu_actions().len() {
                self.menu_index += 1;
            }
            cx.notify();
            return;
        }
        if self.selected + 1 < self.entries.len() {
            self.selected += 1;
        }
        self.ensure_visible();
        self.status = None;
        cx.notify();
    }

    fn confirm(&mut self, _: &Confirm, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu_open {
            if let Some(action) = self.menu_actions().get(self.menu_index).copied() {
                self.run_menu_action(action, window, cx);
            }
            return;
        }
        match self.mode.clone() {
            Mode::List => self.copy_selected(window, cx),
            Mode::Editor { edit_id, focus } => {
                let name = self.editor_name.content.trim().to_string();
                let body = self.editor_body.content.clone();
                if body.trim().is_empty() {
                    self.status = Some(i18n::t("clipboard.snippet.empty", self.lang()).to_string());
                    cx.notify();
                    return;
                }
                let now = kitty_core::launcher::now();
                let result = {
                    let mut store = self.store.borrow_mut();
                    store.save_snippet(edit_id.as_deref(), &name, &body, now)
                };
                match result {
                    Ok(_) => {
                        self.mode = Mode::List;
                        let _ = focus;
                        self.scope = Scope::Snippets;
                        self.search.set(String::new());
                        self.selected = 0;
                        self.scroll_top = 0;
                        self.status = None;
                        self.reload(cx);
                        window.notify_text_input_changed(&self.focus_handle);
                    }
                    Err(e) => {
                        self.status = Some(e);
                        cx.notify();
                    }
                }
            }
            Mode::Input {
                snippet: s,
                labels,
                index,
                mut values,
            } => {
                values.push(self.snippet_input.content.clone());
                if index + 1 < labels.len() {
                    self.mode = Mode::Input {
                        snippet: s,
                        labels,
                        index: index + 1,
                        values,
                    };
                    self.snippet_input.set(String::new());
                    self.status = None;
                    window.notify_text_input_changed(&self.focus_handle);
                    cx.notify();
                } else {
                    let expanded = snippet::expand(
                        &s.body,
                        kitty_core::launcher::now(),
                        &snippet::uuid_v4(),
                        &values,
                    );
                    self.copy_text(expanded, window, cx);
                }
            }
        }
    }

    fn dismiss(&mut self, _: &Dismiss, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu_open {
            self.menu_open = false;
            cx.notify();
            return;
        }
        match self.mode {
            Mode::List => window.remove_window(),
            Mode::Editor { .. } | Mode::Input { .. } => {
                self.mode = Mode::List;
                self.status = None;
                self.reload(cx);
                window.notify_text_input_changed(&self.focus_handle);
            }
        }
    }

    fn switch_scope(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = match self.scope {
            Scope::All => Scope::Favorites,
            Scope::Favorites => Scope::Snippets,
            Scope::Snippets => Scope::All,
        };
        self.set_scope(next, window, cx);
    }

    fn tab(&mut self, _: &Tab, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu_open {
            return;
        }
        match &mut self.mode {
            Mode::List => self.switch_scope(window, cx),
            Mode::Editor { focus, .. } => {
                *focus = match focus {
                    EditorField::Name => EditorField::Body,
                    EditorField::Body => EditorField::Name,
                };
                window.notify_text_input_changed(&self.focus_handle);
                cx.notify();
            }
            Mode::Input { .. } => {}
        }
    }

    fn toggle_favorite(&mut self, _: &ToggleFavorite, _window: &mut Window, cx: &mut Context<Self>) {
        if self.menu_open || !matches!(self.mode, Mode::List) {
            return;
        }
        self.do_toggle_favorite(cx);
    }

    fn do_toggle_favorite(&mut self, cx: &mut Context<Self>) {
        let Some(Entry::Clip(clip)) = self.entries.get(self.selected).cloned() else {
            return;
        };
        let result = {
            let mut store = self.store.borrow_mut();
            store.toggle_favorite(&clip.id)
        };
        match result {
            Ok(added) => {
                self.status = Some(
                    i18n::t(
                        if added {
                            "clipboard.favorite.added"
                        } else {
                            "clipboard.favorite.removed"
                        },
                        self.lang(),
                    )
                    .to_string(),
                );
                self.reload(cx);
            }
            Err(e) => self.status = Some(e),
        }
        cx.notify();
    }

    fn toggle_pinned(&mut self, _: &TogglePinned, _window: &mut Window, cx: &mut Context<Self>) {
        if self.menu_open || !matches!(self.mode, Mode::List) {
            return;
        }
        self.do_toggle_pinned(cx);
    }

    fn do_toggle_pinned(&mut self, cx: &mut Context<Self>) {
        let Some(Entry::Clip(clip)) = self.entries.get(self.selected).cloned() else {
            return;
        };
        let now = kitty_core::launcher::now();
        let result = {
            let mut store = self.store.borrow_mut();
            store.toggle_pinned(&clip.id, now)
        };
        match result {
            Ok(pinned) => {
                self.status = Some(
                    i18n::t(
                        if pinned {
                            "clipboard.pinned.on"
                        } else {
                            "clipboard.pinned.off"
                        },
                        self.lang(),
                    )
                    .to_string(),
                );
                self.reload(cx);
            }
            Err(e) => self.status = Some(e),
        }
        cx.notify();
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu_open {
            return;
        }
        if !matches!(self.mode, Mode::List) {
            self.delete_forward(window, cx);
            return;
        }
        self.do_delete(cx);
    }

    fn do_delete(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = self.entries.get(self.selected).cloned() else {
            return;
        };
        let result = {
            let mut store = self.store.borrow_mut();
            match entry {
                Entry::Clip(clip) => store.delete_clip(&clip.id),
                Entry::Snippet(s) => store.delete_snippet(&s.id),
            }
        };
        match result {
            Ok(_) => {
                self.status = Some(i18n::t("clipboard.deleted", self.lang()).to_string());
                self.reload(cx);
            }
            Err(e) => self.status = Some(e),
        }
        cx.notify();
    }

    fn new_snippet(&mut self, _: &NewSnippet, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu_open || !matches!(self.mode, Mode::List) {
            return;
        }
        self.do_new_snippet(window, cx);
    }

    fn do_new_snippet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor_name.set(String::new());
        self.editor_body.set(String::new());
        self.mode = Mode::Editor {
            edit_id: None,
            focus: EditorField::Name,
        };
        self.status = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn edit_snippet(&mut self, _: &EditSnippet, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu_open || !matches!(self.mode, Mode::List) {
            return;
        }
        self.do_edit_snippet(window, cx);
    }

    fn do_edit_snippet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Entry::Snippet(s)) = self.entries.get(self.selected).cloned() else {
            if !self.entries.is_empty() {
                self.status =
                    Some(i18n::t("clipboard.edit.need_snippet", self.lang()).to_string());
                cx.notify();
            }
            return;
        };
        self.editor_name.set(s.name.clone());
        self.editor_body.set(s.body.clone());
        self.mode = Mode::Editor {
            edit_id: Some(s.id),
            focus: EditorField::Body,
        };
        self.status = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn click_entry(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        if idx >= self.entries.len() {
            return;
        }
        self.selected = idx;
        self.menu_open = false;
        self.copy_selected(window, cx);
    }

    // —— 动作菜单（Ctrl+K）——

    /// 当前选中项可用的动作列表（无选中项时为空）。
    fn menu_actions(&self) -> Vec<MenuAction> {
        let mut list = Vec::new();
        let Some(entry) = self.entries.get(self.selected) else {
            return list;
        };
        list.push(MenuAction::Copy);
        match entry {
            Entry::Clip(clip) => {
                list.push(if clip.favorite {
                    MenuAction::Unfavorite
                } else {
                    MenuAction::Favorite
                });
                list.push(if clip.is_pinned() {
                    MenuAction::Unpin
                } else {
                    MenuAction::Pin
                });
                list.push(MenuAction::Delete);
            }
            Entry::Snippet(_) => {
                list.push(MenuAction::Delete);
                list.push(MenuAction::EditSnippet);
            }
        }
        list.push(MenuAction::NewSnippet);
        list
    }

    fn open_menu(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.mode, Mode::List) || self.entries.is_empty() {
            return;
        }
        self.menu_open = true;
        self.menu_index = 0;
        cx.notify();
    }

    fn toggle_menu(&mut self, _: &Actions, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.mode, Mode::List) {
            return;
        }
        if self.menu_open {
            self.menu_open = false;
            cx.notify();
        } else {
            self.open_menu(window, cx);
        }
    }

    fn run_menu_action(
        &mut self,
        action: MenuAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu_open = false;
        match action {
            MenuAction::Copy => self.copy_selected(window, cx),
            MenuAction::Favorite | MenuAction::Unfavorite => self.do_toggle_favorite(cx),
            MenuAction::Pin | MenuAction::Unpin => self.do_toggle_pinned(cx),
            MenuAction::Delete => self.do_delete(cx),
            MenuAction::EditSnippet => self.do_edit_snippet(window, cx),
            MenuAction::NewSnippet => self.do_new_snippet(window, cx),
        }
        cx.notify();
    }

    fn copy_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.entries.get(self.selected).cloned() else {
            return;
        };
        match entry {
            Entry::Clip(clip) if clip.kind == ClipKind::Image => {
                let bytes = {
                    let store = self.store.borrow();
                    store.read_image(&clip)
                };
                match bytes {
                    Some(bytes) => self.copy_image(bytes, window, cx),
                    None => {
                        self.status =
                            Some(i18n::t("clipboard.copy_failed", self.lang()).to_string());
                        cx.notify();
                    }
                }
            }
            Entry::Clip(clip) => {
                if let Some(text) = clip.text {
                    self.copy_text(text, window, cx);
                }
            }
            Entry::Snippet(s) => {
                let labels = snippet::input_placeholders(&s.body);
                if labels.is_empty() {
                    let expanded = snippet::expand(
                        &s.body,
                        kitty_core::launcher::now(),
                        &snippet::uuid_v4(),
                        &[],
                    );
                    self.copy_text(expanded, window, cx);
                } else {
                    self.snippet_input.set(String::new());
                    self.mode = Mode::Input {
                        snippet: s,
                        labels,
                        index: 0,
                        values: Vec::new(),
                    };
                    self.status = None;
                    window.notify_text_input_changed(&self.focus_handle);
                    cx.notify();
                }
            }
        }
    }

    fn copy_text(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let now = kitty_core::launcher::now();
        self.store
            .borrow_mut()
            .suppress_own_write("text", &text, now);
        if write_clipboard(&["--type", "text/plain"], text.as_bytes()).is_ok() {
            notify_copied(self.lang());
            window.remove_window();
        } else {
            self.status = Some(i18n::t("clipboard.copy_failed", self.lang()).to_string());
            cx.notify();
        }
    }

    fn copy_image(&mut self, bytes: Vec<u8>, window: &mut Window, cx: &mut Context<Self>) {
        let now = kitty_core::launcher::now();
        let encoded = kitty_core::clipboard::base64::encode(&bytes);
        self.store
            .borrow_mut()
            .suppress_own_write("image", &encoded, now);
        if write_clipboard(&["--type", "image/png"], &bytes).is_ok() {
            notify_copied(self.lang());
            window.remove_window();
        } else {
            self.status = Some(i18n::t("clipboard.copy_failed", self.lang()).to_string());
            cx.notify();
        }
    }

    // —— 单行输入辅助（按字符边界）——

    fn move_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        self.active_state_mut().selected_range = offset..offset;
        self.active_state_mut().selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        let empty = self.active_state().selected_range.is_empty();
        if empty {
            let cur = self.active_state().cursor_offset();
            let prev = self.active_state().previous_boundary(cur);
            self.move_to(prev, window, cx);
        } else {
            let start = self.active_state().selected_range.start;
            self.move_to(start, window, cx);
        }
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        let empty = self.active_state().selected_range.is_empty();
        if empty {
            let end = self.active_state().selected_range.end;
            let next = self.active_state().next_boundary(end);
            self.move_to(next, window, cx);
        } else {
            let end = self.active_state().selected_range.end;
            self.move_to(end, window, cx);
        }
    }

    fn home(&mut self, _: &Home, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, window, cx);
    }

    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<Self>) {
        let end = self.active_state().content.len();
        self.move_to(end, window, cx);
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        let end = self.active_state().content.len();
        self.active_state_mut().selected_range = 0..end;
        self.active_state_mut().selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_state().selected_range.is_empty() {
            let cur = self.active_state().cursor_offset();
            let prev = self.active_state().previous_boundary(cur);
            if prev == cur {
                window.play_system_bell();
                return;
            }
            let st = self.active_state_mut();
            st.selected_range = prev..cur;
            st.selection_reversed = false;
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn delete_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_state().selected_range.is_empty() {
            let cur = self.active_state().cursor_offset();
            let next = self.active_state().next_boundary(cur);
            if next == cur {
                window.play_system_bell();
                return;
            }
            let st = self.active_state_mut();
            st.selected_range = cur..next;
            st.selection_reversed = false;
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let text = text.replace(['\n', '\r'], " ");
            self.replace_text_in_range(None, &text, window, cx);
        }
    }

    fn copy(&mut self, _: &Copy, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.active_state().selected_range.is_empty() {
            let text = self.active_state().content
                [self.active_state().selected_range.clone()]
            .to_string();
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.active_state().selected_range.is_empty() {
            let text = self.active_state().content
                [self.active_state().selected_range.clone()]
            .to_string();
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.replace_text_in_range(None, "", window, cx);
        }
    }

    // —— 录入事件（布局渲染用）——

    fn sync_field_layout(
        &mut self,
        field: FieldId,
        line: ShapedLine,
        bounds: Bounds<Pixels>,
        window: &mut Window,
    ) {
        self.last_field = Some(field);
        self.last_field_layout = Some(line);
        if field == self.active_field() {
            self.last_layout = self.last_field_layout.clone();
            self.last_bounds = Some(bounds);
            let _ = window;
        }
    }
}

/// 绘制单行输入框的文字、光标与选区。
struct FieldElement {
    panel: Entity<ClipboardPanel>,
    field: FieldId,
    placeholder: SharedString,
}

struct FieldPrepaint {
    line: Option<ShapedLine>,
    cursor: Option<PaintQuad>,
    selection: Option<PaintQuad>,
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
        let panel = self.panel.read(cx);
        let state = match self.field {
            FieldId::Search => &panel.search,
            FieldId::EditorName => &panel.editor_name,
            FieldId::EditorBody => &panel.editor_body,
            FieldId::SnippetInput => &panel.snippet_input,
        };
        let content = SharedString::from(state.content.clone());
        let placeholder = self.placeholder.clone();
        let selected_range = state.selected_range.clone();
        let cursor = state.cursor_offset();
        let marked_range = state.marked_range.clone();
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
        let (selection, cursor_quad) = if content.is_empty() {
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
        let focus_handle = self.panel.read(cx).focus_handle.clone();
        let is_active = self.panel.read(cx).active_field() == self.field;
        if is_active {
            window.handle_input(
                &focus_handle,
                ElementInputHandler::new(bounds, self.panel.clone()),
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
        self.panel.update(cx, |panel, _cx| {
            panel.sync_field_layout(self.field, line, bounds, window);
        });
    }
}

impl EntityInputHandler for ClipboardPanel {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let st = self.active_state();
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
        let st = self.active_state();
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
        let st = self.active_state_mut();
        st.selected_range = st.range_from_utf16(&range_utf16);
        st.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn text_length_utf16(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<usize> {
        Some(self.active_state().content.encode_utf16().count())
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        let st = self.active_state();
        st.marked_range.as_ref().map(|r| st.range_to_utf16(r))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.active_state_mut().marked_range = None;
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
        let range = {
            let st = self.active_state();
            range_utf16
                .as_ref()
                .map(|r| st.range_from_utf16(r))
                .or_else(|| st.marked_range.clone())
                .unwrap_or_else(|| st.selected_range.clone())
        };
        self.active_state_mut().replace(range, new_text);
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
        let (range, insertion_start_utf16) = {
            let st = self.active_state();
            let range = range_utf16
                .as_ref()
                .map(|r| st.range_from_utf16(r))
                .or_else(|| st.marked_range.clone())
                .unwrap_or_else(|| st.selected_range.clone());
            let start = st.offset_to_utf16(range.start);
            (range, start)
        };
        let st = self.active_state_mut();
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
        self.input_changed(window, cx);
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let st = self.active_state();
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
        let st = self.active_state();
        let line_point = self.last_bounds?.localize(&point)?;
        let last_layout = self.last_layout.as_ref()?;
        if last_layout.text.as_ref() != st.content.as_str() {
            return None;
        }
        let utf8_index = last_layout.closest_index_for_x(line_point.x);
        Some(st.offset_to_utf16(utf8_index))
    }
}

impl Focusable for ClipboardPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ClipboardPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = self.lang();
        let width = px(self.config.launcher.panel_width as f32);
        let centered = self.config.launcher.panel_position == "center";
        match self.mode.clone() {
            Mode::List => self.render_list(lang, width, centered, cx),
            Mode::Editor { focus, .. } => self.render_editor(lang, width, centered, focus, cx),
            Mode::Input { labels, index, .. } => {
                self.render_input(lang, width, centered, &labels, index, cx)
            }
        }
    }
}

impl ClipboardPanel {
    fn render_list(
        &mut self,
        lang: Language,
        width: Pixels,
        centered: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        if self.scroll_top >= self.entries.len() {
            self.scroll_top = 0;
        }
        let visible: Vec<(usize, Entry)> = self
            .entries
            .iter()
            .enumerate()
            .skip(self.scroll_top)
            .take(VISIBLE_ROWS)
            .map(|(i, e)| (i, e.clone()))
            .collect();
        let now = kitty_core::launcher::now();
        let images_dir = self.store.borrow().images_dir().to_path_buf();
        let tz = self.tz_offset;
        let today = local_day(now, tz);
        let query = self.search.content.clone();
        let show_preview = self.config.clipboard.show_preview;
        let image_rows = self.config.clipboard.image_rows;

        // 按本地日期分组（不额外查库）：只给可见窗口里的条目插分组标题
        let mut rows: Vec<RenderRow> = Vec::new();
        let mut last_day: Option<i64> = None;
        for (idx, entry) in &visible {
            let day = local_day(entry_time(entry), tz);
            if last_day != Some(day) {
                rows.push(RenderRow::Header(day_title(day, today, lang)));
                last_day = Some(day);
            }
            rows.push(RenderRow::Entry(*idx, entry.clone()));
        }

        // 前缀和：容器上内边距 8、行间距 4；选中行高 = 行高 + 展开高度
        let mut layout: Vec<RenderRow> = Vec::new();
        let mut highlight: Option<(f32, f32)> = None;
        // 每个分组标题的顶边位置（吸顶判定用）
        let mut header_tops: Vec<(f32, String)> = Vec::new();
        let mut y = 8.0f32;
        for (pos, row) in rows.into_iter().enumerate() {
            if pos > 0 {
                y += ROW_GAP;
            }
            let h = match &row {
                RenderRow::Header(title) => {
                    header_tops.push((y, title.clone()));
                    GROUP_HEADER_HEIGHT
                }
                RenderRow::Entry(idx, entry) => {
                    let mut h = ROW_HEIGHT;
                    if show_preview && *idx == self.selected {
                        h += lens_total(lens_spec(entry, image_rows));
                    }
                    h
                }
            };
            if matches!(&row, RenderRow::Entry(idx, _) if *idx == self.selected) {
                highlight = Some((y, h));
            }
            layout.push(row);
            y += h;
        }

        // 吸顶分组标题：列表是按条目索引切片渲染（不是像素滚动），窗口首行永远是顶部组的标题
        // 且位于可视区顶部，所以滚动偏移恒为 0；若将来改成像素滚动，把下面的偏移换成实际偏移即可。
        let scroll_offset = 0.0f32;
        let mut sticky: Option<String> = None;
        for (i, (top, title)) in header_tops.iter().enumerate() {
            let next_top = header_tops.get(i + 1).map_or(f32::MAX, |(t, _)| *t);
            // 滚动位置落在这一组的范围内，且该组标题的顶边已被推出上边界
            if *top < scroll_offset && scroll_offset < next_top {
                sticky = Some(title.clone());
                break;
            }
        }

        let mut list = div().relative().flex().flex_col().gap_1().py_2().px_2();
        if let Some((top, h)) = highlight {
            list = list.child(
                div()
                    .absolute()
                    .left(px(8.0))
                    .right(px(8.0))
                    .top(px(top))
                    .h(px(h))
                    .rounded(px(8.0))
                    .bg(rgb(SELECTED_FILL))
                    .with_spring(
                        "clipboard-highlight",
                        SpringAnimation::new(style::glide_spring()).to(px(top)),
                        |el, value: Pixels| el.top(value),
                    ),
            );
        }
        if layout.is_empty() {
            list = list.child(
                div()
                    .h(px(120.0))
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child(i18n::t("clipboard.empty", lang)),
            );
        }
        for row in layout {
            match row {
                RenderRow::Header(title) => {
                    list = list.child(
                        div()
                            .h(px(GROUP_HEADER_HEIGHT))
                            .px_3()
                            .flex()
                            .items_center()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(MUTED))
                            .child(title),
                    );
                }
                RenderRow::Entry(idx, entry) => {
                    let is_selected = idx == self.selected;
                    let row = div()
                        .id(("clip-entry", idx))
                        .h(px(ROW_HEIGHT))
                        .w_full()
                        .px_3()
                        .rounded(px(8.0))
                        .flex()
                        .items_center()
                        .gap_3()
                        .when(!is_selected, |el| {
                            el.bg(rgb(BG)).hover(|s| s.bg(rgb(HOVER_FILL)))
                        });
                    let content = match &entry {
                        Entry::Clip(clip) => {
                            render_clip_row(row, clip, &images_dir, now, lang, is_selected)
                        }
                        Entry::Snippet(s) => render_snippet_row(row, s, lang, is_selected),
                    };
                    let mut item = div()
                        .id(("clip-item", idx))
                        .w_full()
                        .flex()
                        .flex_col()
                        .on_click(cx.listener(move |this, _: &gpui::ClickEvent, window, cx| {
                            this.click_entry(idx, window, cx);
                        }));
                    item = item.child(content);
                    if is_selected && show_preview {
                        item = item.child(render_lens(
                            &entry,
                            &images_dir,
                            &query,
                            lang,
                            image_rows,
                            cx,
                        ));
                    }
                    list = list.child(item);
                }
            }
        }
        // 吸顶标题叠在最上面：不透明 BG + 下分隔线，滚到其下方的行被盖住
        if let Some(title) = sticky {
            list = list.child(
                div()
                    .absolute()
                    .left(px(0.0))
                    .right(px(0.0))
                    .top(px(8.0))
                    .h(px(GROUP_HEADER_HEIGHT))
                    .px_3()
                    .flex()
                    .items_center()
                    .bg(rgb(BG))
                    .border_b_1()
                    .border_color(rgb(DIVIDER))
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(MUTED))
                    .child(title),
            );
        }

        let hint = self
            .status
            .clone()
            .unwrap_or_else(|| i18n::t("clipboard.hint.navigate", lang).to_string());
        let hint_color = if self.status.is_some() { BRAND_INK } else { MUTED };

        let tabs = div()
            .h(px(40.0))
            .px_3()
            .flex()
            .items_center()
            .border_b_1()
            .border_color(rgb(DIVIDER))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .p(px(2.0))
                    .rounded(px(8.0))
                    .bg(rgb(SEG_BG))
                    .child(self.tab_button(Scope::All, "clipboard.tab.all", lang, cx))
                    .child(self.tab_button(Scope::Favorites, "clipboard.tab.favorites", lang, cx))
                    .child(self.tab_button(Scope::Snippets, "clipboard.tab.snippets", lang, cx)),
            );

        let panel = style::panel_base()
            .relative()
            .w(width)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_panel_down))
            .child(self.search_bar(
                SharedString::from(i18n::t("clipboard.placeholder", lang)),
                cx,
            ))
            .child(tabs)
            .child(list)
            .child(style::footbar(
                div().text_color(rgb(hint_color)).child(hint),
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_color(rgb(MUTED))
                            .child(i18n::t(self.scope_key(), lang)),
                    )
                    .child(style::keycap("↑↓", false))
                    .child(style::keycap("↵", true))
                    .child(
                        div()
                            .id("clipboard-actions")
                            .h(px(24.0))
                            .px_2()
                            .rounded(px(style::RADIUS_CONTROL))
                            .flex()
                            .items_center()
                            .gap_1()
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.bg(rgb(HOVER_FILL)))
                            .on_click(cx.listener(|this, _: &gpui::ClickEvent, window, cx| {
                                this.open_menu(window, cx);
                            }))
                            .child(
                                div()
                                    .text_color(rgb(MUTED))
                                    .child(i18n::t("clipboard.actions", lang)),
                            )
                            .child(style::keycap("Ctrl+K", true)),
                    ),
            ))
            .child(self.render_menu(lang, cx))
            .with_animation("clipboard-panel-in", style::fade_in(), |el, t| {
                el.opacity(t).top(px((1.0 - t) * 6.0))
            });

        div()
            .id("clipboard-root")
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .when(centered, |el| el.justify_center())
            .when(!centered, |el| el.pt(px(110.0)))
            .key_context("Clipboard")
            .track_focus(&self.focus_handle)
            .cursor(CursorStyle::Arrow)
            .on_action(cx.listener(Self::prev))
            .on_action(cx.listener(Self::next))
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::dismiss))
            .on_action(cx.listener(Self::tab))
            .on_action(cx.listener(Self::toggle_favorite))
            .on_action(cx.listener(Self::toggle_pinned))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::new_snippet))
            .on_action(cx.listener(Self::edit_snippet))
            .on_action(cx.listener(Self::toggle_menu))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_backdrop_down))
            .child(panel)
            .into_any_element()
    }

    fn render_editor(
        &mut self,
        lang: Language,
        width: Pixels,
        centered: bool,
        focus: EditorField,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let title = match &self.mode {
            Mode::Editor { edit_id: Some(_), .. } => i18n::t("clipboard.snippet.edit", lang),
            _ => i18n::t("clipboard.snippet.new", lang),
        };
        let status = self.status.clone();
        let panel = style::panel_base()
            .relative()
            .w(width)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_panel_down))
            .child(
                div()
                    .h(px(56.0))
                    .px_4()
                    .flex()
                    .items_center()
                    .border_b_1()
                    .border_color(rgb(DIVIDER))
                    .text_lg()
                    .text_color(rgb(TEXT))
                    .child(title),
            )
            .child(
                div()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(self.labeled_field(
                        i18n::t("clipboard.snippet.name", lang),
                        FieldId::EditorName,
                        SharedString::from(i18n::t("clipboard.snippet.name", lang)),
                        focus == EditorField::Name,
                        cx,
                    ))
                    .child(self.labeled_field(
                        i18n::t("clipboard.snippet.body", lang),
                        FieldId::EditorBody,
                        SharedString::from(i18n::t("clipboard.snippet.body", lang)),
                        focus == EditorField::Body,
                        cx,
                    )),
            )
            .child(style::footbar(
                div()
                    .text_color(rgb(if status.is_some() { BRAND_INK } else { MUTED }))
                    .child(
                        status.unwrap_or_else(|| {
                            i18n::t("clipboard.snippet.save_hint", lang).to_string()
                        }),
                    ),
                style::keycap("↵", true),
            ))
            .with_animation("clipboard-editor-in", style::fade_in(), |el, t| {
                el.opacity(t).top(px((1.0 - t) * 6.0))
            });

        div()
            .id("clipboard-editor-root")
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .when(centered, |el| el.justify_center())
            .when(!centered, |el| el.pt(px(110.0)))
            .key_context("Clipboard")
            .track_focus(&self.focus_handle)
            .cursor(CursorStyle::Arrow)
            .on_action(cx.listener(Self::prev))
            .on_action(cx.listener(Self::next))
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::dismiss))
            .on_action(cx.listener(Self::tab))
            .on_action(cx.listener(Self::toggle_favorite))
            .on_action(cx.listener(Self::toggle_pinned))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::new_snippet))
            .on_action(cx.listener(Self::edit_snippet))
            .on_action(cx.listener(Self::toggle_menu))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_backdrop_down))
            .child(panel)
            .into_any_element()
    }

    fn render_input(
        &mut self,
        lang: Language,
        width: Pixels,
        centered: bool,
        labels: &[String],
        index: usize,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let label = labels
            .get(index)
            .cloned()
            .unwrap_or_default();
        let shown = if label.is_empty() {
            i18n::t("clipboard.snippet.input", lang).replace("{label}", "输入")
        } else {
            i18n::t("clipboard.snippet.input", lang).replace("{label}", &label)
        };
        let panel = style::panel_base()
            .relative()
            .w(width)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_panel_down))
            .child(
                div()
                    .h(px(56.0))
                    .px_4()
                    .flex()
                    .items_center()
                    .border_b_1()
                    .border_color(rgb(DIVIDER))
                    .text_lg()
                    .text_color(rgb(TEXT))
                    .child(shown),
            )
            .child(
                div().p_4().child(
                    div()
                        .h(px(44.0))
                        .px_3()
                        .rounded(px(10.0))
                        .bg(rgb(INPUT_BG))
                        .border_1()
                        .border_color(rgb(if self.last_field == Some(FieldId::SnippetInput) {
                            BRAND
                        } else {
                            FIELD_BORDER
                        }))
                        .flex()
                        .items_center()
                        .text_color(rgb(TEXT))
                        .cursor(CursorStyle::IBeam)
                        .on_mouse_down(MouseButton::Left, cx.listener(Self::on_panel_down))
                        .child(
                            div()
                                .w_full()
                                .line_height(px(24.0))
                                .text_size(px(16.0))
                                .child(FieldElement {
                                    panel: cx.entity(),
                                    field: FieldId::SnippetInput,
                                    placeholder: SharedString::from(""),
                                }),
                        ),
                ),
            )
            .child(style::footbar(
                div()
                    .text_color(rgb(MUTED))
                    .child(i18n::t("clipboard.snippet.input_hint", lang)),
                style::keycap("↵", true),
            ))
            .with_animation("clipboard-input-in", style::fade_in(), |el, t| {
                el.opacity(t).top(px((1.0 - t) * 6.0))
            });

        div()
            .id("clipboard-input-root")
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .when(centered, |el| el.justify_center())
            .when(!centered, |el| el.pt(px(110.0)))
            .key_context("Clipboard")
            .track_focus(&self.focus_handle)
            .cursor(CursorStyle::Arrow)
            .on_action(cx.listener(Self::prev))
            .on_action(cx.listener(Self::next))
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::dismiss))
            .on_action(cx.listener(Self::tab))
            .on_action(cx.listener(Self::toggle_favorite))
            .on_action(cx.listener(Self::toggle_pinned))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::new_snippet))
            .on_action(cx.listener(Self::edit_snippet))
            .on_action(cx.listener(Self::toggle_menu))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_backdrop_down))
            .child(panel)
            .into_any_element()
    }

    fn search_bar(&self, placeholder: SharedString, cx: &mut Context<Self>) -> gpui::AnyElement {
        div()
            .h(px(56.0))
            .px_4()
            .flex()
            .items_center()
            .border_b_1()
            .border_color(rgb(DIVIDER))
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_panel_down))
            .child(
                div()
                    .w_full()
                    .line_height(px(28.0))
                    .text_size(px(20.0))
                    .text_color(rgb(TEXT))
                    .child(FieldElement {
                        panel: cx.entity(),
                        field: FieldId::Search,
                        placeholder,
                    }),
            )
            .into_any_element()
    }

    fn labeled_field(
        &self,
        label: &str,
        field: FieldId,
        placeholder: SharedString,
        focused: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(label.to_string()),
            )
            .child(
                div()
                    .h(px(44.0))
                    .px_3()
                    .rounded(px(10.0))
                    .bg(rgb(INPUT_BG))
                    .border_1()
                    .border_color(rgb(if focused { BRAND } else { FIELD_BORDER }))
                    .flex()
                    .items_center()
                    .text_color(rgb(TEXT))
                    .cursor(CursorStyle::IBeam)
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_panel_down))
                    .child(
                        div()
                            .w_full()
                            .line_height(px(24.0))
                            .text_size(px(16.0))
                            .child(FieldElement {
                                panel: cx.entity(),
                                field,
                                placeholder,
                            }),
                    ),
            )
            .into_any_element()
    }

    fn tab_button(
        &self,
        scope: Scope,
        key: &'static str,
        lang: Language,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let active = self.scope == scope;
        div()
            .id(key)
            .h(px(26.0))
            .px_3()
            .rounded(px(6.0))
            .flex()
            .items_center()
            .text_xs()
            .text_color(rgb(if active { TEXT } else { TEXT_SECONDARY }))
            .bg(rgb(if active { BG } else { SEG_BG }))
            .when(active, |el| {
                el.shadow(vec![BoxShadow::new(
                    px(0.0),
                    px(1.0),
                    hsla(0.0, 0.0, 0.0, 0.16),
                )
                .blur_radius(px(3.0))])
            })
            .hover(move |s| s.bg(rgb(if active { BG } else { SEG_HOVER })))
            .child(i18n::t(key, lang))
            .on_click(cx.listener(move |this, _: &gpui::ClickEvent, window, cx| {
                this.set_scope(scope, window, cx);
            }))
            .into_any_element()
    }

    fn scope_key(&self) -> &'static str {
        match self.scope {
            Scope::All => "clipboard.tab.all",
            Scope::Favorites => "clipboard.tab.favorites",
            Scope::Snippets => "clipboard.tab.snippets",
        }
    }

    /// 动作菜单浮层（Ctrl+K）：贴在底栏右上方，针对当前选中项。
    fn render_menu(&self, lang: Language, cx: &mut Context<Self>) -> gpui::AnyElement {
        if !self.menu_open {
            return div().into_any_element();
        }
        let actions = self.menu_actions();
        if actions.is_empty() {
            return div().into_any_element();
        }
        let current = self.menu_index.min(actions.len() - 1);
        let mut menu = div()
            .id("clipboard-menu")
            .occlude()
            .absolute()
            .right(px(8.0))
            .bottom(px(44.0))
            .w(px(228.0))
            .p(px(4.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .bg(rgb(CARD_BG))
            .border_1()
            .border_color(rgb(DIVIDER))
            .rounded(px(style::RADIUS_CARD))
            .shadow(style::floating_shadow())
            .with_animation("clipboard-menu-in", style::fade_in(), |el, t| {
                el.opacity(t)
            });
        for (i, action) in actions.into_iter().enumerate() {
            let selected = i == current;
            let mut item = div()
                .id(("clipboard-menu-item", i))
                .h(px(28.0))
                .px_2()
                .rounded(px(style::RADIUS_CONTROL))
                .flex()
                .items_center()
                .justify_between()
                .cursor(CursorStyle::PointingHand)
                .when(selected, |el| el.bg(rgb(SELECTED_FILL)))
                .when(!selected, |el| el.hover(|s| s.bg(rgb(HOVER_FILL))))
                .on_click(cx.listener(move |this, _: &gpui::ClickEvent, window, cx| {
                    this.menu_index = i;
                    this.run_menu_action(action, window, cx);
                }))
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(TEXT))
                        .child(action.label(lang)),
                );
            if let Some(hint) = action.hint() {
                item = item.child(style::keycap(hint, false));
            }
            menu = menu.child(item);
        }
        menu.into_any_element()
    }

    fn on_panel_down(&mut self, _: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        cx.stop_propagation();
        cx.notify();
    }

    fn on_backdrop_down(&mut self, _: &MouseDownEvent, window: &mut Window, _cx: &mut Context<Self>) {
        window.remove_window();
    }
}

/// 条目的时间戳（剪贴板：复制时间；片段：创建时间），用于按天分组。
fn entry_time(entry: &Entry) -> f64 {
    match entry {
        Entry::Clip(clip) => clip.copied_at,
        Entry::Snippet(s) => s.created_at,
    }
}

/// 本地时区的「天序号」（日零点为界）。
fn local_day(ts: f64, tz_offset_secs: i64) -> i64 {
    let secs = ts as i64 + tz_offset_secs;
    secs.div_euclid(86400)
}

/// 分组标题：今天 / 昨天 / 本地日期（中文 M月D日，英文 M/D）。
fn day_title(day: i64, today: i64, lang: Language) -> String {
    if day == today {
        return i18n::t("clipboard.group.today", lang).to_string();
    }
    if day == today - 1 {
        return i18n::t("clipboard.group.yesterday", lang).to_string();
    }
    let (_y, m, d) = civil_from_days(day);
    match lang {
        Language::ZhHans => format!("{m}月{d}日"),
        Language::En => format!("{m}/{d}"),
    }
}

/// 天序号 → 公历年月日（Howard Hinnant 算法，不引入日期依赖）。
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// 解析颜色文本：`#RRGGBB` 或 `0xAARRGGBB`，返回 (r, g, b, a)。
fn parse_color(text: &str) -> Option<(u8, u8, u8, u8)> {
    let t = text.trim();
    if let Some(rest) = t.strip_prefix('#') {
        if rest.len() != 6 {
            return None;
        }
        let v = u32::from_str_radix(rest, 16).ok()?;
        return Some((
            ((v >> 16) & 0xff) as u8,
            ((v >> 8) & 0xff) as u8,
            (v & 0xff) as u8,
            255,
        ));
    }
    let rest = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X"))?;
    if rest.len() != 8 {
        return None;
    }
    let v = u32::from_str_radix(rest, 16).ok()?;
    Some((
        ((v >> 16) & 0xff) as u8,
        ((v >> 8) & 0xff) as u8,
        (v & 0xff) as u8,
        ((v >> 24) & 0xff) as u8,
    ))
}

/// 短文本：无换行且不超过 60 字（两行高就够）。
fn is_short_text(text: &str) -> bool {
    let t = text.trim();
    t.chars().count() <= 60 && !t.contains('\n')
}

/// 代码 / JSON 的简单启发式（不做语法着色）。
fn looks_like_code(text: &str) -> bool {
    let t = text.trim();
    if t.starts_with('{') || t.starts_with('[') {
        if serde_json::from_str::<serde_json::Value>(t).is_ok() {
            return true;
        }
    }
    if t.lines().count() >= 2 {
        const MARKERS: [&str; 6] = ["fn ", "def ", "function ", "let ", "const ", "SELECT "];
        if MARKERS.iter().any(|m| t.contains(m)) {
            return true;
        }
    }
    false
}

fn classify_text(text: &str) -> LensForm {
    let t = text.trim();
    if parse_color(t).is_some() {
        return LensForm::Color;
    }
    if looks_like_code(t) {
        return LensForm::Code;
    }
    if (t.starts_with("http://") || t.starts_with("https://")) && !t.contains(char::is_whitespace) {
        return LensForm::Link;
    }
    LensForm::Text
}

/// 透镜正文区高度（查表，参考 Lens.bodyHeight）。
fn lens_spec(entry: &Entry, image_rows: bool) -> LensSpec {
    let (form, text) = match entry {
        Entry::Clip(clip) if clip.kind == ClipKind::Image => (LensForm::Image, ""),
        Entry::Clip(clip) => {
            let t = clip.text.as_deref().unwrap_or("");
            (classify_text(t), t)
        }
        Entry::Snippet(s) => (classify_text(&s.body), s.body.as_str()),
    };
    let body_h = match form {
        LensForm::Image => {
            if image_rows {
                0.0
            } else {
                108.0
            }
        }
        LensForm::Color => 72.0,
        LensForm::Code => 128.0,
        LensForm::Link => 90.0,
        LensForm::Text => {
            if is_short_text(text) {
                36.0
            } else {
                90.0
            }
        }
    };
    LensSpec { form, body_h }
}

/// 透镜总高 = 正文区 + 元信息行 + 底部。
fn lens_total(spec: LensSpec) -> f32 {
    spec.body_h + LENS_META_HEIGHT + LENS_BOTTOM
}

/// 从第一个命中处摘出约 120 字的窗口；返回（摘录文本，命中在摘录里的字节范围）。
fn excerpt(text: &str, query: &str) -> (String, Option<Range<usize>>) {
    let all: Vec<char> = text.trim().chars().collect();
    let head = |limit: usize| -> String {
        let s: String = all.iter().take(limit).collect();
        if all.len() > limit {
            format!("{s}…")
        } else {
            s
        }
    };
    let q = query.trim();
    if q.is_empty() {
        return (head(400), None);
    }
    let lower = text.to_lowercase();
    let ql = q.to_lowercase();
    let Some(hit_byte) = lower.find(&ql) else {
        return (head(400), None);
    };
    let hit_char = lower[..hit_byte].chars().count();
    let q_chars = ql.chars().count().max(1);
    let start = hit_char.saturating_sub(40);
    let end = (start + 120).min(all.len());
    if start >= all.len() {
        return (head(400), None);
    }
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    let prefix_bytes = out.len();
    let rel_start = prefix_bytes
        + all[start..hit_char.min(end)]
            .iter()
            .map(|c| c.len_utf8())
            .sum::<usize>();
    let rel_end = rel_start
        + all[hit_char.min(end)..(hit_char + q_chars).min(end)]
            .iter()
            .map(|c| c.len_utf8())
            .sum::<usize>();
    let slice: String = all[start..end].iter().collect();
    out.push_str(&slice);
    let range = if rel_end > rel_start {
        Some(rel_start..rel_end)
    } else {
        None
    };
    (out, range)
}

/// 透镜正文文本（命中词用 BRAND_INK 高亮）。
fn body_text_element(text: String, hit: Option<Range<usize>>) -> gpui::AnyElement {
    match hit {
        Some(range) => StyledText::new(text)
            .with_highlights(vec![(
                range,
                HighlightStyle {
                    color: Some(rgb(BRAND_INK).into()),
                    font_weight: Some(FontWeight::SEMIBOLD),
                    ..Default::default()
                },
            )])
            .into_any_element(),
        None => div().child(text).into_any_element(),
    }
}

/// 颜色胶囊：点一下把该值复制到剪贴板（复用现有 wl-copy 路径）。
fn color_capsule(index: usize, value: String, cx: &mut Context<ClipboardPanel>) -> gpui::AnyElement {
    let copied = value.clone();
    div()
        .id(("clipboard-color", index))
        .h(px(20.0))
        .px_2()
        .rounded(px(style::RADIUS_MINI))
        .bg(rgb(INPUT_BG))
        .flex()
        .items_center()
        .text_xs()
        .text_color(rgb(TEXT_SECONDARY))
        .cursor(CursorStyle::PointingHand)
        .hover(|s| s.bg(rgb(SELECTED_FILL)))
        .on_click(cx.listener(move |this, _: &gpui::ClickEvent, window, cx| {
            cx.stop_propagation();
            this.copy_text(copied.clone(), window, cx);
        }))
        .child(value)
        .into_any_element()
}

/// 选中行原地展开的透镜（LensView）：正文区 + 元信息行 22 + 底 8。
/// 左边对齐行标题列（行 px_3 12 + 图标 40 + gap 12 = 64），右内边距 10。
fn render_lens(
    entry: &Entry,
    images_dir: &std::path::Path,
    query: &str,
    lang: Language,
    image_rows: bool,
    cx: &mut Context<ClipboardPanel>,
) -> gpui::AnyElement {
    let spec = lens_spec(entry, image_rows);
    let (source, ts, text) = match entry {
        Entry::Clip(clip) => (
            source_label(clip, lang),
            clip.copied_at,
            clip.text.as_deref().unwrap_or(""),
        ),
        Entry::Snippet(s) => {
            let name = if s.name.trim().is_empty() {
                i18n::t("clipboard.tab.snippets", lang).to_string()
            } else {
                preview(&s.name, 40)
            };
            (name, s.updated_at, s.body.as_str())
        }
    };
    let meta = i18n::t("clipboard.lens.meta", lang)
        .replace("{source}", &source)
        .replace("{time}", &snippet::format_timestamp(ts));

    let mut body = div().w_full().h(px(spec.body_h)).overflow_hidden();
    match spec.form {
        LensForm::Color => {
            let (r, g, b, a) = parse_color(text).unwrap_or((0, 0, 0, 255));
            let swatch = div()
                .size(px(56.0))
                .rounded(px(8.0))
                .bg(rgb(((r as u32) << 16) | ((g as u32) << 8) | b as u32))
                .border_1()
                .border_color(rgb(DIVIDER));
            let values = [
                format!("#{r:02x}{g:02x}{b:02x}"),
                format!("rgb({r}, {g}, {b})"),
                format!("rgba({r}, {g}, {b}, {:.2})", a as f32 / 255.0),
                format!("#{r:02x}{g:02x}{b:02x}{a:02x}"),
            ];
            let mut capsules = div().flex().flex_col().gap_1();
            for (i, value) in values.into_iter().enumerate() {
                capsules = capsules.child(div().flex().items_center().gap_1().child(color_capsule(
                    i,
                    value,
                    cx,
                )));
            }
            body = div().w_full().h(px(spec.body_h)).overflow_hidden().flex().items_center().gap_3();
            body = body.child(swatch).child(capsules);
        }
        LensForm::Image => {
            let path = match entry {
                Entry::Clip(clip) => clip.image_file.as_ref().map(|f| images_dir.join(f)),
                Entry::Snippet(_) => None,
            };
            match path {
                Some(p) if p.exists() => {
                    body = body.child(
                        img(p)
                            .h(px(spec.body_h))
                            .w(px(spec.body_h))
                            .object_fit(ObjectFit::Contain),
                    );
                }
                _ => {
                    body = body.child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(i18n::t("clipboard.image", lang)),
                    );
                }
            }
        }
        LensForm::Text | LensForm::Link | LensForm::Code => {
            let (out, hit) = excerpt(text, query);
            let color = if spec.form == LensForm::Link {
                BRAND_INK
            } else {
                TEXT_SECONDARY
            };
            body = body.child(
                div()
                    .w_full()
                    .text_xs()
                    .line_height(px(16.0))
                    .text_color(rgb(color))
                    .child(body_text_element(out, hit)),
            );
        }
    }

    div()
        .w_full()
        .flex()
        .flex_col()
        .pl(px(64.0))
        .pr(px(10.0))
        .when(spec.body_h > 0.0, |el| el.child(body))
        .child(
            div()
                .h(px(LENS_META_HEIGHT))
                .w_full()
                .flex()
                .items_center()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(meta),
        )
        .child(div().h(px(LENS_BOTTOM)))
        .into_any_element()
}

fn render_clip_row(
    row: gpui::Stateful<gpui::Div>,
    clip: &Clip,
    images_dir: &std::path::Path,
    now: f64,
    lang: Language,
    is_selected: bool,
) -> gpui::AnyElement {
    let mut left = div()
        .size(px(40.0))
        .rounded(px(6.0))
        .overflow_hidden()
        .flex()
        .items_center()
        .justify_center();
    let (title, subtitle) = if clip.kind == ClipKind::Image {
        let w = clip.image_width.unwrap_or(0);
        let h = clip.image_height.unwrap_or(0);
        let kb = clip.image_bytes.unwrap_or(0) as f64 / 1024.0;
        let path = clip
            .image_file
            .as_ref()
            .map(|f| images_dir.join(f));
        match path {
            Some(path) if path.exists() => {
                left = left.bg(rgb(0xe5e5ea)).child(
                    img(path)
                        .w(px(40.0))
                        .h(px(40.0))
                        .object_fit(ObjectFit::Contain),
                );
            }
            _ => {
                left = left.bg(rgb(0x32ade6)).text_color(rgb(0xffffff)).child("图");
            }
        }
        (
            format!("{} {}×{} · {:.0} KB", i18n::t("clipboard.image", lang), w, h, kb),
            String::new(),
        )
    } else {
        left = left
            .bg(rgb(style::FAMILY_CLIPBOARD))
            .text_color(rgb(0xffffff))
            .text_sm()
            .child("T");
        (preview(clip.text.as_deref().unwrap_or(""), 140), String::new())
    };
    let source = source_label(clip, lang);
    let time = snippet::format_timestamp(clip.copied_at);
    let sub = if subtitle.is_empty() {
        format!("{source} · {time}")
    } else {
        format!("{subtitle} · {source} · {time}")
    };
    let title_color = TEXT;
    let sub_color = if is_selected { SELECTED_MUTED } else { MUTED };
    let badge_color = BRAND_INK;
    let mut badges = div().flex().items_center().gap_2();
    if clip.is_pinned() {
        badges = badges.child(
            div()
                .text_xs()
                .text_color(rgb(badge_color))
                .child(i18n::t("clipboard.pinned", lang)),
        );
    }
    if clip.favorite {
        badges = badges.child(div().text_xs().text_color(rgb(badge_color)).child("★"));
    }
    let _ = now;
    row.child(left)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .overflow_hidden()
                .child(
                    div()
                        .text_base()
                        .truncate()
                        .text_color(rgb(title_color))
                        .child(title),
                )
                .child(
                    div()
                        .text_xs()
                        .truncate()
                        .text_color(rgb(sub_color))
                        .child(sub),
                ),
        )
        .child(badges)
        .into_any_element()
}

fn render_snippet_row(
    row: gpui::Stateful<gpui::Div>,
    s: &Snippet,
    lang: Language,
    is_selected: bool,
) -> gpui::AnyElement {
    let title = if s.name.trim().is_empty() {
        preview(&s.body, 60)
    } else {
        s.name.clone()
    };
    let title_color = TEXT;
    let sub_color = if is_selected { SELECTED_MUTED } else { MUTED };
    row.child(
        div()
            .size(px(40.0))
            .rounded(px(style::tile_radius(40.0)))
            .bg(rgb(style::FAMILY_TRANSLATE))
            .flex()
            .items_center()
            .justify_center()
            .text_sm()
            .text_color(rgb(0xffffff))
            .child(
                i18n::t("clipboard.tab.snippets", lang)
                    .chars()
                    .next()
                    .unwrap_or('片')
                    .to_string(),
            ),
    )
    .child(
        div()
            .flex()
            .flex_col()
            .flex_1()
            .overflow_hidden()
            .child(
                div()
                    .text_base()
                    .truncate()
                    .text_color(rgb(title_color))
                    .child(title),
            )
            .child(
                div()
                    .text_xs()
                    .truncate()
                    .text_color(rgb(sub_color))
                    .child(preview(&s.body, 140)),
            ),
    )
    .into_any_element()
}

fn preview(text: &str, max_chars: usize) -> String {
    let single: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let trimmed = single.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        let cut: String = trimmed.chars().take(max_chars).collect();
        format!("{cut}…")
    }
}

fn source_label(clip: &Clip, lang: Language) -> String {
    if let Some(title) = clip.source_title.as_ref().map(|s| s.trim()).filter(|s| !s.is_empty()) {
        return preview(title, 40);
    }
    if let Some(app) = clip.source.as_ref().map(|s| s.trim()).filter(|s| !s.is_empty()) {
        return preview(app, 40);
    }
    i18n::t("clipboard.unknown_source", lang).to_string()
}

/// 把内容写入系统剪贴板（wl-copy）。成功返回 Ok。
fn write_clipboard(args: &[&str], data: &[u8]) -> Result<(), String> {
    let mut child = Command::new("wl-copy")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(data).map_err(|e| e.to_string())?;
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("wl-copy 退出码 {:?}", status.code()))
    }
}

fn notify_copied(lang: Language) {
    let msg = i18n::t("clipboard.copied", lang).to_string();
    std::thread::spawn(move || {
        let _ = Command::new("notify-send")
            .arg("Kitty Tools")
            .arg(msg)
            .status();
    });
}

/// 把一次扩展上报的剪贴板变化写入存储（UI 线程与无界面模式共用）。
pub fn record_capture(
    store: &mut ClipboardStore,
    config: &Config,
    kind: &str,
    payload: &str,
    source: &str,
    title: &str,
) -> kitty_core::clipboard::RecordResult {
    let now = kitty_core::launcher::now();
    let extra = filter::excluded_list(&config.clipboard.excluded_apps);
    let excluded: Vec<&str> = extra.iter().map(String::as_str).collect();
    let src = filter::Source::new(source, title);
    store
        .capture_payload(
            kind,
            payload,
            &src,
            now,
            config.clipboard.retention_days,
            &excluded,
        )
        .unwrap_or(kitty_core::clipboard::RecordResult::Skipped("store-error"))
}
