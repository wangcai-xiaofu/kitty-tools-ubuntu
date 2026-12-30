//! 翻译浮窗（GPUI，浅色 macOS 风）。
//! 纯逻辑（语言方向、服务请求/解析、缓存、历史库）在 `kitty_core::translate`。

use crate::dbus_server::DaemonEvent;
use crate::style;
use gpui::prelude::*;
use gpui::{
    actions, div, fill, hsla, point, px, relative, rgb, size, AnimationExt, App, Bounds, BoxShadow,
    Context, CursorStyle, Element, ElementId, ElementInputHandler, Entity, EntityInputHandler,
    FocusHandle, Focusable, GlobalElementId, InspectorElementId, KeyBinding, LayoutId, MouseButton,
    MouseDownEvent, PaintQuad, Pixels, Point, ShapedLine, SharedString, SpringAnimation, Style,
    TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window,
};
use kitty_core::config::{self, Config, Language};
use kitty_core::i18n;
use kitty_core::translate::{
    cancel, detect, enabled_services, is_cancelled, is_primary_candidate, providers, resolve,
    run_provider, CancelFlag, CurlTransport, ErrorKind, Lang, Plan, ProviderEvent, TranslateCache,
    TranslateError, TranslateRequest, TranslateStore, TranslationEntry,
};
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

actions!(
    translate,
    [
        Prev,
        Next,
        Confirm,
        Dismiss,
        ToggleFavorite,
        Retry,
        History,
        Undo,
        Backspace,
        Left,
        Right,
        Home,
        End,
        SelectAll,
        Paste,
        Copy,
        Cut,
    ]
);

/// 注册翻译浮窗需要的按键绑定（键盘上下文 `Translate`）。
pub fn bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("up", Prev, Some("Translate")),
        KeyBinding::new("down", Next, Some("Translate")),
        KeyBinding::new("enter", Confirm, Some("Translate")),
        KeyBinding::new("escape", Dismiss, Some("Translate")),
        KeyBinding::new("ctrl-d", ToggleFavorite, Some("Translate")),
        KeyBinding::new("ctrl-r", Retry, Some("Translate")),
        KeyBinding::new("ctrl-h", History, Some("Translate")),
        KeyBinding::new("ctrl-z", Undo, Some("Translate")),
        KeyBinding::new("backspace", Backspace, Some("Translate")),
        KeyBinding::new("left", Left, Some("Translate")),
        KeyBinding::new("right", Right, Some("Translate")),
        KeyBinding::new("home", Home, Some("Translate")),
        KeyBinding::new("end", End, Some("Translate")),
        KeyBinding::new("ctrl-a", SelectAll, Some("Translate")),
        KeyBinding::new("ctrl-v", Paste, Some("Translate")),
        KeyBinding::new("ctrl-c", Copy, Some("Translate")),
        KeyBinding::new("ctrl-x", Cut, Some("Translate")),
    ]
}

// 浅色 macOS 配色。
// 配色取自设计系统（`crate::style`）。
use crate::style::{
    BG, BRAND, BRAND_INK, CARD_BG, DIM, DIVIDER, ERROR, HOVER_FILL, INPUT_BG, MUTED, SELECTED_FILL,
    SELECTED_MUTED, SELECTION_BG, SEG_BG, SEG_HOVER, TEXT, TEXT_SECONDARY, WARNING,
};

const VISIBLE_ROWS: usize = 7;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Translate,
    History,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FieldId {
    Input,
    HistorySearch,
}

#[derive(Debug, Clone, Default)]
struct InputState {
    content: String,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
}

impl InputState {
    fn set(&mut self, text: String) {
        let end = text.len();
        self.content = text;
        self.selected_range = end..end;
        self.selection_reversed = false;
        self.marked_range = None;
    }
    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }
    fn previous_boundary(&self, offset: usize) -> usize {
        self.content[..offset]
            .char_indices()
            .next_back()
            .map(|(i, _)| i)
            .unwrap_or(0)
    }
    fn next_boundary(&self, offset: usize) -> usize {
        match self.content[offset..].chars().next() {
            Some(c) => offset + c.len_utf8(),
            None => self.content.len(),
        }
    }
    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;
        for ch in self.content.chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }
        utf8_offset
    }
    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;
        for ch in self.content.chars() {
            if utf8_count >= offset {
                break;
            }
            utf8_count += ch.len_utf8();
            utf16_offset += ch.len_utf16();
        }
        utf16_offset
    }
    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }
    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range_utf16.start)..self.offset_from_utf16(range_utf16.end)
    }
    fn replace(&mut self, range: Range<usize>, new_text: &str) -> usize {
        self.content = format!(
            "{}{}{}",
            &self.content[..range.start],
            new_text,
            &self.content[range.end..]
        );
        let caret = range.start + new_text.len();
        self.selected_range = caret..caret;
        self.selection_reversed = false;
        self.marked_range = None;
        caret
    }
}

#[derive(Debug, Clone, PartialEq)]
enum CardState {
    Waiting,
    Running { text: String, thinking: bool },
    Done(String),
    Truncated(String),
    Failed(TranslateError),
}

#[derive(Debug, Clone)]
struct Card {
    provider: String,
    state: CardState,
}

fn clean_input(text: &str) -> String {
    text.replace(['\n', '\r'], " ")
}

/// 翻译浮窗根视图；同时是文本输入实体（原文输入 / 历史搜索）。
pub struct TranslatePanel {
    shared_config: Rc<RefCell<Config>>,
    config: Config,
    store: Rc<RefCell<TranslateStore>>,
    _events: Sender<DaemonEvent>,
    focus_handle: FocusHandle,
    mode: Mode,
    active_field: Option<FieldId>,
    input: InputState,
    history_search: InputState,
    last_layout: Option<ShapedLine>,
    last_bounds: Option<Bounds<Pixels>>,
    last_field: Option<FieldId>,
    last_field_layout: Option<ShapedLine>,
    session: u64,
    cancel_flags: Vec<CancelFlag>,
    plan: Plan,
    source: String,
    cards: Vec<Card>,
    primary_recorded: bool,
    history_favorites_only: bool,
    history_entries: Vec<TranslationEntry>,
    history_selected: usize,
    history_scroll_top: usize,
    last_deleted: Option<TranslationEntry>,
    status: Option<String>,
    /// 刚刚复制过译文（按钮显示对勾 1.2 s）
    copied: bool,
    /// 上次发起翻译时的原文（与当前 input 比对，决定是否显示「翻译 ↩」胶囊）
    last_translated: String,
    /// 「⋯」菜单是否展开
    menu_open: bool,
    event_tx: Sender<(u64, ProviderEvent)>,
    cache: TranslateCache,
}

