#[cfg(feature = "ssh")]
mod smoke;
use super::*;
use gpui::{FontWeight, ScrollHandle};

enum Mode {
    Edit {
        buttons: Vec<Button>,
        selected: usize,
        raw: bool,
    },
    Fill(Button),
    Draft(Box<Plan>),
    Review(Box<Plan>),
}

pub(in crate::workspace_ui) struct Dialog {
    focus: gpui::FocusHandle,
    mode: Mode,
    fields: Vec<(String, Entity<Field>)>,
    error: String,
    scroll: ScrollHandle,
    sidebar: ScrollHandle,
}

#[derive(Clone, Copy)]
enum Change {
    Select(usize),
    Add,
    Delete,
    Move(isize),
    Raw(bool),
    Cancel,
    Preview,
    EditFinal,
    Save,
    #[cfg(feature = "workflows")]
    Import,
}

fn input(value: &str, multi: bool, cx: &mut App) -> Entity<Field> {
    cx.new(|cx| {
        let mut f = if multi {
            Field::multiline(value.to_owned(), cx)
        } else {
            Field::new(value.to_owned(), cx)
        };
        f.placeholder = Some(String::new());
        f
    })
}

fn literal(text: String, enter_submits: bool, cx: &mut App) -> Entity<Field> {
    cx.new(|cx| {
        let mut field = Field::multiline(text, cx);
        field.literal = true;
        field.enter_submits = enter_submits;
        field.placeholder = Some(String::new());
        field
    })
}

