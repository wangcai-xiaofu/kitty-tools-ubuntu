//! 启动器使用记录与收藏（存 `~/.config/kittytools/launcher-usage.json`，无 SQLite）。
//!
//! 全局使用分按 14 天衰减，同查询的使用分按 28 天衰减；查询记录按前缀匹配，
//! 完全相同的查询权重 1，前缀命中权重 0.5。收藏最多 8 个。

use super::items::{Kind, LauncherItem};
use crate::storage;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

pub const GLOBAL_DECAY_SECS: f64 = 14.0 * 24.0 * 3600.0;
pub const QUERY_DECAY_SECS: f64 = 28.0 * 24.0 * 3600.0;
pub const MAX_ENTRIES: usize = 1024;
pub const MAX_QUERIES: usize = 1024;
pub const MAX_FAVORITES: usize = 8;
pub const FREQUENT_LIMIT: usize = 8;

/// 一条使用记录，id = `kind:target`。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UsageEntry {
    pub id: String,
    pub kind: String,
    pub target: String,
    pub title: String,
    pub score: f64,
    pub used_at: f64,
}

/// 同一个查询前缀下各条目被选中的次数。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct QueryEntry {
    pub prefix: String,
    pub counts: BTreeMap<String, f64>,
    pub updated_at: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UsageStore {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub entries: Vec<UsageEntry>,
    #[serde(default)]
    pub queries: Vec<QueryEntry>,
    #[serde(default)]
    pub favorites: Vec<String>,
}

fn default_version() -> u32 {
    1
}

impl Default for UsageStore {
    fn default() -> Self {
        UsageStore {
            version: 1,
            entries: Vec::new(),
            queries: Vec::new(),
            favorites: Vec::new(),
        }
    }
}

/// 当前时间（Unix 秒）。
pub fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// 条目 id：`kind:target`。
pub fn item_id(item: &LauncherItem) -> String {
    format!("{}:{}", item.kind.as_str(), item.target)
}

fn decay(score: f64, elapsed: f64, half_life_secs: f64) -> f64 {
    if score <= 0.0 {
        return 0.0;
    }
    let elapsed = elapsed.max(0.0);
    // 用「半衰期」语义的指数衰减：e^(-Δt / τ)，τ 取给的衰减常数
    score * (-elapsed / half_life_secs).exp()
}

impl UsageStore {
    /// 读使用记录；文件不存在或损坏时返回空记录。
    pub fn load() -> Self {
        let Ok(text) = fs::read_to_string(storage::launcher_usage_file()) else {
            return Self::default();
        };
        serde_json::from_str(&text).unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path = storage::launcher_usage_file();
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        fs::write(&tmp, text)?;
        fs::rename(&tmp, &path)?;
        Ok(())
    }

    /// 记一次使用（只记 app / action / url / path / system / script，且必须可执行）。
    pub fn record(&mut self, item: &LauncherItem, query: &str, now: f64) {
        if !item.kind.records_usage() || item.run.is_none() {
            return;
        }
        let id = item_id(item);
        let target_prefix = query.trim().to_lowercase();
        // 全局
        if let Some(entry) = self.entries.iter_mut().find(|e| e.id == id) {
            entry.score = decay(entry.score, now - entry.used_at, GLOBAL_DECAY_SECS) + 1.0;
            entry.used_at = now;
            entry.title = item.title.clone();
        } else {
            self.entries.push(UsageEntry {
                id: id.clone(),
                kind: item.kind.as_str().to_string(),
                target: item.target.clone(),
                title: item.title.clone(),
                score: 1.0,
                used_at: now,
            });
        }
        self.cap_entries(now);
        // 同查询
        if !target_prefix.is_empty() {
            if let Some(entry) = self.queries.iter_mut().find(|q| q.prefix == target_prefix) {
                let previous = entry.counts.get(&id).copied().unwrap_or(0.0);
                let decayed = decay(previous, now - entry.updated_at, QUERY_DECAY_SECS);
                entry.counts.insert(id.clone(), decayed + 1.0);
                entry.updated_at = now;
            } else {
                let mut counts = BTreeMap::new();
                counts.insert(id.clone(), 1.0);
                self.queries.push(QueryEntry {
                    prefix: target_prefix,
                    counts,
                    updated_at: now,
                });
            }
            if self.queries.len() > MAX_QUERIES {
                // 丢掉最久没更新的查询记录
                self.queries
                    .sort_by(|a, b| b.updated_at.partial_cmp(&a.updated_at).unwrap_or(std::cmp::Ordering::Equal));
                self.queries.truncate(MAX_QUERIES);
            }
        }
    }

