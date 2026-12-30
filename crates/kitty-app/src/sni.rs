//! 托盘：最小 StatusNotifierItem（`org.kde.StatusNotifierItem`）+ 最小 dbusmenu。
//!
//! GNOME 50 默认不显示 SNI 托盘，需要用户启用 AppIndicator 扩展；
//! 没有 watcher 时注册失败只打印提示，不影响常驻进程。
//!
//! 图标：`IconName = "kittytools"`（hicolor 主题）+ 代码生成的 32x32 品牌色 `IconPixmap` 兜底。

use crate::dbus_server::DaemonEvent;
use kitty_core::config::Language;
use kitty_core::dbus;
use kitty_core::i18n;
use std::collections::HashMap;
use std::sync::mpsc::Sender;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

/// 图标尺寸（px）。
pub const ICON_SIZE: i32 = 32;

/// 菜单项 id。
pub const MENU_ROOT: i32 = 0;
pub const MENU_OPEN: i32 = 1;
pub const MENU_SETTINGS: i32 = 2;
pub const MENU_ABOUT: i32 = 3;
pub const MENU_VERSION: i32 = 4;
pub const MENU_QUIT: i32 = 5;
pub const MENU_SEPARATOR: i32 = 6;

/// 品牌粉（#FF4D8D）生成 32x32 ARGB32（网络字节序：A R G B）位图。
///
/// 中心画一个白色圆点，作为主题图标缺失时的兜底。
pub fn icon_pixmap_argb(size: i32) -> Vec<u8> {
    let mut data = Vec::with_capacity((size * size * 4) as usize);
    let r = size / 4;
    for y in 0..size {
        for x in 0..size {
            let dx = x - size / 2;
            let dy = y - size / 2;
            if dx * dx + dy * dy <= r * r {
                data.extend_from_slice(&[0xff, 0xff, 0xff, 0xff]);
            } else {
                data.extend_from_slice(&[0xff, 0xff, 0x4d, 0x8d]);
            }
        }
    }
    data
}

/// dbusmenu 的 GetLayout 布局项：`(id, properties, children)`。
pub type LayoutItem = (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>);

/// 菜单项描述（测试与 GetLayout 共用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuEntry {
    pub id: i32,
    pub label: String,
    pub enabled: bool,
}

/// 构建菜单项列表：打开主窗口 + 设置 + 关于 + 版本（禁用）+ 退出。
pub fn menu_entries(lang: Language) -> Vec<MenuEntry> {
    vec![
        MenuEntry {
            id: MENU_OPEN,
            label: i18n::t("menu.open_window", lang).to_string(),
            enabled: true,
        },
        MenuEntry {
            id: MENU_SETTINGS,
            label: i18n::t("settings.title", lang).to_string(),
            enabled: true,
        },
        MenuEntry {
            id: MENU_ABOUT,
            label: i18n::t("menu.about", lang).to_string(),
            enabled: true,
        },
        MenuEntry {
            id: MENU_VERSION,
            label: format!("{} {}", i18n::t("menu.version", lang), dbus::VERSION),
            enabled: false,
        },
        MenuEntry {
            id: MENU_QUIT,
            label: i18n::t("menu.quit", lang).to_string(),
            enabled: true,
        },
    ]
}

fn sv_string(s: &str) -> OwnedValue {
    OwnedValue::try_from(Value::from(s.to_string())).expect("string value")
}

fn sv_bool(b: bool) -> OwnedValue {
    OwnedValue::try_from(Value::from(b)).expect("bool value")
}

fn entry_item(entry: &MenuEntry) -> LayoutItem {
    let mut props: HashMap<String, OwnedValue> = HashMap::new();
    props.insert("label".to_string(), sv_string(&entry.label));
    props.insert("enabled".to_string(), sv_bool(entry.enabled));
    props.insert("visible".to_string(), sv_bool(true));
    (entry.id, props, Vec::new())
}

/// 构建完整的 GetLayout 返回值树：根节点包含菜单项与分隔符（插在版本项前）。
pub fn layout_tree(lang: Language) -> LayoutItem {
    let mut children: Vec<OwnedValue> = Vec::new();
    // 分隔符：把可点击项与下方的版本/退出隔开。
    let mut sep_props: HashMap<String, OwnedValue> = HashMap::new();
    sep_props.insert("type".to_string(), sv_string("separator"));
    let sep: LayoutItem = (MENU_SEPARATOR, sep_props, Vec::new());
    let mut sep_inserted = false;
    for entry in menu_entries(lang) {
        if entry.id == MENU_VERSION && !sep_inserted {
            children.push(OwnedValue::try_from(Value::from(sep.clone())).expect("separator"));
            sep_inserted = true;
        }
        let item = entry_item(&entry);
        children.push(OwnedValue::try_from(Value::from(item)).expect("layout item"));
    }

    let mut root_props: HashMap<String, OwnedValue> = HashMap::new();
    root_props.insert("children-display".to_string(), sv_string("submenu"));
    (MENU_ROOT, root_props, children)
}

/// StatusNotifierItem 接口实现。
pub struct SniInterface {
    events: Sender<DaemonEvent>,
    title: String,
}

impl SniInterface {
    pub fn new(events: Sender<DaemonEvent>) -> Self {
        SniInterface {
            events,
            title: "Kitty Tools".to_string(),
        }
    }
}