fn scopes(text: &str) -> Vec<String> {
    text.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

impl Dialog {
    pub(super) fn review(plan: Plan, w: &mut Window, cx: &mut App) -> Self {
        let focus = cx.focus_handle();
        focus.focus(w);
        Self {
            focus,
            mode: Mode::Review(Box::new(plan)),
            fields: vec![],
            error: String::new(),
            scroll: ScrollHandle::new(),
            sidebar: ScrollHandle::new(),
        }
    }

    fn select(&mut self, index: usize, w: &mut Window, cx: &mut App) {
        let Mode::Edit {
            buttons,
            selected,
            raw,
        } = &mut self.mode
        else {
            return;
        };
        *selected = index;
        let b = &buttons[index];
        *raw = b.raw();
        self.fields = [
            ("Button name", b.label.clone()),
            ("Command", b.command.clone()),
            ("Toolbar", b.toolbar().to_owned()),
            ("Group", b.group().to_owned()),
            ("Hosts", b.hosts.join(", ")),
            ("Bookmark groups", b.session_groups.join(", ")),
        ]
        .into_iter()
        .map(|(name, value)| (name.into(), input(&value, name == "Command", cx)))
        .collect();
        self.fields[0].1.read(cx).focus.focus(w);
        self.sidebar.scroll_to_item(index);
        self.scroll.scroll_to_item(0);
    }

    fn store(&mut self, cx: &App) {
        let Mode::Edit {
            buttons,
            selected,
            raw,
        } = &mut self.mode
        else {
            return;
        };
        let Some(b) = buttons.get_mut(*selected) else {
            return;
        };
        let text = |i: usize| self.fields[i].1.read(cx).text.clone();
        b.label = text(0);
        b.command = text(1);
        b.toolbar = Some(text(2));
        b.group = Some(text(3));
        b.hosts = scopes(&text(4));
        b.session_groups = scopes(&text(5));
        b.send_mode = Some(if *raw { "raw" } else { "line" }.into());
    }

    pub(in crate::workspace_ui) fn render(
        &self,
        w: &Window,
        lang: Language,
        light: bool,
        cx: &Context<Desktop>,
    ) -> gpui::Div {
        let (bg, surface, fg, muted, line, tint, accent) = if light {
            (
                0xf6f9fc, 0xffffff, 0x223242, 0x526474, 0xd9e1e9, 0xd9f2eb, 0x006957,
            )
        } else {
            (
                0x1b232d, 0x10171e, 0xe2eaf2, 0x9bacbb, 0x354350, 0x20463e, 0x77dfc6,
            )
        };
        let edit = matches!(self.mode, Mode::Edit { .. });
        let width =
            (w.viewport_size().width - px(28.)).min(px(if !matches!(self.mode, Mode::Fill(_)) {
                670.
            } else {
                430.
            }));
        let available = (w.viewport_size().height - titlebar::inset(w) - px(156.))
            .max(px(72.))
            .min(px(375.));
        let row = || div().flex().items_center().gap_2();
        let action = |label: &'static str, change: Change, on: bool| {
            row()
                .h(px(27.))
                .px_2()
                .flex_none()
                .rounded_md()
                .cursor_pointer()
                .bg(rgb(if on { tint } else { surface }))
                .text_color(rgb(if on { accent } else { fg }))
                .hover(move |r| r.bg(rgb(line)))
                .child(lang.tr(label))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |d, _, w, cx| d.change_editor(change, w, cx)),
                )
        };
        let mut body = div().flex().gap_3().min_h_0();
        if let Mode::Edit {
            buttons, selected, ..
        } = &self.mode
        {
            let mut list = div()
                .id("quick-library")
                .overflow_y_scroll()
                .track_scroll(&self.sidebar)
                .flex_1()
                .min_h_0();
            for (i, b) in buttons.iter().enumerate() {
                let label = b.title();
                list = list.child(
                    div()
                        .p_2()
                        .rounded_md()
                        .cursor_pointer()
                        .when(i == *selected, |r| r.bg(rgb(tint)).text_color(rgb(accent)))
                        .hover(move |r| r.bg(rgb(line)))
                        .child(div().truncate().child(if label.is_empty() {
                            lang.tr("New command").to_owned()
                        } else {
                            label
                        }))
                        .child(
                            div()
                                .truncate()
                                .text_xs()
                                .text_color(rgb(muted))
                                .child(format!("{} · {}", b.toolbar(), b.group())),
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |d, _, w, cx| {
                                d.change_editor(Change::Select(i), w, cx)
                            }),
                        ),
                );
            }
            body = body.h(available).child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .w((width * 0.3).min(px(184.)))
                    .child(list)
                    .child(
                        row()
                            .gap_1()
                            .flex_wrap()
                            .child(action("+", Change::Add, true))
                            .child(action("↑", Change::Move(-1), false))
                            .child(action("↓", Change::Move(1), false)),
                    ),
            );
        }
        let mut form = div()
            .id("quick-form")
            .flex_1()
            .min_w_0()
            .max_h(available)
            .overflow_y_scroll()
            .track_scroll(&self.scroll);
        if let Mode::Review(plan) = &self.mode {
            form = form.child(plan.render(lang, surface, accent, muted));
        }
        for (index, (name, field)) in self.fields.iter().enumerate() {
            let label = if !matches!(self.mode, Mode::Fill(_)) {
                lang.tr(name).to_owned()
            } else {
                format!("{{{{{name}}}}}")
            };
            let focused = field.read(cx).focus.is_focused(w);
            form = form.child(
                div()
                    .mb_2()
                    .child(div().text_xs().text_color(rgb(muted)).mb_1().child(label))
                    .child(
                        div()
                            .h(px(if matches!(self.mode, Mode::Draft(_)) {
                                136.
                            } else if edit && index == 1 {
                                72.
                            } else if !edit && field.read(cx).text.contains('\n') {
                                54.
                            } else {
                                30.
                            }))
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .overflow_hidden()
                            .border_1()
                            .border_color(rgb(if focused { accent } else { line }))
                            .bg(rgb(surface))
                            .cursor_text()
                            .child(field.clone())
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |d, _, w, cx| {
                                    if let Some(dialog) = &d.ui.input.dialog {
                                        dialog.fields[index].1.read(cx).focus.focus(w);
                                        cx.notify();
                                    }
                                }),
                            ),
                    ),
            );
            if index == 1
                && let Mode::Edit { raw, .. } = &self.mode
            {
                form = form.child(
                    row()
                        .mb_2()
                        .text_xs()
                        .flex_wrap()
                        .child(action("Line + Enter", Change::Raw(false), !raw))
                        .child(action("Raw", Change::Raw(true), *raw))
                        .child(
                            div()
                                .text_color(rgb(muted))
                                .child(lang.tr("Variables: {{name}} · ^C · \\r")),
                        ),
                );
            }
        }
        if edit && !self.fields.is_empty() {
            form = form.child(
                div()
                    .text_xs()
                    .text_color(rgb(muted))
                    .child(lang.tr("Separate patterns with commas · * matches any text")),
            );
        }
        let mut footer = row().text_xs().flex_wrap();
        if matches!(self.mode, Mode::Fill(_)) {
            footer = footer.child(action("Preview", Change::Preview, false));
        }
        if let Mode::Review(plan) = &self.mode
            && plan.button.is_some()
        {
            footer = footer.child(action("Edit", Change::EditFinal, false));
        }
        if edit {
            #[cfg(feature = "workflows")]
            {
                footer = footer.child(action("Import 0.4.2", Change::Import, false));
            }
            if !self.fields.is_empty() {
                footer = footer.child(action("Remove", Change::Delete, false));
            }
        }
        footer = footer
            .child(div().flex_1())
            .child(action("Cancel", Change::Cancel, false))
            .child(action(
                match self.mode {
                    Mode::Edit { .. } => "Save",
                    Mode::Draft(_) => "Preview",
                    _ => "Send",
                },
                Change::Save,
                true,
            ));
        let title = match &self.mode {
            Mode::Edit { .. } => lang.tr("Quick commands").to_owned(),
            Mode::Fill(button) => button.title(),
            Mode::Draft(_) => lang.tr("Edit before sending").to_owned(),
            Mode::Review(plan) => format!(
                "{} · {} {}",
                lang.tr("Review before sending"),
                plan.targets.iter().filter(|t| t.included).count(),
                lang.tr("recipients")
            ),
        };
        div()
            .absolute()
            .inset_0()
            .track_focus(&self.focus)
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id("command-backdrop")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .bg(gpui::rgba(0x00000070))
                    .on_click(cx.listener(|d, _, w, cx| d.change_editor(Change::Cancel, w, cx))),
            )
            .child(
                div()
                    .id("commands-editor")
                    .occlude()
                    .w(width)
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .bg(rgb(bg))
                    .border_1()
                    .border_color(rgb(line))
                    .text_color(rgb(fg))
                    .shadow_lg()
                    .rounded(px(12.))
                    .text_size(px(13.))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(title),
                    )
                    .child(body.child(form))
                    .when(!self.error.is_empty(), |r| {
                        r.child(
                            div()
                                .text_xs()
                                .text_color(rgb(if light { 0xa13b24 } else { 0xffad87 }))
                                .child(lang.tr(&self.error).to_owned()),
                        )
                    })
                    .child(footer),
            )
    }
}

