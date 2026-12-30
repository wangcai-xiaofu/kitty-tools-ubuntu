//! 系统命令：固定命令（锁屏 / 睡眠 / 重启 / 关机 / 注销 / 回收站 / 音量）+
//! 带对象的动词（`kill 词` 进程、`port 词` 监听端口、`ip` 网络地址）。
//! 全部走 Linux 手段：loginctl / systemctl / gnome-session-quit / wpctl / /proc / ip。

use super::items::{Kind, LauncherItem, Run};
use super::matcher::{fold, prompt_match, PromptMatch};
use super::pinyin::pinyin;
use crate::config::Language;
use std::fs;
use std::path::Path;

/// 固定命令定义。
pub struct FixedCommand {
    pub id: &'static str,
    pub keywords: &'static [&'static str],
    pub zh: &'static str,
    pub en: &'static str,
    pub run: &'static str,
    pub confirm: bool,
}

pub const FIXED: &[FixedCommand] = &[
    FixedCommand {
        id: "lock",
        keywords: &["lock", "锁屏", "锁定", "锁定屏幕", "suoping"],
        zh: "锁定屏幕",
        en: "Lock Screen",
        run: "loginctl lock-session",
        confirm: false,
    },
    FixedCommand {
        id: "sleep",
        keywords: &["sleep", "睡眠", "休眠", "shuimian"],
        zh: "睡眠",
        en: "Sleep",
        run: "systemctl suspend",
        confirm: false,
    },
    FixedCommand {
        id: "logout",
        keywords: &["logout", "注销", "登出", "zhuxiao"],
        zh: "注销",
        en: "Log Out",
        run: "gnome-session-quit --logout --no-prompt",
        confirm: true,
    },
    FixedCommand {
        id: "restart",
        keywords: &["restart", "reboot", "重启", "重新启动", "chongqi"],
        zh: "重启",
        en: "Restart",
        run: "systemctl reboot",
        confirm: true,
    },
    FixedCommand {
        id: "shutdown",
        keywords: &["shutdown", "poweroff", "关机", "guanji"],
        zh: "关机",
        en: "Shut Down",
        run: "systemctl poweroff",
        confirm: true,
    },
    FixedCommand {
        id: "trash",
        keywords: &["trash", "回收站", "垃圾", "laji", "lajitong"],
        zh: "打开回收站",
        en: "Open Trash",
        run: "gio open trash:///",
        confirm: false,
    },
    FixedCommand {
        id: "emptytrash",
        keywords: &["emptytrash", "清空回收站", "qingkong", "qingkonghuishouzhan"],
        zh: "清空回收站",
        en: "Empty Trash",
        run: "rm -rf ~/.local/share/Trash/files/* ~/.local/share/Trash/info/*",
        confirm: true,
    },
    FixedCommand {
        id: "volume-up",
        keywords: &["volup", "volumeup", "音量加", "增大音量", "yinliangjia"],
        zh: "增大音量",
        en: "Volume Up",
        run: "wpctl set-volume @DEFAULT_AUDIO_SINK@ 5%+",
        confirm: false,
    },
    FixedCommand {
        id: "volume-down",
        keywords: &["voldown", "volumedown", "音量减", "减小音量", "yinliangjian"],
        zh: "减小音量",
        en: "Volume Down",
        run: "wpctl set-volume @DEFAULT_AUDIO_SINK@ 5%-",
        confirm: false,
    },
    FixedCommand {
        id: "mute",
        keywords: &["mute", "静音", "jingyin"],
        zh: "静音 / 取消静音",
        en: "Mute / Unmute",
        run: "wpctl set-mute @DEFAULT_AUDIO_SINK@ toggle",
        confirm: false,
    },
];

/// 带对象的动词。
pub struct Verb {
    pub id: &'static str,
    pub keyword: &'static str,
    pub zh: &'static str,
    pub en: &'static str,
    pub aliases: &'static [&'static str],
}

