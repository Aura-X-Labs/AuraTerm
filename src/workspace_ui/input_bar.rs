//! Command drafts never go through the single-line connection or login prompt.
mod editor;
mod review;
mod snippets;
use super::*;
use editor::Dialog;
use gpui::{ScrollHandle, svg};
use review::Plan;
use snippets::{Button, History, payload};

const TOOL_GAP: f32 = 3.;
const ARROW_WIDTH: f32 = 20.;
const DEFAULT_HEIGHT: f32 = 58.5;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Filter {
    Toolbar(usize),
    Group(usize),
}

struct Toolbar<'a> {
    name: &'a str,
    first: usize,
    groups: Vec<(usize, &'a str)>,
}

struct Commands<'a> {
    toolbars: Vec<Toolbar<'a>>,
    show_groups: bool,
    buttons: Vec<(usize, &'a Button)>,
}

fn group_label(name: &str, lang: Language) -> &str {
    if name == "General" {
        lang.tr("Ungrouped")
    } else {
        name
    }
}

impl Commands<'_> {
    // Keep one entry per reachable scope. A single group already has exactly
    // the same commands as its parent toolbar.
    fn categories(&self, toolbar: &str, group: &str, lang: Language) -> Vec<(String, Cmd, bool)> {
        let mut choices = Vec::new();
        for t in &self.toolbars {
            let active = t.name == toolbar;
            let name = if t.name == "Default" {
                lang.tr("Default")
            } else {
                t.name
            };
            let multiple = t.groups.len() > 1;
            let label = if multiple {
                if self.toolbars.len() == 1 {
                    lang.tr("All groups").to_owned()
                } else {
                    format!("{name} · {}", lang.tr("All"))
                }
            } else if let [(_, single)] = t.groups.as_slice()
                && *single != "General"
            {
                if t.name == "Default" {
                    (*single).to_owned()
                } else {
                    format!("{name} · {single}")
                }
            } else {
                name.to_owned()
            };
            choices.push((
                label,
                Cmd::QuickFilter(Filter::Toolbar(t.first)),
                active && group.is_empty(),
            ));
            if multiple {
                for &(i, g) in &t.groups {
                    let label = group_label(g, lang);
                    let label = if t.name == "Default" || self.toolbars.len() == 1 {
                        label.to_owned()
                    } else {
                        format!("{name} · {label}")
                    };
                    choices.push((
                        label,
                        Cmd::QuickFilter(Filter::Group(i)),
                        active && group == g,
                    ));
                }
            }
        }
        choices
    }
}

#[derive(Default, Clone, Copy, PartialEq)]
struct Pages {
    visible: bool,
    back: bool,
    forward: bool,
}

impl Pages {
    fn measure(max: Pixels, offset: Pixels, arrows: bool) -> Self {
        let reserved = if arrows {
            2. * (ARROW_WIDTH + TOOL_GAP)
        } else {
            0.
        };
        Self {
            visible: max > px(reserved),
            back: offset > px(0.),
            forward: offset < max,
        }
    }
}

#[derive(Default)]
pub(super) struct InputBar {
    field: Option<Entity<Field>>,
    buttons: Vec<Button>,
    toolbar: String,
    group: String,
    history: History,
    scroll: ScrollHandle,
    pages: Pages,
    last_height: Option<f32>,
    pub dialog: Option<Dialog>,
    #[cfg(feature = "workflows")]
    ai: bool,
    #[cfg(feature = "workflows")]
    request: Option<String>,
}

impl InputBar {
    pub(super) fn select_filter(&mut self, filter: Filter) {
        let (Filter::Toolbar(i) | Filter::Group(i)) = filter;
        let Some(button) = self.buttons.get(i) else {
            return;
        };
        self.toolbar = button.toolbar().into();
        self.group = match filter {
            Filter::Toolbar(_) => String::new(),
            Filter::Group(_) => button.group().into(),
        };
        self.scroll.set_offset(Default::default());
    }