impl Desktop {
    pub(in crate::workspace_ui) fn open_editor(
        &mut self,
        index: Option<usize>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.init_bar(cx);
        let mut dialog = Dialog {
            focus: cx.focus_handle(),
            mode: Mode::Edit {
                buttons: self.ui.input.buttons.clone(),
                selected: 0,
                raw: false,
            },
            fields: vec![],
            error: String::new(),
            scroll: ScrollHandle::new(),
            sidebar: ScrollHandle::new(),
        };
        if !self.ui.input.buttons.is_empty() {
            dialog.select(index.unwrap_or(0), w, cx);
        }
        self.ui.input.dialog = Some(dialog);
        if self.ui.input.buttons.is_empty() {
            self.change_editor(Change::Add, w, cx);
        }
        cx.notify();
    }

    pub(super) fn new_button(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.open_editor(None, w, cx);
        if !self.ui.input.buttons.is_empty() {
            self.change_editor(Change::Add, w, cx);
        }
    }

    pub(in crate::workspace_ui) fn run_button(
        &mut self,
        i: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let button = self.ui.input.buttons[i].clone();
        let vars = button.variables();
        if vars.is_empty() {
            match button.expand(&Default::default()) {
                Ok(text) => self.send_input(text, Some(button), false, w, cx),
                Err(error) => {
                    self.ui.message = error.into();
                    cx.notify();
                }
            }
            return;
        }
        let fields = vars
            .into_iter()
            .map(|k| (k, literal(String::new(), true, cx)))
            .collect::<Vec<_>>();
        fields[0].1.read(cx).focus.focus(w);
        self.ui.input.dialog = Some(Dialog {
            focus: cx.focus_handle(),
            mode: Mode::Fill(button),
            fields,
            error: String::new(),
            scroll: ScrollHandle::new(),
            sidebar: ScrollHandle::new(),
        });
        cx.notify();
    }

