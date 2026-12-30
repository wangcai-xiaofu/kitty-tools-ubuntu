# ADR-0009：标注编辑器、OCR（自动打码）与钉图

- 日期：2026-12-28
- 状态：已采纳
- 相关：PLAN.md P4（第一档）、ADR-0004（Layer Shell 降级）、ADR-0008（截图与长截图）

## 背景

P4 第一档剩余三项：标注编辑器（含打码）、OCR、钉图。要求：

- 截图 / 长截图完成后可以直接编辑，历史面板可重新编辑；
- OCR 走系统 `tesseract`，不引入新 Rust 依赖；
- 钉图做成独立小窗；GNOME Wayland 不能置顶也要做，但必须写清限制；
- 不新增系统依赖安装（`tesseract` 已装 5.5.0，含 `chi_sim` + `eng`）。

## 决策

### 1. 标注数据是独立文档，PNG 是渲染结果

- `kitty_core::annotate::Doc` 序列化成 JSON 存入 `screenshots.db` 的 `annotations` 列
  （schema v2，`ALTER TABLE` 就地升级，旧库为空串）。
- 标注文档只记录形状（工具、几何、颜色、线宽、选项、权重、文字），不记录像素；
  导出 / 复制 / 钉图 / OCR 时用 `annotate::render` 把标注烘进原图。
- 历史条目保存的是**已渲染的 PNG**；重编辑需要一张未标注底图，因此第一次保存带标注
  图片时把原始底图复制到 `~/.config/kittytools/screenshots/bases/<id>.png`，历史面板
  `Ctrl+E` 时优先用它 + `annotations` JSON 还原可编辑状态（底图副本缺失时退化为
  以当前 PNG 为底、空文档重新编辑）。

### 2. 编辑器 UI：GPUI 独立窗口 + 共享预览缓存

- 窗口 app_id `kittytools-annotate`，普通可移动/缩放窗口（与设置页同一浅色风格）。
- 画布用 `gpui::canvas` 的 prepaint 渲染预览：把 `render(doc, base, engine)` 缩到
  最大 1600×1200 后编码 PNG 交给 `Image::from_bytes` → `window.paint_image`；
  文档 `rev` 变化才重新渲染，拖动过程中只叠加橡皮框（`paint_quad`）不重渲染。
- 工具 10 种（矩形 / 椭圆 / 箭头 / 直线 / 画笔 / 荧光笔 / 文字 / 序号 / 打码 / 聚光灯），
  颜色 6 色、线宽/选项按工具循环；`Ctrl+Z` / `Ctrl+Shift+Z` 撤销重做（最多 60 步），
  `Ctrl+D` 复制选中，`Delete` 删除，`Ctrl+C` 复制渲染结果，`Ctrl+S` 保存，
  `Enter` 复制并关闭，`Esc` 取消选中再按关闭。
- 文字标注用 `cosmic-text 0.19`（已在 `Cargo.lock` 里）光栅化，输入走
  `EntityInputHandler`（支持中文输入法）。

### 3. OCR：`tesseract` 子进程 + TSV 解析

- `kitty_core::screenshot::ocr` 直接 `Command::new("tesseract")`，参数
  `<png> stdout -l chi_sim+eng --psm 3 tsv`；先跑 `--version` 区分「未安装」和运行失败。
- TSV 取 level=5 的词框，按 (page, block, par, line) 分组成 `OcrLine`；英文词之间按词性
  决定是否补空格（中文两侧不补）。
- `recognize_frame` 把帧写临时 PNG（`kittytools-ocr-{pid}-{nanos}.png`）识别后立即删除。
- UI 是独立只读窗口 app_id `kittytools-ocr`：标题、识别中/空结果/错误状态、全文
  滚动显示、`Ctrl+C` 复制全文、`Esc` 关闭；识别在后台线程，UI 用异步轮询取结果。

### 4. 自动打码

- `redact::redact_rects(&[OcrLine])`：对每行文本用字符下标匹配手机号、邮箱、银行卡
  （15–19 位 + Luhn）和身份证号（地区码 + 生日 + 校验位），合并重叠词框并外扩 4px。
- 编辑器工具栏「自动打码」对底图跑一次 OCR，把命中区域加成马赛克标注（像素化，中等
  强度），随后可撤销或手动调整。

### 5. 钉图：无边框浮窗 + **不保证置顶**

- 窗口 app_id `kittytools-pin`，无标题栏/无边框，显示图片本身大小（超过屏幕 82% 时
  等比缩小）；可同时开多张，各自独立。
- 交互：按住拖动移动窗口（`start_window_move`）、滚轮缩放（0.1×–4×，同步改窗口尺寸）、
  双击关闭、`Esc` 关闭、`Ctrl+S` 另存进历史。
- **已知偏离**：GNOME Wayland（mutter）没有 xdg-shell 置顶请求，GPUI 也没有置顶 API
  （`zwlr_layer_shell_v1` 在 mutter 上不可用），因此钉图窗口**无法保证总在最前**，
  只能作为普通浮窗使用。已在 README 与 `docs/wayland-feasibility.md` 记录。

### 6. 接线

- portal 截图 / 长截图保存成功后，后台线程给 UI 线程发 `OpenAnnotate`，自动打开标注
  编辑器（带历史条目 id，保存时 `update_annotations` 写回 JSON）。
- 截图历史面板新增 `Ctrl+E`（重新编辑）与 `Ctrl+Shift+O`（OCR 识别当前条目）。
- `DaemonEvent` 增加 `OpenAnnotate`、`OpenOcrWindow`、`OpenPin`（仅进程内事件，
  D-Bus 方法签名不变）。

### 7. 打包

- deb `Recommends` 加 `tesseract-ocr, tesseract-ocr-chi-sim`（未安装时 OCR 显示提示，
  其余功能不受影响）。

## 取舍

- 弯曲箭头 / 曲线直线不做；文字跟随系统字体，不内置字体文件。
- 钉图不保证置顶（平台能力所限）。
- 标注预览分辨率上限 1600×1200（只影响屏幕预览，导出/复制/保存用全分辨率）。
- 历史条目被删除时一并删除对应的底图副本。
