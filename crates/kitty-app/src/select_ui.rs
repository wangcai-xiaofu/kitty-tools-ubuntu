//! 全屏冻结图选区：扩展抓整屏冻结帧后，这里自绘选区（不依赖系统截图 UI）。
//!
//! 交互：拖动选框后进入调整阶段（八向手柄改边/角，放大镜读数），单击选区内部确认；
//! 单击（几乎没拖动）选整屏；`Esc` 取消。

use crate::dbus_server::DaemonEvent;
use crate::style;
use gpui::prelude::*;
use gpui::{
    actions, canvas, div, fill, point, px, rgb, size, AnimationExt, Bounds, Context, CursorStyle,
    FocusHandle, ImageSource, KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, RenderImage, SharedString, Window,
};
use kitty_core::config::Language;
use kitty_core::i18n;
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::sync::Arc;

actions!(select_region, [Dismiss]);

/// 八向手柄边长（角手柄外移一半）与命中容差
const HANDLE_SIZE: f32 = 8.0;
const HANDLE_TOLERANCE: f32 = 4.0;
/// 放大镜：72×72 显示区、源 18×18 像素、放大 4 倍
const MAG_SIZE: f32 = 72.0;
const MAG_SRC: i32 = 18;
const MAG_ZOOM: i32 = 4;

/// 八向调整手柄（角在前：选区很小时优先命中角）
#[derive(Clone, Copy, PartialEq, Eq)]
enum Handle {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Top,
    Bottom,
    Left,
    Right,
}

impl Handle {
    const ALL: [Handle; 8] = [
        Handle::TopLeft,
        Handle::TopRight,
        Handle::BottomLeft,
        Handle::BottomRight,
        Handle::Top,
        Handle::Bottom,
        Handle::Left,
        Handle::Right,
    ];

    /// 手柄中心（选区 `(x, y, w, h)` 的阶段局部坐标）
    fn center(self, rect: (f32, f32, f32, f32)) -> (f32, f32) {
        let (x, y, w, h) = rect;
        let (mx, my) = (x + w / 2.0, y + h / 2.0);
        match self {
            Handle::TopLeft => (x, y),
            Handle::TopRight => (x + w, y),
            Handle::BottomLeft => (x, y + h),
            Handle::BottomRight => (x + w, y + h),
            Handle::Top => (mx, y),
            Handle::Bottom => (mx, y + h),
            Handle::Left => (x, my),
            Handle::Right => (x + w, my),
        }
    }

    fn moves_min_x(self) -> bool {
        matches!(self, Handle::TopLeft | Handle::BottomLeft | Handle::Left)
    }

    fn moves_max_x(self) -> bool {
        matches!(self, Handle::TopRight | Handle::BottomRight | Handle::Right)
    }

    fn moves_min_y(self) -> bool {
        matches!(self, Handle::TopLeft | Handle::TopRight | Handle::Top)
    }

    fn moves_max_y(self) -> bool {
        matches!(self, Handle::BottomLeft | Handle::BottomRight | Handle::Bottom)
    }
}

/// 鼠标落在哪个手柄上（容差 ±4px，角优先）
fn hit_handle(pos: (f32, f32), rect: (f32, f32, f32, f32)) -> Option<Handle> {
    Handle::ALL.into_iter().find(|handle| {
        let (cx, cy) = handle.center(rect);
        (pos.0 - cx).abs() <= HANDLE_TOLERANCE && (pos.1 - cy).abs() <= HANDLE_TOLERANCE
    })
}

/// 拖手柄：把该手柄管的边移到 `pos`，宽高最小 1（不翻面）
fn resized(rect: (f32, f32, f32, f32), handle: Handle, pos: (f32, f32)) -> (f32, f32, f32, f32) {
    let (x, y, w, h) = rect;
    let (mut x0, mut x1) = (x, x + w);
    let (mut y0, mut y1) = (y, y + h);
    if handle.moves_min_x() {
        x0 = pos.0;
    } else if handle.moves_max_x() {
        x1 = pos.0;
    }
    if handle.moves_min_y() {
        y0 = pos.1;
    } else if handle.moves_max_y() {
        y1 = pos.1;
    }
    if x1 - x0 < 1.0 {
        if handle.moves_min_x() {
            x0 = x1 - 1.0;
        } else {
            x1 = x0 + 1.0;
        }
    }
    if y1 - y0 < 1.0 {
        if handle.moves_min_y() {
            y0 = y1 - 1.0;
        } else {
            y1 = y0 + 1.0;
        }
    }
    (x0, y0, x1 - x0, y1 - y0)
}

