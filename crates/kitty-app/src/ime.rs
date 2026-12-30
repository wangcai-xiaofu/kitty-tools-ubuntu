//! 输入法默认状态：窗口获得焦点时把 Fcitx5（水杉输入法）切到英文。
//!
//! 激活回调触发时 Wayland 的 text-input 焦点事件可能尚未到达 Fcitx5，
//! 所以延迟一小段时间再停用输入法，避免被随后到达的激活事件覆盖。
//! 用户仍可按 `Ctrl+Space` 临时切回中文；系统未运行 Fcitx5 时静默忽略。

use gpui::Context;
use std::process::{Command, Stdio};
use std::time::Duration;

/// 静默请求 Fcitx5 停用输入法（英文直输）。
pub fn switch_to_english() {
    let result = Command::new("fcitx5-remote")
        .arg("--check")
        .arg("-c")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    eprintln!("kittytools: 切换英文输入: {:?}", result.map(|s| s.code()));
}

/// 窗口激活后延迟切换到英文输入态。
pub fn switch_english_after_focus<T: 'static>(cx: &mut Context<T>) {
    cx.spawn(async move |_this, cx| {
        cx.background_executor()
            .timer(Duration::from_millis(150))
            .await;
        switch_to_english();
    })
    .detach();
}
