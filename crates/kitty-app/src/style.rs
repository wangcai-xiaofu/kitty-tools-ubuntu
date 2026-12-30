//! 设计系统（对照参考 `macos/KittyTools/Shell/Style.swift` 的 Whisker 令牌）：
//! 圆角、颜色、功能家族色、阴影、动效曲线与共用零件（浮层面板、键帽、种类色块、底栏）。
//! UI 文件只从这里取值，不再各自硬编码；新增值至少三处复用才放进这里。

use gpui::prelude::*;
use gpui::{div, hsla, px, rgb, Animation, BoxShadow, Div, SharedString, SpringConfig};
use std::time::Duration;

// ---------- 圆角（参考 Style.Radius）----------

/// 浮层面板（启动器、剪贴板、翻译、截图历史）
pub const RADIUS_PANEL: f32 = 16.0;
/// 卡片、输入框、钉图、放大镜
pub const RADIUS_CARD: f32 = 10.0;
/// 小图标按钮的悬停底、分段选择器、行
pub const RADIUS_CONTROL: f32 = 6.0;
/// 键帽、行内高亮、角标
pub const RADIUS_MINI: f32 = 4.0;

/// 列表型面板（剪贴板、启动器）的宽
pub const PANEL_WIDTH: f32 = 720.0;

/// 种类色块圆角：边长 × 0.225（18 → 4、24 → 5.5、30 → 7、40 → 9）
pub fn tile_radius(side: f32) -> f32 {
    side * 0.225
}

// ---------- 颜色（浅色；暗色待 `appearance` 落地后在此扩展）----------

pub const BG: u32 = 0xffffff;
pub const BORDER: u32 = 0xd9d9de;
pub const DIVIDER: u32 = 0xe8e8ed;
pub const HAIRLINE: u32 = 0xe3e3e8;
pub const TEXT: u32 = 0x1d1d1f;
pub const TEXT_SECONDARY: u32 = 0x3c3c43;
pub const MUTED: u32 = 0x86868b;
pub const DIM: u32 = 0xaeaeb2;
/// 悬停底（参考 fill.hover）
pub const HOVER_FILL: u32 = 0xf2f2f5;
/// 列表选中（中性灰；参考 Style.selectedFill 浅色 black 0.10，文字不反白）
pub const SELECTED_FILL: u32 = 0xe6e6e6;
/// 选中行上的次要文字
pub const SELECTED_MUTED: u32 = 0x636366;
pub const INPUT_BG: u32 = 0xf5f5f7;
pub const CARD_BG: u32 = 0xffffff;
pub const SEG_BG: u32 = 0xe9e9ed;
/// 分段控件未选中项 hover 底色
pub const SEG_HOVER: u32 = 0xe0e0e5;
pub const FIELD_BORDER: u32 = 0xcfcfd6;
pub const BUTTON_BG: u32 = 0xf2f2f5;
pub const SWITCH_OFF: u32 = 0xd1d1d6;
pub const STAGE_BG: u32 = 0xe3e3e8;
pub const SIDEBAR_BG: u32 = 0xececf0;
pub const SIDEBAR_ACTIVE: u32 = 0xe1e1e6;
pub const SIDEBAR_HOVER: u32 = 0xe7e7ec;

// ---------- 品牌（参考 AccentPalette.brand）----------

/// 品牌粉 #FF4D7E：实心填充、主按钮、当前工具、选区边框
pub const BRAND: u32 = 0xff4d7e;
/// 品牌墨 #D12A5F：品牌色文字（白底 ≥ 4.5:1）
pub const BRAND_INK: u32 = 0xd12a5f;
/// 奶油底（首次引导等品牌时刻）
pub const BRAND_CREAM: u32 = 0xfff5f0;
/// 文本选区浅粉
pub const SELECTION_BG: u32 = 0xffd0dd;
/// 品牌填充上的文字
pub const ON_BRAND: u32 = 0xffffff;

// ---------- 状态 ----------

pub const ERROR: u32 = 0xff3b30;
pub const WARNING: u32 = 0xd97706;
pub const SUCCESS: u32 = 0x34c759;

// ---------- 功能家族色（参考 Style.Family）----------

pub const FAMILY_GENERAL: u32 = 0x8e8e93;
pub const FAMILY_CLIPBOARD: u32 = 0x007aff;
pub const FAMILY_LAUNCHER: u32 = 0x5856d6;
pub const FAMILY_TRANSLATE: u32 = 0x34c759;
pub const FAMILY_SCREENSHOT: u32 = 0xff2d55;
pub const FAMILY_COMMAND: u32 = 0xaf52de;
pub const FAMILY_URL: u32 = 0x30b0c7;
pub const FAMILY_KEYBOARD: u32 = 0xff9500;

