//! 截图历史（SQLite，独立库 `screenshots.db`）。
//!
//! 只记录元数据与缩略图文件名；原图留在用户配置的保存目录里。
//! 数据库与缩略图固定放 `~/.config/kittytools/`，换保存目录不会丢历史。

use rusqlite::{params, Connection};
use std::path::{Path, PathBuf};

pub const SCHEMA_VERSION: i64 = 2;
/// 历史最多保留条数（超出从最旧删）。
pub const MAX_ENTRIES: usize = 500;
/// 列表一次最多返回条数。
pub const LIST_LIMIT: usize = 300;
/// 缩略图最长边（像素）。
pub const THUMB_SIDE: u32 = 40;

/// 一条截图历史。
#[derive(Debug, Clone, PartialEq)]
pub struct ScreenshotEntry {
    pub id: i64,
    pub file_name: String,
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
    pub taken_at: f64,
    /// 来源窗口的 app_id（可选）。
    pub source: String,
    /// `screen`（普通截图）或 `long`（长截图）。
    pub kind: String,
    /// 缩略图文件名（相对缩略图目录；空 = 无缩略图）。
    pub thumb: String,
    /// 标注文档 JSON（空 = 没编辑过，用 `annotate::Doc::to_json` 生成）。
    pub annotations: String,
}

/// 写入一条截图历史的参数。
#[derive(Debug, Clone)]
pub struct RecordScreenshot<'a> {
    pub file_name: &'a str,
    pub path: &'a str,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
    pub taken_at: f64,
    pub source: &'a str,
    pub kind: &'a str,
    pub thumb: &'a str,
    pub annotations: &'a str,
}

pub struct ScreenshotStore {
    conn: Connection,
    thumbs_dir: PathBuf,
}

impl ScreenshotStore {
    pub fn open_default() -> Result<Self, String> {
        Self::open_path(
            &crate::storage::screenshots_db_file(),
            &crate::storage::screenshots_thumbs_dir(),
        )
    }

    pub fn open_path(path: &Path, thumbs_dir: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::create_dir_all(thumbs_dir);
        let conn = Connection::open(path).map_err(|e| e.to_string())?;
        let store = ScreenshotStore {
            conn,
            thumbs_dir: thumbs_dir.to_path_buf(),
        };
        store.init()?;
        Ok(store)
    }

    pub fn open_in_memory() -> Result<Self, String> {
        let conn = Connection::open_in_memory().map_err(|e| e.to_string())?;
        let store = ScreenshotStore {
            conn,
            thumbs_dir: std::env::temp_dir().join("kittytools-screenshot-thumbs"),
        };
        store.init()?;
        Ok(store)
    }

