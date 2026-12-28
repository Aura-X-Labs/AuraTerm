//! Command drafts never go through the single-line connection or login prompt.
mod editor;
mod snippets;
use super::*;
use editor::Dialog;
use gpui::svg;
use snippets::{Button, History, payload};

#[derive(Default)]
pub(super) struct InputBar {
    field: Option<Entity<Field>>,
    buttons: Vec<Button>,
    toolbar: String,
    group: String,
    history: History,
    pub dialog: Option<Dialog>,
    #[cfg(feature = "workflows")]
    ai: bool,
    #[cfg(feature = "workflows")]
    request: Option<String>,
}

impl InputBar {
    pub fn focused(&self, w: &Window, cx: &App) -> bool {
        self.field
            .as_ref()
            .is_some_and(|field| field.read(cx).focus.is_focused(w))
    }
    #[cfg(feature = "ssh")]
    pub(super) fn draft<'a>(&self, cx: &'a App) -> &'a str {
        self.field
            .as_ref()
            .map_or("", |field| field.read(cx).text.as_str())
    }
    pub fn height(settings: &Value) -> f32 {
        settings["inputBarHeight"]
            .as_f64()
            .unwrap_or(58.5)
            .clamp(0., 800.) as f32
    }
    pub(super) fn focus(&self, w: &mut Window, cx: &App) {
        if let Some(field) = &self.field {
            field.read(cx).focus.focus(w);
        }
    }
    fn init(&mut self, settings: &Value, cx: &mut App) {
        if self.field.is_some() {
            return;
        }
        self.buttons = settings["quickButtons"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| serde_json::from_value(v.clone()).ok())
            .collect();
        self.field = Some(cx.new(|cx| Field::multiline(String::new(), cx)));
    }
}

impl Desktop {
    pub(super) fn init_bar(&mut self, cx: &mut App) {
        self.ui.input.init(&self.ui.profile.settings, cx);
    }
    pub(super) fn persist_bar(&mut self) {
        if let Some(path) = &self.ui.path
            && let Err(e) = self.ui.profile.save_input_bar(path)
        {
            self.ui.message = e;
        }
    }
    pub(super) fn toggle_input(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let settings = &mut self.ui.profile.settings;
        let show = settings["showInputBar"] == false;
        settings["showInputBar"] = json!(show);
        if !show {
            self.tabs.focused().read(cx).focus.focus(w);
        }
        self.persist_bar();
    }
    pub(super) fn set_height(&mut self, height: f32, w: &mut Window, cx: &mut Context<Self>) {
        let height = height.clamp(
            0.,
            (f32::from(w.viewport_size().height) - 152.).clamp(32., 800.),
        );
        let height = if height < 28. { 0. } else { height };
        self.ui.profile.settings["inputBarHeight"] = json!(height);
        if height == 0. && self.ui.input.focused(w, cx) {
            self.tabs.focused().read(cx).focus.focus(w);
        }
        cx.notify();
    }
    fn send_input(
        &mut self,
        text: &str,
        raw: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(data) = payload(text, raw) else {
            return false;
        };
        if self.ui.form.is_some() || self.ui.ssh_dialog_open() || self.ui.picker.is_some() {
            return false;
        }
        if !self
            .tabs
            .focused()
            .update(cx, |pane, cx| pane.send_command(data.as_bytes(), cx))
        {
            self.ui.message = "Could not send to this session".into();
            cx.notify();
            return false;
        }
        if !raw {
            self.ui.input.history.push(text)
        }
        self.ui.message.clear();
        if InputBar::height(&self.ui.profile.settings) > 0.
            && self.ui.profile.settings["showInputBar"] != false
        {
            self.ui.input.focus(w, cx);
        } else {
            self.tabs.focused().read(cx).focus.focus(w);
        }
        cx.notify();
        true
    }

    fn submit_input(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(field) = self.ui.input.field.clone() else {
            return;
        };
        if field.read(cx).composing() {
            return;
        }
        let text = field.read(cx).text.clone();
        #[cfg(feature = "workflows")]
        if self.ui.input.ai {
            self.generate_command(text, cx);
            return;
        }
        if self.send_input(&text, false, w, cx) {
            field.update(cx, |f, cx| f.replace(String::new(), cx));
        }
    }

