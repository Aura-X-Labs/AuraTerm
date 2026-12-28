//! Single-line prompt. Its own focus handle keeps edits out of PTYs and broadcasts.
use gpui::{
    Bounds, Context, ElementInputHandler, EntityInputHandler, FocusHandle, KeyDownEvent, Pixels,
    Point, UTF16Selection, Window, canvas, div, prelude::*, rgb,
};
use std::ops::Range;
use zeroize::{Zeroize, Zeroizing};

pub struct Field {
    pub focus: FocusHandle,
    pub text: String,
    pub secret: bool,
    cursor: usize,
    marked: Vec<u16>,
    bounds: Bounds<Pixels>,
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
        self.marked.zeroize();
        std::mem::take(&mut self.text)
    }
    pub fn new(text: String, cx: &mut Context<Self>) -> Self {
        Self {
            secret: false,
            focus: cx.focus_handle(),
            cursor: text.len(),
            text,
            marked: Vec::new(),
            bounds: Bounds::default(),
        }
    }
    fn insert(&mut self, input: &str) {
        let clean = Zeroizing::new(
            input
                .chars()
                .filter(|c| !c.is_control())
                .take(4096)
                .collect::<String>(),
        );
        if self.text.len() + clean.len() <= 4096 {
            self.text.insert_str(self.cursor, &clean);
            self.cursor += clean.len();
        }
    }
    fn key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.marked.is_empty() {
            cx.stop_propagation();
            return;
        }
        let k = &e.keystroke;
        let prev = self.text[..self.cursor]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i);
        let next = self.text[self.cursor..]
            .chars()
            .next()
            .map_or(self.cursor, |c| self.cursor + c.len_utf8());
        match k.key.as_str() {
            "left" => self.cursor = prev,
            "right" => self.cursor = next,
            "home" => self.cursor = 0,
            "end" => self.cursor = self.text.len(),
            "backspace" => {
                self.text.replace_range(prev..self.cursor, "");
                self.cursor = prev;
            }
            "delete" => self.text.replace_range(self.cursor..next, ""),
            "u" if k.modifiers.control => {
                self.text.zeroize();
                self.cursor = 0
            }
            "v" if k.modifiers.control || k.modifiers.platform => {
                if let Some(s) = cx.read_from_clipboard().and_then(|v| v.text()) {
                    self.insert(&s)
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
}
impl Render for Field {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let before = &self.text[..self.cursor];
        let visible = (f32::from(self.bounds.size.width) / 9.).max(12.) as usize;
        let start = before
            .char_indices()
            .rev()
            .nth(visible.saturating_sub(3))
            .map_or(0, |(i, _)| i);
        div()
            .relative()
            .w_full()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_color(rgb(0xd7fff5))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .child(if self.secret {
                "*".repeat(self.text.chars().count().min(visible))
            } else {
                format!(
                    "{}{}▏{}",
                    &before[start..],
                    String::from_utf16_lossy(&self.marked),
                    &self.text[self.cursor..]
                )
            })
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        entity.update(cx, |f, cx| {
                            f.bounds = bounds;
                            window.handle_input(
                                &f.focus,
                                ElementInputHandler::new(bounds, cx.entity()),
                                cx,
                            );
                        })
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
        let n = self.marked.len();
        Some(UTF16Selection {
            range: n..n,
            reversed: false,
        })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (!self.marked.is_empty()).then_some(0..self.marked.len())
    }
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked.zeroize();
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
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let r = range
            .filter(|r| self.marked.get(r.clone()).is_some())
            .unwrap_or(0..self.marked.len());
        self.marked.splice(r, text.encode_utf16());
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
