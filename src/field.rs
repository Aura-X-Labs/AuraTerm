//! Editable prompts and multiline command fields. Its own focus handle keeps edits out of PTYs and broadcasts.
use gpui::{
    Bounds, ClipboardItem, Context, ElementInputHandler, EntityInputHandler, FocusHandle,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, UTF16Selection,
    Window, canvas, div, fill, point, prelude::*, px, rgb, rgba, size,
};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;
use zeroize::{Zeroize, Zeroizing};

struct Revision {
    text: String,
    cursor: usize,
    anchor: usize,
}

#[derive(Default)]
struct History {
    undo: Vec<Revision>,
    redo: Vec<Revision>,
}

impl History {
    fn record(&mut self, text: &str, cursor: usize, anchor: usize) {
        if self.undo.len() >= 64 {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.undo.push(Revision {
            text: text.into(),
            cursor,
            anchor,
        });
    }
    fn travel(&mut self, redo: bool, text: &mut String, cursor: &mut usize, anchor: &mut usize) {
        let (from, to) = if redo {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        if let Some(prev) = from.pop() {
            to.push(Revision {
                text: std::mem::replace(text, prev.text),
                cursor: std::mem::replace(cursor, prev.cursor),
                anchor: std::mem::replace(anchor, prev.anchor),
            });
        }
    }
}

fn adjacent(text: &str, at: usize, right: bool, word: bool) -> usize {
    if word {
        if right {
            text[at..]
                .unicode_word_indices()
                .next()
                .map_or(text.len(), |(i, w)| at + i + w.len())
        } else {
            text[..at]
                .unicode_word_indices()
                .next_back()
                .map_or(0, |(i, _)| i)
        }
    } else if right {
        text[at..]
            .graphemes(true)
            .next()
            .map_or(at, |g| at + g.len())
    } else {
        text[..at]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(i, _)| i)
    }
}

fn copy_text(text: &str, range: Range<usize>, secret: bool) -> Result<&str, &'static str> {
    if secret {
        return Err("Cannot copy protected text");
    }
    if range.is_empty() {
        return Err("Select text to copy");
    }
    Ok(&text[range])
}

struct PaintedRow {
    bounds: Bounds<Pixels>,
    x: Pixels,
    start: usize,
    end: usize,
    line: Box<gpui::ShapedLine>,
}

pub(crate) fn validate_literal(
    input: &str,
    multi: bool,
    retained: usize,
) -> Result<(), &'static str> {
    if retained + input.len() > if multi { 65536 } else { 4096 } {
        return Err(if multi {
            "Over 64 KiB. Edit locally and upload under another name."
        } else {
            "Input exceeds 4096 bytes"
        });
    }
    if input
        .match_indices('\r')
        .any(|(i, _)| input.as_bytes().get(i + 1) != Some(&b'\n'))
        || input
            .chars()
            .any(|c| c.is_control() && !(multi && matches!(c, '\r' | '\n' | '\t')))
    {
        return Err("Unsupported control character. Input was rejected.");
    }
    Ok(())
}

pub struct Field {
    pub focus: FocusHandle,
    pub text: String,
    pub secret: bool,
    pub enter_submits: bool,
    pub placeholder: Option<String>,
    multiline: Option<gpui::ScrollHandle>,
    pub literal: bool,
    pub input_error: Option<&'static str>,
    cursor: usize,
    anchor: usize,
    history: History,
    marked: Vec<u16>,
    ime: Range<usize>,
    bounds: Bounds<Pixels>,
    scroll_x: Pixels,
    rows: Vec<PaintedRow>,
}

