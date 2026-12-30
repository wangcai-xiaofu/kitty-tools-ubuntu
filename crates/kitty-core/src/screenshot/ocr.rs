//! OCR：调系统 `tesseract` CLI 识别图片文字与词框（TSV 输出）。
//!
//! 不新增 Rust 依赖；`tesseract` 缺失时返回 [`OcrError::Missing`]，由 UI 提示安装
//! `tesseract-ocr-chi-sim`。TSV 解析、行合并、语言选择都是纯函数，配单测。

use super::image::{write_png_file, Frame};
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// OCR 识别出的一个词（像素坐标，原点左上）。
#[derive(Debug, Clone, PartialEq)]
pub struct OcrBox {
    pub text: String,
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
    pub conf: f32,
    /// 行序号（从 0 开始，按出现顺序）。
    pub line: usize,
}

/// 一行文字（按 TSV 的 page/block/par/line 分组）。
#[derive(Debug, Clone, PartialEq)]
pub struct OcrLine {
    pub index: usize,
    pub words: Vec<OcrBox>,
}

impl OcrLine {
    /// 把词拼成一行：英文词之间加空格，中文之间不加。
    pub fn text(&self) -> String {
        let refs: Vec<&str> = self.words.iter().map(|w| w.text.as_str()).collect();
        join_words(&refs)
    }

    /// 整行的包围盒 `(x, y, w, h)`。
    pub fn bounds(&self) -> (f32, f32, f32, f32) {
        let mut min_x = f32::MAX;
        let mut min_y = f32::MAX;
        let mut max_x = f32::MIN;
        let mut max_y = f32::MIN;
        for w in &self.words {
            min_x = min_x.min(w.left);
            min_y = min_y.min(w.top);
            max_x = max_x.max(w.left + w.width);
            max_y = max_y.max(w.top + w.height);
        }
        if self.words.is_empty() {
            (0.0, 0.0, 0.0, 0.0)
        } else {
            (min_x, min_y, max_x - min_x, max_y - min_y)
        }
    }
}

/// 完整识别结果。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OcrResult {
    pub text: String,
    pub boxes: Vec<OcrBox>,
    pub lines: Vec<OcrLine>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum OcrError {
    /// 系统没装 tesseract。
    Missing(String),
    /// 语言包缺失（已给出可用语言列表）。
    NoLanguage,
    /// 识别过程出错。
    Failed(String),
}

impl fmt::Display for OcrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OcrError::Missing(msg) => write!(f, "{msg}"),
            OcrError::NoLanguage => write!(f, "tesseract 没有可用的语言包（需要 chi_sim / eng）"),
            OcrError::Failed(msg) => write!(f, "{msg}"),
        }
    }
}

/// 相邻词的拼接规则：只有两侧都是 ASCII 字母/数字时才加空格。
pub fn join_words(words: &[&str]) -> String {
    let mut out = String::new();
    for word in words {
        let w = word.trim();
        if w.is_empty() {
            continue;
        }
        if !out.is_empty() {
            let prev = out.chars().last().unwrap_or(' ');
            let next = w.chars().next().unwrap_or(' ');
            let ascii_word = |c: char| c.is_ascii_alphanumeric() || c == '%' || c == '\'';
            if ascii_word(prev) && ascii_word(next) {
                out.push(' ');
            }
        }
        out.push_str(w);
    }
    out
}

/// 把 tesseract 的 TSV 输出解析成词框（含行分组）。
///
/// 列：`level page block par line word left top width height conf text`。
pub fn parse_tsv(tsv: &str) -> Vec<OcrBox> {
    let mut boxes: Vec<OcrBox> = Vec::new();
    let mut line_keys: Vec<(u32, u32, u32, u32)> = Vec::new();
    for (row, raw) in tsv.lines().enumerate() {
        let line = raw.trim_end_matches('\r');
        if row == 0 && line.starts_with("level\t") {
            continue;
        }
        let mut cols: Vec<&str> = line.splitn(12, '\t').collect();
        if cols.len() < 12 {
            continue;
        }
        let level: u32 = match cols[0].parse() {
            Ok(v) => v,
            Err(_) => continue,
        };
        if level != 5 {
            continue;
        }
        let text = cols.pop().unwrap_or("").trim().to_string();
        if text.is_empty() {
            continue;
        }
        let page: u32 = cols[1].parse().unwrap_or(1);
        let block: u32 = cols[2].parse().unwrap_or(1);
        let par: u32 = cols[3].parse().unwrap_or(1);
        let line_no: u32 = cols[4].parse().unwrap_or(1);
        let left: f32 = cols[6].parse().unwrap_or(0.0);
        let top: f32 = cols[7].parse().unwrap_or(0.0);
        let width: f32 = cols[8].parse().unwrap_or(0.0);
        let height: f32 = cols[9].parse().unwrap_or(0.0);
        let conf: f32 = cols[10].parse().unwrap_or(0.0);
        if width <= 0.0 || height <= 0.0 {
            continue;
        }
        let key = (page, block, par, line_no);
        let line_idx = match line_keys.iter().position(|k| *k == key) {
            Some(i) => i,
            None => {
                line_keys.push(key);
                line_keys.len() - 1
            }
        };
        boxes.push(OcrBox {
            text,
            left,
            top,
            width,
            height,
            conf,
            line: line_idx,
        });
    }
    boxes
}

