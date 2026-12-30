# ADR-0010：自绘冻结屏选区与固定选区长截图

- 状态：已采纳（2026-12-28）
- 关联：ADR-0008（截图与长截图）、ADR-0009（标注 / OCR / 钉图）

## 背景

P4 第一档的普通截图走 XDG portal `Screenshot(interactive=true)`（GNOME 系统选区），
长截图则按下快捷键即抓「当前聚焦窗口」整窗，没有选区界面、没有过程提示，且画面
一旦超出窗口就被截断。实际使用时用户感觉「没生效」，也无法像 macOS 版那样框选
页面中任意区域连续抓帧。

macOS 版（`ScrollCapture.swift`）使用 ScreenCaptureKit 的 `sourceRect` 固定选区
连续抓帧，不限制在聚焦窗口内，也不截断。

## 决策

1. **放弃系统选区作为主路径**：普通截图与长截图都先由扩展用
   `Shell.Screenshot.screenshot_stage_to_content` 抓一张整屏冻结帧，写临时 PNG 后
   经 D-Bus `FrozenCapture` 交给 daemon。
2. **daemon 自绘全屏选区**（`select_ui.rs`，GPUI 全屏透明窗口，app_id
   `kittytools-select`）：显示冻结图、选区外压暗、实时显示 `宽 × 高`；交互为
   **拖动选框、松开即确认**；几乎没拖动视为单击选整屏；`Esc` 取消。取消时删除临时
   冻结帧；长截图取消还会调扩展 `CancelLongShot`。
3. **普通截图**：daemon 按选区裁剪冻结图（`Frame::crop`）→ 保存 / 缩略图 / 历史 /
   写入剪贴板 / 通知 → 自动打开标注编辑器。仅当扩展不在线（`StartCapture` 调用失败）
   时回退 portal `Screenshot(interactive=true)`。
4. **长截图改为固定选区连续抓帧**：
   - 选区确认后 daemon 删掉冻结帧，打开角落 HUD（`hud_ui.rs`，app_id
     `kittytools-longshot-hud`，`focus: false` 不抢焦点），并回调扩展私有 D-Bus 对象
     `org.kittytools.Extension.StartLongShot(session, x, y, w, h, imgW, imgH)`；
   - 扩展每 ~900ms 抓整屏并只裁剪选区部分成 PNG，经 `LongScreenshotFrame` 上报；
   - 再按一次 `Super+Shift+L` 结束 / 超过 120 秒自动结束；取消经 `CancelLongShot`；
   - HUD 放在离选区中心最远的屏幕角落（四象限对角），显示「已抓 N 帧」。
5. **Stitcher 增强**：总高上限提高到 30000px；还没拼上任何内容时画面变化
   （`PushOutcome::Restarted`）改用最新帧重设底图，不丢帧；拼接后无重叠的帧才丢弃。
6. **不做自动滚动**：Wayland 下模拟滚轮需 `ydotool` 等外部工具，第一版不加。

## 后果

- 不再依赖 portal 的交互式截图 UI，行为与 macOS 版一致；portal 仅作回退。
- 扩展导出额外 D-Bus 对象并新增 metadata 版本 5，**扩展更新后需重新登录会话**。
- 已知限制：
  - 选区只覆盖主显示器；`screenshot_stage_to_content` 抓的是整个舞台（多显示器时
    冻结图宽高可能超过主屏尺寸，需后续按显示器裁剪）；
  - GNOME Wayland 无法把自家窗口排除在截图之外，选区铺满整屏时 HUD 可能被拍进画面；
  - 选区提取的坐标基于冻结图像素，若运行中屏幕分辨率/缩放变化，扩展裁剪区域可能错位
    （单帧与底图尺寸不同会被 Stitcher 丢弃）。
