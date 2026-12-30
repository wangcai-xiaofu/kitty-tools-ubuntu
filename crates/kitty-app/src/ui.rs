//! GPUI 主线程：骨架窗口 + 常驻事件循环。
//!
//! 后台 D-Bus 线程通过 `std::sync::mpsc` 发事件（打开窗口 / 退出），
//! 主线程用 gpui 的异步 tick 轮询通道。没有窗口时 gpui 事件循环继续运行，
//! 保证托盘与 D-Bus 服务仍在。

use crate::annotate_ui::{self, AnnotateView};
use crate::clipboard_ui::{self, ClipboardPanel};
use crate::dbus_server::DaemonEvent;
use crate::extension_link;
use crate::launcher_ui::{self, LauncherPanel};
use crate::main_ui::MainWindow;
use crate::ocr_ui::{self, OcrView};
use crate::pin_ui::{self, PinView};
use crate::select_ui::{self, SelectView};
use crate::screenshot_ui::{self, LongShotBroker, ScreenshotPanel};
use crate::settings_ui::{self, SettingsView};
use crate::translate_ui::{self, TranslatePanel};
use gpui::prelude::*;
use gpui::{
    point, px, size, App, AsyncApp, Bounds, Focusable, QuitMode, Task, TitlebarOptions,
    WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowHandle, WindowKind,
    WindowOptions,
};
use kitty_core::clipboard::ClipboardStore;
use kitty_core::config::{self, Config, Language};
use kitty_core::i18n;
use kitty_core::screenshot::{Frame, ScreenshotStore};
use kitty_core::translate::TranslateStore;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender};
use std::time::Duration;

/// 轮询 D-Bus 事件的间隔。
const POLL_INTERVAL: Duration = Duration::from_millis(80);

fn settings_window_options(lang: Language, cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(860.0), px(620.0)),
            cx,
        ))),
        titlebar: Some(TitlebarOptions {
            title: Some(i18n::t("settings.title", lang).into()),
            ..Default::default()
        }),
        window_decorations: Some(WindowDecorations::Client),
        app_id: Some("kittytools-settings".to_string()),
        ..Default::default()
    }
}

fn open_settings_window(
    cx: &mut App,
    shared_config: Rc<RefCell<Config>>,
    store: Rc<RefCell<ClipboardStore>>,
    events: Sender<DaemonEvent>,
) -> Task<anyhow::Result<WindowHandle<SettingsView>>> {
    let options = settings_window_options(shared_config.borrow().language, cx);
    cx.open_window(options, |window, cx| {
        cx.new(|cx| SettingsView::new(shared_config, store, events, window, cx))
    })
}

/// 主界面：普通带标题栏窗口，760×560 居中、可调整大小。
fn main_window_options(lang: Language, cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(760.0), px(560.0)),
            cx,
        ))),
        titlebar: Some(TitlebarOptions {
            title: Some(i18n::t("app.name", lang).into()),
            ..Default::default()
        }),
        window_decorations: Some(WindowDecorations::Client),
        app_id: Some("kittytools-main".to_string()),
        kind: WindowKind::Normal,
        is_resizable: true,
        ..Default::default()
    }
}

fn open_main_window(
    cx: &mut App,
    shared_config: Rc<RefCell<Config>>,
    clipboard_store: Rc<RefCell<ClipboardStore>>,
    screenshot_store: Rc<RefCell<ScreenshotStore>>,
    translate_store: Rc<RefCell<TranslateStore>>,
    events: Sender<DaemonEvent>,
) -> Task<anyhow::Result<WindowHandle<MainWindow>>> {
    let lang = shared_config.borrow().language;
    let options = main_window_options(lang, cx);
    cx.open_window(options, move |_window, cx| {
        cx.new(|_cx| {
            MainWindow::new(
                lang,
                clipboard_store,
                screenshot_store,
                translate_store,
                events,
            )
        })
    })
}

/// 启动器面板：全屏透明的无边框窗口，面板画在屏幕上方居中。
///
/// GNOME Shell (mutter) 不支持 `zwlr_layer_shell_v1`（Layer Shell 只存在于 wlroots），
/// 所以用「全屏 + 客户端装饰 + 透明背景」的普通窗口来实现同样的覆盖层效果。
fn launcher_window_options(cx: &App) -> WindowOptions {
    let display_size = cx
        .primary_display()
        .map(|d| d.bounds().size)
        .unwrap_or_else(|| size(px(1920.0), px(1080.0)));
    WindowOptions {
        titlebar: None,
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: point(px(0.0), px(0.0)),
            size: display_size,
        })),
        app_id: Some("kittytools-launcher".to_string()),
        window_background: WindowBackgroundAppearance::Transparent,
        window_decorations: Some(WindowDecorations::Client),
        is_resizable: false,
        ..Default::default()
    }
}

