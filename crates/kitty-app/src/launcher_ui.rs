//! 启动器面板（GPUI，透明全屏覆盖层上的浮窗）。
//!
//! 布局照参考的 `LauncherPanelView`：搜索栏 56、行高 40、分组标题 28、底栏 36，
//! 宽度取 `config.launcher.panelWidth`（默认 720）。纯逻辑在 `kitty-core::launcher`，
//! 这里负责输入（含中文 IME）、分组列表、键盘导航与执行动作。

use crate::dbus_server::DaemonEvent;
use crate::style;
use gpui::prelude::*;
use gpui::{
    actions, div, fill, point, px, relative, rgb, size, AnimationExt, App, Bounds, ClipboardItem,
    Context, CursorStyle, Element, ElementId, ElementInputHandler, Entity, EntityInputHandler,
    FocusHandle, Focusable, GlobalElementId, InspectorElementId, KeyBinding, LayoutId, MouseButton,
    MouseDownEvent, PaintQuad, Pixels, Point, ShapedLine, SharedString, SpringAnimation, Style,
    TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window,
};
use kitty_core::config;
use kitty_core::i18n;
use kitty_core::launcher::items::{Group, Kind, LauncherItem, Run};
use kitty_core::launcher::{self, paths, usage, LauncherState};
use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::process::{Command, Output};
use std::sync::mpsc::Sender;

actions!(
    launcher,
    [
        Prev,
        Next,
        Confirm,
        Complete,
        GoUp,
        Dismiss,
        ToggleFavorite,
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
    ]
);

/// 注册启动器需要的按键绑定（键盘上下文 `Launcher`）。
pub fn bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("up", Prev, Some("Launcher")),
        KeyBinding::new("down", Next, Some("Launcher")),
        KeyBinding::new("enter", Confirm, Some("Launcher")),
        KeyBinding::new("tab", Complete, Some("Launcher")),
        KeyBinding::new("shift-tab", GoUp, Some("Launcher")),
        KeyBinding::new("escape", Dismiss, Some("Launcher")),
        KeyBinding::new("ctrl-d", ToggleFavorite, Some("Launcher")),
        KeyBinding::new("backspace", Backspace, Some("Launcher")),
        KeyBinding::new("delete", Delete, Some("Launcher")),
        KeyBinding::new("left", Left, Some("Launcher")),
        KeyBinding::new("right", Right, Some("Launcher")),
        KeyBinding::new("home", Home, Some("Launcher")),
        KeyBinding::new("end", End, Some("Launcher")),
        KeyBinding::new("ctrl-a", SelectAll, Some("Launcher")),
        KeyBinding::new("ctrl-v", Paste, Some("Launcher")),
        KeyBinding::new("ctrl-c", Copy, Some("Launcher")),
        KeyBinding::new("ctrl-x", Cut, Some("Launcher")),
    ]
}

// 浅色 macOS 聚焦搜索风格配色。
use crate::style::{
    BG, BRAND, BRAND_INK, DIM, DIVIDER, HOVER_FILL, MUTED, SELECTED_FILL, SELECTED_MUTED, SELECTION_BG,
    TEXT, WARNING,
};

/// 列表最多显示 8 行（分组标题也算一行）。
const VISIBLE_ROWS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    Header(Group),
    Item(usize),
}

/// 启动器面板根视图；同时是文本输入实体（单行输入 + IME）。
pub struct LauncherPanel {
    state: LauncherState,
    events: Sender<DaemonEvent>,
    focus_handle: FocusHandle,
    // —— 单行输入状态（照 gpui examples/input.rs 精简，按字符边界移动）——
    content: String,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    last_layout: Option<ShapedLine>,
    last_bounds: Option<Bounds<Pixels>>,
    // —— 结果与选择 ——
    results: Vec<LauncherItem>,
    selected: usize,
    scroll_top: usize,
    armed: Option<String>,
    status: Option<String>,
}

