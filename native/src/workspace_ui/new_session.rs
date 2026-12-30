use super::*;
use gpui::{FocusHandle, FontWeight, ScrollHandle, rgba, svg};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Protocol {
    Telnet,
    Serial,
    NetworkSerial,
    RawTcp,
}

impl Protocol {
    pub(super) fn hint(self) -> &'static str {
        match self {
            Self::Telnet => "Telnet · HOST PORT",
            Self::Serial => "Serial · DEVICE [BAUD]",
            Self::NetworkSerial => "Network Serial · HOST PORT [BAUD|adopt]",
            Self::RawTcp => "Raw TCP · HOST PORT",
        }
    }

    pub(super) fn parse(self, text: &str) -> Result<Endpoint, String> {
        let prefix = match self {
            Self::Telnet => "telnet",
            Self::Serial => "serial",
            Self::NetworkSerial => "rfc2217",
            Self::RawTcp => "raw-tcp",
        };
        Endpoint::parse(&format!("{prefix} {text}"))
    }
}

struct Choice {
    icon: &'static str,
    label: &'static str,
    description: &'static str,
    command: Cmd,
}

fn choices(sandbox: bool) -> &'static [Choice] {
    const ALL: &[Choice] = &[
        Choice {
            icon: "terminal",
            label: "Local Shell",
            description: "Open a local terminal session",
            command: Cmd::Act(Action::Add),
        },
        Choice {
            icon: "connect",
            label: "SSH",
            description: "Connect to a remote shell over SSH",
            command: Cmd::Ssh,
        },
        Choice {
            icon: "globe",
            label: "Telnet",
            description: "Open a TCP terminal session",
            command: Cmd::Target(Protocol::Telnet),
        },
        Choice {
            icon: "plug",
            label: "Serial",
            description: "Enumerate and connect to a serial device",
            command: Cmd::Target(Protocol::Serial),
        },
        Choice {
            icon: "antenna",
            label: "Network Serial",
            description: "Reach a serial port on a device server (RFC 2217)",
            command: Cmd::Target(Protocol::NetworkSerial),
        },
        Choice {
            icon: "bolt",
            label: "Raw TCP",
            description: "Open a bare byte pipe to a host and port",
            command: Cmd::Target(Protocol::RawTcp),
        },
    ];
    if sandbox { &ALL[1..] } else { ALL }
}

mod history;
pub(super) mod quick;
pub(super) use history::History;
use history::Recent;
pub(super) use quick::SshDraft;

#[derive(Clone)]
enum Pick {
    Command(Cmd),
    Ssh(SshDraft),
    Direct(Endpoint),
}

struct Row {
    name: String,
    detail: String,
    icon: &'static str,
    action: Pick,
}

impl Row {
    fn bookmark(e: &bookmarks::Entry<'_>, lang: Language) -> Self {
        let name = if e.name.is_empty() {
            e.detail.clone()
        } else {
            e.name.to_owned()
        };
        let detail = if name == e.detail {
            lang.tr("Bookmark").to_owned()
        } else {
            e.detail.clone()
        };
        Self {
            name,
            detail,
            icon: "bookmarks",
            action: Pick::Command(Cmd::Open(e.index)),
        }
    }
    fn direct(ep: Endpoint, lang: Language) -> Self {
        let (name, icon) = match ep {
            Endpoint::Local => ("Local Shell", "terminal"),
            Endpoint::Tcp(..) => ("Raw TCP", "bolt"),
            Endpoint::Telnet(..) => ("Telnet", "globe"),
            Endpoint::Rfc(..) => ("Network Serial", "antenna"),
            Endpoint::Serial(..) => ("Serial", "plug"),
            Endpoint::Ssh(..) => ("SSH", "connect"),
            Endpoint::Inactive(_) => unreachable!(),
        };
        let detail = if ep == Endpoint::Local {
            String::new()
        } else {
            ep.title()
        };
        Self {
            name: lang.tr(name).into(),
            detail,
            icon,
            action: Pick::Direct(ep),
        }
    }
}

