//! 翻译历史与生词本（SQLite，独立库 `translate.db`）。
//!
//! 表 `translations`：`UNIQUE(source, target)` 只留最新一条（收藏状态保留）；
//! 超过上限从最旧的非收藏里删；收藏 = 生词本；导出 CSV / Anki TSV。

use rusqlite::{params, Connection, OptionalExtension};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const SCHEMA_VERSION: i64 = 1;
/// 历史总条数上限。
pub const MAX_ENTRIES: usize = 1000;
/// `source` 入库最多保留的字数。
pub const MAX_SOURCE_CHARS: usize = 10_000;
/// 列表最多返回条数。
pub const LIST_LIMIT: usize = 500;

#[derive(Debug, Clone, PartialEq)]
pub struct TranslationEntry {
    pub id: i64,
    pub source: String,
    pub target: String,
    pub result: String,
    pub service: String,
    pub created_at: f64,
    pub favorite: bool,
}

pub struct TranslateStore {
    conn: Connection,
    path: Option<PathBuf>,
    revision: u64,
    clears: u64,
}

impl TranslateStore {
    pub fn open_default() -> Result<Self, rusqlite::Error> {
        let path = crate::storage::translate_db_file();
        Self::open_path(&path)
    }

    pub fn open_path(path: &Path) -> Result<Self, rusqlite::Error> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let conn = Connection::open(path)?;
        let mut store = Self {
            conn,
            path: Some(path.to_path_buf()),
            revision: 0,
            clears: 0,
        };
        store.init()?;
        Ok(store)
    }

    pub fn open_in_memory() -> Result<Self, rusqlite::Error> {
        let conn = Connection::open_in_memory()?;
        let mut store = Self {
            conn,
            path: None,
            revision: 0,
            clears: 0,
        };
        store.init()?;
        Ok(store)
    }

    fn init(&mut self) -> Result<(), rusqlite::Error> {
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS translations (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                source TEXT NOT NULL,
                target TEXT NOT NULL,
                result TEXT NOT NULL,
                service TEXT NOT NULL DEFAULT '',
                created_at REAL NOT NULL,
                favorite INTEGER NOT NULL DEFAULT 0,
                UNIQUE(source, target)
            );
            CREATE INDEX IF NOT EXISTS idx_translations_created
                ON translations(created_at DESC);",
        )?;
        let version: i64 = self
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version < SCHEMA_VERSION {
            self.conn
                .pragma_update(None, "user_version", SCHEMA_VERSION)?;
        }
        Ok(())
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn clears(&self) -> u64 {
        self.clears
    }

    /// 归一化原文：去首尾空白，最多 `MAX_SOURCE_CHARS` 字。
    pub fn stored_source(source: &str) -> String {
        source.trim().chars().take(MAX_SOURCE_CHARS).collect()
    }

    /// 写入一条翻译（同原文 + 目标语言只留最新，收藏状态保留）。返回这条的 id。
    pub fn add(
        &mut self,
        source: &str,
        target: &str,
        result: &str,
        service: &str,
        now: f64,
    ) -> Result<i64, rusqlite::Error> {
        let source = Self::stored_source(source);
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO translations (source, target, result, service, created_at, favorite)
             VALUES (?1, ?2, ?3, ?4, ?5, 0)
             ON CONFLICT(source, target) DO UPDATE SET
                result = excluded.result,
                service = excluded.service,
                created_at = excluded.created_at",
            params![source, target, result, service, now],
        )?;
        // 超过上限时从最旧的非收藏里删。
        let non_fav: i64 = tx.query_row(
            "SELECT COUNT(*) FROM translations WHERE favorite = 0",
            [],
            |r| r.get(0),
        )?;
        if non_fav > MAX_ENTRIES as i64 {
            let extra = non_fav - MAX_ENTRIES as i64;
            tx.execute(
                "DELETE FROM translations WHERE id IN (
                    SELECT id FROM translations WHERE favorite = 0
                    ORDER BY created_at ASC, id ASC LIMIT ?1
                )",
                params![extra],
            )?;
        }
        let id: i64 = tx.query_row(
            "SELECT id FROM translations WHERE source = ?1 AND target = ?2",
            params![source, target],
            |r| r.get(0),
        )?;
        tx.commit()?;
        self.revision += 1;
        Ok(id)
    }

    pub fn list(
        &self,
        query: &str,
        favorites_only: bool,
    ) -> Result<Vec<TranslationEntry>, rusqlite::Error> {
        let terms: Vec<String> = query.split_whitespace().map(|s| s.to_string()).collect();
        let mut sql = String::from(
            "SELECT id, source, target, result, service, created_at, favorite FROM translations WHERE 1 = 1",
        );
        let mut args: Vec<String> = Vec::new();
        if favorites_only {
            sql.push_str(" AND favorite = 1");
        }
        for (i, term) in terms.iter().enumerate() {
            let idx = i + 1;
            sql.push_str(&format!(
                " AND (source LIKE ?{idx} ESCAPE '\\' OR result LIKE ?{idx} ESCAPE '\\')"
            ));
            args.push(format!("%{}%", escape_like(term)));
        }
        sql.push_str(" ORDER BY created_at DESC, id DESC LIMIT ");
        sql.push_str(&LIST_LIMIT.to_string());
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(args.iter()), row_to_entry)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn get(&self, id: i64) -> Result<Option<TranslationEntry>, rusqlite::Error> {
        self.conn
            .query_row(
                "SELECT id, source, target, result, service, created_at, favorite FROM translations WHERE id = ?1",
                params![id],
                row_to_entry,
            )
            .optional()
    }

    pub fn set_favorite(&mut self, id: i64, favorite: bool) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            "UPDATE translations SET favorite = ?1 WHERE id = ?2",
            params![if favorite { 1 } else { 0 }, id],
        )?;
        self.revision += 1;
        Ok(())
    }

    /// 删掉一条并返回它（供撤销原样插回）。
    pub fn delete(&mut self, id: i64) -> Result<Option<TranslationEntry>, rusqlite::Error> {
        let entry = self.get(id)?;
        if entry.is_some() {
            self.conn
                .execute("DELETE FROM translations WHERE id = ?1", params![id])?;
            self.revision += 1;
        }
        Ok(entry)
    }

    /// 撤销删除：原样插回（含原 id）。
    pub fn restore(&mut self, entry: &TranslationEntry) -> Result<i64, rusqlite::Error> {
        self.conn.execute(
            "INSERT OR REPLACE INTO translations
                (id, source, target, result, service, created_at, favorite)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                entry.id,
                entry.source,
                entry.target,
                entry.result,
                entry.service,
                entry.created_at,
                if entry.favorite { 1 } else { 0 },
            ],
        )?;
        self.revision += 1;
        Ok(entry.id)
    }

    /// 清空所有非收藏。
    pub fn clear_non_favorites(&mut self) -> Result<usize, rusqlite::Error> {
        let n = self
            .conn
            .execute("DELETE FROM translations WHERE favorite = 0", [])?;
        if n > 0 {
            self.revision += 1;
            self.clears += 1;
        }
        Ok(n)
    }
}

