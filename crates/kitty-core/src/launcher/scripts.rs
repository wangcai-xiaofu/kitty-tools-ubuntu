//! 脚本命令：扫 `~/.config/kittytools/scripts/` 下的可执行脚本，
//! 从文件头的注释读元数据（`# @kitty.title` 等，兼容 `@raycast.*`）。
//!
//! 支持的字段：title / keyword / description / mode / argument1..3 / confirm。
//! 关键词来自 keyword 字段，缺省用文件名（去掉扩展名）。

use super::items::{Kind, LauncherItem, Run};
use super::matcher::{fold, initials, is_long_enough};
use super::pinyin::pinyin;
use crate::config::Language;
use crate::storage;
use std::fs;
use std::path::{Path, PathBuf};

/// 一个脚本命令。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptCommand {
    pub path: String,
    pub title: String,
    pub keyword: String,
    pub description: String,
    /// island（默认，面板内显示输出）/ copy / full / none / list
    pub mode: String,
    pub confirm: bool,
    pub interpreter: Vec<String>,
    /// 需要的参数个数（argument1..3 里出现的）。
    pub arguments: Vec<String>,
}

/// 扫脚本目录（不递归子目录）。
pub fn scan() -> Vec<ScriptCommand> {
    let dir = storage::scripts_dir();
    let Ok(read) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut scripts = Vec::new();
    for entry in read.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Ok(content) = fs::read_to_string(&path) else {
            continue;
        };
        if let Some(cmd) = parse_script(&content, &path.to_string_lossy()) {
            scripts.push(cmd);
        }
    }
    scripts.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
    scripts
}

/// 解析脚本：读头部注释元数据 + shebang / 扩展名确定解释器。没有元数据也接受（当成普通脚本）。
pub fn parse_script(content: &str, path: &str) -> Option<ScriptCommand> {
    let mut lines = content.lines();
    let first = lines.next().unwrap_or("");
    let shebang = first.strip_prefix("#!").map(str::trim).unwrap_or("");

    let mut title: Option<String> = None;
    let mut keyword: Option<String> = None;
    let mut description: Option<String> = None;
    let mut mode: Option<String> = None;
    let mut confirm = false;
    let mut arguments: Vec<String> = Vec::new();

    for raw in content.lines().take(40) {
        let line = raw.trim();
        if line.starts_with("#!") {
            continue;
        }
        if !line.starts_with('#') {
            if !line.is_empty() {
                break;
            }
            continue;
        }
        let body = line.trim_start_matches('#').trim();
        let Some(rest) = body
            .strip_prefix("@kitty.")
            .or_else(|| body.strip_prefix("@raycast."))
        else {
            continue;
        };
        let Some((key, value)) = rest.split_once('=') else {
            // `@kitty.confirm` 没有值
            if rest.trim() == "confirm" {
                confirm = true;
            }
            continue;
        };
        let value = value.trim().trim_matches('"').to_string();
        match key.trim() {
            "title" => title = Some(value),
            "keyword" => keyword = Some(value),
            "description" => description = Some(value),
            "mode" => mode = Some(value.to_lowercase()),
            "confirm" => confirm = matches!(value.to_lowercase().as_str(), "true" | "1" | "yes"),
            "argument1" => arguments.push(parse_argument_name(&value, 0)),
            "argument2" => arguments.push(parse_argument_name(&value, 1)),
            "argument3" => arguments.push(parse_argument_name(&value, 2)),
            _ => {}
        }
    }

    let stem = Path::new(path)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let keyword = keyword
        .filter(|k| !k.is_empty())
        .unwrap_or_else(|| stem.clone());
    if keyword.is_empty() {
        return None;
    }
    let title = title
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| keyword.clone());
    let interpreter = interpreter_for(shebang, path)?;
    Some(ScriptCommand {
        path: path.to_string(),
        title,
        keyword,
        description: description.unwrap_or_default(),
        mode: mode.unwrap_or_else(|| "island".to_string()),
        confirm,
        interpreter,
        arguments,
    })
}