#[derive(Default)]
struct Results {
    rows: Vec<Row>,
    recent: bool,
    error: Option<String>,
}

fn results(
    text: &str,
    books: &[Value],
    history: &History,
    lang: Language,
    sandbox: bool,
) -> Results {
    let text = text.trim();
    let mut entries = bookmarks::entries(books, text, lang);
    entries.retain(|e| !sandbox || books[e.index]["protocol"] != "local");
    let mut found = Results::default();
    if text.is_empty() {
        for item in &history.items {
            match item {
                Recent::Bookmark(id) => {
                    if let Some(e) = entries.iter().find(|e| books[e.index]["id"] == *id) {
                        found.rows.push(Row::bookmark(e, lang));
                    }
                }
                Recent::Direct(ep) if !sandbox || *ep != Endpoint::Local => {
                    found.rows.push(Row::direct(ep.clone(), lang))
                }
                _ => {}
            }
        }
        found.recent = !found.rows.is_empty();
        if !found.recent {
            entries.sort_by_key(|e| books[e.index]["pinned"] != true);
            found
                .rows
                .extend(entries.iter().take(6).map(|e| Row::bookmark(e, lang)));
        }
        return found;
    }
    let query = text.to_lowercase();
    entries.sort_by_key(|e| {
        (
            e.name.to_lowercase() != query,
            books[e.index]["pinned"] != true,
        )
    });
    found
        .rows
        .extend(entries.iter().map(|e| Row::bookmark(e, lang)));
    let direct = match quick::parse(text) {
        Ok(Pick::Ssh(draft)) => Some(Row {
            name: lang.tr("SSH connection").into(),
            detail: draft.label(),
            icon: "connect",
            action: Pick::Ssh(draft),
        }),
        Ok(Pick::Direct(ep)) => Some(Row::direct(ep, lang)),
        Ok(Pick::Command(cmd)) => {
            let local = matches!(cmd, Cmd::Act(Action::Add));
            if local && sandbox {
                None
            } else {
                Some(Row {
                    name: lang
                        .tr(if local { "Local Shell" } else { "SSH" })
                        .to_owned(),
                    detail: String::new(),
                    icon: if local { "terminal" } else { "connect" },
                    action: Pick::Command(cmd),
                })
            }
        }
        Err(err) => {
            found.error = Some(lang.tr(&err).to_owned());
            None
        }
    };
    if let Some(row) = direct {
        // A complete command takes precedence. Partial bookmark names remain
        // searchable, including single-word names that are also valid hosts.
        let explicit = text.contains(char::is_whitespace)
            || text.contains(['@', ':'])
            || text.parse::<std::net::IpAddr>().is_ok()
            || text == "local";
        if explicit || found.rows.is_empty() {
            found.rows.insert(0, row)
        } else {
            found.rows.push(row)
        }
    }
    found
}

mod commands;

pub(super) struct Picker {
    placement: Placement,
    commands: Option<Vec<commands::Command>>,
    field: Entity<Field>,
    query: String,
    restore: Option<FocusHandle>,
    selected: Option<usize>,
    scroll: ScrollHandle,
    results: Results,
    _observe: gpui::Subscription,
}

impl Desktop {
    // Key events can be batched before GPUI delivers the field notification.
    // Refresh only on actual edits so cursor movement preserves the selection.
    fn refresh_picker(&mut self, cx: &mut Context<Self>) {
        let Some(p) = &self.ui.picker else { return };
        let query = p.field.read(cx).text.trim();
        if p.query == query {
            return;
        }
        let results = if let Some(commands) = &p.commands {
            commands::filter(
                commands,
                query,
                Language::from_settings(&self.ui.profile.settings),
            )
        } else {
            self.picker_results(query)
        };
        if let Some(p) = &mut self.ui.picker {
            p.query = query.to_owned();
            p.selected = ((!query.is_empty() || p.commands.is_some()) && !results.rows.is_empty())
                .then_some(0);
            p.results = results;
            p.scroll.set_offset(Default::default());
            cx.notify();
        }
    }

