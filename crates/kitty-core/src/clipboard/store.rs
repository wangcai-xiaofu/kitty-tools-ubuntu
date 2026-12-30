//! 剪贴板历史与片段的 SQLite 存储。
//!
//! 数据库：`~/.config/kittytools/clipboard.db`（`PRAGMA user_version` = 存储结构版本，当前 1）；
//! 图片文件：`~/.config/kittytools/clipboard/images/<hash>.png`。

use super::base64;
use super::filter::{self, Source};
use super::snippet;
use rusqlite::{params, Connection, OptionalExtension};
use std::path::{Path, PathBuf};

pub const SCHEMA_VERSION: i64 = 1;
const MAX_TEXT_BYTES: usize = 5 * 1024 * 1024;
const LIST_LIMIT: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipKind {
    Text,
    Image,
}

impl ClipKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ClipKind::Text => "text",
            ClipKind::Image => "image",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        match s {
            "text" => Some(ClipKind::Text),
            "image" => Some(ClipKind::Image),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Clip {
    pub id: String,
    pub kind: ClipKind,
    pub text: Option<String>,
    pub image_file: Option<String>,
    pub image_width: Option<u32>,
    pub image_height: Option<u32>,
    pub image_bytes: Option<u64>,
    pub image_hash: Option<String>,
    pub source: Option<String>,
    pub source_title: Option<String>,
    pub copied_at: f64,
    pub favorite: bool,
    pub pinned_at: Option<f64>,
    pub note: Option<String>,
}

impl Clip {
    pub fn is_pinned(&self) -> bool {
        self.pinned_at.is_some()
    }
}

#[derive(Debug, Clone)]
pub struct Snippet {
    pub id: String,
    pub name: String,
    pub body: String,
    pub created_at: f64,
    pub updated_at: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    All,
    Favorites,
    Snippets,
}

#[derive(Debug, Clone)]
pub enum RecordResult {
    Added(Clip),
    Promoted(Clip),
    Skipped(&'static str),
}

pub struct ClipboardStore {
    conn: Connection,
    images_dir: PathBuf,
    /// 本进程刚写回系统剪贴板的内容（payload 哈希, 时间），用于避免把面板自己写出的
    /// 片段/历史内容再捕获一遍（尤其是片段里填过占位符的敏感输入）。
    own_write: Option<(String, f64)>,
}

impl ClipboardStore {
    pub fn open(db_path: &Path, images_dir: &Path) -> Result<Self, String> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::create_dir_all(images_dir).map_err(|e| e.to_string())?;
        let conn = Connection::open(db_path).map_err(|e| e.to_string())?;
        Self::init(conn, images_dir)
    }

    /// 打开默认位置的数据库与图片目录（`~/.config/kittytools/clipboard.db`）。
    pub fn open_default() -> Result<Self, String> {
        Self::open(
            &crate::storage::clipboard_db_file(),
            &crate::storage::clipboard_images_dir(),
        )
    }

    pub fn open_in_memory(images_dir: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(images_dir).map_err(|e| e.to_string())?;
        let conn = Connection::open_in_memory().map_err(|e| e.to_string())?;
        Self::init(conn, images_dir)
    }

    fn init(conn: Connection, images_dir: &Path) -> Result<Self, String> {
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             CREATE TABLE IF NOT EXISTS clips (
                id TEXT PRIMARY KEY,
                kind TEXT NOT NULL,
                text TEXT,
                image_file TEXT,
                image_width INTEGER,
                image_height INTEGER,
                image_bytes INTEGER,
                image_hash TEXT,
                source TEXT,
                source_title TEXT,
                copied_at REAL NOT NULL,
                favorite INTEGER NOT NULL DEFAULT 0,
                pinned_at REAL,
                note TEXT
             );
             CREATE INDEX IF NOT EXISTS idx_clips_copied_at ON clips(copied_at DESC);
             CREATE INDEX IF NOT EXISTS idx_clips_favorite ON clips(favorite, pinned_at);
             CREATE INDEX IF NOT EXISTS idx_clips_image_hash ON clips(image_hash);
             CREATE TABLE IF NOT EXISTS snippets (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL DEFAULT '',
                body TEXT NOT NULL,
                created_at REAL NOT NULL,
                updated_at REAL NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_snippets_updated ON snippets(updated_at DESC);",
        )
        .map_err(|e| e.to_string())?;
        let version: i64 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(|e| e.to_string())?;
        if version > SCHEMA_VERSION {
            return Err(format!(
                "剪贴板数据库版本过新：{version}（当前支持 {SCHEMA_VERSION}）"
            ));
        }
        if version == 0 {
            conn.pragma_update(None, "user_version", SCHEMA_VERSION)
                .map_err(|e| e.to_string())?;
        }
        Ok(ClipboardStore {
            conn,
            images_dir: images_dir.to_path_buf(),
            own_write: None,
        })
    }

    pub fn schema_version(&self) -> i64 {
        self.conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap_or(0)
    }

    pub fn images_dir(&self) -> &Path {
        &self.images_dir
    }

    /// 记录一条文本。返回 Added / Promoted（同内容挪到最前）/ Skipped（过滤）。
    pub fn capture_text(
        &mut self,
        text: &str,
        source: &Source,
        now: f64,
        retention_days: u32,
        excluded: &[&str],
    ) -> Result<RecordResult, String> {
        if filter::is_excluded(source, excluded) {
            return Ok(RecordResult::Skipped("excluded-app"));
        }
        if text.trim().is_empty() {
            return Ok(RecordResult::Skipped("empty"));
        }
        if text.len() > MAX_TEXT_BYTES {
            return Ok(RecordResult::Skipped("too-large"));
        }
        if filter::looks_sensitive(text) {
            return Ok(RecordResult::Skipped("sensitive"));
        }
        let existing: Option<String> = self
            .conn
            .query_row(
                "SELECT id FROM clips WHERE kind = 'text' AND text = ?1 ORDER BY copied_at DESC LIMIT 1",
                params![text],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let id = if let Some(id) = existing {
            self.conn
                .execute(
                    "UPDATE clips SET copied_at = ?1, source = ?2, source_title = ?3 WHERE id = ?4",
                    params![now, source.app_id, source.title, id],
                )
                .map_err(|e| e.to_string())?;
            self.enforce_retention(now, retention_days)?;
            let clip = self.clip_by_id(&id)?.ok_or("刚更新的剪贴板条目丢失")?;
            return Ok(RecordResult::Promoted(clip));
        } else {
            snippet::uuid_v4()
        };
        self.conn
            .execute(
                "INSERT INTO clips (id, kind, text, source, source_title, copied_at, favorite)
                 VALUES (?1, 'text', ?2, ?3, ?4, ?5, 0)",
                params![id, text, source.app_id, source.title, now],
            )
            .map_err(|e| e.to_string())?;
        self.enforce_retention(now, retention_days)?;
        let clip = self.clip_by_id(&id)?.ok_or("刚插入的剪贴板条目丢失")?;
        Ok(RecordResult::Added(clip))
    }

    /// 记录一张 PNG 图片（传原始 PNG 字节）。
    pub fn capture_image_png(
        &mut self,
        png: &[u8],
        source: &Source,
        now: f64,
        retention_days: u32,
        excluded: &[&str],
    ) -> Result<RecordResult, String> {
        if filter::is_excluded(source, excluded) {
            return Ok(RecordResult::Skipped("excluded-app"));
        }
        let Some((width, height)) = png_dimensions(png) else {
            return Ok(RecordResult::Skipped("invalid-image"));
        };
        let hash = fnv1a(png);
        let filename = format!("{hash}.png");
        let path = self.images_dir.join(&filename);
        if !path.exists() {
            let tmp = self.images_dir.join(format!("{hash}.png.tmp"));
            std::fs::write(&tmp, png).map_err(|e| e.to_string())?;
            std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
        }
        let existing: Option<String> = self
            .conn
            .query_row(
                "SELECT id FROM clips WHERE kind = 'image' AND image_hash = ?1 ORDER BY copied_at DESC LIMIT 1",
                params![hash],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let id = if let Some(id) = existing {
            self.conn
                .execute(
                    "UPDATE clips SET copied_at = ?1, source = ?2, source_title = ?3 WHERE id = ?4",
                    params![now, source.app_id, source.title, id],
                )
                .map_err(|e| e.to_string())?;
            self.enforce_retention(now, retention_days)?;
            let clip = self.clip_by_id(&id)?.ok_or("刚更新的剪贴板条目丢失")?;
            return Ok(RecordResult::Promoted(clip));
        } else {
            snippet::uuid_v4()
        };
        self.conn
            .execute(
                "INSERT INTO clips (id, kind, image_file, image_width, image_height, image_bytes, image_hash,
                                    source, source_title, copied_at, favorite)
                 VALUES (?1, 'image', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0)",
                params![
                    id,
                    filename,
                    width as i64,
                    height as i64,
                    png.len() as i64,
                    hash,
                    source.app_id,
                    source.title,
                    now
                ],
            )
            .map_err(|e| e.to_string())?;
        self.enforce_retention(now, retention_days)?;
        let clip = self.clip_by_id(&id)?.ok_or("刚插入的剪贴板条目丢失")?;
        Ok(RecordResult::Added(clip))
    }

    /// 标记一次「本进程写回系统剪贴板」，随后的同内容捕获会被忽略。
    pub fn suppress_own_write(&mut self, kind: &str, payload: &str, now: f64) {
        self.own_write = Some((payload_hash(kind, payload), now));
    }

    /// 从 D-Bus 捕获数据（base64 图片或普通文本）。
    pub fn capture_payload(
        &mut self,
        kind: &str,
        payload: &str,
        source: &Source,
        now: f64,
        retention_days: u32,
        excluded: &[&str],
    ) -> Result<RecordResult, String> {
        if let Some((hash, at)) = self.own_write.clone() {
            if now - at >= 0.0 && now - at < 5.0 && hash == payload_hash(kind, payload) {
                self.own_write = None;
                return Ok(RecordResult::Skipped("own-write"));
            }
        }
        match kind {
            "image" => {
                let Some(bytes) = base64::decode(payload) else {
                    return Ok(RecordResult::Skipped("bad-base64"));
                };
                self.capture_image_png(&bytes, source, now, retention_days, excluded)
            }
            _ => self.capture_text(payload, source, now, retention_days, excluded),
        }
    }

    pub fn clip_by_id(&self, id: &str) -> Result<Option<Clip>, String> {
        let mut stmt = self
            .conn
            .prepare(&format!("{CLIP_COLUMNS_SQL} WHERE id = ?1"))
            .map_err(|e| e.to_string())?;
        let clip = stmt
            .query_row(params![id], row_to_clip)
            .optional()
            .map_err(|e| e.to_string())?;
        Ok(clip)
    }

    /// 列表（置顶优先，再按时间倒序），按搜索词过滤。最多返回 500 条。
    pub fn clips(&self, scope: Scope, query: &str) -> Result<Vec<Clip>, String> {
        let where_sql = match scope {
            Scope::Favorites => "WHERE favorite = 1",
            _ => "",
        };
        let sql = format!(
            "{CLIP_COLUMNS_SQL} {where_sql} ORDER BY (pinned_at IS NULL) ASC, pinned_at DESC, copied_at DESC LIMIT {LIST_LIMIT}"
        );
        let mut stmt = self.conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], row_to_clip)
            .map_err(|e| e.to_string())?;
        let tokens: Vec<String> = query
            .split_whitespace()
            .map(|t| t.to_lowercase())
            .collect();
        let mut out = Vec::new();
        for row in rows {
            let clip = row.map_err(|e| e.to_string())?;
            if tokens.is_empty() || tokens.iter().all(|t| clip_matches(&clip, t)) {
                out.push(clip);
            }
        }
        Ok(out)
    }

    pub fn snippets(&self, query: &str) -> Result<Vec<Snippet>, String> {
        let sql = "SELECT id, name, body, created_at, updated_at FROM snippets
                   ORDER BY updated_at DESC, created_at DESC LIMIT ?1";
        let mut stmt = self.conn.prepare(sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![LIST_LIMIT as i64], |row| {
                Ok(Snippet {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    body: row.get(2)?,
                    created_at: row.get(3)?,
                    updated_at: row.get(4)?,
                })
            })
            .map_err(|e| e.to_string())?;
        let tokens: Vec<String> = query
            .split_whitespace()
            .map(|t| t.to_lowercase())
            .collect();
        let mut out = Vec::new();
        for row in rows {
            let s = row.map_err(|e| e.to_string())?;
            let hay = format!("{}\n{}", s.name, s.body).to_lowercase();
            if tokens.is_empty() || tokens.iter().all(|t| hay.contains(t)) {
                out.push(s);
            }
        }
        Ok(out)
    }

    pub fn snippet_by_id(&self, id: &str) -> Result<Option<Snippet>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, name, body, created_at, updated_at FROM snippets WHERE id = ?1")
            .map_err(|e| e.to_string())?;
        let s = stmt
            .query_row(params![id], |row| {
                Ok(Snippet {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    body: row.get(2)?,
                    created_at: row.get(3)?,
                    updated_at: row.get(4)?,
                })
            })
            .optional()
            .map_err(|e| e.to_string())?;
        Ok(s)
    }

    /// 新建或更新片段。
    pub fn save_snippet(
        &mut self,
        id: Option<&str>,
        name: &str,
        body: &str,
        now: f64,
    ) -> Result<Snippet, String> {
        if body.trim().is_empty() {
            return Err("片段内容不能为空".to_string());
        }
        if let Some(id) = id {
            if self.snippet_by_id(id)?.is_some() {
                self.conn
                    .execute(
                        "UPDATE snippets SET name = ?1, body = ?2, updated_at = ?3 WHERE id = ?4",
                        params![name, body, now, id],
                    )
                    .map_err(|e| e.to_string())?;
                return self
                    .snippet_by_id(id)?
                    .ok_or_else(|| "片段更新失败".to_string());
            }
        }
        let id = snippet::uuid_v4();
        self.conn
            .execute(
                "INSERT INTO snippets (id, name, body, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?4)",
                params![id, name, body, now],
            )
            .map_err(|e| e.to_string())?;
        self.snippet_by_id(&id)?
            .ok_or_else(|| "片段插入失败".to_string())
    }

    pub fn delete_snippet(&mut self, id: &str) -> Result<bool, String> {
        let n = self
            .conn
            .execute("DELETE FROM snippets WHERE id = ?1", params![id])
            .map_err(|e| e.to_string())?;
        Ok(n > 0)
    }

    pub fn toggle_favorite(&mut self, id: &str) -> Result<bool, String> {
        let current: Option<i64> = self
            .conn
            .query_row(
                "SELECT favorite FROM clips WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let Some(current) = current else {
            return Err("条目不存在".to_string());
        };
        let next = if current == 0 { 1 } else { 0 };
        if next == 0 {
            self.conn
                .execute(
                    "UPDATE clips SET favorite = 0, pinned_at = NULL WHERE id = ?1",
                    params![id],
                )
                .map_err(|e| e.to_string())?;
        } else {
            self.conn
                .execute(
                    "UPDATE clips SET favorite = 1 WHERE id = ?1",
                    params![id],
                )
                .map_err(|e| e.to_string())?;
        }
        Ok(next == 1)
    }

    /// 置顶（只能在收藏里置顶；置顶会同时设为收藏）。返回是否已置顶。
    pub fn toggle_pinned(&mut self, id: &str, now: f64) -> Result<bool, String> {
        let current: Option<Option<f64>> = self
            .conn
            .query_row(
                "SELECT pinned_at FROM clips WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let Some(current) = current else {
            return Err("条目不存在".to_string());
        };
        if current.is_some() {
            self.conn
                .execute(
                    "UPDATE clips SET pinned_at = NULL WHERE id = ?1",
                    params![id],
                )
                .map_err(|e| e.to_string())?;
            Ok(false)
        } else {
            self.conn
                .execute(
                    "UPDATE clips SET favorite = 1, pinned_at = ?1 WHERE id = ?2",
                    params![now, id],
                )
                .map_err(|e| e.to_string())?;
            Ok(true)
        }
    }

    pub fn delete_clip(&mut self, id: &str) -> Result<bool, String> {
        let image_file: Option<Option<String>> = self
            .conn
            .query_row(
                "SELECT image_file FROM clips WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let n = self
            .conn
            .execute("DELETE FROM clips WHERE id = ?1", params![id])
            .map_err(|e| e.to_string())?;
        if n > 0 {
            if let Some(Some(file)) = image_file {
                let still_used: i64 = self
                    .conn
                    .query_row(
                        "SELECT COUNT(*) FROM clips WHERE image_file = ?1",
                        params![file],
                        |row| row.get(0),
                    )
                    .unwrap_or(0);
                if still_used == 0 {
                    let _ = std::fs::remove_file(self.images_dir.join(file));
                }
            }
        }
        Ok(n > 0)
    }

    /// 按保留天数清理非收藏、非置顶的剪贴板条目（0 = 永久保留）。
    pub fn enforce_retention(&mut self, now: f64, retention_days: u32) -> Result<usize, String> {
        if retention_days == 0 {
            return Ok(0);
        }
        let cutoff = now - retention_days as f64 * 86400.0;
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, image_file FROM clips
                 WHERE favorite = 0 AND pinned_at IS NULL AND copied_at < ?1",
            )
            .map_err(|e| e.to_string())?;
        let rows: Vec<(String, Option<String>)> = stmt
            .query_map(params![cutoff], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(|e| e.to_string())?
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())?;
        for (id, image_file) in &rows {
            self.conn
                .execute("DELETE FROM clips WHERE id = ?1", params![id])
                .map_err(|e| e.to_string())?;
            if let Some(file) = image_file {
                let still_used: i64 = self
                    .conn
                    .query_row(
                        "SELECT COUNT(*) FROM clips WHERE image_file = ?1",
                        params![file],
                        |row| row.get(0),
                    )
                    .unwrap_or(0);
                if still_used == 0 {
                    let _ = std::fs::remove_file(self.images_dir.join(file));
                }
            }
        }
        Ok(rows.len())
    }

    pub fn image_path(&self, clip: &Clip) -> Option<PathBuf> {
        clip.image_file
            .as_ref()
            .map(|f| self.images_dir.join(f))
    }

    pub fn read_image(&self, clip: &Clip) -> Option<Vec<u8>> {
        let path = self.image_path(clip)?;
        std::fs::read(path).ok()
    }
}

