//! 截图标注编辑器：GPUI 独立窗口，把标注烘进图片后可复制 / 保存 / 钉图 / OCR。
//!
//! - 画布用 `canvas` + `window.paint_image` 显示「原图 + 标注」的合成预览（`kitty-core` 渲染）；
//! - 拖动绘制只画橡皮框，松手才重新渲染预览，保证流畅；
//! - 文字标注通过 `EntityInputHandler` 接收输入法文本（支持中文）。

use crate::dbus_server::DaemonEvent;
use crate::screenshot_ui::{persist_frame_in_full, write_clipboard_image};
use crate::style;
use crate::style::{
    tile_radius, BG, BRAND, BUTTON_BG, CARD_BG, DIVIDER, ERROR, FIELD_BORDER, HOVER_FILL, INPUT_BG,
    MUTED, ON_BRAND, RADIUS_CONTROL, SEG_BG, SEG_HOVER, STAGE_BG, TEXT, TEXT_SECONDARY,
};
use gpui::prelude::*;
use gpui::{
    actions, canvas, div, fill, point, px, rgb, size, AnimationExt, App, Bounds, ClipboardItem,
    Context,
    Corners, CursorStyle, ElementInputHandler, Entity, EntityInputHandler, FocusHandle, Focusable,
    Image, ImageFormat, KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, Point, RenderImage, SharedString, Window,
};
use kitty_core::annotate::{
    render, Annotation, Doc, Shape, TextEngine, Tool, DEFAULT_COLOR, DEFAULT_WIDTH,
};
use kitty_core::config::{Config, Language};
use kitty_core::i18n;
use kitty_core::screenshot::{
    decode_png, encode_png, fit_within, read_png_file, recognize_frame, redact_rects,
    write_png_file, Frame, ScreenshotStore,
};
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, UNIX_EPOCH};

actions!(
    annotate,
    [
        Undo,
        Redo,
        Delete,
        Backspace,
        Dismiss,
        Confirm,
        Save,
        CopyResult,
        Duplicate,
        Fullscreen,
        Zoom
    ]
);

/// 注册标注编辑器的按键绑定（键盘上下文 `Annotate`）。
pub fn bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("escape", Dismiss, Some("Annotate")),
        KeyBinding::new("ctrl-z", Undo, Some("Annotate")),
        KeyBinding::new("ctrl-shift-z", Redo, Some("Annotate")),
        KeyBinding::new("ctrl-y", Redo, Some("Annotate")),
        KeyBinding::new("delete", Delete, Some("Annotate")),
        KeyBinding::new("backspace", Backspace, Some("Annotate")),
        KeyBinding::new("ctrl-s", Save, Some("Annotate")),
        KeyBinding::new("ctrl-c", CopyResult, Some("Annotate")),
        KeyBinding::new("ctrl-d", Duplicate, Some("Annotate")),
        KeyBinding::new("enter", Confirm, Some("Annotate")),
        KeyBinding::new("f11", Fullscreen, Some("Annotate")),
        KeyBinding::new("ctrl-f", Zoom, Some("Annotate")),
    ]
}

// 标注内容用的调色板（用户画的颜色，属于内容色，不来自设计系统）。
const PALETTE: [u32; 6] = [
    0xff3b30, // 红
    0xff9500, // 橙
    0xffcc00, // 黄
    0x34c759, // 绿
    0x007aff, // 蓝
    0xffffff, // 白
];

const MAX_PREVIEW: (u32, u32) = (1600, 1200);

/// 画布四周留白
const CANVAS_PAD: f32 = 8.0;
/// 画布顶部工具栏的上边距
const TOOLBAR_TOP: f32 = 8.0;
/// 工具栏卡片最大宽度
const TOOLBAR_MAX_W: f32 = 720.0;
/// 工具栏两行之间的间隔
const TOOLBAR_GAP: f32 = 4.0;
/// 底栏高度（style::footbar 的 36）
const FOOTBAR_H: f32 = 36.0;

/// 悬浮 tooltip 的小视图（深色药丸）。
struct TipView(SharedString);

impl Render for TipView {
    fn render(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(style::RADIUS_MINI))
            .bg(rgb(0x2c2c2e))
            .text_color(rgb(0xffffff))
            .text_size(px(11.0))
            .child(self.0.clone())
    }
}

#[derive(Clone)]
struct Snapshot {
    annotations: Vec<Annotation>,
    next_id: u64,
}

/// 画布预览共享状态（canvas 闭包是 'static，需要 Rc 共享）。
struct PreviewState {
    base: Frame,
    doc: Doc,
    rev: u64,
    cached: Option<(u64, std::sync::Arc<RenderImage>)>,
    engine: TextEngine,
}

#[derive(Default)]
struct TextInput {
    content: String,
    selected_range: Range<usize>,
    marked_range: Option<Range<usize>>,
}

impl TextInput {
    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8 = 0;
        let mut utf16 = 0;
        for ch in self.content.chars() {
            if utf16 >= offset {
                break;
            }
            utf16 += ch.len_utf16();
            utf8 += ch.len_utf8();
        }
        utf8
    }
    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        let to16 = |off: usize| -> usize {
            let mut utf16 = 0;
            let mut utf8 = 0;
            for ch in self.content.chars() {
                if utf8 >= off {
                    break;
                }
                utf8 += ch.len_utf8();
                utf16 += ch.len_utf16();
            }
            utf16
        };
        to16(range.start)..to16(range.end)
    }
    fn replace(&mut self, range: Range<usize>, new_text: &str) {
        let start = range.start.min(self.content.len());
        let end = range.end.min(self.content.len()).max(start);
        self.content = format!("{}{}{}", &self.content[..start], new_text, &self.content[end..]);
        let caret = start + new_text.len();
        self.selected_range = caret..caret;
        self.marked_range = None;
    }
}

struct EditingText {
    pos: (f32, f32),
    edit_id: Option<u64>,
    input: TextInput,
}

enum DragMode {
    Create(u64),
    Move { id: u64, origin: Shape },
}

struct DragState {
    start: (f32, f32),
    last: (f32, f32),
    mode: DragMode,
    pen: bool,
}

pub struct AnnotateView {
    focus_handle: FocusHandle,
    entity: Entity<Self>,
    lang: Language,
    store: Rc<RefCell<ScreenshotStore>>,
    events: std::sync::mpsc::Sender<DaemonEvent>,
    /// 原图（不含标注，全分辨率）——导出用它。
    base: Frame,
    doc: Doc,
    preview: Rc<RefCell<PreviewState>>,
    /// 当前图片的显示区域（窗口坐标，canvas prepaint 更新）。
    stage: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// 选中标注 / 拖动橡皮框的图片坐标矩形，供 canvas 顶层描边。
    selection_rect: Rc<Cell<Option<(f32, f32, f32, f32)>>>,
    draft_rect: Rc<Cell<Option<(f32, f32, f32, f32)>>>,
    tool: Tool,
    color: u32,
    width: f32,
    option: u8,
    weight: u8,
    selected: Option<u64>,
    drag: Option<DragState>,
    editing: Option<EditingText>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    history_id: Option<i64>,
    /// 当前落盘路径（渲染结果）；`None` 表示还没保存过。
    saved_path: Option<PathBuf>,
    /// 原始未标注底图路径（用于重编辑时做底图）。
    base_path: PathBuf,
    status: Option<String>,
    ocr_rx: Option<Receiver<Result<Vec<(f32, f32, f32, f32)>, String>>>,
    rev: u64,
}