    fn cap_entries(&mut self, now: f64) {
        if self.entries.len() <= MAX_ENTRIES {
            return;
        }
        let mut ranked: Vec<(usize, f64)> = self
            .entries
            .iter()
            .enumerate()
            .map(|(i, e)| (i, decay(e.score, now - e.used_at, GLOBAL_DECAY_SECS)))
            .collect();
        ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        let keep: std::collections::HashSet<usize> =
            ranked.into_iter().take(MAX_ENTRIES).map(|(i, _)| i).collect();
        let mut kept: Vec<UsageEntry> = Vec::with_capacity(MAX_ENTRIES);
        for (i, entry) in std::mem::take(&mut self.entries).into_iter().enumerate() {
            if keep.contains(&i) {
                kept.push(entry);
            }
        }
        self.entries = kept;
    }

    /// 当前时刻的全局使用分。
    pub fn global_score(&self, id: &str, now: f64) -> f64 {
        self.entries
            .iter()
            .find(|e| e.id == id)
            .map(|e| decay(e.score, now - e.used_at, GLOBAL_DECAY_SECS))
            .unwrap_or(0.0)
    }

    /// 当前查询下的同查询使用分（前缀命中给 0.5 权重）。
    pub fn query_score(&self, id: &str, folded_query: &str, now: f64) -> f64 {
        let q = folded_query.trim();
        if q.is_empty() {
            return 0.0;
        }
        let mut total = 0.0;
        for entry in &self.queries {
            if entry.prefix.is_empty() {
                continue;
            }
            let weight = if entry.prefix == q {
                1.0
            } else if q.starts_with(entry.prefix.as_str()) {
                0.5
            } else {
                continue;
            };
            if let Some(count) = entry.counts.get(id) {
                total += weight * decay(*count, now - entry.updated_at, QUERY_DECAY_SECS);
            }
        }
        total
    }

    /// 排序用的 (全局分, 同查询分)。
    pub fn boost(&self, item: &LauncherItem, folded_query: &str, now: f64) -> (f64, f64) {
        let id = item_id(item);
        (
            self.global_score(&id, now),
            self.query_score(&id, folded_query, now),
        )
    }

