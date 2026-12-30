//! 截图与长截图的界面与后台任务（P4）。
//!
//! - 普通截图：扩展触发 → `portal::request_screenshot_interactive()` 弹 GNOME 选区界面，
//!   后台线程把门户写出的 PNG 搬到用户配置的保存目录、写历史、生成缩略图、提示并复制到剪贴板。
//! - 长截图：扩展负责按固定间隔抓「当前聚焦窗口」的帧并通过 D-Bus 上报路径；
//!   这里的 [`LongShotBroker`] 把帧喂给拼接线程（不阻塞 UI 主循环），结束后拼成 PNG 落盘。
//! - 历史面板：全屏透明覆盖层里的浅色浮窗（与剪贴板 / 翻译面板同一风格）。

use crate::dbus_server::DaemonEvent;
use crate::portal::{self, PortalError};
use crate::style;
use gpui::prelude::*;
use gpui::{
    actions, div, fill, img, point, px, relative, rgb, size, AnimationExt, App, Bounds,
    ClipboardItem, Context, CursorStyle, Element, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, FocusHandle, Focusable, GlobalElementId, InspectorElementId, KeyBinding,
    LayoutId, MouseButton, MouseDownEvent, ObjectFit, PaintQuad, Pixels, Point, ShapedLine,
    SharedString, SpringAnimation, Style, TextAlign, TextRun, UTF16Selection, UnderlineStyle,
    Window,
};
use kitty_core::config::{Config, Language};
use kitty_core::i18n;
use kitty_core::screenshot::{
    decode_png, encode_png, normalize_save_dir, read_png_file, resolve_writable_dir, thumbnail,
    timestamp_stem,
    unique_png_path, write_png_file, Frame, PushOutcome, RecordScreenshot, ScreenshotEntry,
    ScreenshotStore, Stitcher, DEFAULT_IGNORE_RIGHT, THUMB_SIDE,
};
use std::cell::RefCell;
use std::io::Write;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{SystemTime, UNIX_EPOCH};

actions!(
    screenshot,
    [
        Prev,
        Next,
        Confirm,
        Open,
        Dismiss,
        Delete,
        Backspace,
        Left,
        Right,
        Home,
        End,
        SelectAll,
        Paste,
        Copy,
        Cut,
        Edit,
        Ocr,
    ]
);

/// 注册截图历史面板的按键绑定（键盘上下文 `Screenshot`）。
pub fn bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("up", Prev, Some("Screenshot")),
        KeyBinding::new("down", Next, Some("Screenshot")),
        KeyBinding::new("enter", Confirm, Some("Screenshot")),
        KeyBinding::new("ctrl-o", Open, Some("Screenshot")),
        KeyBinding::new("escape", Dismiss, Some("Screenshot")),
        KeyBinding::new("delete", Delete, Some("Screenshot")),
        KeyBinding::new("backspace", Backspace, Some("Screenshot")),
        KeyBinding::new("left", Left, Some("Screenshot")),
        KeyBinding::new("right", Right, Some("Screenshot")),
        KeyBinding::new("home", Home, Some("Screenshot")),
        KeyBinding::new("end", End, Some("Screenshot")),
        KeyBinding::new("ctrl-a", SelectAll, Some("Screenshot")),
        KeyBinding::new("ctrl-v", Paste, Some("Screenshot")),
        KeyBinding::new("ctrl-c", Copy, Some("Screenshot")),
        KeyBinding::new("ctrl-x", Cut, Some("Screenshot")),
        KeyBinding::new("ctrl-e", Edit, Some("Screenshot")),
        KeyBinding::new("ctrl-shift-o", Ocr, Some("Screenshot")),
    ]
}

// 浅色 macOS 聚焦搜索风格配色（与剪贴板 / 翻译面板一致）。
// 配色取自设计系统（`crate::style`）。
use crate::style::{
    BG, BRAND, BRAND_INK, DIM, DIVIDER, HOVER_FILL, MUTED, SELECTED_FILL, SELECTED_MUTED,
    SELECTION_BG, TEXT,
};

const VISIBLE_ROWS: usize = 7;

/// 普通截图的历史类型。
pub const KIND_SCREEN: &str = "screen";
/// 长截图的历史类型。
pub const KIND_LONG: &str = "long";
/// OCR 选区抓屏的 kind（不写历史、不保存文件）。
pub const KIND_OCR: &str = "ocr";

// —— 后台任务（历史面板与无界面模式共用）——