impl TranslatePanel {
    pub fn new(
        shared_config: Rc<RefCell<Config>>,
        store: Rc<RefCell<TranslateStore>>,
        events: Sender<DaemonEvent>,
        initial_text: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let config = shared_config.borrow().clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let event_rx = Arc::new(Mutex::new(rx));
        let rx_for_task = event_rx.clone();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(40))
                .await;
            let drained: Vec<(u64, ProviderEvent)> = match rx_for_task.lock() {
                Ok(rx) => rx.try_iter().collect(),
                Err(_) => Vec::new(),
            };
            let has = !drained.is_empty();
            let result = if has {
                this.update(cx, |panel, cx| panel.apply_events(drained, cx))
            } else {
                this.update(cx, |_panel, _cx| ())
            };
            if result.is_err() {
                break;
            }
        })
        .detach();

        let was_active = Rc::new(std::cell::Cell::new(window.is_window_active()));
        cx.observe_window_activation(window, move |panel, window, cx| {
            if window.is_window_active() {
                crate::ime::switch_english_after_focus(cx);
                was_active.set(true);
            } else if was_active.get() {
                panel.cancel_session();
                window.remove_window();
            }
        })
        .detach();

        let mut panel = TranslatePanel {
            shared_config,
            config,
            store,
            _events: events,
            focus_handle: cx.focus_handle(),
            mode: Mode::Translate,
            active_field: Some(FieldId::Input),
            input: InputState::default(),
            history_search: InputState::default(),
            last_layout: None,
            last_bounds: None,
            last_field: None,
            last_field_layout: None,
            session: 0,
            cancel_flags: Vec::new(),
            plan: Plan {
                from: None,
                to: Lang::ZhHans,
                fell_back: false,
            },
            source: String::new(),
            cards: Vec::new(),
            primary_recorded: false,
            history_favorites_only: false,
            history_entries: Vec::new(),
            history_selected: 0,
            history_scroll_top: 0,
            last_deleted: None,
            status: None,
            copied: false,
            last_translated: String::new(),
            menu_open: false,
            event_tx: tx,
            cache: TranslateCache::new(),
        };
        if let Some(text) = initial_text {
            if !text.trim().is_empty() {
                panel.input.set(clean_input(&text));
                panel.start_translation(cx);
            }
        }
        panel
    }

    /// 外部（热键 / 启动器 / D-Bus）再次请求翻译：带文本则重译，空文本回到输入态。
    pub fn translate_new(
        &mut self,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cleaned = clean_input(&text);
        self.mode = Mode::Translate;
        self.active_field = Some(FieldId::Input);
        self.status = None;
        self.copied = false;
        self.menu_open = false;
        if cleaned.trim().is_empty() {
            self.cancel_session();
            self.input.set(String::new());
            self.cards.clear();
            self.source.clear();
            self.last_translated.clear();
            self.primary_recorded = false;
            cx.notify();
        } else {
            self.input.set(cleaned);
            self.start_translation(cx);
        }
        window.focus(&self.focus_handle, cx);
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn lang(&self) -> Language {
        self.config.language
    }

    fn refresh_config(&mut self) {
        self.config = self.shared_config.borrow().clone();
    }

    fn active_state(&self) -> &InputState {
        match self.active_field {
            Some(FieldId::HistorySearch) => &self.history_search,
            _ => &self.input,
        }
    }

    fn active_state_mut(&mut self) -> &mut InputState {
        match self.active_field {
            Some(FieldId::HistorySearch) => &mut self.history_search,
            _ => &mut self.input,
        }
    }

    fn cancel_session(&mut self) {
        for flag in self.cancel_flags.drain(..) {
            cancel(&flag);
        }
    }

    fn start_translation(&mut self, cx: &mut Context<Self>) {
        let text = self.input.content.trim().to_string();
        self.cancel_session();
        self.session += 1;
        self.cards.clear();
        self.primary_recorded = false;
        self.status = None;
        self.menu_open = false;
        self.source = text.clone();
        self.last_translated = text.clone();
        if text.is_empty() {
            cx.notify();
            return;
        }
        let tcfg = self.config.translate.clone();
        let (first, second) =
            kitty_core::translate::preferred_pair(tcfg.first_lang, tcfg.second_lang);
        let detected = detect(&text);
        let plan = resolve(tcfg.source_lang, tcfg.target_lang, detected, first, second);
        self.plan = plan;
        let now = kitty_core::launcher::now();
        let mut cards: Vec<Card> = Vec::new();
        let mut pending: Vec<String> = Vec::new();
        for service in enabled_services(&tcfg) {
            if providers::is_dictionary(&service) && !providers::is_word_like(&text) {
                continue;
            }
            if let Some(hit) = self
                .cache
                .get(&service, &text, plan.from, plan.to, now)
                .map(|s| s.to_string())
            {
                cards.push(Card {
                    provider: service,
                    state: CardState::Done(hit),
                });
                continue;
            }
            cards.push(Card {
                provider: service.clone(),
                state: CardState::Waiting,
            });
            pending.push(service);
        }
        self.cards = cards;
        // 折叠着的服务不自动翻译，点开时再按需发起。
        for service in pending {
            if self.is_collapsed(&service) {
                continue;
            }
            if let Some(index) = self.cards.iter().position(|c| c.provider == service) {
                self.spawn_service(index);
            }
        }
        // 若全部命中缓存且已有主结果，立刻写历史。
        self.maybe_record_primary(cx);
        cx.notify();
    }

    /// 对指定卡片对应的服务发起一次请求（会话号 / 原文 / 语言方向取当前状态）。
    fn spawn_service(&mut self, index: usize) {
        let Some(service) = self.cards.get(index).map(|c| c.provider.clone()) else {
            return;
        };
        self.cards[index].state = CardState::Waiting;
        let tx = self.event_tx.clone();
        let flag: CancelFlag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.cancel_flags.push(flag.clone());
        let req = TranslateRequest::new(self.source.clone(), self.plan.from, self.plan.to);
        let session = self.session;
        std::thread::spawn(move || {
            let cancelled = {
                let f = flag.clone();
                move || is_cancelled(&f)
            };
            run_provider(&service, &req, &CurlTransport, &cancelled, &mut |ev| {
                let _ = tx.send((session, ev));
            });
        });
    }

    fn is_collapsed(&self, service: &str) -> bool {
        self.config
            .translate
            .collapsed_services
            .lines()
            .any(|line| line.trim() == service)
    }

    /// 开 / 收某张结果卡：折叠状态写入配置并落盘；展开时若该服务还没翻译过则按需发起。
    fn toggle_collapsed(&mut self, service: &str, cx: &mut Context<Self>) {
        let mut list: Vec<String> = self
            .config
            .translate
            .collapsed_services
            .lines()
            .map(|line| line.trim().to_string())
            .filter(|line| !line.is_empty())
            .collect();
        let was_collapsed = list.iter().any(|s| s == service);
        if was_collapsed {
            list.retain(|s| s != service);
        } else {
            list.push(service.to_string());
        }
        {
            let mut cfg = self.shared_config.borrow_mut();
            cfg.translate.collapsed_services = list.join("\n");
            if let Err(e) = config::save(&cfg) {
                eprintln!("kittytools: 保存翻译折叠状态失败: {e}");
            }
        }
        self.refresh_config();
        if was_collapsed && !self.source.trim().is_empty() {
            if let Some(index) = self.cards.iter().position(|c| c.provider == service) {
                if matches!(self.cards[index].state, CardState::Waiting) {
                    self.spawn_service(index);
                }
            }
        }
        cx.notify();
    }

    fn set_copy_to_translate(&mut self, enabled: bool, cx: &mut Context<Self>) {
        {
            let mut cfg = self.shared_config.borrow_mut();
            cfg.translate.copy_to_translate = enabled;
            if let Err(e) = config::save(&cfg) {
                eprintln!("kittytools: 保存「复制即译」失败: {e}");
            }
        }
        self.refresh_config();
        cx.notify();
    }

    fn translation_in_progress(&self) -> bool {
        self.cards.iter().any(|card| {
            matches!(card.state, CardState::Waiting | CardState::Running { .. })
                && !self.is_collapsed(&card.provider)
        })
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        self.cache.clear();
        self.start_translation(cx);
    }

    fn apply_events(&mut self, events: Vec<(u64, ProviderEvent)>, cx: &mut Context<Self>) {
        let mut changed = false;
        for (session, event) in events {
            if session != self.session {
                continue;
            }
            changed = true;
            match event {
                ProviderEvent::Delta {
                    provider,
                    text,
                    thinking,
                } => {
                    if let Some(card) = self.cards.iter_mut().find(|c| c.provider == provider) {
                        card.state = CardState::Running { text, thinking };
                    }
                }
                ProviderEvent::Done { provider, text } => {
                    if let Some(card) = self.cards.iter_mut().find(|c| c.provider == provider) {
                        card.state = CardState::Done(text.clone());
                    }
                    let now = kitty_core::launcher::now();
                    self.cache
                        .put(&provider, &self.source, self.plan.from, self.plan.to, text, now);
                    self.maybe_record_primary(cx);
                }
                ProviderEvent::Truncated { provider, text } => {
                    if let Some(card) = self.cards.iter_mut().find(|c| c.provider == provider) {
                        card.state = CardState::Truncated(text);
                    }
                }
                ProviderEvent::Failed { provider, error } => {
                    if let Some(card) = self.cards.iter_mut().find(|c| c.provider == provider) {
                        card.state = CardState::Failed(error);
                    }
                }
            }
        }
        if changed {
            cx.notify();
        }
    }

    /// 第一个成功的主结果（按卡片顺序）写历史；截断与词典卡不算。
    fn maybe_record_primary(&mut self, cx: &mut Context<Self>) {
        if self.primary_recorded || self.source.trim().is_empty() {
            return;
        }
        let found = self.cards.iter().find_map(|card| {
            if !is_primary_candidate(&card.provider) {
                return None;
            }
            match &card.state {
                CardState::Done(text) => Some((card.provider.clone(), text.clone())),
                _ => None,
            }
        });
        let Some((provider, text)) = found else {
            return;
        };
        self.primary_recorded = true;
        let now = kitty_core::launcher::now();
        let result = self.store.borrow_mut().add(
            &self.source,
            self.plan.to.code(),
            &text,
            &provider,
            now,
        );
        if let Err(e) = result {
            eprintln!("kittytools: 写入翻译历史失败: {e}");
            self.status = Some(i18n::t("settings.save_failed", self.lang()).to_string());
            cx.notify();
        }
    }

    /// 主结果文本（按卡片顺序第一个 Done / Truncated 的非词典卡）。
    fn primary_text(&self) -> Option<String> {
        for card in &self.cards {
            if !is_primary_candidate(&card.provider) {
                continue;
            }
            match &card.state {
                CardState::Done(text) | CardState::Truncated(text) if !text.is_empty() => {
                    return Some(text.clone());
                }
                _ => {}
            }
        }
        None
    }

    fn copy_primary(&mut self, lang: Language, cx: &mut Context<Self>) {
        let Some(text) = self.primary_text() else {
            return;
        };
        match write_clipboard(&["--type", "text/plain"], text.as_bytes()) {
            Ok(()) => {
                self.status = Some(i18n::t("translate.copied", lang).to_string());
                notify(lang, "translate.copied");
                self.copied = true;
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(1200))
                        .await;
                    let _ = this.update(cx, |panel, cx| {
                        panel.copied = false;
                        cx.notify();
                    });
                })
                .detach();
            }
            Err(e) => {
                eprintln!("kittytools: 写入剪贴板失败: {e}");
            }
        }
        cx.notify();
    }

    fn set_direction(&mut self, source: Option<Lang>, target: Option<Lang>, cx: &mut Context<Self>) {
        {
            let mut cfg = self.shared_config.borrow_mut();
            cfg.translate.source_lang = source;
            cfg.translate.target_lang = target;
            if let Err(e) = config::save(&cfg) {
                eprintln!("kittytools: 保存翻译语言方向失败: {e}");
            }
        }
        self.refresh_config();
        if !self.input.content.trim().is_empty() {
            self.start_translation(cx);
        } else {
            cx.notify();
        }
    }

    fn cycle_source(&mut self, cx: &mut Context<Self>) {
        let next = match self.config.translate.source_lang {
            None => Some(Lang::ZhHans),
            Some(Lang::ZhHans) => Some(Lang::En),
            Some(Lang::En) => None,
        };
        let target = self.config.translate.target_lang;
        self.set_direction(next, target, cx);
    }

    fn cycle_target(&mut self, cx: &mut Context<Self>) {
        let next = match self.config.translate.target_lang {
            None => Some(Lang::ZhHans),
            Some(Lang::ZhHans) => Some(Lang::En),
            Some(Lang::En) => None,
        };
        let source = self.config.translate.source_lang;
        self.set_direction(source, next, cx);
    }

    fn swap_languages(&mut self, cx: &mut Context<Self>) {
        let (first, second) =
            kitty_core::translate::preferred_pair(self.config.translate.first_lang, self.config.translate.second_lang);
        let detected = detect(&self.input.content);
        let plan = resolve(
            self.config.translate.source_lang,
            self.config.translate.target_lang,
            detected,
            first,
            second,
        );
        let from = plan.from.or(detected).unwrap_or(first);
        self.set_direction(Some(plan.to), Some(from), cx);
    }

    fn open_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.mode = Mode::History;
        self.active_field = Some(FieldId::HistorySearch);
        self.history_selected = 0;
        self.history_scroll_top = 0;
        self.status = None;
        self.history_search.set(String::new());
        self.reload_history(cx);
        window.focus(&self.focus_handle, cx);
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn reload_history(&mut self, cx: &mut Context<Self>) {
        let query = self.history_search.content.clone();
        let fav = self.history_favorites_only;
        let result = self.store.borrow().list(&query, fav);
        self.history_entries = match result {
            Ok(list) => list,
            Err(e) => {
                eprintln!("kittytools: 读取翻译历史失败: {e}");
                Vec::new()
            }
        };
        if self.history_selected >= self.history_entries.len() {
            self.history_selected = self.history_entries.len().saturating_sub(1);
        }
        if self.history_scroll_top > self.history_selected {
            self.history_scroll_top = self.history_selected;
        }
        cx.notify();
    }

    fn ensure_history_visible(&mut self) {
        if self.history_selected < self.history_scroll_top {
            self.history_scroll_top = self.history_selected;
        }
        if self.history_selected >= self.history_scroll_top + VISIBLE_ROWS {
            self.history_scroll_top = self.history_selected + 1 - VISIBLE_ROWS;
        }
    }

    fn close_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.mode = Mode::Translate;
        self.active_field = Some(FieldId::Input);
        self.status = None;
        window.focus(&self.focus_handle, cx);
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn load_entry(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.history_entries.get(index).cloned() else {
            return;
        };
        self.input.set(clean_input(&entry.source));
        let target = Lang::parse_code(&entry.target);
        self.mode = Mode::Translate;
        self.active_field = Some(FieldId::Input);
        self.set_direction(None, target, cx);
        window.focus(&self.focus_handle, cx);
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn toggle_history_favorite(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(entry) = self.history_entries.get(index).cloned() else {
            return;
        };
        let new_value = !entry.favorite;
        if self
            .store
            .borrow_mut()
            .set_favorite(entry.id, new_value)
            .is_ok()
        {
            self.status = Some(
                i18n::t(
                    if new_value {
                        "translate.favorited"
                    } else {
                        "translate.unfavorited"
                    },
                    self.lang(),
                )
                .to_string(),
            );
            self.reload_history(cx);
        }
    }

    fn delete_history(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(entry) = self.history_entries.get(index).cloned() else {
            return;
        };
        let deleted = self.store.borrow_mut().delete(entry.id);
        if let Ok(Some(removed)) = deleted {
            self.last_deleted = Some(removed);
            self.status = Some(i18n::t("translate.history.deleted", self.lang()).to_string());
            self.reload_history(cx);
        }
    }

    fn undo_delete(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = self.last_deleted.take() else {
            return;
        };
        let restored = self.store.borrow_mut().restore(&entry);
        if restored.is_ok() {
            self.status = None;
            self.reload_history(cx);
        }
    }

    fn clear_non_favorites(&mut self, cx: &mut Context<Self>) {
        let cleared = self.store.borrow_mut().clear_non_favorites();
        if let Ok(n) = cleared {
            self.status = Some(
                i18n::t("translate.history.cleared", self.lang()).replace("{count}", &n.to_string()),
            );
            self.reload_history(cx);
        }
    }

    fn export(&mut self, anki: bool, cx: &mut Context<Self>) {
        let ui = self.lang();
        let entries = {
            let store = self.store.borrow();
            store
                .list(&self.history_search.content, self.history_favorites_only)
                .unwrap_or_default()
        };
        let body = if anki {
            kitty_core::translate::store::tsv(&entries)
        } else {
            let offset = kitty_core::translate::store::local_offset_secs();
            kitty_core::translate::store::csv(&entries, ui, offset)
        };
        let stamp = kitty_core::translate::store::format_time(
            kitty_core::translate::store::now_secs(),
            kitty_core::translate::store::local_offset_secs(),
        )
        .replace([' ', ':'], "-");
        let ext = if anki { "tsv" } else { "csv" };
        let path = kitty_core::storage::config_dir().join(format!("translations-{stamp}.{ext}"));
        let result = std::fs::create_dir_all(kitty_core::storage::config_dir())
            .and_then(|_| std::fs::write(&path, body));
        match result {
            Ok(()) => {
                self.status = Some(
                    i18n::t("translate.history.exported", ui)
                        .replace("{path}", &path.display().to_string()),
                );
            }
            Err(e) => {
                eprintln!("kittytools: 导出翻译历史失败: {e}");
                self.status = Some(i18n::t("settings.save_failed", ui).to_string());
            }
        }
        cx.notify();
    }

    // —— 键盘动作 ——

    fn prev(&mut self, _: &Prev, _window: &mut Window, cx: &mut Context<Self>) {
        if self.mode != Mode::History || self.history_entries.is_empty() {
            return;
        }
        if self.history_selected > 0 {
            self.history_selected -= 1;
        }
        self.ensure_history_visible();
        self.status = None;
        cx.notify();
    }

    fn next(&mut self, _: &Next, _window: &mut Window, cx: &mut Context<Self>) {
        if self.mode != Mode::History || self.history_entries.is_empty() {
            return;
        }
        if self.history_selected + 1 < self.history_entries.len() {
            self.history_selected += 1;
        }
        self.ensure_history_visible();
        self.status = None;
        cx.notify();
    }

    fn confirm(&mut self, _: &Confirm, window: &mut Window, cx: &mut Context<Self>) {
        match self.mode {
            Mode::Translate => self.start_translation(cx),
            Mode::History => self.load_entry(self.history_selected, window, cx),
        }
    }

    fn dismiss(&mut self, _: &Dismiss, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu_open {
            self.menu_open = false;
            cx.notify();
            return;
        }
        if self.mode == Mode::History {
            self.close_history(window, cx);
        } else {
            self.cancel_session();
            window.remove_window();
        }
    }

    fn toggle_favorite(&mut self, _: &ToggleFavorite, _window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == Mode::History {
            self.toggle_history_favorite(self.history_selected, cx);
        }
    }

    fn retry_action(&mut self, _: &Retry, _window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == Mode::Translate {
            self.retry(cx);
        }
    }

    fn history_action(&mut self, _: &History, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == Mode::History {
            self.close_history(window, cx);
        } else {
            self.open_history(window, cx);
        }
    }

    fn undo(&mut self, _: &Undo, _window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == Mode::History {
            self.undo_delete(cx);
        }
    }

    fn move_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        let state = self.active_state_mut();
        state.selected_range = offset..offset;
        state.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        let empty = self.active_state().selected_range.is_empty();
        if empty {
            let cur = self.active_state().cursor_offset();
            let prev = self.active_state().previous_boundary(cur);
            self.move_to(prev, window, cx);
        } else {
            let start = self.active_state().selected_range.start;
            self.move_to(start, window, cx);
        }
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        let empty = self.active_state().selected_range.is_empty();
        if empty {
            let end = self.active_state().selected_range.end;
            let next = self.active_state().next_boundary(end);
            self.move_to(next, window, cx);
        } else {
            let end = self.active_state().selected_range.end;
            self.move_to(end, window, cx);
        }
    }

    fn home(&mut self, _: &Home, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, window, cx);
    }

    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<Self>) {
        let end = self.active_state().content.len();
        self.move_to(end, window, cx);
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        let end = self.active_state().content.len();
        self.active_state_mut().selected_range = 0..end;
        self.active_state_mut().selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_state().selected_range.is_empty() {
            let cur = self.active_state().cursor_offset();
            let prev = self.active_state().previous_boundary(cur);
            if prev == cur {
                window.play_system_bell();
                return;
            }
            let st = self.active_state_mut();
            st.selected_range = prev..cur;
            st.selection_reversed = false;
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let text = clean_input(&text);
            self.replace_text_in_range(None, &text, window, cx);
        }
    }

    fn copy(&mut self, _: &Copy, _window: &mut Window, cx: &mut Context<Self>) {
        if self.active_field == Some(FieldId::Input) && self.active_state().selected_range.is_empty()
        {
            self.copy_primary(self.lang(), cx);
            return;
        }
        let text = {
            let st = self.active_state();
            st.content[st.selected_range.clone()].to_string()
        };
        if !text.is_empty() {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        let text = {
            let st = self.active_state();
            st.content[st.selected_range.clone()].to_string()
        };
        if !text.is_empty() {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
            self.replace_text_in_range(None, "", window, cx);
        }
    }

    fn on_panel_down(&mut self, _: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        self.menu_open = false;
        cx.stop_propagation();
        cx.notify();
    }

    fn on_backdrop_down(&mut self, _: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_session();
        let _ = cx;
        window.remove_window();
    }

    fn on_field_down(
        &mut self,
        field: FieldId,
        _: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_field = Some(field);
        window.focus(&self.focus_handle, cx);
        window.notify_text_input_changed(&self.focus_handle);
        cx.stop_propagation();
        cx.notify();
    }

    fn input_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == Mode::History {
            self.history_selected = 0;
            self.history_scroll_top = 0;
            self.status = None;
            self.reload_history(cx);
        } else {
            self.status = None;
            cx.notify();
        }
        window.notify_text_input_changed(&self.focus_handle);
    }

    fn sync_field_layout(
        &mut self,
        field: FieldId,
        line: ShapedLine,
        bounds: Bounds<Pixels>,
    ) {
        self.last_field = Some(field);
        self.last_field_layout = Some(line);
        self.last_layout = self.last_field_layout.clone();
        self.last_bounds = Some(bounds);
    }
}

