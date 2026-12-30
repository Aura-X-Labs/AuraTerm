//! A draft lives only while the dialog is open. Route and LoginInput are
//! deliberately constructed separately so bookmarks never contain secrets.
use super::*;
use auraterm_native::{
    ssh::{LoginInput, probe_fingerprint},
    transport::route::{Auth, Host},
};
use gpui::{FontWeight, ScrollHandle, rgba, svg};
use zeroize::Zeroizing;

mod config;

struct Node {
    host: Entity<Field>,
    port: Entity<Field>,
    user: Entity<Field>,
    pin: Entity<Field>,
    method: Auth,
    password: Entity<Field>,
    key: Option<PathBuf>,
    passphrase: Entity<Field>,
}

fn field(value: &str, hint: &str, secret: bool, cx: &mut App) -> Entity<Field> {
    cx.new(|cx| {
        let mut f = Field::new(value.into(), cx);
        f.secret = secret;
        f.placeholder = Some(hint.into());
        f
    })
}

fn address(name: &str, port: &str) -> Result<(String, u16), &'static str> {
    let name = name.trim();
    if name.is_empty() || name.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("Enter a hostname or IP address");
    }
    let port = port
        .trim()
        .parse::<u16>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or("Invalid SSH port")?;
    Ok((name.to_owned(), port))
}

impl Node {
    fn new(lang: Language, cx: &mut App) -> Self {
        Self {
            host: field("", "server.example.com", false, cx),
            port: field("22", "22", false, cx),
            user: field("", lang.tr("Username"), false, cx),
            pin: field("", "SHA256:…", false, cx),
            method: Auth::Password,
            password: field("", lang.tr("Ask on connection if empty"), true, cx),
            key: None,
            passphrase: field("", lang.tr("Optional"), true, cx),
        }
    }

    fn address(&self, cx: &App) -> Result<(String, u16), &'static str> {
        address(&self.host.read(cx).text, &self.port.read(cx).text)
    }

    fn metadata(&self, cx: &App) -> Result<Host, &'static str> {
        let (host, port) = self.address(cx)?;
        let user = self.user.read(cx).text.trim();
        if user.is_empty() {
            return Err("Enter a username");
        }
        let pin = self.pin.read(cx).text.trim();
        if pin.is_empty() {
            return Err("Enter the verified SHA256 host fingerprint");
        }
        if !valid_pin(pin) {
            return Err("Invalid SSH host fingerprint");
        }
        Ok(Host {
            host,
            port,
            user: user.into(),
            auth_type: self.method,
            host_fingerprint: pin.into(),
        })
    }

    fn uses_key(&self) -> bool {
        matches!(self.method, Auth::Key | Auth::KeyPassword)
    }
    fn uses_password(&self) -> bool {
        matches!(self.method, Auth::Password | Auth::KeyPassword)
    }

    fn take_login(&mut self, cx: &mut App) -> LoginInput {
        let mut take = |field: &Entity<Field>| {
            field.update(cx, |f, _| {
                (!f.text.is_empty()).then(|| Zeroizing::new(f.take_text()))
            })
        };
        let mut input = LoginInput::default();
        if self.uses_password() {
            input.password = take(&self.password);
        }
        if self.uses_key() {
            input.key_file = self.key.take();
            input.passphrase = take(&self.passphrase);
        }
        input
    }
}

struct Probe {
    address: (String, u16),
    result: Option<Result<String, String>>,
}

pub(super) struct SshDialog {
    placement: Placement,
    // Index zero is the destination. Other entries are hops in travel order.
    nodes: Vec<Node>,
    config: config::Config,
    forward_agent: bool,
    _observe_host: gpui::Subscription,
    active: usize,
    automatic: bool,
    bookmark: bool,
    #[cfg(feature = "workflows")]
    remember: bool,
    #[cfg(feature = "workflows")]
    can_remember: bool,
    name: Entity<Field>,
    #[cfg(feature = "workflows")]
    log: bool,
    error: Option<&'static str>,
    probe: Option<Probe>,
    scroll: ScrollHandle,
}

#[derive(Clone, Copy)]
enum Edit {
    Cancel,
    Connect,
    Test,
    Verify,
    Browse,
    Method(Auth),
    Config(usize),
    ForwardAgent,
    Auto,
    Bookmark,
    #[cfg(feature = "workflows")]
    Remember,
    #[cfg(feature = "workflows")]
    Log,
    Jump(usize),
    Add,
    Remove,
}

