# ADR-0008：截图与长截图（P4）

- 日期：2026-12-28
- 状态：已采纳
- 相关：PLAN.md P4、`docs/dbus-api.md`、ADR-0001（GPUI + 扩展）、ADR-0002（config.json）

## 背景

P4 范围（用户确认）：只做「普通截图 + 截图历史」和「长截图」，不做 OCR、钉图、标注。
同时用户要求：**截图文件的保存目录可以配置**。

平台约束（GNOME 50 Wayland）：

- 不能直连 X11 / 屏幕缓冲区；截图只能走 XDG portal 或 GNOME Shell 内部 API。
- GNOME 50 的 portal 没有 `InteractiveScreenshot`，`Screenshot(interactive=true)` 会弹
  GNOME 自己的选区界面，并把结果 PNG 写到 `~/Pictures` 下的临时文件，返回 `file://` URI。
- `org.gnome.Shell.Screenshot` 的公开 D-Bus 接口受保护（非 unsafe 模式返回
  `AccessDenied: Screenshot is not allowed`），所以**不能**在 daemon 里做滚动抓帧。

## 决策

### 1. PNG 编解码用 `png 0.18`（不引入新 crate）

`Cargo.lock` 已经因为 `gpui → image` 传递依赖锁定了 `png 0.18.1`；给 `kitty-core`
加一行 `png = "0.18"` 不会下载任何新 crate。拒绝 Indexed 调色板（GNOME 截图都是
8 位 RGB/RGBA），解码统一归一为 8 位 RGBA（`Transformations::normalize_to_color8`）。

### 2. 普通截图：portal 选区 + 搬运 + 写历史 + 复制到剪贴板

- 触发：快捷键 `Super+Shift+S` / 启动器条目 / `TriggerAction("screenshot")`。
- daemon 在后台线程调 `org.freedesktop.portal.Screenshot.Screenshot(interactive=true)`，
  用户取消（`Response=1`）静默退出。
- portal 返回的 PNG 被**复制**进用户配置的保存目录（默认 `~/Pictures/KittyTools`），
  文件名 `Screenshot-YYYYMMDD-HHMMSS.png`（冲突时加 `-2`…），原 portal 临时文件删除。
- 写 `screenshots.db` 一条记录、生成 40×40 缩略图、`notify-send` 提示、
  `wl-copy --type image/png` 写入剪贴板（方便立刻 Ctrl+V）。

对「目录可配置」的处理有两种可能的架构：

- 方案 A：整库（SQLite + 缩略图 + PNG）都跟着保存目录走。
- 方案 B：**PNG 原图**存用户目录，**历史库 `screenshots.db` 与缩略图**仍放
  `~/.config/kittytools/`。

选方案 B：用户改保存目录后历史不丢（换目录仍能看到旧截图——记录里存了绝对路径），
也符合 XDG（配置在 `~/.config`、用户文档在 `~/Pictures`）。代价是旧截图被用户手动
移走后历史记录会显示「文件已不存在」。

### 3. 长截图：扩展抓帧 + daemon 拼接

- 快捷键 `Super+Shift+L` 触发时**扩展自己**开始一个会话（不再经 `TriggerAction`）：
  - 每 ~900ms 用 `win.get_compositor_private().paint_to_content(null)` 拿窗口纹理，
    `Shell.Screenshot.composite_to_stream(...)` 编成 PNG 字节，写到
    `$XDG_RUNTIME_DIR/kittytools/longshot/<session>/frame-N.png`；
  - 每帧调 `LongScreenshotFrame(session, path, width, height)`；
  - 再次按快捷键 / 焦点切走 / 窗口关闭 / 超过 120 秒 → `LongScreenshotFinish`；
    扩展被禁用时 `LongScreenshotCancel`。
- daemon 的 [`LongShotBroker`](../../crates/kitty-app/src/screenshot_ui.rs) 把帧交给后台
  拼接线程，不阻塞 UI 主循环；帧文件读后即删，结束后删会话目录。
- 拼接算法（`crates/kitty-core/src/screenshot/image.rs` 的 `Stitcher`）：
  - 只比较每行最左 `width - 24` px（`DEFAULT_IGNORE_RIGHT=24`，忽略右侧滚动条）；
  - 逐行算 FNV-1a 64 位哈希，哈希命中的候选再逐字节确认；
  - 从上一次结果的末尾向下**最大重叠优先**，最小重叠 `MIN_OVERLAP=40` 行；
  - 完全重复（重叠 = 帧高）丢弃；宽度变了丢弃；总高超过 `MAX_TOTAL_HEIGHT=20000` 停止追加；
  - 结束后 `finish()` 给出拼好的 `Frame`，同样走「保存 + 历史 + 缩略图 + 剪贴板」。

依赖 Shell 内部 API（`paint_to_content` / `composite_to_stream`），GNOME 大版本升级
可能失效；选择它是因为公开 D-Bus 路径在 GNOME 50 下被拒绝，且 portal 只能整屏选区、
无法「同一窗口连续抓帧」。

### 4. 配置与快捷键

- `config.json` 新增 `screenshot: { saveDir: "" }`（camelCase，空 = 默认目录；
  支持 `~/` 展开；相对路径报错）。保存前用探针文件验证可写（`.kittytools-write-test-<pid>`），
  失败则回退默认目录并在通知文案里说明（`screenshot.saved_fallback`）。
- 设置页新增「截图」分页：两个快捷键录制行（`hotkey-screenshot`、
  `hotkey-long-screenshot`，GSettings schema 新增同名的 `type="as"` 键，默认
  `<Super><Shift>s` / `<Super><Shift>l`）、保存目录输入框、「选择目录…」
  （portal `FileChooser.OpenFile(directory=true)`）、「应用」、「恢复默认」。
- 扩展 `metadata.json` version 3 → 4（GNOME 50 不支持 `ReloadExtension`，提升版本号可让
  用户重新登录后生效，也方便区分新旧扩展）。

### 5. 截图历史面板

与剪贴板 / 翻译面板同款浅色浮窗（全屏透明覆盖层、搜索框、列表、底部提示），
`app_id = kittytools-screenshot`，键盘上下文 `Screenshot`：

- ↑↓ 选择（每页 7 行滚动）；回车复制图片到剪贴板并关闭；Ctrl+O `xdg-open` 打开；
  Delete 删除（删库记录 + 缩略图，不删原图文件）；Esc 关闭；点击行 = 复制并关闭。
- 搜索匹配文件名 / 路径 / 来源（`LIKE` 转义 `%` `_` `\`），空查询按时间倒序最多 300 条。
- 历史库 `screenshots` 表最多保留 500 条（超出删最旧记录与缩略图）。

## 后果

- 新增 `crates/kitty-core/src/screenshot/{mod.rs, image.rs, store.rs}`、
  `crates/kitty-app/src/{portal.rs, screenshot_ui.rs}`；`kitty-core` 加 `png = "0.18"`。
- D-Bus 新增三个长截图方法（见 `docs/dbus-api.md`），旧 Daemon 未知方法只报错不回退。
- 扩展抓帧依赖 Shell 内部 API；若未来 GNOME 移除 `paint_to_content`，长截图需要改为
  portal Screencast 流（复杂度显著上升）。

> 后续修订（2026-12-28）：截图与长截图已改为自绘冻结屏选区 + 固定选区长截图，
> 见 `0010-custom-region-selector.md`。总高上限提高到 30000px。
