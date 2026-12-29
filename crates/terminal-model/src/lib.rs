//! Headless terminal model. One instance owns the VT parser for one byte stream.
//! Consume replies after each feed, outside the event-hub callback.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point};
pub use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::cell::{Cell as GridCell, LineLength};
use alacritty_terminal::term::color::Colors;
pub use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::{point_to_viewport, viewport_to_point, Config, Osc52};
use alacritty_terminal::vte::ansi::{Color, NamedColor, Processor, Rgb};
pub use alacritty_terminal::vte::ansi::{CursorShape, CursorStyle};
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
    pub flags: Flags,
    pub underline_color: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub lines: Vec<Vec<Cell>>,
    /// Zero-based column and row in the visible grid.
    pub cursor: Option<(usize, usize)>,
    pub cursor_style: CursorStyle,
    pub cursor_color: Option<u32>,
}

/// A single viewport consumes damage. Switching buffers forces a complete
/// refresh, including when a hidden tab recreates its element state.
#[derive(Default)]
pub struct Viewport {
    pub frame: Snapshot,
    pub dirty: Vec<usize>,
    owner: Arc<()>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Match {
    pub line: i32,
    pub start: usize,
    pub end: usize,
    pub row: usize,
    /// Last row of the match, relative to its first physical row.
    pub wrapped_rows: usize,
}

// Fold the query and grid cells identically. str::to_lowercase treats a final
// Greek sigma differently from char::to_lowercase on an individual cell.
fn push_search_char(text: &mut String, c: char) {
    match c {
        'ς' => text.push('σ'),
        c if c.is_ascii() => text.push(c.to_ascii_lowercase()),
        _ => text.extend(c.to_lowercase()),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseAction {
    Press,
    Release,
    MiddlePress,
    MiddleRelease,
    RightPress,
    RightRelease,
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
            Event::ClipboardStore(..)
                | Event::PtyWrite(_)
                | Event::ColorRequest(..)
                | Event::TextAreaSizeRequest(_)
        ) {
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(event);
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

pub struct HistorySearch {
    revision: u64,
    needle: String,
    previous: Option<Match>,
    reverse: bool,
    next: i32,
    row: String,
    columns: Vec<(usize, usize)>,
}

pub struct TerminalModel {
    viewport: Option<Arc<()>>,
    revision: u64,
    changed: bool,
    term: Term<Replies>,
    parser: Processor,
    replies: Replies,
    palette: Colors,
    clipboard: Option<String>,
    osc52_copy: bool,
}

impl TerminalModel {
    pub fn new(cols: u16, rows: u16) -> Self {
        let replies = Replies::default();
        let config = Config {
            scrolling_history: 10_000,
            kitty_keyboard: true,
            osc52: Osc52::Disabled,
            ..Config::default()
        };
        Self {
            term: Term::new(config, &Size(cols, rows), replies.clone()),
            revision: 0,
            viewport: None,
            changed: true,
            palette: Colors::default(),
            clipboard: None,
            osc52_copy: false,
            parser: Processor::new(),
            replies,
        }
    }

    /// Application defaults, underneath any colors explicitly set by the terminal.
    pub fn configure(
        &mut self,
        history: usize,
        ansi: [Option<u32>; 16],
        fg: Option<u32>,
        bg: Option<u32>,
    ) {
        self.configure_display(history, ansi, fg, bg, CursorStyle::default(), None);
    }

    pub fn configure_display(
        &mut self,
        history: usize,
        ansi: [Option<u32>; 16],
        fg: Option<u32>,
        bg: Option<u32>,
        cursor: CursorStyle,
        cursor_color: Option<u32>,
    ) {
        self.invalidate();
        self.term.set_options(Config {
            default_cursor_style: cursor,
            scrolling_history: history.min(100_000),
            kitty_keyboard: true,
            osc52: if self.osc52_copy {
                Osc52::OnlyCopy
            } else {
                Osc52::Disabled
            },
            ..Config::default()
        });
        let rgb = |v: u32| Rgb {
            r: (v >> 16) as u8,
            g: (v >> 8) as u8,
            b: v as u8,
        };
        for (i, value) in ansi.into_iter().enumerate() {
            self.palette[i] = value.map(rgb);
        }
        self.palette[NamedColor::Foreground] = fg.map(rgb);
        self.palette[NamedColor::Background] = bg.map(rgb);
        self.palette[NamedColor::Cursor] = cursor_color.map(rgb);
    }

    /// Applied on the next configure_display. Clipboard reads stay disabled.
    pub fn allow_clipboard_copy(&mut self, enabled: bool) {
        self.osc52_copy = enabled;
        if !enabled {
            self.clipboard = None;
        }
    }

    pub fn take_clipboard(&mut self) -> Option<String> {
        self.clipboard.take()
    }

    pub fn keyboard_mode(&self) -> TermMode {
        *self.term.mode() & TermMode::KITTY_KEYBOARD_PROTOCOL
    }

    pub fn clear_screen(&mut self) {
        use alacritty_terminal::vte::ansi::{ClearMode, Handler};
        self.term.clear_screen(ClearMode::All);
        self.term.goto(0, 0);
        self.scroll_to_bottom();
        self.invalidate();
    }

    fn invalidate(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.changed = true;
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.invalidate();
        self.flush_expired();
        self.parser.advance(&mut self.term, bytes);
    }

    pub fn sync_deadline(&self) -> Option<Instant> {
        self.parser.sync_timeout().sync_timeout()
    }

    pub fn finish_stream(&mut self) {
        if self.sync_deadline().is_some() {
            self.invalidate();
            self.parser.stop_sync(&mut self.term);
        }
    }

    /// Flush an unterminated synchronized update at its deadline.
    /// A true result means the caller should drain replies and schedule a draw.
    pub fn flush_expired(&mut self) -> bool {
        if self
            .parser
            .sync_timeout()
            .sync_timeout()
            .is_some_and(|t| t <= Instant::now())
        {
            self.invalidate();
            self.parser.stop_sync(&mut self.term);
            true
        } else {
            false
        }
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.invalidate();
        self.term.resize(Size(cols, rows));
    }

    /// Positive deltas move towards older lines. Never moves the PTY cursor.
    pub fn scroll(&mut self, lines: i32) {
        self.changed = true;
        // The underlying delta is added to the current display offset as i32.
        let history = self.term.history_size() as i32;
        self.term
            .scroll_display(Scroll::Delta(lines.clamp(-history, history)));
    }

    pub fn scroll_to_bottom(&mut self) {
        self.changed = true;
        self.term.scroll_display(Scroll::Bottom);
    }

    /// Search logical cell contents, retaining the physical column occupied
    /// by each UTF-8 byte. Wide spacers are not additional characters.
    pub fn find(&mut self, text: &str, previous: Option<Match>, reverse: bool) -> Option<Match> {
        let mut search = self.search(text, previous, reverse);
        loop {
            match self.scan(&mut search) {
                std::task::Poll::Pending => continue,
                std::task::Poll::Ready(hit) => return self.reveal(&search, hit),
            }
        }
    }

    pub fn search(&self, text: &str, previous: Option<Match>, reverse: bool) -> HistorySearch {
        let mut needle = String::with_capacity(text.len());
        for c in text.chars() {
            push_search_char(&mut needle, c);
        }
        HistorySearch {
            revision: self.revision,
            needle,
            previous,
            reverse,
            next: 0,
            row: String::with_capacity(self.term.columns()),
            columns: Vec::with_capacity(self.term.columns()),
        }
    }

    pub fn current(&self, search: &HistorySearch) -> bool {
        self.revision == search.revision
    }

    /// Bound each lock acquisition by the grid width. No scrolling occurs
    /// until the UI accepts this exact request and revision.
    pub fn scan(&self, search: &mut HistorySearch) -> std::task::Poll<Option<Match>> {
        use std::task::Poll;
        if !self.current(search) || search.needle.is_empty() {
            return Poll::Ready(None);
        }
        let previous = search.previous;
        let reverse = search.reverse;
        let needle = &search.needle;
        let row = &mut search.row;
        let columns = &mut search.columns;
        let oldest = -(self.term.history_size() as i32);
        let newest = self.term.screen_lines() as i32 - 1;
        let first = previous
            .map(|m| m.line.clamp(oldest, newest))
            .unwrap_or(if reverse { newest } else { oldest });
        let span = newest - oldest + 1;
        let limit = span + i32::from(previous.is_some());
        let budget = (8192 / (self.term.columns() + needle.len())).clamp(1, 128) as i32;
        let stop = limit.min(search.next + budget);
        for step in search.next..stop {
            let line =
                oldest + (first - oldest + if reverse { -step } else { step }).rem_euclid(span);
            row.clear();
            columns.clear();
            // Each physical row owns hits starting there. Peek only as far
            // into its soft continuation as needed, in either search direction.
            let mut first_bytes = 0;
            for physical in line..=newest {
                let cells = &self.term.grid()[Line(physical)];
                let delta = (physical - line) as usize;
                for (col, cell) in cells[..cells.line_length()].iter().enumerate() {
                    if delta > 0 && row.len() >= first_bytes + needle.len() {
                        break;
                    }
                    if cell
                        .flags
                        .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                    {
                        continue;
                    }
                    if cell.flags.contains(Flags::HIDDEN) {
                        row.push(' ')
                    } else {
                        push_search_char(row, cell.c);
                        if let Some(marks) = cell.zerowidth() {
                            for &c in marks {
                                push_search_char(row, c);
                            }
                        }
                    }
                    columns.resize(row.len(), (delta, col));
                }
                if delta == 0 {
                    first_bytes = row.len();
                }
                if !cells[self.term.last_column()]
                    .flags
                    .contains(Flags::WRAPLINE)
                    || first_bytes == 0
                    || row.len() >= first_bytes + needle.len()
                {
                    break;
                }
            }
            let mut hits = row
                .trim_end()
                .match_indices(needle.as_str())
                .take_while(|(offset, _)| *offset < first_bytes)
                .filter(|(offset, _)| {
                    step != 0
                        || previous.is_none_or(|m| {
                            if reverse {
                                columns[*offset].1 < m.start
                            } else {
                                columns[*offset].1 > m.start
                            }
                        })
                });
            let Some((offset, _)) = (if reverse { hits.last() } else { hits.next() }) else {
                continue;
            };
            let start = columns[offset].1;
            let (wrapped_rows, mut end) = columns[offset + needle.len() - 1];
            let cells = &self.term.grid()[Line(line + wrapped_rows as i32)];
            if cells[Column(end)].flags.contains(Flags::WIDE_CHAR) {
                end += 1
            }
            return Poll::Ready(Some(Match {
                line,
                start,
                end,
                row: 0,
                wrapped_rows,
            }));
        }
        search.next = stop;
        if stop == limit {
            Poll::Ready(None)
        } else {
            Poll::Pending
        }
    }

    pub fn reveal(&mut self, search: &HistorySearch, hit: Option<Match>) -> Option<Match> {
        if !self.current(search) {
            return None;
        }
        let mut hit = hit?;
        let newest = self.term.screen_lines() as i32 - 1;
        let old = self.term.grid().display_offset() as i32;
        let margin = (newest - hit.wrapped_rows as i32).max(0) / 2;
        let desired = (margin - hit.line).clamp(0, self.term.history_size() as i32);
        self.term.scroll_display(Scroll::Delta(desired - old));
        self.changed = true;
        hit.row = (hit.line + desired) as usize;
        Some(hit)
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
            Release | MiddleRelease | RightRelease if !sgr => 3,
            MiddlePress | MiddleRelease => 1,
            RightPress | RightRelease => 2,
            Press | Release => 0,
            Drag if mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) => 32,
            Motion if mode.contains(TermMode::MOUSE_MOTION) => 35,
            Drag | Motion => return Some(Vec::new()),
            WheelUp => 64,
            WheelDown => 65,
        } + 16 * ctrl as u8
            + 8 * alt as u8;
        if sgr {
            let suffix = if matches!(action, Release | MiddleRelease | RightRelease) {
                'm'
            } else {
                'M'
            };
            return Some(format!("\x1b[<{button};{};{}{suffix}", x + 1, y + 1).into_bytes());
        }
        let utf8 = mode.contains(TermMode::UTF8_MOUSE);
        if x.max(y) >= if utf8 { 2015 } else { 223 } {
            return Some(Vec::new());
        }
        let mut bytes = vec![27, b'[', b'M', button + 32];
        for coordinate in [x, y] {
            if utf8 {
                let ch = char::from_u32(coordinate as u32 + 33)?;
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
        for event in self
            .replies
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .drain(..)
        {
            let reply = match event {
                Event::ClipboardStore(_, text) if self.osc52_copy => {
                    self.clipboard = Some(text);
                    continue;
                }
                Event::PtyWrite(text) => text,
                Event::ColorRequest(index, format) => {
                    let [_, r, g, b] = self.term.colors()[index]
                        .or(self.palette[index])
                        .map(packed)
                        .unwrap_or_else(|| palette(self.term.colors(), index))
                        .to_be_bytes();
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

    fn viewport_point(&self, (col, row): (usize, usize)) -> Point {
        let mut p = viewport_to_point(
            self.term.grid().display_offset(),
            Point::new(
                row.min(self.term.screen_lines() - 1),
                Column(col.min(self.term.columns() - 1)),
            ),
        );
        if p.column.0 > 0 && self.term.grid()[p].flags.contains(Flags::WIDE_CHAR_SPACER) {
            p.column -= 1;
        }
        p
    }

    pub fn click_range(&self, at: (usize, usize), line: bool) -> ((usize, usize), (usize, usize)) {
        let point = self.viewport_point(at);
        let left = if line {
            self.term.line_search_left(point)
        } else {
            self.term.semantic_search_left(point)
        };
        let right = if line {
            self.term.line_search_right(point)
        } else {
            self.term.semantic_search_right(point)
        };
        let offset = self.term.grid().display_offset();
        let last = (self.term.columns() - 1, self.term.screen_lines() - 1);
        let pos = |p| point_to_viewport(offset, p).map(|v| (v.column.0, v.line));
        let start = pos(left).unwrap_or((0, 0));
        let end = pos(right).filter(|p| p.1 <= last.1).unwrap_or(last);
        (start, end)
    }

    /// OSC 8 takes precedence. For plain text collect only the wrapped
    /// logical line near the pointer, retaining the clicked byte offset.
    pub fn link_text(&self, at: (usize, usize)) -> (String, Option<usize>) {
        let p = self.viewport_point(at);
        let grid = self.term.grid();
        if let Some(link) = grid[p].hyperlink() {
            return (link.uri().to_string(), None);
        }
        let mut first = p.line;
        let last = self.term.last_column();
        let limit = 8192 / self.term.columns() + 1;
        for _ in 0..limit {
            if first <= self.term.topmost_line()
                || !grid[first - 1usize][last].flags.contains(Flags::WRAPLINE)
            {
                break;
            }
            first -= 1;
        }
        let mut text = String::new();
        let mut offset = 0;
        for line in first.0..=self.term.bottommost_line().0.min(p.line.0 + limit as i32) {
            let row = &grid[Line(line)];
            for col in 0..self.term.columns() {
                if line == p.line.0 && col == p.column.0 {
                    offset = text.len();
                }
                let cell = &row[Column(col)];
                if !cell
                    .flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                {
                    text.push(if cell.flags.contains(Flags::HIDDEN) {
                        ' '
                    } else {
                        cell.c
                    });
                    if let Some(extra) = cell.zerowidth() {
                        text.extend(extra);
                    }
                }
            }
            if !row[last].flags.contains(Flags::WRAPLINE) {
                break;
            }
        }
        (text, Some(offset))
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
        self.selected_text(a.min(b), a.max(b))
    }

    fn selected_text(&self, start: Point, mut end: Point) -> String {
        // The empty cell before a wrapped wide glyph is padding. Ending there
        // makes alacritty_terminal 0.26.0 read the preceding (possibly missing)
        // row. Keep the actual glyph only when the selection reaches its row.
        if end.column == self.term.last_column()
            && self.term.grid()[end]
                .flags
                .contains(Flags::LEADING_WIDE_CHAR_SPACER)
        {
            if start == end {
                return String::new();
            }
            end.column -= 1;
        }
        self.term.bounds_to_string(start, end)
    }

    /// Inspect the last CRLF-terminated row without scrolling or copying the grid.
    pub fn preceding_row(&self) -> Option<String> {
        let row = self.term.grid().cursor.point.line - 1usize;
        if row.0 < -(self.term.history_size() as i32) {
            return None;
        }
        Some(self.selected_text(
            Point::new(row, Column(0)),
            Point::new(row, Column(self.term.columns() - 1)),
        ))
    }

    /// Copies the viewport only. Background sessions can keep feeding without
    /// allocating render snapshots or visiting any scrollback cells.
    pub fn snapshot(&self) -> Snapshot {
        let mut frame = Snapshot::default();
        self.snapshot_into(&mut frame);
        frame
    }

    /// Overwrite the entire visible frame, reusing row and cell allocations.
    /// The caller can style the previous frame without affecting the next one.
    pub fn snapshot_into(&self, frame: &mut Snapshot) {
        self.render_rows(frame, 0..self.term.screen_lines());
    }

    pub fn update_viewport(&mut self, viewport: &mut Viewport) {
        let same = self
            .viewport
            .as_ref()
            .is_some_and(|v| Arc::ptr_eq(v, &viewport.owner));
        viewport.dirty.clear();
        if same && !self.changed {
            return;
        }
        let rows = self.term.screen_lines();
        match self.term.damage() {
            alacritty_terminal::term::TermDamage::Partial(lines) if same => {
                viewport.dirty.extend(lines.map(|line| line.line));
            }
            _ => viewport.dirty.extend(0..rows),
        }
        self.render_rows(&mut viewport.frame, viewport.dirty.iter().copied());
        self.term.reset_damage();
        self.changed = false;
        if !same {
            self.viewport = Some(viewport.owner.clone());
        }
    }

    fn render_rows(&self, frame: &mut Snapshot, dirty: impl Iterator<Item = usize>) {
        let view = self.term.renderable_content();
        let rows = self.term.screen_lines();
        frame.cursor = point_to_viewport(view.display_offset, view.cursor.point)
            .filter(|p| view.cursor.shape != CursorShape::Hidden && p.line < rows)
            .map(|p| (p.column.0, p.line));
        frame.cursor_style = self.term.cursor_style();
        frame.cursor_style.shape = view.cursor.shape;
        frame.cursor_color = view.colors[NamedColor::Cursor]
            .or(self.palette[NamedColor::Cursor])
            .map(packed);
        frame.lines.resize_with(rows, Vec::new);
        let mut colors = *view.colors;
        for i in (0..16).chain(256..=257) {
            colors[i] = colors[i].or(self.palette[i]);
        }
        for row in dirty {
            let line = &mut frame.lines[row];
            line.resize_with(self.term.columns(), || Cell {
                text: String::new(),
                fg: FOREGROUND,
                bg: BACKGROUND,
                flags: Flags::empty(),
                underline_color: None,
            });
            let cells = &self.term.grid()[Line(row as i32 - view.display_offset as i32)];
            for (col, out) in line.iter_mut().enumerate() {
                render_into(&cells[Column(col)], &colors, out);
            }
        }
    }
}

fn render_into(cell: &GridCell, colors: &Colors, out: &mut Cell) {
    out.text.clear();
    if !cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
        if cell
            .flags
            .intersects(Flags::HIDDEN | Flags::LEADING_WIDE_CHAR_SPACER)
            || cell.c == '\t'
        {
            out.text.push(' ');
        } else {
            out.text.push(cell.c);
            if let Some(marks) = cell.zerowidth() {
                out.text.extend(marks);
            }
        }
    }

    out.flags = cell.flags;
    out.underline_color = cell.underline_color().map(|c| resolve(colors, c, false));
    out.fg = resolve(colors, cell.fg, cell.flags.contains(Flags::BOLD));
    if cell.flags.contains(Flags::DIM) {
        let [_, r, g, b] = out.fg.to_be_bytes();
        let dim = |v: u8| (u16::from(v) * 2 / 3) as u8;
        out.fg = u32::from_be_bytes([0, dim(r), dim(g), dim(b)]);
    }
    out.bg = resolve(colors, cell.bg, false);
    if cell.flags.contains(Flags::INVERSE) {
        std::mem::swap(&mut out.fg, &mut out.bg);
    }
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