pub fn notify(lang: Language, message: impl AsRef<str>) {
    let msg = message.as_ref().to_string();
    let _ = lang;
    std::thread::spawn(move || {
        let _ = Command::new("notify-send")
            .arg("Kitty Tools")
            .arg(msg)
            .status();
    });
}

fn local_offset_secs() -> i64 {
    kitty_core::translate::store::local_offset_secs()
}

fn micros_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0)
}

/// 把一帧保存到用户配置的保存目录，并写入历史 + 缩略图。
///
/// 返回 `(保存路径, 是否因为配置目录不可用而回退到了默认目录)`。
pub fn persist_frame(
    cfg: &Config,
    frame: &Frame,
    kind: &str,
    source: &str,
) -> Result<(PathBuf, bool), String> {
    let store = ScreenshotStore::open_default()?;
    persist_frame_in(&store, cfg, frame, kind, source)
}

/// 同 [`persist_frame`]，但用调用方给定的历史库（测试用内存库）。
pub fn persist_frame_in(
    store: &ScreenshotStore,
    cfg: &Config,
    frame: &Frame,
    kind: &str,
    source: &str,
) -> Result<(PathBuf, bool), String> {
    let (path, fallback, _id) = persist_frame_in_full(store, cfg, frame, kind, source)?;
    Ok((path, fallback))
}

/// 同 [`persist_frame_in`]，另外返回新历史条目的 id（标注编辑器要拿它关联 annotations）。
pub fn persist_frame_in_full(
    store: &ScreenshotStore,
    cfg: &Config,
    frame: &Frame,
    kind: &str,
    source: &str,
) -> Result<(PathBuf, bool, i64), String> {
    let (dir, fallback) = resolve_writable_dir(&cfg.screenshot)?;
    let now = kitty_core::launcher::now();
    let offset = local_offset_secs();
    let prefix = if kind == KIND_LONG {
        "LongScreenshot"
    } else {
        "Screenshot"
    };
    let stem = timestamp_stem(prefix, now, offset);
    let path = unique_png_path(&dir, &stem);
    write_png_file(&path, frame)?;
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| stem.clone());
    let bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    let thumb_name = format!("{}-{}.png", stem, micros_now());
    let thumb_path = store.thumbs_dir().join(&thumb_name);
    let thumb_frame = thumbnail(frame, THUMB_SIDE);
    let thumb = match encode_png(&thumb_frame) {
        Ok(bytes) => {
            let _ = std::fs::create_dir_all(store.thumbs_dir());
            std::fs::write(&thumb_path, bytes)
                .map(|_| thumb_name.clone())
                .unwrap_or_default()
        }
        Err(_) => String::new(),
    };
    let record = RecordScreenshot {
        file_name: &file_name,
        path: &path.to_string_lossy(),
        width: frame.width,
        height: frame.height,
        bytes,
        taken_at: now,
        source,
        kind,
        thumb: &thumb,
        annotations: "",
    };
    let id = store.insert(&record)?;
    Ok((path, fallback, id))
}

/// 把 portal 写出的 PNG 文件复制进配置保存目录并写历史（失败时回退默认目录）。
///
/// 成功后删除 portal 的源文件，避免在 `~/Pictures` 留两份。
pub fn save_portal_file(cfg: &Config, src: &Path, source: &str) -> Result<(PathBuf, bool), String> {
    let (path, fallback, _id) = save_portal_file_full(cfg, src, source)?;
    Ok((path, fallback))
}

/// 同 [`save_portal_file`]，另外返回历史条目 id。
pub fn save_portal_file_full(
    cfg: &Config,
    src: &Path,
    source: &str,
) -> Result<(PathBuf, bool, i64), String> {
    let bytes = std::fs::read(src).map_err(|e| format!("读取截图失败: {e}"))?;
    let frame = decode_png(&bytes)?;
    let store = ScreenshotStore::open_default()?;
    let result = persist_frame_in_full(&store, cfg, &frame, KIND_SCREEN, source);
    if result.is_ok() {
        let _ = std::fs::remove_file(src);
    }
    result
}

/// 把图片文件写入剪贴板（`wl-copy --type image/png`）。
pub fn write_clipboard_image(path: &Path) -> Result<(), String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let mut child = Command::new("wl-copy")
        .args(["--type", "image/png"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(&bytes).map_err(|e| e.to_string())?;
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("wl-copy 退出码 {:?}", status.code()))
    }
}