impl LauncherPanel {
    pub fn new(
        events: Sender<DaemonEvent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let config = config::load();
        let mut state = LauncherState::new(&config);
        let now = launcher::now();
        let mut results = launcher::search("", &mut state, now);
        results.sort_by_key(|i| i.group.order());
        // 失焦自动关闭：先等窗口真正激活过一次，避免创建瞬间的 inactive 事件误关。
        let was_active = Rc::new(Cell::new(window.is_window_active()));
        cx.observe_window_activation(window, move |_panel, window, cx| {
            if window.is_window_active() {
                crate::ime::switch_english_after_focus(cx);
                was_active.set(true);
            } else if was_active.get() {
                window.remove_window();
            }
        })
        .detach();
        LauncherPanel {
            state,
            events,
            focus_handle: cx.focus_handle(),
            content: String::new(),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            last_layout: None,
            last_bounds: None,
            results,
            selected: 0,
            scroll_top: 0,
            armed: None,
            status: None,
        }
    }

    fn lang(&self) -> kitty_core::config::Language {
        self.state.lang
    }

    fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        let mut last: Option<Group> = None;
        for (i, item) in self.results.iter().enumerate() {
            if last != Some(item.group) {
                rows.push(Row::Header(item.group));
                last = Some(item.group);
            }
            rows.push(Row::Item(i));
        }
        rows
    }

    fn ensure_visible(&mut self) {
        let rows = self.rows();
        let Some(pos) = rows
            .iter()
            .position(|r| matches!(r, Row::Item(i) if *i == self.selected))
        else {
            self.scroll_top = 0;
            return;
        };
        if pos < self.scroll_top {
            self.scroll_top = pos;
        }
        if pos >= self.scroll_top + VISIBLE_ROWS {
            self.scroll_top = pos + 1 - VISIBLE_ROWS;
        }
    }

    /// 查询词变化：重算结果、回到第一项。
    fn query_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = launcher::now();
        self.results = launcher::search(&self.content, &mut self.state, now);
        self.results.sort_by_key(|i| i.group.order());
        self.selected = 0;
        self.scroll_top = 0;
        self.armed = None;
        self.status = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn set_query(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.content = text;
        self.selected_range = self.content.len()..self.content.len();
        self.selection_reversed = false;
        self.marked_range = None;
        self.query_changed(window, cx);
    }

    // —— 键盘动作 ——

    fn prev(&mut self, _: &Prev, _window: &mut Window, cx: &mut Context<Self>) {
        if self.results.is_empty() {
            return;
        }
        if self.selected > 0 {
            self.selected -= 1;
        }
        self.armed = None;
        self.ensure_visible();
        cx.notify();
    }

    fn next(&mut self, _: &Next, _window: &mut Window, cx: &mut Context<Self>) {
        if self.results.is_empty() {
            return;
        }
        if self.selected + 1 < self.results.len() {
            self.selected += 1;
        }
        self.armed = None;
        self.ensure_visible();
        cx.notify();
    }

    fn confirm(&mut self, _: &Confirm, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_or_complete(window, cx);
    }

    fn confirm_or_complete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.results.get(self.selected).cloned() else {
            return;
        };
        if item.run.is_none() {
            if let Some(text) = item.completion.clone() {
                self.set_query(text, window, cx);
            }
            return;
        }
        if let Some(text) = item.confirm.clone() {
            let key = usage::item_id(&item);
            if self.armed.as_deref() != Some(key.as_str()) {
                self.armed = Some(key);
                self.status = Some(text);
                cx.notify();
                return;
            }
            self.armed = None;
        }
        self.execute(item, window, cx);
    }

    fn complete(&mut self, _: &Complete, window: &mut Window, cx: &mut Context<Self>) {
        let completion = if self.results.first().map(|i| i.kind) == Some(Kind::Path) {
            paths::complete(&self.results, self.selected)
        } else {
            self.results
                .get(self.selected)
                .and_then(|i| i.completion.clone())
        };
        if let Some(text) = completion {
            self.set_query(text, window, cx);
        }
    }

    fn go_up(&mut self, _: &GoUp, window: &mut Window, cx: &mut Context<Self>) {
        if paths::is_path_query(&self.content) {
            let parent = paths::parent_query(&self.content);
            if parent != self.content {
                self.set_query(parent, window, cx);
            }
        }
    }

    fn dismiss(&mut self, _: &Dismiss, window: &mut Window, _cx: &mut Context<Self>) {
        window.remove_window();
    }

    fn toggle_favorite(
        &mut self,
        _: &ToggleFavorite,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = self.results.get(self.selected).cloned() else {
            return;
        };
        if !item.kind.records_usage() {
            return;
        }
        let id = usage::item_id(&item);
        let was_favorite = self.state.usage.is_favorite(&id);
        let added = self.state.usage.toggle_favorite(&id);
        if !added && !was_favorite {
            self.status = Some(i18n::t("launcher.favorite.full", self.lang()).to_string());
        } else {
            let key = if added {
                "launcher.favorite.added"
            } else {
                "launcher.favorite.removed"
            };
            self.status = Some(i18n::t(key, self.lang()).to_string());
        }
        if let Err(e) = self.state.usage.save() {
            eprintln!("kittytools: 保存使用记录失败: {e}");
        }
        cx.notify();
    }

    fn click_item(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        if idx >= self.results.len() {
            return;
        }
        self.selected = idx;
        self.confirm_or_complete(window, cx);
    }

    fn on_backdrop_down(
        &mut self,
        _: &MouseDownEvent,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        window.remove_window();
    }

    fn on_panel_down(&mut self, _: &MouseDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
    }

    // —— 执行动作 ——

    fn execute(&mut self, item: LauncherItem, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.content.clone();
        if item.kind.records_usage() {
            self.state.record_use(&item, &query, launcher::now());
        }
        let Some(run) = item.run.clone() else {
            return;
        };
        match run {
            Run::OpenUrl(url) => {
                spawn_open(&url);
                window.remove_window();
            }
            Run::OpenPath(path) => {
                spawn_open(&path);
                window.remove_window();
            }
            Run::Spawn(argv) => match spawn_program(&argv) {
                Ok(()) => window.remove_window(),
                Err(e) => {
                    self.status = Some(format!("{}: {e}", argv.join(" ")));
                    cx.notify();
                }
            },
            Run::Shell(cmd) => {
                let mut command = Command::new("sh");
                command.arg("-c").arg(cmd);
                if let Err(e) = command.spawn() {
                    self.status = Some(format!("sh: {e}"));
                    cx.notify();
                } else {
                    window.remove_window();
                }
            }
            Run::Copy(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                window.remove_window();
            }
            Run::Script {
                interpreter,
                path,
                args,
                mode,
            } => self.run_script(interpreter, path, args, mode, window, cx),
            Run::DaemonAction(name) => {
                let is_quit = name == "quit";
                let event = if is_quit {
                    DaemonEvent::Quit
                } else if name == "translate" {
                    DaemonEvent::TranslateRequested {
                        text: String::new(),
                    }
                } else if name == "screenshot" {
                    DaemonEvent::TakeScreenshot
                } else if name == "screenshot-history" {
                    DaemonEvent::OpenScreenshotHistory
                } else {
                    DaemonEvent::OpenWindow
                };
                let _ = self.events.send(event);
                if is_quit {
                    window.remove_window();
                } else {
                    // 打开设置窗口时先保留启动器一会儿：Wayland 的 xdg-activation
                    // 需要最近一次输入事件的 serial，启动器窗口和焦点还在时
                    // 设置窗口才能顺利拿到 token 并前置。
                    cx.spawn_in(window, async move |this, cx| {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(500))
                            .await;
                        let _ = this.update_in(cx, |_panel, window, _cx| {
                            window.remove_window();
                        });
                    })
                    .detach();
                }
            }
        }
    }

    fn run_script(
        &mut self,
        interpreter: Vec<String>,
        path: String,
        args: Vec<String>,
        mode: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let task = cx.background_executor().spawn(async move {
            let mut command = if interpreter.is_empty() {
                Command::new(&path)
            } else {
                let mut c = Command::new(&interpreter[0]);
                c.args(&interpreter[1..]);
                c.arg(&path);
                c
            };
            command.args(&args);
            command.output()
        });
        if mode == "none" {
            // 不关心输出：跑完即走
            cx.background_executor().spawn(async move {
                let _ = task.await;
            }).detach();
            window.remove_window();
            return;
        }
        let lang = self.lang();
        self.status = Some(i18n::t("launcher.script.running", lang).to_string());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let output = task.await;
            let _ = this.update(cx, |panel, cx| {
                panel.on_script_done(output, cx);
            });
        })
        .detach();
    }

    fn on_script_done(&mut self, result: std::io::Result<Output>, cx: &mut Context<Self>) {
        let lang = self.lang();
        match result {
            Ok(out) if out.status.success() => {
                let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if text.is_empty() {
                    self.status = Some(i18n::t("launcher.script.done", lang).to_string());
                } else {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                    let mut preview: String = text.chars().take(80).collect();
                    if text.chars().count() > 80 {
                        preview.push('…');
                    }
                    self.status = Some(format!(
                        "{} · {preview}",
                        i18n::t("launcher.script.copied", lang)
                    ));
                }
            }
            Ok(out) => {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                let preview: String = err.chars().take(80).collect();
                self.status = Some(format!(
                    "{}: {preview}",
                    i18n::t("launcher.script.failed", lang)
                ));
            }
            Err(e) => {
                self.status = Some(format!(
                    "{}: {e}",
                    i18n::t("launcher.script.failed", lang)
                ));
            }
        }
        cx.notify();
    }

    // —— 单行输入辅助（按字符边界）——

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn move_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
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

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let prev = self.previous_boundary(self.cursor_offset());
            self.move_to(prev, window, cx);
        } else {
            let start = self.selected_range.start;
            self.move_to(start, window, cx);
        }
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let next = self.next_boundary(self.selected_range.end);
            self.move_to(next, window, cx);
        } else {
            let end = self.selected_range.end;
            self.move_to(end, window, cx);
        }
    }

    fn home(&mut self, _: &Home, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, window, cx);
    }

    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<Self>) {
        let end = self.content.len();
        self.move_to(end, window, cx);
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        let end = self.content.len();
        self.selected_range = 0..end;
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let prev = self.previous_boundary(self.cursor_offset());
            if prev == self.cursor_offset() {
                window.play_system_bell();
                return;
            }
            let cur = self.cursor_offset();
            self.selected_range = prev..cur;
            self.selection_reversed = false;
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let next = self.next_boundary(self.cursor_offset());
            if next == self.cursor_offset() {
                window.play_system_bell();
                return;
            }
            let cur = self.cursor_offset();
            self.selected_range = cur..next;
            self.selection_reversed = false;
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
        if !self.selected_range.is_empty() {
            let text = self.content[self.selected_range.clone()].to_string();
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            let text = self.content[self.selected_range.clone()].to_string();
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.replace_text_in_range(None, "", window, cx);
        }
    }

    // —— UTF-16 转换（IME / 选区协议用）——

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
}