impl EntityInputHandler for TranslatePanel {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let st = self.active_state();
        let range = st.range_from_utf16(&range_utf16);
        actual_range.replace(st.range_to_utf16(&range));
        Some(st.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let st = self.active_state();
        Some(UTF16Selection {
            range: st.range_to_utf16(&st.selected_range),
            reversed: st.selection_reversed,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let st = self.active_state_mut();
        st.selected_range = st.range_from_utf16(&range_utf16);
        st.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn text_length_utf16(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<usize> {
        Some(self.active_state().content.encode_utf16().count())
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        let st = self.active_state();
        st.marked_range.as_ref().map(|r| st.range_to_utf16(r))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.active_state_mut().marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = {
            let st = self.active_state();
            range_utf16
                .as_ref()
                .map(|r| st.range_from_utf16(r))
                .or_else(|| st.marked_range.clone())
                .unwrap_or_else(|| st.selected_range.clone())
        };
        self.active_state_mut().replace(range, new_text);
        self.input_changed(window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (range, insertion_start_utf16) = {
            let st = self.active_state();
            let range = range_utf16
                .as_ref()
                .map(|r| st.range_from_utf16(r))
                .or_else(|| st.marked_range.clone())
                .unwrap_or_else(|| st.selected_range.clone());
            let start = st.offset_to_utf16(range.start);
            (range, start)
        };
        let st = self.active_state_mut();
        st.content = format!(
            "{}{}{}",
            &st.content[..range.start],
            new_text,
            &st.content[range.end..]
        );
        if new_text.is_empty() {
            st.marked_range = None;
        } else {
            st.marked_range = Some(range.start..range.start + new_text.len());
        }
        let inserted_len_utf16 = new_text.encode_utf16().count();
        st.selected_range = new_selected_range_utf16
            .map(|selected| {
                st.range_from_utf16(
                    &(insertion_start_utf16 + selected.start.min(inserted_len_utf16)
                        ..insertion_start_utf16 + selected.end.min(inserted_len_utf16)),
                )
            })
            .unwrap_or_else(|| {
                let caret = range.start + new_text.len();
                caret..caret
            });
        st.selection_reversed = false;
        self.input_changed(window, cx);
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let st = self.active_state();
        let last_layout = self.last_layout.as_ref()?;
        if last_layout.text.as_ref() != st.content.as_str() {
            return None;
        }
        let range = st.range_from_utf16(&range_utf16);
        Some(Bounds::from_corners(
            point(
                bounds.left() + last_layout.x_for_index(range.start),
                bounds.top(),
            ),
            point(
                bounds.left() + last_layout.x_for_index(range.end),
                bounds.bottom(),
            ),
        ))
    }

    fn selection_bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(range_utf16, bounds, window, cx)
            .into_iter()
            .collect()
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let st = self.active_state();
        let line_point = self.last_bounds?.localize(&point)?;
        let last_layout = self.last_layout.as_ref()?;
        if last_layout.text.as_ref() != st.content.as_str() {
            return None;
        }
        let utf8_index = last_layout.closest_index_for_x(line_point.x);
        Some(st.offset_to_utf16(utf8_index))
    }
}

impl Focusable for TranslatePanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for TranslatePanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh_config();
        let lang = self.lang();
        let width = px(self.config.translate.panel_width as f32);
        let content = match self.mode {
            Mode::Translate => self.render_translate(lang, width, window, cx),
            Mode::History => self.render_history(lang, width, cx),
        };
        div()
            .id("translate-root")
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .pt(px(110.0))
            .key_context("Translate")
            .track_focus(&self.focus_handle)
            .cursor(CursorStyle::Arrow)
            .on_action(cx.listener(Self::prev))
            .on_action(cx.listener(Self::next))
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::dismiss))
            .on_action(cx.listener(Self::toggle_favorite))
            .on_action(cx.listener(Self::retry_action))
            .on_action(cx.listener(Self::history_action))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_backdrop_down))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .with_animation("translate-window-in", style::fade_in(), |el, t| {
                        el.opacity(t)
                    })
                    .child(content),
            )
            .into_any_element()
    }
}

