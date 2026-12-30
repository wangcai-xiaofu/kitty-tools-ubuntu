//! 标注文档模型：工具、形状、命中测试与文档操作（纯数据，可序列化为 JSON 存历史）。
//!
//! 坐标一律是图片像素坐标（左上角原点，y 向下），与 PNG 像素一一对应。

use serde::{Deserialize, Serialize};

/// 标注工具。顺序即 UI 工具栏顺序。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Tool {
    Rectangle,
    Ellipse,
    Arrow,
    Line,
    Pen,
    Highlighter,
    Text,
    Counter,
    Mosaic,
    Spotlight,
}

impl Tool {
    pub const ALL: [Tool; 10] = [
        Tool::Rectangle,
        Tool::Ellipse,
        Tool::Arrow,
        Tool::Line,
        Tool::Pen,
        Tool::Highlighter,
        Tool::Text,
        Tool::Counter,
        Tool::Mosaic,
        Tool::Spotlight,
    ];

    /// i18n key。
    pub fn label_key(self) -> &'static str {
        match self {
            Tool::Rectangle => "annot.tool.rectangle",
            Tool::Ellipse => "annot.tool.ellipse",
            Tool::Arrow => "annot.tool.arrow",
            Tool::Line => "annot.tool.line",
            Tool::Pen => "annot.tool.pen",
            Tool::Highlighter => "annot.tool.highlighter",
            Tool::Text => "annot.tool.text",
            Tool::Counter => "annot.tool.counter",
            Tool::Mosaic => "annot.tool.mosaic",
            Tool::Spotlight => "annot.tool.spotlight",
        }
    }

    /// 工具栏上的单字/符号图标（不依赖字体图标）。
    pub fn symbol(self) -> &'static str {
        match self {
            Tool::Rectangle => "▭",
            Tool::Ellipse => "◯",
            Tool::Arrow => "↗",
            Tool::Line => "╱",
            Tool::Pen => "✎",
            Tool::Highlighter => "▬",
            Tool::Text => "T",
            Tool::Counter => "1",
            Tool::Mosaic => "▩",
            Tool::Spotlight => "◉",
        }
    }

    /// 是否可选颜色（马赛克、聚光灯没有颜色）。
    pub fn has_color(self) -> bool {
        !matches!(self, Tool::Mosaic | Tool::Spotlight)
    }

    /// 拖出来的工具；文字、序号是单击放置。
    pub fn is_drag_drawn(self) -> bool {
        !matches!(self, Tool::Text | Tool::Counter)
    }

    /// 选项分段（下标存进文档，顺序不能改）。
    pub fn option_keys(self) -> &'static [&'static str] {
        match self {
            Tool::Rectangle | Tool::Ellipse => &[
                "annot.option.hollow",
                "annot.option.solid",
            ],
            Tool::Arrow => &["annot.option.single", "annot.option.double"],
            Tool::Text => &[
                "annot.option.plain",
                "annot.option.outline",
                "annot.option.fill",
            ],
            Tool::Mosaic => &["annot.option.pixel", "annot.option.blur"],
            _ => &[],
        }
    }

    pub fn weight_keys(self) -> &'static [&'static str] {
        match self {
            Tool::Text => &["annot.weight.small", "annot.weight.medium", "annot.weight.large"],
            Tool::Spotlight => &["annot.weight.light", "annot.weight.mid", "annot.weight.deep"],
            Tool::Mosaic => &["annot.weight.weak", "annot.weight.medium", "annot.weight.strong"],
            _ => &["annot.weight.thin", "annot.weight.medium", "annot.weight.thick"],
        }
    }
}

/// 形状几何。坐标是图片像素。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Shape {
    Rect { x: f32, y: f32, w: f32, h: f32 },
    Ellipse { x: f32, y: f32, w: f32, h: f32 },
    Arrow { x1: f32, y1: f32, x2: f32, y2: f32 },
    Line { x1: f32, y1: f32, x2: f32, y2: f32 },
    Pen { points: Vec<[f32; 2]> },
    Highlighter { points: Vec<[f32; 2]> },
    Text { x: f32, y: f32 },
    Counter { x: f32, y: f32 },
    Mosaic { x: f32, y: f32, w: f32, h: f32 },
    Spotlight { x: f32, y: f32, w: f32, h: f32 },
}

