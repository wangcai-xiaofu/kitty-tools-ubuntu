//! 文字光栅化：用 `cosmic-text`（已在 Cargo.lock，与 GPUI 渲染器同一份）把文字
//! 画进 [`Frame`]，支持系统字体回退（中文走 Noto/WQY 等系统字体）。

use crate::screenshot::Frame;
use cosmic_text::{Attrs, Buffer, Color, FontSystem, Metrics, Shaping, SwashCache};

/// 文字排版结果（像素）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextLayout {
    pub width: f32,
    pub height: f32,
}

/// 持有字体系统与光栅缓存（构造较慢，一个渲染任务建一次复用）。
pub struct TextEngine {
    font_system: FontSystem,
    swash: SwashCache,
}

impl TextEngine {
    pub fn new() -> Self {
        TextEngine {
            font_system: FontSystem::new(),
            swash: SwashCache::new(),
        }
    }

    fn build(&mut self, text: &str, size: f32) -> Buffer {
        let line_height = (size * 1.25).ceil();
        let metrics = Metrics::new(size, line_height);
        let mut buffer = Buffer::new(&mut self.font_system, metrics);
        buffer.set_size(None, None);
        buffer.set_text(text, &Attrs::new(), Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut self.font_system, false);
        buffer
    }

    /// 量出文字块的宽高（多行按换行拆行）。
    pub fn measure(&mut self, text: &str, size: f32) -> TextLayout {
        if text.is_empty() {
            return TextLayout {
                width: 0.0,
                height: (size * 1.25).ceil(),
            };
        }
        let buffer = self.build(text, size);
        let mut width = 0.0f32;
        let mut height = 0.0f32;
        for run in buffer.layout_runs() {
            width = width.max(run.line_w);
            height = height.max(run.line_top + run.line_height);
        }
        TextLayout { width, height }
    }

    /// 在 `(x, y)`（左上角）画一行/多行文字。`alpha` 乘到整体透明度上。
    pub fn draw(
        &mut self,
        frame: &mut Frame,
        text: &str,
        x: f32,
        y: f32,
        size: f32,
        color: u32,
        alpha: f32,
    ) -> TextLayout {
        if text.is_empty() {
            return self.measure(text, size);
        }
        let mut buffer = self.build(text, size);
        let mut width = 0.0f32;
        let mut height = 0.0f32;
        for run in buffer.layout_runs() {
            width = width.max(run.line_w);
            height = height.max(run.line_top + run.line_height);
        }
        let r = ((color >> 16) & 0xff) as u8;
        let g = ((color >> 8) & 0xff) as u8;
        let b = (color & 0xff) as u8;
        let ox = x.round() as i32;
        let oy = y.round() as i32;
        let mut pixels: Vec<(i32, i32, [u8; 4])> = Vec::new();
        buffer.draw(
            &mut self.font_system,
            &mut self.swash,
            Color::rgba(r, g, b, 255),
            |gx, gy, w, h, c| {
                // 预乘 alpha 的像素；回调按 1×1 给出
                let px = [c.r(), c.g(), c.b(), c.a()];
                for dy in 0..h {
                    for dx in 0..w {
                        pixels.push((gx + dx as i32, gy + dy as i32, px));
                    }
                }
            },
        );
        for (px, py, c) in pixels {
            let a = c[3] as f32 / 255.0 * alpha;
            if a <= 0.0 {
                continue;
            }
            blend_pixel_pm(frame, ox + px, oy + py, c[0], c[1], c[2], a);
        }
        TextLayout { width, height }
    }

    /// 带深色描边的文字（描边样式与默认样式的可读性兜底）。
    pub fn draw_outlined(
        &mut self,
        frame: &mut Frame,
        text: &str,
        x: f32,
        y: f32,
        size: f32,
        color: u32,
        outline: u32,
        alpha: f32,
    ) -> TextLayout {
        for (dx, dy) in [(-1.5, 0.0), (1.5, 0.0), (0.0, -1.5), (0.0, 1.5)] {
            self.draw(frame, text, x + dx, y + dy, size, outline, alpha * 0.9);
        }
        self.draw(frame, text, x, y, size, color, alpha)
    }
}

impl Default for TextEngine {
    fn default() -> Self {
        Self::new()
    }
}

/// 预乘 alpha 的像素按 `alpha` 缩放到目标帧上叠加（dst = src*a + dst*(1-a)）。
fn blend_pixel_pm(frame: &mut Frame, x: i32, y: i32, r: u8, g: u8, b: u8, alpha: f32) {
    if x < 0 || y < 0 || x >= frame.width as i32 || y >= frame.height as i32 {
        return;
    }
    let idx = ((y as u32 * frame.width + x as u32) * 4) as usize;
    let a = alpha.clamp(0.0, 1.0);
    let inv = 1.0 - a;
    let sr = r as f32 * a;
    let sg = g as f32 * a;
    let sb = b as f32 * a;
    frame.rgba[idx] = (sr + frame.rgba[idx] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    frame.rgba[idx + 1] = (sg + frame.rgba[idx + 1] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    frame.rgba[idx + 2] = (sb + frame.rgba[idx + 2] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    let da = frame.rgba[idx + 3] as f32;
    frame.rgba[idx + 3] = (255.0 * a + da * inv).round().clamp(0.0, 255.0) as u8;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_ascii_and_cjk_pixels() {
        let mut engine = TextEngine::new();
        let mut frame = Frame::new(160, 80);
        let layout = engine.draw(&mut frame, "Hi 你好", 4.0, 4.0, 24.0, 0xff0000, 1.0);
        assert!(layout.width > 20.0, "width={}", layout.width);
        assert!(layout.height >= 24.0, "height={}", layout.height);
        let painted = frame
            .rgba
            .chunks_exact(4)
            .filter(|p| p[0] > 100 && p[3] > 0)
            .count();
        assert!(painted > 20, "painted={painted}");
        // 空白区域没被画到
        let top_left = frame.rgba[0];
        assert!(top_left < 50 || frame.rgba[3] < 50);
    }

    #[test]
    fn measure_empty_is_zero_width() {
        let mut engine = TextEngine::new();
        let layout = engine.measure("", 24.0);
        assert_eq!(layout.width, 0.0);
        assert!(layout.height > 0.0);
    }
}