/// 后台执行一次交互式截图（不阻塞调用线程）。
pub fn spawn_screenshot(cfg: Config, source: String, events: Sender<DaemonEvent>) {
    std::thread::spawn(move || {
        let lang = cfg.language;
        match portal::request_screenshot_interactive() {
            Ok(path) => match save_portal_file_full(&cfg, &path, &source) {
                Ok((saved, fallback, id)) => {
                    let text = saved.to_string_lossy().to_string();
                    let _ = events.send(DaemonEvent::OpenAnnotate {
                        path: text.clone(),
                        base_path: text,
                        history_id: Some(id),
                        annotations: String::new(),
                    });
                    let name = saved
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    let key = if fallback {
                        "screenshot.saved_fallback"
                    } else {
                        "screenshot.saved"
                    };
                    notify(lang, i18n::t(key, lang).replace("{name}", &name));
                    if let Err(e) = write_clipboard_image(&saved) {
                        eprintln!("kittytools: 复制截图到剪贴板失败: {e}");
                    }
                }
                Err(e) => {
                    eprintln!("kittytools: 保存截图失败: {e}");
                    notify(
                        lang,
                        format!("{}: {e}", i18n::t("screenshot.failed", lang)),
                    );
                }
            },
            Err(PortalError::Cancelled) => {}
            Err(e) => {
                eprintln!("kittytools: 截图失败: {e}");
                notify(
                    lang,
                    format!("{}: {e}", i18n::t("screenshot.failed", lang)),
                );
            }
        }
    });
}

/// 长截图拼接线程收到的消息。
enum LongShotMsg {
    Frame(PathBuf),
    Finish,
    Cancel,
}

/// 长截图会话协调器：把扩展上报的帧喂给后台拼接线程。
///
/// 每次抓帧都重新读取配置（保证用户刚改的保存目录生效）。
pub struct LongShotBroker {
    current: Option<(String, Sender<LongShotMsg>)>,
    events: Sender<DaemonEvent>,
}

impl LongShotBroker {
    pub fn new(events: Sender<DaemonEvent>) -> Self {
        LongShotBroker {
            current: None,
            events,
        }
    }

    pub fn frame(&mut self, cfg: &Config, session: &str, path: &str) {
        let stale = match &self.current {
            Some((s, _)) => s != session,
            None => false,
        };
        if stale {
            self.cancel_current(cfg.language);
        }
        if self.current.is_none() {
            let (tx, rx) = mpsc::channel();
            let worker_cfg = cfg.clone();
            let worker_events = self.events.clone();
            std::thread::spawn(move || longshot_worker(worker_cfg, rx, worker_events));
            self.current = Some((session.to_string(), tx));
        }
        if let Some((_, tx)) = &self.current {
            let _ = tx.send(LongShotMsg::Frame(PathBuf::from(path)));
        }
    }

    pub fn finish(&mut self, cfg: &Config, session: &str) {
        if let Some((s, _)) = &self.current {
            if s == session {
                if let Some((_, tx)) = self.current.take() {
                    let _ = tx.send(LongShotMsg::Finish);
                }
            }
        }
        let _ = cfg;
    }

    pub fn cancel(&mut self, cfg: &Config, session: &str) {
        if let Some((s, _)) = &self.current {
            if s == session {
                if let Some((_, tx)) = self.current.take() {
                    let _ = tx.send(LongShotMsg::Cancel);
                }
            }
        }
        let _ = cfg;
    }

    fn cancel_current(&mut self, _lang: Language) {
        if let Some((_, tx)) = self.current.take() {
            let _ = tx.send(LongShotMsg::Cancel);
        }
    }
}



