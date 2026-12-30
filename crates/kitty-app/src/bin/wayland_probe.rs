//! wayland-probe：验证 Wayland 下的无边框全屏覆盖层 + 键盘输入（可行性实验 1 / 2）。
//!
//! 运行后会打开一个覆盖整屏的半透明窗口并显示提示文案；按 ESC 退出。
//! 需要 GNOME Wayland 图形会话；tty 下运行会因连不上显示服务而失败。
//! 结论记录在 `docs/wayland-feasibility.md`。

use gpui::prelude::*;
use gpui::{
    actions, div, px, rgb, rgba, size, App, Bounds, Context, KeyBinding, Window,
    WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowOptions, TitlebarOptions,
};
use kitty_core::config;
use kitty_core::i18n;

actions!(kittytools_probe, [QuitOverlay]);

struct OverlayView;

impl Render for OverlayView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let lang = config::load().language;
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x101018cc))
            .text_color(rgb(0xffffff))
            .child(
                div()
                    .text_2xl()
                    .child(i18n::t("probe.overlay.hint", lang)),
            )
    }
}

fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        cx.bind_keys([KeyBinding::new("escape", QuitOverlay, None)]);
        cx.on_action(|_: &QuitOverlay, cx: &mut App| cx.quit());

        let restore = Bounds::centered(None, size(px(800.0), px(600.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Fullscreen(restore)),
            titlebar: Some(TitlebarOptions {
                appears_transparent: true,
                ..Default::default()
            }),
            window_background: WindowBackgroundAppearance::Transparent,
            window_decorations: Some(WindowDecorations::Client),
            app_id: Some("kittytools-wayland-probe".to_string()),
            ..Default::default()
        };
        let opening = cx.open_window(options, |_window, cx| cx.new(|_cx| OverlayView));
        cx.spawn(async move |cx| match opening.await {
            Ok(_) => println!("wayland-probe: 全屏覆盖层已打开，按 ESC 退出"),
            Err(e) => {
                eprintln!("wayland-probe: 打开窗口失败: {e}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    });
}
