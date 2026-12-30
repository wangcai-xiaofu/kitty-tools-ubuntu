//! 图片编解码与长截图拼接（RGBA8 内存帧）。
//!
//! PNG 编解码用已在 `Cargo.lock` 里的 `png` crate（gpui → image 的传递依赖），
//! 不引入新的下载。长截图拼接是纯内存算法，方便单测。

use std::io::Cursor;
use std::path::Path;

/// 一张 RGBA8 位图。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    /// `width * height * 4` 字节，行优先 RGBA。
    pub rgba: Vec<u8>,
}

impl Frame {
    pub fn new(width: u32, height: u32) -> Self {
        Frame {
            width,
            height,
            rgba: vec![0u8; width as usize * height as usize * 4],
        }
    }

    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// 裁剪出一块子图；越界部分自动截掉，完全越界时返回空帧。
    pub fn crop(&self, x: u32, y: u32, w: u32, h: u32) -> Frame {
        if self.is_empty() || self.rgba.len() != self.width as usize * self.height as usize * 4 {
            return Frame::new(0, 0);
        }
        let x = x.min(self.width);
        let y = y.min(self.height);
        let w = w.min(self.width - x);
        let h = h.min(self.height - y);
        if w == 0 || h == 0 {
            return Frame::new(0, 0);
        }
        let src_stride = self.width as usize * 4;
        let dst_stride = w as usize * 4;
        let mut rgba = vec![0u8; dst_stride * h as usize];
        for row in 0..h as usize {
            let sy = y as usize + row;
            let start = sy * src_stride + x as usize * 4;
            let dst = row * dst_stride;
            rgba[dst..dst + dst_stride].copy_from_slice(&self.rgba[start..start + dst_stride]);
        }
        Frame {
            width: w,
            height: h,
            rgba,
        }
    }
}

fn map_decode_err(e: png::DecodingError) -> String {
    format!("PNG 解码失败: {e}")
}

fn map_encode_err(e: png::EncodingError) -> String {
    format!("PNG 编码失败: {e}")
}

/// 把 PNG 字节解码成 RGBA8 帧（调色板 / 灰度 / 16 位统一归一到 8 位）。
pub fn decode_png(bytes: &[u8]) -> Result<Frame, String> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(map_decode_err)?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| "图片尺寸过大".to_string())?;
    let mut raw = vec![0u8; size];
    let info = reader.next_frame(&mut raw).map_err(map_decode_err)?;
    let width = info.width;
    let height = info.height;
    let pixels = width as usize * height as usize;
    let mut rgba = vec![0u8; pixels * 4];
    match info.color_type {
        png::ColorType::Rgba => {
            if raw.len() < pixels * 4 {
                return Err("PNG 数据不完整".to_string());
            }
            rgba.copy_from_slice(&raw[..pixels * 4]);
        }
        png::ColorType::Rgb => {
            if raw.len() < pixels * 3 {
                return Err("PNG 数据不完整".to_string());
            }
            for i in 0..pixels {
                rgba[i * 4] = raw[i * 3];
                rgba[i * 4 + 1] = raw[i * 3 + 1];
                rgba[i * 4 + 2] = raw[i * 3 + 2];
                rgba[i * 4 + 3] = 255;
            }
        }
        png::ColorType::Grayscale => {
            if raw.len() < pixels {
                return Err("PNG 数据不完整".to_string());
            }
            for i in 0..pixels {
                let g = raw[i];
                rgba[i * 4] = g;
                rgba[i * 4 + 1] = g;
                rgba[i * 4 + 2] = g;
                rgba[i * 4 + 3] = 255;
            }
        }
        png::ColorType::GrayscaleAlpha => {
            if raw.len() < pixels * 2 {
                return Err("PNG 数据不完整".to_string());
            }
            for i in 0..pixels {
                let g = raw[i * 2];
                rgba[i * 4] = g;
                rgba[i * 4 + 1] = g;
                rgba[i * 4 + 2] = g;
                rgba[i * 4 + 3] = raw[i * 2 + 1];
            }
        }
        png::ColorType::Indexed => {
            return Err("不支持索引色 PNG".to_string());
        }
    }
    Ok(Frame {
        width,
        height,
        rgba,
    })
}

