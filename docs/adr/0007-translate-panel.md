# ADR-0007：翻译浮窗（P3，中英双语精简版）

## 背景

P3 需要选中文字 → 浮动面板显示翻译。macOS 参考实现支持 30 种语言、多家云服务
（含 API Key 配置）与流式会话协调器。项目当前定位是个人自用 Ubuntu 版，且不新增
第三方依赖，因此做减法。

## 决策

### 语言范围

只支持 **简体中文（`zh-Hans`）与英文（`en`）**：

- 设置里有「第一语言 / 第二语言」（默认中文 / 英文），只决定「目标 = 自动」时
  往哪个方向翻：原文是第一语言就译成第二语言，否则译成第一语言。
- 源语言 / 目标语言都可设为「自动」或固定为两种语言之一。源自动且固定目标正好
  是原文语言时按「自动」译（`Plan.fell_back`）；源和目标都固定且相同时目标按
  「自动」处理。
- 语言检测：取前 2000 字，`han > 0 && han * 2 >= latin` 判中文，否则英文；既无
  汉字也无拉丁字母返回 `None`。

### 服务（全部免费、无需密钥）

| id | 名称 | 方式 | 角色 |
|---|---|---|---|
| `microsoft` | Microsoft | `POST edge.microsoft.com/translate/translatetext`，20s 超时 | 主结果 |
| `bilibili` | 哔哩哔哩 | `POST index-translate.bilibili.com/v1/chat/completions`，SSE 流式，`<原文>…</原文>` 约束，60s 超时 | 主结果（流式） |
| `youdao` | 有道词典 | `GET dict.youdao.com/jsonapi` | 仅词卡（无换行、≤4 词、≤40 字） |

- 配置 `translate.enabledServices` 顺序即卡片顺序；至少启用一个。
- 并发所有启用服务；**主结果 = 卡片顺序中第一个 `Done` 的非词典卡**：定下后写历史
  并允许一次自动复制。
- 截断结果（服务返回截断标记）照常显示并标黄，但**不写历史、不自动复制、不替换
  原文**；被取消的任务一个字都不写回。
- **红线**：错误文案与日志不得出现请求 URL、请求头、密钥；错误统一映射为
  `config`（橙）/ `network` / `service`（红）三类 i18n 文案。

### 传输与并发

- 不新增依赖：HTTP 统一走 `curl` 子进程（`CurlTransport`，照 `launcher/rates.rs`
  范式），用 `-w '\n%{http_code}'` 拿状态码，逐行读 UTF-8 支持 SSE；退出码
  6/7/28/35/52/56 归为网络错误。`Transport` trait 供单测用 mock 实现。
- 传输层两个实测细节：源语言未知时 **不传** `from` 参数（Edge 传 `auto-detect`
  会回 400）；`curl` 加 `-4`（`index-translate.bilibili.com` 的 IPv6 在本机会一直
  卡到超时，IPv4 立刻返回）。
- 词典服务只对「像词」的文本发起：无换行；含汉字时汉字数 ≤ 6 且总字数 ≤ 16
  （中文没空格，整句会被算成 1 个词），否则 ≤ 4 词且 ≤ 40 字。
- 并发模型不做 coordinator 抽象：`kitty-core` 提供按服务粒度的 `run_provider`
  （推 `ProviderEvent::{Delta,Done,Truncated,Failed}`），UI 侧每个服务一个线程 +
  `CancelFlag`，开新会话/关窗即取消旧会话。

### 存储与缓存

- 独立 SQLite：`~/.config/kittytools/translate.db`（`user_version = 1`），表
  `translations(id, source, target, result, service, created_at, favorite)`，
  `UNIQUE(source, target)` 去重（同原文 + 目标语言只留最新，保留收藏）。
- 上限：非收藏最多 1000 条（超了删最旧），列表查询最多返回 500 条；搜索多词
  AND，`LIKE` 转义 `%_\`。
- 删除可撤销（`restore` 用 `INSERT OR REPLACE` 保留原 id）。
- 导出：CSV（6 列：原文/译文/目标语言/服务/时间/收藏；时间固定
  `YYYY-MM-DD HH:MM:SS`；`= + - @` 开头加 `'` 防公式注入；CRLF）与 Anki TSV
  （`#separator:tab` + `#html:true`，HTML 转义、换行 `<br>`、必要时引号包裹）。
- 短时缓存 `TranslateCache`：key = 服务 + 原文 + 源 + 目标，TTL 300 秒，最多 64 条；
  `Ctrl+R` 清缓存重试。

### 交互与入口

- 入口：GNOME 扩展 `hotkey-translate`（默认 `<Super><Shift>T`）读**主选区**
  （为空回退剪贴板文本）→ D-Bus `TranslateText(text)`；启动器内置「翻译…」条目；
  D-Bus `TriggerAction("translate")`；设置 `translate.copyToTranslate` 为真时
  剪贴板新记录（非跳过）自动弹出翻译。
- 浮窗复用 P1/P2 的「全屏透明 + 居中面板」窗口（app_id `kittytools-translate`），
  浅色 macOS 风；宽度 480/560/640、字号 13/15/17 可配。
- 按键：`Enter` 重译、`Esc` 关闭（失焦也关）、`Ctrl+C` 复制译文、`Ctrl+D` 历史里
  收藏、`Ctrl+R` 重试、`Ctrl+H` 历史（搜索 / 全部·收藏 / 删除 / 撤销 / 导出）。

## 后果

- 优点：零新依赖、无需任何 API Key、中英场景足够；核心逻辑全在 `kitty-core`，
  有 29 个单测覆盖（语言检测、错误文案、SSE 解析、缓存、CSV/TSV 等）。
- 代价：只支持中英；免费接口随时可能变动（错误会以统一文案展示，不泄露细节）；
  浮窗是普通窗口，Alt+Tab 可见；Wayland 下纯 D-Bus 触发不能保证前置。