/// 负责绘制输入框文字、光标与选区，并把输入事件交给 `handle_input`。
struct QueryElement {
    panel: Entity<LauncherPanel>,
}

struct QueryPrepaint {
    line: Option<ShapedLine>,
    cursor: Option<PaintQuad>,
    selection: Option<PaintQuad>,
}

impl Element for QueryElement {
    type RequestLayoutState = ();
    type PrepaintState = QueryPrepaint;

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
        let content = SharedString::from(panel.content.clone());
        let placeholder = SharedString::from(i18n::t("launcher.placeholder", panel.lang()));
        let selected_range = panel.selected_range.clone();
        let cursor = panel.cursor_offset();
        let marked_range = panel.marked_range.clone();
        let style = window.text_style();

        let (display_text, text_color): (SharedString, gpui::Hsla) = if content.is_empty() {
            (placeholder, rgb(DIM).into())
        } else {
            (content, style.color)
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
        let (selection, cursor_quad) = if selected_range.is_empty() {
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
        QueryPrepaint {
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
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.panel.clone()),
            cx,
        );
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

        if focus_handle.is_focused(window) {
            if let Some(cursor) = prepaint.cursor.take() {
                window.paint_quad(cursor);
            }
        }

        self.panel.update(cx, |panel, _cx| {
            panel.last_layout = Some(line);
            panel.last_bounds = Some(bounds);
        });
    }
}