/// 把 RGBA8 帧编码成 PNG 字节。
pub fn encode_png(frame: &Frame) -> Result<Vec<u8>, String> {
    if frame.rgba.len() != frame.width as usize * frame.height as usize * 4 {
        return Err("图片数据长度与尺寸不符".to_string());
    }
    let mut out: Vec<u8> = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, frame.width, frame.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(map_encode_err)?;
        writer
            .write_image_data(&frame.rgba)
            .map_err(map_encode_err)?;
    }
    Ok(out)
}

/// 写 PNG 文件（自动建父目录）。
pub fn write_png_file(path: &Path, frame: &Frame) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建目录失败: {e}"))?;
    }
    let bytes = encode_png(frame)?;
    std::fs::write(path, bytes).map_err(|e| format!("写入图片失败: {e}"))
}

/// 读 PNG 文件并解码。
pub fn read_png_file(path: &Path) -> Result<Frame, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("读取图片失败: {e}"))?;
    decode_png(&bytes)
}

/// 按比例缩放到不超过 `max_w × max_h`（区域平均，缩小用）。
pub fn fit_within(frame: &Frame, max_w: u32, max_h: u32) -> Frame {
    if frame.is_empty() || max_w == 0 || max_h == 0 {
        return Frame::new(0, 0);
    }
    let (tw, th) = if frame.width <= max_w && frame.height <= max_h {
        (frame.width, frame.height)
    } else {
        let sx = frame.width as f64 / max_w as f64;
        let sy = frame.height as f64 / max_h as f64;
        let s = sx.max(sy);
        let w = ((frame.width as f64 / s).round() as u32).clamp(1, max_w);
        let h = ((frame.height as f64 / s).round() as u32).clamp(1, max_h);
        (w, h)
    };
    if tw == frame.width && th == frame.height {
        return frame.clone();
    }
    let mut out = Frame::new(tw, th);
    for ty in 0..th {
        let y0 = (ty as u64 * frame.height as u64 / th as u64) as u32;
        let y1 = (((ty + 1) as u64 * frame.height as u64 / th as u64) as u32).max(y0 + 1);
        for tx in 0..tw {
            let x0 = (tx as u64 * frame.width as u64 / tw as u64) as u32;
            let x1 = (((tx + 1) as u64 * frame.width as u64 / tw as u64) as u32).max(x0 + 1);
            let mut sum = [0u64; 4];
            let mut count = 0u64;
            for y in y0..y1.min(frame.height) {
                for x in x0..x1.min(frame.width) {
                    let idx = ((y * frame.width + x) * 4) as usize;
                    for c in 0..4 {
                        sum[c] += frame.rgba[idx + c] as u64;
                    }
                    count += 1;
                }
            }
            let dst = ((ty * tw + tx) * 4) as usize;
            if count == 0 {
                continue;
            }
            for c in 0..4 {
                out.rgba[dst + c] = (sum[c] / count) as u8;
            }
        }
    }
    out
}

/// 生成缩略图（等比缩到 `max_side` 以内）。
pub fn thumbnail(frame: &Frame, max_side: u32) -> Frame {
    fit_within(frame, max_side, max_side)
}

/// 长截图拼接时至少要求的最小重叠高度（像素）。
pub const MIN_OVERLAP: u32 = 40;
/// 行指纹采样列数。
const FP_SAMPLES: usize = 48;
/// 行指纹每个采样点允许的单通道色差（0-255）。
const FP_CHANNEL_TOLERANCE: u16 = 2;
/// 一行最多允许多少个采样点不一致（容忍光标、动画、抗锯齿差异）。
const FP_MAX_MISMATCH: usize = 6;
/// 匹配候选至少要有多少行一致。
const MATCH_MIN_ROWS: u32 = 8;
/// 长截图总高度上限（像素）。
pub const MAX_TOTAL_HEIGHT: u32 = 30_000;
/// 默认忽略右侧宽度（滚动条动画会干扰比对）。
pub const DEFAULT_IGNORE_RIGHT: u32 = 24;

