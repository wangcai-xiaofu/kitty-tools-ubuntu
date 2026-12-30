# ADR-0005：剪贴板历史用 SQLite，采集走 GNOME 扩展，写回用 wl-copy

- 状态：已采纳
- 日期：2026-12-25
- 相关：ADR-0001、ADR-0002、ADR-0004

## 背景

P2 需要保存剪贴板历史（文本与图片）和片段，并在面板里做去重、搜索、收藏、
置顶、删除、按天清理。P0 的 ADR-0002 为了轻量没有引入数据库；PLAN.md 的 P2
明确要求「Rust 存历史（SQLite）」。macOS 参考实现也使用 SQLite/SwiftData。

## 决策

1. **剪贴板用 SQLite（`rusqlite = "0.44"`）**：
   - 数据库：`~/.config/kittytools/clipboard.db`（遵循 `$XDG_CONFIG_HOME`）。
   - `PRAGMA user_version = 1` 作为 schema 版本；后续结构变化按版本迁移。
   - 表：`clips`（文本或图片元信息、来源、时间、收藏、置顶、备注）与
     `snippets`（名称、正文、时间）；查询按 `copied_at`/`pinned_at` 排序，
     文本搜索用 `LIKE` 过滤（数据量小，暂不引入 FTS）。
   - 图片文件落在 `~/.config/kittytools/clipboard/images/<hash>.png`，数据库只存
     路径元信息（宽高、字节数、FNV-1a hash）；清理条目时同步删除文件。
   - 只把剪贴板放进 SQLite；启动器使用记录与汇率缓存继续用 JSON（见 ADR-0004）。
   - 直接动态链接系统 `libsqlite3.so.0`，deb 增加 `Depends: libsqlite3-0`。

2. **采集走 GNOME Shell 扩展**：
   - 扩展监听 `Meta.Selection` 的 `owner-changed`（`SELECTION_CLIPBOARD`），
     做 40ms 防抖后用 `St.Clipboard.get_mimetypes/get_content/get_text` 读取内容。
   - 图片编码为 PNG base64，上限 16 MB；文本直接上报；来源取焦点窗口的
     `app_id` 与标题（尽力而为，可能为空）。
   - 经 D-Bus `RecordClipboard(kind, payload, source, title)` 交给 Daemon；
     Daemon 做隐私过滤、去重（重复内容挪到最前，保留收藏/置顶状态）和持久化。
   - 扩展未启用时无实时捕获；Daemon 仍可通过 D-Bus 上报和面板手动使用。

3. **隐私过滤是纯函数，带单测**：
   - 默认排除密码管理器（KeePassXC、Bitwarden、1Password、Seahorse、GNOME
     Passwords、Enpass、LastPass、Dashlane、Proton Pass、KeeWeb），按 app_id
     精确匹配 + 标题关键词启发式；不再用包名后缀（曾因 `.desktop` 误伤标题
     含 Desktop 的普通窗口）。
   - 敏感内容扫描：银行卡号（Luhn）、`sk-`/常见前缀密钥、Bearer token、
     私钥块、JWT；命中则跳过入库。

4. **片段**：支持 `{date}`、`{time}`、`{datetime}`、`{uuid}`、`{cursor}`、
   `{input}`、`{input:名称}`；未知 `{…}` 原样保留。占位符输入有值时
   `{input}` 按顺序取输入，超出范围保持原样。

5. **面板与交互**：复用 P1 浮窗风格（宽 720、行高 52、最多 7 行），Tab 切换
   全部/收藏/片段；`Ctrl+D` 收藏、`Ctrl+P` 置顶、`Del` 删除、`Ctrl+N` 新建片段、
   `Ctrl+E` 编辑片段（仅片段范围）。图片条目用 GPUI `img()` 渲染 40×40 真实
   缩略图（`ObjectFit::Contain`），缺失时显示占位。

6. **写回与自我写回抑制**：
   - 回车写回使用 `wl-copy`（`--type text/plain` 或 `image/png`），随后关闭面板并
     `notify-send` 提示「已复制，按 Ctrl+V 粘贴」。
   - 写入前记录 `suppress_own_write(kind, payload_hash, now)`；5 秒内收到同
     hash 的 `RecordClipboard` 返回 `Skipped("own-write")`，避免面板写回被扩展
     重新采集。
   - **不做 XDG RemoteDesktop portal 注入 Ctrl+V**：Wayland 下 portal 无法可靠
     向任意原 App 注入键盘事件，保留「写剪贴板 + 提示」；记为已知限制。

7. **默认快捷键 `<Super><Shift>V`**：GNOME 50 内置 `Super+V` 是通知托盘
   （`org.gnome.shell.keybindings toggle-message-tray`），为避冲突默认改用
   `Super+Shift+V`；用户可在 GSettings 中修改。

8. **保留策略**：`clipboard.retentionDays` 默认 30 天（0 = 永久）；收藏与片段
   永不自动清理；启动时和面板打开时执行一次清理。

## 备选与取舍

- **继续用 JSON**：无法方便地做按条件搜索、去重、分页和版本迁移，图片元信息
  也膨胀；SQLite 是 PLAN 的选择。
- **`bundled` 特性内嵌 SQLite**：产物体积更大、编译更慢；Ubuntu 26.04 默认带
  `libsqlite3-0`，动态链接即可，代价是 deb 多一个依赖。
- **从 Rust 直接监听 Wayland data device**：GPUI 未暴露剪贴板监听，且全局监听
  需要 compositor 权限；复用现有扩展和 D-Bus 契约最简单。
- **RemoteDesktop portal 注入粘贴**：需要用户提前授权并处理焦点，失败路径复杂，
  此阶段不做。

## 后果

- `clipboard.db` 结构变化必须递增 `user_version` 并写迁移；图片路径随用户配置
  目录走。
- 实时采集依赖 GNOME 扩展启用；扩展代码更新在当前 Wayland 会话中无法热重载，
  需要重新登录会话。
- 写回依赖 `wl-copy` 与 `notify-send`（`wl-clipboard`、`libnotify-bin`，deb
  Recommends）；缺失时面板显示写入失败。
- 默认快捷键与 GNOME 内置 `Super+V` 不冲突；若用户手动改成 `Super+V`，可能与
  通知托盘同时响应。