/// 当前手势：没按下 / 拖出新选区 / 拖某个手柄
#[derive(Clone, Copy, PartialEq, Eq)]
enum Gesture {
    None,
    Draw,
    Resize(Handle),
}

/// 注册选区界面的按键绑定（键盘上下文 `Select`）。
pub fn bindings() -> Vec<KeyBinding> {
    vec![KeyBinding::new("escape", Dismiss, Some("Select"))]
}

pub struct SelectView {
    kind: String,
    session: String,
    path: PathBuf,
    image_width: u32,
    image_height: u32,
    lang: Language,
    events: Sender<DaemonEvent>,
    focus_handle: FocusHandle,
    stage: Rc<Cell<Option<Bounds<Pixels>>>>,
    anchor: Option<(f32, f32)>,
    current: Option<(f32, f32)>,
    /// 预先同步解码的冻结帧；窗口首帧直接带图，避免先闪出实时桌面。
    image: Option<Arc<RenderImage>>,
    /// 已松开鼠标确认选区，正在等标注编辑器/后续流程收尾。
    confirmed: bool,
    gesture: Gesture,
    /// 选区已形成、处于调整阶段（手柄 + 放大镜可用）
    adjusting: bool,
    /// 调整阶段按在选区内部，松开即确认
    press_inside: bool,
    /// 开始拖手柄时的选区（阶段局部坐标）
    resize_orig: Option<(f32, f32, f32, f32)>,
    /// 最近一次鼠标位置（阶段局部坐标）
    mouse: Option<(f32, f32)>,
    /// 悬停中的手柄
    hover: Option<Handle>,
    /// 放大镜裁剪缓存：((中心图坐标 x, y), 放大后的图)
    magnifier: Option<((u32, u32), Arc<RenderImage>)>,
}

/// 同步解码冻结帧为 GPUI 图像（RGBA → BGRA）。
fn preload_frozen_image(path: &Path) -> Option<Arc<RenderImage>> {
    let bytes = std::fs::read(path).ok()?;
    let frame = kitty_core::screenshot::decode_png(&bytes).ok()?;
    let mut bgra = frame.rgba;
    for pixel in bgra.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    let buffer = image::RgbaImage::from_raw(frame.width, frame.height, bgra)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
}

impl SelectView {
    pub fn new(
        kind: String,
        session: String,
        path: PathBuf,
        image_width: u32,
        image_height: u32,
        lang: Language,
        events: Sender<DaemonEvent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let image = preload_frozen_image(&path);
        SelectView {
            kind,
            session,
            path,
            image_width,
            image_height,
            lang,
            events,
            focus_handle,
            stage: Rc::new(Cell::new(None)),
            anchor: None,
            current: None,
            image,
            confirmed: false,
            gesture: Gesture::None,
            adjusting: false,
            press_inside: false,
            resize_orig: None,
            mouse: None,
            hover: None,
            magnifier: None,
        }
    }

    fn t(&self, key: &str) -> String {
        i18n::t(key, self.lang).to_string()
    }

    fn local_pos(&self, pos: Point<Pixels>) -> (f32, f32) {
        let (ox, oy) = self
            .stage
            .get()
            .map(|b| (b.origin.x.as_f32(), b.origin.y.as_f32()))
            .unwrap_or((0.0, 0.0));
        (pos.x.as_f32() - ox, pos.y.as_f32() - oy)
    }

    fn stage_size(&self) -> (f32, f32) {
        self.stage
            .get()
            .map(|b| (b.size.width.as_f32(), b.size.height.as_f32()))
            .unwrap_or((0.0, 0.0))
    }

    /// 当前选区（阶段局部坐标，已归一化）；没有拖动时为 None。
    fn drag_rect(&self) -> Option<(f32, f32, f32, f32)> {
        let (ax, ay) = self.anchor?;
        let (cx, cy) = self.current?;
        Some((ax.min(cx), ay.min(cy), (ax - cx).abs(), (ay - cy).abs()))
    }