fn row_to_entry(row: &rusqlite::Row<'_>) -> Result<TranslationEntry, rusqlite::Error> {
    Ok(TranslationEntry {
        id: row.get(0)?,
        source: row.get(1)?,
        target: row.get(2)?,
        result: row.get(3)?,
        service: row.get(4)?,
        created_at: row.get(5)?,
        favorite: row.get::<_, i64>(6)? != 0,
    })
}

fn escape_like(term: &str) -> String {
    let mut out = String::new();
    for c in term.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// 导出 CSV（列：原文, 译文, 目标语言, 服务, 时间, 收藏）。
pub fn csv(
    entries: &[TranslationEntry],
    ui: crate::config::Language,
    offset_secs: i64,
) -> String {
    let header = [
        crate::i18n::t("translate.csv.source", ui),
        crate::i18n::t("translate.csv.result", ui),
        crate::i18n::t("translate.csv.target", ui),
        crate::i18n::t("translate.csv.service", ui),
        crate::i18n::t("translate.csv.time", ui),
        crate::i18n::t("translate.csv.favorite", ui),
    ];
    let yes = crate::i18n::t("translate.csv.yes", ui);
    let mut lines: Vec<String> = vec![header
        .iter()
        .map(|f| csv_field(f))
        .collect::<Vec<_>>()
        .join(",")];
    for e in entries {
        let target = super::language::Lang::parse_code(&e.target)
            .map(|l| l.title(ui))
            .unwrap_or("");
        let service = super::providers::display_name(&e.service, ui);
        let row = [
            e.source.clone(),
            e.result.clone(),
            target.to_string(),
            service.to_string(),
            format_time(e.created_at, offset_secs),
            if e.favorite { yes.to_string() } else { String::new() },
        ];
        lines.push(
            row.iter()
                .map(|f| csv_field(f))
                .collect::<Vec<_>>()
                .join(","),
        );
    }
    lines.join("\r\n") + "\r\n"
}

fn csv_field(field: &str) -> String {
    let mut field = field.to_string();
    if let Some(first) = field.chars().next() {
        if "=+-@".contains(first) {
            field.insert(0, '\'');
        }
    }
    if field.contains([',', '"', '\n', '\r']) {
        return format!("\"{}\"", field.replace('"', "\"\""));
    }
    field
}

/// 导出 Anki TSV（正面原文、背面译文）。
pub fn tsv(entries: &[TranslationEntry]) -> String {
    let mut lines = vec!["#separator:tab".to_string(), "#html:true".to_string()];
    for e in entries {
        lines.push(format!("{}\t{}", anki_field(&e.source), anki_field(&e.result)));
    }
    lines.join("\n") + "\n"
}

fn anki_field(text: &str) -> String {
    let html = text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\t', " ")
        .replace("\r\n", "<br>")
        .replace(['\r', '\n', '\u{2028}', '\u{2029}'], "<br>");
    if html.starts_with('"') || html.starts_with('#') || html.contains('"') {
        return format!("\"{}\"", html.replace('"', "\"\""));
    }
    html
}

/// 本地时区分钟偏移（读 `date +%z`，失败按 UTC）。
pub fn local_offset_secs() -> i64 {
    let output = std::process::Command::new("date").arg("+%z").output();
    if let Ok(out) = output {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            let s = text.trim();
            if s.len() == 5 {
                let sign = if s.starts_with('-') { -1 } else { 1 };
                if let (Ok(h), Ok(m)) = (s[1..3].parse::<i64>(), s[3..5].parse::<i64>()) {
                    return sign * (h * 3600 + m * 60);
                }
            }
        }
    }
    0
}

