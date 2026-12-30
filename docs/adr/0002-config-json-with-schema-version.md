# ADR-0002：配置用 JSON + schemaVersion

状态：已接受（P0）

## 背景

参考仓库（macOS 版）的偏好设置分散在 `UserDefaults` 与若干 JSON 结构中，P6 要做导入导出与同步。
Ubuntu 版需要一个简单、可读、可版本化的配置格式，且不引入数据库依赖（P0）。

## 决定

- 配置放 `~/.config/kittytools/config.json`（遵循 `$XDG_CONFIG_HOME`），键名 camelCase。
- 顶层带 `schemaVersion`，当前为 `1`；读取时版本不符或 JSON 损坏则把原文件改名为 `.bak` 并回退默认值。
- 写入为原子操作：先写 `.tmp` 再 `rename`。
- 字段缺省时用默认值补齐（`#[serde(default)]`），未知字段忽略（向前兼容）。
- 导出/导入就是同一个 JSON 结构，P6 的备份格式在此基础上扩展。
- 只放 P0 需要的字段（`language`、`appearance`、`autostart`），快捷键不进配置文件。

## 备选与取舍

- 用 TOML：语义差不多，但参考仓库的导入导出都用 JSON，互通成本更低。
- 用 SQLite 存配置：P0 过重；P2 的剪贴板历史再用 SQLite。
- 不做 schemaVersion：后续改结构只能靠猜或另写探测逻辑。

## 后果

- 每次破坏性结构变化都要递增 `schemaVersion` 并写迁移函数。
- 导出文件可以跨机器/未来与 macOS 版对照，但仍需按字段做映射。