impl EntityInputHandler for LauncherPanel {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_range = self.range_from_utf16(&range_utf16);
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn text_length_utf16(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<usize> {
        Some(self.content.encode_utf16().count())
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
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
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selected_range.clone());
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
        self.query_changed(window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selected_range.clone());
        self.content = format!(
            "{}{}{}",
            &self.content[..range.start],
            new_text,
            &self.content[range.end..]
        );
        if !new_text.is_empty() {
            self.marked_range = Some(range.start..range.start + new_text.len());
        } else {
            self.marked_range = None;
        }
        let insertion_start_utf16 = self.offset_to_utf16(range.start);
        let inserted_len_utf16 = new_text.encode_utf16().count();
        self.selected_range = new_selected_range_utf16
            .map(|selected| {
                self.range_from_utf16(
                    &(insertion_start_utf16 + selected.start.min(inserted_len_utf16)
                        ..insertion_start_utf16 + selected.end.min(inserted_len_utf16)),
                )
            })
            .unwrap_or_else(|| {
                let caret = range.start + new_text.len();
                caret..caret
            });
        self.selection_reversed = false;
        self.query_changed(window, cx);
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let last_layout = self.last_layout.as_ref()?;
        if last_layout.text != self.content {
            return None;
        }
        let range = self.range_from_utf16(&range_utf16);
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
        let line_point = self.last_bounds?.localize(&point)?;
        let last_layout = self.last_layout.as_ref()?;
        if last_layout.text != self.content {
            return None;
        }
        let utf8_index = last_layout.closest_index_for_x(line_point.x);
        Some(self.offset_to_utf16(utf8_index))
    }
}