pub const VERBS: &[Verb] = &[
    Verb {
        id: "kill",
        keyword: "kill",
        zh: "结束进程",
        en: "Kill Process",
        aliases: &["杀进程", "结束进程", "进程", "shajincheng", "jieshujincheng"],
    },
    Verb {
        id: "port",
        keyword: "port",
        zh: "监听端口",
        en: "Listening Ports",
        aliases: &["端口", "duankou", "jianlingduankou"],
    },
    Verb {
        id: "ip",
        keyword: "ip",
        zh: "网络地址",
        en: "IP Addresses",
        aliases: &["网络", "地址", "ip地址", "wangluo", "dizhi"],
    },
];

/// 固定命令条目（标题随语言）。
pub fn fixed_items(lang: Language) -> Vec<LauncherItem> {
    FIXED
        .iter()
        .map(|cmd| {
            let title = match lang {
                Language::ZhHans => cmd.zh.to_string(),
                Language::En => cmd.en.to_string(),
            };
            let alternate = match lang {
                Language::ZhHans => cmd.en.to_string(),
                Language::En => cmd.zh.to_string(),
            };
            let mut names: Vec<String> = cmd.keywords.iter().map(|k| fold(k)).collect();
            names.push(fold(&title));
            names.push(fold(cmd.en));
            names.push(fold(cmd.zh));
            if let Some((full, _)) = pinyin(cmd.zh) {
                names.push(full);
            }
            let mut initials = Vec::new();
            for k in cmd.keywords {
                initials.push(super::matcher::initials(k));
            }
            if let Some((_, ini)) = pinyin(cmd.zh) {
                initials.push(ini);
            }
            initials.push(super::matcher::initials(cmd.en));
            let mut item = LauncherItem::new(Kind::System, cmd.id, title)
                .subtitle(alternate)
                .run(Run::Shell(cmd.run.to_string()))
                .with_names(&[]);
            item.names = names;
            item.initials = initials;
            if cmd.confirm {
                item = item.confirm(match lang {
                    Language::ZhHans => "再按一次回车确认".to_string(),
                    Language::En => "Press Enter again to confirm".to_string(),
                });
            }
            item
        })
        .collect()
}

/// 动词提示行：查询是动词关键词的开头时给出补全提示。
pub fn verb_prompts(query: &str) -> Vec<LauncherItem> {
    let mut out = Vec::new();
    for verb in VERBS {
        let keywords: Vec<String> = std::iter::once(verb.keyword.to_string())
            .chain(verb.aliases.iter().map(|s| s.to_string()))
            .collect();
        let Some(matched) = prompt_match(query, &[verb.keyword.to_string()], &keywords[1..]) else {
            continue;
        };
        // 整个查询已经是关键词本身时不算「提示」，由调用方走 verb 处理
        if matched == PromptMatch::Exact {
            continue;
        }
        // 中文别名提示补全成中文别名；英文关键词提示补全成英文关键词
        let typed: String = fold(query).chars().filter(|c| !c.is_whitespace()).collect();
        let completion = keywords
            .iter()
            .find(|k| fold(k).starts_with(&typed))
            .cloned()
            .unwrap_or_else(|| verb.keyword.to_string());
        let title = format!("{} …", completion_label(verb, &completion));
        out.push(
            LauncherItem::new(Kind::Prompt, verb.id, title)
                .subtitle(format!("{} <{}>", completion, verb.id))
                .completion(format!("{completion} "))
                .with_names(&[verb.keyword, verb.zh, verb.en]),
        );
    }
    out
}

fn completion_label(verb: &Verb, keyword: &str) -> String {
    // 用动作说明做提示行的标题主体
    if keyword == verb.keyword {
        format!("{} {}", verb.keyword, "<词>")
    } else {
        format!("{} <词>", keyword)
    }
}