/// argument 字段可能是纯文本，也可能是 Raycast 风格 JSON：{"type":"text","placeholder":"..."}。
fn parse_argument_name(raw: &str, index: usize) -> String {
    if raw.starts_with('{') {
        if let Ok(json) = serde_json::from_str::<serde_json::Value>(raw) {
            for key in ["placeholder", "title", "name"] {
                if let Some(v) = json.get(key).and_then(|v| v.as_str()) {
                    if !v.is_empty() {
                        return v.to_string();
                    }
                }
            }
        }
    }
    if raw.is_empty() {
        format!("arg{}", index + 1)
    } else {
        raw.to_string()
    }
}

/// 解释器：shebang 优先，其次按扩展名，最后直接执行脚本自己。
fn interpreter_for(shebang: &str, path: &str) -> Option<Vec<String>> {
    if !shebang.is_empty() {
        let parts: Vec<String> = shebang.split_whitespace().map(str::to_string).collect();
        if parts.is_empty() {
            return None;
        }
        // `#!/usr/bin/env python3` → 去掉 env
        if parts[0].ends_with("/env") || parts[0] == "env" {
            if parts.len() >= 2 {
                return Some(parts[1..].to_vec());
            }
            return None;
        }
        return Some(parts);
    }
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    let interp: &[&str] = match ext.as_str() {
        "py" => &["python3"],
        "sh" => &["bash"],
        "js" | "mjs" | "cjs" => &["node"],
        "rb" => &["ruby"],
        "pl" => &["perl"],
        _ => &[],
    };
    if !interp.is_empty() {
        return Some(interp.iter().map(|s| s.to_string()).collect());
    }
    // 没 shebang 没扩展名：直接当可执行文件跑
    Some(vec![path.to_string()])
}

/// 可搜索的脚本条目（普通匹配用）。
pub fn items(scripts: &[ScriptCommand], lang: Language) -> Vec<LauncherItem> {
    scripts
        .iter()
        .map(|script| script_item(script, Vec::new(), lang))
        .collect()
}

fn script_item(script: &ScriptCommand, args: Vec<String>, lang: Language) -> LauncherItem {
    let title = script.title.clone();
    let subtitle = if script.description.is_empty() {
        format!("{} · {}", script.keyword, script.path)
    } else {
        script.description.clone()
    };
    let mut names: Vec<String> = vec![script.keyword.clone(), script.title.clone()];
    if !script.description.is_empty() {
        names.push(script.description.clone());
    }
    if let Some((full, _)) = pinyin(&script.title) {
        names.push(full);
    }
    let refs: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
    let mut item = LauncherItem::new(Kind::Script, script.path.clone(), title)
        .subtitle(subtitle)
        .with_names(&refs)
        .with_initials(&[initials(&script.title), initials(&script.keyword)])
        .run(Run::Script {
            interpreter: script.interpreter.clone(),
            path: script.path.clone(),
            args,
            mode: script.mode.clone(),
        });
    if let Some((_, ini)) = pinyin(&script.title) {
        item.initials.push(ini);
    }
    item.initials.push(fold(&script.keyword));
    if script.confirm {
        item = item.confirm(match lang {
            Language::ZhHans => "再按一次回车执行".to_string(),
            Language::En => "Press Enter again to run".to_string(),
        });
    }
    item
}

/// 只写了关键词开头：给提示行（补全成「关键词 」）。
pub fn prompts(query: &str, scripts: &[ScriptCommand]) -> Vec<LauncherItem> {
    let typed: String = fold(query).chars().filter(|c| !c.is_whitespace()).collect();
    if typed.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for script in scripts {
        let keyword = fold(&script.keyword);
        let title = fold(&script.title);
        let matches_keyword = keyword.starts_with(&typed) && is_long_enough(&typed);
        let matches_title = title.starts_with(&typed) && is_long_enough(&typed);
        if !matches_keyword && !matches_title {
            continue;
        }
        out.push(
            LauncherItem::new(Kind::Prompt, script.path.clone(), format!("{} …", script.title))
                .subtitle(format!("{} · {}", script.keyword, script.description))
                .completion(format!("{} ", script.keyword))
                .with_names(&[script.keyword.as_str(), script.title.as_str()]),
        );
    }
    out
}