fn kind_color(kind: Kind) -> u32 {
    match kind {
        Kind::App => style::FAMILY_CLIPBOARD,
        Kind::Action => style::FAMILY_LAUNCHER,
        Kind::System => style::FAMILY_KEYBOARD,
        Kind::Path => 0x32ade6,
        Kind::Search => style::FAMILY_SCREENSHOT,
        Kind::Url => 0x5ac8fa,
        Kind::Calculation => style::FAMILY_COMMAND,
        Kind::Prompt => style::FAMILY_GENERAL,
        Kind::Script => style::FAMILY_TRANSLATE,
        Kind::Process | Kind::Port | Kind::Ip => style::ERROR,
    }
}

fn icon_char(title: &str) -> String {
    title
        .chars()
        .find(|c| !c.is_whitespace())
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_else(|| "?".to_string())
}

impl Focusable for LauncherPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for LauncherPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = self.lang();
        let width = px(self.state.panel_width as f32);
        let centered = self.state.panel_position == "center";

        let rows = self.rows();
        if self.scroll_top >= rows.len() {
            self.scroll_top = 0;
        }
        let visible: Vec<Row> = rows
            .iter()
            .skip(self.scroll_top)
            .take(VISIBLE_ROWS)
            .copied()
            .collect();

        let selected_key = self
            .results
            .get(self.selected)
            .map(usage::item_id)
            .unwrap_or_default();
        let armed = self.armed.clone();
        let status = self.status.clone();
        let selected_group = self
            .results
            .get(self.selected)
            .map(|i| i.group)
            .unwrap_or(Group::Applications);

        // 选中高亮块的位置（相对列表容器；行高 40、分组标题 28、行间距 4、容器上内边距 8）。
        let mut highlight_top: Option<f32> = None;
        let mut y = 8.0_f32;
        for row in &visible {
            match row {
                Row::Header(_) => y += 28.0 + 4.0,
                Row::Item(idx) => {
                    if *idx == self.selected {
                        highlight_top = Some(y);
                        break;
                    }
                    y += 40.0 + 4.0;
                }
            }
        }

        let mut list = div().relative().flex().flex_col().gap_1().py_2().px_2();
        if let Some(top) = highlight_top {
            // 选中底是中性灰中性高亮，不是强调色反白；位置用弹簧滑过去。
            list = list.child(
                div()
                    .absolute()
                    .left(px(8.0))
                    .right(px(8.0))
                    .top(px(top))
                    .h(px(40.0))
                    .rounded(px(8.0))
                    .bg(rgb(SELECTED_FILL))
                    .with_spring(
                        "launcher-highlight",
                        SpringAnimation::new(style::glide_spring()).to(px(top)),
                        |el, value: Pixels| el.top(value),
                    ),
            );
        }
        for row in visible {
            match row {
                Row::Header(group) => {
                    list = list.child(
                        div()
                            .h(px(28.0))
                            .w_full()
                            .px_3()
                            .flex()
                            .items_center()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(i18n::t(group.label_key(), lang)),
                    );
                }
                Row::Item(idx) => {
                    let Some(item) = self.results.get(idx).cloned() else {
                        continue;
                    };
                    let is_selected = idx == self.selected;
                    let item_key = usage::item_id(&item);
                    let is_armed = armed.as_deref() == Some(item_key.as_str())
                        && selected_key == item_key;
                    let subtitle = if is_armed {
                        item.confirm
                            .clone()
                            .unwrap_or_else(|| i18n::t("launcher.script.confirm", lang).to_string())
                    } else {
                        item.subtitle.clone()
                    };
                    let subtitle_color = if is_armed {
                        if is_selected {
                            BRAND_INK
                        } else {
                            WARNING
                        }
                    } else if is_selected {
                        SELECTED_MUTED
                    } else {
                        MUTED
                    };
                    let row = div()
                        .id(idx)
                        .h(px(40.0))
                        .w_full()
                        .px_3()
                        .rounded(px(8.0))
                        .flex()
                        .items_center()
                        .gap_3()
                        .when(!is_selected, |el| {
                            el.bg(rgb(BG)).hover(|style| style.bg(rgb(HOVER_FILL)))
                        })
                        .on_click(cx.listener(move |this, _: &gpui::ClickEvent, window, cx| {
                            this.click_item(idx, window, cx);
                        }))
                        .child(
                            style::kind_tile(26.0, kind_color(item.kind), icon_char(&item.title))
                                .text_sm(),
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
                                        .text_color(rgb(TEXT))
                                        .child(item.title.clone()),
                                )
                                .when(!subtitle.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .text_xs()
                                            .truncate()
                                            .text_color(rgb(subtitle_color))
                                            .child(subtitle.clone()),
                                    )
                                }),
                        );
                    list = list.child(row);
                }
            }
        }

        let hint = status
            .clone()
            .unwrap_or_else(|| i18n::t("launcher.hint.navigate", lang).to_string());
        let hint_color = if status.is_some() { BRAND_INK } else { MUTED };

        let panel = style::panel_base()
            .relative()
            .w(width)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_panel_down))
            // 搜索栏（56 高）
            .child(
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
                            .child(QueryElement {
                                panel: cx.entity(),
                            }),
                    ),
            )
            .child(list)
            // 底栏（36 高）
            .child(style::footbar(
                div().text_color(rgb(hint_color)).child(hint),
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_color(rgb(MUTED))
                            .child(i18n::t(selected_group.label_key(), lang)),
                    )
                    .child(style::keycap("↑↓", false))
                    .child(style::keycap("↵", true)),
            ))
            .with_animation("launcher-panel-in", style::fade_in(), |el, t| {
                el.opacity(t).top(px((1.0 - t) * 6.0))
            });

        div()
            .id("launcher-root")
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .when(centered, |el| el.justify_center())
            .when(!centered, |el| el.pt(px(110.0)))
            .key_context("Launcher")
            .track_focus(&self.focus_handle)
            .cursor(CursorStyle::Arrow)
            .on_action(cx.listener(Self::prev))
            .on_action(cx.listener(Self::next))
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::complete))
            .on_action(cx.listener(Self::go_up))
            .on_action(cx.listener(Self::dismiss))
            .on_action(cx.listener(Self::toggle_favorite))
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
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_backdrop_down))
            .child(panel)
    }
}

/// 用 `xdg-open` 打开网址或文件（不等结束，避免僵尸进程）。
fn spawn_open(target: &str) {
    let mut command = Command::new("xdg-open");
    command.arg(target);
    match command.spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Err(e) => eprintln!("kittytools: xdg-open {target} 失败: {e}"),
    }
}

/// 直接启动程序；成功返回 Ok（进程交给系统回收线程）。
fn spawn_program(argv: &[String]) -> Result<(), String> {
    let Some((program, args)) = argv.split_first() else {
        return Err("空命令".to_string());
    };
    let mut command = Command::new(program);
    command.args(args);
    match command.spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            Ok(())
        }
        Err(e) => Err(e.to_string()),
    }
}
