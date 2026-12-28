use auraterm_native::session::Session;
use auraterm_session_core::pty_broker::{OpenTerminalRequest, PtyBroker, TerminalSize};
use auraterm_terminal_model::{BACKGROUND, MouseAction, Snapshot};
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

#[derive(Clone, Copy)]
struct Metrics(f32);

impl Metrics {
    fn width(self) -> f32 {
        (self.0 * 0.6).round()
    }
    fn height(self) -> f32 {
        (self.0 * 1.33).round()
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
    pub record: serde_json::Value,
    pub target: bool,
    pub recipients: Vec<gpui::WeakEntity<Pane>>,
    pub broadcast_error: Option<String>,
    pub hit: Option<auraterm_terminal_model::Match>,
    background: u32,
    cursor: u32,
    selection_bg: u32,
    family: gpui::SharedString,
    copy_on_select: bool,
    ctrl_copy: bool,
    ctrl_paste: bool,
    middle_paste: bool,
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
    metrics: Metrics,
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
        cx.spawn(async move |view, cx| {
            loop {
                gpui::Timer::after(std::time::Duration::from_millis(100)).await;
                if view
                    .update(cx, |pane, cx| {
                        let mut screen = pane.session.screen.lock().unwrap();
                        if screen.model.flush_expired() {
                            let replies = screen.model.take_replies();
                            drop(screen);
                            pane.session.send(&replies);
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Self {
            record: serde_json::json!({"id":auraterm_native::profile::unique_id(),"title":"Local","session":{"protocol":"local"}}),
            target: false,
            recipients: vec![],
            broadcast_error: None,
            hit: None,
            background: BACKGROUND,
            cursor: 0x89e2ca,
            selection_bg: 0x324f76,
            family: FONT.into(),
            copy_on_select: false,
            ctrl_copy: false,
            ctrl_paste: false,
            middle_paste: false,
            batch: true,
            #[cfg(feature = "workflows")]
            highlights: vec![],
            #[cfg(feature = "workflows")]
            configured: false,
            language: Default::default(),
            focus: cx.focus_handle(),
            session: Session::start_notifying(broker, request, move || signal.request(&tx)),
            pending,
            smoke_marker: None,
            painted: false,
            focused_at_draw: false,
            frames: None,
            painted_at: None,
            metrics: Metrics(15.),
            last_motion: None,
            bounds: Bounds::default(),
            caret: Bounds::default(),
            selection: None,
            scroll: 0.,
            marked: Vec::new(),
            ime_selection: 0..0,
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
        #[cfg(feature = "workflows")]
        if let Some(flow) = auraterm_native::workflows::current()
            && let Ok(stream) = flow.stream(&self.session.id)
            && let Ok(s) = auraterm_services::settings::get_settings(flow.app.clone())
        {
            self.highlights = stream.configure_rules(&self.record, &s);
            if !self.configured
                && s.auto_share_to_cloud
                && self.record["session"]["startOffline"] != true
            {
                flow.auto_share(&self.session.id, &self.record);
            }
            self.configured = true;
        }
        self.language = language;
        self.metrics = Metrics(font_size);
        self.family = terminal_font(settings["fontFamily"].as_str(), |name| {
            is_monospace(text_system, name)
        })
        .to_owned()
        .into();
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
        self.session.screen.lock().unwrap().model.configure(
            settings["scrollback"].as_u64().unwrap_or(10_000) as usize,
            ansi,
            color("foreground").or(light.then_some(0x172333)),
            Some(self.background),
        );
        self.selection = None;
        self.hit = None;
    }

    pub fn find(&mut self, query: &str, repeat: bool, reverse: bool) -> bool {
        self.hit = self.session.screen.lock().unwrap().model.find(
            query,
            if repeat { self.hit } else { None },
            reverse,
        );
        self.selection = self.hit.map(|m| ((m.start, m.row), (m.end, m.row)));
        self.hit.is_some()
    }

    #[cfg(feature = "workflows")]
    pub fn context_text(&self) -> String {
        let s = self.session.screen.lock().unwrap();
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
        let col = ((p.x - self.bounds.left()) / px(self.metrics.width())) as usize;
        let row = ((p.y - self.bounds.top()) / px(self.metrics.height())) as usize;
        let size = self.session.screen.lock().unwrap().size;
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
        let report = self.session.screen.lock().unwrap().model.mouse_report(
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

    fn send_local(&mut self, bytes: &[u8], cx: &mut Context<Self>) -> Result<(), String> {
        self.hit = None;
        self.selection = None;
        self.session.screen.lock().unwrap().model.scroll_to_bottom();
        let result = self.session.try_send(bytes);
        cx.notify();
        result
    }

    pub fn send_command(&mut self, bytes: &[u8], cx: &mut Context<Self>) -> Delivery {
        if self.recipients.is_empty() {
            let screen = self.session.screen.lock().unwrap();
            if !screen.status.is_empty() {
                return Delivery {
                    accepted: 0,
                    failures: vec![screen.status.clone()],
                };
            }
        }
        self.route(cx, |_| bytes.to_vec())
    }

    // Only user input fans out. Mouse reports and terminal replies stay local.
    fn route(
        &mut self,
        cx: &mut Context<Self>,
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
                let state = p.session.screen.lock().unwrap();
                if !state.status.is_empty() {
                    return Err(state.status.clone());
                }
            }
            let bytes = encode(&p.session.screen.lock().unwrap().model);
            p.send_local(&bytes, cx)
        };
        let sent = deliver(self, cx);
        result.record(self.record["title"].as_str().unwrap_or("Session"), sent);
        for recipient in &self.recipients {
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

    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.marked.is_empty() {
            return;
        }
        let key = &event.keystroke;
        let m = key.modifiers;
        let shortcut = (m.control && m.shift) || (cfg!(target_os = "macos") && m.platform);
        if (m.control || (cfg!(target_os = "macos") && m.platform))
            && matches!(key.key.as_str(), "=" | "+" | "-" | "0")
        {
            self.metrics.0 = match key.key.as_str() {
                "-" => (self.metrics.0 - 1.).max(8.),
                "0" => 15.,
                _ => (self.metrics.0 + 1.).min(72.),
            };
            self.selection = None;
            cx.notify();
        } else if (shortcut || self.ctrl_paste && m.control && !m.alt) && key.key == "v" {
            if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                self.route(cx, |model| model.paste(&text));
            }
        } else if (shortcut
            || self.ctrl_copy && self.selection.is_some_and(|(a, b)| a != b) && m.control)
            && key.key == "c"
        {
            if let Some((a, b)) = self.selection {
                let text = self.session.screen.lock().unwrap().model.selection(a, b);
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
        } else {
            if key.key == "f3" && self.hit.is_some() {
                return;
            }
            if encode_key(key, false).is_none() {
                return;
            }
            self.route(cx, |model| {
                encode_key(key, model.application_cursor()).unwrap()
            });
        }
        cx.stop_propagation();
    }

    fn draw(
        &mut self,
        bounds: Bounds<Pixels>,
        snap: &mut Snapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.bounds = bounds;
        let grid = self.metrics.grid_size(bounds.size);
        let status = self.session.with_resized_screen(grid, |state| {
            // Acknowledge under the screen lock. Later output requests a new
            // frame even if it arrives while this one is still being painted.
            self.pending.begin_draw();
            state.model.snapshot_into(snap);
            state.display_status().to_owned()
        });
        window.handle_input(
            &self.focus,
            ElementInputHandler::new(bounds, cx.entity()),
            cx,
        );
        let origin = |col: usize, row: usize| {
            point(
                bounds.left() + px(self.metrics.width() * col as f32),
                bounds.top() + px(self.metrics.height() * row as f32),
            )
        };
        #[cfg(feature = "workflows")]
        if !self.highlights.is_empty() {
            for cells in &mut snap.lines {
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
            metrics: self.metrics,
            batch: self.batch,
            family: &self.family,
            selection_bg: self.selection_bg,
            background: self.background,
        };
        let cursor = snap.cursor.unwrap_or_default();
        self.caret = Bounds::new(
            origin(cursor.0, cursor.1),
            size(px(self.metrics.width()), px(self.metrics.height())),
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
        painter.paint_grid(snap, self.selection, bounds, window, cx);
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
        if self.focused_at_draw {
            if !self.marked.is_empty() {
                painter.paint_text(
                    String::from_utf16_lossy(&self.marked),
                    (0x101820, Some(0x9de7dc)),
                    self.caret.origin,
                    false,
                    window,
                    cx,
                );
            } else if cursor_visible {
                window.paint_quad(fill(
                    Bounds::new(self.caret.origin, size(px(2.), px(self.metrics.height()))),
                    rgb(self.cursor),
                ));
            }
        }
        let status = self.broadcast_error.as_deref().unwrap_or(&status);
        if !status.is_empty() {
            let text = self.language.status(status).replace(['\n', '\r'], " ");
            painter.paint_text(
                text,
                (0xffdfb0, Some(0x482e1f)),
                point(bounds.left(), bounds.bottom() - px(self.metrics.height())),
                false,
                window,
                cx,
            );
        }
    }
}

fn copy_settings(settings: &serde_json::Value) -> (bool, bool) {
    let ctrl = settings["ctrlCCopy"] != false;
    (settings["copyOnSelect"].as_bool().unwrap_or(ctrl), ctrl)
}

fn encode_key(key: &Keystroke, app: bool) -> Option<Vec<u8>> {
    let m = key.modifiers;
    if m.platform || (m.control && m.alt) {
        return None;
    }
    let code = match key.key.as_str() {
        "enter" => "\r",
        "backspace" => "\x7f",
        "escape" => "\x1b",
        "tab" if m.control => return None,
        "tab" if m.shift => "\x1b[Z",
        "tab" => "\t",
        "insert" => "\x1b[2~",
        "delete" => "\x1b[3~",
        "pageup" => "\x1b[5~",
        "pagedown" => "\x1b[6~",
        "up" | "down" | "right" | "left" | "home" | "end" => {
            let final_byte = match key.key.as_str() {
                "up" => 'A',
                "down" => 'B',
                "right" => 'C',
                "left" => 'D',
                "home" => 'H',
                _ => 'F',
            };
            let modifiers = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.control as u8;
            let prefix = if modifiers > 1 {
                format!("[1;{modifiers}")
            } else if app {
                "O".into()
            } else {
                "[".into()
            };
            return Some(format!("\x1b{prefix}{final_byte}").into_bytes());
        }
        "f1" => "\x1bOP",
        "f2" => "\x1bOQ",
        "f3" => "\x1bOR",
        "f4" => "\x1bOS",
        "f5" => "\x1b[15~",
        "f6" => "\x1b[17~",
        "f7" => "\x1b[18~",
        "f8" => "\x1b[19~",
        "f9" => "\x1b[20~",
        "f10" => "\x1b[21~",
        "f11" => "\x1b[23~",
        "f12" => "\x1b[24~",
        "space" if m.control => return Some(vec![0]),
        s if m.control && !m.shift && s.len() == 1 => {
            let ch = s.as_bytes()[0].to_ascii_uppercase();
            return (b'@'..=b'_').contains(&ch).then(|| vec![ch & 31]);
        }
        s if m.alt && !cfg!(target_os = "macos") && s.len() == 1 => {
            return Some(vec![27, s.as_bytes()[0]]);
        }
        // Printable text arrives through EntityInputHandler, including IME commits.
        _ => return None,
    };
    Some(code.as_bytes().to_vec())
}

impl Render for Pane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        div()
            .size_full()
            .px(px(8.))
            .overflow_hidden()
            .bg(rgb(self.background))
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, _, w, cx| {
                    if this.middle_paste
                        && let Some(text) = cx.read_from_clipboard().and_then(|v| v.text())
                    {
                        this.focus.focus(w);
                        this.route(cx, |model| model.paste(&text));
                    }
                }),
            )
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, window, cx| {
                    this.focus.focus(window);
                    let pos = this.cell(e.position);
                    this.selection = if this.mouse(MouseAction::Press, pos, e.modifiers, 1) {
                        None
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
                    if this.copy_on_select
                        && let Some((a, b)) = this.selection
                        && a != b
                    {
                        let text = this.session.screen.lock().unwrap().model.selection(a, b);
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                    }
                    if this.focus.is_focused(window) && this.selection.is_none() {
                        this.mouse(MouseAction::Release, this.cell(e.position), e.modifiers, 1);
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, window, cx| {
                if e.dragging() && !this.focus.is_focused(window) {
                    return;
                }
                let pos = this.cell(e.position);
                if this.last_motion == Some(pos) {
                    return;
                }
                this.last_motion = Some(pos);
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
                this.scroll +=
                    e.delta.pixel_delta(px(this.metrics.height())).y / px(this.metrics.height());
                let lines = this.scroll.trunc() as i32;
                if lines != 0 {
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
                        this.session.screen.lock().unwrap().model.scroll(lines);
                    }
                    cx.notify();
                }
            }))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        // Keep the grid buffer only while this pane is visible.
                        // GPUI releases element state when its tab stops painting.
                        let id = ("terminal-grid", view.entity_id()).into();
                        window.with_global_id(id, |id, window| {
                            window.with_element_state(id, |frame: Option<Snapshot>, window| {
                                let mut frame = frame.unwrap_or_default();
                                view.update(cx, |pane, cx| {
                                    pane.draw(bounds, &mut frame, window, cx)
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
            // Batch ASCII runs. Shape wide and combining cells separately, keeping
            // their following glyphs anchored to the terminal's column positions.
            col = 0;
            while col < cells.len() {
                let cell = &cells[col];
                let start = col;
                col += 1;
                if cell.text.is_empty() || cell.text == " " {
                    continue;
                }
                let mut text = cell.text.clone();
                let ascii = text.len() == 1;
                while ascii
                    && self.batch
                    && col < cells.len()
                    && cells[col].fg == cell.fg
                    && cells[col].text.len() == 1
                {
                    text.push_str(&cells[col].text);
                    col += 1;
                }
                text.truncate(text.trim_end().len());
                self.paint_text(text, (cell.fg, None), pos(start), ascii, window, cx);
            }
        }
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
    fn viewport_counts_whole_cells_and_clamps_grid_dimensions() {
        let grid = |w, h| Metrics(15.).grid_size(size(px(w), px(h)));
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
    fn control_bytes_and_cursor_modes() {
        let bytes = |key: &str, app| encode_key(&Keystroke::parse(key).unwrap(), app).unwrap();
        assert_eq!(bytes("ctrl-c", false), b"\x03");
        assert_eq!(bytes("enter", false), b"\r");
        assert_eq!(bytes("up", false), b"\x1b[A");
        assert_eq!(bytes("up", true), b"\x1bOA");
        assert_eq!(bytes("ctrl-left", true), b"\x1b[1;5D");
    }
}
