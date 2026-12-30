# D-Bus 接口契约

本文件是 kitty-tools Ubuntu 版对外接口的**唯一契约来源**；代码镜像见
`crates/kitty-core/src/dbus.rs`。改接口先改这里，再改代码与扩展。

## 命名

| 项 | 值 |
|---|---|
| 总线 | 会话总线（session bus） |
| 服务名 | `org.kittytools.Daemon` |
| 对象路径 | `/org/kittytools/Daemon` |
| 接口名 | `org.kittytools.Daemon` |
| 服务激活文件 | `/usr/share/dbus-1/services/org.kittytools.Daemon.service`（`Exec=/usr/bin/kittytools`）；用户级覆盖：`~/.local/share/dbus-1/services/org.kittytools.Daemon.service`（`kittytools install-extension` 写入，Exec 为当前可执行文件绝对路径） |

**单实例**：Daemon 启动时先 `RequestName("org.kittytools.Daemon")`。名字已被占用（`NameTaken`）
说明已有实例，打印提示后退出，不再做额外锁文件。

**服务激活**：扩展调方法时如果 Daemon 未运行，总线按服务文件拉起
`kittytools daemon`，无需扩展自己 `StartServiceByName`。用户级（未经 deb 安装、
直接跑仓库二进制）时必须先执行一次 `kittytools install-extension` 生成服务文件，
否则调用会失败（扩展侧仅 `console.debug` 日志，不会报错）。

## 方法

| 方法 | 签名 | 返回 | 说明 |
|---|---|---|---|
| `Ping` | `Ping() -> s` | 版本号字符串（如 `0.1.0`） | 探活与版本查询 |
| `RegisterHotkey` | `RegisterHotkey(action: s, id: s) -> b` | 恒为 `true` | 登记一个热键；**幂等**（相同 `action`+`id` 只记一次） |
| `TriggerAction` | `TriggerAction(action: s, id: s)` | 无返回 | 快捷键/托盘触发一个动作，由 Daemon 转发给 UI 线程 |
| `RecordClipboard` | `RecordClipboard(kind: s, payload: s, source: s, title: s)` | 无返回 | 扩展在剪贴板变化时上报内容：`kind` 为 `text` 或 `image`（`payload` 为 PNG 的 base64）；`source`/`title` 为来源窗口 app_id 与标题（尽力而为，可为空）。Daemon 侧做隐私过滤、去重与持久化 |
| `TranslateText` | `TranslateText(text: s)` | 无返回 | 打开翻译浮窗并翻译 `text`；空串表示打开输入翻译（P3） |
| `FrozenCapture` | `FrozenCapture(kind: s, session: s, path: s, width: i, height: i)` | 无返回 | 扩展抓到整屏冻结帧：`kind` 为 `screen`、`long` 或 `ocr`，`path` 为临时 PNG；Daemon 打开全屏自绘选区，用完删除（P4） |
| `CaptureFailed` | `CaptureFailed(kind: s, message: s)` | 无返回 | 扩展抓冻结帧/长截图失败时上报原因，Daemon 弹系统通知（P4） |
| `LongScreenshotFrame` | `LongScreenshotFrame(session: s, path: s, width: i, height: i)` | 无返回 | 长截图的单帧：扩展已把选区部分裁剪成 PNG（`path`），Daemon 读完即删并送拼接（P4） |
| `LongScreenshotFinish` | `LongScreenshotFinish(session: s)` | 无返回 | 结束长截图并保存拼接结果（P4） |
| `LongScreenshotCancel` | `LongScreenshotCancel(session: s)` | 无返回 | 取消长截图，不落盘（P4） |

### `action` 取值

| 值 | 含义 | P0 行为 |
|---|---|---|
| `launcher` | 呼出启动器 | 无界面时仅日志；P0 暂按打开骨架窗口处理 |
| `open-window` | 打开设置页 | 打开设置窗口（已打开则激活；不再有主窗口） |
| `clipboard` | 呼出剪贴板与片段面板（P2） | 切换剪贴板面板显示 |
| `translate` | 打开翻译浮窗（P3） | 空文本打开输入翻译（带文本走 `TranslateText`） |
| `screenshot` | 交互式截图（P4） | 优先调用扩展私有对象 `StartCapture("screen")` 抓冻结帧并打开自绘选区；扩展不可用时回退 `org.freedesktop.portal.Screenshot(interactive=true)`。保存到配置目录并自动打开标注编辑器 |
| `screenshot-history` | 切换截图历史面板（P4） | 显示/关闭截图历史浮窗（面板内 `Ctrl+E` 重新编辑、`Ctrl+Shift+O` OCR） |
| `ocr` | 交互式 OCR（选区识别文字） | 调用扩展私有对象 `StartCapture("ocr")` 抓冻结帧并打开自绘选区；确认后裁剪选区并打开 OCR 结果窗，不保存图片、不写截图历史 |
| `quit` | 退出常驻进程 | 结束主循环并退出 |
| 其它 | 未实现 | **不报错**，只打印日志（向前兼容） |

截图 / 长截图保存成功后会**自动打开标注编辑器**（进程内事件 `OpenAnnotate`），
标注编辑器工具栏的「识别文字」「钉图」分别产生 `OpenOcrWindow` / `OpenPin` 事件；
OCR 快捷键选区确认后产生 `OpenOcrFrame`（内存裁剪图）；这些都是 daemon 内部事件，
不新增 D-Bus 方法。详见 `docs/adr/0009-annotation-ocr-pin.md`。