fn longshot_worker(cfg: Config, rx: Receiver<LongShotMsg>, events: Sender<DaemonEvent>) {
    let lang = cfg.language;
    let mut stitcher = Stitcher::new(DEFAULT_IGNORE_RIGHT);
    let mut cancelled = false;
    let mut session_dir: Option<PathBuf> = None;
    while let Ok(msg) = rx.recv() {
        match msg {
            LongShotMsg::Frame(path) => {
                if session_dir.is_none() {
                    session_dir = path.parent().map(|p| p.to_path_buf());
                }
                match kitty_core::screenshot::read_png_file(&path) {
                    Ok(frame) => {
                        let outcome = stitcher.push(frame);
                        match outcome {
                            PushOutcome::Resized => {
                                eprintln!("kittytools: 长截图帧尺寸变化，已丢弃")
                            }
                            PushOutcome::Restarted => {
                                eprintln!("kittytools: 滚动前画面变化，已重设长截图底图")
                            }
                            PushOutcome::NoOverlap => {
                                eprintln!("kittytools: 长截图帧无重叠，已丢弃（可能滚动过快）")
                            }
                            PushOutcome::Full => {
                                eprintln!("kittytools: 长截图已达高度上限，停止追加")
                            }
                            _ => {}
                        }
                    }
                    Err(e) => eprintln!("kittytools: 读取长截图帧失败: {e}"),
                }
                let _ = std::fs::remove_file(&path);
            }
            LongShotMsg::Finish => break,
            LongShotMsg::Cancel => {
                cancelled = true;
                break;
            }
        }
    }
    // 清掉本会话的临时帧目录（扩展已经不再写帧文件）。
    if let Some(dir) = &session_dir {
        let is_longshot = dir
            .file_name()
            .map(|n| n.to_string_lossy().starts_with('s'))
            .unwrap_or(false);
        if is_longshot && std::fs::remove_dir_all(dir).is_err() {
            // 可能已经空了或已被清理，忽略。
        }
    }
    if cancelled {
        notify(lang, i18n::t("screenshot.long.cancelled", lang));
        return;
    }
    let Some(frame) = stitcher.finish() else {
        notify(lang, i18n::t("screenshot.long.empty", lang));
        return;
    };
    let persisted = ScreenshotStore::open_default().and_then(|store| {
        persist_frame_in_full(&store, &cfg, &frame, KIND_LONG, "")
    });
    match persisted {
        Ok((saved, _fallback, id)) => {
            let name = saved
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            notify(
                lang,
                i18n::t("screenshot.long.saved", lang).replace("{name}", &name),
            );
            if let Err(e) = write_clipboard_image(&saved) {
                eprintln!("kittytools: 复制长截图到剪贴板失败: {e}");
            }
            let text = saved.to_string_lossy().to_string();
            let _ = events.send(DaemonEvent::OpenAnnotate {
                path: text.clone(),
                base_path: text,
                history_id: Some(id),
                annotations: String::new(),
            });
        }
        Err(e) => {
            eprintln!("kittytools: 保存长截图失败: {e}");
            notify(
                lang,
                format!("{}: {e}", i18n::t("screenshot.long.failed", lang)),
            );
        }
    }
}

/// 裁剪冻结整屏图并按普通截图流程保存、复制并打开标注编辑器。
pub fn finish_frozen_screen(
    cfg: Config,
    frozen: PathBuf,
    rect: (u32, u32, u32, u32),
    events: Sender<DaemonEvent>,
) {
    std::thread::spawn(move || {
        let lang = cfg.language;
        let result = (|| -> Result<(PathBuf, bool, i64), String> {
            let frame = read_png_file(&frozen).map_err(|e| e.to_string())?;
            let cropped = frame.crop(rect.0, rect.1, rect.2, rect.3);
            if cropped.is_empty() {
                return Err("选区为空".to_string());
            }
            let store = ScreenshotStore::open_default().map_err(|e| e.to_string())?;
            persist_frame_in_full(&store, &cfg, &cropped, KIND_SCREEN, "")
        })();
        let _ = std::fs::remove_file(&frozen);
        match result {
            Ok((saved, fallback, id)) => {
                let name = saved
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                let key = if fallback {
                    "screenshot.saved_fallback"
                } else {
                    "screenshot.saved"
                };
                notify(lang, i18n::t(key, lang).replace("{name}", &name));
                if let Err(e) = write_clipboard_image(&saved) {
                    eprintln!("kittytools: 复制截图到剪贴板失败: {e}");
                }
                let text = saved.to_string_lossy().to_string();
                let _ = events.send(DaemonEvent::OpenAnnotate {
                    path: text.clone(),
                    base_path: text,
                    history_id: Some(id),
                    annotations: String::new(),
                });
            }
            Err(e) => {
                eprintln!("kittytools: 保存截图失败: {e}");
                notify(
                    lang,
                    i18n::t("screenshot.failed", lang).replace("{msg}", &e),
                );
                let _ = events.send(DaemonEvent::CloseSelect);
            }
        }
    });
}