impl Shape {
    /// 几何包围盒 `(x, y, w, h)`（不含线宽与文字实际宽高）。
    pub fn bounds(&self) -> (f32, f32, f32, f32) {
        match self {
            Shape::Rect { x, y, w, h }
            | Shape::Ellipse { x, y, w, h }
            | Shape::Mosaic { x, y, w, h }
            | Shape::Spotlight { x, y, w, h } => (*x, *y, *w, *h),
            Shape::Arrow { x1, y1, x2, y2 } | Shape::Line { x1, y1, x2, y2 } => {
                let x = x1.min(*x2);
                let y = y1.min(*y2);
                (x, y, (x2 - x1).abs(), (y2 - y1).abs())
            }
            Shape::Pen { points } | Shape::Highlighter { points } => {
                let mut min_x = f32::MAX;
                let mut min_y = f32::MAX;
                let mut max_x = f32::MIN;
                let mut max_y = f32::MIN;
                for p in points {
                    min_x = min_x.min(p[0]);
                    min_y = min_y.min(p[1]);
                    max_x = max_x.max(p[0]);
                    max_y = max_y.max(p[1]);
                }
                if points.is_empty() {
                    (0.0, 0.0, 0.0, 0.0)
                } else {
                    (min_x, min_y, max_x - min_x, max_y - min_y)
                }
            }
            Shape::Text { x, y } | Shape::Counter { x, y } => (*x, *y, 0.0, 0.0),
        }
    }

    pub fn translate(&mut self, dx: f32, dy: f32) {
        match self {
            Shape::Rect { x, y, .. }
            | Shape::Ellipse { x, y, .. }
            | Shape::Mosaic { x, y, .. }
            | Shape::Spotlight { x, y, .. }
            | Shape::Text { x, y }
            | Shape::Counter { x, y } => {
                *x += dx;
                *y += dy;
            }
            Shape::Arrow { x1, y1, x2, y2 } | Shape::Line { x1, y1, x2, y2 } => {
                *x1 += dx;
                *y1 += dy;
                *x2 += dx;
                *y2 += dy;
            }
            Shape::Pen { points } | Shape::Highlighter { points } => {
                for p in points.iter_mut() {
                    p[0] += dx;
                    p[1] += dy;
                }
            }
        }
    }

    /// 拖拽结束时把反向拖出的负宽高规整成正的。
    pub fn normalize(&mut self) {
        match self {
            Shape::Rect { x, y, w, h }
            | Shape::Ellipse { x, y, w, h }
            | Shape::Mosaic { x, y, w, h }
            | Shape::Spotlight { x, y, w, h } => {
                if *w < 0.0 {
                    *x += *w;
                    *w = -*w;
                }
                if *h < 0.0 {
                    *y += *h;
                    *h = -*h;
                }
            }
            _ => {}
        }
    }

    /// 是否小到不该保留（误点/误拖）。
    pub fn is_tiny(&self) -> bool {
        match self {
            Shape::Rect { w, h, .. }
            | Shape::Ellipse { w, h, .. }
            | Shape::Mosaic { w, h, .. }
            | Shape::Spotlight { w, h, .. } => *w < 3.0 || *h < 3.0,
            Shape::Arrow { x1, y1, x2, y2 } | Shape::Line { x1, y1, x2, y2 } => {
                ((x2 - x1).powi(2) + (y2 - y1).powi(2)).sqrt() < 4.0
            }
            Shape::Pen { points } | Shape::Highlighter { points } => points.len() < 2,
            Shape::Text { .. } | Shape::Counter { .. } => false,
        }
    }
}

pub const DEFAULT_COLOR: u32 = 0xff3b30;
pub const DEFAULT_WIDTH: f32 = 3.0;

fn default_color() -> u32 {
    DEFAULT_COLOR
}
fn default_width() -> f32 {
    DEFAULT_WIDTH
}