    /// 把鼠标位置夹进阶段区域
    fn clamp_pos(&self, x: f32, y: f32) -> (f32, f32) {
        let (w, h) = self.stage_size();
        (
            if w > 0.0 { x.clamp(0.0, w) } else { x },
            if h > 0.0 { y.clamp(0.0, h) } else { y },
        )
    }

    /// 用矩形写下选区（两对角点）
    fn set_rect(&mut self, rect: (f32, f32, f32, f32)) {
        self.anchor = Some((rect.0, rect.1));
        self.current = Some((rect.0 + rect.2, rect.1 + rect.3));
    }

    fn on_down(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        if event.button != MouseButton::Left || self.confirmed {
            return;
        }
        let pos = self.local_pos(event.position);
        self.mouse = Some(pos);
        self.press_inside = false;
        // 调整阶段：手柄区域内优先调整手柄，点在选区内部松开确认，点在选区外重新拉新框。
        if self.adjusting {
            if let Some(rect) = self.drag_rect() {
                if let Some(handle) = hit_handle(pos, rect) {
                    self.gesture = Gesture::Resize(handle);
                    self.resize_orig = Some(rect);
                    cx.notify();
                    return;
                }
                let inside = pos.0 >= rect.0
                    && pos.0 <= rect.0 + rect.2
                    && pos.1 >= rect.1
                    && pos.1 <= rect.1 + rect.3;
                if inside {
                    self.gesture = Gesture::None;
                    self.press_inside = true;
                    cx.notify();
                    return;
                }
            }
            self.adjusting = false;
            self.hover = None;
        }
        self.anchor = Some(pos);
        self.current = Some(pos);
        self.gesture = Gesture::Draw;
        cx.notify();
    }