impl Drop for Field {
    fn drop(&mut self) {
        if self.secret {
            self.text.zeroize();
            self.marked.zeroize();
        }
    }
}
impl Field {
    pub fn take_text(&mut self) -> String {
        self.cursor = 0;
        self.anchor = 0;
        self.history = History::default();
        self.input_error = None;
        self.rows.clear();
        self.marked.zeroize();
        self.ime = 0..0;
        self.scroll_x = px(0.);
        std::mem::take(&mut self.text)
    }
    pub fn new(text: String, cx: &mut Context<Self>) -> Self {
        Self {
            secret: false,
            enter_submits: false,
            placeholder: None,
            multiline: None,
            literal: false,
            input_error: None,
            focus: cx.focus_handle(),
            cursor: text.len(),
            anchor: text.len(),
            history: History::default(),
            text,
            marked: Vec::new(),
            ime: 0..0,
            bounds: Bounds::default(),
            scroll_x: px(0.),
            rows: Vec::new(),
        }
    }
    pub fn multiline(text: String, cx: &mut Context<Self>) -> Self {
        let mut field = Self::new(text, cx);
        field.multiline = Some(gpui::ScrollHandle::new());
        field
    }
    pub fn replace(&mut self, text: String, cx: &mut Context<Self>) {
        let mut old = self.take_text();
        if self.secret {
            old.zeroize();
        }
        self.text = text;
        self.cursor = self.text.len();
        self.anchor = self.cursor;
        self.reveal();
        cx.notify();
    }
    pub fn composing(&self) -> bool {
        !self.marked.is_empty()
    }
    fn reveal(&self) {
        if let Some(scroll) = &self.multiline {
            scroll.scroll_to_item(self.text[..self.cursor].matches('\n').count());
        }
    }
    fn range(&self) -> Range<usize> {
        self.anchor.min(self.cursor)..self.anchor.max(self.cursor)
    }