### `id` 取值

热键实例标识，缺省为 `default`。扩展传 GSettings key 名（`hotkey-launcher`、
`hotkey-clipboard`、`hotkey-translate`、`hotkey-translate-panel`、`hotkey-screenshot`、`hotkey-long-screenshot`、`hotkey-ocr`），
与 `RegisterHotkey` 登记的 `id` 一致。

快捷键键位本身**不在 D-Bus 里传**也不存 `config.json`：唯一事实来源是扩展的
GSettings schema（`org.kittytools.extension`）。默认值：`Super+Space`（启动器）、
`Super+Shift+V`（剪贴板；避开 GNOME 内置的 `Super+V` 通知托盘）、`Super+Shift+T`（翻译选中文字）、
`Super+Shift+I`（翻译浮窗）、`Super+Shift+S`（截图）、`Super+Shift+L`（长截图）、`Super+Shift+O`（OCR）。设置页里录制快捷键会直接写入
GSettings 并即时生效，无需重新登录。

### 截图流程（扩展 ↔ Daemon）

`hotkey-screenshot` / `hotkey-long-screenshot` / `hotkey-ocr` 与启动器「截图」都走自定义选区：

1. 扩展用 `Shell.Screenshot.screenshot_stage_to_content` 抓整屏冻结帧，写临时 PNG，
   调 `FrozenCapture(kind, session, path, width, height)`；
2. Daemon 打开全屏自绘选区（拖动选框，松开即确认；单击选整屏；`Esc` 取消）：
   - `kind=screen`：裁剪冻结图 → 保存 / 历史 / 剪贴板 / 系统通知 → 自动打开标注编辑器；
   - `kind=long`：Daemon 直接关闭冻结选区窗口，并回调扩展私有对象的
     `StartLongShot(session, x, y, w, h, imgW, imgH)`（坐标为冻结图像素）；
3. 扩展按 ~900ms 间隔抓整屏并裁剪出选区部分，逐帧调 `LongScreenshotFrame`；
   再次按 `Super+Shift+L` 调 `LongScreenshotFinish`（超过 120s 自动结束），
   取消调 `LongScreenshotCancel`。Daemon 按重叠拼接并落盘。
   - `kind=ocr`：裁剪冻结图（不保存文件/不写历史）→ 打开 OCR 结果窗（识别选区文字）；

长截图不是热键 action：`hotkey-long-screenshot` 触发时扩展直接进入上述冻结帧流程
（因为 `Shell.Screenshot` 只能在扩展进程内用）。

### 扩展私有对象（daemon → 扩展回调）

扩展启用时在会话总线导出：

| 项 | 值 |
|---|---|
| 总线名 | `org.kittytools.Extension` |
| 对象路径 | `/org/kittytools/Extension` |
| 接口名 | `org.kittytools.Extension` |

| 方法 | 签名 | 说明 |
|---|---|---|
| `StartCapture` | `StartCapture(kind: s)` | 抓整屏冻结帧并调 `FrozenCapture`；`kind` 为 `screen`、`long` 或 `ocr` |
| `StartLongShot` | `StartLongShot(session: s, x: i, y: i, width: i, height: i, image_width: i, image_height: i)` | 开始按固定选区连续抓帧；选区小于 40×40 像素时返回 D-Bus 错误 |
| `CancelLongShot` | `CancelLongShot(session: s)` | 结束并丢弃指定长截图会话（不再上报帧） |

## 信号

| 信号 | 签名 | 说明 |
|---|---|---|
| `ClipboardChanged` | `ClipboardChanged(kind: s, payload: s)` | 预留（当前采集经 `RecordClipboard` 方法上报，未发此信号） |

## 托盘对象（同属对外接口）

| 对象路径 | 接口 | 说明 |
|---|---|---|
| `/org/kittytools/StatusNotifierItem` | `org.kde.StatusNotifierItem` | `Id=kittytools`、`IconName=kittytools`（hicolor 主题）、`IconPixmap` 32×32 品牌色兜底、`Menu=/org/kittytools/Menu` |
| `/org/kittytools/Menu` | `com.canonical.dbusmenu` | 版本 3；`GetLayout` / `GetGroupProperties` / `GetProperty` / `Event` / `AboutToShow` |

菜单项：

| id | 内容 | 状态 |
|---|---|---|
| `0` | 根节点 | — |
| `1` | `版本 0.1.0` | 禁用（仅展示） |
| `3` | 分隔符 | — |
| `2` | `退出` / `Quit` | 可点，发 `quit` 事件 |

Daemon 启动时向 `org.kde.StatusNotifierWatcher` 的 `/StatusNotifierWatcher` 调
`RegisterStatusNotifierItem`。GNOME 50 默认没有 watcher（需用户启用
AppIndicator 扩展），注册失败只打印提示，不影响其余功能。

## 兼容性规则

- 方法、信号**只增不改**：不删方法、不改已有参数顺序与类型、不改返回类型。
- 新增 `action` 用 kebab-case 字符串；旧 Daemon 遇到未知 action 必须静默忽略。
- 信号新增字段时只能追加到末尾。

## 扩展侧调用示例（GJS）

```js
Gio.DBus.session.call(
  'org.kittytools.Daemon',
  '/org/kittytools/Daemon',
  'org.kittytools.Daemon',
  'TriggerAction',
  new GLib.Variant('(ss)', ['launcher', 'hotkey-launcher']),
  null,
  Gio.DBusCallFlags.NONE,
  -1,
  null,
  null,
);
```