const CLIP_COLUMNS_SQL: &str = "SELECT id, kind, text, image_file, image_width, image_height, image_bytes,
    image_hash, source, source_title, copied_at, favorite, pinned_at, note FROM clips";

fn row_to_clip(row: &rusqlite::Row<'_>) -> rusqlite::Result<Clip> {
    let kind: String = row.get(1)?;
    Ok(Clip {
        id: row.get(0)?,
        kind: ClipKind::parse(&kind).unwrap_or(ClipKind::Text),
        text: row.get(2)?,
        image_file: row.get(3)?,
        image_width: row.get::<_, Option<i64>>(4)?.map(|v| v as u32),
        image_height: row.get::<_, Option<i64>>(5)?.map(|v| v as u32),
        image_bytes: row.get::<_, Option<i64>>(6)?.map(|v| v as u64),
        image_hash: row.get(7)?,
        source: row.get(8)?,
        source_title: row.get(9)?,
        copied_at: row.get(10)?,
        favorite: row.get::<_, i64>(11)? != 0,
        pinned_at: row.get(12)?,
        note: row.get(13)?,
    })
}

fn clip_matches(clip: &Clip, token_lower: &str) -> bool {
    if let Some(text) = &clip.text {
        if text.to_lowercase().contains(token_lower) {
            return true;
        }
    }
    if let Some(source) = &clip.source {
        if source.to_lowercase().contains(token_lower) {
            return true;
        }
    }
    if let Some(title) = &clip.source_title {
        if title.to_lowercase().contains(token_lower) {
            return true;
        }
    }
    if let Some(note) = &clip.note {
        if note.to_lowercase().contains(token_lower) {
            return true;
        }
    }
    if clip.kind == ClipKind::Image {
        let w = clip.image_width.unwrap_or(0);
        let h = clip.image_height.unwrap_or(0);
        let kb = clip.image_bytes.unwrap_or(0) / 1024;
        let meta = format!("图片 image {w}x{h} {kb}kb");
        if meta.contains(token_lower) {
            return true;
        }
    }
    false
}