    pub(crate) fn copy(&self, cx: &mut Context<Self>) -> Result<(), &'static str> {
        let text = copy_text(&self.text, self.range(), self.secret)?;
        cx.write_to_clipboard(ClipboardItem::new_string(text.into()));
        Ok(())
    }

    pub(crate) fn paste(&mut self, cx: &mut Context<Self>) -> Result<(), &'static str> {
        let text = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .filter(|text| !text.is_empty())
            .ok_or("No text on the clipboard")?;
        self.insert(&text);
        cx.notify();
        self.input_error.map_or(Ok(()), Err)
    }

    fn insert(&mut self, input: &str) {
        let multi = self.multiline.is_some();
        let limit = if multi { 65536 } else { 4096 };
        let range = self.range();
        if self.literal {
            self.input_error = validate_literal(input, multi, self.text.len() - range.len()).err();
            if self.input_error.is_some() {
                return;
            }
        }
        let clean = Zeroizing::new(
            input
                .chars()
                .filter(|c| !c.is_control() || (multi && matches!(c, '\r' | '\n' | '\t')))
                .take(limit + 1)
                .collect::<String>(),
        );
        let normalized;
        let value = if multi && !self.literal && clean.contains('\r') {
            normalized = clean.replace("\r\n", "\n").replace('\r', "\n");
            normalized.as_str()
        } else {
            clean.as_str()
        };
        if self.text.len() - range.len() + value.len() > limit
            || (value.is_empty() && (!input.is_empty() || range.is_empty()))
        {
            return;
        }
        if self.secret {
            let mut new = String::with_capacity(self.text.len() - range.len() + value.len());
            new.push_str(&self.text[..range.start]);
            new.push_str(value);
            new.push_str(&self.text[range.end..]);
            self.text.zeroize();
            self.text = new;
        } else {
            self.history.record(&self.text, self.cursor, self.anchor);
            self.text.replace_range(range.clone(), value);
        }
        self.cursor = range.start + value.len();
        self.anchor = self.cursor;
        self.reveal();
    }

    fn key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.composing() {
            cx.stop_propagation();
            return;
        }
        let k = &e.keystroke;
        let m = k.modifiers;
        let shortcut = m.platform || m.control;
        let word = m.alt || m.control;
        let range = self.range();
        let movement = match k.key.as_str() {
            "left" | "right" => {
                let right = k.key == "right";
                Some(if !m.shift && !range.is_empty() && !word {
                    if right { range.end } else { range.start }
                } else {
                    adjacent(&self.text, self.cursor, right, word)
                })
            }
            "home" => Some(self.text[..self.cursor].rfind('\n').map_or(0, |i| i + 1)),
            "end" => Some(
                self.text[self.cursor..]
                    .find('\n')
                    .map_or(self.text.len(), |i| {
                        self.text[..self.cursor + i].trim_end_matches('\r').len()
                    }),
            ),
            "up" | "down" if self.multiline.is_some() => {
                let before = &self.text[..self.cursor];
                let start = before.rfind('\n').map_or(0, |i| i + 1);
                let column = self.text[start..self.cursor].graphemes(true).count();
                let dest = if k.key == "up" {
                    if start == 0 {
                        return;
                    }
                    self.text[..start - 1].rfind('\n').map_or(0, |i| i + 1)
                } else {
                    let Some(i) = self.text[self.cursor..].find('\n') else {
                        return;
                    };
                    self.cursor + i + 1
                };
                Some(
                    dest + self.text[dest..]
                        .split('\n')
                        .next()
                        .unwrap_or_default()
                        .trim_end_matches('\r')
                        .graphemes(true)
                        .take(column)
                        .map(str::len)
                        .sum::<usize>(),
                )
            }
            _ => None,
        };
        if let Some(pos) = movement {
            self.cursor = pos;
            if !m.shift {
                self.anchor = pos;
            }
        } else {
            match k.key.as_str() {
                "a" if shortcut => {
                    self.anchor = 0;
                    self.cursor = self.text.len();
                }
                "c" | "x" if shortcut => {
                    if self.copy(cx).is_ok() && k.key == "x" {
                        self.insert("");
                    }
                }
                "v" if shortcut => {
                    let _ = self.paste(cx);
                }
                "z" | "y" if shortcut => {
                    if !self.secret {
                        self.history.travel(
                            k.key == "y" || m.shift,
                            &mut self.text,
                            &mut self.cursor,
                            &mut self.anchor,
                        );
                    }
                }
                "backspace" | "delete" => {
                    if range.is_empty() {
                        self.anchor = adjacent(&self.text, self.cursor, k.key == "delete", word);
                    }
                    self.insert("");
                }
                "u" if m.control => {
                    self.anchor = 0;
                    self.cursor = self.text.len();
                    self.insert("");
                }
                "enter"
                    if self.multiline.is_some()
                        && (!self.enter_submits || m.shift)
                        && !shortcut =>
                {
                    self.insert(if self.literal && self.text.contains("\r\n") {
                        "\r\n"
                    } else {
                        "\n"
                    })
                }
                _ => return,
            }
        }
        self.reveal();
        cx.stop_propagation();
        cx.notify();
    }

    fn hit(&self, p: Point<Pixels>) -> usize {
        let Some(row) = self
            .rows
            .iter()
            .find(|r| p.y < r.bounds.bottom())
            .or_else(|| self.rows.last())
        else {
            return self.cursor;
        };
        let Some(text) = self.text.get(row.start..row.end) else {
            return self.cursor;
        };
        let ix = row.line.closest_index_for_x(p.x - row.x);
        let local = if self.secret {
            text.grapheme_indices(true)
                .nth(ix / '•'.len_utf8())
                .map_or(text.len(), |(i, _)| i)
        } else if ix >= text.len() {
            text.len()
        } else {
            text.grapheme_indices(true)
                .take_while(|(i, _)| *i <= ix)
                .last()
                .map_or(0, |(i, _)| i)
        };
        row.start + local
    }

    fn paint_row(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !bounds.intersects(&window.content_mask().bounds) {
            return;
        }
        let Some(text) = self.text.get(range.clone()) else {
            return;
        };
        let current = range.contains(&self.cursor) || self.cursor == range.end;
        let at = self.cursor.clamp(range.start, range.end) - range.start;
        let visible = |s: &str| {
            if self.secret {
                "•".repeat(s.graphemes(true).count())
            } else {
                s.to_owned()
            }
        };
        let offset = |i: usize| {
            if self.secret {
                text[..i].graphemes(true).count() * '•'.len_utf8()
            } else {
                i
            }
        };
        let mut display = visible(text);
        let placeholder = self.text.is_empty() && !self.composing();
        let mut caret = offset(at);
        if current && self.composing() {
            let marked = Zeroizing::new(String::from_utf16_lossy(&self.marked));
            display.insert_str(caret, &visible(&marked));
            caret += visible(&String::from_utf16_lossy(
                &self.marked[..self.ime.end.min(self.marked.len())],
            ))
            .len();
        } else if placeholder {
            display = self.placeholder.clone().unwrap_or_default();
        }
        let mut style = window.text_style();
        if placeholder {
            style.color.a *= 0.55;
        }
        let run = style.to_run(display.len());
        let line = window.text_system().shape_line(
            display.into(),
            style.font_size.to_pixels(window.rem_size()),
            &[run],
            None,
        );
        let x = line.x_for_index(caret);
        let width = (bounds.size.width - px(2.)).max(px(1.));
        if current {
            self.scroll_x = self
                .scroll_x
                .min(x)
                .max(x - width)
                .min((line.width - width).max(px(0.)));
        }
        let origin = point(bounds.left() - self.scroll_x, bounds.top());
        let focused = self.focus.is_focused(window);
        let selection = self.range();
        if focused
            && !selection.is_empty()
            && selection.start <= range.end
            && selection.end > range.start
        {
            let left = line.x_for_index(offset(selection.start.saturating_sub(range.start)));
            let right = if selection.end > range.end {
                line.width + px(3.)
            } else {
                line.x_for_index(offset(selection.end - range.start))
            };
            window.paint_quad(fill(
                Bounds::new(
                    point(origin.x + left, origin.y),
                    size(right - left, bounds.size.height),
                ),
                rgba(0x479bea66),
            ));
        }
        let _ = line.paint(origin, bounds.size.height, window, cx);
        if current {
            self.bounds = Bounds::new(
                point(origin.x + x, origin.y + px(1.)),
                size(px(1.5), bounds.size.height - px(2.)),
            );
            if focused && (selection.is_empty() || self.composing()) {
                window.paint_quad(fill(self.bounds, window.text_style().color));
            }
        }
        self.rows.push(PaintedRow {
            bounds,
            x: origin.x,
            start: range.start,
            end: range.end,
            line: Box::new(line),
        });
    }
}