/// 完整动词形式的处理：`kill 词`、`port 词`、`ip`；返回结果条目。
/// 查询不匹配任何动词时返回 None。
pub fn verb_items(query: &str, lang: Language) -> Option<Vec<LauncherItem>> {
    let trimmed = query.trim();
    let (verb, rest) = match trimmed.split_once(char::is_whitespace) {
        Some((v, r)) => (v, r.trim()),
        None => (trimmed, ""),
    };
    let verb = VERBS.iter().find(|v| {
        let v_folded = fold(v.keyword);
        if fold(verb) == v_folded {
            return true;
        }
        v.aliases.iter().any(|a| fold(a) == fold(verb))
    })?;
    // 只有动词本身（没带词）：给一条提示行
    let rest = rest.trim();
    if verb.id == "ip" {
        return Some(ip_items(lang));
    }
    if rest.is_empty() {
        let title = match lang {
            Language::ZhHans => format!("{} <词>", verb.zh),
            Language::En => format!("{} <term>", verb.en),
        };
        return Some(vec![LauncherItem::new(Kind::Prompt, verb.id, title)
            .subtitle(format!("{} <词>", verb.keyword))
            .completion(format!("{} ", verb.keyword))]);
    }
    match verb.id {
        "kill" => Some(kill_items(rest, lang)),
        "port" => Some(port_items(rest, lang)),
        _ => None,
    }
}

// MARK: kill