fn open_launcher_window(
    cx: &mut App,
    events: Sender<DaemonEvent>,
) -> Task<anyhow::Result<WindowHandle<LauncherPanel>>> {
    let options = launcher_window_options(cx);
    cx.open_window(options, |window, cx| {
        cx.new(|cx| LauncherPanel::new(events, window, cx))
    })
}

fn clipboard_window_options(cx: &App) -> WindowOptions {
    let display_size = cx
        .primary_display()
        .map(|d| d.bounds().size)
        .unwrap_or_else(|| size(px(1920.0), px(1080.0)));
    WindowOptions {
        titlebar: None,
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: point(px(0.0), px(0.0)),
            size: display_size,
        })),
        app_id: Some("kittytools-clipboard".to_string()),
        window_background: WindowBackgroundAppearance::Transparent,
        window_decorations: Some(WindowDecorations::Client),
        is_resizable: false,
        ..Default::default()
    }
}

fn open_clipboard_window(
    cx: &mut App,
    store: Rc<RefCell<ClipboardStore>>,
    events: Sender<DaemonEvent>,
) -> Task<anyhow::Result<WindowHandle<ClipboardPanel>>> {
    let options = clipboard_window_options(cx);
    cx.open_window(options, |window, cx| {
        cx.new(|cx| ClipboardPanel::new(store, events, window, cx))
    })
}

fn translate_window_options(cx: &App) -> WindowOptions {
    let display_size = cx
        .primary_display()
        .map(|d| d.bounds().size)
        .unwrap_or_else(|| size(px(1920.0), px(1080.0)));
    WindowOptions {
        titlebar: None,
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: point(px(0.0), px(0.0)),
            size: display_size,
        })),
        app_id: Some("kittytools-translate".to_string()),
        window_background: WindowBackgroundAppearance::Transparent,
        window_decorations: Some(WindowDecorations::Client),
        is_resizable: false,
        ..Default::default()
    }
}

fn open_translate_window(
    cx: &mut App,
    shared_config: Rc<RefCell<Config>>,
    store: Rc<RefCell<TranslateStore>>,
    events: Sender<DaemonEvent>,
    initial_text: Option<String>,
) -> Task<anyhow::Result<WindowHandle<TranslatePanel>>> {
    let options = translate_window_options(cx);
    cx.open_window(options, |window, cx| {
        cx.new(|cx| TranslatePanel::new(shared_config, store, events, initial_text, window, cx))
    })
}

fn screenshot_window_options(cx: &App) -> WindowOptions {
    let display_size = cx
        .primary_display()
        .map(|d| d.bounds().size)
        .unwrap_or_else(|| size(px(1920.0), px(1080.0)));
    WindowOptions {
        titlebar: None,
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: point(px(0.0), px(0.0)),
            size: display_size,
        })),
        app_id: Some("kittytools-screenshot".to_string()),
        window_background: WindowBackgroundAppearance::Transparent,
        window_decorations: Some(WindowDecorations::Client),
        is_resizable: false,
        ..Default::default()
    }
}

fn open_screenshot_window(
    cx: &mut App,
    store: Rc<RefCell<ScreenshotStore>>,
    events: Sender<DaemonEvent>,
) -> Task<anyhow::Result<WindowHandle<ScreenshotPanel>>> {
    let options = screenshot_window_options(cx);
    cx.open_window(options, |window, cx| {
        cx.new(|cx| ScreenshotPanel::new(store, events, window, cx))
    })
}

fn annotate_window_options(win: (f32, f32)) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: point(px(60.0), px(60.0)),
            size: size(px(win.0), px(win.1)),
        })),
        titlebar: Some(TitlebarOptions {
            title: Some("Kitty Tools".into()),
            ..Default::default()
        }),
        app_id: Some("kittytools-annotate".to_string()),
        kind: WindowKind::Normal,
        is_resizable: true,
        ..Default::default()
    }
}

fn ocr_window_options() -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: point(px(120.0), px(90.0)),
            size: size(px(560.0), px(460.0)),
        })),
        titlebar: Some(TitlebarOptions {
            title: Some("OCR".into()),
            ..Default::default()
        }),
        app_id: Some("kittytools-ocr".to_string()),
        kind: WindowKind::Normal,
        is_resizable: true,
        ..Default::default()
    }
}

