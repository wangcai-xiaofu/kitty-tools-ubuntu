//! kittytools 主程序入口。
//!
//! 子命令：
//! - `kittytools`（默认）/ `kittytools daemon`：常驻进程（托盘 + D-Bus 服务 + 骨架窗口）
//! - `kittytools autostart on|off`：写/删用户级 autostart 文件并同步 config
//! - `kittytools install-extension`：复制 GNOME 扩展到用户目录、启用并写用户级 D-Bus 激活服务
//! - `kittytools version`：打印版本
//! - `kittytools help`：用法

use kitty_app::{autostart, daemon, ext_install};
use kitty_core::dbus;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("daemon");
    match cmd {
        "daemon" => {
            if let Err(e) = daemon::run() {
                eprintln!("kittytools daemon: {e}");
                std::process::exit(1);
            }
        }
        "autostart" => match args.get(1).map(String::as_str) {
            Some("on") => match autostart::enable() {
                Ok(()) => println!("autostart: on"),
                Err(e) => {
                    eprintln!("autostart on: {e}");
                    std::process::exit(1);
                }
            },
            Some("off") => match autostart::disable() {
                Ok(()) => println!("autostart: off"),
                Err(e) => {
                    eprintln!("autostart off: {e}");
                    std::process::exit(1);
                }
            },
            _ => {
                eprintln!("用法: kittytools autostart on|off");
                std::process::exit(2);
            }
        },
        "install-extension" => match ext_install::install() {
            Ok(msg) => println!("{msg}"),
            Err(e) => {
                eprintln!("install-extension: {e}");
                std::process::exit(1);
            }
        },
        "version" => println!("{}", dbus::VERSION),
        "help" | "--help" | "-h" => print_usage(),
        other => {
            eprintln!("未知子命令: {other}");
            print_usage();
            std::process::exit(2);
        }
    }
}

fn print_usage() {
    println!(
        "kittytools {}\n\n用法:\n  kittytools [daemon]          常驻进程（默认）\n  kittytools autostart on|off  开关开机自启\n  kittytools install-extension 安装并启用 GNOME 扩展（含 D-Bus 激活服务）\n  kittytools version           打印版本\n  kittytools help              显示本帮助",
        dbus::VERSION
    );
}