impl Focusable for AnnotateView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl AnnotateView {
    pub fn new(
        path: PathBuf,
        history_id: Option<i64>,
        annotations: String,
        base_path: PathBuf,
        store: Rc<RefCell<ScreenshotStore>>,
        events: std::sync::mpsc::Sender<DaemonEvent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let cfg = kitty_core::config::load();
        let base_file = if base_path.is_file() {
            base_path.clone()
        } else {
            path.clone()
        };
        let base = read_png_file(&base_file).unwrap_or_else(|_| Frame::new(0, 0));
        let doc = if annotations.trim().is_empty() {
            Doc::new(base.width, base.height)
        } else {
            Doc::from_json(&annotations).unwrap_or_else(|| Doc::new(base.width, base.height))
        };
        let focus_handle = cx.focus_handle();
        cx.observe_window_activation(window, |_view, window, cx| {
            if window.is_window_active() {
                crate::ime::switch_english_after_focus(cx);
            }
        })
        .detach();
        window.focus(&focus_handle, cx);
        window.notify_text_input_changed(&focus_handle);
        let entity = cx.entity();
        let preview = Rc::new(RefCell::new(PreviewState {
            base: base.clone(),
            doc: doc.clone(),
            rev: 0,
            cached: None,
            engine: TextEngine::new(),
        }));
        let view = AnnotateView {
            focus_handle,
            entity,
            lang: cfg.language,
            store,
            events,
            base,
            doc,
            preview,
            stage: Rc::new(Cell::new(None)),
            selection_rect: Rc::new(Cell::new(None)),
            draft_rect: Rc::new(Cell::new(None)),
            tool: Tool::Rectangle,
            color: DEFAULT_COLOR,
            width: DEFAULT_WIDTH,
            option: 0,
            weight: 1,
            selected: None,
            drag: None,
            editing: None,
            undo: Vec::new(),
            redo: Vec::new(),
            history_id,
            saved_path: Some(path),
            base_path: base_file,
            status: None,
            ocr_rx: None,
            rev: 0,
        };
        let _ = &view.lang;
        view
    }

    fn t(&self, key: &str) -> String {
        i18n::t(key, self.lang).to_string()
    }

    fn push_undo(&mut self) {
        self.undo.push(Snapshot {
            annotations: self.doc.annotations.clone(),
            next_id: self.doc.next_id,
        });
        if self.undo.len() > 60 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// 提交文档改动：同步预览状态、自增 rev 触发重新渲染。
    fn commit(&mut self, cx: &mut Context<Self>) {
        self.rev += 1;
        {
            let mut p = self.preview.borrow_mut();
            p.doc = self.doc.clone();
            p.rev = self.rev;
        }
        self.sync_overlay();
        cx.notify();
    }

    fn sync_overlay(&mut self) {
        let rect = self
            .selected
            .and_then(|id| self.doc.get(id))
            .map(|a| a.shape.bounds());
        self.selection_rect.set(rect);
        if let Some(drag) = &self.drag {
            let draft = match &drag.mode {
                DragMode::Create(id) => self.doc.get(*id).map(|a| a.shape.bounds()),
                DragMode::Move { .. } => None,
            };
            self.draft_rect.set(draft);
        } else if let Some(editing) = &self.editing {
            self.draft_rect
                .set(Some((editing.pos.0, editing.pos.1 - 8.0, 60.0, 30.0)));
        } else {
            self.draft_rect.set(None);
        }
    }

    fn rendered(&mut self) -> Frame {
        let mut p = self.preview.borrow_mut();
        render(&self.doc, &self.base, &mut p.engine)
    }

    fn png_bytes(&mut self) -> Result<Vec<u8>, String> {
        let frame = self.rendered();
        encode_png(&frame)
    }

    // —— 画布坐标换算 ——

    fn to_image(&self, pos: Point<Pixels>) -> Option<(f32, f32)> {
        let bounds = self.stage.get()?;
        let w = bounds.size.width.as_f32();
        let h = bounds.size.height.as_f32();
        if w <= 0.0 || h <= 0.0 || self.base.width == 0 {
            return None;
        }
        let lx = (pos.x - bounds.origin.x).as_f32() / w * self.base.width as f32;
        let ly = (pos.y - bounds.origin.y).as_f32() / h * self.base.height as f32;
        Some((
            lx.clamp(0.0, self.base.width as f32),
            ly.clamp(0.0, self.base.height as f32),
        ))
    }

    // —— 鼠标交互 ——

    fn on_stage_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.button != MouseButton::Left {
            return;
        }
        window.focus(&self.focus_handle, cx);
        let Some(p) = self.to_image(event.position) else {
            return;
        };
        if self.editing.is_some() {
            self.finish_editing(true, cx);
        }
        // 点选已有标注（画笔/荧光笔/文字/打码/聚光灯总是新画）
        let selectable = !matches!(
            self.tool,
            Tool::Pen | Tool::Highlighter | Tool::Text | Tool::Mosaic | Tool::Spotlight
        );
        if selectable {
            if let Some(hit) = self.doc.hit(p.0, p.1, 10.0) {
                self.selected = Some(hit);
                if self.tool == Tool::Text {
                    if let Some(ann) = self.doc.get(hit) {
                        self.editing = Some(EditingText {
                            pos: (p.0, p.1 - 12.0),
                            edit_id: Some(hit),
                            input: TextInput {
                                content: ann.text.clone(),
                                selected_range: 0..0,
                                marked_range: None,
                            },
                        });
                        window.notify_text_input_changed(&self.focus_handle);
                        let len = self.editing.as_ref().map(|e| e.input.content.len()).unwrap_or(0);
                        if let Some(e) = self.editing.as_mut() {
                            e.input.selected_range = len..len;
                        }
                    }
                } else if let Some(origin) = self.doc.get(hit).map(|ann| ann.shape.clone()) {
                    self.push_undo();
                    self.drag = Some(DragState {
                        start: p,
                        last: p,
                        mode: DragMode::Move { id: hit, origin },
                        pen: false,
                    });
                }
                self.sync_overlay();
                cx.notify();
                return;
            }
        }
        // 新建
        match self.tool {
            Tool::Text => {
                self.selected = None;
                self.editing = Some(EditingText {
                    pos: p,
                    edit_id: None,
                    input: TextInput::default(),
                });
                window.notify_text_input_changed(&self.focus_handle);
                self.sync_overlay();
                cx.notify();
            }
            Tool::Counter => {
                self.push_undo();
                let id = self.doc.push(self.new_annotation(Shape::Counter { x: p.0, y: p.1 }));
                self.selected = Some(id);
                self.commit(cx);
            }
            Tool::Pen | Tool::Highlighter => {
                self.push_undo();
                let shape = if self.tool == Tool::Pen {
                    Shape::Pen {
                        points: vec![[p.0, p.1]],
                    }
                } else {
                    Shape::Highlighter {
                        points: vec![[p.0, p.1]],
                    }
                };
                let id = self.doc.push(self.new_annotation(shape));
                self.selected = Some(id);
                self.drag = Some(DragState {
                    start: p,
                    last: p,
                    mode: DragMode::Create(id),
                    pen: true,
                });
            }
            _ => {
                self.push_undo();
                let shape = self.new_drag_shape(p, p);
                let id = self.doc.push(self.new_annotation(shape));
                self.selected = Some(id);
                self.drag = Some(DragState {
                    start: p,
                    last: p,
                    mode: DragMode::Create(id),
                    pen: false,
                });
                self.sync_overlay();
                cx.notify();
            }
        }
    }

