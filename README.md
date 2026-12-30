# Kitty Tools（Ubuntu 版）

Linux 效率工具箱的 Ubuntu 26.04 / GNOME 50 Wayland 复刻版。已完成 **P0 骨架**
（常驻进程、托盘、D-Bus 服务、GNOME Shell 扩展快捷键、配置/i18n、deb 打包、
Wayland 可行性验证）、**P1 启动器**（应用/文件/计算/系统/脚本/网页搜索、使用
频率排序）、**P2 剪贴板与片段**（扩展监听、SQLite 历史、搜索/收藏/置顶/删除、
片段占位符、图片缩略图、隐私过滤）、**设置页**（从启动器进入，含快捷键按键
录制）、**P3 翻译**（中英双语精简版，免费多服务并发/流式、历史 SQLite、导出
CSV/TSV）以及 **P4 截图**（选区截图、长截图、标注编辑器、OCR、自动打码、钉图、
截图历史）；录屏录音与插件尚未实现。

项目仓库：<https://github.com/wangcai-xiaofu/kitty-tools-ubuntu>

## 项目来源与致谢

本项目是 **Kitty Tools** 的 Ubuntu / GNOME Wayland 复刻版，参考了原项目
[Kitty Tools](https://github.com/YyAdnBug/kitty-tools)（macOS 版，Swift 实现）的
代码、界面设计、交互方式、功能行为与文案，使用 Rust + GPUI 和 GJS 重写。

原项目采用 MIT License，Copyright (c) 2026 YyAdnBug；本项目同样采用 MIT License
（见 [LICENSE](LICENSE)），并保留原项目的版权声明。本项目与原作者及原项目无
官方关联。

## 目录结构

```
crates/
  kitty-core/          # 无 UI 依赖的核心库：config / i18n / storage / dbus 契约 / hotkeys
    src/clipboard/     # 剪贴板：SQLite 存储、隐私过滤、片段占位符、base64
    src/translate/     # 翻译：语言/检测、错误模型、curl 传输、三家服务、缓存、历史库
    src/launcher/      # 启动器索引与命令实现
  kitty-app/           # 主程序 kittytools + 两个探针二进制
    src/daemon.rs      # 常驻进程（D-Bus 服务 + 托盘 + 主循环）
    src/dbus_server.rs # org.kittytools.Daemon 接口
    src/sni.rs         # StatusNotifierItem 托盘 + dbusmenu
    src/ui.rs          # GPUI 主线程：设置/启动器/剪贴板窗口管理
    src/launcher_ui.rs # 启动器面板（输入/IME、分组列表、键盘导航、执行动作）
    src/clipboard_ui.rs # 剪贴板面板（历史/片段列表、边界输入框、编辑/占位符输入）
    src/settings_ui.rs # 设置窗口（通用/启动器/剪贴板/翻译/关于，快捷键按键录制）
    src/translate_ui.rs # 翻译浮窗（语言胶囊、多服务流式卡片、历史/搜索/导出）
    src/autostart.rs   # 开机自启
    src/ext_install.rs # 安装并启用 GNOME 扩展
    src/bin/wayland_probe.rs  # 覆盖层 + 键盘探针
    src/bin/portal_probe.rs   # Screenshot / ScreenCast portal 探针
extension/kittytools@kitty.tools/  # GNOME Shell 扩展（GJS + GSettings schema）
packaging/                          # .deb 打包脚本与 desktop / D-Bus service 文件
docs/                               # 接口契约、Wayland 可行性验证、ADR
GLOSSARY.md                         # 术语表
```

## 构建

要求：Rust stable ≥ 1.101（gpui 0.3 的宏用了 1.98 上还未稳定的标准库 API；
本项目在 1.101.0 上验证）、`dpkg-deb`、`glib-compile-schemas`、
`desktop-file-validate`。构建 GPUI 需要以下系统库（Ubuntu 包名）：

```
libdbus-1-dev libwayland-dev libxkbcommon-dev libfontconfig-dev libfreetype-dev libsqlite3-dev
```

```bash
cargo build --release
cargo test
dbus-run-session -- cargo test --workspace   # 包含 D-Bus 集成测试
```

`cargo build` 会产出三个二进制：`kittytools`、`wayland-probe`、`portal-probe`。

说明：

- 本阶段只启用 GPUI 的 Wayland 后端（`gpui_platform` 的 `wayland` feature）。要
  启用 X11 后端，在 `crates/kitty-app/Cargo.toml` 的 features 里加上 `"x11"`，
  并安装 `libxkbcommon-x11-dev`。
- 运行时需要 `libvulkan1`（已装，含 lavapipe 软件渲染）；wgpu 运行时动态加载
  vulkan，编译期缺 `libvulkan-dev` 不影响构建。

## 运行

```bash
kittytools [daemon]          # 常驻进程（默认子命令）：D-Bus 服务 + 托盘 + 骨架窗口
kittytools autostart on|off  # 开/关开机自启（写 ~/.config/autostart/kittytools.desktop）
kittytools install-extension # 复制扩展到 ~/.local/share/gnome-shell/extensions、启用，并写用户级 D-Bus 激活服务
kittytools version
kittytools help
```

没有图形会话（`WAYLAND_DISPLAY` 与 `DISPLAY` 都未设置）时，`kittytools daemon`
以无界面模式运行，仍提供 D-Bus 服务，便于 tty 下测试。

### 探针

```bash
cargo run --bin wayland-probe            # 全屏无边框覆盖层 + ESC 退出（需图形会话）
cargo run --bin portal-probe -- info     # 检查 portal 是否在线与版本
cargo run --bin portal-probe -- screenshot  # 交互截图（Screenshot(interactive=true)，会弹系统截图 UI）
cargo run --bin portal-probe -- screencast  # 创建 ScreenCast 会话选整屏并打印流信息
```

## 打包与安装

```bash
bash packaging/build-deb.sh            # 只构建，产物 dist/kittytools_0.1.0_amd64.deb
bash packaging/build-deb.sh --install  # 构建并 sudo dpkg -i
```

deb 安装内容：

| 路径 | 内容 |
|---|---|
| `/usr/bin/kittytools` | 主程序 |
| `/usr/share/applications/kittytools.desktop` | 应用菜单项 |
| `/etc/xdg/autostart/kittytools.desktop` | 登录后自启 |
| `/usr/share/dbus-1/services/org.kittytools.Daemon.service` | D-Bus 按需拉起常驻进程 |
| `/usr/share/gnome-shell/extensions/kittytools@kitty.tools/` | GNOME 扩展（含预编译 schema） |
| `/usr/share/icons/hicolor/{48x48,64x64}/apps/kittytools.png` | 应用/托盘图标 |

安装后的步骤：

```bash
kittytools install-extension      # 复制扩展到用户目录、enable，并写 ~/.local/share/dbus-1/services/org.kittytools.Daemon.service
# 或者：重新登录 GNOME 会话后
gnome-extensions enable kittytools@kitty.tools
```

默认快捷键（GSettings schema `org.kittytools.extension`）：

| 快捷键 | 动作 |
|---|---|
| `Super+Space` | `launcher`（呼出/收起启动器面板） |
| `Super+Shift+V` | `clipboard`（呼出/收起剪贴板与片段面板） |
| `Super+Shift+T` | `translate`（取主选区/剪贴板文本并打开翻译浮窗） |
| `Super+Shift+I` | `translate-panel`（直接打开翻译浮窗做输入翻译） |
| `Super+Shift+S` | `screenshot`（选区截图并打开标注编辑器） |
| `Super+Shift+L` | `long-screenshot`（选区后滚动拼接长截图，再按一次结束） |
| `Super+Shift+O` | `ocr`（选区后直接识别文字） |

快捷键可在设置页的「通用」页直接点击输入框后按组合键录制，录制成功即写入
`org.kittytools.extension` 并生效。`open-window` 动作仍保留在 D-Bus 契约中，
现在的语义是打开设置窗口；启动器中的「Kitty Tools 设置」条目也进入设置页。

## 启动器（P1）

`Super+Space` 呼出屏幕上方居中的浮窗（全屏透明覆盖层上的 720 宽面板，高度随结果
自适应，最多 8 行）：

| 操作 | 说明 |
|---|---|
| 输入 | 应用名 / 拼音全拼 / 首字母（`wx` → 微信），支持中文 IME |
| `↑` `↓` | 选择条目 |
| `Enter` | 执行；计算/换算/网络命令复制结果；危险操作需再按一次确认 |
| `Esc` | 关闭；失焦也自动关闭 |
| `Tab` / `Shift+Tab` | 路径模式下进入目录 / 返回上级；计算条目写回结果 |
| `Ctrl+D` | 收藏/取消收藏当前条目（最多 8 个，空查询时置顶） |
| 点击 | 选中条目；点面板外空白关闭 |

内置能力：

- **应用**：扫描 XDG `.desktop`（系统 + 用户），按拼音/首字母/英文名匹配。
- **书签**：读取 Chromium 系浏览器（Helium / Chromium / Chrome / Brave / Edge）各配置的
  `Bookmarks` 与 `AccountBookmarks`，按标题、拼音或网址（去掉协议和参数）直接搜索，
  回车用默认浏览器打开。
- **路径**：输入 `/` 或 `~/` 即进入目录浏览，文件夹在前，Tab 逐层进入。
- **计算换算**：四则、百分比（`200*15%`）、乘方、常用函数、单位换算、进制转换；
  支持货币换算（`usd`/`cny` 等，汇率经 jsDelivr 获取并缓存 6 小时到
  `~/.config/kittytools/rates.json`，离线自动用缓存）。
- **系统命令**：`lock` / `suspend` / `logout` / `restart` / `shutdown` / `emptytrash`
  等别名；`kill 关键词` 杀进程、`port 端口` 查占用、`ip` 列出本机 IP（回车复制）。
- **脚本**：`~/.config/kittytools/scripts/*.sh|py`（头部注释声明 `# keyword:`、
  `# title:`、`# mode:`、`# confirm:`、`# arg:`），支持 `关键词 参数` 调用。
- **网页搜索**：`g 关键词` / `bd 关键词` 等 13 个预设引擎直达；可在 `config.json`
  的 `launcher.webSearchEngines` 增删；无匹配时兜底用默认引擎搜索输入内容。
- **排序**：使用记录持久化在 `~/.config/kittytools/launcher-usage.json`，
  按频率与最近使用指数衰减加权，空查询显示收藏 + 常用。

配置项（`~/.config/kittytools/config.json` 的 `launcher`）：

```json
{
  "launcher": {
    "panelWidth": 720.0,
    "panelPosition": "top",
    "webSearchEngines": [
      { "id": "ddg", "name": "DuckDuckGo", "keyword": "ddg", "urlTemplate": "https://duckduckgo.com/?q={query}" }
    ]
  }
}
```

## 设置页

没有 `Super+W` 主窗口；设置页是唯一的配置界面，入口有两个：

1. `Super+Space` 呼出启动器，输入 `kitty`、`设置`、`settings` 等关键词，选择
   「Kitty Tools 设置」回车或点击；
2. D-Bus 调用 `TriggerAction("open-window", ...)`（纯 D-Bus 触发在 Wayland 下
   可能只得到 attention 提示而不会前置窗口，属协议限制）。

设置窗口 860×620 居中显示，浅色 macOS 系统设置风格（自绘标题栏，左侧红黄绿圆点分别执行关闭、最小化、缩放窗口），分七页：

- **通用**：界面语言（简体中文/English，即时保存）、开机自启开关、全局快捷键
  录制、GNOME 扩展状态与「重新安装并启用扩展」、退出 Kitty Tools。
- **启动器**：面板宽度（600/720/840/960 px）、面板位置（上方居中/屏幕居中）、
  自定义搜索引擎增删（名称 / 关键词 / URL 模板，`{query}` 为查询占位符）。
- **剪贴板与片段**：保留天数（7/30/90 天/永久，保存后立即清理过期记录）、
  额外排除的 app_id 增删、「立即清理过期记录」。
- **翻译**：第一/第二语言、源/目标语言（自动/中文/English）、三家服务开关
  （至少启用一个）、复制文本后自动翻译、浮窗宽度（480/560/640）与译文字号
  （13/15/17）。
- **截图**：保存目录与快捷键（截图/长截图/OCR）。
- **使用说明**：面向用户的功能说明卡片（快捷键、剪贴板与片段、翻译、截图与标注、长截图、截图历史、OCR、系统要求与限制）。
- **关于**：版本号、配置文件/剪贴板数据库/图片目录路径、关闭按钮。

快捷键录制：

- 点击快捷键输入框后直接按组合键即可自动填入并立即写入 GSettings；
- 只接受带修饰键的组合或 `F1`–`F24`；裸字母或裸修饰键会被忽略；
- 录制中按 `Esc` 取消录制，输入框恢复原值；`Enter` 可手动应用输入框中的内容；
- 录制成功后立即生效，通常无需重新登录会话；
- 设置页按 `Esc`、点「关闭」或左上角红点只关闭窗口，不会退出常驻进程；
  黄点最小化窗口，绿点最大化/还原窗口，标题栏空白处可拖动窗口。
- 设置页、启动器面板与剪贴板面板统一使用浅色 macOS 风格（白底卡片/蓝色强调），
  不再使用早期深色配色。

快捷键键位是 GSettings `org.kittytools.extension` 里的 `hotkey-launcher`、
`hotkey-clipboard`、`hotkey-translate` 与 `hotkey-translate-panel`（类型 `as`），`crates/kitty-core/src/hotkeys.rs` 通过调用
`gsettings` 子进程读写，不引入 glib-rs；设置页启动时读取当前值填入输入框。

## 剪贴板与片段（P2）

`Super+Shift+V`（默认，GSettings `org.kittytools.extension` 的 `hotkey-clipboard`）
呼出剪贴板面板。扩展监听 GNOME 剪贴板变化，经 D-Bus `RecordClipboard` 上报文本
与 PNG 图片；Daemon 存入 `~/.config/kittytools/clipboard.db`（SQLite）与
`~/.config/kittytools/clipboard/images/`。

| 操作 | 说明 |
|---|---|
| 输入 | 搜索正文 / 来源 / 标题 / 备注 / 片段名称与正文，空白分词 |
| `↑` `↓` | 选择条目 |
| `Enter` | 写回剪贴板（文本或图片），关闭面板并提示按 `Ctrl+V` 粘贴；片段会先询问 `{input}` 占位符 |
| `Esc` | 编辑/输入态返回列表；列表态关闭；失焦也自动关闭 |
| `Tab` | 列表态切换 全部 / 收藏 / 片段；编辑态切换名称/内容字段 |
| `Ctrl+D` | 收藏/取消收藏当前剪贴板条目 |
| `Ctrl+P` | 置顶/取消置顶当前剪贴板条目 |
| `Del` | 删除当前条目（编辑态为删除字符） |
| `Ctrl+N` | 新建片段（名称 + 内容） |
| `Ctrl+E` | 编辑当前片段（需切到「片段」范围） |
| 点击 | 复制该条目并关闭面板 |

- 图片条目在列表中显示 40×40 缩略图；损坏或缺失时显示占位。
- 片段占位符：`{date}`、`{time}`、`{datetime}`、`{uuid}`、`{cursor}`、`{input}`、
  `{input:名称}`；未知 `{…}` 原样保留。
- 隐私过滤：默认跳过密码管理器窗口（KeePassXC/Bitwarden/1Password/Seahorse 等）
  与明显密钥、银行卡号、私钥、JWT、Bearer token；可在 `config.json` 的
  `clipboard.excludedApps` 追加排除的 app_id。
- 清理：默认保留 30 天（`clipboard.retentionDays`，0 = 永久）；收藏与片段永不
  自动清理；清理条目时同步删除图片文件。
- 写回使用外部命令 `wl-copy` 并调用 `notify-send` 提示（deb Recommends 已包含
  `wl-clipboard` 与 `libnotify-bin`）。
- 采集依赖 GNOME 扩展启用；扩展未启用时不会自动记录新的剪贴板内容，但已有
  历史/片段和 D-Bus `RecordClipboard` 仍可用。详见 `docs/adr/0005-*.md`。

配置项（`config.json` 的 `clipboard`）：

```json
{
  "clipboard": {
    "retentionDays": 30,
    "excludedApps": []
  }
}
```

托盘图标需要 GNOME 侧有 StatusNotifierWatcher：GNOME 50 默认不显示 SNI 托盘，
需用户启用 AppIndicator 扩展（`gnome-shell-extension-appindicator`）。没有 watcher
时 Daemon 只打印提示，不影响其余功能。

## 翻译（P3）

`Super+Shift+T`（默认，GSettings `hotkey-translate`）读取当前主选区（PRIMARY，
为空时回退剪贴板文本），经 D-Bus `TranslateText` 打开翻译浮窗。只支持**简体中文
与英文**；入口还有启动器里的「翻译…」条目、`TriggerAction("translate")`，以及
设置里开启「复制文本后自动翻译」后新复制的文本自动弹出。

| 操作 | 说明 |
|---|---|
| 顶部语言胶囊 | 点击切换源/目标语言（自动/中文/English），`⇄` 互换 |
| `Enter` | 重新翻译输入框内容 |
| `Ctrl+C` | 输入框有选区时复制选区，否则复制主译文 |
| `Ctrl+D` | 历史视图：收藏/取消收藏 |
| `Ctrl+R` | 清空短时缓存并重试所有服务 |
| `Ctrl+H` | 打开/关闭历史视图 |
| `Esc` | 历史视图返回翻译；翻译视图关闭浮窗（失焦也自动关闭） |

- 服务：Microsoft（主结果）、哔哩哔哩 Index（SSE 流式）、有道词典（仅词卡，不作
  主结果）；在设置页可按顺序/开关启用，至少启用一个。
- 并发所有启用服务，每张卡片独立显示等待/流式/完成/截断/失败与单卡重试；主结果 =
  卡片顺序中第一个成功的非词典卡，定下后写入历史。
- 截断结果照常显示但**不写历史、不自动复制、不替换原文**；被取消的任务不写回任何
  内容；错误文案不包含请求 URL、请求头或密钥。
- 短时缓存 300 秒、最多 64 条（服务 + 原文 + 方向）。
- 历史库 `~/.config/kittytools/translate.db`（SQLite，`UNIQUE(source, target)` 去重，
  非收藏最多 1000 条）：搜索、全部/收藏、删除（`Ctrl+Z` 撤销）、清空非收藏、
  收藏；可导出 CSV 与 Anki TSV 到 `~/.config/kittytools/`。
- 配置项（`config.json` 的 `translate`）：

```json
{
  "translate": {
    "firstLang": "zh-Hans",
    "secondLang": "en",
    "sourceLang": null,
    "targetLang": null,
    "enabledServices": ["microsoft", "bilibili", "youdao"],
    "copyToTranslate": false,
    "panelWidth": 560.0,
    "fontSize": 15.0
  }
}
```

- HTTP 走 `curl` 子进程（未新增 Rust 依赖），离线或接口变动时显示统一错误文案。
  详见 `docs/adr/0007-translate-panel.md`。

## 截图与长截图（P4）

入口：快捷键 `Super+Shift+S`（截图）、`Super+Shift+L`（长截图）、`Super+Shift+O`（OCR）、启动器里的
「截图」「截图历史」条目、`TriggerAction("screenshot")` / `("screenshot-history")` / `("ocr")`。

| 功能 | 行为 |
|---|---|
| 截图 | 扩展抓整屏冻结帧 → 自绘全屏选区（拖动选框，**松开即确认**；单击选整屏；`Esc` 取消）→ 裁剪选区 → 写保存目录 + 历史 + 缩略图 + 系统通知 + 写入剪贴板（直接 Ctrl+V）+ 自动打开标注编辑器。扩展不可用时自动回退 XDG portal `Screenshot(interactive=true)` |
| 长截图 | 按 `Super+Shift+L` 弹出冻结屏选区，拖选要滚动的区域（不要求在聚焦窗口内）→ 扩展每 ~900ms 抓一次整屏并**只裁剪选区部分** → 滚动页面后再按 `Super+Shift+L` 结束（超过 120 秒自动结束）→ daemon 按重叠拼成一张 PNG，同样落盘 + 历史 + 剪贴板 + 标注编辑器（进行中不显示浮窗提示） |
| OCR 快捷键 | 按 `Super+Shift+O` 弹出冻结屏选区，拖选区域（单击选整屏、`Esc` 取消）→ 直接识别选区文字并打开 OCR 结果窗；不保存图片、不写历史、不进标注编辑器 |
| 截图历史 | 历史浮窗（`Super+Shift+L` 之外的入口：启动器「截图历史」）：↑↓ 选择、`Enter` 复制图片、`Ctrl+O` 打开、`Ctrl+E` 重新编辑、`Ctrl+Shift+O` OCR 识别、`Delete` 删除、`Esc` 关闭；顶部可搜索文件名/路径/来源 |
| 标注编辑器 | 截图/长截图保存后自动打开（也可在历史里 `Ctrl+E`）：10 种工具（矩形/椭圆/箭头/直线/画笔/荧光笔/文字/序号/打码/聚光灯）+ 调色板 + 线宽/选项循环；`Ctrl+Z` / `Ctrl+Shift+Z` 撤销重做、`Ctrl+D` 复制选中、`Delete` 删除、`Ctrl+C` 复制渲染结果、`Ctrl+S` 保存、`Enter` 复制并关闭、`Esc` 取消选中再按关闭 |
| OCR | 快捷键 `Super+Shift+O` 选区识别，或编辑器工具栏「识别文字」/ 历史 `Ctrl+Shift+O`：系统 `tesseract`（`chi_sim+eng`）识别为文本，独立窗口只读显示，`Ctrl+C` 复制全文；缺 tesseract 时显示安装提示 |
| 自动打码 | 编辑器工具栏「自动打码」：对底图跑 OCR，自动把手机号 / 邮箱 / 银行卡（Luhn）/ 身份证号位置加成马赛克标注（可撤销） |
| 钉图 | 编辑器工具栏「钉图」：无边框浮窗显示渲染结果；拖动移动、滚轮缩放、双击/`Esc` 关闭、`Ctrl+S` 另存；可同时多张 |

- 保存目录可在**设置页「截图」**里改（输入框 / 「选择目录…」走 portal 目录选择器 /
  「恢复默认」）；`config.json` 的 `screenshot.saveDir` 留空表示默认
  `~/Pictures/KittyTools`，支持 `~/` 开头，相对路径会报错；目录不可写时自动回退默认
  目录并在通知里说明。
- 原图文件名 `Screenshot-YYYYMMDD-HHMMSS.png` / `LongScreenshot-…png`；历史库
  `~/.config/kittytools/screenshots.db`（最多 500 条）与 40×40 缩略图
  `~/.config/kittytools/screenshots/thumbs/` 留在配置目录，**换保存目录不丢历史**。
- 标注文档（JSON）存在 `screenshots.db` 的 `annotations` 列（schema v2），历史保存的是
  渲染后的 PNG；重编辑需要的原始底图副本在 `~/.config/kittytools/screenshots/bases/`。
- OCR 用系统 `tesseract`（推荐装 `tesseract-ocr` 与 `tesseract-ocr-chi-sim`），失败时只提示，
  不影响标注/保存/钉图。
- **已知限制（钉图）**：GNOME Wayland / mutter 没有置顶请求，GPUI 也没有置顶 API，
  所以钉图窗口**无法保证总在最前**，只能作为普通无边框浮窗使用。
- **已知限制（标注）**：暂不支持弯曲箭头/曲线直线；文字跟随系统字体，不内置字体文件。
- 截图 / 长截图抓帧用了 GNOME Shell 内部 API（`Shell.Screenshot.screenshot_stage_to_content` +
  `Shell.Screenshot.composite_to_stream`），因此必须启用本扩展（metadata 版本 5），
  且扩展更新后需重新登录会话（当前扩展 metadata 版本 7）；扩展不在线时普通截图回退 portal，长截图与 OCR 快捷键不可用。
- 拼接时忽略右侧 24px（滚动条）、最小重叠 40 行、总高上限 30000px；开始滚动前画面
  变化会重设底图，滚动过快导致无重叠的帧会被丢弃，单帧与底图尺寸不同也会丢弃。
- 长截图进行中目前不显示 HUD/缩略预览；自动滚动第一版未做（Wayland 需 `ydotool` 之类外部工具）。
- **已知限制（截图选区）**：只覆盖主显示器；扩展不可用时回退 GNOME 系统选区。
  详见 `docs/adr/0008-screenshot-and-long-screenshot.md`、
  `docs/adr/0009-annotation-ocr-pin.md` 与 `docs/adr/0010-custom-region-selector.md`。

## 卸载

```bash
sudo dpkg -r kittytools    # 卸载程序，保留用户数据
sudo dpkg -P kittytools    # 彻底卸载
```

卸载**不会**删用户数据。需要手动清理：

```bash
rm -rf ~/.config/kittytools
rm -rf ~/.local/share/gnome-shell/extensions/kittytools@kitty.tools
rm -f  ~/.config/autostart/kittytools.desktop
```

## 文档

- [`docs/dbus-api.md`](docs/dbus-api.md)：D-Bus 接口契约（唯一契约来源）
- [`docs/wayland-feasibility.md`](docs/wayland-feasibility.md)：Wayland 可行性验证四个实验
- [`GLOSSARY.md`](GLOSSARY.md)：术语表
- `docs/adr/`：架构决策记录
  - `0001-gpui-and-gnome-extension-over-dbus.md`
  - `0002-config-json-with-schema-version.md`
  - `0003-packaging-layout.md`
  - `0004-launcher-overlay-and-json-usage.md`
  - `0005-clipboard-sqlite-and-extension-capture.md`
  - `0006-settings-window-and-hotkey-recording.md`
  - `0007-translate-panel.md`
  - `0008-screenshot-and-long-screenshot.md`
  - `0009-annotation-ocr-pin.md`
  - `0010-custom-region-selector.md`

## 已知限制

- 录屏录音、插件尚未实现（P5、P7）；设置页目前不含外观主题
  （`config.json` 里的 `appearance` 字段已预留，暂未接 UI）。
- 翻译只支持简体中文与英文，且依赖三家免费接口（Microsoft / 哔哩哔哩 /
  有道词典），接口变动时只显示统一错误文案；翻译浮窗与剪贴板面板同样是普通窗口，
  Alt+Tab 可见。`translate.copyToTranslate` 只在剪贴板扩展启用并成功记录新文本时
  生效。
- 剪贴板写回只做到「写回剪贴板 + 关闭面板 + 提示按 Ctrl+V」，不自动注入粘贴
  （Wayland 下 RemoteDesktop portal 注入不可靠，见 ADR-0005）。
- 剪贴板实时监听依赖 GNOME 扩展启用；扩展更新后需要重新登录 Wayland 会话才能
  重新加载（`org.gnome.Shell.Extensions.ReloadExtension` 在 GNOME 50.1 未实现）。
- 默认 `Super+Shift+V` 避开 GNOME 内置的 `Super+V`（通知托盘）；在设置页录制
  修改快捷键后会立即写入 GSettings，实测无需重新登录即可生效。
- 从启动器进入设置页时，启动器会延迟约 500ms 再关闭窗口，以把输入事件 serial
  传给设置窗口的 `xdg_activation_v1` 请求，使设置窗口能出现在前台；纯 D-Bus
  触发时 Wayland 不允许保证前置。
- GNOME Shell（mutter）不支持 `zwlr_layer_shell_v1`，启动器用「全屏 + 无边框 +
  透明背景」的普通窗口模拟覆盖层（详见 ADR-0004）；因此它会短暂出现在
  Alt+Tab/概览里。
- 启动器还没有应用图标解析，用首字母 + 类型色块占位。
- 货币换算依赖外网（jsDelivr）；离线时只能用 6 小时内的缓存。
- 扩展的 `listWindowTitles()` 只在启用时写 debug 日志，尚未接 D-Bus。
- `ClipboardChanged` D-Bus 信号仅为接口预留，当前采集经 `RecordClipboard` 方法。
- `install-extension` 拷完扩展后，正在运行的 GNOME Shell 不会重新扫描目录，
  `gnome-extensions enable` 会报「扩展不存在」，需要重新登录会话后才生效
  （Wayland 下不能单独重启 Shell）。
- 仅启用 GPUI 的 Wayland 后端，X11 会话下无法开窗。

## 许可证

本项目采用 [MIT License](LICENSE)。原项目 Kitty Tools 的版权声明
（Copyright (c) 2026 YyAdnBug）已保留在 LICENSE 文件中。