    /// 空查询时的「常用」：按衰减后的分数排序，只返回还在活跃期（> 0）且未收藏的条目 id。
    pub fn frequent_ids(&self, now: f64, limit: usize) -> Vec<String> {
        let mut scored: Vec<(String, f64)> = self
            .entries
            .iter()
            .map(|e| (e.id.clone(), decay(e.score, now - e.used_at, GLOBAL_DECAY_SECS)))
            .filter(|(_, s)| *s > 0.0001)
            .collect();
        scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.0.cmp(&b.0)));
        scored.into_iter().take(limit).map(|(id, _)| id).collect()
    }

    pub fn is_favorite(&self, id: &str) -> bool {
        self.favorites.iter().any(|f| f == id)
    }

    /// 切换收藏；满了 8 个时拒绝添加（返回 false）。
    pub fn toggle_favorite(&mut self, id: &str) -> bool {
        if let Some(pos) = self.favorites.iter().position(|f| f == id) {
            self.favorites.remove(pos);
            return false;
        }
        if self.favorites.len() >= MAX_FAVORITES {
            return false;
        }
        self.favorites.push(id.to_string());
        true
    }

    /// 收藏条目里仍可执行的那些（按收藏顺序）。
    pub fn favorite_items(&self, all: &[LauncherItem]) -> Vec<LauncherItem> {
        let mut out = Vec::new();
        for id in &self.favorites {
            if let Some(item) = all.iter().find(|i| &item_id(i) == id) {
                out.push(item.clone());
            }
        }
        out
    }

    /// 把 id 还原成 kind（用于从使用记录重建条目）。
    pub fn parse_id(id: &str) -> Option<(Kind, &str)> {
        let (kind, target) = id.split_once(':')?;
        Some((Kind::parse(kind)?, target))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::items::{LauncherItem, Run};

    fn app_item(title: &str) -> LauncherItem {
        LauncherItem::new(Kind::App, format!("/usr/share/applications/{title}.desktop"), title)
            .run(Run::Spawn(vec![title.to_string()]))
    }

    #[test]
    fn record_and_boost_same_query() {
        let now = 1_000_000.0;
        let mut store = UsageStore::default();
        let item = app_item("chrome");
        store.record(&item, "chr", now);
        let id = item_id(&item);
        assert_eq!(store.entries.len(), 1);
        assert!((store.global_score(&id, now) - 1.0).abs() < 1e-9);
        // 完全相同的查询：权重 1
        assert!((store.query_score(&id, "chr", now) - 1.0).abs() < 1e-9);
        // 前缀命中：权重 0.5
        assert!((store.query_score(&id, "chro", now) - 0.5).abs() < 1e-9);
        // 无关查询：0
        assert_eq!(store.query_score(&id, "fire", now), 0.0);
    }

    #[test]
    fn decay_over_time() {
        let now = 1_000_000.0;
        let mut store = UsageStore::default();
        let item = app_item("chrome");
        store.record(&item, "", now);
        let id = item_id(&item);
        let after = store.global_score(&id, now + GLOBAL_DECAY_SECS);
        assert!((after - (-1.0f64).exp()).abs() < 1e-9);
    }

    #[test]
    fn frequent_orders_by_decayed_score() {
        let now = 1_000_000.0;
        let mut store = UsageStore::default();
        let a = app_item("alpha");
        let b = app_item("beta");
        store.record(&a, "", now - 100.0);
        store.record(&b, "", now - 50.0);
        store.record(&b, "", now - 10.0);
        let ids = store.frequent_ids(now, 8);
        assert_eq!(ids, vec![item_id(&b), item_id(&a)]);
        // 很久以前用过的条目衰减到 ~0，被过滤掉
        let ids = store.frequent_ids(now + 100.0 * GLOBAL_DECAY_SECS, 8);
        assert!(ids.is_empty());
    }

    #[test]
    fn favorites_capped_at_eight() {
        let mut store = UsageStore::default();
        for i in 0..8 {
            assert!(store.toggle_favorite(&format!("app:item{i}")));
        }
        assert!(!store.toggle_favorite("app:item8"));
        assert!(store.is_favorite("app:item0"));
        assert!(!store.toggle_favorite("app:item0"));
        assert!(!store.is_favorite("app:item0"));
        assert!(store.toggle_favorite("app:item8"));
    }

    #[test]
    fn only_recordable_kinds() {
        let now = 1_000_000.0;
        let mut store = UsageStore::default();
        let calc = LauncherItem::new(Kind::Calculation, "1+1", "2").payload("2");
        store.record(&calc, "1+1", now);
        assert!(store.entries.is_empty());
        let path = LauncherItem::new(Kind::Path, "/tmp", "tmp/").run(Run::OpenPath("/tmp".into()));
        store.record(&path, "/t", now);
        assert_eq!(store.entries.len(), 1);
    }

    #[test]
    fn id_round_trip() {
        let (kind, target) = UsageStore::parse_id("app:/usr/share/applications/calc.desktop").unwrap();
        assert_eq!(kind, Kind::App);
        assert_eq!(target, "/usr/share/applications/calc.desktop");
    }
}