    fn new_annotation(&self, shape: Shape) -> Annotation {
        Annotation {
            text: String::new(),
            ..Annotation::new(self.tool, shape)
        }
        .with_style(self.color, self.width, self.option, self.weight)
    }

    fn new_drag_shape(&self, start: (f32, f32), end: (f32, f32)) -> Shape {
        match self.tool {
            Tool::Rectangle => Shape::Rect {
                x: start.0,
                y: start.1,
                w: end.0 - start.0,
                h: end.1 - start.1,
            },
            Tool::Ellipse => Shape::Ellipse {
                x: start.0,
                y: start.1,
                w: end.0 - start.0,
                h: end.1 - start.1,
            },
            Tool::Mosaic => Shape::Mosaic {
                x: start.0,
                y: start.1,
                w: end.0 - start.0,
                h: end.1 - start.1,
            },
            Tool::Spotlight => Shape::Spotlight {
                x: start.0,
                y: start.1,
                w: end.0 - start.0,
                h: end.1 - start.1,
            },
            Tool::Arrow => Shape::Arrow {
                x1: start.0,
                y1: start.1,
                x2: end.0,
                y2: end.1,
            },
            _ => Shape::Line {
                x1: start.0,
                y1: start.1,
                x2: end.0,
                y2: end.1,
            },
        }
    }

