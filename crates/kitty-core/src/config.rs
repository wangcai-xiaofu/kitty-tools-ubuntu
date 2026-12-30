//! 配置：JSON 读写，带 schemaVersion。
//!
//! 路径：`~/.config/kittytools/config.json`。
//! 键名一经发布不改；新键一律 camelCase。P0 只有少量字段，后续阶段按需追加。

use crate::storage;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::Path;

/// 配置结构版本。结构变化不兼容时递增并写迁移。
pub const SCHEMA_VERSION: u32 = 1;

/// 支持的语言。默认简体中文。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Language {
    ZhHans,
    En,
}

impl Language {
    pub fn as_str(&self) -> &'static str {
        match self {
            Language::ZhHans => "zh-Hans",
            Language::En => "en",
        }
    }
}

/// 外观：跟随系统 / 浅色 / 深色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Appearance {
    System,
    Light,
    Dark,
}

impl Appearance {
    pub fn as_str(&self) -> &'static str {
        match self {
            Appearance::System => "system",
            Appearance::Light => "light",
            Appearance::Dark => "dark",
        }
    }
}

/// 主配置。字段均有默认值，缺字段时用默认值填充。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    pub schema_version: u32,
    pub language: Language,
    pub appearance: Appearance,
    /// 开机自启（与 autostart desktop 文件同步的标记）。
    pub autostart: bool,
    /// 启动器配置。
    pub launcher: LauncherConfig,
    /// 剪贴板与片段配置。
    pub clipboard: ClipboardConfig,
    /// 翻译配置。
    pub translate: TranslateConfig,
    /// 截图配置（P4）。
    pub screenshot: ScreenshotConfig,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            schema_version: SCHEMA_VERSION,
            language: Language::ZhHans,
            appearance: Appearance::System,
            autostart: true,
            launcher: LauncherConfig::default(),
            clipboard: ClipboardConfig::default(),
            translate: TranslateConfig::default(),
            screenshot: ScreenshotConfig::default(),
        }
    }
}

/// 截图配置：保存目录（截图原图的落盘位置）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ScreenshotConfig {
    /// 保存目录；留空 = 默认 `~/Pictures/KittyTools`。可用 `~/` 开头。
    pub save_dir: String,
}

impl Default for ScreenshotConfig {
    fn default() -> Self {
        ScreenshotConfig {
            save_dir: String::new(),
        }
    }
}

/// 翻译配置：第一 / 第二语言、源 / 目标语言、启用的服务、复制即译、浮窗宽度与字号。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TranslateConfig {
    /// 第一语言（默认简体中文）。
    pub first_lang: crate::translate::Lang,
    /// 第二语言（默认英文）。
    pub second_lang: crate::translate::Lang,
    /// 源语言；`null` = 自动检测。
    pub source_lang: Option<crate::translate::Lang>,
    /// 目标语言；`null` = 自动（按第一 / 第二语言切换）。
    pub target_lang: Option<crate::translate::Lang>,
    /// 启用的服务（顺序即卡片顺序）。
    pub enabled_services: Vec<String>,
    /// 复制文本后自动弹出翻译（默认关）。
    pub copy_to_translate: bool,
    /// 浮窗宽度（逻辑像素）：480 / 560 / 640。
    pub panel_width: f64,
    /// 译文正文字号：13 / 15 / 17。
    pub font_size: f64,
    /// 折叠着的服务 id（换行分隔），跨重启记住。
    pub collapsed_services: String,
}

impl Default for TranslateConfig {
    fn default() -> Self {
        TranslateConfig {
            first_lang: crate::translate::Lang::ZhHans,
            second_lang: crate::translate::Lang::En,
            source_lang: None,
            target_lang: None,
            enabled_services: crate::translate::DEFAULT_SERVICES
                .iter()
                .map(|s| s.to_string())
                .collect(),
            copy_to_translate: false,
            panel_width: 560.0,
            font_size: 15.0,
            collapsed_services: String::new(),
        }
    }
}

/// 启动器配置：面板宽度、位置、自定义搜索引擎。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LauncherConfig {
    /// 面板宽度（逻辑像素）。
    pub panel_width: f64,
    /// 面板位置：`top`（上方居中）或 `center`（屏幕中间）。
    pub panel_position: String,
    /// 额外的自定义搜索引擎（内置引擎在代码里）。
    pub web_search_engines: Vec<CustomEngine>,
}

impl Default for LauncherConfig {
    fn default() -> Self {
        LauncherConfig {
            panel_width: 720.0,
            panel_position: "top".to_string(),
            web_search_engines: Vec::new(),
        }
    }
}

/// 剪贴板配置：自动清理天数（0 = 永久保留）、排除的应用。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ClipboardConfig {
    /// 保留天数；收藏与片段不受影响；0 表示永久保留。
    pub retention_days: u32,
    /// 额外排除的来源应用（app_id 精确匹配，忽略大小写）；留空使用内置密码管理器列表。
    pub excluded_apps: Vec<String>,
    /// 选中行原地展开预览（透镜）。
    pub show_preview: bool,
    /// 图片条目在列表里直接画出缩略图。
    pub image_rows: bool,
}

impl Default for ClipboardConfig {
    fn default() -> Self {
        ClipboardConfig {
            retention_days: 30,
            excluded_apps: Vec::new(),
            show_preview: true,
            image_rows: true,
        }
    }
}

/// 自定义搜索引擎。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomEngine {
    pub id: String,
    pub name: String,
    /// 触发关键词（后接空格 + 内容）。
    pub keyword: String,
    /// 网址模板，`{query}` 会替换成 URL 编码后的查询词；不含 `{query}` 是快捷链接。
    pub url_template: String,
}

