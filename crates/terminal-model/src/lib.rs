//! Headless terminal model. One instance owns the VT parser for one byte stream.
//! Consume replies after each feed, outside the event-hub callback.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::{Cell as GridCell, Flags};
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::{point_to_viewport, viewport_to_point, Config, Osc52, TermMode};
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor, Processor, Rgb};
use alacritty_terminal::Term;

/// Colors are packed 0xRRGGBB, using the stable client's DEFAULT_THEME.
pub const FOREGROUND: u32 = 0xdcdcdc;
pub const BACKGROUND: u32 = 0x000000;
const ANSI: [u32; 16] = [
    0x1f252d, 0xc35b65, 0x7fb069, 0xd0b26f, 0x6ca0d8, 0xa889d8, 0x5fb3b3, 0xdcdcdc, 0x5c6370,
    0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xffffff,
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    /// A space for a blank cell, empty for the trailing half of a wide glyph.
    pub text: String,
    pub fg: u32,
    pub bg: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub lines: Vec<Vec<Cell>>,
    /// Zero-based column and row in the visible grid.
    pub cursor: Option<(usize, usize)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Match {
    pub line: i32,
    pub start: usize,
    pub end: usize,
    pub row: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseAction {
    Press,
    Release,
    Drag,
    Motion,
    WheelUp,
    WheelDown,
}

#[derive(Clone, Default)]
struct Replies(Arc<Mutex<Vec<Event>>>);

impl EventListener for Replies {
    fn send_event(&self, event: Event) {
        if matches!(
            event,
            Event::PtyWrite(_) | Event::ColorRequest(..) | Event::TextAreaSizeRequest(_)
        ) {
            self.0.lock().unwrap().push(event);
        }
    }
}

struct Size(u16, u16);

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }
    fn screen_lines(&self) -> usize {
        self.1.max(1) as usize
    }
    fn columns(&self) -> usize {
        self.0.max(2) as usize
    }
}

pub struct TerminalModel {
    term: Term<Replies>,
    parser: Processor,
    replies: Replies,
}