    fn on_stage_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if event.pressed_button != Some(MouseButton::Left) {
            return;
        }
        let Some(p) = self.to_image(event.position) else {
            return;
        };
        let Some(drag) = self.drag.as_mut() else {
            return;
        };
        if drag.pen {
            let prev = drag.last;
            if (p.0 - prev.0).abs() + (p.1 - prev.1).abs() < 2.0 {
                return;
            }
            drag.last = p;
            let id = match drag.mode {
                DragMode::Create(id) => id,
                _ => return,
            };
            if let Some(ann) = self.doc.get_mut(id) {
                match &mut ann.shape {
                    Shape::Pen { points } | Shape::Highlighter { points } => points.push([p.0, p.1]),
                    _ => {}
                }
            }
            self.sync_overlay();
            cx.notify();
            return;
        }
        match &drag.mode {
            DragMode::Create(_) => {
                let start = drag.start;
                drag.last = p;
                let id = match drag.mode {
                    DragMode::Create(id) => id,
                    _ => return,
                };
                let shape = self.new_drag_shape(start, p);
                if let Some(ann) = self.doc.get_mut(id) {
                    ann.shape = shape;
                }
            }
            DragMode::Move { id, origin } => {
                let dx0 = p.0 - drag.start.0;
                let dy0 = p.1 - drag.start.1;
                let b = origin.bounds();
                let w = self.base.width as f32;
                let h = self.base.height as f32;
                // 限制在图片范围内
                let dx = dx0.clamp(-b.0, (w - (b.0 + b.2)).max(-b.0));
                let dy = dy0.clamp(-b.1, (h - (b.1 + b.3)).max(-b.1));
                let mut moved = origin.clone();
                moved.translate(dx, dy);
                if let Some(ann) = self.doc.get_mut(*id) {
                    ann.shape = moved;
                }
            }
        }
        self.sync_overlay();
        cx.notify();
    }

    fn on_stage_up(&mut self, _event: &MouseUpEvent, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else {
            self.sync_overlay();
            return;
        };
        if let DragMode::Create(id) = drag.mode {
            let remove = self
                .doc
                .get(id)
                .map(|ann| ann.shape.is_tiny() && ann.tool != Tool::Counter)
                .unwrap_or(false);
            if remove {
                self.doc.remove(id);
                self.undo.pop();
                if self.selected == Some(id) {
                    self.selected = None;
                }
                self.sync_overlay();
                cx.notify();
                return;
            }
        }
        self.commit(cx);
    }

    // —— 文字输入提交 ——

    fn finish_editing(&mut self, commit: bool, cx: &mut Context<Self>) {
        let Some(editing) = self.editing.take() else {
            return;
        };
        self.draft_rect.set(None);
        let text = editing.input.content.trim().to_string();
        if commit && !text.is_empty() {
            self.push_undo();
            match editing.edit_id {
                Some(id) => {
                    if let Some(ann) = self.doc.get_mut(id) {
                        ann.text = text;
                    }
                }
                None => {
                    let shape = Shape::Text {
                        x: editing.pos.0,
                        y: editing.pos.1,
                    };
                    let mut ann = self.new_annotation(shape);
                    ann.text = text;
                    let id = self.doc.push(ann);
                    self.selected = Some(id);
                }
            }
        } else if commit {
            if let Some(id) = editing.edit_id {
                // 编辑清空 = 删除
                self.push_undo();
                self.doc.remove(id);
                self.selected = None;
            }
        }
        self.commit(cx);
    }

    // —— 动作 ——

    fn undo(&mut self, _: &Undo, _window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_some() {
            return;
        }
        if let Some(snap) = self.undo.pop() {
            self.redo.push(Snapshot {
                annotations: self.doc.annotations.clone(),
                next_id: self.doc.next_id,
            });
            self.doc.annotations = snap.annotations;
            self.doc.next_id = snap.next_id;
            self.selected = None;
            self.commit(cx);
        }
    }

    fn redo(&mut self, _: &Redo, _window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_some() {
            return;
        }
        if let Some(snap) = self.redo.pop() {
            self.undo.push(Snapshot {
                annotations: self.doc.annotations.clone(),
                next_id: self.doc.next_id,
            });
            self.doc.annotations = snap.annotations;
            self.doc.next_id = snap.next_id;
            self.selected = None;
            self.commit(cx);
        }
    }

    fn delete_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.selected.take() {
            self.push_undo();
            self.doc.remove(id);
            self.commit(cx);
        }
    }

    fn delete(&mut self, _: &Delete, _window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_some() {
            self.delete_editing_char(cx);
            return;
        }
        self.delete_selected(cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_some() {
            self.delete_editing_char(cx);
        }
        let _ = window;
    }

    fn delete_editing_char(&mut self, cx: &mut Context<Self>) {
        if let Some(editing) = self.editing.as_mut() {
            let content = &mut editing.input.content;
            if content.pop().is_some() {
                let len = content.len();
                editing.input.selected_range = len..len;
            }
            cx.notify();
        }
    }

    fn duplicate(&mut self, _: &Duplicate, _window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_some() {
            return;
        }
        let Some(id) = self.selected else {
            return;
        };
        self.push_undo();
        if let Some(new_id) = self.doc.duplicate(id, 12.0, 12.0) {
            self.selected = Some(new_id);
            self.commit(cx);
        } else {
            self.undo.pop();
        }
    }

    fn save_image(&mut self, _: &Save, _window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_some() {
            self.finish_editing(true, cx);
        }
        let result = self.save_now();
        match result {
            Ok(name) => {
                self.status = Some(self.t("annot.saved").replace("{name}", &name));
                cx.notify();
            }
            Err(e) => {
                self.status = Some(self.t("annot.save_failed").replace("{msg}", &e));
                cx.notify();
            }
        }
    }

    fn save_now(&mut self) -> Result<String, String> {
        let rendered = self.rendered();
        let cfg = Config {
            language: self.lang,
            ..Config::default()
        };
        let doc_json = self.doc.to_json();
        let (path, saved_name) = match &self.saved_path {
            Some(path) if self.history_id.is_some() && path.is_file() => {
                // 重编辑/二次保存：写回当前渲染结果文件
                write_png_file(path, &rendered)?;
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                (path.clone(), name)
            }
            _ => {
                let store = self.store.borrow();
                let (saved, _fallback, id) =
                    persist_frame_in_full(&store, &cfg, &rendered, "screen", "")?;
                drop(store);
                self.history_id = Some(id);
                let name = saved
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                (saved, name)
            }
        };
        self.saved_path = Some(path.clone());
        // 第一次保存带标注的图：把原始底图复制到固定位置，供历史重编辑用
        if let Some(id) = self.history_id {
            let bases = kitty_core::storage::screenshots_annotate_bases_dir();
            let base_copy = bases.join(format!("{id}.png"));
            if !base_copy.is_file() && self.base_path.is_file() {
                let _ = std::fs::create_dir_all(&bases);
                let _ = std::fs::copy(&self.base_path, &base_copy);
            }
            if base_copy.is_file() {
                self.base_path = base_copy;
            }
            let _ = self.store.borrow().update_annotations(id, &doc_json);
        }
        Ok(saved_name)
    }

    fn copy_result(&mut self, _: &CopyResult, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editing) = &self.editing {
            let text = editing.input.content.clone();
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            return;
        }
        match self.copy_now() {
            Ok(()) => {
                self.status = Some(self.t("annot.copied"));
                cx.notify();
            }
            Err(e) => {
                self.status = Some(self.t("annot.copy_failed").replace("{msg}", &e));
                cx.notify();
            }
        }
    }

    fn copy_now(&mut self) -> Result<(), String> {
        let bytes = self.png_bytes()?;
        let mut path = std::env::temp_dir();
        path.push(format!(
            "kittytools-copy-{}.png",
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
        let res = write_clipboard_image(&path);
        let _ = std::fs::remove_file(&path);
        res
    }

    fn confirm(&mut self, _: &Confirm, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_some() {
            self.finish_editing(true, cx);
            return;
        }
        if let Err(e) = self.copy_now() {
            self.status = Some(self.t("annot.copy_failed").replace("{msg}", &e));
            cx.notify();
            return;
        }
        window.remove_window();
    }

    fn fullscreen(&mut self, _: &Fullscreen, window: &mut Window, _cx: &mut Context<Self>) {
        window.toggle_fullscreen();
    }

    fn zoom(&mut self, _: &Zoom, window: &mut Window, _cx: &mut Context<Self>) {
        window.zoom_window();
    }

    fn dismiss(&mut self, _: &Dismiss, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_some() {
            self.finish_editing(false, cx);
            return;
        }
        if self.selected.take().is_some() {
            self.sync_overlay();
            cx.notify();
            return;
        }
        window.remove_window();
    }

    // —— 工具栏动作 ——

    fn set_tool(&mut self, tool: Tool, cx: &mut Context<Self>) {
        self.tool = tool;
        self.option = 0;
        self.weight = 1;
        if tool == Tool::Highlighter {
            self.color = 0xffcc00;
        } else if self.color == 0xffcc00 && tool != Tool::Highlighter {
            self.color = DEFAULT_COLOR;
        }
        self.selected = None;
        self.sync_overlay();
        cx.notify();
    }

    fn set_color(&mut self, color: u32, cx: &mut Context<Self>) {
        self.color = color;
        if let Some(id) = self.selected {
            if let Some(ann) = self.doc.get_mut(id) {
                ann.color = color;
            }
            self.commit(cx);
        } else {
            cx.notify();
        }
    }

    fn set_option(&mut self, option: u8, cx: &mut Context<Self>) {
        if option as usize >= self.tool.option_keys().len() || self.option == option {
            return;
        }
        self.option = option;
        self.apply_style_to_selected(cx);
    }

    fn set_weight(&mut self, weight: u8, cx: &mut Context<Self>) {
        if weight >= 3 || self.weight == weight {
            return;
        }
        self.weight = weight;
        self.apply_style_to_selected(cx);
    }

    fn apply_style_to_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.selected {
            let (color, width, option, weight) = (self.color, self.width, self.option, self.weight);
            if let Some(ann) = self.doc.get_mut(id) {
                ann.color = color;
                ann.width = width;
                ann.option = option;
                ann.weight = weight;
            }
            self.commit(cx);
        } else {
            cx.notify();
        }
    }

    fn open_ocr(&mut self, cx: &mut Context<Self>) {
        if self.editing.is_some() {
            self.finish_editing(true, cx);
        }
        let bytes = match self.png_bytes() {
            Ok(b) => b,
            Err(e) => {
                self.status = Some(self.t("ocr.failed").replace("{msg}", &e));
                cx.notify();
                return;
            }
        };
        let mut path = std::env::temp_dir();
        path.push(format!(
            "kittytools-ocr-{}.png",
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        if let Err(e) = std::fs::write(&path, bytes) {
            self.status = Some(self.t("ocr.failed").replace("{msg}", &e.to_string()));
            cx.notify();
            return;
        }
        let _ = self.events.send(DaemonEvent::OpenOcrWindow {
            path: path.to_string_lossy().to_string(),
        });
    }

    fn pin_image(&mut self, cx: &mut Context<Self>) {
        if self.editing.is_some() {
            self.finish_editing(true, cx);
        }
        let bytes = match self.png_bytes() {
            Ok(b) => b,
            Err(e) => {
                self.status = Some(self.t("annot.pin_failed").replace("{msg}", &e));
                cx.notify();
                return;
            }
        };
        let mut path = std::env::temp_dir();
        path.push(format!(
            "kittytools-pin-{}.png",
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        if let Err(e) = std::fs::write(&path, bytes) {
            self.status = Some(self.t("annot.pin_failed").replace("{msg}", &e.to_string()));
            cx.notify();
            return;
        }
        let _ = self.events.send(DaemonEvent::OpenPin {
            path: path.to_string_lossy().to_string(),
        });
    }

    /// 自动打码：对底图跑 OCR，把手机号/邮箱/银行卡/身份证位置加成马赛克标注。
    fn auto_redact(&mut self, cx: &mut Context<Self>) {
        if self.ocr_rx.is_some() {
            return;
        }
        let frame = self.base.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let res = recognize_frame(&frame)
                .map(|r| redact_rects(&r.lines))
                .map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
        self.ocr_rx = Some(rx);
        self.status = Some(self.t("ocr.running"));
        cx.notify();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(120))
                .await;
            let done = this.update(cx, |view, cx| {
                let Some(rx) = &view.ocr_rx else {
                    return true;
                };
                match rx.try_recv() {
                    Ok(res) => {
                        view.ocr_rx = None;
                        view.on_auto_redact_result(res, cx);
                        true
                    }
                    Err(mpsc::TryRecvError::Empty) => false,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        view.ocr_rx = None;
                        view.status = Some(view.t("ocr.failed").replace("{msg}", "ocr"));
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
    }

    fn on_auto_redact_result(
        &mut self,
        res: Result<Vec<(f32, f32, f32, f32)>, String>,
        cx: &mut Context<Self>,
    ) {
        match res {
            Ok(rects) => {
                if rects.is_empty() {
                    self.status = Some(self.t("ocr.empty"));
                    cx.notify();
                    return;
                }
                self.push_undo();
                let mut n = 0usize;
                for (x, y, w, h) in rects {
                    if w < 2.0 || h < 2.0 {
                        continue;
                    }
                    let mut ann = Annotation::new(Tool::Mosaic, Shape::Mosaic { x, y, w, h });
                    ann.option = 0;
                    ann.weight = 1;
                    self.doc.push(ann);
                    n += 1;
                }
                self.status = Some(self.t("annot.auto_redact").replace("{n}", &n.to_string()));
                self.commit(cx);
            }
            Err(e) => {
                let msg = if e.contains("未安装") {
                    self.t("ocr.missing")
                } else if e.contains("语言包") {
                    self.t("ocr.missing")
                } else {
                    self.t("ocr.failed").replace("{msg}", &e)
                };
                self.status = Some(msg);
                cx.notify();
            }
        }
    }

    fn on_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 仅处理输入法不走 input handler 的字符（如某些环境），常规字符走 EntityInputHandler
        if self.editing.is_some() {
            if let Some(ch) = event.keystroke.key_char.as_ref() {
                if !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.platform
                    && !event.keystroke.modifiers.alt
                {
                    if ch.chars().any(|c| !c.is_control()) {
                        if let Some(editing) = self.editing.as_mut() {
                            let len = editing.input.content.len();
                            editing.input.replace(len..len, ch);
                        }
                        cx.notify();
                    }
                }
            }
        }
    }

    // —— 渲染 ——

    fn tip(&self, text: SharedString) -> impl Fn(&mut Window, &mut gpui::App) -> gpui::AnyView + 'static {
        move |_window, cx| cx.new(|_| TipView(text.clone())).into()
    }

    fn tool_button(&self, tool: Tool, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let active = self.tool == tool;
        let tip = self.tip(i18n::t(tool.label_key(), self.lang).into());
        div()
            .id(SharedString::from(format!("tool-{:?}", tool)))
            .w(px(30.0))
            .h(px(28.0))
            .flex_none()
            .rounded(px(RADIUS_CONTROL))
            .flex()
            .items_center()
            .justify_center()
            .cursor(CursorStyle::PointingHand)
            .text_size(px(14.0))
            .when(active, |el| el.bg(rgb(BRAND)).text_color(rgb(ON_BRAND)))
            .when(!active, |el| {
                el.text_color(rgb(TEXT_SECONDARY))
                    .hover(|s| s.bg(rgb(CARD_BG)).text_color(rgb(TEXT)))
            })
            .tooltip(tip)
            .child(tool.symbol())
            .on_click(cx.listener(move |view, _: &gpui::ClickEvent, _window, cx| {
                view.set_tool(tool, cx);
            }))
    }

    /// 分段控件：`choices` 为 (i18n 文案, 是否选中, 点击处理)，直接点选档位。
    fn segmented(
        &self,
        id: &'static str,
        choices: Vec<(String, bool, Box<dyn Fn(&mut Self, &mut Window, &mut Context<Self>)>)>,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mut group = div()
            .flex()
            .flex_none()
            .flex_row()
            .items_center()
            .gap(px(1.0))
            .p(px(2.0))
            .rounded(px(8.0))
            .bg(rgb(SEG_BG))
            .h(px(26.0));
        for (index, (label, selected, handler)) in choices.into_iter().enumerate() {
            let handler = std::rc::Rc::new(handler);
            group = group.child(
                div()
                    .id(SharedString::from(format!("{id}-{index}")))
                    .h(px(22.0))
                    .px(px(7.0))
                    .flex_none()
                    .rounded(px(style::RADIUS_CONTROL))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor(CursorStyle::PointingHand)
                    .text_size(px(11.5))
                    .text_color(rgb(if selected { TEXT } else { TEXT_SECONDARY }))
                    .when(selected, |el| {
                        el.bg(rgb(BG))
                            .shadow(vec![gpui::BoxShadow::new(
                                px(0.0),
                                px(1.0),
                                gpui::hsla(0.0, 0.0, 0.0, 0.16),
                            )
                            .blur_radius(px(2.0))])
                    })
                    .when(!selected, |el| el.hover(|s| s.bg(rgb(SEG_HOVER))))
                    .child(label)
                    .on_click(cx.listener(move |view, _: &gpui::ClickEvent, window, cx| {
                        handler(view, window, cx);
                    })),
            );
        }
        group
    }

    fn icon_button(
        &self,
        id: &'static str,
        symbol: &'static str,
        tip: SharedString,
        enabled: bool,
        cx: &mut Context<Self>,
        handler: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> gpui::Stateful<gpui::Div> {
        let tip = self.tip(tip);
        div()
            .id(id)
            .w(px(28.0))
            .h(px(26.0))
            .flex_none()
            .rounded(px(RADIUS_CONTROL))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(14.0))
            .text_color(rgb(if enabled { TEXT_SECONDARY } else { style::DIM }))
            .when(enabled, |el| {
                el.cursor(CursorStyle::PointingHand)
                    .hover(|s| s.bg(rgb(HOVER_FILL)).text_color(rgb(TEXT)))
            })
            .tooltip(tip)
            .child(symbol)
            .on_click(cx.listener(move |view, _: &gpui::ClickEvent, window, cx| {
                if enabled {
                    handler(view, window, cx);
                }
            }))
    }

    fn action_button(
        &self,
        id: &'static str,
        label: String,
        primary: bool,
        cx: &mut Context<Self>,
        handler: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .px(px(8.0))
            .h(px(26.0))
            .flex_none()
            .rounded(px(RADIUS_CONTROL))
            .flex()
            .items_center()
            .justify_center()
            .cursor(CursorStyle::PointingHand)
            .bg(rgb(if primary { BRAND } else { BUTTON_BG }))
            .text_color(rgb(if primary { ON_BRAND } else { TEXT }))
            .when(primary, |el| {
                el.hover(|s| s.bg(rgb(style::BRAND_INK)))
            })
            .when(!primary, |el| el.hover(|s| s.bg(rgb(SEG_HOVER))))
            .text_size(px(11.5))
            .child(label)
            .on_click(cx.listener(move |view, _: &gpui::ClickEvent, window, cx| {
                handler(view, window, cx);
            }))
    }

    fn separator(&self) -> gpui::Div {
        div().w(px(1.0)).h(px(18.0)).flex_none().bg(rgb(DIVIDER))
    }

    /// 估算文字宽度（用于工具栏换行高度估算，避免画布被遮挡）。
    fn text_width(label: &str, size: f32) -> f32 {
        label
            .chars()
            .map(|c| if c.is_ascii() { size * 0.56 } else { size })
            .sum()
    }

    /// 动作组（自动打码 / 识字 / 钉图 / 复制 / 保存）总宽。
    fn actions_width(lang: Language) -> f32 {
        [
            "annot.action.auto_redact",
            "annot.action.ocr",
            "annot.action.pin",
            "annot.action.copy",
            "annot.action.save",
        ]
        .iter()
        .map(|k| Self::text_width(&i18n::t(k, lang), 11.5) + 16.0)
        .sum::<f32>()
            + 4.0 * 4.0
    }

    /// 样式托盘（选项分段 / 粗细分段 / 调色板）总宽。
    fn style_width(&self, lang: Language) -> f32 {
        let mut total = 0.0;
        let opt_keys = self.tool.option_keys();
        if !opt_keys.is_empty() {
            let w: f32 = opt_keys
                .iter()
                .map(|k| Self::text_width(&i18n::t(k, lang), 11.5) + 14.0)
                .sum();
            total += 4.0 + w + (opt_keys.len() as f32 - 1.0);
        }
        let weight_keys = self.tool.weight_keys();
        let w: f32 = weight_keys
            .iter()
            .map(|k| Self::text_width(&i18n::t(k, lang), 11.5) + 14.0)
            .sum();
        let weight_w = 4.0 + w + (weight_keys.len() as f32 - 1.0);
        if total > 0.0 {
            total += 6.0;
        }
        total += weight_w;
        if self.tool.has_color() {
            total += 6.0 + PALETTE.len() as f32 * 16.0 + (PALETTE.len() as f32 - 1.0) * 4.0;
        }
        total
    }

    /// 贪心估算一行内容在 `inner_w` 宽内折成几行。
    fn wrap_lines(widths: &[f32], inner_w: f32) -> f32 {
        let mut lines = 1.0;
        let mut line_w = 0.0f32;
        for &w in widths {
            if line_w > 0.0 && line_w + 6.0 + w > inner_w {
                lines += 1.0;
                line_w = w;
            } else {
                line_w = if line_w > 0.0 { line_w + 6.0 + w } else { w };
            }
        }
        lines
    }

    /// 工具栏总高度（按窗口宽度估算换行；实际布局为流式，不遮挡画布）。
    fn toolbar_height(&self, window_w: f32) -> f32 {
        let card_w = (window_w - CANVAS_PAD * 2.0).clamp(320.0, TOOLBAR_MAX_W);
        let inner_w = (card_w - 16.0).max(100.0);
        let row1_w = if self.editing.is_some() {
            vec![
                Self::text_width(&i18n::t("annot.text.placeholder", self.lang), 11.5) + 190.0 + 6.0,
            ]
        } else {
            vec![313.0, Self::actions_width(self.lang)]
        };
        let rows1 = Self::wrap_lines(&row1_w, inner_w);
        let row1_h = rows1 * 32.0 + (rows1 - 1.0) * TOOLBAR_GAP;
        let rows2 = Self::wrap_lines(
            &[self.style_width(self.lang), 1.0, 28.0, 28.0],
            inner_w,
        );
        let row2_h = rows2 * 26.0 + (rows2 - 1.0) * TOOLBAR_GAP;
        12.0 + row1_h + TOOLBAR_GAP + row2_h
    }

    fn actions_group(&self, lang: Language, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_none()
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(4.0))
            .child(self.action_button(
                "act-redact",
                i18n::t("annot.action.auto_redact", lang).to_string(),
                false,
                cx,
                |v, _, cx| v.auto_redact(cx),
            ))
            .child(self.action_button(
                "act-ocr",
                i18n::t("annot.action.ocr", lang).to_string(),
                false,
                cx,
                |v, _, cx| v.open_ocr(cx),
            ))
            .child(self.action_button(
                "act-pin",
                i18n::t("annot.action.pin", lang).to_string(),
                false,
                cx,
                |v, _, cx| v.pin_image(cx),
            ))
            .child(self.action_button(
                "act-copy",
                i18n::t("annot.action.copy", lang).to_string(),
                false,
                cx,
                |v, w, cx| v.copy_result(&CopyResult, w, cx),
            ))
            .child(self.action_button(
                "act-save",
                i18n::t("annot.action.save", lang).to_string(),
                true,
                cx,
                |v, w, cx| v.save_image(&Save, w, cx),
            ))
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = self.lang;
        // 第一行：工具组（编辑文字时换成提示与输入框）
        let mut row1 = div()
            .w_full()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_center()
            .gap(px(6.0));
        if let Some(editing) = &self.editing {
            row1 = row1
                .child(
                    div()
                        .flex_none()
                        .text_size(px(11.5))
                        .text_color(rgb(MUTED))
                        .child(self.t("annot.text.placeholder")),
                )
                .child(
                    div()
                        .w(px(190.0))
                        .h(px(26.0))
                        .flex_none()
                        .px(px(8.0))
                        .rounded(px(RADIUS_CONTROL))
                        .flex()
                        .items_center()
                        .bg(rgb(INPUT_BG))
                        .border_1()
                        .border_color(rgb(BRAND))
                        .text_size(px(12.5))
                        .text_color(rgb(TEXT))
                        .child(if editing.input.content.is_empty() {
                            " ".to_string()
                        } else {
                            editing.input.content.clone()
                        }),
                );
        } else {
            let mut tools = div()
                .flex()
                .flex_none()
                .flex_row()
                .items_center()
                .gap(px(1.0))
                .p(px(2.0))
                .rounded(px(8.0))
                .bg(rgb(SEG_BG));
            for tool in Tool::ALL {
                tools = tools.child(self.tool_button(tool, cx));
            }
            row1 = row1
                .child(tools)
                .child(self.actions_group(lang, cx));
        }

        // 第二行：样式托盘（选项分段 / 粗细分段 / 调色板）+ 撤销重做
        let mut row2 = div()
            .w_full()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_center()
            .gap(px(6.0));

        let mut style = div()
            .flex()
            .flex_none()
            .flex_row()
            .items_center()
            .gap(px(6.0));
        let opt_keys = self.tool.option_keys();
        if !opt_keys.is_empty() {
            let choices = opt_keys
                .iter()
                .enumerate()
                .map(|(i, key)| {
                    (
                        i18n::t(key, lang).to_string(),
                        self.option as usize == i,
                        Box::new(move |v: &mut Self, _w: &mut Window, cx: &mut Context<Self>| {
                            v.set_option(i as u8, cx);
                        }) as Box<dyn Fn(&mut Self, &mut Window, &mut Context<Self>)>,
                    )
                })
                .collect();
            style = style.child(self.segmented("opt", choices, cx));
        }
        let weight_keys = self.tool.weight_keys();
        let choices = weight_keys
            .iter()
            .enumerate()
            .map(|(i, key)| {
                (
                    i18n::t(key, lang).to_string(),
                    self.weight as usize == i,
                    Box::new(move |v: &mut Self, _w: &mut Window, cx: &mut Context<Self>| {
                        v.set_weight(i as u8, cx);
                    }) as Box<dyn Fn(&mut Self, &mut Window, &mut Context<Self>)>,
                )
            })
            .collect();
        style = style.child(self.segmented("weight", choices, cx));
        if self.tool.has_color() {
            let mut palette = div().flex().flex_none().items_center().gap(px(4.0));
            for c in PALETTE {
                let selected = self.color == c;
                palette = palette.child(
                    div()
                        .id(SharedString::from(format!("color-{c:08x}")))
                        .size(px(16.0))
                        .flex_none()
                        .rounded(px(tile_radius(16.0)))
                        .bg(rgb(c))
                        .border_2()
                        .border_color(rgb(if selected { BRAND } else { FIELD_BORDER }))
                        .cursor(CursorStyle::PointingHand)
                        .hover(|s| s.opacity(0.85))
                        .on_click(cx.listener(move |view, _: &gpui::ClickEvent, _window, cx| {
                            view.set_color(c, cx);
                        })),
                );
            }
            style = style.child(palette);
        }
        row2 = row2.child(style).child(self.separator());

        let can_undo = !self.undo.is_empty();
        let can_redo = !self.redo.is_empty();
        row2 = row2
            .child(self.icon_button(
                "act-undo",
                "↶",
                format!("{} (Ctrl+Z)", i18n::t("annot.action.undo", lang)).into(),
                can_undo,
                cx,
                |v, w, cx| v.undo(&Undo, w, cx),
            ))
            .child(self.icon_button(
                "act-redo",
                "↷",
                format!("{} (Ctrl+Shift+Z)", i18n::t("annot.action.redo", lang)).into(),
                can_redo,
                cx,
                |v, w, cx| v.redo(&Redo, w, cx),
            ));

        div()
            .w_full()
            .max_w(px(TOOLBAR_MAX_W))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(TOOLBAR_GAP))
            .px(px(8.0))
            .py(px(6.0))
            .rounded(px(style::RADIUS_CARD))
            .bg(rgb(CARD_BG))
            .border_1()
            .border_color(rgb(DIVIDER))
            .shadow(style::floating_shadow())
            .child(row1)
            .child(row2)
            .with_animation("annot-toolbar-in", style::fade_in(), |el, t| el.opacity(t))
    }
}

impl EntityInputHandler for AnnotateView {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let editing = self.editing.as_ref()?;
        let st = &editing.input;
        let range = st.offset_from_utf16(range_utf16.start)..st.offset_from_utf16(range_utf16.end);
        let range = range.start.min(st.content.len())..range.end.min(st.content.len());
        actual_range.replace(st.range_to_utf16(&range));
        Some(st.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<gpui::UTF16Selection> {
        let editing = self.editing.as_ref()?;
        let st = &editing.input;
        Some(gpui::UTF16Selection {
            range: st.range_to_utf16(&st.selected_range),
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        let editing = self.editing.as_ref()?;
        editing
            .input
            .marked_range
            .as_ref()
            .map(|r| editing.input.range_to_utf16(r))
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editing) = self.editing.as_mut() {
            editing.input.marked_range = None;
        }
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(editing) = self.editing.as_mut() {
            let st = &mut editing.input;
            let range = range_utf16
                .map(|r| st.offset_from_utf16(r.start)..st.offset_from_utf16(r.end))
                .or_else(|| st.marked_range.clone())
                .unwrap_or_else(|| st.selected_range.clone());
            st.replace(range, new_text);
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _new_selected_range_utf16: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(editing) = self.editing.as_mut() {
            let st = &mut editing.input;
            let range = range_utf16
                .map(|r| st.offset_from_utf16(r.start)..st.offset_from_utf16(r.end))
                .or_else(|| st.marked_range.clone())
                .unwrap_or_else(|| st.selected_range.clone());
            let start = range.start;
            st.replace(range, new_text);
            if new_text.is_empty() {
                st.marked_range = None;
            } else {
                st.marked_range = Some(start..start + new_text.len());
            }
        }
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _range_utf16: Range<usize>,
        _bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        None
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl gpui::Render for AnnotateView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = self.lang;
        let img_w = self.base.width.max(1) as f32;
        let img_h = self.base.height.max(1) as f32;
        // 就地全屏：按窗口可用空间（扣掉浮动工具栏、底栏和留白）自适应缩放居中，最大 1:1
        let (disp_w, disp_h) = (
            _window.viewport_size().width.as_f32(),
            _window.viewport_size().height.as_f32(),
        );
        let toolbar_h = self.toolbar_height(disp_w);
        let avail_w = (disp_w - CANVAS_PAD * 2.0).max(200.0);
        let avail_h =
            (disp_h - TOOLBAR_TOP - toolbar_h - FOOTBAR_H - CANVAS_PAD).max(120.0);
        let scale = (avail_w / img_w).min(avail_h / img_h).min(1.0);
        let stage_w = (img_w * scale).max(1.0);
        let stage_h = (img_h * scale).max(1.0);

        let preview = self.preview.clone();
        let stage = self.stage.clone();
        let sel = self.selection_rect.clone();
        let draft = self.draft_rect.clone();
        let entity = self.entity.clone();
        let focus = self.focus_handle.clone();
        let doc_w = self.base.width.max(1) as f32;
        let doc_h = self.base.height.max(1) as f32;

        let stage_el = div()
            .w(px(stage_w))
            .h(px(stage_h))
            .relative()
            .child(
                canvas(
                    move |bounds, window, cx| {
                        stage.set(Some(bounds));
                        let mut st = preview.borrow_mut();
                        if st.cached.as_ref().map(|(r, _)| *r) != Some(st.rev) {
                            let PreviewState {
                                base,
                                doc,
                                engine,
                                ..
                            } = &mut *st;
                            let rendered = render(doc, base, engine);
                            let small = fit_within(&rendered, MAX_PREVIEW.0, MAX_PREVIEW.1);
                            let bytes = encode_png(&small).unwrap_or_default();
                            let image = std::sync::Arc::new(Image::from_bytes(ImageFormat::Png, bytes));
                            let ri = image.use_render_image(window, cx);
                            st.cached = ri.map(|r| (st.rev, r));
                        }
                        st.cached.as_ref().map(|(_, r)| r.clone())
                    },
                    move |bounds, data, window, cx| {
                        if let Some(data) = data {
                            let _ = window.paint_image(
                                bounds,
                                bounds,
                                Corners::default(),
                                data,
                                0,
                                false,
                            );
                        }
                        window.handle_input(
                            &focus,
                            ElementInputHandler::new(bounds, entity.clone()),
                            cx,
                        );
                        let bw = bounds.size.width.as_f32().max(1.0);
                        let bh = bounds.size.height.as_f32().max(1.0);
                        let sx = bw / doc_w;
                        let sy = bh / doc_h;
                        let to_quad = |r: (f32, f32, f32, f32), color: gpui::Hsla| {
                            let quad_bounds = Bounds::new(
                                point(
                                    bounds.origin.x + px(r.0 * sx),
                                    bounds.origin.y + px(r.1 * sy),
                                ),
                                size(px(r.2 * sx), px(r.3 * sy)),
                            );
                            fill(quad_bounds, color)
                        };
                        // 选中描边（品牌粉）
                        if let Some(r) = sel.get() {
                            let pad = 2.0;
                            let (x, y, w, h) = (r.0 - pad, r.1 - pad, r.2 + pad * 2.0, r.3 + pad * 2.0);
                            let t = 1.5f32;
                            let accent = rgb(BRAND);
                            for r in [
                                (x, y, w, t),
                                (x, y + h - t, w, t),
                                (x, y, t, h),
                                (x + w - t, y, t, h),
                            ] {
                                window.paint_quad(to_quad(r, accent.into()));
                            }
                        }
                        // 拖动橡皮框（红色虚线近似为细框）
                        if let Some(r) = draft.get() {
                            let t = 1.5f32;
                            let (x, y, w, h) = (r.0, r.1, r.2.max(1.0), r.3.max(1.0));
                            let red = rgb(ERROR);
                            for r in [
                                (x, y, w, t),
                                (x, y + h - t, w, t),
                                (x, y, t, h),
                                (x + w - t, y, t, h),
                            ] {
                                window.paint_quad(to_quad(r, red.into()));
                            }
                        }
                    },
                )
                .size_full(),
            )
            .child(
                div()
                    .id("annot-stage-input")
                    .absolute()
                    .inset_0()
                    .cursor(CursorStyle::Crosshair)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|view, event: &MouseDownEvent, window, cx| {
                            view.on_stage_down(event, window, cx);
                        }),
                    )
                    .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, _window, cx| {
                        view.on_stage_move(event, cx);
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|view, event: &MouseUpEvent, _window, cx| {
                            view.on_stage_up(event, cx);
                        }),
                    ),
            );

        let status = self
            .status
            .clone()
            .unwrap_or_else(|| i18n::t("annot.hint", lang).to_string());
        let hint_color = if self.status.is_some() { TEXT } else { MUTED };
        let key_hint = |key: &'static str, label: String, primary: bool| {
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(style::keycap(key, primary))
                .child(div().text_color(rgb(MUTED)).child(label))
        };
        let keys = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.0))
            .child(key_hint("Esc", self.t("annot.action.close"), false))
            .child(key_hint("Ctrl+Z", self.t("annot.action.undo"), false))
            .child(key_hint("Ctrl+C", self.t("annot.action.copy"), false))
            .child(key_hint("Ctrl+S", self.t("annot.action.save"), true))
            .child(key_hint("F11", self.t("annot.action.fullscreen"), false))
            .child(key_hint("Ctrl+F", self.t("annot.action.maximize"), false));

        let stage_el = stage_el.with_animation("annot-stage-in", style::fade_in(), |el, t| {
            el.opacity(t)
        });
        let toolbar_el = self.render_toolbar(cx);

        div()
            .key_context("Annotate")
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(STAGE_BG))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::duplicate))
            .on_action(cx.listener(Self::save_image))
            .on_action(cx.listener(Self::copy_result))
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::dismiss))
            .on_action(cx.listener(Self::fullscreen))
            .on_action(cx.listener(Self::zoom))
            .on_key_down(cx.listener(|view, event: &gpui::KeyDownEvent, window, cx| {
                view.on_key_down(event, window, cx);
            }))
            .child(
                // 画布区域：工具栏在流式布局顶部，画布在其下方居中（随窗口自适应换行）
                div()
                    .flex_1()
                    .w_full()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .justify_center()
                            .px(px(CANVAS_PAD))
                            .pt(px(TOOLBAR_TOP))
                            .child(toolbar_el),
                    )
                    .child(
                        div()
                            .flex_1()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .px(px(CANVAS_PAD))
                            .pb(px(CANVAS_PAD))
                            .child(stage_el),
                    ),
            )
            .child(
                style::footbar(
                    div()
                        .flex_1()
                        .truncate()
                        .text_color(rgb(hint_color))
                        .child(status),
                    keys,
                )
                .bg(rgb(CARD_BG)),
            )
    }
}