/// OCR 选区确认：把冻结帧裁剪成内存位图后交给 OCR 结果窗，用完立即删冻结图。
pub fn finish_frozen_ocr(
    cfg: Config,
    frozen: PathBuf,
    rect: (u32, u32, u32, u32),
    events: Sender<DaemonEvent>,
) {
    std::thread::spawn(move || {
        let lang = cfg.language;
        let result = (|| -> Result<Frame, String> {
            let frame = read_png_file(&frozen)?;
            let cropped = frame.crop(rect.0, rect.1, rect.2, rect.3);
            if cropped.is_empty() {
                return Err("选区为空".to_string());
            }
            Ok(cropped)
        })();
        let _ = std::fs::remove_file(&frozen);
        match result {
            Ok(frame) => {
                let _ = events.send(DaemonEvent::OpenOcrFrame { frame });
            }
            Err(e) => {
                eprintln!("kittytools: OCR 裁剪失败: {e}");
                notify(lang, i18n::t("ocr.failed", lang).replace("{msg}", &e));
                let _ = events.send(DaemonEvent::CloseSelect);
            }
        }
    });
}

// —— 历史面板（GPUI 浮窗）——

#[derive(Debug, Clone, Default)]
struct InputState {
    content: String,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
}

impl InputState {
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

/// 截图历史面板根视图（同时是搜索框的文本输入实体）。
pub struct ScreenshotPanel {
    store: Rc<RefCell<ScreenshotStore>>,
    config: Config,
    events: Sender<DaemonEvent>,
    focus_handle: FocusHandle,
    entries: Vec<ScreenshotEntry>,
    selected: usize,
    scroll_top: usize,
    status: Option<String>,
    search: InputState,
    last_layout: Option<ShapedLine>,
    last_bounds: Option<Bounds<Pixels>>,
}

impl ScreenshotPanel {
    pub fn new(
        store: Rc<RefCell<ScreenshotStore>>,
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
        let mut panel = ScreenshotPanel {
            store,
            config,
            events,
            focus_handle: cx.focus_handle(),
            entries: Vec::new(),
            selected: 0,
            scroll_top: 0,
            status: None,
            search: InputState::default(),
            last_layout: None,
            last_bounds: None,
        };
        panel.reload(cx);
        panel
    }

    fn lang(&self) -> Language {
        self.config.language
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let query = self.search.content.clone();
        let result = self.store.borrow().list(&query, 0);
        self.entries = match result {
            Ok(list) => list,
            Err(e) => {
                eprintln!("kittytools: 读取截图历史失败: {e}");
                Vec::new()
            }
        };
        if self.selected >= self.entries.len() {
            self.selected = self.entries.len().saturating_sub(1);
        }
        if self.scroll_top > self.selected {
            self.scroll_top = self.selected;
        }
        cx.notify();
    }

    fn input_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = 0;
        self.scroll_top = 0;
        self.status = None;
        self.reload(cx);
        window.notify_text_input_changed(&self.focus_handle);
    }

    fn ensure_visible(&mut self) {
        if self.selected < self.scroll_top {
            self.scroll_top = self.selected;
        }
        if self.selected >= self.scroll_top + VISIBLE_ROWS {
            self.scroll_top = self.selected + 1 - VISIBLE_ROWS;
        }
    }