    fn init(&self) -> Result<(), String> {
        self.conn
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS screenshots (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    file_name TEXT NOT NULL,
                    path TEXT NOT NULL,
                    width INTEGER NOT NULL DEFAULT 0,
                    height INTEGER NOT NULL DEFAULT 0,
                    bytes INTEGER NOT NULL DEFAULT 0,
                    taken_at REAL NOT NULL,
                    source TEXT NOT NULL DEFAULT '',
                    kind TEXT NOT NULL DEFAULT 'screen',
                    thumb TEXT NOT NULL DEFAULT '',
                    annotations TEXT NOT NULL DEFAULT ''
                );
                CREATE INDEX IF NOT EXISTS idx_screenshots_taken
                    ON screenshots(taken_at DESC);",
            )
            .map_err(|e| e.to_string())?;
        // 旧库（schema v1）没有 annotations 列，补上（已存在则忽略）。
        let has_annotations: bool = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('screenshots') WHERE name = 'annotations'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n > 0)
            .unwrap_or(false);
        if !has_annotations {
            self.conn
                .execute_batch(
                    "ALTER TABLE screenshots ADD COLUMN annotations TEXT NOT NULL DEFAULT '';",
                )
                .map_err(|e| e.to_string())?;
        }
        let version: i64 = self
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if version < SCHEMA_VERSION {
            self.conn
                .pragma_update(None, "user_version", SCHEMA_VERSION)
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn thumbs_dir(&self) -> &Path {
        &self.thumbs_dir
    }

    /// 写入一条记录并裁剪超出上限的旧记录；返回新记录 id。
    pub fn insert(&self, rec: &RecordScreenshot) -> Result<i64, String> {
        self.conn
            .execute(
                "INSERT INTO screenshots
                    (file_name, path, width, height, bytes, taken_at, source, kind, thumb, annotations)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    rec.file_name,
                    rec.path,
                    rec.width,
                    rec.height,
                    rec.bytes as i64,
                    rec.taken_at,
                    rec.source,
                    rec.kind,
                    rec.thumb,
                    rec.annotations,
                ],
            )
            .map_err(|e| e.to_string())?;
        let id = self.conn.last_insert_rowid();
        self.prune()?;
        Ok(id)
    }

    /// 超出 `MAX_ENTRIES` 时删除最旧的记录（只删记录，不删原图文件）。
    fn prune(&self) -> Result<usize, String> {
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM screenshots", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if count as usize <= MAX_ENTRIES {
            return Ok(0);
        }
        let excess = count as usize - MAX_ENTRIES;
        self.conn
            .execute(
                "DELETE FROM screenshots WHERE id IN (
                    SELECT id FROM screenshots ORDER BY taken_at ASC, id ASC LIMIT ?1
                 )",
                params![excess as i64],
            )
            .map_err(|e| e.to_string())?;
        Ok(excess)
    }

    /// 列出截图（按时间倒序），`query` 对文件名做不区分大小写的模糊匹配。
    pub fn list(&self, query: &str, limit: usize) -> Result<Vec<ScreenshotEntry>, String> {
        let limit = if limit == 0 { LIST_LIMIT } else { limit };
        let pattern = format!("%{}%", escape_like(query.trim()));
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, file_name, path, width, height, bytes, taken_at, source, kind, thumb, annotations
                 FROM screenshots
                 WHERE file_name LIKE ?1 ESCAPE '\\'
                 ORDER BY taken_at DESC, id DESC
                 LIMIT ?2",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![pattern, limit as i64], |row| {
                Ok(ScreenshotEntry {
                    id: row.get(0)?,
                    file_name: row.get(1)?,
                    path: row.get(2)?,
                    width: row.get(3)?,
                    height: row.get(4)?,
                    bytes: row.get::<_, i64>(5)? as u64,
                    taken_at: row.get(6)?,
                    source: row.get(7)?,
                    kind: row.get(8)?,
                    thumb: row.get(9)?,
                    annotations: row.get(10)?,
                })
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    /// 更新一条记录的标注文档 JSON（空串 = 清掉标注）。
    pub fn update_annotations(&self, id: i64, annotations: &str) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE screenshots SET annotations = ?1 WHERE id = ?2",
                params![annotations, id],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// 按 id 取一条历史（找不到返回 `None`）。
    pub fn get(&self, id: i64) -> Result<Option<ScreenshotEntry>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, file_name, path, width, height, bytes, taken_at, source, kind, thumb, annotations
                 FROM screenshots WHERE id = ?1",
            )
            .map_err(|e| e.to_string())?;
        let mut rows = stmt
            .query_map(params![id], |row| {
                Ok(ScreenshotEntry {
                    id: row.get(0)?,
                    file_name: row.get(1)?,
                    path: row.get(2)?,
                    width: row.get(3)?,
                    height: row.get(4)?,
                    bytes: row.get::<_, i64>(5)? as u64,
                    taken_at: row.get(6)?,
                    source: row.get(7)?,
                    kind: row.get(8)?,
                    thumb: row.get(9)?,
                    annotations: row.get(10)?,
                })
            })
            .map_err(|e| e.to_string())?;
        match rows.next() {
            Some(row) => Ok(Some(row.map_err(|e| e.to_string())?)),
            None => Ok(None),
        }
    }

    /// 删除一条记录，返回被删的缩略图文件名（供调用方删缩略图文件）。
    pub fn delete(&self, id: i64) -> Result<Option<String>, String> {
        let thumb: Option<String> = self
            .conn
            .query_row(
                "SELECT thumb FROM screenshots WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .ok();
        self.conn
            .execute("DELETE FROM screenshots WHERE id = ?1", params![id])
            .map_err(|e| e.to_string())?;
        Ok(thumb.filter(|t| !t.is_empty()))
    }
}

/// 转义 LIKE 的通配符（`%` `_` `\`）。
pub fn escape_like(query: &str) -> String {
    let mut out = String::with_capacity(query.len());
    for c in query.chars() {
        if c == '\\' || c == '%' || c == '_' {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record<'a>(name: &'a str, thumb: &'a str, taken_at: f64) -> RecordScreenshot<'a> {
        RecordScreenshot {
            file_name: name,
            path: "/home/u/Pictures/KittyTools",
            width: 1920,
            height: 1080,
            bytes: 123_456,
            taken_at,
            source: "",
            kind: if name.starts_with("Long") { "long" } else { "screen" },
            thumb,
            annotations: "",
        }
    }

    #[test]
    fn insert_list_search_delete() {
        let store = ScreenshotStore::open_in_memory().unwrap();
        store
            .insert(&record("Screenshot-20261228-101500.png", "t1.png", 100.0))
            .unwrap();
        store
            .insert(&record("LongScreenshot-20261228-101600.png", "t2.png", 200.0))
            .unwrap();
        store
            .insert(&record("Screenshot-20261228-101700.png", "t3.png", 300.0))
            .unwrap();
        let all = store.list("", 0).unwrap();
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].file_name, "Screenshot-20261228-101700.png");
        assert_eq!(all[0].bytes, 123_456);
        assert_eq!(all[0].kind, "screen");
        let long = store.list("long", 0).unwrap();
        assert_eq!(long.len(), 1);
        assert_eq!(long[0].kind, "long");
        let none = store.list("100%", 0).unwrap();
        assert!(none.is_empty());
        assert_eq!(
            store.delete(all[1].id).unwrap(),
            Some("t2.png".to_string())
        );
        assert_eq!(store.list("", 0).unwrap().len(), 2);
        assert_eq!(store.delete(999_999).unwrap(), None);
    }

    #[test]
    fn prune_keeps_max_entries() {
        let store = ScreenshotStore::open_in_memory().unwrap();
        for i in 0..(MAX_ENTRIES + 5) {
            let name = format!("Shot-{i:04}.png");
            store.insert(&record(&name, "", i as f64)).unwrap();
        }
        let list = store.list("", MAX_ENTRIES + 10).unwrap();
        assert_eq!(list.len(), MAX_ENTRIES);
        assert_eq!(list[0].file_name, format!("Shot-{:04}.png", MAX_ENTRIES + 4));
    }
}
