//! 把标注文档画进 [`Frame`]（导出 PNG、复制到剪贴板、钉图都用这一份渲染）。
//!
//! 所有图元都是纯 Rust 像素运算（抗锯齿用的覆盖度近似），不依赖任何系统绘图库；
//! 文字/序号用 [`TextEngine`]（cosmic-text）光栅化。

use super::model::{
    blur_radius, counter_radius, mosaic_block, spotlight_alpha, text_size, Annotation, Doc, Shape,
};
use super::text::TextEngine;
use crate::screenshot::Frame;

#[inline]
pub(crate) fn blend_pixel(frame: &mut Frame, x: i32, y: i32, color: u32, alpha: f32) {
    if alpha <= 0.0 || x < 0 || y < 0 || x >= frame.width as i32 || y >= frame.height as i32 {
        return;
    }
    let idx = ((y as u32 * frame.width + x as u32) * 4) as usize;
    let sr = ((color >> 16) & 0xff) as f32;
    let sg = ((color >> 8) & 0xff) as f32;
    let sb = (color & 0xff) as f32;
    let a = alpha.clamp(0.0, 1.0);
    let inv = 1.0 - a;
    frame.rgba[idx] = (sr * a + frame.rgba[idx] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    frame.rgba[idx + 1] =
        (sg * a + frame.rgba[idx + 1] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    frame.rgba[idx + 2] =
        (sb * a + frame.rgba[idx + 2] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    frame.rgba[idx + 3] = 255;
}

fn blend_black(frame: &mut Frame, x: i32, y: i32, alpha: f32) {
    blend_pixel(frame, x, y, 0x000000, alpha);
}

fn fill_rect(frame: &mut Frame, x: f32, y: f32, w: f32, h: f32, color: u32, alpha: f32) {
    let x0 = x.floor() as i32;
    let y0 = y.floor() as i32;
    let x1 = (x + w).ceil() as i32;
    let y1 = (y + h).ceil() as i32;
    for py in y0..y1 {
        for px in x0..x1 {
            let cx = px as f32 + 0.5;
            let cy = py as f32 + 0.5;
            // 边缘 1px 抗锯齿
            let cov_x = (px as f32 + 1.0 - x).min(x + w - px as f32).clamp(0.0, 1.0);
            let cov_y = (py as f32 + 1.0 - y).min(y + h - py as f32).clamp(0.0, 1.0);
            let _ = (cx, cy);
            blend_pixel(frame, px, py, color, alpha * cov_x * cov_y);
        }
    }
}

fn stroke_rect(frame: &mut Frame, x: f32, y: f32, w: f32, h: f32, half_w: f32, color: u32) {
    let pad = half_w + 1.0;
    let x0 = (x - pad).floor() as i32;
    let y0 = (y - pad).floor() as i32;
    let x1 = (x + w + pad).ceil() as i32;
    let y1 = (y + h + pad).ceil() as i32;
    let (rx0, ry0, rx1, ry1) = (x, y, x + w, y + h);
    for py in y0..y1 {
        for px in x0..x1 {
            let cx = px as f32 + 0.5;
            let cy = py as f32 + 0.5;
            // 到矩形边框的距离：在矩形内部取到最近边距离，外部取到最近点距离
            let dx_out = if cx < rx0 {
                rx0 - cx
            } else if cx > rx1 {
                cx - rx1
            } else {
                0.0
            };
            let dy_out = if cy < ry0 {
                ry0 - cy
            } else if cy > ry1 {
                cy - ry1
            } else {
                0.0
            };
            let dist = if dx_out > 0.0 || dy_out > 0.0 {
                (dx_out * dx_out + dy_out * dy_out).sqrt()
            } else {
                // 在矩形内部：到最近边的距离
                let d_left = cx - rx0;
                let d_right = rx1 - cx;
                let d_top = cy - ry0;
                let d_bottom = ry1 - cy;
                d_left.min(d_right).min(d_top).min(d_bottom)
            };
            let cov = (half_w + 0.5 - dist).clamp(0.0, 1.0);
            blend_pixel(frame, px, py, color, cov);
        }
    }
}

/// 椭圆（含抗锯齿）的填充 / 描边。
fn ellipse(frame: &mut Frame, x: f32, y: f32, w: f32, h: f32, fill: bool, half_w: f32, color: u32, alpha: f32) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let cx = x + w * 0.5;
    let cy = y + h * 0.5;
    let a = (w * 0.5).max(0.5);
    let b = (h * 0.5).max(0.5);
    let pad = if fill { 1.0 } else { half_w + 1.0 };
    let px0 = (x - pad).floor() as i32;
    let py0 = (y - pad).floor() as i32;
    let px1 = (x + w + pad).ceil() as i32;
    let py1 = (y + h + pad).ceil() as i32;
    for py in py0..py1 {
        for px in px0..px1 {
            let u = (px as f32 + 0.5 - cx) / a;
            let v = (py as f32 + 0.5 - cy) / b;
            let q = (u * u + v * v).sqrt();
            let gx = (px as f32 + 0.5 - cx) / (a * a);
            let gy = (py as f32 + 0.5 - cy) / (b * b);
            let denom = (gx * gx + gy * gy).sqrt();
            // |梯度| ≈ 1 / (q / denom) → 有符号距离 = (q - 1) * q / denom
            let dist = if denom > 1e-6 {
                (q - 1.0) * q / denom
            } else {
                (q - 1.0) * a.min(b)
            };
            let cov = if fill {
                (0.5 - dist).clamp(0.0, 1.0)
            } else {
                (half_w + 0.5 - dist.abs()).clamp(0.0, 1.0)
            };
            blend_pixel(frame, px, py, color, cov * alpha);
        }
    }
}

fn stroke_segment(
    frame: &mut Frame,
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    half_w: f32,
    color: u32,
    alpha: f32,
) {
    let pad = half_w + 1.0;
    let px0 = (x1.min(x2) - pad).floor() as i32;
    let py0 = (y1.min(y2) - pad).floor() as i32;
    let px1 = (x1.max(x2) + pad).ceil() as i32;
    let py1 = (y1.max(y2) + pad).ceil() as i32;
    let dx = x2 - x1;
    let dy = y2 - y1;
    let len2 = dx * dx + dy * dy;
    for py in py0..py1 {
        for px in px0..px1 {
            let cx = px as f32 + 0.5;
            let cy = py as f32 + 0.5;
            let t = if len2 <= f32::EPSILON {
                0.0
            } else {
                (((cx - x1) * dx + (cy - y1) * dy) / len2).clamp(0.0, 1.0)
            };
            let qx = x1 + t * dx;
            let qy = y1 + t * dy;
            let dist = ((cx - qx).powi(2) + (cy - qy).powi(2)).sqrt();
            let cov = (half_w + 0.5 - dist).clamp(0.0, 1.0);
            blend_pixel(frame, px, py, color, cov * alpha);
        }
    }
}

fn stroke_polyline(
    frame: &mut Frame,
    points: &[[f32; 2]],
    half_w: f32,
    color: u32,
    alpha: f32,
) {
    if points.len() == 1 {
        stroke_segment(
            frame,
            points[0][0],
            points[0][1],
            points[0][0],
            points[0][1],
            half_w,
            color,
            alpha,
        );
        return;
    }
    for w in points.windows(2) {
        stroke_segment(
            frame, w[0][0], w[0][1], w[1][0], w[1][1], half_w, color, alpha,
        );
    }
    for p in points {
        // 圆角连接
        stroke_segment(frame, p[0], p[1], p[0], p[1], half_w, color, alpha);
    }
}

fn fill_triangle(frame: &mut Frame, a: [f32; 2], b: [f32; 2], c: [f32; 2], color: u32) {
    let min_x = a[0].min(b[0]).min(c[0]).floor() as i32;
    let max_x = a[0].max(b[0]).max(c[0]).ceil() as i32;
    let min_y = a[1].min(b[1]).min(c[1]).floor() as i32;
    let max_y = a[1].max(b[1]).max(c[1]).ceil() as i32;
    let area = edge(a, b, c);
    if area.abs() < 1e-6 {
        return;
    }
    for py in min_y..=max_y {
        for px in min_x..=max_x {
            let p = [px as f32 + 0.5, py as f32 + 0.5];
            let w0 = edge(b, c, p) / area;
            let w1 = edge(c, a, p) / area;
            let w2 = edge(a, b, p) / area;
            if w0 >= 0.0 && w1 >= 0.0 && w2 >= 0.0 {
                blend_pixel(frame, px, py, color, 1.0);
            }
        }
    }
}

fn edge(a: [f32; 2], b: [f32; 2], p: [f32; 2]) -> f32 {
    (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
}

fn draw_arrow(frame: &mut Frame, ann: &Annotation, x1: f32, y1: f32, x2: f32, y2: f32) {
    let dx = x2 - x1;
    let dy = y2 - y1;
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1e-3 {
        return;
    }
    let ux = dx / len;
    let uy = dy / len;
    let px = -uy;
    let py = ux;
    let half_w = ann.width * 0.5;
    let head_len = (ann.width * 4.5).clamp(12.0, 46.0).min(len * 0.9);
    let head_half = (ann.width * 2.0).clamp(6.0, 20.0);
    let base_x = x2 - ux * head_len;
    let base_y = y2 - uy * head_len;
    stroke_segment(frame, x1, y1, base_x + ux * 1.0, base_y + uy * 1.0, half_w, ann.color, 1.0);
    let tip = [x2, y2];
    let left = [base_x + px * head_half, base_y + py * head_half];
    let right = [base_x - px * head_half, base_y - py * head_half];
    fill_triangle(frame, tip, left, right, ann.color);
    if ann.option == 1 {
        // 双头
        let base2_x = x1 + ux * head_len;
        let base2_y = y1 + uy * head_len;
        let tip2 = [x1, y1];
        let left2 = [base2_x + px * head_half, base2_y + py * head_half];
        let right2 = [base2_x - px * head_half, base2_y - py * head_half];
        fill_triangle(frame, tip2, left2, right2, ann.color);
    }
}

fn luminance(color: u32) -> f32 {
    let r = ((color >> 16) & 0xff) as f32 / 255.0;
    let g = ((color >> 8) & 0xff) as f32 / 255.0;
    let b = (color & 0xff) as f32 / 255.0;
    0.299 * r + 0.587 * g + 0.114 * b
}

fn apply_mosaic(frame: &mut Frame, x: f32, y: f32, w: f32, h: f32, blur: bool, weight: u8) {
    let x0 = x.round().max(0.0) as u32;
    let y0 = y.round().max(0.0) as u32;
    let x1 = (x + w).round().min(frame.width as f32) as u32;
    let y1 = (y + h).round().min(frame.height as f32) as u32;
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let rw = (x1 - x0) as usize;
    let rh = (y1 - y0) as usize;
    // 先把区域拷出来（马赛克基于当前画面取样）
    let mut src = vec![0u8; rw * rh * 4];
    for row in 0..rh {
        let s = (((y0 as usize + row) * frame.width as usize + x0 as usize) * 4) as usize;
        let d = row * rw * 4;
        src[d..d + rw * 4].copy_from_slice(&frame.rgba[s..s + rw * 4]);
    }
    let out: Vec<u8> = if blur {
        let radius = blur_radius(weight) as usize;
        box_blur(&box_blur(&src, rw, rh, radius), rw, rh, radius)
    } else {
        pixelate(&src, rw, rh, mosaic_block(weight) as usize)
    };
    for row in 0..rh {
        let s = (((y0 as usize + row) * frame.width as usize + x0 as usize) * 4) as usize;
        let d = row * rw * 4;
        frame.rgba[s..s + rw * 4].copy_from_slice(&out[d..d + rw * 4]);
    }
}

fn pixelate(src: &[u8], w: usize, h: usize, block: usize) -> Vec<u8> {
    let block = block.max(2);
    let mut out = vec![0u8; w * h * 4];
    for by in (0..h).step_by(block) {
        for bx in (0..w).step_by(block) {
            let ye = (by + block).min(h);
            let xe = (bx + block).min(w);
            let mut sum = [0u32; 4];
            let mut n = 0u32;
            for y in by..ye {
                for x in bx..xe {
                    let i = (y * w + x) * 4;
                    sum[0] += src[i] as u32;
                    sum[1] += src[i + 1] as u32;
                    sum[2] += src[i + 2] as u32;
                    sum[3] += src[i + 3] as u32;
                    n += 1;
                }
            }
            if n == 0 {
                continue;
            }
            let avg = [
                (sum[0] / n) as u8,
                (sum[1] / n) as u8,
                (sum[2] / n) as u8,
                (sum[3] / n) as u8,
            ];
            for y in by..ye {
                for x in bx..xe {
                    let i = (y * w + x) * 4;
                    out[i..i + 4].copy_from_slice(&avg);
                }
            }
        }
    }
    out
}

fn box_blur(src: &[u8], w: usize, h: usize, radius: usize) -> Vec<u8> {
    if radius == 0 || w == 0 || h == 0 {
        return src.to_vec();
    }
    // 可分离：先横后竖，滑动窗口
    let mut tmp = vec![0u8; w * h * 4];
    for y in 0..h {
        let mut sum = [0u32; 4];
        let mut count = 0u32;
        for x in 0..=radius.min(w - 1) {
            let i = (y * w + x) * 4;
            for c in 0..4 {
                sum[c] += src[i + c] as u32;
            }
            count += 1;
        }
        for x in 0..w {
            let i = (y * w + x) * 4;
            for c in 0..4 {
                tmp[i + c] = (sum[c] / count.max(1)) as u8;
            }
            let add = x + radius + 1;
            if add < w {
                let j = (y * w + add) * 4;
                for c in 0..4 {
                    sum[c] += src[j + c] as u32;
                }
                count += 1;
            }
            let sub = x;
            if x >= radius && x + radius < w {
                let j = (y * w + sub) * 4;
                for c in 0..4 {
                    sum[c] -= src[j + c] as u32;
                }
                count -= 1;
            }
        }
    }
    let mut out = vec![0u8; w * h * 4];
    for x in 0..w {
        let mut sum = [0u32; 4];
        let mut count = 0u32;
        for y in 0..=radius.min(h - 1) {
            let i = (y * w + x) * 4;
            for c in 0..4 {
                sum[c] += tmp[i + c] as u32;
            }
            count += 1;
        }
        for y in 0..h {
            let i = (y * w + x) * 4;
            for c in 0..4 {
                out[i + c] = (sum[c] / count.max(1)) as u8;
            }
            let add = y + radius + 1;
            if add < h {
                let j = (add * w + x) * 4;
                for c in 0..4 {
                    sum[c] += tmp[j + c] as u32;
                }
                count += 1;
            }
            if y >= radius && y + radius < h {
                let j = (y * w + x) * 4;
                for c in 0..4 {
                    sum[c] -= tmp[j + c] as u32;
                }
                count -= 1;
            }
        }
    }
    out
}

fn apply_spotlight(frame: &mut Frame, x: f32, y: f32, w: f32, h: f32, alpha: u8) {
    let strength = alpha as f32 / 255.0;
    let rx0 = x;
    let ry0 = y;
    let rx1 = x + w;
    let ry1 = y + h;
    let pad = 2.0f32;
    for py in 0..frame.height as i32 {
        for px in 0..frame.width as i32 {
            let cx = px as f32 + 0.5;
            let cy = py as f32 + 0.5;
            if cx >= rx0 - pad && cx <= rx1 + pad && cy >= ry0 - pad && cy <= ry1 + pad {
                // 区域内/软边
                let dx_out = if cx < rx0 {
                    rx0 - cx
                } else if cx > rx1 {
                    cx - rx1
                } else {
                    0.0
                };
                let dy_out = if cy < ry0 {
                    ry0 - cy
                } else if cy > ry1 {
                    cy - ry1
                } else {
                    0.0
                };
                let dist_out = (dx_out * dx_out + dy_out * dy_out).sqrt();
                let dim = strength * (dist_out * 0.5).clamp(0.0, 1.0);
                if dim > 0.0 {
                    blend_black(frame, px, py, dim);
                }
            } else {
                blend_black(frame, px, py, strength);
            }
        }
    }
}

fn draw_text(frame: &mut Frame, engine: &mut TextEngine, ann: &Annotation) {
    let Shape::Text { x, y } = ann.shape else {
        return;
    };
    let size = text_size(ann.weight);
    match ann.option {
        2 => {
            // 底色：色块 + 对比色文字
            let layout = engine.measure(&ann.text, size);
            let pad = (size * 0.22).max(4.0);
            fill_rect(
                frame,
                x - pad,
                y - pad * 0.5,
                layout.width + pad * 2.0,
                layout.height + pad,
                ann.color,
                0.92,
            );
            let fg = if luminance(ann.color) > 0.62 {
                0x000000
            } else {
                0xffffff
            };
            engine.draw(frame, &ann.text, x, y, size, fg, 1.0);
        }
        1 => {
            // 描边：黑边 + 彩色字
            engine.draw_outlined(frame, &ann.text, x, y, size, ann.color, 0x000000, 1.0);
        }
        _ => {
            // 无底：轻阴影保证白底可见
            engine.draw_outlined(frame, &ann.text, x, y, size, ann.color, 0x000000, 1.0);
        }
    }
}

fn draw_counter(frame: &mut Frame, engine: &mut TextEngine, doc: &Doc, ann: &Annotation) {
    let Shape::Counter { x, y } = ann.shape else {
        return;
    };
    let r = counter_radius(ann.weight);
    ellipse(
        frame,
        x - r,
        y - r,
        r * 2.0,
        r * 2.0,
        true,
        0.0,
        ann.color,
        1.0,
    );
    let n = doc.counter_number(ann.id).unwrap_or(1).to_string();
    let size = r * 1.15;
    let layout = engine.measure(&n, size);
    let fg = if luminance(ann.color) > 0.62 {
        0x000000
    } else {
        0xffffff
    };
    engine.draw(
        frame,
        &n,
        x - layout.width * 0.5,
        y - layout.height * 0.5,
        size,
        fg,
        1.0,
    );
}

fn draw_annotation(frame: &mut Frame, engine: &mut TextEngine, doc: &Doc, ann: &Annotation) {
    let half_w = ann.width * 0.5;
    match &ann.shape {
        Shape::Rect { x, y, w, h } => {
            if ann.option == 1 {
                fill_rect(frame, *x, *y, *w, *h, ann.color, 1.0);
            } else {
                stroke_rect(frame, *x, *y, *w, *h, half_w, ann.color);
            }
        }
        Shape::Ellipse { x, y, w, h } => {
            if ann.option == 1 {
                ellipse(frame, *x, *y, *w, *h, true, 0.0, ann.color, 1.0);
            } else {
                ellipse(frame, *x, *y, *w, *h, false, half_w, ann.color, 1.0);
            }
        }
        Shape::Arrow { x1, y1, x2, y2 } => draw_arrow(frame, ann, *x1, *y1, *x2, *y2),
        Shape::Line { x1, y1, x2, y2 } => {
            stroke_segment(frame, *x1, *y1, *x2, *y2, half_w, ann.color, 1.0)
        }
        Shape::Pen { points } => stroke_polyline(frame, points, half_w, ann.color, 1.0),
        Shape::Highlighter { points } => {
            stroke_polyline(frame, points, (half_w * 3.0).max(6.0), ann.color, 0.35)
        }
        Shape::Text { .. } => draw_text(frame, engine, ann),
        Shape::Counter { .. } => draw_counter(frame, engine, doc, ann),
        Shape::Mosaic { x, y, w, h } => {
            apply_mosaic(frame, *x, *y, *w, *h, ann.option == 1, ann.weight)
        }
        Shape::Spotlight { x, y, w, h } => {
            apply_spotlight(frame, *x, *y, *w, *h, spotlight_alpha(ann.weight))
        }
    }
}

/// 把 `doc` 的标注画到原图 `base` 的副本上，返回渲染结果（尺寸与 `base` 一致）。
pub fn render(doc: &Doc, base: &Frame, engine: &mut TextEngine) -> Frame {
    let mut out = base.clone();
    if out.is_empty() {
        return out;
    }
    // 画布尺寸以原图为准（doc 的历史尺寸若不一致，以 base 为准避免越界）
    for ann in &doc.annotations {
        draw_annotation(&mut out, engine, doc, ann);
    }
    out
}

/// 画单条标注（编辑器拖动预览可以用；目前编辑器走 GPUI 矢量预览，保留给测试/工具）。
pub fn render_single(doc: &Doc, base: &Frame, engine: &mut TextEngine, ann: &Annotation) -> Frame {
    let mut out = base.clone();
    draw_annotation(&mut out, engine, doc, ann);
    out
}

#[cfg(test)]
mod tests {
    use crate::annotate::model::Tool;
    use super::*;
    use crate::annotate::model::Annotation;

    fn white_frame(w: u32, h: u32) -> Frame {
        let mut f = Frame::new(w, h);
        for p in f.rgba.chunks_exact_mut(4) {
            p[0] = 255;
            p[1] = 255;
            p[2] = 255;
            p[3] = 255;
        }
        f
    }

    fn pixel(f: &Frame, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * f.width + x) * 4) as usize;
        [f.rgba[i], f.rgba[i + 1], f.rgba[i + 2], f.rgba[i + 3]]
    }

    #[test]
    fn rect_stroke_and_fill() {
        let base = white_frame(60, 60);
        let mut doc = Doc::new(60, 60);
        doc.push(Annotation::new(
            Tool::Rectangle,
            Shape::Rect {
                x: 10.0,
                y: 10.0,
                w: 40.0,
                h: 30.0,
            },
        ));
        let mut engine = TextEngine::new();
        let out = render(&doc, &base, &mut engine);
        // 边上是红色，内部是白的
        let on_edge = pixel(&out, 10, 25);
        assert!(on_edge[0] > 200 && on_edge[1] < 120, "edge={on_edge:?}");
        let inside = pixel(&out, 30, 25);
        assert_eq!(inside, [255, 255, 255, 255]);

        // 实心
        doc.annotations[0].option = 1;
        let out = render(&doc, &base, &mut engine);
        let inside = pixel(&out, 30, 25);
        assert!(inside[0] > 200 && inside[1] < 120, "inside={inside:?}");
    }

    #[test]
    fn ellipse_and_line_paint() {
        let base = white_frame(80, 80);
        let mut doc = Doc::new(80, 80);
        doc.push(Annotation::new(
            Tool::Ellipse,
            Shape::Ellipse {
                x: 10.0,
                y: 10.0,
                w: 50.0,
                h: 50.0,
            },
        ));
        doc.push(Annotation::new(
            Tool::Line,
            Shape::Line {
                x1: 5.0,
                y1: 70.0,
                x2: 75.0,
                y2: 70.0,
            },
        ));
        doc.annotations[1].color = 0x0000ff;
        let mut engine = TextEngine::new();
        let out = render(&doc, &base, &mut engine);
        let center = pixel(&out, 35, 35);
        assert_eq!(center, [255, 255, 255, 255]);
        let top = pixel(&out, 35, 10);
        assert!(top[0] > 180, "top={top:?}");
        let line = pixel(&out, 40, 70);
        assert!(line[2] > 200 && line[0] < 100, "line={line:?}");
    }

    #[test]
    fn arrow_draws_head() {
        let base = white_frame(80, 80);
        let mut doc = Doc::new(80, 80);
        doc.push(Annotation::new(
            Tool::Arrow,
            Shape::Arrow {
                x1: 10.0,
                y1: 70.0,
                x2: 70.0,
                y2: 10.0,
            },
        ));
        let mut engine = TextEngine::new();
        let out = render(&doc, &base, &mut engine);
        // 箭头头部（离尖端 6px 的中轴上）
        let tip = pixel(&out, 65, 14);
        assert!(tip[0] > 150 && tip[1] < 150, "tip={tip:?}");
    }

    #[test]
    fn mosaic_hides_content() {
        // 左黑右白的竖条图案，像素化后至少块内一致
        let mut base = Frame::new(40, 20);
        for y in 0..20 {
            for x in 0..40 {
                let v = if x % 2 == 0 { 0 } else { 255 } as u8;
                let i = ((y * 40 + x) * 4) as usize;
                base.rgba[i] = v;
                base.rgba[i + 1] = v;
                base.rgba[i + 2] = v;
                base.rgba[i + 3] = 255;
            }
        }
        let mut doc = Doc::new(40, 20);
        doc.push(Annotation::new(
            Tool::Mosaic,
            Shape::Mosaic {
                x: 0.0,
                y: 0.0,
                w: 40.0,
                h: 20.0,
            },
        ));
        doc.annotations[0].weight = 2;
        let mut engine = TextEngine::new();
        let out = render(&doc, &base, &mut engine);
        // 原图相邻像素不同，像素化后同一块内相同
        assert_eq!(pixel(&out, 0, 0), pixel(&out, 1, 0));
        assert_ne!(pixel(&out, 0, 0), [0, 0, 0, 255]);

        // 模糊也不该保留原图的高频条纹
        doc.annotations[0].option = 1;
        let blurred = render(&doc, &base, &mut engine);
        let d = (pixel(&blurred, 0, 0)[0] as i32 - pixel(&blurred, 1, 0)[0] as i32).abs();
        assert!(d < 255, "blur 后相邻像素差应被抹平，d={d}");
    }

    #[test]
    fn spotlight_dims_outside_only() {
        let base = white_frame(60, 60);
        let mut doc = Doc::new(60, 60);
        doc.push(Annotation::new(
            Tool::Spotlight,
            Shape::Spotlight {
                x: 20.0,
                y: 20.0,
                w: 20.0,
                h: 20.0,
            },
        ));
        let mut engine = TextEngine::new();
        let out = render(&doc, &base, &mut engine);
        assert_eq!(pixel(&out, 30, 30), [255, 255, 255, 255]);
        let outside = pixel(&out, 2, 2);
        assert!(outside[0] < 200, "outside={outside:?}");
    }

    #[test]
    fn text_and_counter_paint() {
        let base = white_frame(160, 80);
        let mut doc = Doc::new(160, 80);
        doc.push(Annotation {
            text: "你好A".into(),
            ..Annotation::new(Tool::Text, Shape::Text { x: 10.0, y: 10.0 })
        });
        doc.push(Annotation::new(
            Tool::Counter,
            Shape::Counter { x: 120.0, y: 40.0 },
        ));
        let mut engine = TextEngine::new();
        let out = render(&doc, &base, &mut engine);
        // 文字区域出现非白像素
        let mut painted = 0;
        for y in 8..50 {
            for x in 8..100 {
                let p = pixel(&out, x, y);
                if p[0] < 240 || p[1] < 240 || p[2] < 240 {
                    painted += 1;
                }
            }
        }
        assert!(painted > 30, "painted={painted}");
        // 序号圆内有红色底（数字本身是白色）
        let mut red = 0;
        for y in 20..60 {
            for x in 100..140 {
                let p = pixel(&out, x, y);
                if p[0] > 180 && p[1] < 150 && p[2] < 150 {
                    red += 1;
                }
            }
        }
        assert!(red > 40, "counter red={red}");
    }

    #[test]
    fn highlighter_is_translucent() {
        let base = white_frame(40, 40);
        let mut doc = Doc::new(40, 40);
        let mut ann = Annotation::new(
            Tool::Highlighter,
            Shape::Highlighter {
                points: vec![[5.0, 20.0], [35.0, 20.0]],
            },
        );
        ann.color = 0xffff00;
        doc.push(ann);
        let mut engine = TextEngine::new();
        let out = render(&doc, &base, &mut engine);
        let p = pixel(&out, 20, 20);
        // 半透明黄：红绿接近 255，蓝仍明显高于 0（白底透出来）
        assert!(p[0] > 230 && p[2] > 150, "p={p:?}");
    }
}