/// 带参数形式：`关键词 参数1 参数2`。命中时返回可执行条目。
pub fn arg_items(query: &str, scripts: &[ScriptCommand], lang: Language) -> Option<Vec<LauncherItem>> {
    let trimmed = query.trim();
    let (keyword, rest) = trimmed.split_once(char::is_whitespace)?;
    let rest = rest.trim();
    let script = scripts
        .iter()
        .find(|s| fold(&s.keyword) == fold(keyword))?;
    let args: Vec<String> = if rest.is_empty() {
        Vec::new()
    } else {
        split_args(rest)
    };
    if script.arguments.is_empty() && args.is_empty() {
        // 不需要参数、也没给参数：交给普通条目
        return None;
    }
    Some(vec![script_item(script, args, lang)])
}

/// 拆参数：支持双引号包住带空格的参数。
pub fn split_args(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;
    for c in text.chars() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                } else {
                    current.push(c);
                }
            }
            None => match c {
                '"' | '\'' => {
                    quote = Some(c);
                    in_token = true;
                }
                c if c.is_whitespace() => {
                    if in_token {
                        out.push(std::mem::take(&mut current));
                        in_token = false;
                    }
                }
                other => {
                    current.push(other);
                    in_token = true;
                }
            },
        }
    }
    if in_token {
        out.push(current);
    }
    out
}

/// 脚本目录路径（测试与提示用）。
pub fn scripts_dir() -> PathBuf {
    storage::scripts_dir()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCRIPT: &str = r#"#!/usr/bin/env python3
# @kitty.title = 天气
# @kitty.keyword = wt
# @kitty.description = 显示今天天气
# @kitty.mode = copy
# @kitty.confirm = true
# @kitty.argument1 = {"type":"text","placeholder":"城市"}
print("hello")
"#;

    #[test]
    fn parse_metadata_and_interpreter() {
        let cmd = parse_script(SCRIPT, "/home/u/.config/kittytools/scripts/weather.py").unwrap();
        assert_eq!(cmd.title, "天气");
        assert_eq!(cmd.keyword, "wt");
        assert_eq!(cmd.description, "显示今天天气");
        assert_eq!(cmd.mode, "copy");
        assert!(cmd.confirm);
        assert_eq!(cmd.arguments, vec!["城市"]);
        assert_eq!(cmd.interpreter, vec!["python3"]);
    }

    #[test]
    fn parse_fallbacks_to_filename_and_extension() {
        let cmd = parse_script("#!/bin/bash\necho hi\n", "/tmp/hello.sh").unwrap();
        assert_eq!(cmd.keyword, "hello");
        assert_eq!(cmd.title, "hello");
        assert_eq!(cmd.mode, "island");
        assert_eq!(cmd.interpreter, vec!["/bin/bash"]);
        let cmd = parse_script("print(1)\n", "/tmp/tool.py").unwrap();
        assert_eq!(cmd.keyword, "tool");
        assert_eq!(cmd.interpreter, vec!["python3"]);
        // raycast 兼容
        let cmd = parse_script("# @raycast.title = X\n# @raycast.keyword = xx\n", "/tmp/x").unwrap();
        assert_eq!(cmd.title, "X");
        assert_eq!(cmd.keyword, "xx");
    }

    #[test]
    fn item_and_arg_forms() {
        let scripts = vec![parse_script(SCRIPT, "/s/weather.py").unwrap()];
        let items = items(&scripts, Language::ZhHans);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].kind, Kind::Script);
        assert!(items[0].names.contains(&"天气".to_string()));
        assert!(items[0].names.contains(&"tianqi".to_string()));
        assert!(matches!(items[0].run, Some(Run::Script { .. })));

        let args = arg_items("wt 北京 朝阳", &scripts, Language::ZhHans).unwrap();
        let Some(Run::Script { args, mode, .. }) = &args[0].run else {
            panic!("expected script run");
        };
        assert_eq!(args, &vec!["北京".to_string(), "朝阳".to_string()]);
        assert_eq!(mode, "copy");
        // 只有关键词 + 需要参数：不接管，让提示行走
        assert!(arg_items("wt", &scripts, Language::ZhHans).is_none());
        let prompts = prompts("wt", &scripts);
        assert_eq!(prompts[0].completion.as_deref(), Some("wt "));
    }

    #[test]
    fn split_args_with_quotes() {
        assert_eq!(
            split_args(r#"one "two three" four"#),
            vec!["one", "two three", "four"]
        );
    }
}
