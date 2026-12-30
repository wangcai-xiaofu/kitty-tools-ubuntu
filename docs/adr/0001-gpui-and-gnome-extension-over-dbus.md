# ADR-0001：GPUI 主程序 + GNOME Shell 扩展，经 D-Bus 通信

状态：已接受（P0）

## 背景

Ubuntu 26.04 GNOME 50 Wayland 会话里，应用不能直接抓全局快捷键、不能读取任意窗口标题，也不能直接监听剪贴板。
这些能力只能由 GNOME Shell 扩展（GJS）提供；界面与业务逻辑用 Rust + GPUI 实现。

## 决定

- Rust 侧（Daemon）暴露会话总线服务 `org.kittytools.Daemon`（对象路径 `/org/kittytools/Daemon`）。
- GNOME 扩展负责注册全局快捷键，按下时调用 `TriggerAction(action, id)` 回调 Daemon。
- Daemon 在启动/需要时通过 `RegisterHotkey(action, id)` 记录扩展登记的映射（P0 仅记录）。
- 预留信号 `ClipboardChanged(kind, payload)`（P2 实现发送方），P0 只声明签名。
- 接口契约固定在 `docs/dbus-api.md`，代码常量在 `kitty-core/src/dbus.rs`，两者同步维护。
- Daemon 用请求总线名做单实例保护；扩展通过 D-Bus 服务激活文件自动拉起未运行的 Daemon。
- 扩展侧快捷键键位以 GSettings schema `org.kittytools.extension` 为唯一事实来源，Rust 的 `config.json` 不保存快捷键。

## 备选与取舍

- 扩展不走 D-Bus 而是在扩展内直接执行业务：GJS 写业务难维护，且与后续大量 Rust 代码割裂。
- Rust 侧直连 X11 抓全局快捷键：Wayland 会话不可行，且硬约束禁止。
- 用 CLI 子进程通信而不走 D-Bus：无服务激活、无信号，扩展与 Daemon 生命周期难协同。

## 后果

- Daemon 与扩展可各自独立重启；快捷键触发时若 Daemon 未运行会被 D-Bus 自动激活。
- 需要同时维护扩展与 Daemon 两侧对契约的理解，靠 `docs/dbus-api.md` 约束。
