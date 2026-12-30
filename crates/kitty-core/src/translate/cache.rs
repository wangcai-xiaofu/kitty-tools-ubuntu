//! 翻译短时缓存（同服务同请求 5 分钟，照参考 `TranslateCache`）。

use super::language::Lang;
use std::collections::HashMap;

pub const TTL_SECS: f64 = 300.0;
const MAX_ENTRIES: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Key {
    service: String,
    text: String,
    from: Option<Lang>,
    to: Lang,
}

#[derive(Debug, Clone)]
struct Entry {
    result: String,
    expires_at: f64,
}

#[derive(Debug, Default)]
pub struct TranslateCache {
    entries: HashMap<Key, Entry>,
}

impl TranslateCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(
        &self,
        service: &str,
        text: &str,
        from: Option<Lang>,
        to: Lang,
        now: f64,
    ) -> Option<&str> {
        let key = Key {
            service: service.to_string(),
            text: text.to_string(),
            from,
            to,
        };
        self.entries
            .get(&key)
            .filter(|e| e.expires_at > now)
            .map(|e| e.result.as_str())
    }

    pub fn put(
        &mut self,
        service: &str,
        text: &str,
        from: Option<Lang>,
        to: Lang,
        result: String,
        now: f64,
    ) {
        if self.entries.len() >= MAX_ENTRIES {
            let now_ref = now;
            self.entries.retain(|_, e| e.expires_at > now_ref);
            if self.entries.len() >= MAX_ENTRIES {
                if let Some(oldest) = self
                    .entries
                    .iter()
                    .min_by(|a, b| a.1.expires_at.partial_cmp(&b.1.expires_at).unwrap())
                    .map(|(k, _)| k.clone())
                {
                    self.entries.remove(&oldest);
                }
            }
        }
        self.entries.insert(
            Key {
                service: service.to_string(),
                text: text.to_string(),
                from,
                to,
            },
            Entry {
                result,
                expires_at: now + TTL_SECS,
            },
        );
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_hits_and_expires() {
        let mut c = TranslateCache::new();
        c.put("microsoft", "hi", None, Lang::ZhHans, "嗨".into(), 100.0);
        assert_eq!(c.get("microsoft", "hi", None, Lang::ZhHans, 101.0), Some("嗨"));
        assert!(c.get("microsoft", "hi", None, Lang::ZhHans, 401.0).is_none());
        assert!(c.get("bilibili", "hi", None, Lang::ZhHans, 101.0).is_none());
    }
}