/// 把 unix 秒格式化成本地 `YYYY-MM-DD HH:MM:SS`。
pub fn format_time(ts: f64, offset_secs: i64) -> String {
    let secs = ts.floor() as i64 + offset_secs;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Howard Hinnant 的 days-from-civil 逆算法。
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

pub fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_upsert_keeps_favorite_and_dedups() {
        let mut store = TranslateStore::open_in_memory().unwrap();
        let id = store.add("hello", "zh-Hans", "你好", "microsoft", 100.0).unwrap();
        store.set_favorite(id, true).unwrap();
        let id2 = store.add("hello", "zh-Hans", "您好", "bilibili", 200.0).unwrap();
        assert_eq!(id, id2);
        let list = store.list("", false).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].result, "您好");
        assert_eq!(list[0].service, "bilibili");
        assert!(list[0].favorite);
        // 不同目标语言是另一条
        store.add("hello", "en", "hello", "microsoft", 300.0).unwrap();
        assert_eq!(store.list("", false).unwrap().len(), 2);
        // 时间倒序
        assert_eq!(store.list("", false).unwrap()[0].target, "en");
    }

    #[test]
    fn search_escapes_wildcards_and_requires_all_terms() {
        let mut store = TranslateStore::open_in_memory().unwrap();
        store.add("100% done", "zh-Hans", "完成 100%", "microsoft", 1.0).unwrap();
        store.add("a_b", "zh-Hans", "下划线", "microsoft", 2.0).unwrap();
        store.add("hello world", "zh-Hans", "你好世界", "microsoft", 3.0).unwrap();
        assert_eq!(store.list("%", false).unwrap().len(), 1);
        assert_eq!(store.list("_", false).unwrap().len(), 1);
        assert_eq!(store.list("hello 世界", false).unwrap().len(), 1);
        assert_eq!(store.list("hello nope", false).unwrap().len(), 0);
        assert_eq!(store.list("\\", false).unwrap().len(), 0);
    }

    #[test]
    fn delete_restore_and_favorites_filter() {
        let mut store = TranslateStore::open_in_memory().unwrap();
        let a = store.add("a", "zh-Hans", "甲", "microsoft", 1.0).unwrap();
        let b = store.add("b", "zh-Hans", "乙", "microsoft", 2.0).unwrap();
        store.set_favorite(a, true).unwrap();
        assert_eq!(store.list("", true).unwrap().len(), 1);
        let removed = store.delete(b).unwrap().unwrap();
        assert_eq!(store.list("", false).unwrap().len(), 1);
        let restored = store.restore(&removed).unwrap();
        assert_eq!(restored, b);
        assert_eq!(store.list("", false).unwrap().len(), 2);
        assert_eq!(store.clear_non_favorites().unwrap(), 1);
        assert_eq!(store.list("", false).unwrap().len(), 1);
    }

    #[test]
    fn history_cap_removes_oldest_non_favorite() {
        let mut store = TranslateStore::open_in_memory().unwrap();
        let first = store.add("0", "zh-Hans", "零", "microsoft", 0.0).unwrap();
        store.set_favorite(first, true).unwrap();
        for i in 1..=MAX_ENTRIES {
            store
                .add(&i.to_string(), "zh-Hans", "x", "microsoft", i as f64)
                .unwrap();
        }
        // 上限是 1000 条非收藏：现在 1000 条非收藏 + 1 条收藏 = 1001 总条数
        assert_eq!(store.list("", false).unwrap().len(), LIST_LIMIT.min(MAX_ENTRIES + 1));
        assert!(store.get(first).unwrap().is_some());
        assert!(store.get(1).unwrap().is_some());
    }

    #[test]
    fn source_normalization_truncates() {
        let long = "字".repeat(MAX_SOURCE_CHARS + 50);
        let normalized = TranslateStore::stored_source(&format!("  {long}  "));
        assert_eq!(normalized.chars().count(), MAX_SOURCE_CHARS);
    }

    #[test]
    fn csv_and_tsv_escape() {
        let entry = TranslationEntry {
            id: 1,
            source: "=cmd, \"quoted\"".into(),
            target: "zh-Hans".into(),
            result: "第一行\n第二行".into(),
            service: "microsoft".into(),
            created_at: 0.0,
            favorite: true,
        };
        let csv_text = csv(&[entry.clone()], crate::config::Language::ZhHans, 0);
        assert!(csv_text.contains("'=cmd, \"\"quoted\"\""));
        assert!(csv_text.contains("\"第一行\n第二行\""));
        assert!(csv_text.contains("Microsoft"));
        let tsv_text = tsv(&[entry]);
        assert!(tsv_text.starts_with("#separator:tab\n#html:true\n"));
        assert!(tsv_text.contains("\"=cmd, \"\"quoted\"\"\"\t第一行<br>第二行"));
    }

    #[test]
    fn time_formatting() {
        assert_eq!(format_time(0.0, 0), "1970-01-01 00:00:00");
        assert_eq!(format_time(1_700_000_000.0, 0), "2023-11-14 22:13:20");
        assert_eq!(format_time(1_700_000_000.0, 8 * 3600), "2023-11-15 06:13:20");
    }
}