    fn picker_results(&self, query: &str) -> Results {
        results(
            query,
            &self.ui.profile.bookmarks,
            &self.ui.recent,
            Language::from_settings(&self.ui.profile.settings),
            MAC_SANDBOX,
        )
    }

    pub(super) fn open_picker(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.open_search(false, Placement::NewTab, w, cx)
    }
    pub(super) fn open_palette(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.open_search(true, Placement::NewTab, w, cx)
    }
    pub(super) fn open_split_picker(&mut self, edge: Edge, w: &mut Window, cx: &mut Context<Self>) {
        let placement = Placement::Split(self.tabs.focused().entity_id(), edge);
        self.open_search(false, placement, w, cx)
    }

    fn open_search(
        &mut self,
        palette: bool,
        placement: Placement,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.ui.picker.is_some() || self.ui.ssh_dialog_open() || self.ui.input.dialog.is_some() {
            return;
        }
        let restore = w.focused(cx);
        let lang = Language::from_settings(&self.ui.profile.settings);
        let field = cx.new(|cx| {
            let mut f = Field::new(String::new(), cx);
            f.placeholder = Some(
                lang.tr(if palette {
                    "Search commands, tools or cloud actions"
                } else {
                    "Address, user@host or search bookmarks"
                })
                .into(),
            );
            f
        });
        let observe = cx.observe(&field, |d, _, cx| d.refresh_picker(cx));
        field.read(cx).focus.focus(w);
        let commands = palette.then(|| commands::catalog(lang, self.tabs.focused().read(cx)));
        let results = if let Some(list) = &commands {
            commands::filter(list, "", lang)
        } else {
            self.picker_results("")
        };
        self.ui.picker = Some(Picker {
            placement,
            commands,
            field,
            query: String::new(),
            restore,
            selected: palette.then_some(0),
            scroll: ScrollHandle::new(),
            results,
            _observe: observe,
        });
        cx.notify();
    }

    fn dismiss_picker(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(focus) = self.ui.picker.take().and_then(|p| p.restore) {
            focus.focus(w);
        } else {
            self.tabs.focused().read(cx).focus.focus(w);
        }
        cx.notify();
    }

    fn choose_session(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.ui.picker else { return };
        if p.field.read(cx).composing() {
            return;
        }
        let options = if p.commands.is_none() && p.query.is_empty() {
            choices(MAC_SANDBOX)
        } else {
            &[]
        };
        let action = if let Some(c) = options.get(index) {
            Pick::Command(c.command)
        } else if let Some(row) = p.results.rows.get(index - options.len()) {
            row.action.clone()
        } else {
            return;
        };
        self.launch_pick(action, p.placement, w, cx);
    }

    fn launch_pick(
        &mut self,
        action: Pick,
        placement: Placement,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_picker(w, cx);
        let result = match action {
            Pick::Direct(ep) => self.connect(ep, placement, w, cx),
            #[cfg(feature = "ssh")]
            Pick::Ssh(draft) => return self.open_ssh(Some(draft), placement, w, cx),
            #[cfg(not(feature = "ssh"))]
            Pick::Ssh(_) => return self.command(Cmd::Ssh, w, cx),
            Pick::Command(cmd) if placement == Placement::NewTab => {
                return self.command(cmd, w, cx);
            }
            Pick::Command(Cmd::Act(Action::Add)) => self.connect(Endpoint::Local, placement, w, cx),
            Pick::Command(Cmd::Open(i)) => self.connect_bookmark(i, placement, w, cx),
            Pick::Command(Cmd::Target(protocol)) => {
                return self.prompt_target(protocol, placement, w, cx);
            }
            #[cfg(feature = "ssh")]
            Pick::Command(Cmd::Ssh) => return self.open_ssh(None, placement, w, cx),
            Pick::Command(cmd) => return self.command(cmd, w, cx),
        };
        if let Err(e) = result {
            self.ui.message = e;
        }
        cx.notify();
    }