    fn commands<'a>(
        buttons: &'a [Button],
        toolbar: &mut String,
        selected: &mut String,
        host: &str,
        group: &str,
    ) -> Commands<'a> {
        let mut buttons = buttons
            .iter()
            .enumerate()
            .filter(|(_, b)| b.applies(host, group))
            .collect::<Vec<_>>();
        // Keep original indices for executing and editing scoped commands.
        let mut toolbars: Vec<Toolbar> = Vec::new();
        for &(i, b) in &buttons {
            if let Some(t) = toolbars.iter_mut().find(|t| t.name == b.toolbar()) {
                if !t.groups.iter().any(|&(_, g)| g == b.group()) {
                    t.groups.push((i, b.group()));
                }
            } else {
                toolbars.push(Toolbar {
                    name: b.toolbar(),
                    first: i,
                    groups: vec![(i, b.group())],
                });
            }
        }
        let current = toolbars.iter().find(|t| t.name == *toolbar).or_else(|| {
            *toolbar = toolbars.first().map_or("Default", |t| t.name).into();
            selected.clear();
            toolbars.first()
        });
        let show_groups = current.is_some_and(|t| t.groups.len() > 1);
        if !show_groups || !current.is_some_and(|t| t.groups.iter().any(|&(_, g)| g == *selected)) {
            selected.clear();
        }
        buttons.retain(|(_, b)| {
            b.toolbar() == *toolbar && (selected.is_empty() || *selected == b.group())
        });
        Commands {
            toolbars,
            show_groups,
            buttons,
        }
    }

    pub fn focused(&self, w: &Window, cx: &App) -> bool {
        self.focused_field(w, cx).is_some()
    }
    pub(super) fn focused_field(&self, w: &Window, cx: &App) -> Option<&Entity<Field>> {
        self.field
            .as_ref()
            .filter(|field| field.read(cx).focus.is_focused(w))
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
            .unwrap_or(f64::from(DEFAULT_HEIGHT))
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
        self.field = Some(cx.new(|cx| {
            let mut f = Field::multiline(String::new(), cx);
            f.literal = true;
            f
        }));
    }
}