    pub(super) fn input_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = &e.keystroke;
        let shortcut = key.modifiers.control || key.modifiers.platform;
        let Some(field) = self.ui.input.field.clone() else {
            return false;
        };
        match key.key.as_str() {
            #[cfg(feature = "workflows")]
            "k" if shortcut && !e.is_held => self.toggle_ai(w, cx),
            #[cfg(feature = "workflows")]
            "escape" if self.ui.input.ai => self.toggle_ai(w, cx),
            "escape" => {
                self.tabs.focused().read(cx).focus.focus(w);
                cx.notify();
            }
            "enter" => {
                if !e.is_held {
                    self.submit_input(w, cx)
                }
            }
            "up" | "down" | "pageup" | "pagedown" => {
                let older = matches!(key.key.as_str(), "up" | "pageup");
                if let Some(value) = self.ui.input.history.navigate(&field.read(cx).text, older) {
                    field.update(cx, |f, cx| f.replace(value, cx));
                }
            }
            "s" if key.modifiers.control && key.modifiers.shift && !e.is_held => {
                self.command(Cmd::Save, w, cx)
            }
            _ => return shortcut,
        }
        true
    }

    pub(super) fn input_bar(
        &mut self,
        w: &Window,
        cx: &mut Context<Self>,
        lang: Language,
        light: bool,
    ) -> gpui::Div {
        self.init_bar(cx);
        let (bg, line, muted, tint, accent, surface) = if light {
            (0xf3f6fa, 0xd9e1e9, 0x526474, 0xd9f2eb, 0x006957, 0xffffff)
        } else {
            (0x151c23, 0x303c47, 0x9bacbb, 0x20463e, 0x77dfc6, 0x10161c)
        };
        let bar = &mut self.ui.input;
        let ssh = &self.tabs.focused().read(cx).record["session"]["sshConfig"];
        let host = ssh["host"].as_str().unwrap_or_default();
        let group = ssh["savedConnectionGroup"].as_str().unwrap_or_default();
        let applicable = bar
            .buttons
            .iter()
            .enumerate()
            .filter(|(_, b)| b.applies(host, group))
            .collect::<Vec<_>>();
        let mut toolbars = Vec::new();
        for (_, b) in &applicable {
            if !toolbars.contains(&b.toolbar()) {
                toolbars.push(b.toolbar())
            }
        }
        if !toolbars.contains(&bar.toolbar.as_str()) {
            bar.toolbar = toolbars.first().copied().unwrap_or("Default").into()
        }
        let buttons = applicable
            .into_iter()
            .filter(|(_, b)| b.toolbar() == bar.toolbar)
            .collect::<Vec<_>>();
        let mut groups = Vec::new();
        for (_, b) in &buttons {
            if !groups.contains(&b.group()) {
                groups.push(b.group())
            }
        }
        if !groups.contains(&bar.group.as_str()) || groups.len() < 2 {
            bar.group.clear()
        }
        let field = bar.field.clone().unwrap();
        let height = InputBar::height(&self.ui.profile.settings)
            .min((f32::from(w.viewport_size().height) - 152.).max(32.));
        let chip = || {
            div()
                .flex_none()
                .h(px(24.))
                .px_2()
                .rounded_md()
                .flex()
                .items_center()
                .cursor_pointer()
                .hover(move |s| s.bg(rgb(line)))
        };
        let mut row = div()
            .id("quick-buttons")
            .flex_1()
            .min_w_0()
            .overflow_x_scroll()
            .flex()
            .items_center()
            .gap_1()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|d, _, w, cx| d.open_editor(None, w, cx)),
            );
        if toolbars.len() > 1 {
            for t in toolbars {
                let name = t.to_owned();
                row = row.child(
                    chip()
                        .when(t == bar.toolbar, |r| {
                            r.bg(rgb(tint)).text_color(rgb(accent))
                        })
                        .child(name.clone())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |d, _, _, cx| {
                                d.ui.input.toolbar = name.clone();
                                d.ui.input.group.clear();
                                cx.notify();
                            }),
                        ),
                );
            }
        }
        if groups.len() > 1 {
            for g in std::iter::once("").chain(groups) {
                let name = g.to_owned();
                row = row.child(
                    chip()
                        .when(g == bar.group, |r| r.text_color(rgb(accent)).bg(rgb(tint)))
                        .child(if g.is_empty() {
                            lang.tr("All groups").to_owned()
                        } else {
                            name.clone()
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |d, _, _, cx| {
                                d.ui.input.group = name.clone();
                                cx.notify();
                            }),
                        ),
                );
            }
            row = row.child(div().w(px(1.)).h(px(14.)).bg(rgb(line)));
        }
        let empty = buttons.is_empty();
        if empty {
            row = row.child(
                chip()
                    .text_color(rgb(muted))
                    .child(lang.tr("+ Add quick command"))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|d, _, w, cx| d.new_button(w, cx)),
                    ),
            );
        }
        let mut previous = "";
        for (i, b) in buttons {
            if !bar.group.is_empty() && bar.group != b.group() {
                continue;
            }
            if bar.group.is_empty() && previous != b.group() && b.group() != "General" {
                row = row.child(
                    div()
                        .flex_none()
                        .px_1()
                        .text_color(rgb(muted))
                        .child(b.group().to_owned()),
                );
            }
            previous = b.group();
            let hint = b.command.clone();
            row = row.child(
                chip()
                    .id(("quick", i))
                    .bg(rgb(line))
                    .max_w(px(200.))
                    .overflow_hidden()
                    .child(div().min_w_0().truncate().child(b.title()))
                    .tooltip(move |_, cx| {
                        cx.new(|_| super::titlebar::Hint(hint.clone(), bg, muted))
                            .into()
                    })
                    .on_click(cx.listener(move |d, _, w, cx| d.run_button(i, w, cx)))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |d, _, w, cx| {
                            cx.stop_propagation();
                            d.open_editor(Some(i), w, cx);
                        }),
                    ),
            );
        }
        let mut top = div()
            .flex()
            .items_center()
            .flex_none()
            .px_2()
            .h(px(29.))
            .gap_1()
            .text_xs()
            .child(row);
        if !empty {
            top = top.child(chip().child("+").on_mouse_down(
                MouseButton::Left,
                cx.listener(|d, _, w, cx| d.new_button(w, cx)),
            ));
        }
        top = top
            .child(
                chip()
                    .text_color(rgb(muted))
                    .child(lang.tr("Manage"))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|d, _, w, cx| d.open_editor(None, w, cx)),
                    ),
            )
            .child(
                chip()
                    .text_color(rgb(muted))
                    .child(if height > 0. { "⌄" } else { "⌃" })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |d, _, w, cx| {
                            d.set_height(if height > 0. { 0. } else { 58.5 }, w, cx);
                            d.persist_bar();
                        }),
                    ),
            );
        let mut root = div()
            .flex_none()
            .flex()
            .flex_col()
            .bg(rgb(bg))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(px(7.))
                    .border_t_1()
                    .border_color(rgb(line))
                    .cursor(gpui::CursorStyle::ResizeRow)
                    .child(div().w(px(38.)).h(px(3.)).rounded_full().bg(rgb(line)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |d, e: &MouseDownEvent, w, cx| {
                            if e.click_count == 2 {
                                d.set_height(if height > 0. { 0. } else { 58.5 }, w, cx);
                                d.persist_bar();
                            } else {
                                d.ui.drag = Some(Drag::Input(e.position.y, height));
                            }
                        }),
                    ),
            )
            .child(top);
        if height > 0. {
            #[cfg(feature = "workflows")]
            let ai = bar.ai;
            #[cfg(not(feature = "workflows"))]
            let ai = false;
            let hint = lang.tr(if ai {
                "Describe a command · Enter to generate"
            } else {
                "Enter for newline · Ctrl/Cmd + Enter to send"
            });
            if field.read(cx).placeholder.as_deref() != Some(hint) {
                field.update(cx, |f, cx| {
                    f.placeholder = Some(hint.into());
                    f.enter_submits = ai;
                    cx.notify();
                });
            }
            let mut actions = div().flex_none().flex().items_center().gap_1();
            #[cfg(feature = "workflows")]
            if auraterm_native::workflows::current().is_some() {
                actions = actions.child(
                    chip()
                        .text_xs()
                        .text_color(rgb(if ai { accent } else { muted }))
                        .when(ai, |r| r.bg(rgb(tint)))
                        .child("AI")
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|d, _, w, cx| d.toggle_ai(w, cx)),
                        ),
                );
            }
            actions = actions.child(
                chip()
                    .id("send-input")
                    .bg(rgb(tint))
                    .text_color(rgb(accent))
                    .gap_1()
                    .child(svg().path("send").size(px(14.)).text_color(rgb(accent)))
                    .child(lang.tr(if ai { "Generate" } else { "Send" }))
                    .on_click(cx.listener(|d, _, w, cx| d.submit_input(w, cx))),
            );
            root = root.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .mx_2()
                    .mt_1()
                    .mb_2()
                    .px_2()
                    .py_1()
                    .bg(rgb(surface))
                    .border_1()
                    .border_color(rgb(if bar.focused(w, cx) { accent } else { line }))
                    .rounded(px(7.))
                    .text_size(px(13.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(px(height))
                            .cursor_text()
                            .child(field),
                    )
                    .child(actions),
            );
        }
        root
    }
}