/// 从 PNG 的 IHDR 读宽高；不是合法 PNG 返回 None。
pub fn png_dimensions(png: &[u8]) -> Option<(u32, u32)> {
    const SIG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    if png.len() < 24 || png[..8] != SIG || &png[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes([png[16], png[17], png[18], png[19]]);
    let h = u32::from_be_bytes([png[20], png[21], png[22], png[23]]);
    if w == 0 || h == 0 {
        return None;
    }
    Some((w, h))
}

fn payload_hash(kind: &str, payload: &str) -> String {
    format!("{kind}:{}", fnv1a(payload.as_bytes()))
}

fn fnv1a(data: &[u8]) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in data {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

/// 生成一张最小合法 PNG 的字节（测试用）。
#[cfg(test)]
pub(crate) fn test_png(width: u32, height: u32) -> Vec<u8> {
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(b"IHDR");
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    out.extend_from_slice(&(ihdr.len() as u32 - 4).to_be_bytes());
    out.extend_from_slice(&ihdr);
    out.extend_from_slice(&[0, 0, 0, 0]);
    // IEND
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(b"IEND");
    out.extend_from_slice(&[0, 0, 0, 0]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_store() -> ClipboardStore {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "kitty-clip-test-{}-{}-{}",
            std::process::id(),
            n,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        ClipboardStore::open(&dir.join("clipboard.db"), &dir.join("images")).unwrap()
    }

    fn src() -> Source {
        Source::new("net.imput.helium", "GitLab")
    }

    #[test]
    fn schema_has_version() {
        let store = temp_store();
        assert_eq!(store.schema_version(), SCHEMA_VERSION);
    }

    #[test]
    fn records_text_dedups_and_promotes() {
        let mut store = temp_store();
        let r1 = store.capture_text("hello", &src(), 100.0, 30, &[]).unwrap();
        let id1 = match r1 {
            RecordResult::Added(c) => c.id,
            _ => panic!("expected added"),
        };
        let r2 = store.capture_text("world", &src(), 200.0, 30, &[]).unwrap();
        assert!(matches!(r2, RecordResult::Added(_)));
        // 再次复制 hello：挪到最前，保留原 id
        let r3 = store.capture_text("hello", &src(), 300.0, 30, &[]).unwrap();
        match r3 {
            RecordResult::Promoted(c) => assert_eq!(c.id, id1),
            _ => panic!("expected promoted"),
        }
        let clips = store.clips(Scope::All, "").unwrap();
        assert_eq!(clips.len(), 2);
        assert_eq!(clips[0].text.as_deref(), Some("hello"));
        assert_eq!(clips[1].text.as_deref(), Some("world"));
    }

    #[test]
    fn dedup_keeps_favorite_and_pin() {
        let mut store = temp_store();
        let id = match store.capture_text("keep me", &src(), 100.0, 30, &[]).unwrap() {
            RecordResult::Added(c) => c.id,
            _ => panic!(),
        };
        assert!(store.toggle_favorite(&id).unwrap());
        assert!(store.toggle_pinned(&id, 150.0).unwrap());
        let _ = store.capture_text("other", &src(), 200.0, 30, &[]).unwrap();
        let _ = store.capture_text("keep me", &src(), 300.0, 30, &[]).unwrap();
        let clips = store.clips(Scope::All, "").unwrap();
        assert_eq!(clips[0].id, id);
        assert!(clips[0].favorite);
        assert!(clips[0].is_pinned());
        // 取消收藏同时清掉置顶
        assert!(!store.toggle_favorite(&id).unwrap());
        let clip = store.clip_by_id(&id).unwrap().unwrap();
        assert!(!clip.favorite && clip.pinned_at.is_none());
    }

    #[test]
    fn filters_excluded_app_and_sensitive_text() {
        let mut store = temp_store();
        let app = Source::new("org.keepassxc.KeePassXC", "Passwords");
        let r = store
            .capture_text("普通文本内容", &app, 100.0, 30, filter::default_excluded())
            .unwrap();
        assert!(matches!(r, RecordResult::Skipped("excluded-app")));
        let sensitive = format!("token: ghp_{}", "a1B2".repeat(9));
        let r = store
            .capture_text(&sensitive, &src(), 100.0, 30, filter::default_excluded())
            .unwrap();
        assert!(matches!(r, RecordResult::Skipped("sensitive")));
        assert_eq!(store.clips(Scope::All, "").unwrap().len(), 0);
    }

    #[test]
    fn records_image_and_dedups_by_hash() {
        let mut store = temp_store();
        let png = test_png(32, 20);
        let r1 = store
            .capture_payload("image", &base64::encode(&png), &src(), 100.0, 30, &[])
            .unwrap();
        let id1 = match r1 {
            RecordResult::Added(c) => {
                assert_eq!(c.kind, ClipKind::Image);
                assert_eq!(c.image_width, Some(32));
                assert_eq!(c.image_height, Some(20));
                assert_eq!(c.image_bytes, Some(png.len() as u64));
                c.id
            }
            _ => panic!("expected added image"),
        };
        let path = store.images_dir().join(format!("{}.png", store.clip_by_id(&id1).unwrap().unwrap().image_hash.unwrap()));
        assert!(path.exists());
        let r2 = store
            .capture_payload("image", &base64::encode(&png), &src(), 200.0, 30, &[])
            .unwrap();
        match r2 {
            RecordResult::Promoted(c) => assert_eq!(c.id, id1),
            _ => panic!("expected promoted image"),
        }
        // 搜索图片元信息
        let found = store.clips(Scope::All, "32x20").unwrap();
        assert_eq!(found.len(), 1);
    }

    #[test]
    fn retention_deletes_old_but_keeps_favorites_and_snippets() {
        let mut store = temp_store();
        let old = match store.capture_text("old", &src(), 0.0, 30, &[]).unwrap() {
            RecordResult::Added(c) => c.id,
            _ => panic!(),
        };
        let fav = match store.capture_text("fav", &src(), 0.0, 30, &[]).unwrap() {
            RecordResult::Added(c) => c.id,
            _ => panic!(),
        };
        store.toggle_favorite(&fav).unwrap();
        let png = test_png(8, 8);
        let _ = store
            .capture_image_png(&png, &src(), 0.0, 30, &[])
            .unwrap();
        let image_file = store
            .clips(Scope::All, "")
            .unwrap()
            .into_iter()
            .find(|c| c.kind == ClipKind::Image)
            .unwrap()
            .image_file
            .unwrap();
        let now = 100.0 * 86400.0;
        let removed = store.enforce_retention(now, 30).unwrap();
        assert_eq!(removed, 2); // old + image
        let clips = store.clips(Scope::All, "").unwrap();
        assert_eq!(clips.len(), 1);
        assert_eq!(clips[0].id, fav);
        assert!(!store.images_dir().join(image_file).exists());
        let _ = old;
    }

    #[test]
    fn retention_zero_keeps_everything() {
        let mut store = temp_store();
        let _ = store.capture_text("old", &src(), 0.0, 30, &[]).unwrap();
        assert_eq!(store.enforce_retention(1e12, 0).unwrap(), 0);
        assert_eq!(store.clips(Scope::All, "").unwrap().len(), 1);
    }

    #[test]
    fn searches_clips_by_text_source_and_tokens() {
        let mut store = temp_store();
        store.capture_text("GitLab merge request", &src(), 100.0, 30, &[]).unwrap();
        store.capture_text("jira ticket ABC-123", &src(), 200.0, 30, &[]).unwrap();
        assert_eq!(store.clips(Scope::All, "gitlab merge").unwrap().len(), 1);
        assert_eq!(store.clips(Scope::All, "abc-123").unwrap().len(), 1);
        // 多个词都需命中
        assert_eq!(store.clips(Scope::All, "merge jira").unwrap().len(), 0);
        assert_eq!(store.clips(Scope::All, "helium").unwrap().len(), 2);
    }

    #[test]
    fn snippets_crud_and_search() {
        let mut store = temp_store();
        let s = store
            .save_snippet(None, "问候", "你好 {input:名字}，今天是 {date}", 100.0)
            .unwrap();
        assert_eq!(s.name, "问候");
        let list = store.snippets("问候").unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(store.snippets("date").unwrap().len(), 1);
        assert_eq!(store.snippets("不存在").unwrap().len(), 0);
        let updated = store
            .save_snippet(Some(&s.id), "新问候", "早上好 {name}", 200.0)
            .unwrap();
        assert_eq!(updated.id, s.id);
        assert_eq!(updated.name, "新问候");
        assert!(store.delete_snippet(&s.id).unwrap());
        assert!(store.snippets("").unwrap().is_empty());
        assert!(store.save_snippet(None, "", "  ", 300.0).is_err());
    }

    #[test]
    fn favorite_scope_and_delete_removes_image() {
        let mut store = temp_store();
        let png = test_png(4, 4);
        let id = match store
            .capture_image_png(&png, &src(), 100.0, 30, &[])
            .unwrap()
        {
            RecordResult::Added(c) => c.id,
            _ => panic!(),
        };
        assert!(store.toggle_favorite(&id).unwrap());
        assert_eq!(store.clips(Scope::Favorites, "").unwrap().len(), 1);
        let file = store.clip_by_id(&id).unwrap().unwrap().image_file.unwrap();
        assert!(store.images_dir().join(&file).exists());
        assert!(store.delete_clip(&id).unwrap());
        assert!(!store.images_dir().join(&file).exists());
        assert!(store.clips(Scope::Favorites, "").unwrap().is_empty());
    }

    #[test]
    fn invalid_png_is_skipped() {
        let mut store = temp_store();
        let r = store
            .capture_image_png(b"not a png", &src(), 100.0, 30, &[])
            .unwrap();
        assert!(matches!(r, RecordResult::Skipped("invalid-image")));
    }
}