    fn prev(&mut self, _: &Prev, _window: &mut Window, cx: &mut Context<Self>) {
        if self.entries.is_empty() {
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
        if self.entries.is_empty() {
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
        let Some(entry) = self.entries.get(self.selected).cloned() else {
            return;
        };
        let path = PathBuf::from(&entry.path);
        if !path.is_file() {
            self.status = Some(i18n::t("screenshot.missing", self.lang()).to_string());
            cx.notify();
            return;
        }
        if write_clipboard_image(&path).is_ok() {
            notify(self.lang(), i18n::t("screenshot.copied", self.lang()));
            window.remove_window();
        } else {
            self.status = Some(i18n::t("screenshot.copy_failed", self.lang()).to_string());
            cx.notify();
        }
    }

    fn open(&mut self, _: &Open, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.entries.get(self.selected).cloned() else {
            return;
        };
        let path = PathBuf::from(&entry.path);
        if !path.is_file() {
            self.status = Some(i18n::t("screenshot.missing", self.lang()).to_string());
            cx.notify();
            return;
        }
        if let Err(e) = Command::new("xdg-open").arg(&path).spawn() {
            eprintln!("kittytools: 打开截图失败: {e}");
        }
    }

    fn edit(&mut self, _: &Edit, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.entries.get(self.selected).cloned() else {
            return;
        };
        let path = PathBuf::from(&entry.path);
        if !path.is_file() {
            self.status = Some(i18n::t("screenshot.missing", self.lang()).to_string());
            cx.notify();
            return;
        }
        // 有标注文档时优先用存下来的底图副本；没有底图副本就当作未标注图片重新编辑
        let base_copy = kitty_core::storage::screenshots_annotate_bases_dir()
            .join(format!("{}.png", entry.id));
        let (base_path, annotations) = if base_copy.is_file() {
            (base_copy, entry.annotations.clone())
        } else {
            (path.clone(), String::new())
        };
        let _ = self.events.send(DaemonEvent::OpenAnnotate {
            path: entry.path.clone(),
            base_path: base_path.to_string_lossy().to_string(),
            history_id: Some(entry.id),
            annotations,
        });
        window.remove_window();
    }

    fn ocr(&mut self, _: &Ocr, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.entries.get(self.selected).cloned() else {
            return;
        };
        if !PathBuf::from(&entry.path).is_file() {
            self.status = Some(i18n::t("screenshot.missing", self.lang()).to_string());
            cx.notify();
            return;
        }
        let _ = self.events.send(DaemonEvent::OpenOcrWindow {
            path: entry.path.clone(),
        });
        window.remove_window();
    }

    fn delete(&mut self, _: &Delete, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.entries.get(self.selected).cloned() else {
            return;
        };
        let thumbs_dir = self.store.borrow().thumbs_dir().to_path_buf();
        let result = self.store.borrow().delete(entry.id);
        match result {
            Ok(thumb) => {
                if let Some(thumb) = thumb {
                    let _ = std::fs::remove_file(thumbs_dir.join(thumb));
                }
                let base = kitty_core::storage::screenshots_annotate_bases_dir()
                    .join(format!("{}.png", entry.id));
                let _ = std::fs::remove_file(base);
                self.status = Some(i18n::t("screenshot.deleted", self.lang()).to_string());
                self.reload(cx);
            }
            Err(e) => self.status = Some(e),
        }
        cx.notify();
    }

    fn dismiss(&mut self, _: &Dismiss, window: &mut Window, _cx: &mut Context<Self>) {
        window.remove_window();
    }

    fn click_entry(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        if idx >= self.entries.len() {
            return;
        }
        self.selected = idx;
        self.confirm(&Confirm, window, cx);
    }

    // —— 单行输入辅助 ——

    fn move_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        self.search.selected_range = offset..offset;
        self.search.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.selected_range.is_empty() {
            let cur = self.search.cursor_offset();
            let prev = self.search.previous_boundary(cur);
            self.move_to(prev, window, cx);
        } else {
            let start = self.search.selected_range.start;
            self.move_to(start, window, cx);
        }
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.selected_range.is_empty() {
            let end = self.search.selected_range.end;
            let next = self.search.next_boundary(end);
            self.move_to(next, window, cx);
        } else {
            let end = self.search.selected_range.end;
            self.move_to(end, window, cx);
        }
    }

    fn home(&mut self, _: &Home, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, window, cx);
    }

    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<Self>) {
        let end = self.search.content.len();
        self.move_to(end, window, cx);
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        let end = self.search.content.len();
        self.search.selected_range = 0..end;
        self.search.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.selected_range.is_empty() {
            let cur = self.search.cursor_offset();
            let prev = self.search.previous_boundary(cur);
            if prev == cur {
                window.play_system_bell();
                return;
            }
            self.search.selected_range = prev..cur;
            self.search.selection_reversed = false;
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
        if !self.search.selected_range.is_empty() {
            let text = self.search.content[self.search.selected_range.clone()].to_string();
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.search.selected_range.is_empty() {
            let text = self.search.content[self.search.selected_range.clone()].to_string();
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.replace_text_in_range(None, "", window, cx);
        }
    }

    fn on_panel_down(&mut self, _: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        cx.stop_propagation();
        cx.notify();
    }

    fn on_backdrop_down(&mut self, _: &MouseDownEvent, window: &mut Window, _cx: &mut Context<Self>) {
        window.remove_window();
    }

    fn render_list(&mut self, lang: Language, cx: &mut Context<Self>) -> gpui::AnyElement {
        if self.scroll_top >= self.entries.len() {
            self.scroll_top = 0;
        }
        let visible: Vec<(usize, ScreenshotEntry)> = self
            .entries
            .iter()
            .enumerate()
            .skip(self.scroll_top)
            .take(VISIBLE_ROWS)
            .map(|(i, e)| (i, e.clone()))
            .collect();
        let thumbs_dir = self.store.borrow().thumbs_dir().to_path_buf();

        let mut list = div().relative().flex().flex_col().gap_1().py_2().px_2();
        // 选中高亮：行高 52、行间距 4、容器上内边距 8。
        if let Some(pos) = visible.iter().position(|(i, _)| *i == self.selected) {
            let top = 8.0 + pos as f32 * 56.0;
            list = list.child(
                div()
                    .absolute()
                    .left(px(8.0))
                    .right(px(8.0))
                    .top(px(top))
                    .h(px(52.0))
                    .rounded(px(8.0))
                    .bg(rgb(SELECTED_FILL))
                    .with_spring(
                        "screenshot-highlight",
                        SpringAnimation::new(style::glide_spring()).to(px(top)),
                        |el, value: Pixels| el.top(value),
                    ),
            );
        }
        if visible.is_empty() {
            list = list.child(
                div()
                    .h(px(120.0))
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child(i18n::t("screenshot.empty", lang)),
            );
        }
        for (idx, entry) in visible {
            let is_selected = idx == self.selected;
            let row = div()
                .id(("shot-entry", idx))
                .h(px(52.0))
                .w_full()
                .px_3()
                .rounded(px(8.0))
                .flex()
                .items_center()
                .gap_3()
                .when(!is_selected, |el| {
                    el.bg(rgb(BG)).hover(move |s| s.bg(rgb(HOVER_FILL)))
                })
                .on_click(cx.listener(move |this, _: &gpui::ClickEvent, window, cx| {
                    this.click_entry(idx, window, cx);
                }));
            list = list.child(render_entry_row(
                row,
                &entry,
                &thumbs_dir,
                lang,
                is_selected,
            ));
        }

        let hint = self
            .status
            .clone()
            .unwrap_or_else(|| i18n::t("screenshot.hint.navigate", lang).to_string());
        let hint_color = if self.status.is_some() { BRAND_INK } else { MUTED };
        let width = px(style::PANEL_WIDTH);
        let centered = self.config.launcher.panel_position == "center";

        let panel = panel_base(width)
            .relative()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_panel_down))
            .child(self.search_bar(
                SharedString::from(i18n::t("screenshot.placeholder", lang)),
                cx,
            ))
            .child(list)
            .child(style::footbar(
                div().text_color(rgb(hint_color)).child(hint),
                div()
                    .text_color(rgb(MUTED))
                    .child(format!("{}", self.entries.len())),
            ))
            .with_animation("screenshot-panel-in", style::fade_in(), |el, t| {
                el.opacity(t).top(px((1.0 - t) * 6.0))
            });

        div()
            .id("screenshot-root")
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .when(centered, |el| el.justify_center())
            .when(!centered, |el| el.pt(px(110.0)))
            .key_context("Screenshot")
            .track_focus(&self.focus_handle)
            .cursor(CursorStyle::Arrow)
            .on_action(cx.listener(Self::prev))
            .on_action(cx.listener(Self::next))
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::open))
            .on_action(cx.listener(Self::dismiss))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::edit))
            .on_action(cx.listener(Self::ocr))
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
                        placeholder,
                    }),
            )
            .into_any_element()
    }
}