/// 一些小的辅助扩展（放在文件尾部保持模型代码干净）。
trait AnnotationStyleExt {
    fn with_style(self, color: u32, width: f32, option: u8, weight: u8) -> Self;
}

impl AnnotationStyleExt for Annotation {
    fn with_style(mut self, color: u32, width: f32, option: u8, weight: u8) -> Self {
        self.color = color;
        self.width = width;
        self.option = option;
        self.weight = weight;
        self
    }
}

/// 按窗口大小估算编辑器窗口尺寸（给 ui.rs 用）。
pub fn window_size_for(frame: &Frame, viewport: (f32, f32)) -> (f32, f32) {
    let img_w = frame.width.max(1) as f32;
    let img_h = frame.height.max(1) as f32;
    let max_w = (viewport.0 * 0.92).max(360.0);
    let max_h = (viewport.1 * 0.92).max(300.0);
    // 最小内容区（窗口 360 宽时能放下一行 10 个工具）
    let min_content_w = 344.0;
    let min_content_h = 180.0;
    // 先按宽度上限缩放，再按高度上限收紧（高度要留给工具栏 + 底栏 + 8+8 留白）
    let scale_w = ((max_w - CANVAS_PAD * 2.0) / img_w).min(1.0);
    let w_guess = (img_w * scale_w).max(min_content_w) + CANVAS_PAD * 2.0;
    // 初始工具栏按矩形工具的默认状态估算高度
    let est_toolbar = estimate_toolbar_height(w_guess);
    let scale_h = ((max_h - TOOLBAR_TOP - est_toolbar - FOOTBAR_H - CANVAS_PAD) / img_h).min(1.0);
    let scale = scale_w.min(scale_h).max(0.05);
    let content_w = (img_w * scale).max(min_content_w);
    let content_h = (img_h * scale).max(min_content_h);
    let win_w = content_w + CANVAS_PAD * 2.0;
    let toolbar_h = estimate_toolbar_height(win_w);
    (
        win_w,
        content_h + TOOLBAR_TOP + toolbar_h + FOOTBAR_H + CANVAS_PAD,
    )
}

