//! Editable prompts and multiline command fields. Its own focus handle keeps edits out of PTYs and broadcasts.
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
    pub enter_submits: bool,
    pub placeholder: Option<String>,
    multiline: Option<gpui::ScrollHandle>,
    select_all: bool,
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
            enter_submits: false,
            placeholder: None,
            multiline: None,
            select_all: false,
            focus: cx.focus_handle(),
            cursor: text.len(),
            text,
            marked: Vec::new(),
            bounds: Bounds::default(),
        }
    }
    pub fn multiline(text: String, cx: &mut Context<Self>) -> Self {
        let mut field = Self::new(text, cx);
        field.multiline = Some(gpui::ScrollHandle::new());
        field
    }
    pub fn replace(&mut self, text: String, cx: &mut Context<Self>) {
        self.text = text;
        self.cursor = self.text.len();
        self.select_all = false;
        self.marked.zeroize();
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
    fn insert(&mut self, input: &str) {
        if self.select_all {
            self.text.zeroize();
            self.cursor = 0;
            self.select_all = false;
        }
        let multi = self.multiline.is_some();
        let normalized;
        let input = if multi && input.contains('\r') {
            normalized = input.replace("\r\n", "\n").replace('\r', "\n");
            &normalized
        } else {
            input
        };
        let limit = if multi { 65536 } else { 4096 };
        let clean = Zeroizing::new(
            input
                .chars()
                .filter(|c| !c.is_control() || (multi && matches!(c, '\n' | '\t')))
                .take(limit)
                .collect::<String>(),
        );
        if self.text.len() + clean.len() <= limit {
            self.text.insert_str(self.cursor, &clean);
            self.cursor += clean.len();
            self.reveal();
        }
    }
    fn key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.marked.is_empty() {
            cx.stop_propagation();
            return;
        }
        let k = &e.keystroke;
        let selected = std::mem::take(&mut self.select_all);
        let prev = self.text[..self.cursor]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i);
        let next = self.text[self.cursor..]
            .chars()
            .next()
            .map_or(self.cursor, |c| self.cursor + c.len_utf8());
        match k.key.as_str() {
            "a" if k.modifiers.platform || k.modifiers.control => {
                self.select_all = !self.text.is_empty();
            }
            "backspace" | "delete" if selected => {
                self.text.zeroize();
                self.cursor = 0;
            }
            "left" => self.cursor = prev,
            "right" => self.cursor = next,
            "enter"
                if self.multiline.is_some()
                    && (!self.enter_submits || k.modifiers.shift)
                    && !(k.modifiers.control || k.modifiers.platform) =>
            {
                self.select_all = selected;
                self.insert("\n");
            }
            "up" | "down" if self.multiline.is_some() => {
                let before = &self.text[..self.cursor];
                let start = before.rfind('\n').map_or(0, |i| i + 1);
                let column = self.text[start..self.cursor].chars().count();
                let dest = if k.key == "up" {
                    if start == 0 {
                        return;
                    }
                    self.text[..start - 1].rfind('\n').map_or(0, |i| i + 1)
                } else {
                    let Some(next) = self.text[self.cursor..].find('\n') else {
                        return;
                    };
                    self.cursor + next + 1
                };
                self.cursor = dest
                    + self.text[dest..]
                        .chars()
                        .take_while(|c| *c != '\n')
                        .take(column)
                        .map(char::len_utf8)
                        .sum::<usize>();
            }
            "home" if self.multiline.is_some() => {
                self.cursor = self.text[..self.cursor].rfind('\n').map_or(0, |i| i + 1)
            }
            "end" if self.multiline.is_some() => {
                self.cursor += self.text[self.cursor..]
                    .find('\n')
                    .unwrap_or(self.text.len() - self.cursor)
            }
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
                    self.select_all = selected;
                    self.insert(&s)
                }
            }
            _ => {
                self.select_all = selected;
                return;
            }
        }
        self.reveal();
        cx.stop_propagation();
        cx.notify();
    }
}
impl Render for Field {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let focused = self.focus.is_focused(window);
        let caret = if focused && !self.select_all {
            "▏"
        } else {
            ""
        };
        let before = &self.text[..self.cursor];
        let visible = (f32::from(self.bounds.size.width) / 9.).max(12.) as usize;
        let start = before
            .char_indices()
            .rev()
            .nth(visible.saturating_sub(3))
            .map_or(0, |(i, _)| i);
        let mut root = div()
            .relative()
            .w_full()
            .overflow_hidden()
            .when(self.multiline.is_none(), |r| r.whitespace_nowrap())
            .when(self.placeholder.is_none(), |s| s.text_color(rgb(0xd7fff5)))
            .when(focused && self.select_all, |s| s.bg(gpui::rgba(0x479bea66)))
            .track_focus(&self.focus)
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|f, _, w, cx| {
                    f.focus.focus(w);
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(Self::key));
        if let Some(scroll) = &self.multiline {
            let mut lines = div()
                .id("lines")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(scroll);
            if self.text.is_empty() && self.marked.is_empty() {
                lines = lines.child(div().opacity(0.55).child(format!(
                    "{caret}{}",
                    self.placeholder.as_deref().unwrap_or_default()
                )));
            } else {
                let content = format!(
                    "{before}{}{caret}{}",
                    String::from_utf16_lossy(&self.marked),
                    &self.text[self.cursor..]
                );
                for line in content.split('\n') {
                    lines = lines.child(div().min_h(gpui::px(19.)).child(line.to_owned()));
                }
            }
            root = root.h_full().line_height(gpui::px(19.)).child(lines);
        } else {
            root = root.child(
                if self.text.is_empty() && self.marked.is_empty() && self.placeholder.is_some() {
                    div()
                        .opacity(0.55)
                        .child(format!("{caret}{}", self.placeholder.as_deref().unwrap()))
                } else if self.secret {
                    let n = before.chars().count().min(visible);
                    div().child(format!(
                        "{}{}{}",
                        "•".repeat(n),
                        caret,
                        "•".repeat(self.text[self.cursor..].chars().count().min(visible - n))
                    ))
                } else {
                    div().child(format!(
                        "{}{}{caret}{}",
                        &before[start..],
                        String::from_utf16_lossy(&self.marked),
                        &self.text[self.cursor..]
                    ))
                },
            );
        }
        root.child(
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