// ---------- 阴影 ----------

/// 浮层面板阴影（参考 floatingShadow 的层级；落地在 Wayland 无真玻璃时补足层次）
pub fn panel_shadow() -> Vec<BoxShadow> {
    vec![
        BoxShadow::new(px(0.0), px(18.0), hsla(0.0, 0.0, 0.0, 0.16)).blur_radius(px(44.0)),
        BoxShadow::new(px(0.0), px(2.0), hsla(0.0, 0.0, 0.0, 0.10)).blur_radius(px(8.0)),
    ]
}

/// 面板内浮层/卡片的小阴影（对话框、浮出列表）
pub fn floating_shadow() -> Vec<BoxShadow> {
    vec![BoxShadow::new(px(0.0), px(6.0), hsla(0.0, 0.0, 0.0, 0.18)).blur_radius(px(20.0))]
}

// ---------- 动效（参考 Style.Motion / Style.Curve）----------

/// 缓出（0.12s 淡入、悬停高亮出现）
fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

/// 缓入（0.10s 淡出、按下变暗）
fn ease_in(t: f32) -> f32 {
    t * t * t
}

/// 缓入缓出（弱退路、交叉淡变）
fn ease_in_out(t: f32) -> f32 {
    if t < 0.5 {
        2.0 * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(2) / 2.0
    }
}

/// 淡入 0.12 s
pub fn fade_in() -> Animation {
    Animation::new(Duration::from_millis(120)).with_easing(ease_out)
}

/// 淡出 0.10 s
pub fn fade_out() -> Animation {
    Animation::new(Duration::from_millis(100)).with_easing(ease_in)
}

/// 高度/内容变化 0.24 s（settle）
pub fn settle() -> Animation {
    Animation::new(Duration::from_millis(240)).with_easing(ease_in_out)
}

/// 内容刷新 0.16 s
pub fn refresh() -> Animation {
    Animation::new(Duration::from_millis(160)).with_easing(ease_out)
}

/// 小东西出现 0.32 s（带一点回弹过冲）
pub fn pop() -> Animation {
    Animation::new(Duration::from_millis(320)).with_easing(|t: f32| {
        let c1 = 1.70158_f32;
        let c3 = c1 + 1.0;
        1.0 + c3 * (t - 1.0).powi(3) + c1 * (t - 1.0).powi(2)
    })
}

/// 光标闪烁：0.55 s 一程往返
pub fn caret_blink() -> Animation {
    Animation::new(Duration::from_millis(550))
        .repeat()
        .with_easing(gpui::bounce(ease_in_out))
}

/// 加载扫光/呼吸：1.3 s 一程循环
pub fn shimmer() -> Animation {
    Animation::new(Duration::from_millis(1300))
        .repeat_synced()
        .with_easing(ease_in_out)
}

/// 呼吸（长截图边框、录制红点）：0.6 s 一程往返
pub fn breathe() -> Animation {
    Animation::new(Duration::from_millis(600))
        .repeat()
        .with_easing(gpui::bounce(gpui::linear))
}

/// 参考 SwiftUI `Spring(duration:bounce:)` 换算成物理弹簧（m = 1）：ω = 2π / duration，ζ = 1 − bounce。
pub fn spring_config(duration: f32, bounce: f32) -> SpringConfig {
    let omega = std::f32::consts::TAU / duration;
    let zeta = 1.0 - bounce;
    SpringConfig::new(omega * omega, 2.0 * zeta * omega, 1.0)
}

/// 键盘驱动的选中高亮（0.16 s，bounce 0.15）
pub fn snap_spring() -> SpringConfig {
    spring_config(0.16, 0.15)
}

/// 指针驱动的位移（0.26 s，bounce 0.10）
pub fn glide_spring() -> SpringConfig {
    spring_config(0.26, 0.10)
}

/// 高度/内容伸缩（0.24 s，无回弹）
pub fn settle_spring() -> SpringConfig {
    spring_config(0.24, 0.0)
}

/// 小东西碰一下（0.32 s，bounce 0.25）
pub fn pop_spring() -> SpringConfig {
    spring_config(0.32, 0.25)
}

// ---------- 共用零件 ----------