    fn on_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let pos = self.local_pos(event.position);
        self.mouse = Some(pos);
        match self.gesture {
            Gesture::Resize(handle) => {
                let (x, y) = self.clamp_pos(pos.0, pos.1);
                let orig = self.resize_orig.unwrap_or((0.0, 0.0, 1.0, 1.0));
                self.set_rect(resized(orig, handle, (x, y)));
                cx.notify();
            }
            Gesture::Draw => {
                let (x, y) = self.clamp_pos(pos.0, pos.1);
                self.current = Some((x, y));
                cx.notify();
            }
            Gesture::None => {
                // 调整阶段：只更新手柄悬停高亮与放大镜位置。
                let hover = if self.adjusting && !self.confirmed {
                    self.drag_rect().and_then(|rect| hit_handle(pos, rect))
                } else {
                    None
                };
                if hover != self.hover {
                    self.hover = hover;
                    cx.notify();
                }
            }
        }
    }

    fn on_up(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.button != MouseButton::Left || self.confirmed {
            return;
        }
        let pos = self.local_pos(event.position);
        self.mouse = Some(pos);
        match self.gesture {
            Gesture::Resize(handle) => {
                let (x, y) = self.clamp_pos(pos.0, pos.1);
                let orig = self.resize_orig.unwrap_or((0.0, 0.0, 1.0, 1.0));
                self.set_rect(resized(orig, handle, (x, y)));
                self.gesture = Gesture::None;
                self.resize_orig = None;
                self.adjusting = true;
                cx.notify();
            }
            Gesture::Draw => {
                let (x, y) = self.clamp_pos(pos.0, pos.1);
                self.current = Some((x, y));
                self.gesture = Gesture::None;
                let rect = self.drag_rect().unwrap_or((0.0, 0.0, 0.0, 0.0));
                let (sw, sh) = self.stage_size();
                // 几乎没拖动视为单击：选整屏（保持原行为）。
                if (rect.2 < 6.0 && rect.3 < 6.0) || sw <= 0.0 || sh <= 0.0 {
                    self.confirm(true, window, cx);
                } else {
                    // 选区已形成：进入调整阶段。
                    self.adjusting = true;
                    cx.notify();
                }
            }
            Gesture::None => {
                if self.press_inside && self.adjusting {
                    self.press_inside = false;
                    self.confirm(false, window, cx);
                }
            }
        }
    }

    /// 确认选区并发出事件；`full` 为真时选整屏。
    fn confirm(&mut self, full: bool, window: &mut Window, cx: &mut Context<Self>) {
        let rect = self.drag_rect().unwrap_or((0.0, 0.0, 0.0, 0.0));
        let (sw, sh) = self.stage_size();
        let image_w = self.image_width.max(1);
        let image_h = self.image_height.max(1);
        let full = full || sw <= 0.0 || sh <= 0.0;
        let img_rect = if full {
            (0, 0, image_w, image_h)
        } else {
            let sx = image_w as f32 / sw;
            let sy = image_h as f32 / sh;
            let rx = (rect.0 * sx).round().max(0.0) as u32;
            let ry = (rect.1 * sy).round().max(0.0) as u32;
            let rw = (rect.2 * sx).round().max(1.0) as u32;
            let rh = (rect.3 * sy).round().max(1.0) as u32;
            let rw = rw.min(image_w.saturating_sub(rx)).max(1);
            let rh = rh.min(image_h.saturating_sub(ry)).max(1);
            (rx, ry, rw, rh)
        };
        // 确认后先保留冻结画面，等标注编辑器/后续流程准备好再关闭，
        // 避免中途露出实时桌面造成闪一下。
        self.confirmed = true;
        self.adjusting = false;
        self.hover = None;
        cx.notify();
        let _ = self.events.send(DaemonEvent::SelectionConfirmed {
            kind: self.kind.clone(),
            session: self.session.clone(),
            path: self.path.to_string_lossy().to_string(),
            image_width: image_w,
            image_height: image_h,
            rect: img_rect,
        });
        let _ = window;
    }

    /// 把冻结帧按鼠标处的图坐标裁剪 18×18 像素并放大 4 倍（纯内存取像素，无 IO）。
    fn magnifier_image(&mut self, center: (u32, u32)) -> Option<Arc<RenderImage>> {
        if let Some((cached, image)) = &self.magnifier {
            if *cached == center {
                return Some(image.clone());
            }
        }
        let source = self.image.clone()?;
        let bytes = source.as_bytes(0)?;
        let iw = self.image_width as i64;
        let ih = self.image_height as i64;
        if iw <= 0 || ih <= 0 || bytes.len() < (iw * ih * 4) as usize {
            return None;
        }
        let side = (MAG_SRC * MAG_ZOOM) as usize;
        let half = MAG_SRC / 2;
        let mut buf: Vec<u8> = Vec::with_capacity(side * side * 4);
        for row in 0..MAG_SRC {
            let sy = (center.1 as i64 + row as i64 - half as i64).clamp(0, ih - 1) as usize;
            let mut line: Vec<u8> = Vec::with_capacity(side * 4);
            for col in 0..MAG_SRC {
                let sx = (center.0 as i64 + col as i64 - half as i64).clamp(0, iw - 1) as usize;
                let off = (sy * iw as usize + sx) * 4;
                let pixel = &bytes[off..off + 4];
                for _ in 0..MAG_ZOOM {
                    line.extend_from_slice(pixel);
                }
            }
            for _ in 0..MAG_ZOOM {
                buf.extend_from_slice(&line);
            }
        }
        let buffer = image::RgbaImage::from_raw(side as u32, side as u32, buf)?;
        let image = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
        self.magnifier = Some((center, image.clone()));
        Some(image)
    }

    fn dismiss(&mut self, _: &Dismiss, window: &mut Window, _cx: &mut Context<Self>) {
        if self.confirmed {
            return;
        }
        let _ = self.events.send(DaemonEvent::SelectionCancelled {
            kind: self.kind.clone(),
            session: self.session.clone(),
            path: self.path.to_string_lossy().to_string(),
        });
        window.remove_window();
    }
}