impl Desktop {
    pub(super) fn init_bar(&mut self, cx: &mut App) {
        self.ui.input.init(&self.ui.profile.settings, cx);
    }
    pub(super) fn persist_bar(&mut self) {
        if !self.ui.imported
            && let Some(path) = &self.ui.path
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
    fn toggle_height(&mut self, height: f32, w: &mut Window, cx: &mut Context<Self>) {
        let next = if height > 0. {
            0.
        } else {
            self.ui.input.last_height.unwrap_or(DEFAULT_HEIGHT)
        };
        self.set_height(next, w, cx);
        self.persist_bar();
    }
    pub(super) fn set_height(&mut self, height: f32, w: &mut Window, cx: &mut Context<Self>) {
        let height = height.clamp(
            0.,
            (f32::from(w.viewport_size().height) - 152.).clamp(32., 800.),
        );
        let height = if height < 28. { 0. } else { height };
        if height == 0. {
            let previous = match self.ui.drag {
                Some(Drag::Input(_, start)) => start,
                _ => InputBar::height(&self.ui.profile.settings),
            };
            if previous > 0. {
                self.ui.input.last_height = Some(previous);
            }
        }
        self.ui.profile.settings["inputBarHeight"] = json!(height);
        if height == 0. && self.ui.input.focused(w, cx) {
            self.tabs.focused().read(cx).focus.focus(w);
        }
        cx.notify();
    }
    fn send_input(
        &mut self,
        text: String,
        button: Option<Button>,
        preview: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let raw = button.as_ref().is_some_and(Button::raw);
        let Some(data) = payload(&text, raw) else {
            return;
        };
        let targets = match self.command_targets(button.as_ref(), cx) {
            Ok(targets) => targets,
            Err(e) => {
                self.ui.message = e.into();
                cx.notify();
                return;
            }
        };
        let plan = Plan {
            text,
            data,
            button,
            targets,
        };
        if preview || plan.needs_review() {
            self.ui.input.dialog = Some(Dialog::review(plan, w, cx));
            cx.notify();
            return;
        }
        self.deliver_command(&plan, w, cx);
    }

    fn deliver_command(&mut self, plan: &Plan, w: &mut Window, cx: &mut Context<Self>) {
        let Ok(targets) = self.command_targets(plan.button.as_ref(), cx) else {
            self.ui.message = review::CHANGED.into();
            cx.notify();
            return;
        };
        let Some(ids) = plan.authorize(&targets) else {
            self.ui.message = review::CHANGED.into();
            cx.notify();
            return;
        };
        let delivery = self.tabs.focused().update(cx, |pane, cx| {
            if plan.targets.len() == 1 {
                pane.send_command(plan.data.as_bytes(), cx)
            } else {
                pane.send_scoped(plan.data.as_bytes(), Some(&ids), cx)
            }
        });
        let lang = Language::from_settings(&self.ui.profile.settings);
        if self.ui.live {
            self.ui.message = delivery.summary(lang);
        } else if let Some(error) = delivery.failures.first() {
            self.ui.message = format!("{} · {error}", lang.tr("Could not send to this session"));
        } else {
            self.ui.message.clear();
        }
        if !delivery.failures.is_empty() {
            cx.notify();
            return;
        }
        if !plan.button.as_ref().is_some_and(Button::raw) {
            self.ui.input.history.push(&plan.text)
        }
        if plan.button.is_none()
            && let Some(field) = &self.ui.input.field
            && field.read(cx).text == plan.text
        {
            field.update(cx, |f, cx| f.replace(String::new(), cx));
        }
        if InputBar::height(&self.ui.profile.settings) > 0.
            && self.ui.profile.settings["showInputBar"] != false
        {
            self.ui.input.focus(w, cx);
        } else {
            self.tabs.focused().read(cx).focus.focus(w);
        }
        cx.notify();
    }

    fn submit_input(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(field) = self.ui.input.field.clone() else {
            return;
        };
        if field.read(cx).composing() {
            return;
        }
        if let Some(error) = field.read(cx).input_error {
            self.ui.message = error.into();
            cx.notify();
            return;
        }
        let text = field.read(cx).text.clone();
        #[cfg(feature = "workflows")]
        if self.ui.input.ai {
            self.generate_command(text, cx);
            return;
        }
        self.send_input(text, None, false, w, cx);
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
        let (bg, line, muted, tint, accent, surface, fg, button_bg) = if light {
            (
                0xe9eef4, 0xced8e2, 0x526474, 0xc1eade, 0x006957, 0xffffff, 0x223242, 0xfafcff,
            )
        } else {
            (
                0x13191f, 0x303c47, 0xa6b6c5, 0x20463e, 0x77dfc6, 0x10161c, 0xe2eaf2, 0x202933,
            )
        };
        let mut width = w.viewport_size().width;
        if self.ui.bookmarks.is_some() {
            width -= bookmarks::width(width);
        }
        let compact = width < px(580.);
        let narrow = width < px(340.);
        let bar = &mut self.ui.input;
        let ssh = &self.tabs.focused().read(cx).record["session"]["sshConfig"];
        let host = ssh["host"].as_str().unwrap_or_default();
        let group = ssh["savedConnectionGroup"].as_str().unwrap_or_default();
        let list = InputBar::commands(&bar.buttons, &mut bar.toolbar, &mut bar.group, host, group);
        let field = bar.field.clone().unwrap();
        let height = InputBar::height(&self.ui.profile.settings)
            .min((f32::from(w.viewport_size().height) - 152.).max(32.));
        let chip = || {
            div()
                .flex_none()
                .h(px(24.))
                .px_2()
                .rounded(px(5.))
                .flex()
                .items_center()
                .justify_center()
                .gap_1()
                .whitespace_nowrap()
                .cursor_pointer()
                .hover(move |s| s.bg(rgb(line)).text_color(rgb(accent)))
        };
        let divider = || div().flex_none().w(px(1.)).h(px(14.)).bg(rgb(line));
        let control =
            |icon: &'static str, title: &'static str| {
                let hint = lang.tr(title);
                chip()
                    .id(gpui::SharedString::from(format!("input-{icon}")))
                    .px_0()
                    .w(px(26.))
                    .text_color(rgb(muted))
                    .child(svg().path(icon).size(px(16.)).text_color(rgb(
                        if icon == "chevron-down" {
                            accent
                        } else {
                            muted
                        },
                    )))
                    .tooltip(move |_, cx| {
                        cx.new(|_| super::titlebar::Hint(hint.into(), surface, fg))
                            .into()
                    })
            };
        let mut top = div()
            .flex()
            .items_center()
            .flex_none()
            .px_2()
            .h(px(35.))
            .gap(px(TOOL_GAP))
            .text_size(px(12.))
            .text_color(rgb(fg));
        if list.toolbars.len() > 1 || list.show_groups {
            let choices = list.categories(&bar.toolbar, &bar.group, lang);
            let value = choices.iter().find(|(_, _, active)| *active).map_or_else(
                || lang.tr("Category").to_owned(),
                |(name, _, _)| name.clone(),
            );
            let hint = format!("{} · {value}", lang.tr("Category"));
            let selector = chip()
                .id("input-category")
                .px(px(if compact { 5. } else { 7. }))
                .max_w(px(132.))
                .text_color(rgb(accent))
                .child(
                    svg()
                        .path("layers")
                        .flex_none()
                        .size(px(15.))
                        .text_color(rgb(accent)),
                )
                .when(!compact, |r| {
                    r.child(div().min_w_0().truncate().child(value)).child(
                        svg()
                            .path("chevron-down")
                            .flex_none()
                            .size(px(12.))
                            .text_color(rgb(accent)),
                    )
                })
                .tooltip(move |_, cx| {
                    cx.new(|_| super::titlebar::Hint(hint.clone(), surface, fg))
                        .into()
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |d, e: &MouseDownEvent, w, cx| {
                        let anchor = gpui::point(
                            e.position.x - px(14.),
                            d.ui.input.scroll.bounds().top() - px(6.),
                        );
                        d.show_quick_menu(anchor, choices.clone(), w, cx);
                    }),
                );
            top = top.child(selector).child(divider().mx(px(3.)));
        }
        let mut row = div()
            .id("quick-buttons")
            .flex_1()
            .min_w_0()
            .overflow_x_scroll()
            .track_scroll(&bar.scroll)
            .flex()
            .items_center()
            .gap(px(5.))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|d, _, w, cx| d.open_editor(None, w, cx)),
            );
        let empty = list.buttons.is_empty();
        if empty {
            row = row.child(
                chip()
                    .text_color(rgb(accent))
                    .child(svg().path("add").size(px(15.)).text_color(rgb(accent)))
                    .child(lang.tr("Add quick command"))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|d, _, w, cx| d.new_button(w, cx)),
                    ),
            );
        }
        let mut previous = "";
        for (i, b) in list.buttons {
            if list.show_groups
                && bar.group.is_empty()
                && previous != b.group()
                && (!previous.is_empty() || b.group() != "General")
            {
                row = row.child(
                    div()
                        .flex_none()
                        .max_w(px(120.))
                        .truncate()
                        .px_1()
                        .text_color(rgb(muted))
                        .child(group_label(b.group(), lang).to_owned()),
                );
            }
            previous = b.group();
            let hint = b.command.clone();
            row = row.child(
                chip()
                    .id(("quick", i))
                    .bg(rgb(button_bg))
                    .border_1()
                    .border_color(rgb(line))
                    .max_w(px(if compact { 128. } else { 200. }))
                    .overflow_hidden()
                    .child(div().min_w_0().truncate().child(b.title()))
                    .tooltip(move |_, cx| {
                        cx.new(|_| super::titlebar::Hint(hint.clone(), surface, fg))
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
        let fade = |left: bool| {
            div()
                .absolute()
                .top_0()
                .h_full()
                .w(px(15.))
                .when(left, |r| r.left_0())
                .when(!left, |r| r.right_0())
                .bg(gpui::linear_gradient(
                    if left { 270. } else { 90. },
                    gpui::linear_color_stop(gpui::rgba(bg << 8), 0.),
                    gpui::linear_color_stop(rgb(bg), 1.),
                ))
        };
        top = top.child(
            div()
                .relative()
                .min_w_0()
                .flex_1()
                .flex()
                .child(row)
                .when(bar.pages.back, |r| r.child(fade(true)))
                .when(bar.pages.forward, |r| r.child(fade(false))),
        );
        // Measure the real GPUI text layout. Discount both arrows and their gaps
        // when deciding if they are still needed after a resize.
        let arrows = bar.pages.visible && !narrow;
        let view = cx.weak_entity();
        let scroll = bar.scroll.clone();
        let old = bar.pages;
        w.on_next_frame(move |_, cx| {
            let pages = Pages::measure(scroll.max_offset().width, -scroll.offset().x, arrows);
            if pages != old {
                let _ = view.update(cx, |d, cx| {
                    d.ui.input.pages = pages;
                    cx.notify();
                });
            }
        });
        if arrows {
            for (icon, title, direction, enabled) in [
                ("back", "Previous commands", -1., bar.pages.back),
                ("forward", "Next commands", 1., bar.pages.forward),
            ] {
                top = top.child(
                    control(icon, title)
                        .w(px(ARROW_WIDTH))
                        .when(!enabled, |r| r.opacity(0.35).cursor_default())
                        .when(enabled, |r| {
                            r.on_click(cx.listener(move |d, _, _, cx| {
                                let scroll = &d.ui.input.scroll;
                                let shift = scroll.bounds().size.width * (direction * 0.85);
                                let x = (scroll.offset().x - shift)
                                    .clamp(-scroll.max_offset().width, px(0.));
                                scroll.set_offset(gpui::point(x, px(0.)));
                                cx.notify();
                            }))
                        }),
                );
            }
        }
        top = top.child(divider().mx(px(3.)));
        if !empty {
            top = top.child(
                control("add", "New command")
                    .on_click(cx.listener(|d, _, w, cx| d.new_button(w, cx))),
            );
        }
        top = top
            .child(
                control("settings", "Quick commands")
                    .when(!compact, |r| r.w_auto().px_1().child(lang.tr("Manage")))
                    .on_click(cx.listener(|d, _, w, cx| d.open_editor(None, w, cx))),
            )
            .child(
                control(
                    if height > 0. {
                        "chevron-down"
                    } else {
                        "chevron-up"
                    },
                    if height > 0. {
                        "Collapse input"
                    } else {
                        "Expand input"
                    },
                )
                .when(height > 0., |r| r.bg(rgb(tint)).text_color(rgb(accent)))
                .on_click(cx.listener(move |d, _, w, cx| d.toggle_height(height, w, cx))),
            );
        let mut root = div()
            .flex_none()
            .flex()
            .flex_col()
            .relative()
            .bg(rgb(bg))
            .border_t_1()
            .border_color(rgb(line))
            .child(top)
            .child(
                div()
                    .absolute()
                    .top_0()
                    .w_full()
                    .flex()
                    .justify_center()
                    .h(px(6.))
                    .cursor(gpui::CursorStyle::ResizeRow)
                    .hover(move |s| s.bg(rgb(line)))
                    .child(div().w(px(32.)).h(px(2.)).rounded_full().bg(rgb(line)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |d, e: &MouseDownEvent, w, cx| {
                            if e.click_count == 2 {
                                d.toggle_height(height, w, cx);
                            } else {
                                d.ui.drag = Some(Drag::Input(e.position.y, height));
                            }
                        }),
                    ),
            );
        if height > 0. {
            #[cfg(feature = "workflows")]
            let ai = bar.ai;
            #[cfg(not(feature = "workflows"))]
            let ai = false;
            let help = lang.tr(if ai {
                "Describe a command · Enter to generate"
            } else {
                "Enter for newline · Ctrl/Cmd + Enter to send"
            });
            let hint = if compact {
                lang.tr(if ai {
                    "Describe a command"
                } else {
                    "Type a command"
                })
            } else {
                help
            };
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
                        .id("input-ai")
                        .text_xs()
                        .tooltip(move |_, cx| {
                            cx.new(|_| {
                                super::titlebar::Hint(
                                    lang.tr("AI command mode").into(),
                                    surface,
                                    fg,
                                )
                            })
                            .into()
                        })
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
                    .when(!narrow, |r| {
                        r.child(lang.tr(if ai { "Generate" } else { "Send" }))
                    })
                    .tooltip(move |_, cx| {
                        cx.new(|_| super::titlebar::Hint(help.into(), surface, fg))
                            .into()
                    })
                    .on_click(cx.listener(|d, _, w, cx| d.submit_input(w, cx))),
            );
            root = root.child(
                div()
                    .flex()
                    .items_start()
                    .gap_2()
                    .mx_2()
                    .mb_2()
                    .px_2()
                    .py_1()
                    .bg(rgb(surface))
                    .border_1()
                    .border_color(rgb(if bar.focused(w, cx) { accent } else { line }))
                    .rounded(px(7.))
                    .text_size(px(13.))
                    .text_color(rgb(fg))
                    .child(
                        svg()
                            .path("prompt")
                            .flex_none()
                            .mt(px(4.))
                            .size(px(16.))
                            .text_color(rgb(if bar.focused(w, cx) { accent } else { muted })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(px(height))
                            .mt(px(2.))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoped_filters_keep_source_indices_and_reset_unavailable_choices() {
        let buttons: Vec<Button> = serde_json::from_value(json!([
            {"toolbar":"Local","hosts":["workstation"]},
            {"toolbar":"Ops","group":"Apps","hosts":["server"]},
            {"toolbar":"Ops","group":"Logs","hosts":["server"]},
            {"toolbar":"Ops","group":"Apps","hosts":["server"]},
            {"toolbar":"Other","group":"Logs","hosts":["server"]}
        ]))
        .unwrap();
        let mut bar = InputBar {
            buttons,
            ..Default::default()
        };
        let list = InputBar::commands(&bar.buttons, &mut bar.toolbar, &mut bar.group, "server", "");
        assert_eq!(
            list.toolbars
                .iter()
                .map(|t| (t.first, t.name))
                .collect::<Vec<_>>(),
            [(1, "Ops"), (4, "Other")]
        );
        assert_eq!(list.toolbars[0].groups, [(1, "Apps"), (2, "Logs")]);
        bar.scroll.set_offset(gpui::point(px(-120.), px(0.)));
        bar.select_filter(Filter::Group(1));
        assert_eq!(bar.scroll.offset().x, px(0.));
        let list = InputBar::commands(&bar.buttons, &mut bar.toolbar, &mut bar.group, "server", "");
        assert_eq!(
            list.buttons.iter().map(|(i, _)| *i).collect::<Vec<_>>(),
            [1, 3]
        );
        bar.select_filter(Filter::Toolbar(4));
        assert!(bar.group.is_empty());
        let list = InputBar::commands(
            &bar.buttons,
            &mut bar.toolbar,
            &mut bar.group,
            "workstation",
            "",
        );
        assert_eq!(bar.toolbar, "Local");
        assert_eq!(list.buttons[0].0, 0);
        assert_eq!(list.buttons.len(), 1);
    }

    #[test]
    fn categories_keep_default_and_custom_scopes_without_duplicate_entries() {
        let buttons: Vec<Button> = serde_json::from_value(json!([
            {"toolbar":"Default","group":"General"},
            {"group":"Logs"},
            {"toolbar":"Ops","group":"General"},
            {"toolbar":"Ops","group":"Logs"},
            {"toolbar":"Local","group":"General"},
            {"toolbar":"Secret","hosts":["hidden"]},
            {"group":" "},
            {"toolbar":"Local","group":"Other","sessionGroups":["prod"]}
        ]))
        .unwrap();
        let original = json!(buttons);
        let mut bar = InputBar {
            buttons,
            ..Default::default()
        };
        let list = InputBar::commands(&bar.buttons, &mut bar.toolbar, &mut bar.group, "", "");
        let choices = list.categories(&bar.toolbar, &bar.group, Language::Chinese);
        let names = choices
            .iter()
            .map(|(name, _, _)| name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            [
                "默认 · 全部",
                "未分组",
                "Logs",
                "Ops · 全部",
                "Ops · 未分组",
                "Ops · Logs",
                "Local"
            ]
        );
        let scopes: &[&[usize]] = &[&[0, 1, 6], &[0, 6], &[1], &[2, 3], &[2], &[3], &[4]];
        // Jump between toolbars directly, including groups with identical names.
        for i in [5, 1, 4, 2, 6, 3, 0] {
            let Cmd::QuickFilter(filter) = choices[i].1 else {
                panic!("expected a filter")
            };
            bar.select_filter(filter);
            let list = InputBar::commands(&bar.buttons, &mut bar.toolbar, &mut bar.group, "", "");
            let indices = list.buttons.iter().map(|(j, _)| *j).collect::<Vec<_>>();
            assert_eq!(indices, scopes[i]);
            let items = list.categories(&bar.toolbar, &bar.group, Language::English);
            assert_eq!(items.iter().filter(|item| item.2).count(), 1);
            assert!(items[i].2);
        }
        assert_eq!(json!(bar.buttons), original);
    }

    #[test]
    fn single_toolbar_keeps_all_groups_and_hides_single_scope() {
        let buttons: Vec<Button> = serde_json::from_value(json!([
            {}, {"group":"Logs","hosts":["server"]}
        ]))
        .unwrap();
        let (mut toolbar, mut group) = (String::new(), String::new());
        let list = InputBar::commands(&buttons, &mut toolbar, &mut group, "server", "");
        let items = list.categories(&toolbar, &group, Language::English);
        assert_eq!(
            items.iter().map(|item| item.0.as_str()).collect::<Vec<_>>(),
            ["All groups", "Ungrouped", "Logs"]
        );
        group = "Logs".into();
        let list = InputBar::commands(&buttons, &mut toolbar, &mut group, "", "");
        assert_eq!(list.toolbars.len(), 1);
        assert!(!list.show_groups);
        assert!(group.is_empty());
        assert_eq!(list.buttons.len(), 1);
    }

    #[test]
    fn paging_controls_do_not_create_their_own_overflow() {
        let reserved = 2. * (ARROW_WIDTH + TOOL_GAP);
        assert!(!Pages::measure(px(0.), px(0.), false).visible);
        assert!(!Pages::measure(px(reserved), px(0.), true).visible);
        let first = Pages::measure(px(1.), px(0.), false);
        assert!(first.visible && !first.back && first.forward);
        let end = Pages::measure(px(reserved + 1.), px(reserved + 1.), true);
        assert!(end.visible && end.back && !end.forward);
    }
}