impl TerminalModel {
    pub fn new(cols: u16, rows: u16) -> Self {
        let replies = Replies::default();
        let config = Config {
            scrolling_history: 10_000,
            osc52: Osc52::Disabled,
            ..Config::default()
        };
        Self {
            term: Term::new(config, &Size(cols, rows), replies.clone()),
            parser: Processor::new(),
            replies,
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.flush_expired();
        self.parser.advance(&mut self.term, bytes);
    }

    /// Poll during idle periods to flush an unterminated synchronized update.
    /// A true result means the caller should drain replies and schedule a draw.
    pub fn flush_expired(&mut self) -> bool {
        if self
            .parser
            .sync_timeout()
            .sync_timeout()
            .is_some_and(|t| t <= Instant::now())
        {
            self.parser.stop_sync(&mut self.term);
            true
        } else {
            false
        }
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.term.resize(Size(cols, rows));
    }

    /// Positive deltas move towards older lines. Never moves the PTY cursor.
    pub fn scroll(&mut self, lines: i32) {
        // The underlying delta is added to the current display offset as i32.
        let history = self.term.history_size() as i32;
        self.term
            .scroll_display(Scroll::Delta(lines.clamp(-history, history)));
    }

    pub fn scroll_to_bottom(&mut self) {
        self.term.scroll_display(Scroll::Bottom);
    }

    /// Search logical cell contents, retaining the physical column occupied
    /// by each UTF-8 byte. Wide spacers are not additional characters.
    pub fn find(&mut self, text: &str, previous: Option<Match>, reverse: bool) -> Option<Match> {
        let needle = text.to_lowercase();
        if needle.is_empty() {
            return None;
        }
        let oldest = -(self.term.history_size() as i32);
        let newest = self.term.screen_lines() as i32 - 1;
        let first = previous
            .map(|m| m.line.clamp(oldest, newest))
            .unwrap_or(if reverse { newest } else { oldest });
        let span = newest - oldest + 1;
        for step in 0..=span {
            let line =
                oldest + (first - oldest + if reverse { -step } else { step }).rem_euclid(span);
            let mut row = String::new();
            let mut columns = Vec::new();
            for col in 0..self.term.columns() {
                let cell = &self.term.grid()[Line(line)][Column(col)];
                if cell
                    .flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                {
                    continue;
                }
                if cell.flags.contains(Flags::HIDDEN) {
                    row.push(' ')
                } else {
                    row.extend(cell.c.to_lowercase());
                    if let Some(marks) = cell.zerowidth() {
                        for c in marks {
                            row.extend(c.to_lowercase())
                        }
                    }
                }
                columns.resize(row.len(), col);
            }
            let mut hits = row.trim_end().match_indices(&needle).filter(|(offset, _)| {
                step != 0
                    || previous.is_none_or(|m| {
                        if reverse {
                            columns[*offset] < m.start
                        } else {
                            columns[*offset] > m.start
                        }
                    })
            });
            let Some((offset, _)) = (if reverse { hits.last() } else { hits.next() }) else {
                continue;
            };
            let start = columns[offset];
            let mut end = columns[offset + needle.len() - 1];
            if self.term.grid()[Line(line)][Column(end)]
                .flags
                .contains(Flags::WIDE_CHAR)
            {
                end += 1
            }
            let old = self.term.grid().display_offset() as i32;
            let desired = (newest / 2 - line).clamp(0, -oldest);
            self.term.scroll_display(Scroll::Delta(desired - old));
            return Some(Match {
                line,
                start,
                end,
                row: (line + desired) as usize,
            });
        }
        None
    }

    pub fn application_cursor(&self) -> bool {
        self.term.mode().contains(TermMode::APP_CURSOR)
    }

    /// Left button, motion and wheel. None requests local selection/scrolling.
    /// An empty report means the application owns this event but did not
    /// request this kind of motion or cannot represent the coordinates.
    pub fn mouse_report(
        &self,
        action: MouseAction,
        (x, y): (usize, usize),
        ctrl: bool,
        alt: bool,
    ) -> Option<Vec<u8>> {
        use MouseAction::*;
        let mode = self.term.mode();
        if !mode.intersects(TermMode::MOUSE_MODE) {
            if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL)
                && matches!(action, WheelUp | WheelDown)
            {
                let prefix = if self.application_cursor() {
                    b'O'
                } else {
                    b'['
                };
                return Some(vec![
                    27,
                    prefix,
                    if action == WheelUp { b'A' } else { b'B' },
                ]);
            }
            return None;
        }
        let sgr = mode.contains(TermMode::SGR_MOUSE);
        let button = match action {
            Release if !sgr => 3,
            Press | Release => 0,
            Drag if mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) => 32,
            Motion if mode.contains(TermMode::MOUSE_MOTION) => 35,
            Drag | Motion => return Some(Vec::new()),
            WheelUp => 64,
            WheelDown => 65,
        } + 16 * ctrl as u8
            + 8 * alt as u8;
        if sgr {
            let suffix = if action == Release { 'm' } else { 'M' };
            return Some(format!("\x1b[<{button};{};{}{suffix}", x + 1, y + 1).into_bytes());
        }
        let utf8 = mode.contains(TermMode::UTF8_MOUSE);
        if x.max(y) >= if utf8 { 2015 } else { 223 } {
            return Some(Vec::new());
        }
        let mut bytes = vec![27, b'[', b'M', button + 32];
        for coordinate in [x, y] {
            if utf8 {
                let ch = char::from_u32(coordinate as u32 + 33).unwrap();
                bytes.extend_from_slice(ch.encode_utf8(&mut [0; 4]).as_bytes());
            } else {
                bytes.push(coordinate as u8 + 33);
            }
        }
        Some(bytes)
    }

    pub fn paste(&self, text: &str) -> Vec<u8> {
        let normalized = text.replace("\r\n", "\r").replace('\n', "\r");
        if self.term.mode().contains(TermMode::BRACKETED_PASTE) {
            // Embedded ESC or C1 CSI must not prematurely terminate the paste.
            let safe = normalized.replace(['\x1b', '\u{9b}'], "");
            format!("\x1b[200~{safe}\x1b[201~").into_bytes()
        } else {
            normalized.into_bytes()
        }
    }

    /// Drain exactly once, in parser order. Pixel dimensions are unknown here.
    pub fn take_replies(&mut self) -> Vec<u8> {
        let mut bytes = Vec::new();
        for event in self.replies.0.lock().unwrap().drain(..) {
            let reply = match event {
                Event::PtyWrite(text) => text,
                Event::ColorRequest(index, format) => {
                    let [_, r, g, b] = palette(self.term.colors(), index).to_be_bytes();
                    format(Rgb { r, g, b })
                }
                Event::TextAreaSizeRequest(format) => format(WindowSize {
                    num_cols: self.term.columns() as u16,
                    num_lines: self.term.screen_lines() as u16,
                    cell_width: 0,
                    cell_height: 0,
                }),
                _ => continue,
            };
            bytes.extend_from_slice(reply.as_bytes());
        }
        bytes
    }

    /// Both endpoints are inclusive (column, row) in the current viewport.
    pub fn selection(&self, start: (usize, usize), end: (usize, usize)) -> String {
        let point = |(col, row): (usize, usize)| {
            viewport_to_point(
                self.term.grid().display_offset(),
                Point::new(
                    row.min(self.term.screen_lines() - 1),
                    Column(col.min(self.term.columns() - 1)),
                ),
            )
        };
        let (a, b) = (point(start), point(end));
        self.term.bounds_to_string(a.min(b), a.max(b))
    }

    /// Inspect the last CRLF-terminated row without scrolling or copying the grid.
    pub fn preceding_row(&self) -> Option<String> {
        let row = self.term.grid().cursor.point.line - 1usize;
        if row.0 < -(self.term.history_size() as i32) {
            return None;
        }
        Some(self.term.bounds_to_string(
            Point::new(row, Column(0)),
            Point::new(row, Column(self.term.columns() - 1)),
        ))
    }

    /// Copies the viewport only. Background sessions can keep feeding without
    /// allocating render snapshots or visiting any scrollback cells.
    pub fn snapshot(&self) -> Snapshot {
        let view = self.term.renderable_content();
        let rows = self.term.screen_lines();
        let cursor = point_to_viewport(view.display_offset, view.cursor.point)
            .filter(|p| view.cursor.shape != CursorShape::Hidden && p.line < rows)
            .map(|p| (p.column.0, p.line));
        let mut lines = Vec::with_capacity(rows);
        for cell in view.display_iter {
            if cell.point.column.0 == 0 {
                lines.push(Vec::with_capacity(self.term.columns()));
            }
            lines
                .last_mut()
                .unwrap()
                .push(render(cell.cell, view.colors));
        }
        Snapshot { lines, cursor }
    }
}