fn pin_window_options(bounds_size: (f32, f32)) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: point(px(60.0), px(60.0)),
            size: size(px(bounds_size.0), px(bounds_size.1)),
        })),
        titlebar: None,
        window_decorations: Some(WindowDecorations::Client),
        app_id: Some("kittytools-pin".to_string()),
        kind: WindowKind::Normal,
        is_resizable: false,
        is_movable: true,
        ..Default::default()
    }
}

fn open_annotate_window(
    cx: &mut App,
    path: String,
    base_path: String,
    history_id: Option<i64>,
    annotations: String,
    store: Rc<RefCell<ScreenshotStore>>,
    events: Sender<DaemonEvent>,
) -> Task<anyhow::Result<WindowHandle<AnnotateView>>> {
    let probe = annotate_ui::probe_frame_size(std::path::Path::new(&base_path))
        .or_else(|| annotate_ui::probe_frame_size(std::path::Path::new(&path)))
        .unwrap_or((960.0, 640.0));
    let vp = cx
        .primary_display()
        .map(|d| {
            let b = d.bounds().size;
            (b.width.as_f32(), b.height.as_f32())
        })
        .unwrap_or((1920.0, 1080.0));
    let frame_size = kitty_core::screenshot::Frame::new(probe.0 as u32, probe.1 as u32);
    let win = annotate_ui::window_size_for(&frame_size, vp);
    let options = annotate_window_options(win);
    cx.open_window(options, move |window, cx| {
        cx.new(|cx| {
            AnnotateView::new(
                std::path::PathBuf::from(path),
                history_id,
                annotations,
                std::path::PathBuf::from(base_path),
                store,
                events,
                window,
                cx,
            )
        })
    })
}

fn open_ocr_window(
    cx: &mut App,
    path: String,
) -> Task<anyhow::Result<WindowHandle<OcrView>>> {
    let options = ocr_window_options();
    cx.open_window(options, move |window, cx| {
        cx.new(|cx| OcrView::new(std::path::PathBuf::from(path), window, cx))
    })
}

fn open_ocr_frame_window(
    cx: &mut App,
    frame: Frame,
) -> Task<anyhow::Result<WindowHandle<OcrView>>> {
    let options = ocr_window_options();
    cx.open_window(options, move |window, cx| {
        cx.new(|cx| OcrView::new_frame(frame, window, cx))
    })
}

fn open_pin_window(
    cx: &mut App,
    path: String,
) -> Task<anyhow::Result<WindowHandle<PinView>>> {
    let probe = annotate_ui::probe_frame_size(std::path::Path::new(&path));
    let vp = cx
        .primary_display()
        .map(|d| {
            let b = d.bounds().size;
            (b.width.as_f32(), b.height.as_f32())
        })
        .unwrap_or((1920.0, 1080.0));
    let (w, h) = match &probe {
        Some((w, h)) => (*w, *h),
        None => (320.0, 240.0),
    };
    let zoom = (vp.0 * 0.82 / w).min(vp.1 * 0.82 / h).min(1.0);
    let options = pin_window_options(((w * zoom).max(60.0), (h * zoom).max(40.0)));
    cx.open_window(options, move |window, cx| {
        cx.new(|cx| PinView::new(std::path::PathBuf::from(path), zoom, window, cx))
    })
}

fn select_window_options(cx: &App) -> WindowOptions {
    let display_size = cx
        .primary_display()
        .map(|d| d.bounds().size)
        .unwrap_or_else(|| size(px(1920.0), px(1080.0)));
    WindowOptions {
        titlebar: None,
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: point(px(0.0), px(0.0)),
            size: display_size,
        })),
        app_id: Some("kittytools-select".to_string()),
        window_background: WindowBackgroundAppearance::Transparent,
        window_decorations: Some(WindowDecorations::Client),
        is_resizable: false,
        ..Default::default()
    }
}

fn open_select_window(
    cx: &mut App,
    kind: String,
    session: String,
    path: String,
    image_width: u32,
    image_height: u32,
    lang: Language,
    events: Sender<DaemonEvent>,
) -> Task<anyhow::Result<WindowHandle<SelectView>>> {
    let options = select_window_options(cx);
    cx.open_window(options, move |window, cx| {
        cx.new(|cx| {
            SelectView::new(
                kind,
                session,
                std::path::PathBuf::from(path),
                image_width,
                image_height,
                lang,
                events,
                window,
                cx,
            )
        })
    })
}