/// 单帧被 `Stitcher::push` 处理后的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushOutcome {
    /// 第一帧，作为拼接底图。
    Started,
    /// 与底图重叠 `overlap` 像素，底部新增了内容。
    Appended { overlap: u32 },
    /// 与底图完全重复（没滚动）。
    Duplicate,
    /// 找不到重叠区域（滚动太快 / 内容跳变），丢弃。
    NoOverlap,
    /// 与底图尺寸不同（窗口尺寸变了），丢弃。
    Resized,
    /// 还没拼上过任何内容时画面变了：用新帧重设底图（macOS 版 restarts 行为）。
    Restarted,
    /// 已超过总高度上限，丢弃。
    TooLarge,
    /// 已经停止接收（高度上限已到）。
    Full,
}

/// 一行内容的紧凑指纹（采样若干列，记录采样点 RGB 24 位颜色）。
type RowFp = [u32; FP_SAMPLES];

/// 增量长截图拼接器：逐帧喂入 → 底部追加新内容。
///
/// 匹配时用行指纹：允许少量采样点不一致（动画、光标、抗锯齿），
/// 并跳过在相邻帧里位置不变的固定行（吸顶表头、固定页脚等）。
pub struct Stitcher {
    width: u32,
    height: u32,
    data: Vec<u8>,
    /// 与 `data` 每行对应的行指纹。
    row_fps: Vec<RowFp>,
    /// 上一帧的行指纹，用于识别固定行（同一 y 行没有变化）。
    prev_fps: Option<Vec<RowFp>>,
    ignore_right: u32,
    full: bool,
    accepted: u32,
    duplicates: u32,
    dropped: u32,
}