impl Desktop {
    pub(super) fn open_ssh(
        &mut self,
        draft: Option<new_session::SshDraft>,
        placement: Placement,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reset_input(w, cx);
        let lang = Language::from_settings(&self.ui.profile.settings);
        let target = Node::new(lang, cx);
        let focus = if let Some(draft) = draft {
            target.host.update(cx, |f, cx| f.replace(draft.host, cx));
            target
                .port
                .update(cx, |f, cx| f.replace(draft.port.to_string(), cx));
            target.user.update(cx, |f, cx| f.replace(draft.user, cx));
            if target.user.read(cx).text.is_empty() {
                &target.user
            } else {
                &target.pin
            }
        } else {
            &target.host
        };
        focus.read(cx).focus.focus(w);
        let request = target.host.downgrade();
        cx.spawn(async move |view, cx| {
            let config = cx
                .background_executor()
                .spawn(async { config::Config::load() })
                .await;
            let _ = view.update(cx, |d, cx| {
                if let Some(dialog) = &mut d.ui.ssh_dialog
                    && dialog.nodes[0].host.downgrade() == request
                {
                    dialog.config = config;
                    cx.notify();
                }
            });
        })
        .detach();
        self.ui.ssh_dialog = Some(SshDialog {
            placement,
            config: config::Config::default(),
            forward_agent: false,
            _observe_host: cx.observe(&target.host, |_, _, cx| cx.notify()),
            nodes: vec![target],
            active: 0,
            automatic: false,
            bookmark: false,
            #[cfg(feature = "workflows")]
            remember: false,
            #[cfg(feature = "workflows")]
            can_remember: self.ui.path.is_some() && !self.ui.imported,
            name: field("", lang.tr("Use session title"), false, cx),
            #[cfg(feature = "workflows")]
            log: false,
            error: None,
            probe: None,
            scroll: ScrollHandle::new(),
        });
    }