/// 按 `line` 分组，并生成整段文本。
pub fn build_result(boxes: Vec<OcrBox>) -> OcrResult {
    let mut lines: Vec<OcrLine> = Vec::new();
    for b in &boxes {
        while lines.len() <= b.line {
            let idx = lines.len();
            lines.push(OcrLine {
                index: idx,
                words: Vec::new(),
            });
        }
        lines[b.line].words.push(b.clone());
    }
    // 行内按 x 排序
    for line in lines.iter_mut() {
        line.words.sort_by(|a, b| a.left.partial_cmp(&b.left).unwrap_or(std::cmp::Ordering::Equal));
    }
    let text = lines
        .iter()
        .map(|l| l.text())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    OcrResult { text, boxes, lines }
}

/// 拼 tesseract 命令参数（`path` 为输入文件，输出 TSV 到 stdout）。
pub fn tesseract_args(path: &Path, langs: &str) -> Vec<String> {
    vec![
        path.to_string_lossy().to_string(),
        "stdout".to_string(),
        "-l".to_string(),
        langs.to_string(),
        "--psm".to_string(),
        "3".to_string(),
        "tsv".to_string(),
    ]
}

/// 从 `--list-langs` 输出里选语言串：中英都有用 `chi_sim+eng`。
pub fn pick_language(available: &[String]) -> Option<String> {
    let has = |name: &str| available.iter().any(|l| l == name);
    let mut picked: Vec<&str> = Vec::new();
    if has("chi_sim") {
        picked.push("chi_sim");
    }
    if has("eng") {
        picked.push("eng");
    }
    if picked.is_empty() {
        if let Some(first) = available.iter().find(|l| l.as_str() != "osd") {
            return Some(first.clone());
        }
        return None;
    }
    Some(picked.join("+"))
}

/// 解析 `tesseract --list-langs` 输出。
pub fn parse_langs(stdout: &str) -> Vec<String> {
    stdout
        .lines()
        .map(|l| l.trim())
        .filter(|l| {
            !l.is_empty()
                && !l.starts_with("List of available languages")
                && !l.contains(' ')
        })
        .map(|l| l.to_string())
        .collect()
}

fn run_tesseract(args: &[String]) -> Result<String, OcrError> {
    let output = Command::new("tesseract").args(args).output();
    match output {
        Ok(out) => {
            if out.status.success() {
                Ok(String::from_utf8_lossy(&out.stdout).to_string())
            } else {
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                Err(OcrError::Failed(if stderr.is_empty() {
                    format!("tesseract 退出码 {:?}", out.status.code())
                } else {
                    stderr
                }))
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Err(OcrError::Missing("未安装 tesseract".to_string()))
        }
        Err(e) => Err(OcrError::Failed(format!("无法运行 tesseract: {e}"))),
    }
}

/// 可用的 tesseract 语言包（没装 tesseract 时返回空）。
pub fn available_languages() -> Vec<String> {
    match Command::new("tesseract").arg("--list-langs").output() {
        Ok(out) if out.status.success() => parse_langs(&String::from_utf8_lossy(&out.stdout)),
        _ => Vec::new(),
    }
}

/// 识别一个图片文件，返回文本 + 词框。
pub fn recognize_file(path: &Path) -> Result<OcrResult, OcrError> {
    // 先探一次是否装了 tesseract：`--version` 比直接跑识别更容易区分 Missing
    match Command::new("tesseract").arg("--version").output() {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(OcrError::Missing("未安装 tesseract".to_string()));
        }
        Err(e) => return Err(OcrError::Failed(format!("无法运行 tesseract: {e}"))),
    }
    let langs = available_languages();
    let picked = pick_language(&langs).ok_or(OcrError::NoLanguage)?;
    let args = tesseract_args(path, &picked);
    let tsv = run_tesseract(&args)?;
    let boxes = parse_tsv(&tsv);
    Ok(build_result(boxes))
}