/// 绘制搜索框文字、光标与选区。
struct FieldElement {
    panel: Entity<ScreenshotPanel>,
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
        let state = &panel.search;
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

impl EntityInputHandler for ScreenshotPanel {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let st = &self.search;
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
        let st = &self.search;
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
        let st = &mut self.search;
        st.selected_range = st.range_from_utf16(&range_utf16);
        st.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn text_length_utf16(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.search.content.encode_utf16().count())
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        let st = &self.search;
        st.marked_range.as_ref().map(|r| st.range_to_utf16(r))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.marked_range = None;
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
            let st = &self.search;
            range_utf16
                .as_ref()
                .map(|r| st.range_from_utf16(r))
                .or_else(|| st.marked_range.clone())
                .unwrap_or_else(|| st.selected_range.clone())
        };
        self.search.replace(range, new_text);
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
            let st = &self.search;
            let range = range_utf16
                .as_ref()
                .map(|r| st.range_from_utf16(r))
                .or_else(|| st.marked_range.clone())
                .unwrap_or_else(|| st.selected_range.clone());
            let start = st.offset_to_utf16(range.start);
            (range, start)
        };
        let st = &mut self.search;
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
        let st = &self.search;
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
        let st = &self.search;
        let line_point = self.last_bounds?.localize(&point)?;
        let last_layout = self.last_layout.as_ref()?;
        if last_layout.text.as_ref() != st.content.as_str() {
            return None;
        }
        let utf8_index = last_layout.closest_index_for_x(line_point.x);
        Some(st.offset_to_utf16(utf8_index))
    }
}