    pub(super) fn picker_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.refresh_picker(cx);
        let Some(p) = &mut self.ui.picker else {
            return false;
        };
        if p.field.read(cx).composing() {
            return false;
        }
        let k = &e.keystroke;
        let tiles = if p.commands.is_none() && p.query.is_empty() {
            choices(MAC_SANDBOX).len()
        } else {
            0
        };
        let count = tiles + p.results.rows.len();
        let m = k.modifiers;
        let local_shortcut = (cfg!(target_os = "macos") && m.platform && !m.shift && !m.control)
            || (m.control && m.shift && !m.platform);
        match k.key.as_str() {
            "t" if !MAC_SANDBOX && !m.alt && local_shortcut => {
                if !e.is_held {
                    let placement = p.placement;
                    self.launch_pick(Pick::Command(Cmd::Act(Action::Add)), placement, w, cx);
                }
            }
            "escape" => self.dismiss_picker(w, cx),
            "enter" => {
                if !e.is_held
                    && let Some(i) = p.selected
                {
                    self.choose_session(i, w, cx);
                }
            }
            "up" | "down" | "tab" => {
                if count > 0 {
                    let back = k.key == "up" || k.key == "tab" && k.modifiers.shift;
                    let i = if back {
                        (p.selected.unwrap_or(0) + count - 1) % count
                    } else {
                        p.selected.map_or(0, |i| (i + 1) % count)
                    };
                    p.selected = Some(i);
                    let item = if i < tiles {
                        i / 3
                    } else if tiles > 0 {
                        tiles.div_ceil(3) + 1 + i - tiles
                    } else {
                        i
                    };
                    p.scroll.scroll_to_item(item);
                    cx.notify();
                }
            }
            _ => return k.modifiers.control || k.modifiers.platform,
        }
        true
    }
    pub(super) fn session_dialog(&self, p: &Picker, w: &Window, cx: &Context<Self>) -> gpui::Div {
        let lang = Language::from_settings(&self.ui.profile.settings);
        let (bg, card, fg, muted, accent, line, tint, input) = if self.ui.profile.light() {
            (
                0xf6f9fc, 0xffffff, 0x223242, 0x526474, 0x006957, 0xd6dfe6, 0xd9f2eb, 0xffffff,
            )
        } else {
            (
                0x181f27, 0x202933, 0xe2eaf2, 0xa6b6c5, 0x77dfc6, 0x33404c, 0x20463e, 0x10161c,
            )
        };
        let mut viewport = w.viewport_size();
        viewport.height -= titlebar::inset(w);
        let width = (viewport.width - px(28.)).min(px(532.));
        let tiny = viewport.height < px(365.);
        let compact = width < px(470.);
        // Keep the dialog below the macOS traffic lights on short windows.
        let margin = if cfg!(target_os = "macos") {
            px(44.)
        } else {
            px(10.)
        };
        let top = ((viewport.height - px(530.)) / 2.).max(margin);
        let idle = p.commands.is_none() && p.query.is_empty();
        let options = if idle { choices(MAC_SANDBOX) } else { &[] };
        let icon = |name: &'static str, sz: f32, color: u32| {
            svg()
                .path(name)
                .flex_none()
                .size(px(sz))
                .text_color(rgb(color))
        };
        let row = || div().flex().items_center().flex_none();
        let label = |text: &'static str| {
            div()
                .text_size(px(12.))
                .text_color(rgb(muted))
                .child(lang.tr(text))
        };
        let mut list = div()
            .id("session-options")
            .min_h_0()
            .max_h((viewport.height - margin - px(if tiny { 129. } else { 168. })).min(px(370.)))
            .overflow_y_scroll()
            .track_scroll(&p.scroll);
        for (j, cards) in options.chunks(3).enumerate() {
            let mut grid = row().gap_2().pb_2();
            for (column, c) in cards.iter().enumerate() {
                let i = j * 3 + column;
                let active = p.selected == Some(i);
                let help = lang.tr(c.description);
                grid = grid.child(
                    div()
                        .id(("protocol", i))
                        .flex_1()
                        .min_w_0()
                        .h(px(if tiny { 40. } else { 52. }))
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(if compact { 4. } else { 8. }))
                        .cursor_pointer()
                        .rounded(px(8.))
                        .bg(rgb(if active { tint } else { card }))
                        .border_1()
                        .border_color(rgb(if active { accent } else { line }))
                        .hover(move |s| s.border_color(rgb(accent)).bg(rgb(tint)))
                        .child(icon(c.icon, if compact { 16. } else { 19. }, accent))
                        .child(
                            div()
                                .text_size(px(if compact { 12. } else { 13. }))
                                .font_weight(FontWeight::MEDIUM)
                                .whitespace_nowrap()
                                .child(lang.tr(c.label)),
                        )
                        .tooltip(move |_, cx| {
                            cx.new(|_| super::titlebar::Hint(help.into(), card, fg))
                                .into()
                        })
                        .on_click(cx.listener(move |d, _, w, cx| d.choose_session(i, w, cx))),
                );
            }
            for _ in cards.len()..3 {
                grid = grid.child(div().flex_1());
            }
            list = list.child(grid);
        }
        if idle && !p.results.rows.is_empty() {
            list = list.child(
                row()
                    .h(px(32.))
                    .justify_between()
                    .px_1()
                    .child(label(if p.results.recent {
                        "Recent connections"
                    } else {
                        "Bookmarks"
                    }))
                    .when(p.results.recent, |r| {
                        r.child(
                            label("Clear")
                                .id("clear-recent")
                                .cursor_pointer()
                                .hover(move |s| s.text_color(rgb(accent)))
                                .on_click(cx.listener(|d, _, _, cx| {
                                    d.ui.recent.items.clear();
                                    if let Err(e) = d.ui.recent.save() {
                                        d.ui.message = e;
                                    }
                                    let results = d.picker_results("");
                                    if let Some(p) = &mut d.ui.picker {
                                        p.results = results;
                                        p.selected = None;
                                        p.scroll.set_offset(Default::default());
                                    }
                                    cx.notify();
                                })),
                        )
                    }),
            );
        }
        if !idle && p.results.rows.is_empty() {
            list = list.child(
                div().px_2().py_3().text_color(rgb(muted)).child(
                    p.results
                        .error
                        .clone()
                        .unwrap_or_else(|| lang.tr("No matching bookmarks").into()),
                ),
            );
        }
        for (index, item) in p.results.rows.iter().enumerate() {
            let i = index + options.len();
            let active = p.selected == Some(i);
            list = list.child(
                row()
                    .id(("session-result", i))
                    .h(px(36.))
                    .px_2()
                    .gap_2()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .when(active, |r| r.bg(rgb(tint)))
                    .hover(move |s| s.bg(rgb(card)))
                    .child(icon(item.icon, 16., if active { accent } else { muted }))
                    .child(
                        div()
                            .min_w_0()
                            .max_w(width * 0.48)
                            .truncate()
                            .child(item.name.clone()),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_right()
                            .text_size(px(12.))
                            .text_color(rgb(muted))
                            .child(item.detail.clone()),
                    )
                    .when(active, |r| r.child(icon("return", 15., accent)))
                    .on_click(cx.listener(move |d, _, w, cx| d.choose_session(i, w, cx))),
            );
        }
        let header = row()
            .justify_between()
            .mb_3()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(16.))
                    .child(match p.placement {
                        Placement::Split(_, edge) => format!(
                            "{} · {}",
                            lang.tr("New Session"),
                            lang.tr(if edge == Edge::Right {
                                "Split →"
                            } else {
                                "Split ↓"
                            })
                        ),
                        _ if p.commands.is_some() => lang.tr("Command palette").to_owned(),
                        _ => lang.tr("New Session").to_owned(),
                    }),
            )
            .child(
                row()
                    .id("close-picker")
                    .size(px(24.))
                    .justify_center()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(line)))
                    .child(icon("close", 16., muted))
                    .on_click(cx.listener(|d, _, w, cx| d.dismiss_picker(w, cx))),
            );
        let search = row()
            .h(px(40.))
            .px_3()
            .mb_3()
            .gap_2()
            .bg(rgb(input))
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(accent))
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|d, _, w, cx| {
                    if let Some(p) = &d.ui.picker {
                        p.field.read(cx).focus.focus(w);
                    }
                }),
            )
            .child(icon("find", 17., accent))
            .child(div().min_w_0().flex_1().child(p.field.clone()));
        let footer = row()
            .justify_between()
            .border_t_1()
            .border_color(rgb(line))
            .mt_2()
            .pt_2()
            .child(label("↑ ↓ Select    ↵ Open    Esc Cancel"))
            .when(
                p.commands.is_none() && cfg!(target_os = "macos") && !MAC_SANDBOX,
                |r| r.child(label("⌘ T  Local shell")),
            );
        let dialog = div()
            .id("new-session")
            .occlude()
            .flex()
            .flex_col()
            .w(width)
            .p(px(16.))
            .bg(rgb(bg))
            .border_1()
            .border_color(rgb(line))
            .rounded(px(14.))
            .shadow_lg()
            .text_color(rgb(fg))
            .text_size(px(13.))
            .child(header)
            .child(search)
            .child(list)
            .when(!tiny, |r| r.child(footer));
        div()
            .absolute()
            .inset_0()
            .flex()
            .justify_center()
            .items_start()
            .pt(top)
            .child(
                div()
                    .id("session-backdrop")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .bg(rgba(0x00000075))
                    .on_click(cx.listener(|d, _, w, cx| d.dismiss_picker(w, cx))),
            )
            .child(dialog)
    }

    pub(super) fn prompt_target(
        &mut self,
        protocol: Protocol,
        placement: Placement,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prompt(
            Form::Target(protocol, Vec::new(), placement),
            String::new(),
            w,
            cx,
        );
        if protocol != Protocol::Serial {
            return;
        }
        let Some((_, field)) = &self.ui.form else {
            return;
        };
        let request = field.downgrade();
        cx.spawn(async move |view, cx| {
            let ports = cx
                .background_executor()
                .spawn(async {
                    serialport::available_ports()
                        .unwrap_or_default()
                        .into_iter()
                        .map(|p| p.port_name)
                        .collect()
                })
                .await;
            let _ = view.update(cx, |d, cx| {
                if let Some((Form::Target(Protocol::Serial, names, _), field)) = &mut d.ui.form
                    && field.downgrade() == request
                {
                    *names = ports;
                    cx.notify();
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
    fn split_connections_keep_the_target_and_do_not_change_future_placement() {
        for edge in [Edge::Right, Edge::Bottom] {
            let mut tabs = Workspace::new('A');
            tabs.add('B');
            tabs.active = 0;
            Placement::Split(1u64.into(), edge).install(&mut tabs, 'C', false);
            assert_eq!(tabs.tabs.len(), 2);
            assert_eq!(tabs.current().panes, ['A', 'C']);
            assert_eq!(*tabs.focused(), 'C');
            assert_eq!(
                tabs.current().tree.geometry().1[0].vertical,
                edge == Edge::Right
            );
            Placement::Replace.install(&mut tabs, 'D', false);
            assert_eq!(tabs.current().panes, ['A', 'D']);
            Placement::NewTab.install(&mut tabs, 'E', false);
            assert_eq!(tabs.tabs.len(), 3);
            assert_eq!(tabs.tabs[1].panes, ['B']);
            assert_eq!(tabs.current().panes, ['E']);
        }
    }

    #[test]
    fn sandbox_placeholder_replacement_is_limited_to_normal_opens() {
        let mut tabs = Workspace::new('A');
        Placement::Split(1u64.into(), Edge::Bottom).install(&mut tabs, 'B', true);
        assert_eq!(tabs.current().panes, ['A', 'B']);
        Placement::NewTab.install(&mut tabs, 'C', true);
        assert_eq!(tabs.current().panes, ['A', 'C']);
    }

    #[test]
    fn picker_matches_legacy_order_and_shell_availability() {
        let labels = |sandbox| choices(sandbox).iter().map(|c| c.label).collect::<Vec<_>>();
        let expected = [
            "Local Shell",
            "SSH",
            "Telnet",
            "Serial",
            "Network Serial",
            "Raw TCP",
        ];
        assert_eq!(labels(false), expected);
        assert_eq!(labels(true), expected[1..]);
        assert!(matches!(choices(false)[0].command, Cmd::Act(Action::Add)));
        assert!(matches!(choices(true)[0].command, Cmd::Ssh));
    }

    #[test]
    fn search_keeps_bookmark_indices_and_explicit_destinations() {
        let books = [
            json!({"protocol":"local","name":"开发本地","pinned":true}),
            json!({"protocol":"ssh","name":"开发","host":"build.test","user":"alice","group":"Team"}),
        ];
        let search = |text| results(text, &books, &History::default(), Language::Chinese, false);
        for q in ["开发", "TEAM", "build.test"] {
            assert!(matches!(
                search(q).rows[0].action,
                Pick::Command(Cmd::Open(1))
            ));
        }
        assert!(matches!(
            search("alice@build.test:22").rows[0].action,
            Pick::Ssh(_)
        ));
        assert!(matches!(
            search("local").rows[0].action,
            Pick::Command(Cmd::Act(Action::Add))
        ));
        assert!(
            results(
                "local",
                &books,
                &History::default(),
                Language::English,
                true
            )
            .rows
            .is_empty()
        );
    }

    #[test]
    fn recent_bookmarks_follow_edits_and_skip_missing_or_unavailable_targets() {
        let mut history = History::default();
        history.items.extend([
            Recent::Bookmark("gone".into()),
            Recent::Direct(Endpoint::Local),
            Recent::Bookmark("current".into()),
        ]);
        let books = [
            json!({"id":"local","protocol":"local","name":"Shell","pinned":true}),
            json!({"id":"current","protocol":"ssh","name":"Renamed","host":"new.test","user":"bob"}),
        ];
        let hits = results("", &books, &history, Language::English, true);
        assert!(hits.recent);
        assert_eq!(hits.rows.len(), 1);
        assert_eq!(hits.rows[0].name, "Renamed");
        assert_eq!(hits.rows[0].detail, "bob@new.test:22");
        assert!(matches!(hits.rows[0].action, Pick::Command(Cmd::Open(1))));
        let fallback = results("", &books, &History::default(), Language::English, false);
        assert!(!fallback.recent);
        assert_eq!(fallback.rows[0].name, "Shell");
    }

    #[test]
    fn selected_protocol_is_applied_only_on_submit() {
        for (choice, input, protocol) in [
            (2, "example.org 23", "telnet"),
            (3, "COM1 115200", "serial"),
            (4, "example.org 2217 adopt", "rfc2217"),
            (5, "example.org 1234", "raw-tcp"),
        ] {
            let Cmd::Target(kind) = choices(false)[choice].command else {
                panic!("wrong action")
            };
            assert_eq!(kind.parse(input).unwrap().session()["protocol"], protocol);
        }
    }
}