impl Render for Field {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let height = if self.multiline.is_some() {
            px(19.)
        } else {
            window.line_height()
        };
        let mut root = div()
            .relative()
            .w_full()
            .overflow_hidden()
            .cursor_text()
            .when(self.placeholder.is_none(), |s| s.text_color(rgb(0xd7fff5)))
            .track_focus(&self.focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|f, e: &MouseDownEvent, w, cx| {
                    f.focus.focus(w);
                    if !f.composing() {
                        f.cursor = f.hit(e.position);
                        if !e.modifiers.shift {
                            f.anchor = f.cursor;
                        }
                        if e.click_count >= 2 {
                            f.anchor = 0;
                            f.cursor = f.text.len();
                        }
                    }
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|f, e: &MouseMoveEvent, w, cx| {
                if e.dragging() && f.focus.is_focused(w) && !f.composing() {
                    f.cursor = f.hit(e.position);
                    f.reveal();
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(Self::key));
        #[cfg(target_os = "macos")]
        {
            use crate::workspace_ui::mac::Clipboard;
            root = root.on_action(cx.listener(|field, action: &Clipboard, w, cx| {
                if field.focus.is_focused(w) && !field.composing() {
                    let _ = match action {
                        Clipboard::Copy => field.copy(cx),
                        Clipboard::Paste => field.paste(cx),
                    };
                }
            }));
        }
        let mut start = 0;
        let lines = self.text.split('\n').map(|text| {
            let range = start..start + text.strip_suffix('\r').unwrap_or(text).len();
            start += text.len() + 1;
            let view = entity.clone();
            canvas(
                |_, _, _| (),
                move |bounds, _, w, cx| {
                    view.update(cx, |f, cx| f.paint_row(range, bounds, w, cx));
                },
            )
            .w_full()
            .h(height)
        });
        root = if let Some(scroll) = &self.multiline {
            root.h_full().child(
                div()
                    .id("lines")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(scroll)
                    .children(lines),
            )
        } else {
            root.h(height).children(lines)
        };
        let prepare = entity.clone();
        root.child(
            canvas(
                move |_, _, cx| {
                    prepare.update(cx, |f, _| f.rows.clear());
                },
                move |bounds, _, w, cx| {
                    w.handle_input(
                        &entity.read(cx).focus,
                        ElementInputHandler::new(bounds, entity.clone()),
                        cx,
                    );
                },
            )
            .absolute()
            .size_full(),
        )
    }
}
impl EntityInputHandler for Field {
    fn text_for_range(
        &mut self,
        r: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let s = String::from_utf16(self.marked.get(r.clone())?).ok()?;
        *actual = Some(r);
        Some(s)
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.ime.clone(),
            reversed: false,
        })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (!self.marked.is_empty()).then_some(0..self.marked.len())
    }
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked.zeroize();
        self.ime = 0..0;
        cx.notify()
    }
    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.unmark_text(window, cx);
        self.insert(text)
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let r = range
            .filter(|r| self.marked.get(r.clone()).is_some())
            .unwrap_or(0..self.marked.len());
        let start = r.start;
        self.marked.splice(r, text.encode_utf16());
        let len = self.marked.len();
        self.ime = selection
            .map(|r| start.saturating_add(r.start).min(len)..start.saturating_add(r.end).min(len))
            .unwrap_or(len..len);
        cx.notify()
    }
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(self.bounds)
    }
    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.marked.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clipboard_requires_a_nonempty_unprotected_selection() {
        assert_eq!(copy_text("A中文Z", 1..7, false), Ok("中文"));
        assert_eq!(copy_text("A中文Z", 1..1, false), Err("Select text to copy"));
        assert_eq!(
            copy_text("sensitive", 0..9, true),
            Err("Cannot copy protected text")
        );
    }

    #[test]
    fn literal_remote_inputs_reject_lossy_edits() {
        assert!(validate_literal("中文\r\n\t| \n", true, 0).is_ok());
        assert!(validate_literal("x\ny", false, 0).is_err());
        assert!(validate_literal("x\0y", true, 0).is_err());
        assert!(validate_literal("x\ry", true, 0).is_err());
        assert!(validate_literal("中", true, 65534).is_err());
        assert!(validate_literal("中", true, 65533).is_ok());
        assert!(validate_literal("x", false, 4096).is_err());
        assert_eq!(adjacent("X\r\nY", 1, true, false), 3);
    }
    #[test]
    fn word_and_grapheme_movement_preserve_utf8() {
        let s = "one 中文 e\u{301}👩‍💻";
        assert_eq!(adjacent(s, 0, true, true), 3);
        assert_eq!(adjacent(s, 4, false, true), 0);
        let emoji = adjacent(s, s.len(), false, false);
        assert_eq!(&s[emoji..], "👩‍💻");
        let combining = adjacent(s, emoji, false, false);
        assert_eq!(&s[combining..emoji], "e\u{301}");
        assert_eq!(adjacent(s, combining, true, false), emoji);
    }
    #[test]
    fn undo_and_redo_restore_selection_and_discard_branches() {
        let mut h = History::default();
        h.record("中文", 6, 3);
        let (mut s, mut c, mut a) = (String::from("中"), 3, 3);
        h.travel(false, &mut s, &mut c, &mut a);
        assert_eq!((&s[a..c], c), ("文", 6));
        h.travel(true, &mut s, &mut c, &mut a);
        assert_eq!(s, "中");
        h.travel(false, &mut s, &mut c, &mut a);
        h.record(&s, c, a);
        assert!(h.redo.is_empty());
    }
}