    pub(in crate::workspace_ui) fn editor_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(dialog) = &self.ui.input.dialog else {
            return false;
        };
        let key = &e.keystroke;
        match key.key.as_str() {
            "escape" => self.change_editor(Change::Cancel, w, cx),
            "enter"
                if !e.is_held
                    && (key.modifiers.control
                        || key.modifiers.platform
                        || (matches!(dialog.mode, Mode::Fill(_))
                            && dialog
                                .fields
                                .last()
                                .is_some_and(|(_, f)| f.read(cx).focus.is_focused(w)))) =>
            {
                self.change_editor(Change::Save, w, cx)
            }
            "tab" | "enter" if !dialog.fields.is_empty() => {
                let n = dialog.fields.len();
                let i = dialog
                    .fields
                    .iter()
                    .position(|(_, f)| f.read(cx).focus.is_focused(w))
                    .unwrap_or(0);
                let next = (i + if key.modifiers.shift { n - 1 } else { 1 }) % n;
                dialog.fields[next].1.read(cx).focus.focus(w);
                dialog.scroll.scroll_to_item(
                    if matches!(dialog.mode, Mode::Edit { .. }) && next > 1 {
                        next + 1
                    } else {
                        next
                    },
                );
                cx.notify();
            }
            _ => return key.modifiers.control || dialog.fields.is_empty(),
        }
        true
    }

    fn change_editor(&mut self, change: Change, w: &mut Window, cx: &mut Context<Self>) {
        let Some(mut dlg) = self.ui.input.dialog.take() else {
            return;
        };
        cx.notify();
        dlg.error.clear();
        dlg.store(cx);
        let bar = &mut self.ui.input;
        let close = |d: &Self, w: &mut Window, cx: &App| {
            if d.ui.profile.settings["showInputBar"] != false
                && InputBar::height(&d.ui.profile.settings) > 0.
            {
                d.ui.input.focus(w, cx);
            } else {
                d.tabs.focused().read(cx).focus.focus(w);
            }
        };
        match change {
            Change::Cancel => {
                close(self, w, cx);
                return;
            }
            Change::EditFinal => {
                if let Mode::Review(plan) = dlg.mode {
                    let field = literal(plan.text.clone(), false, cx);
                    field.read(cx).focus.focus(w);
                    dlg.fields = vec![(
                        "Expanded command · escape sequences are literal".into(),
                        field,
                    )];
                    dlg.mode = Mode::Draft(plan);
                    dlg.scroll.scroll_to_item(0);
                }
            }
            Change::Save | Change::Preview => match &mut dlg.mode {
                Mode::Draft(plan) => {
                    let field = dlg.fields[0].1.read(cx);
                    if let Some(error) = field.input_error {
                        dlg.error = error.into();
                    } else if let Some(data) =
                        payload(&field.text, plan.button.as_ref().is_some_and(Button::raw))
                    {
                        plan.text.clone_from(&field.text);
                        plan.data = data;
                        let Mode::Draft(plan) = dlg.mode else {
                            unreachable!()
                        };
                        self.ui.input.dialog = Some(Dialog::review(*plan, w, cx));
                        return;
                    } else {
                        dlg.error = "Enter a command".into();
                    }
                }
                Mode::Review(plan) => {
                    close(self, w, cx);
                    self.deliver_command(plan, w, cx);
                    return;
                }
                Mode::Fill(b) => {
                    if let Some(error) = dlg.fields.iter().find_map(|(_, f)| f.read(cx).input_error)
                    {
                        dlg.error = error.into();
                        self.ui.input.dialog = Some(dlg);
                        return;
                    }
                    let values = dlg
                        .fields
                        .iter()
                        .map(|(name, f)| (name.clone(), f.read(cx).text.clone()))
                        .collect();
                    match b.expand(&values) {
                        Ok(text) => {
                            close(self, w, cx);
                            self.send_input(
                                text,
                                Some(b.clone()),
                                matches!(change, Change::Preview),
                                w,
                                cx,
                            );
                            return;
                        }
                        Err(e) => dlg.error = e.into(),
                    }
                }
                Mode::Edit { buttons, .. } => {
                    if let Some(i) = buttons
                        .iter()
                        .position(|b| !b.label.trim().is_empty() && b.command.is_empty())
                    {
                        dlg.select(i, w, cx);
                        dlg.error = "Enter a command".into();
                    } else {
                        buttons.retain(|b| !b.command.is_empty());
                        bar.buttons = std::mem::take(buttons);
                        self.ui.profile.settings["quickButtons"] = json!(bar.buttons);
                        close(self, w, cx);
                        self.persist_bar();
                        return;
                    }
                }
            },
            _ => {
                let Mode::Edit {
                    buttons,
                    selected,
                    raw,
                } = &mut dlg.mode
                else {
                    return;
                };
                let i = *selected;
                let next = match change {
                    Change::Select(j) => j,
                    Change::Raw(value) => {
                        *raw = value;
                        self.ui.input.dialog = Some(dlg);
                        return;
                    }
                    Change::Add => {
                        buttons.push(Button {
                            id: profile::unique_id(),
                            toolbar: Some(bar.toolbar.clone()),
                            group: Some(bar.group.clone()),
                            ..Default::default()
                        });
                        buttons.len() - 1
                    }
                    Change::Move(delta) if !buttons.is_empty() => {
                        let j = i.saturating_add_signed(delta).min(buttons.len() - 1);
                        buttons.swap(i, j);
                        j
                    }
                    Change::Delete if !buttons.is_empty() => {
                        buttons.remove(i);
                        i.min(buttons.len().saturating_sub(1))
                    }
                    #[cfg(feature = "workflows")]
                    Change::Import => {
                        let first = buttons.len();
                        match auraterm_native::migration::legacy_buttons() {
                            Ok(imported) => {
                                for entry in imported {
                                    if let Ok(mut b) = serde_json::from_value::<Button>(entry)
                                        && !b.command.is_empty()
                                        && !buttons
                                            .iter()
                                            .any(|old| !b.id.is_empty() && b.id == old.id)
                                    {
                                        if b.id.is_empty() {
                                            b.id = profile::unique_id()
                                        }
                                        buttons.push(b);
                                    }
                                }
                                if buttons.len() == first {
                                    dlg.error = "No new quick commands".into()
                                }
                            }
                            Err(e) => dlg.error = e,
                        }
                        if buttons.len() > first { first } else { i }
                    }
                    _ => i,
                };
                if buttons.is_empty() {
                    dlg.fields.clear();
                    dlg.focus.focus(w);
                } else {
                    dlg.select(next, w, cx);
                }
            }
        }
        self.ui.input.dialog = Some(dlg);
    }
}