/// `/proc` 里能匹配上词（进程名或命令行含该词，大小写不敏感）的进程，排除自己。
pub fn kill_items(term: &str, lang: Language) -> Vec<LauncherItem> {
    let term = term.trim();
    if term.is_empty() {
        return Vec::new();
    }
    let needle = fold(term);
    let self_pid = std::process::id();
    let mut matched: Vec<(u8, u32, String, String)> = Vec::new();
    let Ok(read) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    for entry in read.flatten() {
        let name = entry.file_name();
        let Some(pid) = name.to_str().and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        if pid == self_pid {
            continue;
        }
        let comm = fs::read_to_string(format!("/proc/{pid}/comm"))
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let cmdline = fs::read(format!("/proc/{pid}/cmdline"))
            .map(|bytes| {
                bytes
                    .split(|b| *b == 0)
                    .map(|part| String::from_utf8_lossy(part).to_string())
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        if cmdline.is_empty() {
            continue; // 内核线程，没有命令行
        }
        let comm_folded = fold(&comm);
        let cmd_folded = fold(&cmdline);
        let rank: Option<u8> = if comm_folded == needle {
            Some(0)
        } else if comm_folded.starts_with(&needle) {
            Some(1)
        } else if comm_folded.contains(&needle) {
            Some(2)
        } else if cmd_folded.contains(&needle) {
            Some(3)
        } else {
            None
        };
        if let Some(rank) = rank {
            matched.push((rank, pid, comm, cmdline));
        }
    }
    matched.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    matched.truncate(30);
    let confirm = match lang {
        Language::ZhHans => "再按一次回车结束进程",
        Language::En => "Press Enter again to kill",
    };
    matched
        .into_iter()
        .map(|(_, pid, comm, cmdline)| {
            let title = format!("{comm} ({pid})");
            let cmd = if cmdline.chars().count() > 120 {
                let truncated: String = cmdline.chars().take(120).collect();
                format!("{truncated}…")
            } else {
                cmdline
            };
            LauncherItem::new(Kind::Process, pid.to_string(), title)
                .subtitle(cmd)
                .run(Run::Shell(format!("kill -TERM {pid}")))
                .confirm(confirm)
                .with_names(&[comm.as_str()])
                .payload(pid.to_string())
        })
        .collect()
}

// MARK: port

/// `/proc/net/tcp` 解析出的一条监听套接字。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortEntry {
    pub port: u16,
    pub address: String,
    pub inode: u64,
}

/// 解析 `/proc/net/tcp` 或 `/proc/net/tcp6` 的内容，只返回 LISTEN（state 0A）的条目。
pub fn parse_tcp_listen(content: &str, v6: bool) -> Vec<PortEntry> {
    let mut out = Vec::new();
    for line in content.lines().skip(1) {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 10 {
            continue;
        }
        let state = fields[3];
        if !state.eq_ignore_ascii_case("0A") {
            continue;
        }
        let Some((addr_hex, port_hex)) = fields[1].split_once(':') else {
            continue;
        };
        let Ok(port) = u16::from_str_radix(port_hex, 16) else {
            continue;
        };
        let address = if v6 {
            parse_ipv6_hex(addr_hex).unwrap_or_else(|| addr_hex.to_string())
        } else {
            parse_ipv4_hex(addr_hex).unwrap_or_else(|| addr_hex.to_string())
        };
        let inode = fields[9].parse::<u64>().unwrap_or(0);
        out.push(PortEntry { port, address, inode });
    }
    out
}

/// `/proc/net/tcp` 的地址是主机字节序（小端）的十六进制。
fn parse_ipv4_hex(hex: &str) -> Option<String> {
    if hex.len() != 8 {
        return None;
    }
    let value = u32::from_str_radix(hex, 16).ok()?;
    let bytes = value.to_ne_bytes();
    Some(format!("{}.{}.{}.{}", bytes[0], bytes[1], bytes[2], bytes[3]))
}

fn parse_ipv6_hex(hex: &str) -> Option<String> {
    if hex.len() != 32 {
        return None;
    }
    let mut words = [0u16; 8];
    for i in 0..4 {
        let chunk = &hex[i * 8..(i + 1) * 8];
        let value = u32::from_str_radix(chunk, 16).ok()?;
        let bytes = value.to_ne_bytes();
        words[i * 2] = u16::from_be_bytes([bytes[0], bytes[1]]);
        words[i * 2 + 1] = u16::from_be_bytes([bytes[2], bytes[3]]);
    }
    Some(words.iter().map(|w| format!("{w:x}")).collect::<Vec<_>>().join(":"))
}

/// inode → (pid, 进程名)，扫 `/proc/<pid>/fd` 里的 `socket:[inode]`。
fn socket_owners() -> std::collections::HashMap<u64, (u32, String)> {
    let mut map = std::collections::HashMap::new();
    let Ok(read) = fs::read_dir("/proc") else {
        return map;
    };
    for entry in read.flatten() {
        let name = entry.file_name();
        let Some(pid) = name.to_str().and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        let Ok(fds) = fs::read_dir(format!("/proc/{pid}/fd")) else {
            continue;
        };
        for fd in fds.flatten() {
            let Ok(target) = fs::read_link(fd.path()) else {
                continue;
            };
            let Some(text) = target.to_str() else {
                continue;
            };
            if let Some(inner) = text.strip_prefix("socket:[").and_then(|s| s.strip_suffix(']')) {
                if let Ok(inode) = inner.parse::<u64>() {
                    let comm = fs::read_to_string(format!("/proc/{pid}/comm"))
                        .map(|s| s.trim().to_string())
                        .unwrap_or_default();
                    map.entry(inode).or_insert((pid, comm));
                }
            }
        }
    }
    map
}

/// 监听端口列表；带词时按端口号或进程名 / 命令行过滤。
pub fn port_items(term: &str, lang: Language) -> Vec<LauncherItem> {
    let needle = fold(term.trim());
    let mut entries: Vec<PortEntry> = Vec::new();
    if let Ok(text) = fs::read_to_string("/proc/net/tcp") {
        entries.extend(parse_tcp_listen(&text, false));
    }
    if let Ok(text) = fs::read_to_string("/proc/net/tcp6") {
        entries.extend(parse_tcp_listen(&text, true));
    }
    // 去掉重复（0.0.0.0 和 :: 双栈同时监听很常见）
    entries.sort_by_key(|e| (e.port, e.inode));
    entries.dedup_by_key(|e| e.port);
    let owners = socket_owners();
    let mut items = Vec::new();
    for entry in entries {
        let owner = owners.get(&entry.inode).cloned();
        let proc_name = owner
            .as_ref()
            .map(|(_, comm)| comm.clone())
            .unwrap_or_else(|| "?".to_string());
        let pid = owner.as_ref().map(|(pid, _)| *pid).unwrap_or(0);
        let port_matches = !needle.is_empty()
            && (needle == entry.port.to_string() || entry.port.to_string().starts_with(&needle));
        let name_matches = !needle.is_empty() && fold(&proc_name).contains(&needle);
        if !needle.is_empty() && !port_matches && !name_matches {
            continue;
        }
        let title = format!(":{} · {}", entry.port, proc_name);
        let subtitle = match (&owner, lang) {
            (Some((pid, _)), Language::ZhHans) => {
                format!("pid {pid} · {} · 回车在浏览器打开", entry.address)
            }
            (Some((pid, _)), Language::En) => {
                format!("pid {pid} · {} · Enter to open in browser", entry.address)
            }
            (None, Language::ZhHans) => format!("{} · 未知进程", entry.address),
            (None, Language::En) => format!("{} · unknown process", entry.address),
        };
        let host = if entry.address == "0.0.0.0" || entry.address == "::" {
            "localhost".to_string()
        } else if entry.address.contains(':') {
            format!("[{}]", entry.address)
        } else {
            entry.address.clone()
        };
        let mut item = LauncherItem::new(Kind::Port, entry.port.to_string(), title)
            .subtitle(subtitle)
            .run(Run::OpenUrl(format!("http://{host}:{}", entry.port)))
            .with_names(&[proc_name.as_str(), &entry.port.to_string()]);
        item.payload = Some(format!("{} {pid}", entry.port));
        items.push(item);
        if items.len() >= 50 {
            break;
        }
    }
    items
}

// MARK: ip

/// `ip -j addr` 的一条地址。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IpEntry {
    pub ifname: String,
    pub local: String,
    pub family: String,
    pub prefix: u8,
}

