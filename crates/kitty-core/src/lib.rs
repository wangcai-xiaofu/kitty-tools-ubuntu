//! kitty-core：kitty-tools Ubuntu 版核心库。
//!
//! 职责：配置读写、数据目录路径、i18n 词典、D-Bus 接口契约常量、
//! 各功能模块（P0 占位，后续阶段逐步实现；P1 启动器、P2 剪贴板已实现）。

pub mod config;
pub mod dbus;
pub mod hotkeys;
pub mod i18n;
pub mod storage;

/// 功能模块占位：每个模块对应一个后续阶段，P0 仅保留模块声明。
pub mod app {}
pub mod annotate;
pub mod clipboard;
pub mod launcher;
pub mod recording {}
pub mod screenshot;
pub mod settings {}
pub mod translate;