/// 配置读写错误。
#[derive(Debug)]
pub enum ConfigError {
    Io(io::Error),
    Json(serde_json::Error),
    UnsupportedSchema(u32),
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigError::Io(e) => write!(f, "IO error: {e}"),
            ConfigError::Json(e) => write!(f, "JSON error: {e}"),
            ConfigError::UnsupportedSchema(v) => write!(f, "unsupported schema version {v}"),
        }
    }
}

impl std::error::Error for ConfigError {}

impl From<io::Error> for ConfigError {
    fn from(e: io::Error) -> Self {
        ConfigError::Io(e)
    }
}

impl From<serde_json::Error> for ConfigError {
    fn from(e: serde_json::Error) -> Self {
        ConfigError::Json(e)
    }
}

/// 读取配置；文件不存在或损坏时回退默认值（损坏文件改名保留为 .bak）。
pub fn load() -> Config {
    load_from(storage::config_file())
}

/// 读取指定路径的配置（测试用）。
pub fn load_from(path: impl AsRef<Path>) -> Config {
    let path = path.as_ref();
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(_) => return Config::default(),
    };
    match serde_json::from_str::<Config>(&text) {
        Ok(mut c) => {
            // 结构版本不一致：不迁移，直接回退默认并保留原文件。
            if c.schema_version != SCHEMA_VERSION {
                let _ = fs::rename(path, path.with_extension("json.bak"));
                return Config::default();
            }
            c.schema_version = SCHEMA_VERSION;
            c
        }
        Err(_) => {
            let _ = fs::rename(path, path.with_extension("json.bak"));
            Config::default()
        }
    }
}

/// 原子写配置：先写临时文件再 rename。
pub fn save(config: &Config) -> Result<(), ConfigError> {
    save_to(storage::config_file(), config)
}

/// 写配置到指定路径（测试用）。
pub fn save_to(path: impl AsRef<Path>, config: &Config) -> Result<(), ConfigError> {
    let path = path.as_ref();
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    let mut c = config.clone();
    c.schema_version = SCHEMA_VERSION;
    let text = serde_json::to_string_pretty(&c)?;
    fs::write(&tmp, text)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

/// 导出：序列化为 JSON 字符串（导入的逆操作）。P0 预留，格式即 config 本体。
pub fn export(config: &Config) -> Result<String, ConfigError> {
    let mut c = config.clone();
    c.schema_version = SCHEMA_VERSION;
    Ok(serde_json::to_string_pretty(&c)?)
}

/// 导入：从 JSON 字符串解析（P0 预留；P6 备份恢复用同一格式）。
pub fn import(text: &str) -> Result<Config, ConfigError> {
    let c: Config = serde_json::from_str(text)?;
    if c.schema_version != SCHEMA_VERSION {
        return Err(ConfigError::UnsupportedSchema(c.schema_version));
    }
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_path(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("kitty-config-test-{name}.json"))
    }

    #[test]
    fn defaults() {
        let c = Config::default();
        assert_eq!(c.schema_version, 1);
        assert_eq!(c.language, Language::ZhHans);
        assert_eq!(c.appearance, Appearance::System);
        assert!(c.autostart);
        assert_eq!(c.launcher.panel_width, 720.0);
        assert_eq!(c.launcher.panel_position, "top");
        assert_eq!(c.clipboard.retention_days, 30);
        assert!(c.clipboard.excluded_apps.is_empty());
        assert!(c.clipboard.show_preview);
        assert!(c.clipboard.image_rows);
        assert!(c.translate.collapsed_services.is_empty());
        assert!(c.screenshot.save_dir.is_empty());
    }

    #[test]
    fn launcher_custom_engine_roundtrip() {
        let p = tmp_path("launcher");
        let mut c = Config::default();
        c.launcher.web_search_engines.push(CustomEngine {
            id: "kagi".into(),
            name: "Kagi".into(),
            keyword: "k".into(),
            url_template: "https://kagi.com/search?q={query}".into(),
        });
        c.launcher.panel_position = "center".into();
        save_to(&p, &c).unwrap();
        let back = load_from(&p);
        assert_eq!(back, c);
        std::fs::remove_file(&p).ok();
    }

    #[test]
    fn roundtrip() {
        let p = tmp_path("roundtrip");
        let mut c = Config::default();
        c.language = Language::En;
        c.autostart = false;
        save_to(&p, &c).unwrap();
        let back = load_from(&p);
        assert_eq!(back, c);
        std::fs::remove_file(&p).ok();
    }

    #[test]
    fn missing_file_falls_back_to_default() {
        let p = tmp_path("missing");
        let _ = std::fs::remove_file(&p);
        assert_eq!(load_from(&p), Config::default());
    }

    #[test]
    fn corrupt_file_falls_back_and_keeps_bak() {
        let p = tmp_path("corrupt");
        std::fs::write(&p, "{ not json").unwrap();
        assert_eq!(load_from(&p), Config::default());
        assert!(p.with_extension("json.bak").exists());
        std::fs::remove_file(&p).ok();
        std::fs::remove_file(p.with_extension("json.bak")).ok();
    }

    #[test]
    fn partial_json_fills_defaults() {
        let p = tmp_path("partial");
        std::fs::write(&p, r#"{"language":"en"}"#).unwrap();
        let c = load_from(&p);
        assert_eq!(c.language, Language::En);
        assert_eq!(c.appearance, Appearance::System);
        std::fs::remove_file(&p).ok();
    }

    #[test]
    fn import_export_roundtrip() {
        let c = Config::default();
        let text = export(&c).unwrap();
        assert_eq!(import(&text).unwrap(), c);
    }

    #[test]
    fn import_rejects_unknown_schema() {
        let text = r#"{"schemaVersion":999,"language":"zh-Hans","appearance":"system","autostart":true}"#;
        assert!(import(text).is_err());
    }
}