fn panel_base(width: Pixels) -> gpui::Div {
    style::panel_base().w(width)
}

/// 绘制单行输入框的文字、光标与选区。
struct FieldElement {
    panel: Entity<TranslatePanel>,
    field: FieldId,
    placeholder: SharedString,
}

struct FieldPrepaint {
    line: Option<ShapedLine>,
    cursor: Option<PaintQuad>,
    selection: Option<PaintQuad>,
}

impl Element for FieldElement {
    type RequestLayoutState = ();
    type PrepaintState = FieldPrepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = window.line_height().into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let panel = self.panel.read(cx);
        let state = match self.field {
            FieldId::Input => &panel.input,
            FieldId::HistorySearch => &panel.history_search,
        };
        let content = SharedString::from(state.content.clone());
        let placeholder = self.placeholder.clone();
        let selected_range = state.selected_range.clone();
        let cursor = state.cursor_offset();
        let marked_range = state.marked_range.clone();
        let style = window.text_style();

        let (display_text, text_color): (SharedString, gpui::Hsla) = if content.is_empty() {
            (placeholder, rgb(DIM).into())
        } else {
            (content.clone(), style.color)
        };

        let run = TextRun {
            len: display_text.len(),
            font: style.font(),
            color: text_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = if let Some(marked) = marked_range.as_ref() {
            vec![
                TextRun {
                    len: marked.start,
                    ..run.clone()
                },
                TextRun {
                    len: marked.end.saturating_sub(marked.start),
                    underline: Some(UnderlineStyle {
                        color: Some(run.color),
                        thickness: px(1.0),
                        wavy: false,
                    }),
                    ..run.clone()
                },
                TextRun {
                    len: display_text.len().saturating_sub(marked.end),
                    ..run
                },
            ]
            .into_iter()
            .filter(|r| r.len > 0)
            .collect()
        } else {
            vec![run]
        };

        let font_size = style.font_size.to_pixels(window.rem_size());
        let line = window
            .text_system()
            .shape_line(display_text, font_size, &runs, None);
        let cursor_pos = line.x_for_index(cursor);
        let (selection, cursor_quad) = if content.is_empty() {
            (
                None,
                Some(fill(
                    Bounds::new(
                        point(bounds.left(), bounds.top()),
                        size(px(2.0), bounds.bottom() - bounds.top()),
                    ),
                    rgb(BRAND),
                )),
            )
        } else if selected_range.is_empty() {
            (
                None,
                Some(fill(
                    Bounds::new(
                        point(bounds.left() + cursor_pos, bounds.top()),
                        size(px(2.0), bounds.bottom() - bounds.top()),
                    ),
                    rgb(BRAND),
                )),
            )
        } else {
            (
                Some(fill(
                    Bounds::from_corners(
                        point(
                            bounds.left() + line.x_for_index(selected_range.start),
                            bounds.top(),
                        ),
                        point(
                            bounds.left() + line.x_for_index(selected_range.end),
                            bounds.bottom(),
                        ),
                    ),
                    rgb(SELECTION_BG),
                )),
                None,
            )
        };
        FieldPrepaint {
            line: Some(line),
            cursor: cursor_quad,
            selection,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.panel.read(cx).focus_handle.clone();
        let is_active = self.panel.read(cx).active_field == Some(self.field);
        if is_active {
            window.handle_input(
                &focus_handle,
                ElementInputHandler::new(bounds, self.panel.clone()),
                cx,
            );
        }
        if let Some(selection) = prepaint.selection.take() {
            window.paint_quad(selection);
        }
        let line = prepaint.line.take().unwrap();
        line.paint(
            bounds.origin,
            window.line_height(),
            TextAlign::Left,
            None,
            window,
            cx,
        )
        .ok();
        if is_active && focus_handle.is_focused(window) {
            if let Some(cursor) = prepaint.cursor.take() {
                window.paint_quad(cursor);
            }
        }
        self.panel.update(cx, |panel, _cx| {
            panel.sync_field_layout(self.field, line, bounds);
        });
    }
}

impl TranslatePanel {
    fn lang_pill(
        &self,
        label: String,
        tag: Option<String>,
        active: bool,
        cx: &mut Context<Self>,
        which: u8,
    ) -> gpui::AnyElement {
        let mut inner = div().flex().items_center().gap(px(4.0)).child(label);
        if let Some(tag) = tag {
            inner = inner.child(
                div()
                    .text_xs()
                    .text_color(rgb(if active { style::ON_BRAND } else { MUTED }))
                    .child(tag),
            );
        }
        div()
            .id(("translate-lang-pill", which as usize))
            .h(px(28.0))
            .px_3()
            .rounded(px(14.0))
            .flex()
            .items_center()
            .text_sm()
            .text_color(rgb(if active { style::ON_BRAND } else { TEXT_SECONDARY }))
            .bg(rgb(if active { BRAND } else { SEG_BG }))
            .when(active, |el| {
                el.shadow(vec![BoxShadow::new(
                    px(0.0),
                    px(1.0),
                    hsla(0.0, 0.0, 0.0, 0.16),
                )
                .blur_radius(px(3.0))])
            })
            .hover(move |s| s.bg(rgb(if active { BRAND } else { SEG_HOVER })))
            .child(inner)
            .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _window, cx| {
                if which == 0 {
                    this.cycle_source(cx);
                } else {
                    this.cycle_target(cx);
                }
            }))
            .into_any_element()
    }

    fn lang_label(&self, lang: Option<Lang>, ui: Language) -> String {
        match lang {
            None => i18n::t("translate.lang.auto", ui).to_string(),
            Some(l) => l.short_title(ui).to_string(),
        }
    }

    fn render_translate(
        &mut self,
        lang: Language,
        width: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let tcfg = self.config.translate.clone();
        let source_label = self.lang_label(tcfg.source_lang, lang);
        // 目标胶囊显示实际语言；自动时带「自动」小标签。
        let target_label = match tcfg.target_lang {
            Some(l) => l.short_title(lang).to_string(),
            None => self.plan.to.short_title(lang).to_string(),
        };
        let target_tag = if tcfg.target_lang.is_none() {
            Some(i18n::t("translate.lang.auto", lang).to_string())
        } else {
            None
        };
        let font_size = tcfg.font_size.max(11.0) as f32;
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(self.lang_pill(
                        source_label,
                        None,
                        tcfg.source_lang.is_some(),
                        cx,
                        0,
                    ))
                    .child(
                        div()
                            .id("translate-swap")
                            .size(px(28.0))
                            .rounded(px(14.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_sm()
                            .text_color(rgb(MUTED))
                            .bg(rgb(SEG_BG))
                            .hover(|s| s.bg(rgb(SEG_HOVER)).text_color(rgb(TEXT)))
                            .child("⇄")
                            .on_click(cx.listener(|this, _: &gpui::ClickEvent, _w, cx| {
                                this.swap_languages(cx);
                            })),
                    )
                    .child(self.lang_pill(
                        target_label,
                        target_tag,
                        tcfg.target_lang.is_some(),
                        cx,
                        1,
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .when(tcfg.copy_to_translate, |el| {
                        el.child(
                            div()
                                .id("translate-copy-to-translate")
                                .h(px(28.0))
                                .px_3()
                                .rounded(px(14.0))
                                .flex()
                                .items_center()
                                .text_sm()
                                .text_color(rgb(style::ON_BRAND))
                                .bg(rgb(BRAND))
                                .cursor(CursorStyle::PointingHand)
                                .child(i18n::t("translate.copy_to_translate", lang))
                                .on_click(cx.listener(|this, _: &gpui::ClickEvent, _w, cx| {
                                    cx.stop_propagation();
                                    this.set_copy_to_translate(false, cx);
                                })),
                        )
                    })
                    .child(
                        div()
                            .id("translate-more")
                            .size(px(28.0))
                            .rounded(px(14.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_sm()
                            .text_color(rgb(TEXT_SECONDARY))
                            .bg(rgb(SEG_BG))
                            .hover(|s| s.bg(rgb(SEG_HOVER)))
                            .child("⋯")
                            .on_click(cx.listener(|this, _: &gpui::ClickEvent, _w, cx| {
                                cx.stop_propagation();
                                this.menu_open = !this.menu_open;
                                cx.notify();
                            })),
                    ),
            );

        let focused =
            self.active_field == Some(FieldId::Input) && self.focus_handle.is_focused(window);
        let input_box = div()
            .px_3()
            .py_2()
            .rounded(px(style::RADIUS_CARD))
            .bg(rgb(INPUT_BG))
            .border_1()
            .border_color(rgb(if focused { BRAND } else { DIVIDER }))
            .flex()
            .items_center()
            .text_color(rgb(TEXT))
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    this.on_field_down(FieldId::Input, ev, window, cx);
                }),
            )
            .child(
                div()
                    .w_full()
                    .line_height(px(font_size + 9.0))
                    .text_size(px(font_size))
                    .child(FieldElement {
                        panel: cx.entity(),
                        field: FieldId::Input,
                        placeholder: SharedString::from(i18n::t("translate.placeholder", lang)),
                    }),
            );

        let mut cards_el = div().p_3().flex().flex_col().gap_2();
        if self.cards.is_empty() {
            cards_el = cards_el.child(
                div()
                    .py_4()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child(i18n::t("translate.hint.input", lang)),
            );
        }
        let primary_index = self.cards.iter().position(|c| {
            is_primary_candidate(&c.provider)
                && matches!(c.state, CardState::Done(_) | CardState::Truncated(_))
        });
        for (index, card) in self.cards.clone().iter().enumerate() {
            let name = providers::display_name(&card.provider, lang);
            let is_dict = providers::is_dictionary(&card.provider);
            let running = matches!(card.state, CardState::Running { .. });
            let collapsed = self.is_collapsed(&card.provider);
            let provider_for_toggle = card.provider.clone();
            let (body, body_color, note, note_color): (String, u32, Option<String>, u32) =
                match &card.state {
                    CardState::Waiting => (
                        i18n::t("translate.thinking", lang).to_string(),
                        MUTED,
                        None,
                        MUTED,
                    ),
                    CardState::Running { text, thinking } => {
                        let shown = if text.is_empty() {
                            if *thinking {
                                format!("{}…", i18n::t("translate.thinking", lang))
                            } else {
                                "…".to_string()
                            }
                        } else {
                            format!("{text}▍")
                        };
                        (shown, TEXT, None, MUTED)
                    }
                    CardState::Done(text) => (text.clone(), TEXT, None, MUTED),
                    CardState::Truncated(text) => (
                        text.clone(),
                        TEXT,
                        Some(i18n::t("translate.truncated", lang).to_string()),
                        WARNING,
                    ),
                    CardState::Failed(error) => {
                        let color = match error.kind {
                            ErrorKind::Config => WARNING,
                            _ => ERROR,
                        };
                        (error.display(lang), color, None, MUTED)
                    }
                };
            let mut card_el = div()
                .rounded(px(style::RADIUS_CARD))
                .bg(rgb(CARD_BG))
                .border_1()
                .border_color(rgb(DIVIDER))
                .px_3()
                .py_2()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child(if is_dict {
                                    format!(
                                        "{} · {}",
                                        name,
                                        i18n::t("settings.translate.service.youdao.hint", lang)
                                    )
                                } else {
                                    name.to_string()
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .id(("card-collapse", index))
                                        .text_xs()
                                        .text_color(rgb(MUTED))
                                        .cursor(CursorStyle::PointingHand)
                                        .child(if collapsed { "▸" } else { "▾" })
                                        .on_click(cx.listener(
                                            move |this, _: &gpui::ClickEvent, _w, cx| {
                                                cx.stop_propagation();
                                                this.toggle_collapsed(&provider_for_toggle, cx);
                                            },
                                        )),
                                )
                                .when(matches!(card.state, CardState::Done(_)), |el| {
                                    el.child(
                                        div()
                                            .id(("card-copy", index))
                                            .text_xs()
                                            .text_color(rgb(BRAND_INK))
                                            .cursor(CursorStyle::PointingHand)
                                            .child(if self.copied && primary_index == Some(index) {
                                                "✓".to_string()
                                            } else {
                                                i18n::t("translate.copy", lang).to_string()
                                            })
                                            .on_click(cx.listener(
                                                move |this, _: &gpui::ClickEvent, _w, cx| {
                                                    this.copy_primary(lang, cx);
                                                },
                                            )),
                                    )
                                })
                                .when(matches!(card.state, CardState::Failed(_) | CardState::Truncated(_)), |el| {
                                    el.child(
                                        div()
                                            .id(("card-retry", index))
                                            .text_xs()
                                            .text_color(rgb(BRAND_INK))
                                            .cursor(CursorStyle::PointingHand)
                                            .child(i18n::t("translate.retry", lang))
                                            .on_click(cx.listener(
                                                move |this, _: &gpui::ClickEvent, _w, cx| {
                                                    this.retry(cx);
                                                },
                                            )),
                                    )
                                }),
                        ),
                );
            if !collapsed {
                let mut body_el = div().flex().flex_col().gap_1().child(
                    div()
                        .text_size(px(font_size))
                        .line_height(px(font_size + 6.0))
                        .text_color(rgb(body_color))
                        .child(body),
                );
                if let Some(note) = note {
                    body_el = body_el
                        .child(div().text_xs().text_color(rgb(note_color)).child(note));
                }
                card_el = card_el.child(body_el.with_animation(
                    ("translate-card-body", index),
                    style::fade_in(),
                    |el, t| el.opacity(t),
                ));
            }
            if running {
                cards_el = cards_el.child(
                    card_el
                        .with_animation(
                            ("translate-card-running", index),
                            style::shimmer(),
                            |el, t| el.opacity(0.72 + 0.28 * t),
                        )
                        .into_any_element(),
                );
            } else {
                cards_el = cards_el.child(
                    card_el
                        .with_animation(
                            ("translate-card-in", index),
                            style::fade_in(),
                            |el, t| el.opacity(t),
                        )
                        .into_any_element(),
                );
            }
        }

        let status = self.status.clone();
        let footer = style::footbar(
            div()
                .text_color(rgb(if status.is_some() { BRAND_INK } else { MUTED }))
                .child(
                    status.unwrap_or_else(|| i18n::t("translate.hint.result", lang).to_string()),
                ),
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_color(rgb(MUTED))
                        .child(match self.plan.to {
                            Lang::ZhHans => self.plan.to.title(lang),
                            Lang::En => self.plan.to.title(lang),
                        }),
                )
                .child(style::keycap("Ctrl+C", true)),
        );

        let in_progress = self.translation_in_progress();
        let show_translate_now = self.input.marked_range.is_none()
            && !self.input.content.trim().is_empty()
            && self.input.content.trim() != self.last_translated
            && !in_progress;
        let results = div()
            .relative()
            .flex()
            .flex_col()
            .child(cards_el)
            .when(show_translate_now, |el| {
                el.child(
                    div()
                        .id("translate-now")
                        .absolute()
                        .right(px(12.0))
                        .bottom(px(12.0))
                        .h(px(28.0))
                        .px_3()
                        .rounded(px(14.0))
                        .flex()
                        .items_center()
                        .text_sm()
                        .text_color(rgb(style::ON_BRAND))
                        .bg(rgb(BRAND))
                        .cursor(CursorStyle::PointingHand)
                        .shadow(vec![BoxShadow::new(
                            px(0.0),
                            px(2.0),
                            hsla(0.0, 0.0, 0.0, 0.18),
                        )
                        .blur_radius(px(6.0))])
                        .child(format!("{} ↩", i18n::t("translate.translate_now", lang)))
                        .on_click(cx.listener(|this, _: &gpui::ClickEvent, _w, cx| {
                            cx.stop_propagation();
                            this.start_translation(cx);
                        }))
                        .with_animation("translate-now-in", style::pop(), |el, t| {
                            el.opacity(t).top(px((1.0 - t) * 4.0))
                        }),
                )
            })
            .with_animation("translate-results-phase", style::settle(), |el, t| el.opacity(t));

        let menu = if self.menu_open {
            Some(self.render_more_menu(lang, cx))
        } else {
            None
        };

        let mut panel = panel_base(width)
            .relative()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_panel_down))
            .pt(px(12.0))
            .child(
                div()
                    .px(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(header)
                    .child(input_box),
            )
            .child(results)
            .child(footer);
        if let Some(menu) = menu {
            panel = panel.child(menu);
        }
        panel.into_any_element()
    }

    fn render_more_menu(&self, lang: Language, cx: &mut Context<Self>) -> gpui::AnyElement {
        let copy_on = self.config.translate.copy_to_translate;
        div()
            .id("translate-more-menu")
            .absolute()
            .top(px(46.0))
            .right(px(12.0))
            .w(px(168.0))
            .p_1()
            .rounded(px(10.0))
            .bg(rgb(BG))
            .border_1()
            .border_color(rgb(DIVIDER))
            .shadow(vec![BoxShadow::new(
                px(0.0),
                px(2.0),
                hsla(0.0, 0.0, 0.0, 0.18),
            )
            .blur_radius(px(10.0))])
            .flex()
            .flex_col()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_this, _: &MouseDownEvent, _w, cx| {
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .id("translate-menu-history")
                    .h(px(28.0))
                    .px_2()
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .text_sm()
                    .text_color(rgb(TEXT))
                    .cursor(CursorStyle::PointingHand)
                    .hover(|s| s.bg(rgb(HOVER_FILL)))
                    .child(i18n::t("translate.history", lang))
                    .on_click(cx.listener(|this, _: &gpui::ClickEvent, window, cx| {
                        cx.stop_propagation();
                        this.menu_open = false;
                        this.open_history(window, cx);
                    })),
            )
            .child(
                div()
                    .id("translate-menu-copy")
                    .h(px(28.0))
                    .px_2()
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_sm()
                    .text_color(rgb(TEXT))
                    .cursor(CursorStyle::PointingHand)
                    .hover(|s| s.bg(rgb(HOVER_FILL)))
                    .child(i18n::t("translate.copy_to_translate", lang))
                    .child(if copy_on { "✓" } else { "" })
                    .on_click(cx.listener(|this, _: &gpui::ClickEvent, _w, cx| {
                        cx.stop_propagation();
                        let next = !this.config.translate.copy_to_translate;
                        this.menu_open = false;
                        this.set_copy_to_translate(next, cx);
                    })),
            )
            .into_any_element()
    }

    fn render_history(
        &mut self,
        lang: Language,
        width: Pixels,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let header = div()
            .h(px(48.0))
            .px_4()
            .flex()
            .items_center()
            .justify_between()
            .border_b_1()
            .border_color(rgb(DIVIDER))
            .child(
                div()
                    .text_base()
                    .text_color(rgb(TEXT))
                    .child(i18n::t("translate.history.title", lang)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id("history-export-csv")
                            .text_xs()
                            .text_color(rgb(BRAND_INK))
                            .cursor(CursorStyle::PointingHand)
                            .child(i18n::t("translate.history.export_csv", lang))
                            .on_click(cx.listener(|this, _: &gpui::ClickEvent, _w, cx| {
                                this.export(false, cx);
                            })),
                    )
                    .child(
                        div()
                            .id("history-export-tsv")
                            .text_xs()
                            .text_color(rgb(BRAND_INK))
                            .cursor(CursorStyle::PointingHand)
                            .child(i18n::t("translate.history.export_tsv", lang))
                            .on_click(cx.listener(|this, _: &gpui::ClickEvent, _w, cx| {
                                this.export(true, cx);
                            })),
                    )
                    .child(
                        div()
                            .id("history-clear")
                            .text_xs()
                            .text_color(rgb(ERROR))
                            .cursor(CursorStyle::PointingHand)
                            .child(i18n::t("translate.history.clear", lang))
                            .on_click(cx.listener(|this, _: &gpui::ClickEvent, _w, cx| {
                                this.clear_non_favorites(cx);
                            })),
                    ),
            );

        let focused = self.active_field == Some(FieldId::HistorySearch);
        let search = div()
            .h(px(44.0))
            .px_4()
            .flex()
            .items_center()
            .border_b_1()
            .border_color(rgb(DIVIDER))
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    this.on_field_down(FieldId::HistorySearch, ev, window, cx);
                }),
            )
            .child(
                div()
                    .w_full()
                    .rounded(px(7.0))
                    .border_1()
                    .border_color(rgb(if focused { BRAND } else { DIVIDER }))
                    .bg(rgb(INPUT_BG))
                    .px_2()
                    .line_height(px(24.0))
                    .text_size(px(14.0))
                    .text_color(rgb(TEXT))
                    .child(FieldElement {
                        panel: cx.entity(),
                        field: FieldId::HistorySearch,
                        placeholder: SharedString::from(i18n::t("translate.history.search", lang)),
                    }),
            );

        let mut list = div().relative().p_2().flex().flex_col().gap_1();
        // 历史页选中高亮：行高 56、行间距 4、容器上内边距 8。
        let mut highlight_top: Option<f32> = None;
        if let Some(pos) = self
            .history_entries
            .iter()
            .enumerate()
            .skip(self.history_scroll_top)
            .take(VISIBLE_ROWS)
            .position(|(i, _)| i == self.history_selected)
        {
            highlight_top = Some(8.0 + pos as f32 * 60.0);
        }
        if let Some(top) = highlight_top {
            list = list.child(
                div()
                    .absolute()
                    .left(px(8.0))
                    .right(px(8.0))
                    .top(px(top))
                    .h(px(56.0))
                    .rounded(px(8.0))
                    .bg(rgb(SELECTED_FILL))
                    .with_spring(
                        "translate-history-highlight",
                        SpringAnimation::new(style::glide_spring()).to(px(top)),
                        |el, value: Pixels| el.top(value),
                    ),
            );
        }
        if self.history_entries.is_empty() {
            list = list.child(
                div()
                    .h(px(120.0))
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child(i18n::t("translate.history.empty", lang)),
            );
        }
        let visible: Vec<(usize, TranslationEntry)> = self
            .history_entries
            .iter()
            .enumerate()
            .skip(self.history_scroll_top)
            .take(VISIBLE_ROWS)
            .map(|(i, e)| (i, e.clone()))
            .collect();
        let time_offset = kitty_core::translate::store::local_offset_secs();
        for (idx, entry) in visible {
            let selected = idx == self.history_selected;
            let title_color = TEXT;
            let sub_color = if selected { SELECTED_MUTED } else { MUTED };
            let target_name = Lang::parse_code(&entry.target)
                .map(|l| l.title(lang))
                .unwrap_or("");
            let meta = format!(
                "{} · {} · {}",
                target_name,
                providers::display_name(&entry.service, lang),
                kitty_core::translate::store::format_time(entry.created_at, time_offset)
            );
            let row = div()
                .id(("translate-entry", idx))
                .h(px(56.0))
                .w_full()
                .px_3()
                .rounded(px(8.0))
                .flex()
                .items_center()
                .gap_2()
                .when(!selected, |el| {
                    el.bg(rgb(BG)).hover(move |s| s.bg(rgb(HOVER_FILL)))
                })
                .cursor(CursorStyle::PointingHand)
                .on_click(cx.listener(move |this, _: &gpui::ClickEvent, window, cx| {
                    this.history_selected = idx;
                    this.load_entry(idx, window, cx);
                }))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .overflow_hidden()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_sm()
                                .truncate()
                                .text_color(rgb(title_color))
                                .child(preview(&entry.source, 80)),
                        )
                        .child(
                            div()
                                .text_xs()
                                .truncate()
                                .text_color(rgb(sub_color))
                                .child(preview(&entry.result, 120)),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(sub_color))
                                .whitespace_nowrap()
                                .child(meta),
                        ),
                )
                .child(
                    div()
                        .id(("translate-fav", idx))
                        .size(px(28.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_sm()
                        .text_color(rgb(if entry.favorite {
                            WARNING
                        } else {
                            DIM
                        }))
                        .child(if entry.favorite { "★" } else { "☆" })
                        .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                            cx.stop_propagation();
                            this.toggle_history_favorite(idx, cx);
                        })),
                )
                .child(
                    div()
                        .id(("translate-del", idx))
                        .h(px(24.0))
                        .px_2()
                        .flex()
                        .items_center()
                        .text_xs()
                        .text_color(rgb(ERROR))
                        .child("✕")
                        .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                            cx.stop_propagation();
                            this.delete_history(idx, cx);
                        })),
                );
            list = list.child(row);
        }

        let status = self.status.clone();
        let footer = style::footbar(
            div()
                .text_color(rgb(if status.is_some() { BRAND_INK } else { MUTED }))
                .child(
                    status.unwrap_or_else(|| i18n::t("translate.hint.history", lang).to_string()),
                ),
            div()
                .text_color(rgb(MUTED))
                .child(
                    i18n::t("translate.history.count", lang)
                        .replace("{count}", &self.history_entries.len().to_string()),
                ),
        );

        panel_base(width)
            .relative()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_panel_down))
            .child(header)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .with_animation("translate-history-phase", style::settle(), |el, t| {
                        el.opacity(t)
                    })
                    .child(search)
                    .child(
                        div()
                            .h(px(36.0))
                            .px_3()
                            .flex()
                            .items_center()
                            .border_b_1()
                            .border_color(rgb(DIVIDER))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(2.0))
                                    .p(px(2.0))
                                    .rounded(px(8.0))
                                    .bg(rgb(SEG_BG))
                                    .child(self.history_tab(false, "translate.tab.all", lang, cx))
                                    .child(self.history_tab(true, "translate.tab.favorites", lang, cx)),
                            ),
                    )
                    .child(list),
            )
            .child(footer)
            .into_any_element()
    }

    fn history_tab(
        &self,
        favorites: bool,
        key: &'static str,
        lang: Language,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let active = self.history_favorites_only == favorites;
        div()
            .id(key)
            .h(px(24.0))
            .px_3()
            .rounded(px(6.0))
            .flex()
            .items_center()
            .text_xs()
            .text_color(rgb(if active { TEXT } else { TEXT_SECONDARY }))
            .bg(rgb(if active { BG } else { SEG_BG }))
            .when(active, |el| {
                el.shadow(vec![BoxShadow::new(
                    px(0.0),
                    px(1.0),
                    hsla(0.0, 0.0, 0.0, 0.16),
                )
                .blur_radius(px(3.0))])
            })
            .hover(move |s| s.bg(rgb(if active { BG } else { SEG_HOVER })))
            .child(i18n::t(key, lang))
            .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                this.history_favorites_only = favorites;
                this.history_selected = 0;
                this.history_scroll_top = 0;
                this.reload_history(cx);
            }))
            .into_any_element()
    }
}

fn preview(text: &str, max_chars: usize) -> String {
    let single: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let trimmed = single.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        let cut: String = trimmed.chars().take(max_chars).collect();
        format!("{cut}…")
    }
}

/// 把内容写入系统剪贴板（wl-copy）。成功返回 Ok。
fn write_clipboard(args: &[&str], data: &[u8]) -> Result<(), String> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut child = Command::new("wl-copy")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(data).map_err(|e| e.to_string())?;
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("wl-copy 退出码 {:?}", status.code()))
    }
}

fn notify(lang: Language, key: &'static str) {
    let msg = i18n::t(key, lang).to_string();
    std::thread::spawn(move || {
        let _ = std::process::Command::new("notify-send")
            .arg("Kitty Tools")
            .arg(msg)
            .status();
    });
}