/// 解析 `ip -j addr` 的输出。
pub fn parse_ip_addr_json(text: &str) -> Vec<IpEntry> {
    let Ok(json) = serde_json::from_str::<serde_json::Value>(text) else {
        return Vec::new();
    };
    let Some(links) = json.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for link in links {
        let ifname = link
            .get("ifname")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let Some(addrs) = link.get("addr_info").and_then(|v| v.as_array()) else {
            continue;
        };
        for addr in addrs {
            let local = addr.get("local").and_then(|v| v.as_str()).unwrap_or("");
            if local.is_empty() {
                continue;
            }
            let family = addr.get("family").and_then(|v| v.as_str()).unwrap_or("inet");
            let prefix = addr
                .get("prefixlen")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u8;
            out.push(IpEntry {
                ifname: ifname.clone(),
                local: local.to_string(),
                family: family.to_string(),
                prefix,
            });
        }
    }
    out
}

/// 本机地址（来自 `ip -j addr`）+ 公网 IP（`curl` 2 秒超时，失败就没有这行）。
pub fn ip_items(lang: Language) -> Vec<LauncherItem> {
    let mut items = Vec::new();
    let json = std::process::Command::new("ip")
        .args(["-j", "addr"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();
    let entries = parse_ip_addr_json(&json);
    // 非回环的排在前面
    let mut sorted: Vec<IpEntry> = entries;
    sorted.sort_by_key(|e| (e.ifname == "lo", e.ifname.clone(), e.local.clone()));
    for entry in sorted {
        let title = entry.local.clone();
        let subtitle = match lang {
            Language::ZhHans => format!("{} · {} · 回车复制", entry.ifname, entry.family),
            Language::En => format!("{} · {} · Enter to copy", entry.ifname, entry.family),
        };
        let mut item = LauncherItem::new(Kind::Ip, entry.local.clone(), title)
            .subtitle(subtitle)
            .run(Run::Copy(entry.local.clone()))
            .with_names(&[entry.ifname.as_str()]);
        item.payload = Some(format!("{}/{}", entry.local, entry.prefix));
        items.push(item);
    }
    if let Some(public) = public_ip() {
        let subtitle = match lang {
            Language::ZhHans => "公网 IP · 回车复制".to_string(),
            Language::En => "Public IP · Enter to copy".to_string(),
        };
        let mut item = LauncherItem::new(Kind::Ip, public.clone(), public.clone())
            .subtitle(subtitle)
            .run(Run::Copy(public.clone()))
            .with_names(&[]);
        item.names = vec!["public ip".to_string(), "公网".to_string()];
        items.insert(0, item);
    }
    items
}

fn public_ip() -> Option<String> {
    if !Path::new("/usr/bin/curl").exists() {
        return None;
    }
    let output = std::process::Command::new("curl")
        .args(["-s", "--max-time", "2", "https://ifconfig.me"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    // 简单校验像 IP（只含十六进制字符、点、冒号，长度 7–45）
    let valid = (7..=45).contains(&text.len())
        && text
            .chars()
            .all(|c| c.is_ascii_hexdigit() || c == '.' || c == ':');
    if valid {
        Some(text)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_commands_have_pinyin_and_system_group() {
        let items = fixed_items(Language::ZhHans);
        assert_eq!(items.len(), FIXED.len());
        let lock = items.iter().find(|i| i.target == "lock").unwrap();
        assert_eq!(lock.title, "锁定屏幕");
        assert_eq!(lock.group, super::super::items::Group::System);
        assert!(lock.names.contains(&"suoping".to_string()));
        assert_eq!(lock.run, Some(Run::Shell("loginctl lock-session".into())));
        let restart = items.iter().find(|i| i.target == "restart").unwrap();
        assert!(restart.confirm.is_some());
        let en = fixed_items(Language::En);
        assert_eq!(en.iter().find(|i| i.target == "lock").unwrap().title, "Lock Screen");
    }

    #[test]
    fn verb_prompts_partial() {
        let prompts = verb_prompts("ki");
        assert_eq!(prompts.len(), 1);
        assert_eq!(prompts[0].completion.as_deref(), Some("kill "));
        // 完整关键词不算提示
        assert!(verb_prompts("kill").is_empty());
        // 中文一个字也算
        assert_eq!(verb_prompts("端").len(), 1);
        assert!(verb_prompts("zzz").is_empty());
    }

    #[test]
    fn verb_items_forms() {
        let items = verb_items("kill", Language::ZhHans).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].completion.as_deref(), Some("kill "));
        let items = verb_items("杀进程", Language::ZhHans).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].completion.as_deref(), Some("kill "));
        assert!(verb_items("firefox", Language::ZhHans).is_none());
        // ip 走本机地址
        let items = verb_items("ip", Language::En).unwrap();
        assert!(!items.is_empty());
        assert!(items.iter().all(|i| i.kind == Kind::Ip));
    }

    #[test]
    fn parse_proc_net_tcp_listen() {
        let sample = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 12345 1 0000000000000000 100 0 0 10 0\n   1: 0100007F:0016 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 22222 1 0000000000000000 100 0 0 10 0\n   2: 0100007F:9999 0100007F:1F90 01 00000000:00000000 00:00000000 00000000  1000        0 33333 1 0000000000000000 100 0 0 10 0\n";
        let entries = parse_tcp_listen(sample, false);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].port, 8080);
        assert_eq!(entries[0].address, "127.0.0.1");
        assert_eq!(entries[0].inode, 12345);
        assert_eq!(entries[1].port, 22);
    }

    #[test]
    fn parses_ipv6_hex() {
        let addr = parse_ipv6_hex("00000000000000000000000001000000").unwrap();
        assert_eq!(addr, "0:0:0:0:0:0:0:1");
    }

    #[test]
    fn parse_ip_json_output() {
        let sample = r#"[{"ifindex":1,"ifname":"lo","addr_info":[{"family":"inet","local":"127.0.0.1","prefixlen":8}]},{"ifindex":2,"ifname":"wlan0","addr_info":[{"family":"inet","local":"192.168.1.5","prefixlen":24},{"family":"inet6","local":"fe80::1","prefixlen":64}]}]"#;
        let entries = parse_ip_addr_json(sample);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].ifname, "lo");
        assert_eq!(entries[0].local, "127.0.0.1");
        assert_eq!(entries[1].prefix, 24);
        assert_eq!(entries[2].family, "inet6");
    }
}