impl Focusable for ScreenshotPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ScreenshotPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = self.lang();
        self.render_list(lang, cx)
    }
}

fn panel_base(width: Pixels) -> gpui::Div {
    style::panel_base().w(width)
}

fn render_entry_row(
    row: gpui::Stateful<gpui::Div>,
    entry: &ScreenshotEntry,
    thumbs_dir: &Path,
    lang: Language,
    is_selected: bool,
) -> gpui::AnyElement {
    let mut left = div()
        .size(px(40.0))
        .rounded(px(style::tile_radius(40.0)))
        .overflow_hidden()
        .flex()
        .items_center()
        .justify_center();
    let thumb_path = if entry.thumb.is_empty() {
        None
    } else {
        Some(thumbs_dir.join(&entry.thumb))
    };
    left = match thumb_path {
        Some(path) if path.is_file() => left.bg(rgb(style::STAGE_BG)).child(
            img(path)
                .w(px(40.0))
                .h(px(40.0))
                .object_fit(ObjectFit::Contain),
        ),
        _ => left
            .bg(rgb(style::FAMILY_SCREENSHOT))
            .text_color(rgb(style::ON_BRAND))
            .text_sm()
            .child("图"),
    };
    let kb = entry.bytes as f64 / 1024.0;
    let offset = local_offset_secs();
    let time = kitty_core::translate::store::format_time(entry.taken_at, offset);
    let kind_label = if entry.kind == KIND_LONG {
        i18n::t("screenshot.long_image", lang)
    } else {
        i18n::t("screenshot.image", lang)
    };
    let title = entry.file_name.clone();
    let sub = format!("{kind_label} {}×{} · {:.0} KB · {time}", entry.width, entry.height, kb);
    let title_color = TEXT;
    let sub_color = if is_selected { SELECTED_MUTED } else { MUTED };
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
        .into_any_element()
}

/// 供设置页等使用的「保存目录」校验辅助（规整 + 可写性检查）。
pub fn validate_save_dir(raw: &str) -> Result<PathBuf, String> {
    let dir = normalize_save_dir(raw)?;
    kitty_core::screenshot::ensure_writable_dir(&dir)?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny_frame(color: u8) -> Frame {
        let mut frame = Frame::new(4, 4);
        for px in frame.rgba.chunks_mut(4) {
            px[0] = color;
            px[1] = color;
            px[2] = color;
            px[3] = 255;
        }
        frame
    }

    #[test]
    fn validate_save_dir_accepts_and_rejects() {
        let dir = std::env::temp_dir().join(format!("kitty-validate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(validate_save_dir(&dir.to_string_lossy()).is_ok());
        assert!(validate_save_dir("relative/path").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn persist_frame_writes_png_and_history() {
        let dir = std::env::temp_dir().join(format!("kitty-persist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut cfg = Config::default();
        cfg.screenshot.save_dir = dir.to_string_lossy().to_string();
        let frame = tiny_frame(10);
        let store = ScreenshotStore::open_in_memory().unwrap();
        let (path, fallback) =
            persist_frame_in(&store, &cfg, &frame, KIND_SCREEN, "app").unwrap();
        assert!(!fallback);
        assert!(path.is_file());
        assert_eq!(path.parent().unwrap(), dir);
        let decoded = kitty_core::screenshot::read_png_file(&path).unwrap();
        assert_eq!(decoded, frame);
        let list = store.list("", 0).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].path, path.to_string_lossy());
        assert_eq!(list[0].width, 4);
        assert_eq!(list[0].kind, KIND_SCREEN);
        assert!(!list[0].thumb.is_empty());
        assert!(store.thumbs_dir().join(&list[0].thumb).is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn broker_cancels_on_new_session() {
        let (tx, _rx) = mpsc::channel();
        let mut broker = LongShotBroker::new(tx);
        broker.cancel(&Config::default(), "none");
        assert!(broker.current.is_none());
    }
}