#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl SniInterface {
    #[zbus(property)]
    fn category(&self) -> String {
        "ApplicationStatus".to_string()
    }

    #[zbus(property)]
    fn id(&self) -> String {
        "kittytools".to_string()
    }

    #[zbus(property)]
    fn title(&self) -> String {
        self.title.clone()
    }

    #[zbus(property)]
    fn status(&self) -> String {
        "Active".to_string()
    }

    #[zbus(property)]
    fn window_id(&self) -> i32 {
        0
    }

    #[zbus(property)]
    fn icon_name(&self) -> String {
        "kittytools".to_string()
    }

    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<(i32, i32, Vec<u8>)> {
        vec![(ICON_SIZE, ICON_SIZE, icon_pixmap_argb(ICON_SIZE))]
    }

    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn menu(&self) -> OwnedObjectPath {
        OwnedObjectPath::try_from(dbus::MENU_PATH).expect("menu path")
    }

    fn activate(&self, _x: i32, _y: i32) {
        // 点击托盘图标：打开主界面窗口。
        let _ = self.events.send(DaemonEvent::OpenMain);
    }

    fn secondary_activate(&self, _x: i32, _y: i32) {}

    fn context_menu(&self, _x: i32, _y: i32) {}
}

/// 最小 dbusmenu 接口实现（com.canonical.dbusmenu）。
pub struct MenuInterface {
    events: Sender<DaemonEvent>,
    language: Language,
}

impl MenuInterface {
    pub fn new(events: Sender<DaemonEvent>, language: Language) -> Self {
        MenuInterface { events, language }
    }
}

#[zbus::interface(name = "com.canonical.dbusmenu")]
impl MenuInterface {
    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }

    #[zbus(property)]
    fn status(&self) -> String {
        "normal".to_string()
    }

    #[zbus(property)]
    fn text_direction(&self) -> String {
        "ltr".to_string()
    }

    #[zbus(property)]
    fn icon_theme_path(&self) -> Vec<String> {
        Vec::new()
    }

    fn get_layout(
        &self,
        parent_id: i32,
        _recursion_depth: i32,
        _property_names: Vec<String>,
    ) -> (u32, LayoutItem) {
        if parent_id == MENU_ROOT || parent_id < 0 {
            (1, layout_tree(self.language))
        } else {
            (1, (parent_id, HashMap::new(), Vec::new()))
        }
    }

    fn get_group_properties(
        &self,
        ids: Vec<i32>,
        _property_names: Vec<String>,
    ) -> Vec<(i32, HashMap<String, OwnedValue>)> {
        let entries = menu_entries(self.language);
        let mut out = Vec::new();
        for id in ids {
            if let Some(e) = entries.iter().find(|e| e.id == id) {
                let item = entry_item(e);
                out.push((item.0, item.1));
            }
        }
        out
    }

    fn get_property(&self, id: i32, name: String) -> OwnedValue {
        for e in menu_entries(self.language) {
            if e.id == id {
                let item = entry_item(&e);
                if let Some(v) = item.1.get(&name) {
                    return v.clone();
                }
            }
        }
        OwnedValue::try_from(Value::from(String::new())).expect("empty string")
    }

    fn event(&self, id: i32, event_id: String, _data: OwnedValue, _timestamp: u32) {
        if event_id != "clicked" {
            return;
        }
        let event = match id {
            MENU_OPEN => Some(DaemonEvent::OpenMain),
            MENU_SETTINGS => Some(DaemonEvent::OpenWindow),
            // 关于：直接打开主界面（主界面显示版本与简介）。
            MENU_ABOUT => Some(DaemonEvent::OpenMain),
            MENU_QUIT => Some(DaemonEvent::Quit),
            _ => None,
        };
        if let Some(ev) = event {
            let _ = self.events.send(ev);
        }
    }

    fn about_to_show(&self, _id: i32) -> Vec<i32> {
        Vec::new()
    }
}

/// 向 StatusNotifierWatcher 注册托盘项；没有 watcher 时返回 Err（调用方只打印）。
pub fn register_with_watcher(conn: &zbus::blocking::Connection) -> zbus::Result<()> {
    conn.call_method(
        Some("org.kde.StatusNotifierWatcher"),
        dbus::SNI_WATCHER_PATH,
        Some("org.kde.StatusNotifierWatcher"),
        "RegisterStatusNotifierItem",
        &(dbus::SNI_PATH,),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_pixmap_size_and_alpha() {
        let data = icon_pixmap_argb(ICON_SIZE);
        assert_eq!(data.len(), (ICON_SIZE * ICON_SIZE * 4) as usize);
        // 每个像素 alpha 都是 0xFF
        for px in data.chunks(4) {
            assert_eq!(px[0], 0xff);
        }
    }

    #[test]
    fn menu_entries_main_settings_about_version_quit() {
        let entries = menu_entries(Language::ZhHans);
        assert_eq!(entries.len(), 5);
        assert_eq!(entries[0].id, MENU_OPEN);
        assert!(entries[0].enabled);
        assert_eq!(entries[0].label, "打开主窗口");
        assert_eq!(entries[1].id, MENU_SETTINGS);
        assert!(entries[1].label.contains("设置"));
        assert_eq!(entries[2].id, MENU_ABOUT);
        assert_eq!(entries[2].label, "关于");
        assert_eq!(entries[3].id, MENU_VERSION);
        assert!(!entries[3].enabled);
        assert!(entries[3].label.contains("版本"));
        assert_eq!(entries[4].id, MENU_QUIT);
        assert!(entries[4].enabled);
        assert_eq!(entries[4].label, "退出");
        let en = menu_entries(Language::En);
        assert_eq!(en[0].label, "Open Main Window");
        assert_eq!(en[4].label, "Quit");
    }

    #[test]
    fn layout_tree_root_has_children_with_separator() {
        let (id, props, children) = layout_tree(Language::En);
        assert_eq!(id, MENU_ROOT);
        assert!(props.contains_key("children-display"));
        // 打开/设置/关于 + 分隔符 + 版本 + 退出
        assert_eq!(children.len(), 6);
    }
}