/// 按窗口宽度估算工具栏高度（矩形工具默认状态，与 `AnnotateView::toolbar_height` 同逻辑）。
fn estimate_toolbar_height(window_w: f32) -> f32 {
    let card_w = (window_w - CANVAS_PAD * 2.0).clamp(320.0, TOOLBAR_MAX_W);
    let inner_w = (card_w - 16.0).max(100.0);
    let wrap = |widths: &[f32]| -> f32 {
        let mut lines = 1.0;
        let mut line_w = 0.0f32;
        for &w in widths {
            if line_w > 0.0 && line_w + 6.0 + w > inner_w {
                lines += 1.0;
                line_w = w;
            } else {
                line_w = if line_w > 0.0 { line_w + 6.0 + w } else { w };
            }
        }
        lines
    };
    // 第一行：10 个工具 313 + 动作组 264；第二行：样式托盘 291 + 分隔 + 撤销/重做
    let rows1 = wrap(&[313.0, 264.0]);
    let rows2 = wrap(&[291.0, 1.0, 28.0, 28.0]);
    let row1_h = rows1 * 32.0 + (rows1 - 1.0) * TOOLBAR_GAP;
    let row2_h = rows2 * 26.0 + (rows2 - 1.0) * TOOLBAR_GAP;
    12.0 + row1_h + TOOLBAR_GAP + row2_h
}

// 用到但由 annotate_ui 自己处理的小工具：解码已保存图片（给 ui.rs 估算窗口大小）。
pub fn probe_frame_size(path: &std::path::Path) -> Option<(f32, f32)> {
    let bytes = std::fs::read(path).ok()?;
    let frame = decode_png(&bytes).ok()?;
    Some((frame.width as f32, frame.height as f32))
}