/// 一条标注。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Annotation {
    #[serde(default)]
    pub id: u64,
    pub tool: Tool,
    pub shape: Shape,
    #[serde(default = "default_color")]
    pub color: u32,
    #[serde(default = "default_width")]
    pub width: f32,
    /// 选项：矩形/椭圆 0 空心 1 实心；箭头 0 单头 1 双头；文字 0 无底 1 描边 2 底色；
    /// 马赛克 0 像素 1 模糊。
    #[serde(default)]
    pub option: u8,
    /// 粗细档：0/1/2。
    #[serde(default = "default_weight")]
    pub weight: u8,
    /// 文字内容（`Tool::Counter` 为空，序号按出现顺序自动编号）。
    #[serde(default)]
    pub text: String,
}

fn default_weight() -> u8 {
    1
}

impl Annotation {
    pub fn new(tool: Tool, shape: Shape) -> Self {
        Annotation {
            id: 0,
            tool,
            shape,
            color: DEFAULT_COLOR,
            width: DEFAULT_WIDTH,
            option: 0,
            weight: 1,
            text: String::new(),
        }
    }
}

pub fn text_size(weight: u8) -> f32 {
    match weight {
        0 => 18.0,
        1 => 24.0,
        _ => 32.0,
    }
}

pub fn counter_radius(weight: u8) -> f32 {
    match weight {
        0 => 14.0,
        1 => 18.0,
        _ => 22.0,
    }
}

pub fn mosaic_block(weight: u8) -> u32 {
    match weight {
        0 => 8,
        1 => 14,
        _ => 22,
    }
}

pub fn blur_radius(weight: u8) -> u32 {
    match weight {
        0 => 6,
        1 => 12,
        _ => 20,
    }
}

pub fn spotlight_alpha(weight: u8) -> u8 {
    match weight {
        0 => 90,
        1 => 150,
        _ => 210,
    }
}

/// 粗估文字宽度（命中测试用；真实排版在渲染时由 cosmic-text 完成）。
pub fn estimate_text_width(text: &str, size: f32) -> f32 {
    let mut w = 0.0;
    for ch in text.chars() {
        w += if ch == ' ' {
            0.32
        } else if (ch as u32) < 0x80 {
            0.56
        } else {
            1.0
        };
    }
    w * size
}

pub fn distance_to_segment(px: f32, py: f32, x1: f32, y1: f32, x2: f32, y2: f32) -> f32 {
    let dx = x2 - x1;
    let dy = y2 - y1;
    let len2 = dx * dx + dy * dy;
    if len2 <= f32::EPSILON {
        return ((px - x1).powi(2) + (py - y1).powi(2)).sqrt();
    }
    let t = (((px - x1) * dx + (py - y1) * dy) / len2).clamp(0.0, 1.0);
    let cx = x1 + t * dx;
    let cy = y1 + t * dy;
    ((px - cx).powi(2) + (py - cy).powi(2)).sqrt()
}

/// 标注文档：原图尺寸 + 标注列表（顺序即绘制顺序）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Doc {
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub annotations: Vec<Annotation>,
    #[serde(default)]
    pub next_id: u64,
}

impl Doc {
    pub fn new(width: u32, height: u32) -> Self {
        Doc {
            width,
            height,
            annotations: Vec::new(),
            next_id: 1,
        }
    }

    /// 追加一条标注并分配 id，返回 id。
    pub fn push(&mut self, mut ann: Annotation) -> u64 {
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        ann.id = id;
        self.annotations.push(ann);
        id
    }

    pub fn remove(&mut self, id: u64) -> Option<Annotation> {
        let idx = self.annotations.iter().position(|a| a.id == id)?;
        Some(self.annotations.remove(idx))
    }

    /// 撤销删除：放回原位置。
    pub fn insert_at(&mut self, idx: usize, ann: Annotation) {
        let idx = idx.min(self.annotations.len());
        self.annotations.insert(idx, ann);
    }

    pub fn get(&self, id: u64) -> Option<&Annotation> {
        self.annotations.iter().find(|a| a.id == id)
    }

    pub fn get_mut(&mut self, id: u64) -> Option<&mut Annotation> {
        self.annotations.iter_mut().find(|a| a.id == id)
    }

    pub fn index_of(&self, id: u64) -> Option<usize> {
        self.annotations.iter().position(|a| a.id == id)
    }

