use auraterm_native::MutexExt as _;
use auraterm_native::session::Session;
use auraterm_session_core::pty_broker::{OpenTerminalRequest, PtyBroker, TerminalSize};
use auraterm_terminal_model::{
    BACKGROUND, Cell, CursorShape, CursorStyle, Flags, HistorySearch, Match, MouseAction, Snapshot,
    Viewport, WebLink,
};
use gpui::{
    App, Bounds, ClipboardItem, Context, ElementInputHandler, EntityInputHandler, FocusHandle,
    KeyDownEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, Point, ScrollWheelEvent, TextRun, UTF16Selection, Window, canvas, div, fill, font,
    point, prelude::*, px, rgb, size,
};
use std::{
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Clone, Copy, PartialEq)]
struct Metrics(f32, f32);

impl Metrics {
    fn measure(system: &gpui::TextSystem, family: &gpui::SharedString, size: f32) -> Self {
        let id = system.resolve_font(&font(family.clone()));
        let advance = system
            .ch_advance(id, px(size))
            .map(f32::from)
            .unwrap_or(size * 0.6);
        Self(size, advance.round().max(1.))
    }
    fn width(self) -> f32 {
        self.1
    }
    fn height(self) -> f32 {
        (self.0 * 1.33).round()
    }

    fn fit_host(self, viewport: gpui::Size<Pixels>, host: TerminalSize) -> Self {
        let width = f32::from(viewport.width) / f32::from(host.cols);
        let height = (f32::from(viewport.height) / f32::from(host.rows)).floor();
        if width >= self.width() && height >= self.height() {
            return self;
        }
        // Preserve the grid's aspect ratio. Font rasterization requires
        // positive dimensions even while a split temporarily has no bounds.
        let scale = (width / self.width())
            .min(height / (self.0 * 1.33))
            .clamp(1. / self.0, 1.);
        Self(self.0 * scale, self.width() * scale)
    }

    fn grid_size(self, viewport: gpui::Size<Pixels>) -> TerminalSize {
        TerminalSize {
            cols: (viewport.width / px(self.width())).clamp(2., 4000.) as u16,
            rows: (viewport.height / px(self.height())).clamp(1., 4000.) as u16,
        }
    }
}
pub(crate) const FONT: &str = if cfg!(windows) {
    "Consolas"
} else if cfg!(target_os = "macos") {
    "Menlo"
} else {
    "DejaVu Sans Mono"
};

fn terminal_font(configured: Option<&str>, mut is_monospace: impl FnMut(&str) -> bool) -> &str {
    // The WebView default was a Windows-first CSS stack on every platform.
    const LEGACY_DEFAULT: &str = r#"Consolas, "Courier New", monospace"#;
    configured
        .map(str::trim)
        .filter(|s| *s != LEGACY_DEFAULT)
        .unwrap_or_default()
        .split(',')
        .map(|s| s.trim().trim_matches(['"', '\'']).trim())
        .map(|name| {
            if name.eq_ignore_ascii_case("monospace") {
                FONT
            } else {
                name
            }
        })
        .chain([FONT, "Liberation Mono", "Noto Sans Mono", "Courier New"])
        .find(|name| !name.is_empty() && is_monospace(name))
        .unwrap_or(FONT)
}

fn is_monospace(system: &gpui::TextSystem, family: &str) -> bool {
    // GPUI can silently substitute a proportional UI face for a missing family.
    let id = system.resolve_font(&font(family.to_owned()));
    let size = px(16.);
    let Ok(width) = system.ch_advance(id, size) else {
        return false;
    };
    width > px(0.)
        && ['i', 'W', '@'].into_iter().all(|ch| {
            system
                .advance(id, size, ch)
                .is_ok_and(|advance| advance.width == width)
        })
}

type Position = (usize, usize);

// Receiving the notification schedules a draw, but only reading the grid
// consumes it. A hidden tab can keep parsing without waking GPUI per packet.
#[derive(Clone, Default)]
struct PendingFrame(Arc<AtomicBool>);

impl PendingFrame {
    fn request(&self, tx: &async_channel::Sender<()>) {
        if !self.0.swap(true, Ordering::Relaxed) {
            let _ = tx.try_send(());
        }
    }