/// 启动 GPUI 主循环，并在后台轮询 D-Bus 事件通道。
pub fn run(
    events: Receiver<DaemonEvent>,
    launcher_events: Sender<DaemonEvent>,
    clipboard_store: Rc<RefCell<ClipboardStore>>,
    translate_store: Rc<RefCell<TranslateStore>>,
    screenshot_store: Rc<RefCell<ScreenshotStore>>,
) {
    // Explicit：窗口全部关闭后也继续运行，常驻进程依赖这一点。
    gpui_platform::application()
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx: &mut App| {
            let mut bindings = Vec::new();
            bindings.extend(launcher_ui::bindings());
            bindings.extend(clipboard_ui::bindings());
            bindings.extend(settings_ui::bindings());
            bindings.extend(translate_ui::bindings());
            bindings.extend(screenshot_ui::bindings());
            bindings.extend(annotate_ui::bindings());
            bindings.extend(ocr_ui::bindings());
            bindings.extend(pin_ui::bindings());
            bindings.extend(select_ui::bindings());
            cx.bind_keys(bindings);

            let shared_config = Rc::new(RefCell::new(config::load()));
            // 设置窗口句柄；窗口被用户关掉后 handle.update 会失败，
            // 下次打开时重新开一个新窗口即可。
            let window: Rc<RefCell<Option<WindowHandle<SettingsView>>>> =
                Rc::new(RefCell::new(None));
            let main_window: Rc<RefCell<Option<WindowHandle<MainWindow>>>> =
                Rc::new(RefCell::new(None));
            let main_slot = main_window.clone();
            let launcher: Rc<RefCell<Option<WindowHandle<LauncherPanel>>>> =
                Rc::new(RefCell::new(None));
            let executor = cx.background_executor().clone();
            let slot = window.clone();
            let launcher_slot = launcher.clone();
            let events_for_launcher = launcher_events.clone();
            let clipboard: Rc<RefCell<Option<WindowHandle<ClipboardPanel>>>> =
                Rc::new(RefCell::new(None));
            let clipboard_slot = clipboard.clone();
            let clipboard_store_for_loop = clipboard_store.clone();
            let translate: Rc<RefCell<Option<WindowHandle<TranslatePanel>>>> =
                Rc::new(RefCell::new(None));
            let translate_slot = translate.clone();
            let translate_store_for_loop = translate_store.clone();
            let shared_config_for_loop = shared_config.clone();
            let screenshot: Rc<RefCell<Option<WindowHandle<ScreenshotPanel>>>> =
                Rc::new(RefCell::new(None));
            let screenshot_slot = screenshot.clone();
            let screenshot_store_for_loop = screenshot_store.clone();
            let select: Rc<RefCell<Option<WindowHandle<SelectView>>>> =
                Rc::new(RefCell::new(None));
            let select_slot = select.clone();
            let mut pending_frozen: Option<(String, String, String)> = None;
            let mut longshot = LongShotBroker::new(events_for_launcher.clone());

            cx.spawn(async move |cx: &mut AsyncApp| loop {
                let mut open_window = false;
                let mut open_main = false;
                let mut toggle_launcher = false;
                let mut toggle_clipboard = false;
                let mut captures: Vec<(String, String, String, String)> = Vec::new();
                let mut translate_requests: Vec<String> = Vec::new();
                let mut take_screenshot = false;
                let mut take_ocr = false;
                let mut toggle_screenshot_history = false;
                let mut longshot_events: Vec<DaemonEvent> = Vec::new();
                let mut annotate_requests: Vec<(String, String, Option<i64>, String)> = Vec::new();
                let mut ocr_requests: Vec<String> = Vec::new();
                let mut ocr_frames: Vec<Frame> = Vec::new();
                let mut pin_requests: Vec<String> = Vec::new();
                let mut frozen_captures: Vec<(String, String, String, u32, u32)> = Vec::new();
                let mut capture_failures: Vec<(String, String)> = Vec::new();
                let mut selections_confirmed: Vec<(
                    String,
                    String,
                    String,
                    u32,
                    u32,
                    (u32, u32, u32, u32),
                )> = Vec::new();
                let mut selection_cancels: Vec<(String, String, String)> = Vec::new();
                let mut close_select = false;
                let mut quit = false;
                while let Ok(event) = events.try_recv() {
                    match event {
                        DaemonEvent::OpenWindow => open_window = true,
                        DaemonEvent::OpenMain => open_main = true,
                        DaemonEvent::OpenLauncher => toggle_launcher = true,
                        DaemonEvent::OpenClipboard => toggle_clipboard = true,
                        DaemonEvent::ClipboardCaptured {
                            kind,
                            payload,
                            source,
                            title,
                        } => captures.push((kind, payload, source, title)),
                        DaemonEvent::TranslateRequested { text } => {
                            translate_requests.push(text)
                        }
                        DaemonEvent::TakeScreenshot => take_screenshot = true,
                        DaemonEvent::TakeOcr => take_ocr = true,
                        DaemonEvent::OpenScreenshotHistory => toggle_screenshot_history = true,
                        ev @ (DaemonEvent::LongShotFrame { .. }
                        | DaemonEvent::LongShotFinish { .. }
                        | DaemonEvent::LongShotCancel { .. }) => longshot_events.push(ev),
                        DaemonEvent::OpenAnnotate {
                            path,
                            base_path,
                            history_id,
                            annotations,
                        } => annotate_requests.push((path, base_path, history_id, annotations)),
                        DaemonEvent::OpenOcrWindow { path } => ocr_requests.push(path),
                        DaemonEvent::OpenOcrFrame { frame } => ocr_frames.push(frame),
                        DaemonEvent::OpenPin { path } => pin_requests.push(path),
                        DaemonEvent::FrozenCapture {
                            kind,
                            session,
                            path,
                            width,
                            height,
                        } => frozen_captures.push((kind, session, path, width, height)),
                        DaemonEvent::CaptureFailed { kind, message } => {
                            capture_failures.push((kind, message))
                        }
                        DaemonEvent::SelectionConfirmed {
                            kind,
                            session,
                            path,
                            image_width,
                            image_height,
                            rect,
                        } => selections_confirmed.push((
                            kind,
                            session,
                            path,
                            image_width,
                            image_height,
                            rect,
                        )),
                        DaemonEvent::SelectionCancelled {
                            kind,
                            session,
                            path,
                        } => selection_cancels.push((kind, session, path)),
                        DaemonEvent::CloseSelect => close_select = true,
                        DaemonEvent::Quit => quit = true,
                    }
                }
                if !captures.is_empty() {
                    // 每次捕获都重新读取配置，保证设置页修改的保留天数与排除应用立即生效。
                    let cfg = config::load();
                    *shared_config_for_loop.borrow_mut() = cfg.clone();
                    let mut store = clipboard_store_for_loop.borrow_mut();
                    for (kind, payload, source, title) in captures {
                        let result = clipboard_ui::record_capture(
                            &mut store, &cfg, &kind, &payload, &source, &title,
                        );
                        let recorded = matches!(
                            result,
                            kitty_core::clipboard::RecordResult::Added(_)
                                | kitty_core::clipboard::RecordResult::Promoted(_)
                        );
                        if recorded
                            && cfg.translate.copy_to_translate
                            && kind == "text"
                            && !payload.trim().is_empty()
                        {
                            translate_requests.push(payload.clone());
                        }
                    }
                }
                for text in translate_requests {
                    // 已开着浮窗就带文本重译；否则新开一个。
                    let existing = translate_slot.borrow().clone();
                    let reused = match existing {
                        Some(handle) => {
                            let text_for_panel = text.clone();
                            cx.update(|cx| {
                                handle
                                    .update(cx, |view, window, cx| {
                                        view.translate_new(text_for_panel, window, cx);
                                        window.activate_window();
                                    })
                                    .is_ok()
                            })
                        }
                        None => false,
                    };
                    if reused {
                        continue;
                    }
                    let opening = cx.update(|cx| {
                        open_translate_window(
                            cx,
                            shared_config_for_loop.clone(),
                            translate_store_for_loop.clone(),
                            events_for_launcher.clone(),
                            if text.is_empty() { None } else { Some(text) },
                        )
                    });
                    match opening.await {
                        Ok(handle) => {
                            let focused = cx.update(|cx| {
                                handle
                                    .update(cx, |view, window, cx| {
                                        let focus = view.focus_handle(cx);
                                        window.focus(&focus, cx);
                                        window.notify_text_input_changed(&focus);
                                        window.activate_window();
                                    })
                                    .is_ok()
                            });
                            if focused {
                                *translate_slot.borrow_mut() = Some(handle);
                            } else {
                                eprintln!("kittytools: 翻译浮窗创建后立即失效");
                            }
                        }
                        Err(e) => eprintln!("kittytools: 打开翻译浮窗失败: {e}"),
                    }
                }
                if take_screenshot {
                    let cfg = config::load();
                    let events = events_for_launcher.clone();
                    std::thread::spawn(move || {
                        // 优先用扩展抓整屏冻结帧自绘选区；扩展不可用才回退 XDG portal。
                        if let Err(e) = extension_link::start_capture("screen") {
                            eprintln!("kittytools: 扩展不可用，回退 XDG portal 截图: {e}");
                            screenshot_ui::spawn_screenshot(cfg, String::new(), events);
                        }
                    });
                }
                if take_ocr {
                    std::thread::spawn(move || {
                        if let Err(e) = extension_link::start_capture(screenshot_ui::KIND_OCR) {
                            eprintln!("kittytools: 扩展不可用，OCR 抓屏失败: {e}");
                            let lang = config::load().language;
                            screenshot_ui::notify(
                                lang,
                                i18n::t("ocr.capture_failed", lang).replace("{msg}", &e),
                            );
                        }
                    });
                }
                for (kind, session, path, width, height) in frozen_captures {
                    if let Some(old) = select_slot.borrow_mut().take() {
                        let _ = cx.update(|cx| {
                            old.update(cx, |_v, window, _cx| window.remove_window())
                                .is_ok()
                        });
                    }
                    if let Some((_, _, old_path)) = pending_frozen.take() {
                        let _ = std::fs::remove_file(&old_path);
                    }
                    pending_frozen = Some((kind.clone(), session.clone(), path.clone()));
                    let lang = config::load().language;
                    let opening = cx.update(|cx| {
                        open_select_window(
                            cx,
                            kind,
                            session,
                            path,
                            width,
                            height,
                            lang,
                            events_for_launcher.clone(),
                        )
                    });
                    match opening.await {
                        Ok(handle) => {
                            let active = cx.update(|cx| {
                                handle
                                    .update(cx, |_view, window, _cx| {
                                        window.activate_window();
                                    })
                                    .is_ok()
                            });
                            if active {
                                *select_slot.borrow_mut() = Some(handle);
                            } else {
                                eprintln!("kittytools: 选区窗口创建后立即失效");
                            }
                        }
                        Err(e) => eprintln!("kittytools: 打开选区窗口失败: {e}"),
                    }
                }
                for (kind, session, path, image_w, image_h, rect) in selections_confirmed {
                    pending_frozen = None;
                    if kind == screenshot_ui::KIND_LONG {
                        // 冻结图只用于选框；长截图每帧由扩展重新抓整屏并裁剪。
                        let _ = std::fs::remove_file(&path);
                        // 长截图要看到实时滚动，直接关掉冻结选区窗口。
                        if let Some(old) = select_slot.borrow_mut().take() {
                            let _ = cx.update(|cx| {
                                old.update(cx, |_v, window, _cx| window.remove_window())
                                    .is_ok()
                            });
                        }
                        let events = events_for_launcher.clone();
                        let session2 = session.clone();
                        std::thread::spawn(move || {
                            if let Err(e) = extension_link::start_long_shot(
                                &session2,
                                rect.0 as i32,
                                rect.1 as i32,
                                rect.2 as i32,
                                rect.3 as i32,
                                image_w as i32,
                                image_h as i32,
                            ) {
                                let _ = events.send(DaemonEvent::CaptureFailed {
                                    kind: screenshot_ui::KIND_LONG.to_string(),
                                    message: e,
                                });
                            }
                        });
                    } else if kind == screenshot_ui::KIND_OCR {
                        let cfg = config::load();
                        screenshot_ui::finish_frozen_ocr(
                            cfg,
                            std::path::PathBuf::from(path),
                            rect,
                            events_for_launcher.clone(),
                        );
                    } else {
                        let cfg = config::load();
                        screenshot_ui::finish_frozen_screen(
                            cfg,
                            std::path::PathBuf::from(path),
                            rect,
                            events_for_launcher.clone(),
                        );
                    }
                }
                for (kind, session, path) in selection_cancels {
                    let _ = std::fs::remove_file(&path);
                    pending_frozen = None;
                    if kind == screenshot_ui::KIND_LONG {
                        std::thread::spawn(move || {
                            let _ = extension_link::cancel_long_shot(&session);
                        });
                    }
                }
                for (kind, message) in capture_failures {
                    let lang = config::load().language;
                    let key = if kind == screenshot_ui::KIND_LONG {
                        "screenshot.long.capture_failed"
                    } else {
                        "screenshot.capture_failed"
                    };
                    let text = i18n::t(key, lang).replace("{msg}", &message);
                    eprintln!("kittytools: {text}");
                    screenshot_ui::notify(lang, text);
                    let _ = kind;
                }
                for (path, base_path, history_id, annotations) in annotate_requests {
                    let opening = cx.update(|cx| {
                        open_annotate_window(
                            cx,
                            path,
                            base_path,
                            history_id,
                            annotations,
                            screenshot_store_for_loop.clone(),
                            events_for_launcher.clone(),
                        )
                    });
                    match opening.await {
                        Ok(handle) => {
                            let _ = cx.update(|cx| {
                                handle.update(cx, |_view, window, _cx| {
                                    window.activate_window();
                                })
                            });
                        }
                        Err(e) => eprintln!("kittytools: 打开标注编辑器失败: {e}"),
                    }
                    // 标注编辑器已出现，才关闭保底的冻结选区窗口。
                    if let Some(old) = select_slot.borrow_mut().take() {
                        let _ = cx.update(|cx| {
                            old.update(cx, |_v, window, _cx| window.remove_window())
                                .is_ok()
                        });
                    }
                }
                if close_select {
                    if let Some(old) = select_slot.borrow_mut().take() {
                        let _ = cx.update(|cx| {
                            old.update(cx, |_v, window, _cx| window.remove_window())
                                .is_ok()
                        });
                    }
                }
                for path in ocr_requests {
                    let opening = cx.update(|cx| open_ocr_window(cx, path));
                    match opening.await {
                        Ok(handle) => {
                            let _ = cx.update(|cx| {
                                handle.update(cx, |_view, window, _cx| {
                                    window.activate_window();
                                })
                            });
                        }
                        Err(e) => eprintln!("kittytools: 打开 OCR 窗口失败: {e}"),
                    }
                }
                for frame in ocr_frames {
                    let opening = cx.update(|cx| open_ocr_frame_window(cx, frame));
                    match opening.await {
                        Ok(handle) => {
                            let _ = cx.update(|cx| {
                                handle.update(cx, |_view, window, _cx| {
                                    window.activate_window();
                                })
                            });
                        }
                        Err(e) => eprintln!("kittytools: 打开 OCR 窗口失败: {e}"),
                    }
                    // OCR 结果窗已出现，关闭保底的冻结选区窗口。
                    if let Some(old) = select_slot.borrow_mut().take() {
                        let _ = cx.update(|cx| {
                            old.update(cx, |_v, window, _cx| window.remove_window())
                                .is_ok()
                        });
                    }
                }
                for path in pin_requests {
                    let opening = cx.update(|cx| open_pin_window(cx, path));
                    match opening.await {
                        Ok(_handle) => {}
                        Err(e) => eprintln!("kittytools: 打开钉图窗口失败: {e}"),
                    }
                }
                if !longshot_events.is_empty() {
                    let cfg = config::load();
                    for ev in longshot_events {
                        match ev {
                            DaemonEvent::LongShotFrame { session, path, .. } => {
                                longshot.frame(&cfg, &session, &path);
                            }
                            DaemonEvent::LongShotFinish { session } => {
                                longshot.finish(&cfg, &session);
                            }
                            DaemonEvent::LongShotCancel { session } => {
                                longshot.cancel(&cfg, &session);
                            }
                            _ => {}
                        }
                    }
                }
                if toggle_screenshot_history {
                    let existing = screenshot_slot.borrow().clone();
                    let closed = match existing {
                        Some(handle) => cx.update(|cx| {
                            handle
                                .update(cx, |_view, window, _cx| window.remove_window())
                                .is_ok()
                        }),
                        None => false,
                    };
                    if closed {
                        *screenshot_slot.borrow_mut() = None;
                    } else {
                        let opening = cx.update(|cx| {
                            open_screenshot_window(
                                cx,
                                screenshot_store_for_loop.clone(),
                                events_for_launcher.clone(),
                            )
                        });
                        match opening.await {
                            Ok(handle) => {
                                let focused = cx.update(|cx| {
                                    handle
                                        .update(cx, |view, window, cx| {
                                            let focus = view.focus_handle(cx);
                                            window.focus(&focus, cx);
                                            window.activate_window();
                                        })
                                        .is_ok()
                                });
                                if focused {
                                    *screenshot_slot.borrow_mut() = Some(handle);
                                } else {
                                    eprintln!("kittytools: 截图历史窗口创建后立即失效");
                                }
                            }
                            Err(e) => eprintln!("kittytools: 打开截图历史失败: {e}"),
                        }
                    }
                }
                if quit {
                    cx.update(|cx| cx.quit());
                    break;
                }
                if open_main {
                    // 已开着就前置，否则新开一个。
                    let existing = main_slot.borrow().clone();
                    let activated = match existing {
                        Some(handle) => cx.update(|cx| {
                            handle
                                .update(cx, |_view, window, _cx| window.activate_window())
                                .is_ok()
                        }),
                        None => false,
                    };
                    if !activated {
                        let opening = cx.update(|cx| {
                            open_main_window(
                                cx,
                                shared_config_for_loop.clone(),
                                clipboard_store_for_loop.clone(),
                                screenshot_store_for_loop.clone(),
                                translate_store_for_loop.clone(),
                                events_for_launcher.clone(),
                            )
                        });
                        match opening.await {
                            Ok(handle) => {
                                let shown = cx.update(|cx| {
                                    handle
                                        .update(cx, |_view, window, _cx| {
                                            window.activate_window();
                                        })
                                        .is_ok()
                                });
                                if shown {
                                    *main_slot.borrow_mut() = Some(handle);
                                } else {
                                    eprintln!("kittytools: 主窗口创建后立即失效");
                                }
                            }
                            Err(e) => eprintln!("kittytools: 打开主窗口失败: {e}"),
                        }
                    }
                }
                if open_window {
                    let existing = slot.borrow().clone();
                    let activated = match existing {
                        Some(handle) => cx.update(|cx| {
                            handle
                                .update(cx, |_view, window, _cx| window.activate_window())
                                .is_ok()
                        }),
                        None => false,
                    };
                    if !activated {
                        let opening = cx.update(|cx| {
                            open_settings_window(
                                cx,
                                shared_config_for_loop.clone(),
                                clipboard_store_for_loop.clone(),
                                events_for_launcher.clone(),
                            )
                        });
                        match opening.await {
                            Ok(handle) => {
                                let shown = cx.update(|cx| {
                                    handle
                                        .update(cx, |_view, window, _cx| {
                                            window.activate_window();
                                        })
                                        .is_ok()
                                });
                                if shown {
                                    *slot.borrow_mut() = Some(handle);
                                } else {
                                    eprintln!("kittytools: 设置窗口创建后立即失效");
                                }
                            }
                            Err(e) => eprintln!("kittytools: 打开设置窗口失败: {e}"),
                        }
                    }
                }
                if toggle_launcher {
                    // 已开着就关掉（热键切换），否则新开一个面板。
                    let existing = launcher_slot.borrow().clone();
                    let closed = match existing {
                        Some(handle) => cx.update(|cx| {
                            handle
                                .update(cx, |_view, window, _cx| window.remove_window())
                                .is_ok()
                        }),
                        None => false,
                    };
                    if closed {
                        *launcher_slot.borrow_mut() = None;
                    } else {
                        let opening =
                            cx.update(|cx| open_launcher_window(cx, events_for_launcher.clone()));
                        match opening.await {
                            Ok(handle) => {
                                let focused = cx.update(|cx| {
                                    handle
                                        .update(cx, |view, window, cx| {
                                            let focus = view.focus_handle(cx);
                                            window.focus(&focus, cx);
                                            window.activate_window();
                                        })
                                        .is_ok()
                                });
                                if focused {
                                    *launcher_slot.borrow_mut() = Some(handle);
                                } else {
                                    eprintln!("kittytools: 启动器窗口创建后立即失效");
                                }
                            }
                            Err(e) => eprintln!("kittytools: 打开启动器失败: {e}"),
                        }
                    }
                }
                if toggle_clipboard {
                    let existing = clipboard_slot.borrow().clone();
                    let closed = match existing {
                        Some(handle) => cx.update(|cx| {
                            handle
                                .update(cx, |_view, window, _cx| window.remove_window())
                                .is_ok()
                        }),
                        None => false,
                    };
                    if closed {
                        *clipboard_slot.borrow_mut() = None;
                    } else {
                        let opening = cx.update(|cx| {
                            open_clipboard_window(
                                cx,
                                clipboard_store_for_loop.clone(),
                                events_for_launcher.clone(),
                            )
                        });
                        match opening.await {
                            Ok(handle) => {
                                let focused = cx.update(|cx| {
                                    handle
                                        .update(cx, |view, window, cx| {
                                            let focus = view.focus_handle(cx);
                                            window.focus(&focus, cx);
                                            window.activate_window();
                                        })
                                        .is_ok()
                                });
                                if focused {
                                    *clipboard_slot.borrow_mut() = Some(handle);
                                } else {
                                    eprintln!("kittytools: 剪贴板面板创建后立即失效");
                                }
                            }
                            Err(e) => eprintln!("kittytools: 打开剪贴板面板失败: {e}"),
                        }
                    }
                }
                executor.timer(POLL_INTERVAL).await;
            })
            .detach();
        });
}