fn render(cell: &GridCell, colors: &Colors) -> Cell {
    let text = if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
        String::new()
    } else if cell
        .flags
        .intersects(Flags::HIDDEN | Flags::LEADING_WIDE_CHAR_SPACER)
        || cell.c == '\t'
    {
        " ".to_owned()
    } else {
        let mut text = cell.c.to_string();
        if let Some(marks) = cell.zerowidth() {
            text.extend(marks);
        }
        text
    };

    let mut fg = resolve(colors, cell.fg, cell.flags.contains(Flags::BOLD));
    let mut bg = resolve(colors, cell.bg, false);
    if cell.flags.contains(Flags::INVERSE) {
        std::mem::swap(&mut fg, &mut bg);
    }
    Cell { text, fg, bg }
}

fn packed(rgb: Rgb) -> u32 {
    u32::from_be_bytes([0, rgb.r, rgb.g, rgb.b])
}

fn resolve(colors: &Colors, color: Color, bold: bool) -> u32 {
    let index = match color {
        Color::Spec(rgb) => return packed(rgb),
        Color::Indexed(index) => index as usize,
        Color::Named(name) => name as usize,
    };
    palette(colors, if bold && index < 8 { index + 8 } else { index })
}

fn palette(colors: &Colors, index: usize) -> u32 {
    if let Some(rgb) = colors[index] {
        return packed(rgb);
    }
    match index {
        0..=15 => ANSI[index],
        16..=231 => {
            let n = index - 16;
            let level = [0, 95, 135, 175, 215, 255];
            u32::from_be_bytes([0, level[n / 36], level[n / 6 % 6], level[n % 6]])
        }
        232..=255 => (8 + 10 * (index as u32 - 232)) * 0x010101,
        i if i == NamedColor::Background as usize => BACKGROUND,
        i if i == NamedColor::Cursor as usize => 0xffffff,
        _ => FOREGROUND,
    }
}