impl Stitcher {
    pub fn new(ignore_right: u32) -> Self {
        Stitcher {
            width: 0,
            height: 0,
            data: Vec::new(),
            row_fps: Vec::new(),
            prev_fps: None,
            ignore_right,
            full: false,
            accepted: 0,
            duplicates: 0,
            dropped: 0,
        }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn accepted(&self) -> u32 {
        self.accepted
    }

    pub fn duplicates(&self) -> u32 {
        self.duplicates
    }

    pub fn dropped(&self) -> u32 {
        self.dropped
    }

    pub fn is_full(&self) -> bool {
        self.full
    }

    /// 参与比对的列数（去掉右侧滚动条区域）。
    fn cmp_cols(&self, width: u32) -> u32 {
        let ignore = self.ignore_right.min(width.saturating_sub(1));
        width - ignore
    }

    fn pack_color(r: u8, g: u8, b: u8) -> u32 {
        (r as u32) << 16 | (g as u32) << 8 | b as u32
    }

    fn row_fp(row: &[u8], cmp_cols: u32) -> RowFp {
        let mut fp = [0u32; FP_SAMPLES];
        if cmp_cols == 0 {
            return fp;
        }
        let last = cmp_cols as usize - 1;
        for i in 0..FP_SAMPLES {
            let x = if FP_SAMPLES > 1 {
                i * last / (FP_SAMPLES - 1)
            } else {
                0
            };
            let idx = x * 4;
            fp[i] = Self::pack_color(row[idx], row[idx + 1], row[idx + 2]);
        }
        fp
    }

    fn row_similar(a: &RowFp, b: &RowFp) -> bool {
        let mut mismatch = 0usize;
        for i in 0..FP_SAMPLES {
            let (x, y) = (a[i], b[i]);
            let dr = ((x >> 16) & 255).abs_diff((y >> 16) & 255) as u16;
            let dg = ((x >> 8) & 255).abs_diff((y >> 8) & 255) as u16;
            let db = (x & 255).abs_diff(y & 255) as u16;
            if dr > FP_CHANNEL_TOLERANCE
                || dg > FP_CHANNEL_TOLERANCE
                || db > FP_CHANNEL_TOLERANCE
            {
                mismatch += 1;
                if mismatch > FP_MAX_MISMATCH {
                    return false;
                }
            }
        }
        true
    }

    fn fps_for(&self, frame: &Frame, cmp_cols: u32) -> Vec<RowFp> {
        let stride = frame.width as usize * 4;
        let mut out = Vec::with_capacity(frame.height as usize);
        for y in 0..frame.height as usize {
            let row = &frame.rgba[y * stride..(y + 1) * stride];
            out.push(Self::row_fp(row, cmp_cols));
        }
        out
    }

    /// 当前帧是否与底图最后 `frame.height` 行几乎逐像素相同（没滚动）。
    /// 用像素差异比例判断，避免光标闪烁、小动画导致误判为新帧。
    fn bottom_duplicate(&self, frame: &Frame, cmp_cols: u32) -> bool {
        if self.height < frame.height {
            return false;
        }
        let stride = frame.width as usize * 4;
        let start = (self.height - frame.height) as usize;
        let cmp = cmp_cols as usize;
        let y_step = if frame.height > 200 { 2 } else { 1 };
        let mut total = 0u64;
        let mut diff = 0u64;
        for k in (0..frame.height as usize).step_by(y_step) {
            let by = start + k;
            let a = &self.data[by * stride..(by + 1) * stride];
            let b = &frame.rgba[k * stride..(k + 1) * stride];
            for x in (0..cmp).step_by(2) {
                let idx = x * 4;
                let changed = (a[idx] as i16 - b[idx] as i16).abs() > 4
                    || (a[idx + 1] as i16 - b[idx + 1] as i16).abs() > 4
                    || (a[idx + 2] as i16 - b[idx + 2] as i16).abs() > 4;
                if changed {
                    diff += 1;
                }
                total += 1;
            }
        }
        total > 0 && diff * 400 <= total
    }

    /// 在底图中寻找当前帧顶部的对齐位置，返回重叠高度。
    /// `usable` 为参与比对的行号（升序）。
    fn find_overlap(&self, fps: &[RowFp], usable: &[u32]) -> Option<u32> {
        let frame_h = fps.len() as u32;
        let lower = MIN_OVERLAP.min(frame_h);
        let upper = self.height.min(frame_h);
        if upper < lower {
            return None;
        }
        let mut best: Option<(u32, u32, u32)> = None; // (matched, usable_total, overlap)
        for overlap in (lower..=upper).rev() {
            let base_start = self.height - overlap;
            let n = usable.partition_point(|&y| y < overlap) as u32;
            if n < MATCH_MIN_ROWS {
                continue;
            }
            // 先验证 4 个分散的锚点行，快速排除大部分错误偏移。
            let idxs = [0u32, (n - 1) / 3, (n - 1) * 2 / 3, n - 1];
            let mut hits = 0u32;
            let mut last_idx = u32::MAX;
            for &idx in &idxs {
                if idx == last_idx {
                    continue;
                }
                last_idx = idx;
                let y = usable[idx as usize];
                let bp = (base_start + y) as usize;
                if Self::row_similar(&fps[y as usize], &self.row_fps[bp]) {
                    hits += 1;
                }
            }
            if hits < 2 {
                continue;
            }
            let required = (n * 4 + 4) / 5; // 至少 80% 的行一致
            let mut matched = 0u32;
            for (i, &y) in usable[..n as usize].iter().enumerate() {
                let bp = (base_start + y) as usize;
                if Self::row_similar(&fps[y as usize], &self.row_fps[bp]) {
                    matched += 1;
                }
                let remaining = n - i as u32 - 1;
                if matched + remaining < required {
                    break;
                }
            }
            if matched < required {
                continue;
            }
            let better = match best {
                None => true,
                Some((bm, bn, bo)) => {
                    let lhs = matched as u64 * bn as u64;
                    let rhs = bm as u64 * n as u64;
                    lhs > rhs
                        || (lhs == rhs
                            && (matched > bm || (matched == bm && overlap > bo)))
                }
            };
            if better {
                best = Some((matched, n, overlap));
            }
        }
        best.map(|(_, _, overlap)| overlap)
    }

    fn append_rows(&mut self, frame: &Frame, from_row: u32, fps: &[RowFp]) {
        let stride = self.width as usize * 4;
        let from = from_row as usize;
        let to = frame.height as usize;
        if from >= to {
            return;
        }
        self.data
            .extend_from_slice(&frame.rgba[from * stride..to * stride]);
        self.row_fps.extend_from_slice(&fps[from..to]);
        self.height += (to - from) as u32;
    }

    /// 喂入一帧。
    pub fn push(&mut self, frame: Frame) -> PushOutcome {
        if self.full {
            return PushOutcome::Full;
        }
        if frame.is_empty() {
            self.dropped += 1;
            return PushOutcome::NoOverlap;
        }
        if frame.rgba.len() != frame.width as usize * frame.height as usize * 4 {
            self.dropped += 1;
            return PushOutcome::NoOverlap;
        }
        if self.height == 0 {
            self.width = frame.width;
            let cmp_cols = self.cmp_cols(frame.width);
            self.data = frame.rgba.clone();
            self.row_fps = self.fps_for(&frame, cmp_cols);
            self.prev_fps = Some(self.row_fps.clone());
            self.height = frame.height;
            self.accepted = 1;
            if self.height >= MAX_TOTAL_HEIGHT {
                self.full = true;
            }
            return PushOutcome::Started;
        }
        if frame.width != self.width {
            self.dropped += 1;
            return PushOutcome::Resized;
        }
        let cmp_cols = self.cmp_cols(self.width);
        let fps = self.fps_for(&frame, cmp_cols);
        if self.bottom_duplicate(&frame, cmp_cols) {
            self.prev_fps = Some(fps);
            self.duplicates += 1;
            return PushOutcome::Duplicate;
        }

        // 相邻帧里同一 y 行几乎不变 → 固定元素（吸顶表头 / 固定页脚），匹配时跳过。
        let frame_h = frame.height as usize;
        let fixed: Vec<bool> = match &self.prev_fps {
            Some(prev) if prev.len() == frame_h => (0..frame_h)
                .map(|y| Self::row_similar(&prev[y], &fps[y]))
                .collect(),
            _ => vec![false; frame_h],
        };
        // 再保守地忽略视口顶部/底部一小段，容忍磨砂半透明表头等会轻微变化的固定元素。
        let top_guard = (frame.height / 8).min(64) as usize;
        let bottom_guard = (frame.height / 16).min(32) as usize;
        let mut usable: Vec<u32> = Vec::with_capacity(frame_h);
        for y in 0..frame_h {
            if !fixed[y] && y >= top_guard && y + bottom_guard < frame_h {
                usable.push(y as u32);
            }
        }
        let mut found = self.find_overlap(&fps, &usable);
        if found.is_none() {
            let all: Vec<u32> = (0..frame_h)
                .filter(|&y| !fixed[y])
                .map(|y| y as u32)
                .collect();
            if all.len() != usable.len() {
                found = self.find_overlap(&fps, &all);
            }
        }

        let Some(overlap) = found else {
            if self.accepted == 1 {
                // 用户还没真正开始滚动时画面变化（刚拿回焦点 / 重画）不算错位：
                // 直接用最新一帧当底图，避免后续帧全都接不上。
                self.data = frame.rgba.clone();
                self.row_fps = fps.clone();
                self.prev_fps = Some(fps);
                self.height = frame.height;
                if self.height >= MAX_TOTAL_HEIGHT {
                    self.full = true;
                }
                return PushOutcome::Restarted;
            }
            self.prev_fps = Some(fps);
            self.dropped += 1;
            return PushOutcome::NoOverlap;
        };
        if overlap == frame.height {
            self.prev_fps = Some(fps);
            self.duplicates += 1;
            return PushOutcome::Duplicate;
        }
        let new_rows = frame.height - overlap;
        if self.height + new_rows > MAX_TOTAL_HEIGHT {
            self.prev_fps = Some(fps);
            self.full = true;
            self.dropped += 1;
            return PushOutcome::TooLarge;
        }
        self.append_rows(&frame, overlap, &fps);
        self.prev_fps = Some(fps);
        self.accepted += 1;
        if self.height >= MAX_TOTAL_HEIGHT {
            self.full = true;
        }
        PushOutcome::Appended { overlap }
    }

    /// 取得拼接结果（空拼接返回 None）。
    pub fn finish(&self) -> Option<Frame> {
        if self.height == 0 {
            return None;
        }
        Some(Frame {
            width: self.width,
            height: self.height,
            rgba: self.data.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_frame(width: u32, rows: &[(u8, u8, u8)]) -> Frame {
        let height = rows.len() as u32;
        let mut frame = Frame::new(width, height);
        for (y, (r, g, b)) in rows.iter().enumerate() {
            for x in 0..width as usize {
                let idx = (y * width as usize + x) * 4;
                frame.rgba[idx] = r.wrapping_add((x % 7) as u8);
                frame.rgba[idx + 1] = *g;
                frame.rgba[idx + 2] = *b;
                frame.rgba[idx + 3] = 255;
            }
        }
        frame
    }

    fn row_colors(count: usize, start: u8) -> Vec<(u8, u8, u8)> {
        (0..count)
            .map(|i| {
                let v = start.wrapping_add(i as u8);
                (v, v.wrapping_mul(3), v.wrapping_add(17))
            })
            .collect()
    }

    #[test]
    fn png_roundtrip() {
        let frame = make_frame(8, &row_colors(6, 10));
        let bytes = encode_png(&frame).unwrap();
        let decoded = decode_png(&bytes).unwrap();
        assert_eq!(decoded, frame);
    }

    #[test]
    fn decode_rejects_garbage() {
        assert!(decode_png(b"not a png").is_err());
    }

    #[test]
    fn thumbnail_fits() {
        let frame = make_frame(200, &row_colors(100, 0));
        let thumb = thumbnail(&frame, 40);
        assert!(thumb.width <= 40 && thumb.height <= 40);
        assert_eq!(thumb.width, 40);
        assert_eq!(thumb.height, 20);
    }

    #[test]
    fn stitch_appends_overlap() {
        // 页面共 100 行，每帧 60 行，每次滚 20 行 → 重叠 40 行。
        let page = row_colors(100, 0);
        let mut stitcher = Stitcher::new(0);
        assert_eq!(
            stitcher.push(make_frame(10, &page[0..60])),
            PushOutcome::Started
        );
        let outcome = stitcher.push(make_frame(10, &page[20..80]));
        assert_eq!(outcome, PushOutcome::Appended { overlap: 40 });
        let outcome = stitcher.push(make_frame(10, &page[40..100]));
        assert_eq!(outcome, PushOutcome::Appended { overlap: 40 });
        // 没滚动：整帧重复
        assert_eq!(
            stitcher.push(make_frame(10, &page[40..100])),
            PushOutcome::Duplicate
        );
        let out = stitcher.finish().unwrap();
        assert_eq!(out.height, 100);
        assert_eq!(out, make_frame(10, &page[0..100]));
        assert_eq!(stitcher.accepted(), 3);
        assert_eq!(stitcher.duplicates(), 1);
    }

    #[test]
    fn stitch_ignores_scrollbar_margin() {
        let page = row_colors(80, 5);
        let mut stitcher = Stitcher::new(4);
        stitcher.push(make_frame(20, &page[0..50]));
        // 第二帧顶部 40 行与底图尾部相同，但最右 4 像素（滚动条）不同。
        let mut next = make_frame(20, &page[10..70]);
        for y in 0..next.height as usize {
            for x in 16..20 {
                let idx = (y * 20 + x) * 4;
                next.rgba[idx] = 200;
            }
        }
        assert_eq!(
            stitcher.push(next),
            PushOutcome::Appended { overlap: 40 }
        );
        assert_eq!(stitcher.finish().unwrap().height, 70);
    }

    #[test]
    fn stitch_restarts_before_first_scroll() {
        let page = row_colors(60, 0);
        let other = row_colors(60, 200);
        let mut stitcher = Stitcher::new(0);
        stitcher.push(make_frame(10, &page[0..50]));
        // 还没拼上过内容：画面变化视为重设底图，而不是丢帧。
        assert_eq!(
            stitcher.push(make_frame(10, &other[0..50])),
            PushOutcome::Restarted
        );
        assert_eq!(stitcher.dropped(), 0);
        assert_eq!(stitcher.height(), 50);
        // 拼接成功后接不上才丢帧。
        stitcher.push(make_frame(10, &other[10..60]));
        assert_eq!(stitcher.height(), 60);
        let jump = row_colors(60, 120);
        assert_eq!(
            stitcher.push(make_frame(10, &jump[0..50])),
            PushOutcome::NoOverlap
        );
        assert_eq!(stitcher.dropped(), 1);
        assert_eq!(stitcher.finish().unwrap().height, 60);
    }

    #[test]
    fn crop_clamps_and_copies() {
        let frame = make_frame(20, &row_colors(10, 0));
        let sub = frame.crop(5, 2, 10, 4);
        assert_eq!((sub.width, sub.height), (10, 4));
        // 左上角逐像素与源图一致。
        for y in 0..4usize {
            for x in 0..10usize {
                let si = ((y + 2) * 20 + (x + 5)) * 4;
                let di = (y * 10 + x) * 4;
                assert_eq!(&sub.rgba[di..di + 4], &frame.rgba[si..si + 4]);
            }
        }
        // 越界自动截断。
        let edge = frame.crop(15, 8, 100, 100);
        assert_eq!((edge.width, edge.height), (5, 2));
        // 完全越界 → 空帧。
        let empty = frame.crop(30, 0, 10, 10);
        assert!(empty.is_empty());
    }

    #[test]
    fn stitch_rejects_resized_frame() {
        let page = row_colors(60, 0);
        let mut stitcher = Stitcher::new(0);
        stitcher.push(make_frame(10, &page[0..50]));
        assert_eq!(
            stitcher.push(make_frame(12, &page[10..60])),
            PushOutcome::Resized
        );
    }

    #[test]
    fn stitch_respects_height_cap() {
        let mut stitcher = Stitcher::new(0);
        let big = MAX_TOTAL_HEIGHT - 10;
        // 构造接近上限的底图（直接写字段，避免真的分配 2 万行大内存）。
        stitcher.width = 2;
        stitcher.height = big;
        stitcher.data = vec![0u8; big as usize * 2 * 4];
        stitcher.row_fps = vec![Stitcher::row_fp(&[0u8; 8], 2); big as usize];
        let frame = Frame::new(2, 50); // 全 0，会与底图尾部重叠 50 行 → 重复
        assert_eq!(stitcher.push(frame), PushOutcome::Duplicate);
        // 构造不同内容的帧：找不到重叠 → NoOverlap（而不是越界）
        let mut frame2 = Frame::new(2, 50);
        frame2.rgba = vec![7u8; 50 * 2 * 4];
        assert_eq!(stitcher.push(frame2), PushOutcome::NoOverlap);
        assert!(stitcher.height() <= MAX_TOTAL_HEIGHT);
    }

    #[test]
    fn stitch_empty_finish_is_none() {
        let stitcher = Stitcher::new(0);
        assert!(stitcher.finish().is_none());
    }
}