    pub(super) fn ssh_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        match e.keystroke.key.as_str() {
            "escape" => self.edit_ssh(Edit::Cancel, w, cx),
            "enter" if !e.is_held => self.edit_ssh(Edit::Connect, w, cx),
            "tab" => {
                let Some(dialog) = self.ui.ssh_dialog.as_ref() else {
                    return;
                };
                let node = &dialog.nodes[dialog.active];
                let mut fields = vec![&node.host, &node.port, &node.user];
                if node.uses_key() {
                    fields.push(&node.passphrase);
                }
                if node.uses_password() {
                    fields.push(&node.password);
                }
                fields.push(&node.pin);
                if dialog.bookmark {
                    fields.push(&dialog.name);
                }
                let current = fields
                    .iter()
                    .position(|f| f.read(cx).focus.is_focused(w))
                    .unwrap_or(0);
                let n = fields.len();
                let next = (current
                    + if e.keystroke.modifiers.shift {
                        n - 1
                    } else {
                        1
                    })
                    % n;
                fields[next].read(cx).focus.focus(w);
                dialog.reveal(fields[next]);
                cx.notify();
            }
            _ => {}
        }
    }

    fn edit_ssh(&mut self, edit: Edit, w: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.ui.ssh_dialog else {
            return;
        };
        let lang = Language::from_settings(&self.ui.profile.settings);
        dialog.error = None;
        cx.notify();
        let index = dialog.active;
        let node = &mut dialog.nodes[index];
        match edit {
            Edit::Cancel => self.reset_input(w, cx),
            Edit::Auto => dialog.automatic = !dialog.automatic,
            Edit::ForwardAgent => dialog.forward_agent = !dialog.forward_agent,
            Edit::Config(i) => {
                let Some(alias) = dialog.config.aliases.get(i) else {
                    return;
                };
                let targets = match dialog.config.route(alias) {
                    Ok(targets) => targets,
                    Err(e) => {
                        dialog.error = Some(e);
                        return;
                    }
                };
                let mut nodes = Vec::new();
                for target in targets {
                    let mut node = Node::new(lang, cx);
                    node.host.update(cx, |f, cx| f.replace(target.host, cx));
                    node.user.update(cx, |f, cx| f.replace(target.user, cx));
                    node.port
                        .update(cx, |f, cx| f.replace(target.port.to_string(), cx));
                    node.key = target.key;
                    node.method = if node.key.is_some() {
                        Auth::Key
                    } else {
                        Auth::Agent
                    };
                    nodes.push(node);
                }
                dialog.nodes = nodes;
                dialog._observe_host = cx.observe(&dialog.nodes[0].host, |_, _, cx| cx.notify());
                dialog.active = 0;
                dialog.probe = None;
                dialog.forward_agent = false;
                let target = &dialog.nodes[0];
                (if target.user.read(cx).text.is_empty() {
                    &target.user
                } else {
                    &target.pin
                })
                .read(cx)
                .focus
                .focus(w);
            }
            #[cfg(feature = "workflows")]
            Edit::Log => dialog.log = !dialog.log,
            #[cfg(feature = "workflows")]
            Edit::Remember => {
                dialog.remember = !dialog.remember;
                if dialog.remember {
                    dialog.bookmark = true;
                    dialog.scroll.scroll_to_bottom();
                }
            }
            Edit::Bookmark => {
                dialog.bookmark = !dialog.bookmark;
                if dialog.bookmark {
                    dialog.name.read(cx).focus.focus(w);
                    dialog.scroll.scroll_to_bottom();
                } else {
                    #[cfg(feature = "workflows")]
                    {
                        dialog.remember = false;
                    }
                    node.host.read(cx).focus.focus(w);
                    dialog.scroll.scroll_to_item(0);
                }
            }
            Edit::Method(method) => {
                node.method = method;
                let focus = if node.uses_key() {
                    &node.passphrase
                } else if node.uses_password() {
                    &node.password
                } else {
                    &node.pin
                };
                focus.read(cx).focus.focus(w);
            }
            Edit::Browse => {
                let request = node.host.downgrade();
                let files = cx.prompt_for_paths(gpui::PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: false,
                    prompt: Some(lang.tr("Choose SSH key").into()),
                });
                cx.spawn(async move |view, cx| {
                    if let Ok(Ok(Some(mut paths))) = files.await {
                        let _ = view.update(cx, |d, cx| {
                            if let Some(dialog) = &mut d.ui.ssh_dialog
                                && let Some(node) = dialog
                                    .nodes
                                    .iter_mut()
                                    .find(|n| n.host.downgrade() == request)
                            {
                                node.key = paths.pop();
                                cx.notify();
                            }
                        });
                    }
                })
                .detach();
            }
            Edit::Add | Edit::Jump(_) | Edit::Remove => {
                dialog.active = match edit {
                    Edit::Add if dialog.nodes.len() <= 8 => {
                        dialog.nodes.push(Node::new(lang, cx));
                        dialog.nodes.len() - 1
                    }
                    Edit::Jump(i) if i < dialog.nodes.len() => i,
                    Edit::Remove if index > 0 => {
                        dialog.nodes.remove(index);
                        index - 1
                    }
                    _ => return,
                };
                dialog.probe = None;
                dialog.nodes[dialog.active].host.read(cx).focus.focus(w);
                dialog.scroll.scroll_to_item(0);
            }
            Edit::Test => {
                let address = match node.address(cx) {
                    Ok(a) => a,
                    Err(error) => {
                        dialog.error = Some(error);
                        return;
                    }
                };
                if dialog
                    .probe
                    .as_ref()
                    .is_some_and(|p| p.address == address && p.result.is_none())
                {
                    return;
                }
                let request = node.host.downgrade();
                dialog.probe = Some(Probe {
                    address: address.clone(),
                    result: None,
                });
                cx.spawn(async move |view, cx| {
                    let (host, port) = address.clone();
                    let result = match auraterm_native::ssh::runtime() {
                        Ok(rt) => rt
                            .spawn(async move { probe_fingerprint(&host, port).await })
                            .await
                            .unwrap_or_else(|e| Err(e.to_string())),
                        Err(e) => Err(e),
                    };
                    let _ = view.update(cx, |d, cx| {
                        if let Some(dialog) = &mut d.ui.ssh_dialog
                            && dialog.nodes[dialog.active].host.downgrade() == request
                            && let Some(probe) = &mut dialog.probe
                            && probe.address == address
                        {
                            probe.result = Some(result);
                            dialog.scroll.scroll_to_bottom();
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            Edit::Verify => {
                if let Some(Probe {
                    address,
                    result: Some(Ok(pin)),
                }) = &dialog.probe
                    && node.address(cx).as_ref() == Ok(address)
                    && node.pin.read(cx).text.trim().is_empty()
                {
                    node.pin = field(pin, "SHA256:…", false, cx);
                    node.pin.read(cx).focus.focus(w);
                    dialog.probe = None;
                }
            }
            Edit::Connect => self.submit_ssh(w, cx),
        }
    }

    fn submit_ssh(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.ui.ssh_dialog else {
            return;
        };
        let mut hosts = Vec::new();
        for (index, node) in dialog.nodes.iter().enumerate() {
            match node.metadata(cx) {
                Ok(host) => hosts.push(host),
                Err(error) => {
                    if dialog.active != index {
                        dialog.probe = None;
                    }
                    dialog.active = index;
                    dialog.error = Some(error);
                    let f = if error == "Invalid SSH port" {
                        &node.port
                    } else if node.address(cx).is_err() {
                        &node.host
                    } else if node.user.read(cx).text.trim().is_empty() {
                        &node.user
                    } else {
                        &node.pin
                    };
                    f.read(cx).focus.focus(w);
                    dialog.reveal(f);
                    return;
                }
            }
        }
        let route = make_route(hosts, dialog.automatic);
        let endpoint = Endpoint::Ssh(route);
        let name = dialog.bookmark.then(|| {
            let value = dialog.name.read(cx).text.trim();
            if value.is_empty() {
                endpoint.title()
            } else {
                value.to_owned()
            }
        });
        #[cfg(feature = "workflows")]
        let log = dialog.log;
        let mut inputs = dialog
            .nodes
            .iter_mut()
            .map(|n| n.take_login(cx))
            .collect::<Vec<_>>();
        inputs[0].forward_agent = dialog.forward_agent;
        inputs.rotate_left(1);
        let placement = dialog.placement;
        let mut plan = LoginPlan {
            inputs,
            bookmark: None,
            #[cfg(feature = "workflows")]
            remember: dialog.remember && dialog.nodes.iter().any(Node::uses_password),
        };
        let result = (|| -> Result<(), String> {
            if let Some(name) = name {
                self.ui.add_bookmark(&name, &endpoint)?;
                plan.bookmark = self
                    .ui
                    .profile
                    .bookmarks
                    .last()
                    .and_then(|v| v["id"].as_str())
                    .map(str::to_owned);
            }
            let saved = !self.ui.imported && self.ui.path.is_some();
            let added = plan.bookmark.is_some();
            self.connect_with_input(endpoint, placement, plan, w, cx)?;
            if added {
                self.ui.message = if saved {
                    "Bookmark saved"
                } else {
                    "Bookmark added · Save to keep changes"
                }
                .into();
            }
            #[cfg(feature = "workflows")]
            if log && let Some(flow) = auraterm_native::workflows::current() {
                flow.log(&self.tabs.focused().read(cx).session.id, true)?;
            }
            Ok(())
        })();
        if let Err(e) = result {
            self.ui.message = e;
        }
    }
}

fn make_route(mut nodes: Vec<Host>, automatic: bool) -> Route {
    Route {
        target: nodes.remove(0),
        jump_hosts: nodes,
        auto_reconnect: automatic,
    }
}

impl SshDialog {
    // Scroll the containing row into view, including both fields on the port/user row.
    fn reveal(&self, field: &Entity<Field>) {
        let node = &self.nodes[self.active];
        let first = usize::from(self.nodes.len() > 1);
        if field == &self.name {
            self.scroll.scroll_to_bottom();
            return;
        }
        let row = if field == &node.host {
            0
        } else if field == &node.port || field == &node.user {
            1
        } else if field == &node.passphrase {
            4
        } else if field == &node.password {
            3 + 2 * usize::from(node.uses_key())
        } else {
            4 + usize::from(node.uses_key()) + usize::from(node.method == Auth::KeyPassword)
        };
        self.scroll.scroll_to_item(first + row);
    }

    #[cfg(feature = "workflows")]
    pub(super) fn smoke_draft(&self, cx: &App) -> bool {
        let target = &self.nodes[0];
        target.host.read(cx).text == "demo.invalid"
            && target.port.read(cx).text == "2222"
            && target.user.read(cx).text == "alice"
            && target.password.read(cx).text.is_empty()
            && target.pin.read(cx).text.is_empty()
    }

    pub(super) fn smoke_fields(&self, cx: &App) -> bool {
        let target = &self.nodes[0];
        target.host.read(cx).text == "demo.invalid"
            && target.port.read(cx).text == "22"
            && target.user.read(cx).text == "alice"
            && target.password.read(cx).secret
            && target.password.read(cx).text == "form-only"
            && self.error == Some("Enter the verified SHA256 host fingerprint")
    }

    pub(super) fn render(
        &self,
        window: &Window,
        cx: &Context<Desktop>,
        lang: Language,
        light: bool,
    ) -> gpui::Div {
        let (bg, input, fg, muted, accent, tint, line, primary, warning) = if light {
            (
                0xfafcff, 0xffffff, 0x223242, 0x526474, 0x006957, 0xd9f2eb, 0xced8e2, 0xffffff,
                0xb6462e,
            )
        } else {
            (
                0x181f27, 0x10161d, 0xe2eaf2, 0xa6b6c5, 0x77dfc6, 0x20463e, 0x364452, 0x102620,
                0xffac86,
            )
        };
        let node = &self.nodes[self.active];
        let button = |id: &'static str, label: &'static str, edit: Edit, on: bool| {
            div()
                .id(id)
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .h(px(30.))
                .px_2()
                .cursor_pointer()
                .rounded(px(6.))
                .text_size(px(13.))
                .whitespace_nowrap()
                .text_color(rgb(if on { accent } else { fg }))
                .when(on, |s| s.bg(rgb(tint)))
                .hover(move |s| {
                    if matches!(edit, Edit::Connect) {
                        s.opacity(0.85)
                    } else {
                        s.bg(rgb(line))
                    }
                })
                .on_click(cx.listener(move |d, _, w, cx| d.edit_ssh(edit, w, cx)))
                .child(lang.tr(label))
        };
        let toggle = |id, label, edit, enabled| {
            div()
                .flex()
                .items_center()
                .gap_1()
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |d, _, w, cx| d.edit_ssh(edit, w, cx)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(15.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(rgb(if enabled { accent } else { line }))
                        .when(enabled, |s| {
                            s.bg(rgb(accent)).text_color(rgb(primary)).child("✓")
                        }),
                )
                .child(div().id(id).text_size(px(13.)).child(lang.tr(label)))
        };
        let row = || div().flex().items_center().flex_none().gap_2();
        let label = |text: &'static str| {
            div()
                .text_size(px(13.))
                .text_color(rgb(muted))
                .child(lang.tr(text))
        };
        let group = || div().flex().flex_col().flex_none().gap(px(5.));
        let entry = |name: &'static str, field: &Entity<Field>| {
            let handle = field.read(cx).focus.clone();
            let active = handle.is_focused(window);
            group().min_w_0().child(label(name)).child(
                div()
                    .flex()
                    .items_center()
                    .px_3()
                    .h(px(36.))
                    .rounded(px(7.))
                    .border_1()
                    .border_color(rgb(if active { accent } else { line }))
                    .bg(rgb(input))
                    .cursor_text()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |_, _, w, cx| {
                            handle.focus(w);
                            cx.notify();
                        }),
                    )
                    .child(field.clone()),
            )
        };
        let mut body = div()
            .id("ssh-fields")
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .flex()
            .flex_col()
            .gap_3();
        if self.nodes.len() > 1 {
            let mut hops = row().flex_wrap().child(button(
                "destination",
                "Destination",
                Edit::Jump(0),
                self.active == 0,
            ));
            for i in 1..self.nodes.len() {
                hops = hops.child(
                    div()
                        .id(("hop", i))
                        .cursor_pointer()
                        .rounded_md()
                        .px_2()
                        .py_1()
                        .when(i == self.active, |s| {
                            s.bg(rgb(tint)).text_color(rgb(accent))
                        })
                        .hover(move |s| s.bg(rgb(line)))
                        .child(format!("{} {i}", lang.tr("Jump host")))
                        .on_click(cx.listener(move |d, _, w, cx| d.edit_ssh(Edit::Jump(i), w, cx))),
                );
            }
            if self.active > 0 {
                hops = hops.child(
                    button("remove", "Remove", Edit::Remove, false).text_color(rgb(warning)),
                );
            }
            body = body.child(hops);
        }
        body = body.child(entry("Hostname or IP address", &node.host));
        if self.active == 0 && self.nodes.len() == 1 && !self.config.aliases.is_empty() {
            let query = node.host.read(cx).text.trim().to_lowercase();
            let mut choices = row().flex_wrap().child(label("SSH config"));
            let mut show = false;
            for (i, name) in self
                .config
                .aliases
                .iter()
                .enumerate()
                .filter(|(_, s)| s.to_lowercase().starts_with(&query))
                .take(5)
            {
                show = true;
                choices = choices.child(
                    div()
                        .id(("ssh-config", i))
                        .cursor_pointer()
                        .text_color(rgb(accent))
                        .text_xs()
                        .child(name.clone())
                        .on_click(
                            cx.listener(move |d, _, w, cx| d.edit_ssh(Edit::Config(i), w, cx)),
                        ),
                );
            }
            if show {
                body = body.child(choices);
            }
        }
        body = body
            .child(
                row()
                    .child(entry("Port", &node.port).w(px(110.)))
                    .child(entry("Username", &node.user).flex_1()),
            )
            .child(
                group().child(label("Authentication")).child(
                    row()
                        .gap_1()
                        .flex_wrap()
                        .rounded(px(8.))
                        .bg(rgb(input))
                        .p(px(3.))
                        .children(
                            [
                                (Auth::Password, "Password"),
                                (Auth::Key, "Private key"),
                                (Auth::KeyPassword, "Key + password"),
                                (Auth::Mfa, "Interactive"),
                                (Auth::Agent, "SSH Agent"),
                            ]
                            .into_iter()
                            .map(|(method, name)| {
                                button(name, name, Edit::Method(method), node.method == method)
                                    .flex_grow()
                            }),
                        ),
                ),
            );
        if node.uses_key() {
            let name = node
                .key
                .as_deref()
                .and_then(|p| p.file_name())
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| lang.tr("Ask on connection if empty").into());
            body = body
                .child(
                    row()
                        .child(button("key-file", "Choose SSH key", Edit::Browse, true))
                        .child(
                            div()
                                .text_xs()
                                .min_w_0()
                                .truncate()
                                .text_color(rgb(muted))
                                .child(name),
                        ),
                )
                .child(entry("Private key passphrase", &node.passphrase));
        }
        if node.uses_password() {
            body = body.child(entry("Password", &node.password));
        }
        if node.method == Auth::Mfa {
            body = body.child(label("Answer authentication prompts after connecting."));
        }
        if self.active == 0 {
            body = body.child(toggle(
                "agent-forward",
                "Forward agent to trusted destination",
                Edit::ForwardAgent,
                self.forward_agent,
            ));
        }
        body = body.child(entry("Host fingerprint", &node.pin));
        if let Some(probe) = &self.probe
            && node.address(cx).as_ref() == Ok(&probe.address)
        {
            let mut result = group().bg(rgb(input)).rounded_md().p_2().text_xs();
            match &probe.result {
                Some(Ok(pin)) => {
                    let current = node.pin.read(cx).text.trim();
                    result = result.child(div().text_color(rgb(muted)).child(
                        lang.tr("SSH handshake complete · Check the fingerprint independently"),
                    ));
                    result = result.child(div().text_color(rgb(accent)).child(pin.clone()));
                    result = if current.is_empty() {
                        result.child(button(
                            "verify",
                            "Verified · Use fingerprint",
                            Edit::Verify,
                            true,
                        ))
                    } else if current == pin {
                        result.child(lang.tr("Fingerprint matches"))
                    } else {
                        result.child(
                            div()
                                .text_color(rgb(warning))
                                .child(lang.tr("SSH host fingerprint mismatch")),
                        )
                    };
                }
                Some(Err(e)) => {
                    result = result.text_color(rgb(warning)).child(lang.tr(e).to_owned())
                }
                None => result = result.child(lang.tr("Testing…")),
            }
            body = body.child(result);
        }
        let mut settings = row()
            .gap_3()
            .flex_wrap()
            .child(toggle(
                "reconnect",
                "Auto reconnect",
                Edit::Auto,
                self.automatic,
            ))
            .child(toggle(
                "bookmark",
                "Add bookmark",
                Edit::Bookmark,
                self.bookmark,
            ));
        #[cfg(feature = "workflows")]
        if self.can_remember && self.nodes.iter().any(Node::uses_password) {
            settings = settings.child(toggle(
                "remember",
                if self.nodes.len() > 1 {
                    "Remember passwords for all hosts"
                } else {
                    "Remember password"
                },
                Edit::Remember,
                self.remember,
            ));
        }
        #[cfg(feature = "workflows")]
        if auraterm_native::workflows::current().is_some() {
            settings = settings.child(toggle("log", "Session log", Edit::Log, self.log));
        }
        if self.nodes.len() <= 8 {
            settings = settings.child(
                button("add-hop", "Add jump host", Edit::Add, false).text_color(rgb(accent)),
            );
        }
        body = body.child(settings);
        if self.bookmark {
            body = body.child(entry("Bookmark name", &self.name));
        }
        let mut footer = row();
        if self.nodes.len() == 1 || self.active == 1 {
            footer = footer.child(
                button("test", "Test connection", Edit::Test, false).text_color(rgb(accent)),
            );
        }
        footer = footer
            .child(div().flex_1())
            .child(button("cancel", "Cancel", Edit::Cancel, false).px_3())
            .child(
                button("submit", "Connect", Edit::Connect, false)
                    .px_4()
                    .h(px(34.))
                    .bg(rgb(accent))
                    .text_color(rgb(primary))
                    .font_weight(FontWeight::SEMIBOLD),
            );
        let header = row()
            .child(svg().path("connect").size(px(21.)).text_color(rgb(accent)))
            .child(
                div()
                    .text_size(px(17.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(lang.tr("New Session")),
            )
            .child(
                div()
                    .rounded_md()
                    .bg(rgb(tint))
                    .text_color(rgb(accent))
                    .text_xs()
                    .px_2()
                    .py(px(2.))
                    .child("SSH"),
            )
            .child(div().flex_1())
            .child(
                button("close", "", Edit::Cancel, false)
                    .child(svg().path("close").size(px(16.)).text_color(rgb(muted))),
            );
        let mut dialog = div()
            .id("ssh-dialog")
            .occlude()
            .flex()
            .flex_col()
            .w((window.viewport_size().width - px(32.)).min(px(560.)))
            .max_h(window.viewport_size().height - titlebar::inset(window) - px(32.))
            .rounded(px(13.))
            .shadow_lg()
            .border_1()
            .border_color(rgb(line))
            .bg(rgb(bg))
            .text_color(rgb(fg))
            .p(px(20.))
            .gap_3()
            .child(header)
            .child(body);
        if let Some(error) = self.error {
            dialog = dialog.child(
                div()
                    .text_size(px(13.))
                    .text_color(rgb(warning))
                    .child(lang.tr(error)),
            );
        }
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000080))
            .child(dialog.child(footer))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ssh_form_keeps_per_host_methods_and_order() {
        let host = |name: &str, auth_type| Host {
            host: name.into(),
            port: 22,
            user: "alice".into(),
            auth_type,
            host_fingerprint: String::new(),
        };
        let route = make_route(
            vec![
                host("target", Auth::KeyPassword),
                host("edge", Auth::Password),
                host("gateway", Auth::Mfa),
            ],
            true,
        );
        assert!(route.auto_reconnect);
        assert_eq!(
            route
                .hosts()
                .map(|h| (h.host.as_str(), h.auth_type))
                .collect::<Vec<_>>(),
            vec![
                ("edge", Auth::Password),
                ("gateway", Auth::Mfa),
                ("target", Auth::KeyPassword)
            ]
        );
    }
    #[test]
    fn validates_separate_host_and_port_fields() {
        assert_eq!(
            address(" example.org ", "22"),
            Ok(("example.org".into(), 22))
        );
        for (host, port) in [
            ("", "22"),
            ("host 22 alice", "22"),
            ("host", "0"),
            ("host", "65536"),
            ("host", "abc"),
        ] {
            assert!(address(host, port).is_err());
        }
    }
}