    /// 序号标注的编号（按出现顺序从 1 开始）。
    pub fn counter_number(&self, id: u64) -> Option<u32> {
        let mut n = 0;
        for a in &self.annotations {
            if a.tool == Tool::Counter {
                n += 1;
                if a.id == id {
                    return Some(n);
                }
            }
        }
        None
    }

    /// 命中测试：返回最上层（最后绘制）的标注 id。`tol` 是额外容差（像素）。
    pub fn hit(&self, x: f32, y: f32, tol: f32) -> Option<u64> {
        for ann in self.annotations.iter().rev() {
            if annotation_hit(ann, x, y, tol) {
                return Some(ann.id);
            }
        }
        None
    }

    pub fn move_by(&mut self, id: u64, dx: f32, dy: f32) {
        if let Some(ann) = self.get_mut(id) {
            ann.shape.translate(dx, dy);
        }
    }

    /// 复制一条标注（偏移 `dx, dy`），插入到最上层，返回新 id。
    pub fn duplicate(&mut self, id: u64, dx: f32, dy: f32) -> Option<u64> {
        let src = self.get(id)?.clone();
        let mut copy = src;
        copy.shape.translate(dx, dy);
        Some(self.push(copy))
    }

    /// 把所有标注夹回图片范围，避免拖出画面后看不见/保存到画布外。
    pub fn clamp_to_canvas(&mut self) {
        let max_w = self.width as f32;
        let max_h = self.height as f32;
        for ann in self.annotations.iter_mut() {
            let (x, y, w, h) = ann.shape.bounds();
            let mut dx = 0.0;
            let mut dy = 0.0;
            if x + w > max_w {
                dx = max_w - (x + w);
            }
            if x + dx < 0.0 {
                dx = -x;
            }
            if y + h > max_h {
                dy = max_h - (y + h);
            }
            if y + dy < 0.0 {
                dy = -y;
            }
            if dx != 0.0 || dy != 0.0 {
                ann.shape.translate(dx, dy);
            }
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    pub fn from_json(json: &str) -> Option<Doc> {
        let trimmed = json.trim();
        if trimmed.is_empty() {
            return None;
        }
        serde_json::from_str(trimmed).ok()
    }
}

pub fn annotation_hit(ann: &Annotation, x: f32, y: f32, tol: f32) -> bool {
    let stroke = ann.width * 0.5 + tol;
    match &ann.shape {
        Shape::Rect { x: rx, y: ry, w, h }
        | Shape::Ellipse { x: rx, y: ry, w, h }
        | Shape::Mosaic { x: rx, y: ry, w, h }
        | Shape::Spotlight { x: rx, y: ry, w, h } => {
            x >= *rx - tol && x <= *rx + *w + tol && y >= *ry - tol && y <= *ry + *h + tol
        }
        Shape::Arrow { x1, y1, x2, y2 } | Shape::Line { x1, y1, x2, y2 } => {
            distance_to_segment(x, y, *x1, *y1, *x2, *y2) <= stroke.max(tol)
        }
        Shape::Pen { points } | Shape::Highlighter { points } => {
            if points.len() == 1 {
                return distance_to_segment(x, y, points[0][0], points[0][1], points[0][0], points[0][1])
                    <= stroke.max(tol);
            }
            points.windows(2).any(|w| {
                distance_to_segment(x, y, w[0][0], w[0][1], w[1][0], w[1][1]) <= stroke.max(tol)
            })
        }
        Shape::Text { x: tx, y: ty } => {
            let size = text_size(ann.weight);
            let w = estimate_text_width(&ann.text, size).max(size * 0.5);
            let h = size * 1.25;
            x >= *tx - tol && x <= *tx + w + tol && y >= *ty - tol && y <= *ty + h + tol
        }
        Shape::Counter { x: cx, y: cy } => {
            let r = counter_radius(ann.weight) + tol;
            ((x - cx).powi(2) + (y - cy).powi(2)).sqrt() <= r
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_flips_negative_rects() {
        let mut s = Shape::Rect {
            x: 30.0,
            y: 40.0,
            w: -10.0,
            h: -20.0,
        };
        s.normalize();
        assert_eq!(
            s,
            Shape::Rect {
                x: 20.0,
                y: 20.0,
                w: 10.0,
                h: 20.0
            }
        );
    }

    #[test]
    fn doc_push_assigns_ids_and_hit_is_topmost() {
        let mut doc = Doc::new(200, 200);
        let a = doc.push(Annotation::new(
            Tool::Rectangle,
            Shape::Rect {
                x: 10.0,
                y: 10.0,
                w: 50.0,
                h: 50.0,
            },
        ));
        let b = doc.push(Annotation::new(
            Tool::Ellipse,
            Shape::Ellipse {
                x: 20.0,
                y: 20.0,
                w: 50.0,
                h: 50.0,
            },
        ));
        assert_eq!((a, b), (1, 2));
        assert_eq!(doc.hit(25.0, 25.0, 2.0), Some(2));
        assert_eq!(doc.hit(12.0, 12.0, 2.0), Some(1));
        assert_eq!(doc.hit(150.0, 150.0, 2.0), None);
    }

    #[test]
    fn line_hit_uses_distance() {
        let mut doc = Doc::new(200, 200);
        doc.push(Annotation::new(
            Tool::Line,
            Shape::Line {
                x1: 10.0,
                y1: 10.0,
                x2: 110.0,
                y2: 10.0,
            },
        ));
        assert_eq!(doc.hit(60.0, 12.0, 1.0), Some(1));
        assert_eq!(doc.hit(60.0, 30.0, 1.0), None);
    }

    #[test]
    fn counters_number_by_order() {
        let mut doc = Doc::new(200, 200);
        let a = doc.push(Annotation::new(Tool::Counter, Shape::Counter { x: 10.0, y: 10.0 }));
        let b = doc.push(Annotation::new(Tool::Counter, Shape::Counter { x: 20.0, y: 20.0 }));
        assert_eq!(doc.counter_number(a), Some(1));
        assert_eq!(doc.counter_number(b), Some(2));
        doc.remove(a);
        assert_eq!(doc.counter_number(b), Some(1));
        assert_eq!(doc.counter_number(a), None);
    }

    #[test]
    fn remove_insert_and_undo_restores_order() {
        let mut doc = Doc::new(100, 100);
        let a = doc.push(Annotation::new(Tool::Rectangle, Shape::Rect { x: 0.0, y: 0.0, w: 10.0, h: 10.0 }));
        let b = doc.push(Annotation::new(Tool::Rectangle, Shape::Rect { x: 5.0, y: 5.0, w: 10.0, h: 10.0 }));
        let idx = doc.index_of(a).unwrap();
        let removed = doc.remove(a).unwrap();
        assert_eq!(doc.annotations.len(), 1);
        doc.insert_at(idx, removed);
        assert_eq!(doc.annotations.iter().map(|x| x.id).collect::<Vec<_>>(), vec![a, b]);
    }

    #[test]
    fn duplicate_offsets_and_clamps() {
        let mut doc = Doc::new(100, 100);
        let a = doc.push(Annotation::new(Tool::Rectangle, Shape::Rect { x: 80.0, y: 80.0, w: 15.0, h: 15.0 }));
        let b = doc.duplicate(a, 10.0, 10.0).unwrap();
        assert_eq!(doc.get(b).unwrap().shape, Shape::Rect { x: 90.0, y: 90.0, w: 15.0, h: 15.0 });
        doc.clamp_to_canvas();
        assert_eq!(doc.get(b).unwrap().shape, Shape::Rect { x: 85.0, y: 85.0, w: 15.0, h: 15.0 });
    }

    #[test]
    fn json_roundtrip() {
        let mut doc = Doc::new(300, 200);
        let id = doc.push(Annotation {
            text: "你好".into(),
            ..Annotation::new(Tool::Text, Shape::Text { x: 12.0, y: 34.0 })
        });
        let json = doc.to_json();
        let back = Doc::from_json(&json).unwrap();
        assert_eq!(back, doc);
        assert_eq!(back.get(id).unwrap().text, "你好");
        assert!(Doc::from_json("").is_none());
        assert!(Doc::from_json("not json").is_none());
    }
}
