//! P2 剪贴板历史与片段：隐私过滤、SQLite 存储、占位符展开。

pub mod base64;
pub mod filter;
pub mod snippet;
pub mod store;

pub use filter::Source;
pub use store::{Clip, ClipKind, ClipboardStore, RecordResult, Scope, Snippet, SCHEMA_VERSION};