#[cfg(feature = "workflows")]
impl Desktop {
    fn toggle_ai(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(flow) = auraterm_native::workflows::current() else {
            return;
        };
        let bar = &mut self.ui.input;
        if !bar.ai && !auraterm_services::ai::ai_has_api_key(flow.app.clone(), None, None) {
            self.ui.message = "Configure AI and set a key in Tools first".into();
            cx.notify();
            return;
        }
        bar.ai = !bar.ai;
        bar.request = None;
        bar.focus(w, cx);
        self.ui.message.clear();
        cx.notify();
    }

    fn generate_command(&mut self, text: String, cx: &mut Context<Self>) {
        use auraterm_services::{self as svc, ai};
        let Some(flow) = auraterm_native::workflows::current() else {
            return;
        };
        if self.ui.input.request.is_some() || text.trim().is_empty() {
            return;
        }
        let id = profile::unique_id();
        self.ui.input.request = Some(id.clone());
        self.ui.message = "Generating command…".into();
        cx.notify();
        let question = ai::AiMessage {
            role: "user".into(),
            content: text.clone(),
        };
        let app = flow.app.clone();
        let task=svc::runtime().spawn(async move {
            ai::ai_complete(app,vec![question],Some("Return only the requested shell command, without Markdown fences or explanation.".into())).await
        });
        cx.spawn(async move |view, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            let _ = view.update(cx, |d, cx| {
                let bar = &mut d.ui.input;
                if bar.request.as_ref() != Some(&id) {
                    return;
                }
                bar.request = None;
                cx.notify();
                let Some(field) = bar.field.as_ref() else {
                    return;
                };
                d.ui.message.clear();
                if field.read(cx).text != text {
                    return;
                }
                match result {
                    Ok(command) => {
                        let command = command.trim();
                        let command = command
                            .strip_prefix("```")
                            .and_then(|s| s.split_once('\n'))
                            .and_then(|(_, s)| s.strip_suffix("```"))
                            .unwrap_or(command)
                            .trim();
                        if command.is_empty()
                            || command.len() > 65536
                            || command
                                .chars()
                                .any(|c| c.is_control() && !matches!(c, '\t' | '\n'))
                        {
                            d.ui.message = "No usable command returned".into();
                            return;
                        }
                        field.update(cx, |f, cx| f.replace(command.to_owned(), cx));
                        bar.ai = false;
                        d.ui.message = "Review the command before sending".into();
                    }
                    Err(e) => d.ui.message = e,
                }
            });
        })
        .detach();
    }
}
