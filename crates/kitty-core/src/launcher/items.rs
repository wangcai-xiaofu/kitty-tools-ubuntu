//! 启动器的数据模型：条目类型、执行动作、分组。

use serde::{Deserialize, Serialize};

/// 条目类型（对应参考的 `LauncherItem.Kind`，精简掉 P1 不做的）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    App,
    Action,
    System,
    Path,
    Search,
    Url,
    Calculation,
    Prompt,
    Script,
    Process,
    Port,
    Ip,
}

impl Kind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Kind::App => "app",
            Kind::Action => "action",
            Kind::System => "system",
            Kind::Path => "path",
            Kind::Search => "search",
            Kind::Url => "url",
            Kind::Calculation => "calculation",
            Kind::Prompt => "prompt",
            Kind::Script => "script",
            Kind::Process => "process",
            Kind::Port => "port",
            Kind::Ip => "ip",
        }
    }

    pub fn parse(s: &str) -> Option<Kind> {
        Some(match s {
            "app" => Kind::App,
            "action" => Kind::Action,
            "system" => Kind::System,
            "path" => Kind::Path,
            "search" => Kind::Search,
            "url" => Kind::Url,
            "calculation" => Kind::Calculation,
            "prompt" => Kind::Prompt,
            "script" => Kind::Script,
            "process" => Kind::Process,
            "port" => Kind::Port,
            "ip" => Kind::Ip,
            _ => return None,
        })
    }

    /// 是否记入使用记录（参考：只有 app / action / url / path / system / script 记）。
    pub fn records_usage(&self) -> bool {
        matches!(
            self,
            Kind::App | Kind::Action | Kind::Url | Kind::Path | Kind::System | Kind::Script
        )
    }
}

/// 结果分组（界面上的分组标题）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Frequent,
    Favorites,
    Calculation,
    Applications,
    System,
    Scripts,
    Paths,
    Links,
    Search,
    Prompt,
    Processes,
    Ports,
    Ips,
    Actions,
}

impl Group {
    /// i18n key
    pub fn label_key(&self) -> &'static str {
        match self {
            Group::Frequent => "launcher.group.frequent",
            Group::Favorites => "launcher.group.favorites",
            Group::Calculation => "launcher.group.calculation",
            Group::Applications => "launcher.group.applications",
            Group::System => "launcher.group.system",
            Group::Scripts => "launcher.group.scripts",
            Group::Paths => "launcher.group.paths",
            Group::Links => "launcher.group.links",
            Group::Search => "launcher.group.search",
            Group::Prompt => "launcher.group.prompt",
            Group::Processes => "launcher.group.processes",
            Group::Ports => "launcher.group.ports",
            Group::Ips => "launcher.group.ips",
            Group::Actions => "launcher.group.actions",
        }
    }

    /// 分组展示顺序（数字小的在前）。
    pub fn order(&self) -> u8 {
        match self {
            Group::Favorites => 0,
            Group::Frequent => 1,
            Group::Calculation => 2,
            Group::Prompt => 3,
            Group::Applications => 4,
            Group::Actions => 5,
            Group::System => 6,
            Group::Scripts => 7,
            Group::Links => 8,
            Group::Paths => 9,
            Group::Processes => 10,
            Group::Ports => 11,
            Group::Ips => 12,
            Group::Search => 13,
        }
    }
}

/// 回车 / 点击后的动作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Run {
    /// 用 `xdg-open` 打开网址。
    OpenUrl(String),
    /// 用 `xdg-open` 打开文件或目录。
    OpenPath(String),
    /// 直接 spawn 程序（参数已拆好）。
    Spawn(Vec<String>),
    /// 用 `sh -c` 执行。
    Shell(String),
    /// 写入剪贴板（wl-copy）。
    Copy(String),
    /// 脚本命令：按解释器 + 脚本路径 + 参数执行，输出按 mode 处理。
    Script {
        interpreter: Vec<String>,
        path: String,
        args: Vec<String>,
        mode: String,
    },
    /// 由 App 层处理的动作（如打开主窗口）。
    DaemonAction(String),
}

/// 一条启动器结果。
#[derive(Debug, Clone, PartialEq)]
pub struct LauncherItem {
    pub kind: Kind,
    pub group: Group,
    pub target: String,
    pub title: String,
    pub subtitle: String,
    /// 折叠过、用于匹配的名字（含拼音全拼）。
    pub names: Vec<String>,
    /// 首字母缩写（含拼音首字母）。
    pub initials: Vec<String>,
    /// 计算结果的原始值（Tab 写回、复制用）。
    pub payload: Option<String>,
    /// Tab 补全文本（提示行、路径、计算写回等）。
    pub completion: Option<String>,
    /// 执行动作；None = 只展示（如占位提示行）。
    pub run: Option<Run>,
    /// 需要二次确认时，选中行上显示的提示（再按一次回车执行）。
    pub confirm: Option<String>,
}

impl LauncherItem {
    pub fn new(kind: Kind, target: impl Into<String>, title: impl Into<String>) -> Self {
        let group = match kind {
            Kind::App => Group::Applications,
            Kind::Action => Group::Actions,
            Kind::System => Group::System,
            Kind::Path => Group::Paths,
            Kind::Search => Group::Search,
            Kind::Url => Group::Links,
            Kind::Calculation => Group::Calculation,
            Kind::Prompt => Group::Prompt,
            Kind::Script => Group::Scripts,
            Kind::Process => Group::Processes,
            Kind::Port => Group::Ports,
            Kind::Ip => Group::Ips,
        };
        LauncherItem {
            kind,
            group,
            target: target.into(),
            title: title.into(),
            subtitle: String::new(),
            names: Vec::new(),
            initials: Vec::new(),
            payload: None,
            completion: None,
            run: None,
            confirm: None,
        }
    }

    pub fn subtitle(mut self, s: impl Into<String>) -> Self {
        self.subtitle = s.into();
        self
    }

    pub fn with_names(mut self, names: &[&str]) -> Self {
        for name in names {
            add_unique(&mut self.names, super::matcher::fold(name));
        }
        self
    }

    pub fn with_initials(mut self, initials: &[String]) -> Self {
        for ini in initials {
            add_unique(&mut self.initials, ini.clone());
        }
        self
    }

    pub fn completion(mut self, text: impl Into<String>) -> Self {
        self.completion = Some(text.into());
        self
    }

    pub fn run(mut self, run: Run) -> Self {
        self.run = Some(run);
        self
    }

    pub fn confirm(mut self, text: impl Into<String>) -> Self {
        self.confirm = Some(text.into());
        self
    }

    pub fn payload(mut self, text: impl Into<String>) -> Self {
        self.payload = Some(text.into());
        self
    }

    pub fn group(mut self, group: Group) -> Self {
        self.group = group;
        self
    }
}

pub fn add_unique(vec: &mut Vec<String>, value: String) {
    if !value.is_empty() && !vec.contains(&value) {
        vec.push(value);
    }
}