impl Render for SelectView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let stage = self.stage.clone();
        let drag = if self.confirmed { None } else { self.drag_rect() };
        let hint = self.t("screenshot.select.hint");
        // 选区在图片像素里的宽高（底部胶囊与放大镜旁的尺寸胶囊共用）。
        let px_dims: Option<(u32, u32)> = drag.map(|(_, _, w, h)| {
            let (sw, sh) = self.stage_size();
            let img_w = self.image_width.max(1);
            let img_h = self.image_height.max(1);
            let px_w = if sw > 0.0 {
                (w * img_w as f32 / sw).round().max(0.0) as u32
            } else {
                0
            };
            let px_h = if sh > 0.0 {
                (h * img_h as f32 / sh).round().max(0.0) as u32
            } else {
                0
            };
            (px_w, px_h)
        });
        let size_text: SharedString = match px_dims {
            Some((w, h)) => format!("{} × {}", w, h).into(),
            None => format!(
                "{} × {}",
                self.image_width.max(1),
                self.image_height.max(1)
            )
            .into(),
        };

        let overlay = canvas(
            move |bounds, _window, _cx| {
                stage.set(Some(bounds));
            },
            move |bounds, _state, window, _cx| {
                let bw = bounds.size.width.as_f32().max(1.0);
                let bh = bounds.size.height.as_f32().max(1.0);
                let to_quad = |r: (f32, f32, f32, f32), color: gpui::Hsla| {
                    let quad_bounds = Bounds::new(
                        point(bounds.origin.x + px(r.0), bounds.origin.y + px(r.1)),
                        size(px(r.2.max(0.0)), px(r.3.max(0.0))),
                    );
                    fill(quad_bounds, color)
                };
                let Some((rx, ry, rw, rh)) = drag else {
                    return;
                };
                let x0 = rx.clamp(0.0, bw);
                let y0 = ry.clamp(0.0, bh);
                let x1 = (rx + rw).clamp(0.0, bw);
                let y1 = (ry + rh).clamp(0.0, bh);
                let dark = gpui::hsla(0.0, 0.0, 0.0, 0.45);
                for r in [
                    (0.0, 0.0, bw, y0),
                    (0.0, y1, bw, bh - y1),
                    (0.0, y0, x0, y1 - y0),
                    (x1, y0, bw - x1, y1 - y0),
                ] {
                    if r.2 > 0.0 && r.3 > 0.0 {
                        window.paint_quad(to_quad(r, dark));
                    }
                }
                let brand = rgb(style::BRAND);
                let t = 2.0f32;
                let w = (x1 - x0).max(1.0);
                let h = (y1 - y0).max(1.0);
                for r in [
                    (x0, y0, w, t),
                    (x0, y1 - t, w, t),
                    (x0, y0, t, h),
                    (x1 - t, y0, t, h),
                ] {
                    window.paint_quad(to_quad(r, brand.into()));
                }
            },
        )
        .size_full();

        let image = match &self.image {
            Some(image) => gpui::img(ImageSource::Render(image.clone())),
            None => gpui::img(self.path.clone()),
        };
        let mut root = div()
            .id("select-root")
            .key_context("Select")
            .track_focus(&self.focus_handle)
            .size_full()
            .overflow_hidden()
            .on_action(cx.listener(Self::dismiss))
            .child(
                image
                    .absolute()
                    .inset_0()
                    .size_full()
                    .object_fit(gpui::ObjectFit::Fill),
            )
            .child(
                div()
                    .id("select-mask")
                    .absolute()
                    .inset_0()
                    .size_full()
                    .child(overlay)
                    .with_animation("select-mask-in", style::fade_in(), |el, t| el.opacity(t)),
            );
        // 调整阶段：八向手柄；拖拽/调整进行中堆叠放大镜 + 尺寸胶囊。
        let mut layer_children: Vec<gpui::AnyElement> = Vec::new();
        if self.adjusting && !self.confirmed {
            if let Some(rect) = self.drag_rect() {
                for handle in Handle::ALL {
                    let (cx, cy) = handle.center(rect);
                    let mut el = div()
                        .absolute()
                        .left(px(cx - HANDLE_SIZE / 2.0))
                        .top(px(cy - HANDLE_SIZE / 2.0))
                        .w(px(HANDLE_SIZE))
                        .h(px(HANDLE_SIZE))
                        .rounded(px(style::tile_radius(HANDLE_SIZE)))
                        .bg(rgb(style::BRAND))
                        .border_color(rgb(style::ON_BRAND));
                    el = if self.hover == Some(handle) {
                        el.border_2()
                    } else {
                        el.border_1()
                    };
                    layer_children.push(el.into_any_element());
                }
            }
        }
        if !self.confirmed && self.gesture != Gesture::None {
            if let Some((mx, my)) = self.mouse {
                let (sw, sh) = self.stage_size();
                let img_w = self.image_width.max(1);
                let img_h = self.image_height.max(1);
                // 鼠标处的图像素坐标（放大镜中心）
                let center = if sw > 0.0 && sh > 0.0 {
                    (
                        ((mx * img_w as f32 / sw).floor() as i64).clamp(0, img_w as i64 - 1) as u32,
                        ((my * img_h as f32 / sh).floor() as i64).clamp(0, img_h as i64 - 1) as u32,
                    )
                } else {
                    (0, 0)
                };
                // 默认在鼠标右下方 16px，靠边时翻到另一侧。
                let mut left = mx + 16.0;
                let mut top = my + 16.0;
                if sw > 0.0 && left + MAG_SIZE > sw {
                    left = mx - 16.0 - MAG_SIZE;
                }
                if sh > 0.0 && top + MAG_SIZE > sh {
                    top = my - 16.0 - MAG_SIZE;
                }
                let left = left.max(0.0);
                let top = top.max(0.0);
                if let Some(mag_image) = self.magnifier_image(center) {
                    layer_children.push(
                        div()
                            .id("select-magnifier")
                            .absolute()
                            .left(px(left))
                            .top(px(top))
                            .w(px(MAG_SIZE))
                            .h(px(MAG_SIZE))
                            .rounded(px(style::RADIUS_CARD))
                            .bg(rgb(style::CARD_BG))
                            .border_1()
                            .border_color(rgb(style::BRAND))
                            .shadow(style::floating_shadow())
                            .overflow_hidden()
                            .child(
                                gpui::img(ImageSource::Render(mag_image))
                                    .absolute()
                                    .inset_0()
                                    .size_full()
                                    .object_fit(gpui::ObjectFit::Fill),
                            )
                            // 十字准线（对准中心那个源像素的中点）
                            .child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .top(px(MAG_SIZE / 2.0 + MAG_ZOOM as f32 / 2.0))
                                    .w_full()
                                    .h(px(1.0))
                                    .bg(rgb(style::BRAND)),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .left(px(MAG_SIZE / 2.0 + MAG_ZOOM as f32 / 2.0))
                                    .h_full()
                                    .w(px(1.0))
                                    .bg(rgb(style::BRAND)),
                            )
                            .into_any_element(),
                    );
                }
                if let Some((pw, ph)) = px_dims {
                    layer_children.push(
                        div()
                            .id("select-magnifier-size")
                            .absolute()
                            .left(px(left))
                            .top(px(top + MAG_SIZE + 6.0))
                            .px(px(8.0))
                            .h(px(20.0))
                            .rounded(px(style::RADIUS_CONTROL))
                            .flex()
                            .items_center()
                            .bg(rgb(style::BRAND))
                            .text_color(rgb(style::ON_BRAND))
                            .text_xs()
                            .child(SharedString::from(format!("{} × {}", pw, ph)))
                            .into_any_element(),
                    );
                }
            }
        }
        if !layer_children.is_empty() {
            root = root.child(
                div()
                    .id("select-layer")
                    .absolute()
                    .inset_0()
                    .size_full()
                    .children(layer_children),
            );
        }
        if !self.confirmed {
            root = root.child(
                div()
                    .id("select-input")
                    .absolute()
                    .inset_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_between()
                    .p(px(18.0))
                    .cursor(CursorStyle::Crosshair)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|view, event: &MouseDownEvent, _window, cx| {
                            view.on_down(event, cx);
                        }),
                    )
                    .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, _window, cx| {
                        view.on_move(event, cx);
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|view, event: &MouseUpEvent, window, cx| {
                            view.on_up(event, window, cx);
                        }),
                    )
                    .child(
                        div()
                            .id("select-hint")
                            .h(px(30.0))
                            .max_w(px(style::PANEL_WIDTH))
                            .px(px(14.0))
                            .rounded(px(15.0))
                            .flex()
                            .items_center()
                            .bg(rgb(style::BRAND))
                            .text_color(rgb(style::ON_BRAND))
                            .text_sm()
                            .truncate()
                            .child(hint)
                            .with_animation("select-hint-in", style::fade_in(), |el, t| {
                                el.opacity(t)
                            }),
                    )
                    .child(
                        div()
                            .id("select-size")
                            .h(px(30.0))
                            .px(px(14.0))
                            .rounded(px(15.0))
                            .flex()
                            .items_center()
                            .bg(rgb(style::BRAND))
                            .text_color(rgb(style::ON_BRAND))
                            .text_sm()
                            .truncate()
                            .child(size_text)
                            .with_animation("select-size-in", style::fade_in(), |el, t| {
                                el.opacity(t)
                            }),
                    ),
            );
        }
        root
    }
}