    fn begin_draw(&self) {
        self.0.store(false, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub(crate) struct Delivery {
    pub accepted: usize,
    pub failures: Vec<String>,
}

impl Delivery {
    fn record(&mut self, title: &str, result: Result<(), String>) {
        match result {
            Ok(()) => self.accepted += 1,
            Err(reason) => {
                let label = title
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(48)
                    .collect::<String>();
                let reason = reason
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(80)
                    .collect::<String>();
                self.failures.push(format!("{label} ({reason})"));
            }
        }
    }
    pub fn summary(&self, lang: crate::i18n::Language) -> String {
        let total = self.accepted + self.failures.len();
        let mut line = format!("{}/{} {}", self.accepted, total, lang.tr("inputs queued"));
        if !self.failures.is_empty() {
            line.push_str(&format!(
                " · {} {}",
                lang.tr("Broadcast paused · Check targets"),
                self.failures.join(", ")
            ));
        }
        line
    }
}

pub struct Pane {
    pub device: Option<auraterm_native::transport::Device>,
    pub record: serde_json::Value,
    pub target: bool,
    pub recipients: Vec<gpui::WeakEntity<Pane>>,
    pub broadcast_error: Option<String>,
    pub hit: Option<auraterm_terminal_model::Match>,
    pub interaction: u64,
    search_ready: Option<async_channel::Sender<()>>,
    blink: Option<gpui::Task<()>>,
    blink_off: bool,
    background: u32,
    cursor: u32,
    selection_bg: u32,
    family: gpui::SharedString,
    copy_on_select: bool,
    ctrl_copy: bool,
    copied_ctrl_c: bool,
    ctrl_paste: bool,
    middle_paste: bool,
    option_meta: String,
    multi_click: bool,
    clicked_link: bool,
    link_error: Option<gpui::Task<()>>,
    preview_delay: Option<gpui::Task<()>>,
    preview_ready: bool,
    blur: Option<gpui::Subscription>,
    reported_button: Option<MouseButton>,
    batch: bool,
    #[cfg(feature = "workflows")]
    highlights: Vec<auraterm_native::workflows::Highlight>,
    #[cfg(feature = "workflows")]
    configured: bool,
    language: crate::i18n::Language,
    pub focus: FocusHandle,
    pub session: Session,
    pending: PendingFrame,
    pub smoke_marker: Option<String>,
    pub painted: bool,
    pub focused_at_draw: bool,
    pub frames: Option<Vec<std::time::Instant>>,
    pub painted_at: Option<std::time::Instant>,
    base_size: f32,
    metrics: Metrics,
    display_metrics: Metrics,
    last_motion: Option<Position>,
    bounds: Bounds<Pixels>,
    caret: Bounds<Pixels>,
    selection: Option<(Position, Position)>,
    scroll: f32,
    marked: Vec<u16>,
    ime_selection: Range<usize>,
}

impl Pane {
    pub fn new(
        broker: Arc<PtyBroker>,
        request: OpenTerminalRequest,
        record: serde_json::Value,
        #[cfg(feature = "workflows")] prefs: Option<&auraterm_native::workflows::PanePreferences>,
        cx: &mut Context<Self>,
    ) -> Self {
        let (tx, rx) = async_channel::bounded(1);
        let pending = PendingFrame::default();
        let signal = pending.clone();
        cx.spawn(async move |view, cx| {
            while rx.recv().await.is_ok() {
                if view.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        #[cfg(feature = "workflows")]
        let mut initial = None;
        let session = Session::start_notifying_with(
            broker,
            request,
            move || signal.request(&tx),
            #[cfg(feature = "workflows")]
            |stream| initial = prefs.map(|prefs| stream.configure_rules(&record, prefs)),
        );
        #[cfg(feature = "workflows")]
        if initial.is_some()
            && let Some(prefs) = prefs
        {
            Self::auto_share(&session.id, &record, prefs);
        }
        Self {
            device: None,
            record,
            target: false,
            recipients: vec![],
            broadcast_error: None,
            hit: None,
            interaction: 0,
            search_ready: None,
            blink: None,
            blink_off: false,
            background: BACKGROUND,
            cursor: 0x89e2ca,
            selection_bg: 0x324f76,
            family: FONT.into(),
            copy_on_select: false,
            ctrl_copy: false,
            copied_ctrl_c: false,
            ctrl_paste: false,
            middle_paste: false,
            option_meta: String::new(),
            multi_click: false,
            clicked_link: false,
            link_error: None,
            preview_delay: None,
            preview_ready: false,
            blur: None,
            reported_button: None,
            batch: true,
            #[cfg(feature = "workflows")]
            configured: initial.is_some(),
            #[cfg(feature = "workflows")]
            highlights: initial.unwrap_or_default(),
            language: Default::default(),
            focus: cx.focus_handle(),
            session,
            pending,
            smoke_marker: None,
            painted: false,
            focused_at_draw: false,
            frames: None,
            painted_at: None,
            base_size: 15.,
            metrics: Metrics(15., 9.),
            display_metrics: Metrics(15., 9.),
            last_motion: None,
            bounds: Bounds::default(),
            caret: Bounds::default(),
            selection: None,
            scroll: 0.,
            marked: Vec::new(),
            ime_selection: 0..0,
        }
    }

    #[cfg(feature = "workflows")]
    fn auto_share(
        id: &str,
        record: &serde_json::Value,
        prefs: &auraterm_native::workflows::PanePreferences,
    ) {
        if prefs.auto_share
            && record["session"]["startOffline"] != true
            && let Some(flow) = auraterm_native::workflows::current()
        {
            flow.auto_share(id, record);
        }
    }

    #[cfg(feature = "workflows")]
    pub fn configure_services(&mut self, prefs: &auraterm_native::workflows::PanePreferences) {
        if let Some(flow) = auraterm_native::workflows::current()
            && let Ok(stream) = flow.stream(&self.session.id)
        {
            self.highlights = stream.configure_rules(&self.record, prefs);
            if !self.configured {
                Self::auto_share(&self.session.id, &self.record, prefs);
            }
            self.configured = true;
        }
    }

    pub fn configure(
        &mut self,
        settings: &serde_json::Value,
        font_size: f32,
        light: bool,
        language: crate::i18n::Language,
        text_system: &gpui::TextSystem,
    ) {
        self.language = language;
        self.family = terminal_font(settings["fontFamily"].as_str(), |name| {
            is_monospace(text_system, name)
        })
        .to_owned()
        .into();
        self.base_size = font_size;
        self.metrics = Metrics::measure(text_system, &self.family, font_size);
        let color = |key: &str| {
            settings["theme"][key]
                .as_str()
                .and_then(|hex| u32::from_str_radix(hex.trim_start_matches('#'), 16).ok())
        };
        let ansi = [
            "black",
            "red",
            "green",
            "yellow",
            "blue",
            "magenta",
            "cyan",
            "white",
            "brightBlack",
            "brightRed",
            "brightGreen",
            "brightYellow",
            "brightBlue",
            "brightMagenta",
            "brightCyan",
            "brightWhite",
        ]
        .map(color);
        self.background = color("background").unwrap_or(if light { 0xf5f7fa } else { BACKGROUND });
        self.selection_bg =
            color("selectionBackground").unwrap_or(if light { 0x9ed2ff } else { 0x324f76 });
        self.cursor = color("cursor").unwrap_or(0x89e2ca);
        self.batch = match settings["nativeRenderer"].as_str() {
            Some("cell") => false,
            Some("batch") => true,
            _ => self.family.as_str() == FONT || self.family.to_ascii_lowercase().contains("mono"),
        };
        (self.copy_on_select, self.ctrl_copy) = copy_settings(settings);
        self.ctrl_paste = settings["ctrlVPaste"] != false;
        self.middle_paste = settings["middleClickPaste"] != false;
        let style = CursorStyle {
            shape: match settings["cursorStyle"].as_str() {
                Some("block") => CursorShape::Block,
                Some("underline") => CursorShape::Underline,
                _ => CursorShape::Beam,
            },
            blinking: settings["cursorBlink"].as_bool().unwrap_or(false),
        };
        self.option_meta = settings["optionAsMeta"].as_str().unwrap_or_default().into();
        let mut screen = self.session.screen.lock_recover();
        screen
            .model
            .allow_clipboard_copy(settings["osc52Copy"] == true);
        screen.model.configure_display(
            settings["scrollback"].as_u64().unwrap_or(10_000) as usize,
            ansi,
            color("foreground").or(light.then_some(0x172333)),
            Some(self.background),
            style,
            Some(self.cursor),
        );
        self.selection = None;
        self.hit = None;
    }

    // Dismissing Find restores the input bar and can reflow the grid. Wait
    // for that draw's resize before scanning, including on occluded windows.
    pub fn after_layout(&mut self) -> async_channel::Receiver<()> {
        let (tx, rx) = async_channel::bounded(1);
        self.search_ready = Some(tx);
        rx
    }

    pub fn apply_search(&mut self, search: &HistorySearch, hit: Option<Match>) -> Option<bool> {
        let mut screen = self.session.screen.lock_recover();
        if !screen.model.current(search) {
            return None;
        }
        self.hit = screen.model.reveal(search, hit);
        self.selection = self
            .hit
            .map(|m| ((m.start, m.row), (m.end, m.row + m.wrapped_rows)));
        Some(self.hit.is_some())
    }

    #[cfg(feature = "workflows")]
    pub fn context_text(&self) -> String {
        let s = self.session.screen.lock_recover();
        let content = if let Some((a, b)) = self.selection {
            s.model.selection(a, b)
        } else {
            s.model
                .snapshot()
                .lines
                .iter()
                .map(|row| {
                    row.iter()
                        .map(|cell| cell.text.as_str())
                        .collect::<String>()
                        .trim_end()
                        .to_string()
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        content
            .chars()
            .filter(|c| !c.is_control() || *c == '\n')
            .take(4096)
            .collect()
    }

    fn cell(&self, p: Point<Pixels>) -> Position {
        let col = ((p.x - self.bounds.left()) / px(self.display_metrics.width())) as usize;
        let row = ((p.y - self.bounds.top()) / px(self.display_metrics.height())) as usize;
        let size = self.session.screen.lock_recover().size;
        (
            col.min(size.cols as usize - 1),
            row.min(size.rows as usize - 1),
        )
    }

    fn mouse(
        &mut self,
        action: MouseAction,
        at: Position,
        modifiers: Modifiers,
        count: usize,
    ) -> bool {
        if modifiers.shift {
            return false;
        }
        let report = self.session.screen.lock_recover().model.mouse_report(
            action,
            at,
            modifiers.control,
            modifiers.alt,
        );
        if let Some(bytes) = report {
            if !bytes.is_empty() {
                self.session.send(&bytes.repeat(count));
            }
            true
        } else {
            false
        }
    }

    pub(crate) fn auxiliary_press(&mut self, e: &MouseDownEvent, cx: &mut Context<Self>) -> bool {
        let action = match e.button {
            MouseButton::Middle => MouseAction::MiddlePress,
            MouseButton::Right => MouseAction::RightPress,
            _ => return false,
        };
        if self.mouse(action, self.cell(e.position), e.modifiers, 1) {
            self.reported_button = Some(e.button);
            return true;
        }
        if e.button == MouseButton::Middle && self.middle_paste {
            let _ = self.paste(cx);
        }
        false
    }

    fn release_button(&mut self, e: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.reported_button == Some(e.button) {
            self.reported_button = None;
            let action = if e.button == MouseButton::Right {
                MouseAction::RightRelease
            } else {
                MouseAction::MiddleRelease
            };
            self.mouse(
                action,
                self.cell(e.position),
                Modifiers {
                    shift: false,
                    ..e.modifiers
                },
                1,
            );
            cx.stop_propagation();
        }
    }

    fn send_local(&mut self, bytes: &[u8], cx: &mut Context<Self>) -> Result<(), String> {
        self.interaction = self.interaction.wrapping_add(1);
        self.blink_off = false;
        self.blink = None;
        self.hit = None;
        self.selection = None;
        self.session.screen.lock_recover().model.scroll_to_bottom();
        let result = self.session.try_send(bytes);
        cx.notify();
        result
    }

    pub fn send_command(&mut self, bytes: &[u8], cx: &mut Context<Self>) -> Delivery {
        self.send_scoped(bytes, None, cx)
    }

    pub fn send_scoped(
        &mut self,
        bytes: &[u8],
        approved: Option<&[gpui::EntityId]>,
        cx: &mut Context<Self>,
    ) -> Delivery {
        if self.recipients.is_empty() {
            let screen = self.session.screen.lock_recover();
            if !screen.status.is_empty() {
                return Delivery {
                    accepted: 0,
                    failures: vec![screen.status.clone()],
                };
            }
        }
        self.route_to(cx, approved, |_| bytes.to_vec())
    }

    // Only user input fans out. Mouse reports and terminal replies stay local.
    fn route(
        &mut self,
        cx: &mut Context<Self>,
        encode: impl Fn(&auraterm_terminal_model::TerminalModel) -> Vec<u8>,
    ) -> Delivery {
        self.route_to(cx, None, encode)
    }

    fn route_to(
        &mut self,
        cx: &mut Context<Self>,
        approved: Option<&[gpui::EntityId]>,
        encode: impl Fn(&auraterm_terminal_model::TerminalModel) -> Vec<u8>,
    ) -> Delivery {
        let mut result = Delivery::default();
        if let Some(error) = &self.broadcast_error {
            result.failures.push(error.clone());
            return result;
        }
        let broadcast = !self.recipients.is_empty();
        let deliver = |p: &mut Self, cx: &mut Context<Self>| {
            if broadcast {
                let state = p.session.screen.lock_recover();
                if !state.status.is_empty() {
                    return Err(state.status.clone());
                }
            }
            let bytes = encode(&p.session.screen.lock_recover().model);
            if bytes.is_empty() {
                return Ok(());
            }
            p.send_local(&bytes, cx)
        };
        let sent = deliver(self, cx);
        result.record(self.record["title"].as_str().unwrap_or("Session"), sent);
        for recipient in &self.recipients {
            if approved.is_some_and(|ids| !ids.contains(&recipient.entity_id())) {
                continue;
            }
            if let Some(p) = recipient.upgrade() {
                let sent = p.update(cx, deliver);
                result.record(
                    p.read(cx).record["title"].as_str().unwrap_or("Session"),
                    sent,
                );
            } else {
                result.record("Session", Err("Session closed".into()));
            }
        }
        if broadcast && !result.failures.is_empty() {
            // Do not send the remainder of a partially delivered command, or
            // accidentally resend it on Enter. Rearming requires user action.
            self.broadcast_error = Some(result.summary(self.language));
            cx.notify();
        }
        result
    }

    pub fn copy(&self, cx: &mut App) -> Result<(), &'static str> {
        let (a, b) = self.selection.ok_or("Select text to copy")?;
        self.copy_range(a, b, cx)
    }
    fn copy_range(&self, a: Position, b: Position, cx: &mut App) -> Result<(), &'static str> {
        let text = self.session.screen.lock_recover().model.selection(a, b);
        if text.is_empty() {
            return Err("Select text to copy");
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        Ok(())
    }
    pub fn paste(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        if self.recipients.is_empty() {
            if self.session.is_closed() {
                return Err("Disconnected · Use Reconnect to start a new session".into());
            }
            let screen = self.session.screen.lock_recover();
            if !screen.status.is_empty() {
                return Err(screen.status.clone());
            }
        }
        let text = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .filter(|text| !text.is_empty())
            .ok_or("No text on the clipboard")?;
        let delivery = self.route(cx, |model| model.paste(&text));
        delivery.failures.into_iter().next().map_or(Ok(()), Err)
    }
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.selection = None;
        self.hit = None;
        self.session.screen.lock_recover().model.clear_screen();
        cx.notify();
    }
    fn send_key(&mut self, key: &Keystroke, phase: Phase, cx: &mut Context<Self>) -> bool {
        let meta = !key.modifiers.alt || keyboard::meta_enabled(&self.option_meta);
        let bytes = |model: &auraterm_terminal_model::TerminalModel| {
            encode(
                key,
                model.application_cursor(),
                model.keyboard_mode(),
                meta,
                phase,
            )
        };
        if bytes(&self.session.screen.lock_recover().model).is_none() {
            return false;
        }
        self.route(cx, |model| {
            bytes(model).unwrap_or_else(|| {
                if phase == Phase::Release {
                    Vec::new()
                } else {
                    key.key_char.clone().unwrap_or_default().into_bytes()
                }
            })
        });
        true
    }
    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.marked.is_empty() {
            return;
        }
        let key = &event.keystroke;
        let m = key.modifiers;
        if key.key == "c" {
            // A held copy key must not turn into an interrupt on repeat.
            if self.copied_ctrl_c && event.is_held {
                cx.stop_propagation();
                return;
            }
            self.copied_ctrl_c = false;
        }
        let shortcut = (m.control && m.shift) || (cfg!(target_os = "macos") && m.platform);
        if m.secondary() && !m.alt && matches!(key.key.as_str(), "=" | "+" | "-" | "0") {
            let size = match key.key.as_str() {
                "-" => (self.metrics.0 - 1.).max(8.),
                "0" => self.base_size,
                _ => (self.metrics.0 + 1.).min(72.),
            };
            self.metrics = Metrics::measure(cx.text_system(), &self.family, size);
            self.selection = None;
            self.hit = None;
            cx.notify();
        } else if (shortcut || self.ctrl_paste && m.control && !m.alt) && key.key == "v" {
            let _ = self.paste(cx);
        } else if shortcut && key.key == "c" {
            let _ = self.copy(cx);
        } else if key.key == "c"
            && m.control
            && !m.alt
            && !m.platform
            && let Some((a, b)) =
                take_ctrl_selection(&mut self.selection, self.ctrl_copy, self.multi_click)
        {
            let _ = self.copy_range(a, b, cx);
            self.multi_click = false;
            self.copied_ctrl_c = true;
            cx.notify();
        } else {
            if key.key == "f3" && self.hit.is_some() {
                return;
            }
            if !self.send_key(
                key,
                if event.is_held {
                    Phase::Repeat
                } else {
                    Phase::Press
                },
                cx,
            ) {
                return;
            }
        }
        cx.stop_propagation();
    }

    fn draw(
        &mut self,
        bounds: Bounds<Pixels>,
        grid_state: &mut GridState,
        hitbox: &gpui::Hitbox,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.bounds = bounds;
        let grid = self.metrics.grid_size(bounds.size);
        let (status, clipboard) = self.session.with_resized_screen(grid, |state| {
            self.display_metrics = if state.host_grid {
                self.metrics.fit_host(bounds.size, state.size)
            } else {
                self.metrics
            };
            let style = (self.display_metrics, self.family.clone(), self.batch);
            if grid_state.style.as_ref() != Some(&style) {
                *grid_state = GridState {
                    style: Some(style),
                    ..Default::default()
                };
            }
            // Acknowledge under the screen lock. Later output requests a new
            // frame even if it arrives while this one is still being painted.
            self.pending.begin_draw();
            state.model.update_viewport(&mut grid_state.viewport);
            let pointer = window.mouse_position();
            let hover = (hitbox.is_hovered(window)
                && window.is_window_active()
                && (window.modifiers().secondary() || self.preview_ready))
                .then(|| self.display_metrics.link_cell(bounds, pointer))
                .flatten();
            if hover != grid_state.hover || !grid_state.viewport.dirty.is_empty() {
                grid_state.hover = hover;
                grid_state.link = hover.and_then(|pos| state.model.web_link(pos));
                // A pointer parked over plain text should not rescan every
                // frame of a busy terminal after the hover delay expires.
                self.preview_ready &= grid_state.link.is_some();
            }
            (
                state.display_status().to_owned(),
                state.model.take_clipboard(),
            )
        });
        // Discard requests received while a hidden tab was not drawing.
        if let Some(text) = clipboard
            && self.focused_at_draw
            && self.focus.is_focused(window)
            && window.is_window_active()
        {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        if let Some(ready) = self.search_ready.take() {
            let _ = ready.try_send(());
        }
        let snap = &mut grid_state.viewport.frame;
        window.handle_input(
            &self.focus,
            ElementInputHandler::new(bounds, cx.entity()),
            cx,
        );
        let origin = |col: usize, row: usize| {
            point(
                bounds.left() + px(self.display_metrics.width() * col as f32),
                bounds.top() + px(self.display_metrics.height() * row as f32),
            )
        };
        #[cfg(feature = "workflows")]
        if !self.highlights.is_empty() {
            for &row in &grid_state.viewport.dirty {
                let cells = &mut snap.lines[row];
                let text = cells.iter().map(|c| c.text.as_str()).collect::<String>();
                for rule in &self.highlights {
                    let mut matches = rule
                        .regex
                        .find_iter(&text)
                        .filter(|m| !m.is_empty())
                        .peekable();
                    let mut start = 0;
                    for cell in cells.iter_mut() {
                        let end = start + cell.text.len();
                        while matches.peek().is_some_and(|m| m.end() <= start) {
                            matches.next();
                        }
                        if matches.peek().is_some_and(|m| m.start() < end) {
                            cell.fg = rule.fg.unwrap_or(cell.fg);
                            cell.bg = rule.bg.unwrap_or(cell.bg);
                        }
                        start = end;
                    }
                }
            }
        }
        let painter = Painter {
            metrics: self.display_metrics,
            batch: self.batch,
            family: &self.family,
            selection_bg: self.selection_bg,
            background: self.background,
        };
        let cursor = snap.cursor.unwrap_or_default();
        self.caret = Bounds::new(
            origin(cursor.0, cursor.1),
            size(
                px(self.display_metrics.width()),
                px(self.display_metrics.height()),
            ),
        );
        let cursor_visible = snap.cursor.is_some();
        self.focused_at_draw = self.focus.is_focused(window);
        let matched = self.focused_at_draw
            && self.smoke_marker.as_ref().is_some_and(|marker| {
                snap.lines.iter().any(|row| {
                    row.iter()
                        .map(|cell| cell.text.as_str())
                        .collect::<String>()
                        .contains(marker)
                })
            });
        grid_state.rows.resize_with(snap.lines.len(), Vec::new);
        let budget = 256 / snap.lines.len().max(1);
        for &row in &grid_state.viewport.dirty {
            painter.shape_row(&snap.lines[row], &mut grid_state.rows[row], budget, window);
        }
        painter.paint_grid(
            snap,
            (&grid_state.rows, &mut grid_state.cache),
            self.selection,
            bounds,
            window,
            cx,
        );
        if let Some(frames) = &mut self.frames {
            frames.push(std::time::Instant::now());
        }
        if matched {
            // Wait for GPUI to finish this frame before switching focus or
            // closing the window. This is not a measurement of display latency.
            self.smoke_marker = None;
            cx.on_next_frame(window, |pane, _, _| {
                pane.painted = true;
                pane.painted_at = Some(std::time::Instant::now());
            });
        }
        let active = self.focused_at_draw && window.is_window_active();
        let blinking =
            active && cursor_visible && snap.cursor_style.blinking && self.marked.is_empty();
        if blinking && self.blink.is_none() {
            self.blink = Some(cx.spawn(async move |pane, cx| {
                gpui::Timer::after(std::time::Duration::from_millis(530)).await;
                let _ = pane.update(cx, |pane, cx| {
                    pane.blink_off = !pane.blink_off;
                    pane.blink = None;
                    cx.notify();
                });
            }));
        } else if !blinking {
            self.blink = None;
            self.blink_off = false;
        }
        if self.focused_at_draw && !self.marked.is_empty() {
            painter.paint_text(
                String::from_utf16_lossy(&self.marked),
                (0x101820, Some(0x9de7dc)),
                self.caret.origin,
                false,
                window,
                cx,
            );
        } else if cursor_visible && !self.blink_off {
            let shape = if active {
                snap.cursor_style.shape
            } else {
                CursorShape::HollowBlock
            };
            painter.cursor(
                &snap.lines[cursor.1][cursor.0],
                shape,
                snap.cursor_color.unwrap_or(self.cursor),
                self.caret.origin,
                window,
                cx,
            );
        }
        if let Some(link) = &grid_state.link {
            if window.modifiers().secondary() {
                window.set_cursor_style(gpui::CursorStyle::PointingHand, hitbox);
                painter.highlight_link(link, bounds, window);
            }
            if self.link_error.is_none() {
                painter.link_preview(link, self.language, bounds, window, cx);
            }
        }
        let status = if self.link_error.is_some() {
            "Could not open link. Check your default browser."
        } else {
            self.broadcast_error.as_deref().unwrap_or(&status)
        };
        if !status.is_empty() {
            let text = self.language.status(status).replace(['\n', '\r'], " ");
            painter.paint_text(
                text,
                (0xffdfb0, Some(0x482e1f)),
                point(
                    bounds.left(),
                    bounds.bottom() - px(self.display_metrics.height()),
                ),
                false,
                window,
                cx,
            );
        }
    }
}

fn take_ctrl_selection(
    selection: &mut Option<(Position, Position)>,
    enabled: bool,
    multi_click: bool,
) -> Option<(Position, Position)> {
    if enabled && (multi_click || selection.is_some_and(|(a, b)| a != b)) {
        selection.take()
    } else {
        None
    }
}

fn copy_settings(settings: &serde_json::Value) -> (bool, bool) {
    let ctrl = settings["ctrlCCopy"] != false;
    (settings["copyOnSelect"].as_bool().unwrap_or(ctrl), ctrl)
}

mod browser;
mod keyboard;
mod links;
use keyboard::{Phase, encode};

#[cfg(test)]
fn encode_key(k: &Keystroke, app: bool) -> Option<Vec<u8>> {
    encode(
        k,
        app,
        auraterm_terminal_model::TermMode::empty(),
        true,
        Phase::Press,
    )
}

impl Render for Pane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.blur.is_none() {
            self.blur = Some(cx.on_blur(&self.focus, window, |pane, _, _| {
                pane.focused_at_draw = false;
                pane.reported_button = None;
            }));
        }
        let view = cx.entity();
        let root = div();
        #[cfg(target_os = "macos")]
        let root = {
            use crate::workspace_ui::mac::Clipboard;
            root.key_context("Terminal").on_action(cx.listener(
                |pane, action: &Clipboard, w, cx| {
                    if pane.focus.is_focused(w) && pane.marked.is_empty() {
                        match action {
                            Clipboard::Copy => {
                                let _ = pane.copy(cx);
                            }
                            Clipboard::Paste => {
                                let _ = pane.paste(cx);
                            }
                        }
                    }
                },
            ))
        };
        root.id("terminal-pane")
            .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                if !inside {
                    this.last_motion = None;
                    this.clear_preview(cx);
                    cx.notify();
                }
            }))
            .size_full()
            .px(px(8.))
            .overflow_hidden()
            .bg(rgb(self.background))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::release_button))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::release_button))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_key_up(cx.listener(|this, e: &gpui::KeyUpEvent, _, cx| {
                if e.keystroke.key == "c" && std::mem::take(&mut this.copied_ctrl_c) {
                    cx.stop_propagation();
                    return;
                }
                if this.marked.is_empty() && this.send_key(&e.keystroke, Phase::Release, cx) {
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, _, cx| {
                    this.clear_preview(cx);
                    this.interaction = this.interaction.wrapping_add(1);
                    this.multi_click = false;
                    this.clicked_link = false;
                    if e.modifiers.secondary()
                        && let Some(url) = this.link_at(e.position)
                    {
                        this.clicked_link = true;
                        this.open_link(url, cx);
                        cx.stop_propagation();
                        return;
                    }
                    let pos = this.cell(e.position);
                    this.selection = if this.mouse(MouseAction::Press, pos, e.modifiers, 1) {
                        None
                    } else if e.click_count >= 2 {
                        this.multi_click = true;
                        Some(
                            this.session
                                .screen
                                .lock_recover()
                                .model
                                .click_range(pos, e.click_count >= 3),
                        )
                    } else {
                        Some((pos, pos))
                    };
                    this.last_motion = Some(pos);
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, e: &MouseUpEvent, window, cx| {
                    if std::mem::take(&mut this.clicked_link) {
                        return;
                    }
                    if this.copy_on_select
                        && let Some((a, b)) = this.selection
                        && (a != b || this.multi_click)
                    {
                        let text = this.session.screen.lock_recover().model.selection(a, b);
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                    }
                    if this.focus.is_focused(window) && this.selection.is_none() {
                        this.mouse(MouseAction::Release, this.cell(e.position), e.modifiers, 1);
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, window, cx| {
                if e.dragging() && (this.clicked_link || !this.focus.is_focused(window)) {
                    return;
                }
                let pos = this.cell(e.position);
                if this.last_motion == Some(pos) {
                    return;
                }
                this.last_motion = Some(pos);
                this.clear_preview(cx);
                if e.modifiers.secondary() {
                    cx.notify();
                } else if !e.dragging() {
                    this.preview_delay = Some(cx.spawn(async move |pane, cx| {
                        gpui::Timer::after(std::time::Duration::from_millis(450)).await;
                        let _ = pane.update(cx, |pane, cx| {
                            pane.preview_ready = true;
                            cx.notify();
                        });
                    }));
                }
                if e.dragging()
                    && let Some((start, _)) = this.selection
                {
                    this.selection = Some((start, pos));
                    cx.notify();
                } else {
                    let action = if e.dragging() {
                        MouseAction::Drag
                    } else {
                        MouseAction::Motion
                    };
                    this.mouse(action, pos, e.modifiers, 1);
                }
            }))
            .on_scroll_wheel(cx.listener(|this, e: &ScrollWheelEvent, _, cx| {
                this.scroll += e.delta.pixel_delta(px(this.display_metrics.height())).y
                    / px(this.display_metrics.height());
                let lines = this.scroll.trunc() as i32;
                if lines != 0 {
                    this.clear_preview(cx);
                    this.last_motion = None;
                    this.interaction = this.interaction.wrapping_add(1);
                    this.scroll -= lines as f32;
                    this.selection = None;
                    let action = if lines > 0 {
                        MouseAction::WheelUp
                    } else {
                        MouseAction::WheelDown
                    };
                    if !this.mouse(
                        action,
                        this.cell(e.position),
                        e.modifiers,
                        lines.unsigned_abs().min(100) as usize,
                    ) {
                        this.session.screen.lock_recover().model.scroll(lines);
                    }
                    cx.notify();
                }
            }))
            .child(
                canvas(
                    |bounds, window, _| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal),
                    move |bounds, hitbox, window, cx| {
                        // Keep the grid buffer only while this pane is visible.
                        // GPUI releases element state when its tab stops painting.
                        let id = ("terminal-grid", view.entity_id()).into();
                        window.with_global_id(id, |id, window| {
                            window.with_element_state(id, |frame: Option<GridState>, window| {
                                let mut frame = frame.unwrap_or_default();
                                view.update(cx, |pane, cx| {
                                    pane.draw(bounds, &mut frame, &hitbox, window, cx)
                                });
                                ((), frame)
                            });
                        });
                    },
                )
                .size_full(),
            )
    }
}

fn single_column(cell: &Cell) -> bool {
    !cell
        .flags
        .intersects(Flags::WIDE_CHAR | Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
        && cell
            .text
            .chars()
            .next()
            .is_some_and(|c| c.len_utf8() == cell.text.len())
}

// The pane style (font, size, cell advance and renderer) owns this cache.
// Half the budget pins row prefixes. Overflow shares a bounded LRU across
// rows so a character repeated in a CJK grid is shaped only once.
type ShapeKey = (gpui::SharedString, u32, u16, bool);
type RowRuns = Vec<(usize, GlyphRun)>;
#[derive(Default)]
struct ShapeCache {
    entries: std::collections::HashMap<ShapeKey, (u64, Box<gpui::ShapedLine>)>,
    order: std::collections::VecDeque<(u64, ShapeKey)>,
    tick: u64,
}
impl ShapeCache {
    fn get(
        &mut self,
        key: ShapeKey,
        shape: impl FnOnce() -> gpui::ShapedLine,
    ) -> &gpui::ShapedLine {
        // Append on access and periodically discard superseded records.
        // An eviction never needs a linear scan of every cached glyph.
        self.tick = self.tick.wrapping_add(1);
        if self.order.len() >= 512 {
            self.order
                .retain(|(age, key)| self.entries.get(key).is_some_and(|e| e.0 == *age));
        }
        if self.entries.len() >= 256 && !self.entries.contains_key(&key) {
            while let Some((age, old)) = self.order.pop_front() {
                if self.entries.get(&old).is_some_and(|e| e.0 == age) {
                    self.entries.remove(&old);
                    break;
                }
            }
        }
        self.order.push_back((self.tick, key.clone()));
        let entry = self
            .entries
            .entry(key)
            .or_insert_with(|| (0, Box::new(shape())));
        entry.0 = self.tick;
        &entry.1
    }
}

#[derive(Default)]
struct GridState {
    style: Option<(Metrics, gpui::SharedString, bool)>,
    viewport: Viewport,
    hover: Option<Position>,
    link: Option<WebLink>,
    rows: Vec<RowRuns>,
    cache: ShapeCache,
}

// A GPUI ShapedLine contains 32 inline decoration slots. Retain at most
// 512 per visible pane even on CJK grids or alternating per-cell colors.
enum GlyphRun {
    Shaped(Box<gpui::ShapedLine>),
    Text(gpui::SharedString, bool),
}

#[derive(Clone, Copy)]
struct Painter<'a> {
    batch: bool,
    metrics: Metrics,
    family: &'a gpui::SharedString,
    selection_bg: u32,
    background: u32,
}
impl std::ops::Deref for Painter<'_> {
    type Target = Metrics;
    fn deref(&self) -> &Metrics {
        &self.metrics
    }
}
impl Painter<'_> {
    fn paint_grid(
        self,
        snap: &Snapshot,
        (rows, cache): (&[RowRuns], &mut ShapeCache),
        selection: Option<(Position, Position)>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let range = selection.map(|((x, y), (u, v))| (y, x).min((v, u))..=(y, x).max((v, u)));
        for (row, cells) in snap.lines.iter().enumerate() {
            let y = bounds.top() + px(self.height() * row as f32);
            let pos = |col: usize| point(bounds.left() + px(self.width() * col as f32), y);
            let bg = |col: usize| {
                if range.as_ref().is_some_and(|r| r.contains(&(row, col))) {
                    self.selection_bg
                } else {
                    cells[col].bg
                }
            };
            let mut col = 0;
            while col < cells.len() {
                let color = bg(col);
                let start = col;
                while col < cells.len() && bg(col) == color {
                    col += 1;
                }
                if color != self.background {
                    window.paint_quad(fill(
                        Bounds::new(
                            pos(start),
                            size(px(self.width() * (col - start) as f32), px(self.height())),
                        ),
                        rgb(color),
                    ));
                }
            }
            for (start, run) in &rows[row] {
                let line = match run {
                    GlyphRun::Shaped(line) => line.as_ref(),
                    GlyphRun::Text(text, fixed) => {
                        let cell = &cells[*start];
                        let key = (
                            text.clone(),
                            cell.fg,
                            (cell.flags & (Flags::BOLD | Flags::ITALIC)).bits(),
                            *fixed,
                        );
                        cache.get(key, || {
                            self.shape(text.clone(), cell.fg, cell.flags, *fixed, window)
                        })
                    }
                };
                let _ = line.paint(pos(*start), px(self.height()), window, cx);
            }
            // Decorations include styled spaces and wide character spacers.
            let mut col = 0;
            while col < cells.len() {
                let cell = &cells[col];
                let start = col;
                col += 1;
                let style = cell.flags & (Flags::ALL_UNDERLINES | Flags::STRIKEOUT);
                if style.is_empty() || cell.flags.contains(Flags::HIDDEN) {
                    continue;
                }
                while col < cells.len()
                    && cells[col].flags == cell.flags
                    && cells[col].fg == cell.fg
                    && cells[col].underline_color == cell.underline_color
                {
                    col += 1;
                }
                self.decorate(
                    cell,
                    pos(start),
                    self.width() * (col - start) as f32,
                    window,
                );
            }
        }
    }

    fn decorate(self, cell: &Cell, pos: Point<Pixels>, width: f32, window: &mut Window) {
        let flags = cell.flags;
        let height = self.height();
        let color = cell.underline_color.unwrap_or(cell.fg);
        let mut stroke = |offset: f32, y: f32, length: f32, fg| {
            window.paint_quad(fill(
                Bounds::new(
                    point(pos.x + px(offset), pos.y + px(y)),
                    size(px(length), px(1.)),
                ),
                rgb(fg),
            ));
        };
        if flags.contains(Flags::STRIKEOUT) {
            stroke(0., (height * 0.55).round(), width, cell.fg);
        }
        if flags.contains(Flags::UNDERCURL) {
            window.paint_underline(
                point(pos.x, pos.y + px(height - 4.)),
                px(width),
                &gpui::UnderlineStyle {
                    thickness: px(1.),
                    color: Some(rgb(color).into()),
                    wavy: true,
                },
            );
        } else if flags.intersects(Flags::DASHED_UNDERLINE | Flags::DOTTED_UNDERLINE) {
            let dash: f32 = if flags.contains(Flags::DOTTED_UNDERLINE) {
                1.
            } else {
                4.
            };
            let mut x = 0.;
            while x < width {
                stroke(x, height - 2., dash.min(width - x), color);
                x += dash + 2.;
            }
        } else if flags.intersects(Flags::ALL_UNDERLINES) {
            stroke(0., height - 2., width, color);
            if flags.contains(Flags::DOUBLE_UNDERLINE) {
                stroke(0., height - 4., width, color);
            }
        }
    }

    fn cursor(
        self,
        cell: &Cell,
        shape: CursorShape,
        color: u32,
        pos: Point<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let w = self.width()
            * if cell.flags.contains(Flags::WIDE_CHAR) {
                2.
            } else {
                1.
            };
        let h = self.height();
        let mut rect = |x, y, w, h| {
            window.paint_quad(fill(
                Bounds::new(point(pos.x + px(x), pos.y + px(y)), size(px(w), px(h))),
                rgb(color),
            ))
        };
        match shape {
            CursorShape::Beam => rect(0., 0., 2., h),
            CursorShape::Underline => rect(0., h - 2., w, 2.),
            CursorShape::HollowBlock => {
                rect(0., 0., w, 1.);
                rect(0., h - 1., w, 1.);
                rect(0., 0., 1., h);
                rect(w - 1., 0., 1., h);
            }
            CursorShape::Block => {
                rect(0., 0., w, h);
                if !cell.text.trim().is_empty() {
                    let fg = if cell.bg == color {
                        color ^ 0xffffff
                    } else {
                        cell.bg
                    };
                    let line = self.shape(
                        cell.text.clone().into(),
                        fg,
                        cell.flags,
                        cell.text.len() == 1,
                        window,
                    );
                    let _ = line.paint(pos, px(h), window, cx);
                }
            }
            CursorShape::Hidden => {}
        }
    }

    fn shape_row(
        self,
        cells: &[Cell],
        runs: &mut Vec<(usize, GlyphRun)>,
        budget: usize,
        window: &Window,
    ) {
        let mut count = 0;
        let mut col = 0;
        let font_flags = Flags::BOLD | Flags::ITALIC;
        while col < cells.len() {
            let cell = &cells[col];
            let start = col;
            col += 1;
            if cell.text.is_empty() || cell.text == " " {
                continue;
            }
            let fixed = single_column(cell);
            while fixed
                && self.batch
                && col < cells.len()
                && cells[col].fg == cell.fg
                && cells[col].flags & font_flags == cell.flags & font_flags
                && single_column(&cells[col])
            {
                col += 1;
            }
            let mut text = String::with_capacity((col - start).max(cell.text.len()));
            for c in &cells[start..col] {
                text.push_str(&c.text);
            }
            text.truncate(text.trim_end().len());
            if count < budget {
                let line = self.shape(text.into(), cell.fg, cell.flags, fixed, window);
                if let Some((offset, GlyphRun::Shaped(old))) = runs.get_mut(count) {
                    *offset = start;
                    **old = line;
                } else {
                    runs.truncate(count);
                    runs.push((start, GlyphRun::Shaped(Box::new(line))));
                }
            } else {
                if count == budget {
                    runs.truncate(count);
                }
                runs.push((start, GlyphRun::Text(text.into(), fixed)));
            }
            count += 1;
        }
        runs.truncate(count);
    }

    fn shape(
        self,
        text: gpui::SharedString,
        fg: u32,
        flags: Flags,
        fixed: bool,
        window: &Window,
    ) -> gpui::ShapedLine {
        let mut face = font(self.family.clone());
        if flags.contains(Flags::BOLD) {
            face = face.bold();
        }
        if flags.contains(Flags::ITALIC) {
            face = face.italic();
        }
        let run = TextRun {
            len: text.len(),
            font: face,
            color: rgb(fg).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        window
            .text_system()
            .shape_line(text, px(self.0), &[run], fixed.then(|| px(self.width())))
    }

    fn paint_text(
        self,
        text: String,
        (fg, bg): (u32, Option<u32>),
        pos: Point<Pixels>,
        fixed: bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        let run = TextRun {
            len: text.len(),
            font: font(self.family.clone()),
            color: rgb(fg).into(),
            background_color: bg.map(|v| rgb(v).into()),
            underline: None,
            strikethrough: None,
        };
        let line = window.text_system().shape_line(
            text.into(),
            px(self.0),
            &[run],
            fixed.then(|| px(self.width())),
        );
        let _ = line.paint(pos, px(self.height()), window, cx);
    }
}
impl EntityInputHandler for Pane {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let text = String::from_utf16(self.marked.get(range.clone())?).ok()?;
        *actual = Some(range);
        Some(text)
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.ime_selection.clone(),
            reversed: false,
        })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (!self.marked.is_empty()).then_some(0..self.marked.len())
    }
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked.clear();
        self.ime_selection = 0..0;
        cx.notify();
    }
    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.unmark_text(window, cx);
        if !text.is_empty() {
            self.route(cx, |_| text.as_bytes().to_vec());
        }
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range
            .filter(|r| self.marked.get(r.clone()).is_some())
            .unwrap_or(0..self.marked.len());
        let offset = range.start;
        self.marked.splice(range, text.encode_utf16());
        let len = self.marked.len();
        self.ime_selection = selection
            .map(|r| (offset + r.start).min(len)..(offset + r.end).min(len))
            .unwrap_or(len..len);
        cx.notify();
    }
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(self.caret)
    }
    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.ime_selection.end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_and_selection_settings_migrate_independently() {
        use serde_json::json;
        assert_eq!(copy_settings(&json!({})), (true, true));
        assert_eq!(copy_settings(&json!({"ctrlCCopy":false})), (false, false));
        for automatic in [true, false] {
            for ctrl in [true, false] {
                assert_eq!(
                    copy_settings(&json!({"copyOnSelect":automatic,"ctrlCCopy":ctrl})),
                    (automatic, ctrl)
                );
            }
        }
    }

    #[test]
    fn ctrl_c_copies_only_once_and_the_next_press_can_interrupt() {
        let mut selection = Some(((0, 0), (3, 0)));
        assert!(take_ctrl_selection(&mut selection, false, false).is_none());
        assert!(take_ctrl_selection(&mut selection, true, false).is_some());
        assert!(take_ctrl_selection(&mut selection, true, false).is_none());
        assert_eq!(
            encode_key(&Keystroke::parse("ctrl-c").unwrap(), false),
            Some(vec![3])
        );
        let mut single = Some(((1, 0), (1, 0)));
        assert!(take_ctrl_selection(&mut single, true, false).is_none());
        assert!(take_ctrl_selection(&mut single, true, true).is_some());
        assert!(single.is_none());
    }

    #[test]
    fn broadcast_reports_every_rejection_even_if_the_sender_succeeded() {
        let mut receipt = Delivery::default();
        receipt.record("local", Ok(()));
        receipt.record("db", Err("disconnected".into()));
        receipt.record("serial", Err("full".into()));
        let text = receipt.summary(crate::i18n::Language::English);
        assert!(text.starts_with("1/3 inputs queued"));
        assert!(text.contains("db (disconnected)") && text.contains("serial (full)"));
        assert!(!receipt.failures.is_empty());
    }

    #[test]
    fn terminal_font_skips_missing_and_proportional_faces_in_order() {
        let stack = r#"Missing, Helvetica, , 'Custom Fixed', "Other Mono", monospace"#;
        assert_eq!(
            terminal_font(Some(stack), |name| matches!(
                name,
                "Custom Fixed" | "Other Mono"
            )),
            "Custom Fixed"
        );
        assert_eq!(
            terminal_font(Some(stack), |name| name == "Other Mono"),
            "Other Mono"
        );
    }

    #[test]
    fn terminal_font_uses_platform_default_for_legacy_and_generic_settings() {
        for setting in [
            None,
            Some(""),
            Some("monospace"),
            Some("Unavailable"),
            Some(r#"Consolas, "Courier New", monospace"#),
        ] {
            assert_eq!(
                terminal_font(setting, |name| name == FONT || name == "Courier New"),
                FONT
            );
        }
    }

    #[test]
    fn non_ascii_batching_and_cache_preserve_width_style_and_recency() {
        let mut model = auraterm_terminal_model::TerminalModel::new(12, 1);
        model.feed("─│中e\u{301}".as_bytes());
        let snapshot = model.snapshot();
        let cells = &snapshot.lines[0];
        assert!(single_column(&cells[0]) && single_column(&cells[1]));
        assert!(
            !single_column(&cells[2]) && !single_column(&cells[3]) && !single_column(&cells[4])
        );
        let mut cache = ShapeCache::default();
        let key = |i| ("中".into(), i, 0, false);
        for i in 0..256 {
            cache.get(key(i), Default::default);
        }
        for _ in 0..1024 {
            cache.get(key(0), || panic!("cache miss"));
        }
        cache.get(key(256), Default::default);
        assert_eq!(cache.entries.len(), 256);
        assert!(cache.entries.contains_key(&key(0)));
        assert!(!cache.entries.contains_key(&key(1)));
        assert!(cache.order.len() <= 512);
    }

    #[test]
    fn guest_grid_fits_without_changing_wrap_or_zoom_preferences() {
        let preferred = Metrics(15., 9.);
        let host = TerminalSize {
            cols: 120,
            rows: 40,
        };
        for (w, h) in [(620., 400.), (1000., 600.), (600., 1000.)] {
            let fitted = preferred.fit_host(size(px(w), px(h)), host);
            assert!(fitted.width() * 120. <= w + 0.01);
            assert!(fitted.height() * 40. <= h + 0.01);
            assert!(fitted.0 > 0. && fitted.0 < preferred.0);
        }
        assert!(preferred.fit_host(size(px(1080.), px(800.)), host) == preferred);
        assert!(preferred.fit_host(size(px(0.), px(0.)), host).height() > 0.);
    }

    #[test]
    fn viewport_counts_whole_cells_and_clamps_grid_dimensions() {
        let grid = |w, h| Metrics(15., 9.).grid_size(size(px(w), px(h)));
        assert_eq!(grid(0., 0.), TerminalSize { cols: 2, rows: 1 });
        assert_eq!(grid(728., 499.), TerminalSize { cols: 80, rows: 24 });
        assert_eq!(
            grid(90_000., 90_000.),
            TerminalSize {
                cols: 4000,
                rows: 4000
            }
        );
    }

    #[test]
    fn output_is_coalesced_until_the_grid_is_read_not_just_until_notification() {
        let (tx, rx) = async_channel::bounded(1);
        let frame = PendingFrame::default();
        let parser = frame.clone();
        parser.request(&tx);
        rx.try_recv().unwrap();
        for _ in 0..1000 {
            parser.request(&tx);
        }
        assert!(rx.is_empty());

        frame.begin_draw();
        parser.request(&tx);
        rx.try_recv().unwrap();
        frame.begin_draw();
        assert!(rx.is_empty());
    }

    #[test]
    fn text_is_left_to_ime_and_shortcuts_to_workspace() {
        for key in ["a", "space", "ctrl-shift-t", "ctrl-tab"] {
            assert_eq!(encode_key(&Keystroke::parse(key).unwrap(), false), None);
        }
    }

    #[test]
    #[cfg(windows)]
    fn windows_menu_shortcut_preserves_terminal_f10() {
        let key = |s| encode_key(&Keystroke::parse(s).unwrap(), false);
        assert_eq!(key("ctrl-shift-f10"), None);
        assert_eq!(key("f10").unwrap(), b"\x1b[21~");
        assert_eq!(key("shift-f10").unwrap(), b"\x1b[21;2~");
        assert!(key("ctrl-alt-shift-f10").is_some());
    }

    #[test]
    fn control_bytes_and_cursor_modes() {
        let bytes = |key: &str, app| encode_key(&Keystroke::parse(key).unwrap(), app).unwrap();
        assert_eq!(bytes("ctrl-c", false), b"\x03");
        assert_eq!(bytes("enter", false), b"\r");
        assert_eq!(bytes("up", false), b"\x1b[A");
        assert_eq!(bytes("up", true), b"\x1bOA");
        assert_eq!(bytes("ctrl-left", true), b"\x1b[1;5D");
    }
}