/// 浮层面板底：16 圆角、白底、1pt 描边、浮层阴影、纵向布局、裁剪。
pub fn panel_base() -> Div {
    div()
        .rounded(px(RADIUS_PANEL))
        .bg(rgb(BG))
        .border_1()
        .border_color(rgb(BORDER))
        .shadow(panel_shadow())
        .overflow_hidden()
        .flex()
        .flex_col()
}

/// 键帽：高 20、左右 6、圆角 4、11px 字。`primary` 实心品牌粉白字，否则白底描边。
pub fn keycap(label: impl Into<SharedString>, primary: bool) -> Div {
    let label: SharedString = label.into();
    let mut base = div()
        .h(px(20.0))
        .px(px(6.0))
        .rounded(px(RADIUS_MINI))
        .flex()
        .items_center()
        .justify_center()
        .text_xs()
        .child(label);
    if primary {
        base = base
            .bg(rgb(BRAND))
            .text_color(rgb(ON_BRAND))
            .font_weight(gpui::FontWeight::SEMIBOLD);
    } else {
        base = base
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .border_1()
            .border_color(rgb(BORDER));
    }
    base
}

/// 种类色块：边长 `side`、圆角按比例、居中放 `glyph`（字符/图标），白字。
pub fn kind_tile(side: f32, color: u32, glyph: impl Into<SharedString>) -> Div {
    div()
        .size(px(side))
        .rounded(px(tile_radius(side)))
        .bg(rgb(color))
        .flex()
        .items_center()
        .justify_center()
        .text_color(rgb(0xffffff))
        .child(glyph.into())
}

/// 底栏：高 36、左右 16、上下发丝线，左侧状态/提示，右侧主操作或键帽提示。
pub fn footbar(left: impl IntoElement, right: impl IntoElement) -> Div {
    div()
        .h(px(36.0))
        .px_4()
        .flex()
        .items_center()
        .justify_between()
        .border_t_1()
        .border_color(rgb(DIVIDER))
        .text_xs()
        .child(left)
        .child(right)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_match_whisker_scale() {
        // 圆角阶梯与面板宽
        assert_eq!(RADIUS_PANEL, 16.0);
        assert_eq!(RADIUS_CARD, 10.0);
        assert_eq!(RADIUS_CONTROL, 6.0);
        assert_eq!(RADIUS_MINI, 4.0);
        assert_eq!(PANEL_WIDTH, 720.0);
        assert!((tile_radius(24.0) - 5.4).abs() < 0.01);

        // 品牌粉与品牌墨（参考 AccentPalette.brand / brandPink）
        assert_eq!(BRAND, 0xff4d7e);
        assert_eq!(BRAND_INK, 0xd12a5f);
        assert_eq!(BRAND_CREAM, 0xfff5f0);

        // 选中是中性灰，不是强调色
        assert_eq!(SELECTED_FILL, 0xe6e6e6);
        assert_ne!(SELECTED_FILL, BRAND);
        assert_ne!(SELECTED_FILL, FAMILY_CLIPBOARD);

        // 家族色两两不同
        let families = [
            FAMILY_GENERAL,
            FAMILY_CLIPBOARD,
            FAMILY_LAUNCHER,
            FAMILY_TRANSLATE,
            FAMILY_SCREENSHOT,
            FAMILY_COMMAND,
            FAMILY_URL,
            FAMILY_KEYBOARD,
        ];
        for (i, a) in families.iter().enumerate() {
            for b in &families[i + 1..] {
                assert_ne!(a, b);
            }
        }
    }

    #[test]
    fn springs_follow_motion_parameters() {
        // 无回弹的 settle 是临界阻尼（ζ = 1）
        let (_, zeta) = settle_spring().canonical();
        assert!((zeta - 1.0).abs() < 1e-3, "settle zeta = {zeta}");

        // snap / glide / pop 都带一点回弹（ζ < 1）且递减
        let snap_zeta = snap_spring().canonical().1;
        let glide_zeta = glide_spring().canonical().1;
        let pop_zeta = pop_spring().canonical().1;
        assert!((snap_zeta - 0.85).abs() < 1e-3);
        assert!((glide_zeta - 0.90).abs() < 1e-3);
        assert!((pop_zeta - 0.75).abs() < 1e-3);
    }

    #[test]
    fn easings_stay_in_range() {
        for f in [fade_in(), settle(), refresh()] {
            for i in 0..=10 {
                let v = (f.easing)(i as f32 / 10.0);
                assert!(v.is_finite() && (0.0..=1.0).contains(&v), "easing out of range: {v}");
            }
        }
    }
}