/// 识别内存里的 [`Frame`]：写临时 PNG（用完删除）后交给 tesseract。
pub fn recognize_frame(frame: &Frame) -> Result<OcrResult, OcrError> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut path: PathBuf = std::env::temp_dir();
    path.push(format!("kittytools-ocr-{}-{stamp}.png", std::process::id()));
    write_png_file(&path, frame).map_err(OcrError::Failed)?;
    let result = recognize_file(&path);
    let _ = std::fs::remove_file(&path);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n\
5\t1\t1\t1\t1\t1\t10\t20\t40\t18\t96.5\tHello\n\
5\t1\t1\t1\t1\t2\t60\t20\t30\t18\t95.0\tworld\n\
5\t1\t1\t1\t2\t1\t10\t50\t30\t18\t93.0\t你\n\
5\t1\t1\t1\t2\t2\t42\t50\t30\t18\t93.0\t好\n\
4\t1\t1\t1\t2\t0\t10\t50\t62\t18\t-1\t\n";

    #[test]
    fn parses_words_and_groups_lines() {
        let boxes = parse_tsv(SAMPLE);
        assert_eq!(boxes.len(), 4);
        let res = build_result(boxes);
        assert_eq!(res.lines.len(), 2);
        assert_eq!(res.lines[0].text(), "Hello world");
        assert_eq!(res.lines[1].text(), "你好");
        assert_eq!(res.text, "Hello world\n你好");
        assert_eq!(res.lines[0].bounds(), (10.0, 20.0, 80.0, 18.0));
    }

    #[test]
    fn ignores_headerless_junk_and_zero_size() {
        let tsv = "5\t1\t1\t1\t1\t1\t5\t5\t0\t10\t90\tX\nnot a tsv line\n";
        assert!(parse_tsv(tsv).is_empty());
    }

    #[test]
    fn join_words_rules() {
        assert_eq!(join_words(&["hello", "world"]), "hello world");
        assert_eq!(join_words(&["你好", "世界"]), "你好世界");
        assert_eq!(join_words(&["2026", "年", "12", "月"]), "2026年12月");
        assert_eq!(join_words(&["a", "", "b"]), "a b");
    }

    #[test]
    fn language_picking_prefers_chinese_and_english() {
        let both = vec!["chi_sim".to_string(), "eng".to_string(), "osd".to_string()];
        assert_eq!(pick_language(&both).as_deref(), Some("chi_sim+eng"));
        let eng_only = vec!["osd".to_string(), "eng".to_string()];
        assert_eq!(pick_language(&eng_only).as_deref(), Some("eng"));
        assert_eq!(pick_language(&[]), None);
        let parsed = parse_langs("List of available languages in \"/usr/share/tesseract-ocr/5/tessdata/\" (3):\nchi_sim\neng\nosd\n");
        assert_eq!(parsed, vec!["chi_sim", "eng", "osd"]);
    }

    #[test]
    fn args_build_expected_command() {
        let args = tesseract_args(Path::new("/tmp/a b.png"), "chi_sim+eng");
        assert_eq!(
            args,
            vec![
                "/tmp/a b.png",
                "stdout",
                "-l",
                "chi_sim+eng",
                "--psm",
                "3",
                "tsv"
            ]
        );
    }

    #[test]
    fn recognizes_rendered_text_end_to_end() {
        // 只在系统装了 tesseract + eng 时跑端到端（本机有）
        let langs = available_languages();
        if pick_language(&langs).is_none() {
            eprintln!("跳过 OCR 端到端测试（没有 tesseract 语言包）");
            return;
        }
        // 先用标注文字引擎在白底上画一行字
        let mut frame = Frame::new(320, 80);
        for p in frame.rgba.chunks_exact_mut(4) {
            p[0] = 255;
            p[1] = 255;
            p[2] = 255;
            p[3] = 255;
        }
        let mut engine = crate::annotate::TextEngine::new();
        engine.draw(&mut frame, "Hello OCR 2026", 10.0, 16.0, 36.0, 0x000000, 1.0);
        match recognize_frame(&frame) {
            Ok(res) => {
                let lower = res.text.to_lowercase();
                assert!(
                    lower.contains("hello") || lower.contains("ocr"),
                    "text={:?}",
                    res.text
                );
                assert!(!res.boxes.is_empty());
            }
            Err(OcrError::Missing(_)) => {
                eprintln!("跳过 OCR 端到端测试（没有 tesseract）");
            }
            Err(e) => panic!("OCR 失败: {e}"),
        }
    }
}
