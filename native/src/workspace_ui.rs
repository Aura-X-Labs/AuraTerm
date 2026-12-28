#[cfg(feature = "workflows")]
mod tools;
use super::*;
use crate::field::Field;
use crate::i18n::Language;
#[cfg(feature = "ssh")]
use auraterm_native::ssh::{Prompt, Question, SshPort};
use auraterm_native::transport::route::{Auth, Host, Route, valid_pin};
use auraterm_native::{
    layout::{Divider, Edge},
    profile::{self, Profile},
    transport::{Endpoint, MAC_SANDBOX, SHELL_DISABLED},
};
use gpui::{MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, canvas, relative};
use serde_json::{Value, json};
use std::path::PathBuf;

#[derive(Default)]
struct SshForm {
    nodes: Vec<Host>,
    method: Auth,
    automatic: bool,
}
impl SshForm {
    fn push(&mut self, text: &str) -> Result<(), String> {
        if self.nodes.len() >= 9 {
            return Err("At most 8 jump hosts".into());
        }
        let args = text.split_whitespace().collect::<Vec<_>>();
        if !matches!(args.as_slice(), [_, _, _] | [_, _, _, _])
            || args.get(3).is_some_and(|v| !valid_pin(v))
        {
            return Err("Enter HOST PORT USER and optionally SHA256:PIN".into());
        }
        let mut host = Host::parse(&args)?;
        host.auth_type = self.method;
        self.nodes.push(host);
        self.method = Auth::Password;
        Ok(())
    }
    fn finish(mut self) -> Route {
        Route {
            target: self.nodes.remove(0),
            jump_hosts: self.nodes,
            auto_reconnect: self.automatic,
        }
    }
}
enum Form {
    Ssh(SshForm),
    #[cfg(feature = "workflows")]
    Tool(tools::Tool),
    Connect,
    Find,
    Bookmark,
    Rename(usize),
    Title,
    Pin(Route, bool),
    #[cfg(feature = "ssh")]
    Login(Prompt),
}
impl Form {
    fn hint(&self) -> &'static str {
        match self {
            #[cfg(feature = "workflows")]
            Self::Tool(t) => t.2,
            Self::Connect if MAC_SANDBOX => {
                "tcp / telnet HOST PORT  ·  serial DEVICE [BAUD]  ·  rfc2217 HOST PORT [BAUD|adopt]  ·  ssh HOST PORT USER"
            }
            Self::Connect => {
                "local  ·  tcp / telnet HOST PORT  ·  serial DEVICE [BAUD]  ·  rfc2217 HOST PORT [BAUD|adopt]  ·  ssh HOST PORT USER"
            }
            Self::Ssh(f) if f.nodes.is_empty() => {
                "Destination · HOST PORT USER [SHA256:PIN] · Enter credentials only when prompted"
            }
            Self::Ssh(_) => "Jump host · HOST PORT USER [SHA256:PIN] · add in connection order",
            Self::Find => "Search history  ·  F3 next  ·  Shift F3 previous",
            Self::Bookmark => "Bookmark name",
            Self::Rename(_) => "Rename bookmark",
            Self::Title => "Pane title",
            Self::Pin(..) => "Enter the verified SHA256 host fingerprint",
            #[cfg(feature = "ssh")]
            Self::Login(p) => match p.question {
                Question::Password => "SSH password",
                Question::Passphrase => "Private key passphrase",
                Question::KeyFile => "Choose SSH key",
                Question::Challenge(_) => "SSH verification",
            },
        }
    }
}
#[derive(Clone, Copy, PartialEq)]
enum Panel {
    Bookmarks,
    Settings,
}
#[derive(Clone, Copy)]
enum Cmd {
    #[cfg(feature = "workflows")]
    Group(usize),
    #[cfg(feature = "workflows")]
    Run(tools::Tool),
    #[cfg(feature = "workflows")]
    Browse(Option<usize>),
    #[cfg(feature = "workflows")]
    FilePage(usize),
    #[cfg(feature = "workflows")]
    ClearTools,
    #[cfg(feature = "workflows")]
    CopyTools,
    Act(Action),
    Split(Edge),
    Connect,
    Ssh,
    Method(Auth),
    AddHop,
    Auto,
    SetLanguage(&'static str),
    Reconnect,
    Disconnect,
    Title,
    Mark(usize),
    Broadcast,
    Find,
    Repeat(bool),
    Save,
    Panel(Panel),
    Bookmark,
    Open(usize),
    Rename(usize),
    Delete(usize),
    Theme,
    Font(i8),
    Restore,
    Submit,
    Cancel,
}
enum Drag {
    Move(usize, usize, Point<Pixels>),
    Resize(Divider),
}

#[derive(Default)]
pub(super) struct Ui {
    pub path: Option<PathBuf>,
    #[cfg(feature = "workflows")]
    tools: tools::Tools,
    profile: Profile,
    panel: Option<Panel>,
    form: Option<(Form, Entity<Field>)>,
    message: String,
    query: String,
    live: bool,
    drag: Option<Drag>,
    drop_zone: Option<(usize, Edge)>,
    area: Bounds<Pixels>,
}

fn make_broker(port: impl LocalTerminalPort + 'static) -> Arc<PtyBroker> {
    Arc::new(PtyBroker::new(
        Box::new(port),
        Arc::new(TerminalEventHub::new()),
    ))
}

impl Ui {
    pub fn load(args: &[String]) -> Result<(Self, Option<Workspace<Value>>), String> {
        let mut ui = Self::default();
        let path = match args {
            [] => profile::default_path(),
            [flag, file] if flag == "--profile" => Some(PathBuf::from(file)),
            [flag, settings, bookmarks] if flag == "--import" => {
                ui.profile = Profile::import(
                    profile::read(settings.as_ref())?,
                    profile::read(bookmarks.as_ref())?,
                )?;
                ui.message =
                    "Imported a copy · Review before saving · Reconnect external sessions manually"
                        .into();
                ui.path = profile::default_path();
                let tabs = ui.profile.restore()?;
                return Ok((ui, tabs));
            }
            _ => return Ok((ui, None)),
        };
        #[cfg(feature = "workflows")]
        if args.is_empty()
            && let Some(file) = &path
        {
            match auraterm_native::migration::migrate_default(file) {
                Ok(true) => ui.message =
                    "Previous settings and bookmarks imported · Reconnect and re-enter credentials"
                        .into(),
                Err(e) => ui.message = format!("Migration failed · {e}"),
                Ok(false) => {}
            }
        }
        if let Some(file) = &path
            && file.try_exists().map_err(|e| e.to_string())?
        {
            ui.profile = Profile::load(file)?;
        }
        ui.path = path;
        let tabs = ui.profile.restore()?;
        if ui.message.is_empty() && tabs.is_some() {
            ui.message = "Workspace restored · Reconnect external sessions manually".into()
        } else if MAC_SANDBOX && ui.message.is_empty() {
            ui.message = "Connect to get started · Save keeps your workspace".into()
        }
        Ok((ui, tabs))
    }
    fn configure(&self, p: &Entity<Pane>, cx: &mut App) {
        p.update(cx, |p, cx| {
            p.configure(
                self.profile.font_size(),
                self.profile.light(),
                Language::from_settings(&self.profile.settings),
            );
            cx.notify()
        });
    }
    pub fn local(&self, broker: &Arc<PtyBroker>, next: &mut usize, cx: &mut App) -> Entity<Pane> {
        let p = new_pane(broker, next, cx);
        if MAC_SANDBOX {
            p.update(cx, |p, _| p.record["title"] = json!("New connection"));
        }
        self.configure(&p, cx);
        p
    }
    pub fn launch(
        &self,
        tabs: Option<Workspace<Value>>,
        broker: &Arc<PtyBroker>,
        next: &mut usize,
        cx: &mut App,
    ) -> Workspace<Entity<Pane>> {
        let Some(records) = tabs else {
            return Workspace::new(self.local(broker, next, cx));
        };
        records.map(|record| {
            let session = &record["session"];
            let p = if session["protocol"] == "local" && session["startOffline"] != true {
                let cwd = session["cwd"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                start_pane(broker, next, cwd, cx)
            } else {
                new_pane(
                    &make_broker(Endpoint::Inactive("Offline · Reconnect to start".into())),
                    next,
                    cx,
                )
            };
            p.update(cx, |p, _| {
                p.record = record.clone();
                if MAC_SANDBOX && session["protocol"] == "local" {
                    p.record["title"] = json!("New connection");
                }
            });
            self.configure(&p, cx);
            p
        })
    }
}

impl Desktop {
    fn disarm(&mut self, cx: &mut Context<Self>) {
        if self.ui.live {
            self.tabs.focused().update(cx, |p, _| p.recipients.clear());
            self.ui.live = false;
        }
    }
    pub fn reset_input(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.disarm(cx);
        self.ui.drag = None;
        self.ui.drop_zone = None;
        self.ui.form = None;
        self.ui.message.clear();
        self.tabs.focused().read(cx).focus.focus(w);
    }
    fn prompt(&mut self, form: Form, value: String, w: &mut Window, cx: &mut Context<Self>) {
        self.reset_input(w, cx);
        let f = cx.new(|cx| Field::new(value, cx));
        #[cfg(feature = "workflows")]
        if matches!(&form,Form::Tool(t) if matches!(t.1,"apikey"|"login"|"enable"|"signup"|"join"|"redeem"|"subscribe"|"verify"|"delete-password"))
        {
            f.update(cx, |f, _| f.secret = true);
        }
        #[cfg(feature = "ssh")]
        if matches!(form, Form::Login(_)) {
            f.update(cx, |field, _| field.secret = true);
        }
        f.read(cx).focus.focus(w);
        self.ui.form = Some((form, f));
    }
    fn search(&mut self, repeat: bool, reverse: bool, cx: &mut Context<Self>) {
        let found = self.tabs.focused().update(cx, |p, cx| {
            cx.notify();
            p.find(&self.ui.query, repeat, reverse)
        });
        self.ui.message = if found {
            "Match · F3 next · Shift F3 previous"
        } else {
            "No match"
        }
        .into();
    }
    fn connect(
        &mut self,
        target: Endpoint,
        replace: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.reset_input(w, cx);
        if MAC_SANDBOX && target == Endpoint::Local {
            return Err(SHELL_DISABLED.into());
        }
        #[cfg(feature = "ssh")]
        let mut prompts = None;
        let broker = if let Endpoint::Ssh(route) = &target {
            if route.hosts().any(|h| h.host_fingerprint.is_empty()) {
                self.prompt(Form::Pin(route.clone(), replace), String::new(), w, cx);
                return Ok(());
            }
            #[cfg(feature = "ssh")]
            {
                let (port, rx) = SshPort::interactive(route.clone());
                prompts = Some(rx);
                make_broker(port)
            }
            #[cfg(not(feature = "ssh"))]
            return Err("Build with --features ssh".into());
        } else {
            make_broker(target.clone())
        };
        let mut record = if replace {
            self.tabs.focused().read(cx).record.clone()
        } else {
            json!({"id":profile::unique_id(),"title":target.title(),"session":target.session()})
        };
        if let Endpoint::Ssh(route) = &target {
            let c = &mut record["session"]["sshConfig"];
            c["hostFingerprint"] = json!(route.target.host_fingerprint);
            c["jumpHosts"] = json!(route.jump_hosts);
        }
        let cwd = if target == Endpoint::Local {
            record["session"]["cwd"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        } else {
            None
        };
        let p = start_pane(&broker, &mut self.next, cwd, cx);
        #[cfg(feature = "ssh")]
        if let Some(rx) = prompts {
            Self::watch_login(p.downgrade(), rx, w, cx);
        }
        p.update(cx, |pane, _| pane.record = record);
        self.ui.configure(&p, cx);
        if replace
            || (MAC_SANDBOX
                && self.tabs.focused().read(cx).record["session"]["protocol"] == "local")
        {
            let t = &mut self.tabs.tabs[self.tabs.active];
            t.panes[t.focus] = p;
        } else {
            self.tabs.add(p)
        }
        self.ui.panel = None;
        self.tabs.focused().read(cx).focus.focus(w);
        Ok(())
    }

    fn submit(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        let Some((form, field)) = self.ui.form.take() else {
            return Ok(());
        };
        let input = field.update(cx, |f, _| f.take_text());
        self.reset_input(w, cx);
        #[cfg(feature = "ssh")]
        if let Form::Login(p) = form {
            return p.reply.send(input).map_err(|_| "SSH prompt expired".into());
        }
        let text = input.trim();
        if text.is_empty() && !matches!(form, Form::Ssh(_)) {
            return Ok(());
        }
        match form {
            #[cfg(feature = "workflows")]
            Form::Tool(tool) => self.tool(
                tool,
                if matches!(tool.1, "login" | "signup" | "enable" | "delete-password") {
                    &input
                } else {
                    text
                },
                w,
                cx,
            )?,
            Form::Ssh(mut draft) => {
                if let Err(e) = draft.push(text) {
                    self.prompt(Form::Ssh(draft), input, w, cx);
                    return Err(e);
                }
                self.connect(Endpoint::Ssh(draft.finish()), false, w, cx)?
            }
            Form::Connect => match Endpoint::parse(text) {
                Ok(ep) => self.connect(ep, false, w, cx)?,
                Err(e) => {
                    self.prompt(Form::Connect, input, w, cx);
                    return Err(e);
                }
            },
            Form::Pin(mut route, replace) => {
                if !valid_pin(text) {
                    self.prompt(Form::Pin(route, replace), String::new(), w, cx);
                    return Err("Invalid SSH host fingerprint".into());
                }
                let host = route
                    .jump_hosts
                    .iter_mut()
                    .find(|h| h.host_fingerprint.is_empty())
                    .unwrap_or(&mut route.target);
                host.host_fingerprint = text.into();
                self.connect(Endpoint::Ssh(route), replace, w, cx)?
            }
            #[cfg(feature = "ssh")]
            Form::Login(_) => unreachable!(),
            Form::Find => {
                self.ui.query = input;
                self.search(false, false, cx)
            }
            Form::Title => self
                .tabs
                .focused()
                .update(cx, |p, _| p.record["title"] = json!(text)),
            Form::Bookmark => {
                let ep = Endpoint::from_session(&self.tabs.focused().read(cx).record["session"])?;
                self.ui.profile.bookmark(text, &ep)?;
                self.ui.panel = Some(Panel::Bookmarks);
            }
            Form::Rename(i) => self.ui.profile.bookmarks[i]["name"] = json!(text),
        }
        Ok(())
    }
    fn command(&mut self, cmd: Cmd, w: &mut Window, cx: &mut Context<Self>) {
        if self.ui.form.is_some()
            && !matches!(
                cmd,
                Cmd::Submit | Cmd::Cancel | Cmd::Method(_) | Cmd::AddHop | Cmd::Auto
            )
        {
            self.reset_input(w, cx)
        }
        self.ui.message.clear();
        if let Err(e) = self.run_cmd(cmd, w, cx) {
            self.ui.message = e
        }
        cx.notify();
    }
    fn run_cmd(&mut self, cmd: Cmd, w: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        use Cmd::*;
        if !matches!(cmd, Broadcast) {
            self.disarm(cx)
        }
        let current = self.tabs.focused().clone();
        match cmd {
            #[cfg(feature = "workflows")]
            Group(i) => {
                self.ui.panel = None;
                let group = &mut self.ui.tools.group;
                *group = if *group == Some(i) { None } else { Some(i) };
            }
            #[cfg(feature = "workflows")]
            Browse(index) => self.browse(index, w, cx)?,
            #[cfg(feature = "workflows")]
            FilePage(page) => self.ui.tools.page = page,
            #[cfg(feature = "workflows")]
            ClearTools => self.ui.tools.clear(),
            #[cfg(feature = "workflows")]
            CopyTools => cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                self.ui.tools.output.clone(),
            )),
            #[cfg(feature = "workflows")]
            Run(t) => {
                if t.2.is_empty() {
                    self.tool(t, "", w, cx)?
                } else {
                    self.prompt(Form::Tool(t), String::new(), w, cx)
                }
            }
            Act(a) => self.act(a, w, cx),
            Cancel => self.reset_input(w, cx),
            Submit => self.submit(w, cx)?,
            Split(edge) => {
                if self.tabs.current().panes.len() >= 16 {
                    return Err("16 panes per tab".into());
                }
                self.tabs
                    .split(self.ui.local(&self.broker, &mut self.next, cx), edge);
                self.tabs.focused().read(cx).focus.focus(w)
            }
            Title => self.prompt(Form::Title, title(&current, cx), w, cx),
            Ssh => self.prompt(Form::Ssh(SshForm::default()), String::new(), w, cx),
            Method(_) | Auto | AddHop => {
                let Some((Form::Ssh(draft), field)) = &mut self.ui.form else {
                    return Ok(());
                };
                match cmd {
                    Method(m) => draft.method = m,
                    Auto => draft.automatic = !draft.automatic,
                    AddHop => {
                        if draft.nodes.len() >= 8 {
                            return Err("At most 8 jump hosts".into());
                        }
                        draft.push(&field.read(cx).text)?;
                        *field = cx.new(|cx| Field::new(String::new(), cx));
                    }
                    _ => unreachable!(),
                }
                field.read(cx).focus.focus(w);
            }
            Connect => self.prompt(Form::Connect, String::new(), w, cx),
            Disconnect => {
                current.read(cx).session.disconnect();
                self.ui.message = "Disconnected · Use Reconnect to start a new session".into()
            }
            Reconnect => {
                if MAC_SANDBOX && current.read(cx).record["session"]["protocol"] == "local" {
                    self.prompt(Form::Connect, String::new(), w, cx);
                    return Ok(());
                }
                if self.label != "Local" {
                    return Err("Reconnect from the normal preview window".into());
                }
                self.connect(
                    Endpoint::from_session(&current.read(cx).record["session"])?,
                    true,
                    w,
                    cx,
                )?
            }
            Find => self.prompt(Form::Find, String::new(), w, cx),
            Repeat(reverse) => self.search(true, reverse, cx),
            Mark(i) => {
                let pane = &self.tabs.current().panes[i];
                if matches!(
                    pane.read(cx).record["session"]["protocol"].as_str(),
                    Some("assist" | "relay")
                ) {
                    return Err("Guest sessions cannot join a broadcast".into());
                }
                pane.update(cx, |p, _| p.target = !p.target)
            }
            Broadcast => {
                if self.ui.live {
                    self.disarm(cx);
                    return Ok(());
                }
                let recipients = self
                    .tabs
                    .current()
                    .panes
                    .iter()
                    .filter(|p| **p != current && p.read(cx).target)
                    .map(|p| p.downgrade())
                    .collect::<Vec<_>>();
                if recipients.is_empty() || !current.read(cx).target {
                    return Err(
                        "Select the focused pane and at least one more target in this tab".into(),
                    );
                }
                current.update(cx, |p, _| p.recipients = recipients);
                self.ui.live = true;
            }
            Panel(panel) => {
                self.ui.panel = if self.ui.panel == Some(panel) {
                    None
                } else {
                    Some(panel)
                }
            }
            Bookmark => self.prompt(Form::Bookmark, String::new(), w, cx),
            Open(i) => {
                let mut b = self.ui.profile.bookmarks[i].clone();
                if b["protocol"].is_null() {
                    b["protocol"] = json!("ssh")
                }
                self.connect(Endpoint::from_session(&b)?, false, w, cx)?
            }
            Rename(i) => self.prompt(
                Form::Rename(i),
                self.ui.profile.bookmarks[i]["name"]
                    .as_str()
                    .unwrap_or("")
                    .into(),
                w,
                cx,
            ),
            Delete(i) => {
                self.ui.profile.bookmarks.remove(i);
            }
            Save => {
                let path = self
                    .ui
                    .path
                    .as_ref()
                    .ok_or("No preview profile in this mode")?;
                let mut records = self.tabs.map(|p| p.read(cx).record.clone());
                if !records.retain(|p| {
                    !matches!(p["session"]["protocol"].as_str(), Some("assist" | "relay"))
                }) {
                    return Err("Guest sessions cannot be saved".into());
                }
                self.ui.profile.save(path, &records)?;
                self.ui.message = format!("Saved {}", path.display());
            }
            Theme | Font(_) | Restore | SetLanguage(_) => {
                let profile = &mut self.ui.profile;
                match cmd {
                    SetLanguage(tag) => profile.settings["language"] = json!(tag),
                    Theme => {
                        profile.settings["uiThemeMode"] =
                            json!(if profile.light() { "dark" } else { "light" })
                    }
                    Font(delta) => {
                        profile.settings["fontSize"] =
                            json!((profile.font_size() as i32 + delta as i32).clamp(9, 32))
                    }
                    Restore => {
                        profile.settings["restoreTabsOnStartup"] =
                            json!(profile.settings["restoreTabsOnStartup"] == false)
                    }
                    _ => unreachable!(),
                }
                for t in &self.tabs.tabs {
                    for p in &t.panes {
                        self.ui.configure(p, cx)
                    }
                }
            }
        }
        Ok(())
    }
    pub fn ui_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.label != "Local" {
            return false;
        }
        let k = &e.keystroke;
        let cmd = if self.ui.form.is_some() {
            match k.key.as_str() {
                "enter" => Cmd::Submit,
                "escape" => Cmd::Cancel,
                _ => return k.modifiers.control,
            }
        } else if k.key == "f3" && !self.ui.query.is_empty() {
            Cmd::Repeat(k.modifiers.shift)
        } else if k.modifiers.control && k.modifiers.shift {
            match k.key.as_str() {
                "f" => Cmd::Find,
                "b" => Cmd::Broadcast,
                "s" => Cmd::Save,
                "n" => Cmd::Connect,
                "e" => Cmd::Split(Edge::Right),
                "o" => Cmd::Split(Edge::Bottom),
                "r" => Cmd::Reconnect,
                "x" => Cmd::Disconnect,
                #[cfg(feature = "workflows")]
                "p" if auraterm_native::workflows::current().is_some() => {
                    Cmd::Group(self.ui.tools.group.unwrap_or(0))
                }
                _ => return false,
            }
        } else {
            return false;
        };
        if !e.is_held {
            self.command(cmd, w, cx)
        }
        true
    }
}
fn display_title(p: &Entity<Pane>, lang: Language, cx: &App) -> String {
    let raw = title(p, cx);
    if matches!(raw.as_str(), "Local" | "New connection")
        && p.read(cx).record["session"]["protocol"] == "local"
    {
        return lang.tr(&raw).into();
    }
    raw
}
fn title(p: &Entity<Pane>, cx: &App) -> String {
    p.read(cx).record["title"]
        .as_str()
        .unwrap_or("Session")
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect()
}

impl Desktop {
    fn point(&self, p: Point<Pixels>) -> (f32, f32) {
        let b = self.ui.area;
        (
            (p.x - b.left()) / b.size.width,
            (p.y - b.top()) / b.size.height,
        )
    }
    fn motion(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !e.dragging() {
            if self.ui.drag.take().is_some() {
                self.ui.drop_zone = None;
                cx.notify()
            }
            return;
        }
        let (x, y) = self.point(e.position);
        if let Some(Drag::Move(t, i, _)) = &self.ui.drag {
            let zone = self
                .tabs
                .current()
                .tree
                .geometry()
                .0
                .into_iter()
                .find_map(|(j, r)| {
                    if (*t, *i) == (self.tabs.active, j) {
                        return None;
                    }
                    Some((j, r.edge(x, y)?))
                });
            if self.ui.drop_zone != zone {
                self.ui.drop_zone = zone;
                cx.notify()
            }
        }
        if let Some(Drag::Resize(bar)) = &self.ui.drag {
            let a = bar.area;
            self.tabs.tabs[self.tabs.active].tree.resize(
                &bar.path,
                if bar.vertical {
                    (x - a.x) / a.w
                } else {
                    (y - a.y) / a.h
                },
            );
            cx.notify();
        }
    }
    fn release(&mut self, e: &MouseUpEvent, w: &mut Window, cx: &mut Context<Self>) {
        self.ui.drop_zone = None;
        cx.notify();
        let Some(Drag::Move(t, i, start)) = self.ui.drag.take() else {
            return;
        };
        let (x, y) = self.point(e.position);
        if (start.x - e.position.x).abs() + (start.y - e.position.y).abs() < px(5.) {
            self.tabs.active = t;
            self.tabs.tabs[t].focus = i;
        } else if let Some((dst, edge)) = self
            .tabs
            .current()
            .tree
            .geometry()
            .0
            .into_iter()
            .find_map(|(j, r)| Some((j, r.edge(x, y)?)))
        {
            self.tabs.relocate((t, i), (self.tabs.active, dst), edge);
        }
        self.tabs.focused().read(cx).focus.focus(w);
        cx.notify();
    }
}

impl Render for Desktop {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = Language::from_settings(&self.ui.profile.settings);
        let light = self.ui.profile.light();
        let (base, subtle, fg, accent, selected) = if light {
            (0xe9eef4, 0xfafcff, 0x223242, 0x006957, 0xc1eade)
        } else {
            (0x13191f, 0x202933, 0xc9d6df, 0x77dfc6, 0x20463e)
        };
        let chip = |text: String, on: bool| {
            div()
                .flex_none()
                .px_2()
                .py_1()
                .whitespace_nowrap()
                .rounded_md()
                .cursor_pointer()
                .bg(rgb(if on { selected } else { subtle }))
                .text_color(rgb(if on { accent } else { fg }))
                .hover(move |s| s.bg(rgb(selected)))
                .child(text)
        };
        let btn = |text: &str, cmd: Cmd, on: bool| {
            let text = match cmd {
                Cmd::Open(_) => text,
                #[cfg(feature = "workflows")]
                Cmd::Browse(_) => text,
                _ => lang.tr(text),
            };
            chip(text.to_owned(), on).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |d, _, w, cx| {
                    cx.stop_propagation();
                    d.command(cmd, w, cx)
                }),
            )
        };
        let row = |id: &'static str| {
            div()
                .flex()
                .items_center()
                .flex_none()
                .gap_1()
                .px_2()
                .py_1()
                .id(id)
                .overflow_x_scroll()
        };
        let handle = |t: usize, i: usize, text: String, active: bool| {
            chip(text, active).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |d, e: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    d.reset_input(w, cx);
                    d.ui.drag = Some(Drag::Move(t, i, e.position));
                    cx.notify()
                }),
            )
        };
        let tabs = self
            .tabs
            .tabs
            .iter()
            .enumerate()
            .map(|(t, tab)| {
                let name = if self.label == "Local" {
                    display_title(&tab.panes[tab.focus], lang, cx)
                } else {
                    self.label.into()
                };
                let suffix = if tab.panes.len() > 1 {
                    format!("  ·  {}", tab.panes.len())
                } else {
                    String::new()
                };
                handle(
                    t,
                    tab.focus,
                    format!("{}   {name}{suffix}", t + 1),
                    self.tabs.active == t,
                )
            })
            .collect::<Vec<_>>();
        let mut root = div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .text_sm()
            .bg(rgb(base))
            .text_color(rgb(fg))
            .on_key_down(cx.listener(Self::key))
            .on_mouse_move(cx.listener(Self::motion))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::release))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|d, _, _, cx| {
                    d.ui.drag = None;
                    d.ui.drop_zone = None;
                    cx.notify()
                }),
            )
            .child(
                row("tabs")
                    .children(tabs)
                    .child(btn("+ Tab", Cmd::Act(Action::Add), false))
                    .child(btn("Split →", Cmd::Split(Edge::Right), false))
                    .child(btn("Split ↓", Cmd::Split(Edge::Bottom), false))
                    .child(btn("2 × 2", Cmd::Act(Action::Four), false))
                    .child(btn("Rename", Cmd::Title, false))
                    .child(btn("Close", Cmd::Act(Action::Close), false)),
            );
        if self.label == "Local" {
            root = root.child(
                row("actions")
                    .child(btn("Connect", Cmd::Connect, true))
                    .child(btn("SSH", Cmd::Ssh, false))
                    .child(btn("Disconnect", Cmd::Disconnect, false))
                    .child(btn("Reconnect", Cmd::Reconnect, false))
                    .child(btn("Find", Cmd::Find, false))
                    .child(btn("↑", Cmd::Repeat(true), false))
                    .child(btn("↓", Cmd::Repeat(false), false))
                    .child(btn(
                        if self.ui.live {
                            "Broadcast ON"
                        } else {
                            "Broadcast"
                        },
                        Cmd::Broadcast,
                        self.ui.live,
                    ))
                    .child(btn("★ Add", Cmd::Bookmark, false))
                    .child(btn(
                        "Bookmarks",
                        Cmd::Panel(Panel::Bookmarks),
                        self.ui.panel == Some(Panel::Bookmarks),
                    ))
                    .child(btn(
                        "Settings",
                        Cmd::Panel(Panel::Settings),
                        self.ui.panel == Some(Panel::Settings),
                    ))
                    .child(btn("Save", Cmd::Save, false)),
            );
        }
        #[cfg(feature = "workflows")]
        let mut workflow_panel = div().flex().flex_col().flex_none();
        #[cfg(feature = "workflows")]
        if auraterm_native::workflows::current().is_some() {
            let mut strip = row("workflows");
            for (i, (name, _)) in tools::GROUPS.iter().enumerate() {
                strip = strip.child(btn(name, Cmd::Group(i), self.ui.tools.group == Some(i)));
            }
            if let Some(g) = self.ui.tools.group {
                strip = strip.child(btn("Copy", Cmd::CopyTools, false)).child(btn(
                    "Clear",
                    Cmd::ClearTools,
                    false,
                ));
                workflow_panel = workflow_panel.child(strip);
                let mut actions = row("workflow-actions");
                for t in tools::GROUPS[g].1 {
                    actions = actions.child(btn(t.0, Cmd::Run(*t), false));
                }
                workflow_panel = workflow_panel.child(actions);
                if g == 0
                    && let Some(dir) = self
                        .ui
                        .tools
                        .folder(&self.tabs.focused().read(cx).session.id)
                    && let Some(files) = dir["entries"].as_array()
                {
                    let page = self.ui.tools.page;
                    let start = page * 12;
                    let mut list =
                        row("remote-files").child(dir["path"].as_str().unwrap_or(".").to_owned());
                    if dir["parent"].is_string() {
                        list = list.child(btn("..", Cmd::Browse(None), false));
                    }
                    if page > 0 {
                        list = list.child(btn("<", Cmd::FilePage(page - 1), false));
                    }
                    if start + 12 < files.len() {
                        list = list.child(btn(">", Cmd::FilePage(page + 1), false));
                    }
                    list = list.child(format!("{} {}", files.len(), lang.tr("entries")));
                    for (n, f) in files.iter().enumerate().skip(start).take(12) {
                        let name = f["name"].as_str().unwrap_or("?");
                        let folder = f["isDir"] == true;
                        let text = if folder {
                            format!("{name}/")
                        } else {
                            format!("{name}  {} B", f["size"])
                        };
                        list = list.child(btn(&text, Cmd::Browse(Some(n)), folder));
                    }
                    workflow_panel = workflow_panel.child(list);
                }
                if !self.ui.tools.output.is_empty() {
                    workflow_panel = workflow_panel.child(
                        div()
                            .id("workflow-results")
                            .track_scroll(&self.ui.tools.scroll)
                            .flex_none()
                            .max_h(px(148.))
                            .overflow_y_scroll()
                            .bg(rgb(subtle))
                            .text_color(rgb(fg))
                            .text_xs()
                            .px_3()
                            .py_1()
                            .child(self.ui.tools.output.clone()),
                    );
                }
            } else {
                workflow_panel = workflow_panel.child(strip)
            }
        }
        match self.ui.panel {
            Some(Panel::Settings) => {
                let restore = self.ui.profile.settings["restoreTabsOnStartup"] != false;
                let tag = self.ui.profile.settings["language"]
                    .as_str()
                    .unwrap_or("system");
                root = root.child(
                    row("language")
                        .child(lang.tr("Language"))
                        .child(btn("System", Cmd::SetLanguage("system"), tag == "system"))
                        .child(btn("简体中文", Cmd::SetLanguage("zh-CN"), tag == "zh-CN"))
                        .child(btn("English", Cmd::SetLanguage("en"), tag == "en")),
                );
                root = root.child(
                    row("settings")
                        .child(btn(if light { "Light" } else { "Dark" }, Cmd::Theme, true))
                        .child(btn("−", Cmd::Font(-1), false))
                        .child(format!(" {} px ", self.ui.profile.font_size()))
                        .child(btn("+", Cmd::Font(1), false))
                        .child(btn(
                            if restore {
                                "Restore on startup ✓"
                            } else {
                                "Restore on startup"
                            },
                            Cmd::Restore,
                            restore,
                        ))
                        .child(lang.tr("Save to keep changes")),
                );
            }
            Some(Panel::Bookmarks) => {
                let mut r = row("bookmarks");
                if self.ui.profile.bookmarks.is_empty() {
                    r = r.child(lang.tr("Use ★ Add to save the focused connection"))
                }
                for (i, b) in self.ui.profile.bookmarks.iter().enumerate() {
                    let target = Endpoint::from_session(b)
                        .map(|ep| ep.title())
                        .unwrap_or_else(|_| b["host"].as_str().unwrap_or("?").to_owned());
                    r = r
                        .child(btn(
                            &format!("{}  ·  {target}", b["name"].as_str().unwrap_or("Bookmark")),
                            Cmd::Open(i),
                            true,
                        ))
                        .child(btn("Edit", Cmd::Rename(i), false))
                        .child(btn("Remove", Cmd::Delete(i), false));
                }
                root = root.child(r);
            }
            _ => {}
        }
        if let Some((form, field)) = &self.ui.form {
            if let Form::Ssh(draft) = form {
                let mut controls = row("ssh-login");
                for (method, label) in [
                    (Auth::Password, "Password"),
                    (Auth::Key, "Private key"),
                    (Auth::KeyPassword, "Key + password"),
                    (Auth::Mfa, "Interactive"),
                ] {
                    controls =
                        controls.child(btn(label, Cmd::Method(method), draft.method == method));
                }
                root = root.child(
                    controls
                        .child(btn("Add jump host", Cmd::AddHop, false))
                        .child(btn("Auto reconnect", Cmd::Auto, draft.automatic)),
                );
                if !draft.nodes.is_empty() {
                    root = root.child(
                        row("ssh-route").child(
                            draft
                                .nodes
                                .iter()
                                .map(Host::label)
                                .collect::<Vec<_>>()
                                .join("  ·  "),
                        ),
                    );
                }
            }
            root = root
                .child(div().flex_none().px_3().text_xs().child({
                    let hint=lang.tr(form.hint());
                    match form {
                        Form::Connect if field.read(cx).text.starts_with("ssh ")=>lang.tr("ssh HOST PORT USER [SHA256:PIN] [password|key|key+password|mfa] [via HOST PORT USER …] [auto]").to_owned(),
                        Form::Pin(route,_)=>format!("{} · {hint}",route.hosts().find(|h|h.host_fingerprint.is_empty()).unwrap().label()),
                        #[cfg(feature="ssh")]
                        Form::Login(p)=>match &p.question {
                            Question::Challenge(text)=>format!("{} · {hint} · {text}",p.label),
                            _=>format!("{} · {hint}",p.label)
                        },
                        _=>hint.to_owned()
                    }
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .flex_none()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .rounded_md()
                                .px_2()
                                .py_1()
                                .bg(rgb(0x12342f))
                                .child(field.clone()),
                        )
                        .child(btn("Enter", Cmd::Submit, true))
                        .child(btn("Esc", Cmd::Cancel, false)),
                );
        }
        let tab = self.tabs.current();
        let view = cx.entity();
        let mut grid = div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .child(
                canvas(
                    |_, _, _| (),
                    move |b, _, _, cx| view.update(cx, |d, _| d.ui.area = b),
                )
                .absolute()
                .size_full(),
            );
        let (leaves, bars) = tab.tree.geometry();
        for (i, r) in leaves {
            let pane = &tab.panes[i];
            let active = tab.focus == i;
            let marked = pane.read(cx).target;
            #[cfg(feature = "workflows")]
            let badges = auraterm_native::workflows::current()
                .and_then(|f| f.stream(&pane.read(cx).session.id).ok())
                .map(|s| s.badges())
                .unwrap_or_default();
            #[cfg(not(feature = "workflows"))]
            let badges = String::new();
            let color = if marked && self.ui.live {
                0xee9248
            } else if active {
                accent
            } else {
                subtle
            };
            let mut frame = div()
                .absolute()
                .left(relative(r.x))
                .top(relative(r.y))
                .w(relative(r.w))
                .h(relative(r.h))
                .p(px(2.))
                .flex()
                .flex_col()
                .overflow_hidden()
                .border_1()
                .border_color(rgb(color))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |d, _, w, cx| {
                        if d.tabs.current().focus != i || d.ui.form.is_some() {
                            d.act(Action::Focus(i), w, cx)
                        }
                    }),
                );
            if self.label == "Local" {
                frame = frame.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .flex_none()
                        .overflow_hidden()
                        .child(btn(if marked { "●" } else { "○" }, Cmd::Mark(i), marked))
                        .child(handle(
                            self.tabs.active,
                            i,
                            format!("⠿  {}{badges}", display_title(pane, lang, cx)),
                            active,
                        )),
                );
            }
            #[cfg(feature = "workflows")]
            if pane.read(cx).record["session"]["protocol"] == "ssh" {
                frame = frame.on_drop(cx.listener(move |d, files: &gpui::ExternalPaths, w, cx| {
                    d.dropped_file(i, files, w, cx)
                }));
            }
            grid = grid.child(
                frame.child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .overflow_hidden()
                        .child(pane.clone()),
                ),
            );
        }
        if let Some((i, edge)) = self.ui.drop_zone
            && let Some((_, mut r)) = tab.tree.geometry().0.into_iter().find(|(j, _)| *j == i)
        {
            match edge {
                Edge::Left => r.w *= 0.5,
                Edge::Right => {
                    r.w *= 0.5;
                    r.x += r.w
                }
                Edge::Top => r.h *= 0.5,
                Edge::Bottom => {
                    r.h *= 0.5;
                    r.y += r.h
                }
                Edge::Center => {}
            }
            grid = grid.child(
                div()
                    .absolute()
                    .left(relative(r.x))
                    .top(relative(r.y))
                    .w(relative(r.w))
                    .h(relative(r.h))
                    .border_2()
                    .border_color(rgb(accent))
                    .bg(gpui::rgba(0x57c3b044)),
            );
        }
        for bar in bars {
            let a = bar.area;
            let b = div().absolute().hover(move |s| s.bg(rgb(accent)));
            let b = if bar.vertical {
                b.left(relative(a.x + a.w * bar.ratio))
                    .ml(px(-3.))
                    .top(relative(a.y))
                    .w(px(6.))
                    .h(relative(a.h))
                    .cursor(gpui::CursorStyle::ResizeColumn)
            } else {
                b.top(relative(a.y + a.h * bar.ratio))
                    .mt(px(-3.))
                    .left(relative(a.x))
                    .h(px(6.))
                    .w(relative(a.w))
                    .cursor(gpui::CursorStyle::ResizeRow)
            };
            grid = grid.child(b.on_mouse_down(
                MouseButton::Left,
                cx.listener(move |d, _, w, cx| {
                    d.reset_input(w, cx);
                    d.ui.drag = Some(Drag::Resize(bar.clone()));
                    cx.notify()
                }),
            ));
        }
        root = root.child(grid);
        #[cfg(feature = "workflows")]
        if auraterm_native::workflows::current().is_some() {
            root = root.child(workflow_panel);
        }
        if self.label == "Local" {
            let status = if self.ui.live {
                "Broadcast active · sending to all orange panes"
            } else if self.ui.message.is_empty() {
                "Drag a title to an edge to split or to the center to swap  ·  ○ selects a broadcast target  ·  Ctrl Shift S saves"
            } else {
                &self.ui.message
            };
            root = root.child(
                div()
                    .flex_none()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(rgb(if self.ui.live { 0xe5863f } else { fg }))
                    .child(lang.status(status)),
            );
        }
        root
    }
}

// Separate process so the test exercises the platform IME, focus and real PTYs.
impl Desktop {
    pub fn workspace_smoke(
        &mut self,
        passed: Arc<AtomicBool>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.act(Action::Four, w, cx);
        cx.spawn_in(w,async move|view,cx|{
            let until=Instant::now()+Duration::from_secs(20);
            let mut step=0;
            #[cfg(feature="ssh")]
            let mut answer = None;
            loop{
                Timer::after(Duration::from_millis(120)).await;
                let mut input=None;
                let stop=view.update_in(cx,|d,w,cx|{
                    if Instant::now()>until{
                        eprintln!("P2 timed out at step {step}, {}",d.ui.message);
                        w.remove_window();
                        return true
                    }
                    let tab=d.tabs.current();
                    let contains=|p:&Entity<Pane>,text:&str|p.read(cx).session.screen.lock().unwrap().model.snapshot().lines.iter().any(|row|row.iter().map(|cell|cell.text.as_str()).collect::<String>().contains(text));
                    match step{
                        0=>{
                            if !d.tabs.focused().read(cx).focused_at_draw || tab.panes.iter().any(|p|p.read(cx).session.screen.lock().unwrap().bytes==0){return false}
                            for i in [0,2]{d.command(Cmd::Mark(i),w,cx)}
                            d.command(Cmd::Broadcast,w,cx);
                            input=Some(if cfg!(windows){"echo AURA^_BCAST"}else{"echo AURA''_BCAST"});
                        }
                        1=>{
                            for (i,p) in tab.panes.iter().enumerate(){
                                if contains(p,"AURA_BCAST")!=matches!(i,0|2){return false}
                            }
                            input=Some("ctrl-shift-f");
                        }
                        2=>{
                            if d.ui.form.is_none() || d.ui.live{return false}
                            input=Some("aura_bcast");
                        }
                        3=>{
                            if d.ui.form.is_some() || d.tabs.focused().read(cx).hit.is_none(){return false}
                            if tab.panes.iter().any(|p|contains(p,"aura_bcast")){return false}
                            d.command(Cmd::Bookmark,w,cx)
                        }
                        4=>input=Some("Local 中文"),
                        5=>{
                            if d.ui.profile.bookmarks.first().is_none_or(|b|b["name"]!="Local 中文"){return false}
                            d.command(Cmd::Theme,w,cx);
                            d.command(Cmd::Font(1),w,cx);
                            let b=d.ui.area;
                            d.ui.drag=Some(Drag::Move(0,0,b.origin));
                            d.release(&MouseUpEvent{button:MouseButton::Left,position:gpui::point(b.left()+b.size.width*0.75,b.top()+b.size.height*0.75),modifiers:Default::default(),click_count:1},w,cx);
                        }
                        6=>{
                            if tab.focus!=3 || !contains(&tab.panes[3],"AURA_BCAST") || !d.ui.profile.light(){return false}
                            let b=d.ui.area;
                            d.ui.drag=Some(Drag::Resize(tab.tree.geometry().1[0].clone()));
                            d.motion(&MouseMoveEvent{position:gpui::point(b.left(),b.top()+b.size.height*0.4),pressed_button:Some(MouseButton::Left),modifiers:Default::default()},w,cx);
                            d.ui.drag=None;
                        }
                        #[cfg(feature="ssh")]
                        7=>{
                            if !tab.panes[3].read(cx).focused_at_draw{return false}
                            d.command(Cmd::SetLanguage("zh-CN"),w,cx);
                            let (tx, rx)=async_channel::bounded(1);
                            let (reply, result)=tokio::sync::oneshot::channel();
                            answer=Some(result);
                            let prompt=Prompt {label:"local test".into(),question:Question::Password,reply};
                            if tx.try_send(prompt).is_err(){return false}
                            Self::watch_login(d.tabs.focused().downgrade(),rx,w,cx);
                        }
                        #[cfg(feature="ssh")]
                        8=>{
                            let Some((form,field))=&d.ui.form else{return false};
                            let language=Language::from_settings(&d.ui.profile.settings);
                            if !field.read(cx).secret || !field.read(cx).focus.is_focused(w)
                                || language.tr(form.hint())!="SSH 登录密码" {return false}
                            input=Some(" test-only ");
                        }
                        #[cfg(feature="ssh")]
                        9=>{
                            if d.ui.form.is_some() || answer.as_mut().unwrap().try_recv().as_deref()!=Ok(" test-only ")
                                || tab.panes.iter().any(|p|contains(p,"test-only")){return false}
                            println!("AURATERM_LOGIN_SMOKE language=zh-CN masked=ok isolated=ok");
                        }
                        _=>{
                            if (tab.tree.geometry().1[0].ratio-0.4).abs()>0.01 || !tab.panes[3].read(cx).focused_at_draw{return false}
                            println!("AURATERM_P2_SMOKE selected=2 excluded=2 search=ok bookmark=ok theme=ok swap=ok resize=ok");
                            passed.store(true,Ordering::Release);
                            w.remove_window();return true
                        }
                    }
                    step+=1;
                    false
                }).unwrap_or(true);
                if stop{break}
                if let Some(text)=input{
                    let _=cx.update(|w,cx|{
                        if text=="ctrl-shift-f"{w.dispatch_keystroke(gpui::Keystroke::parse(text).unwrap(),cx);}
                        else{
                            for c in text.chars(){w.dispatch_keystroke(gpui::Keystroke{key:c.to_string(),key_char:Some(c.to_string()),..Default::default()},cx);}
                            w.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(),cx);
                        }
                    });
                }
            }
        }).detach();
    }
}

#[cfg(feature = "ssh")]
impl Desktop {
    fn watch_login(
        pane: gpui::WeakEntity<Pane>,
        rx: async_channel::Receiver<Prompt>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(w, async move |view, cx| {
            while let Ok(prompt) = rx.recv().await {
                // Never take input from another pane or replace a form being edited.
                loop {
                    if prompt.reply.is_closed() || pane.upgrade().is_none() {
                        return;
                    }
                    let ready = view
                        .update_in(cx, |d, w, _| {
                            d.ui.form.is_none()
                                // A masked field can render in the background. Only an
                                // OS file picker requires the application to be active.
                                && (!matches!(prompt.question, Question::KeyFile) || w.is_window_active())
                                && pane.upgrade().as_ref() == Some(d.tabs.focused())
                        })
                        .unwrap_or(false);
                    if ready {
                        break;
                    }
                    Timer::after(Duration::from_millis(100)).await;
                }
                if matches!(prompt.question, Question::KeyFile) {
                    let Ok(selection) = cx.update(|_, cx| {
                        cx.prompt_for_paths(gpui::PathPromptOptions {
                            files: true,
                            directories: false,
                            multiple: false,
                            prompt: Some(format!("SSH · {}", prompt.label).into()),
                        })
                    }) else {
                        return;
                    };
                    if let Ok(Ok(Some(paths))) = selection.await
                        && let Some(path) = paths.into_iter().next()
                        && let Ok(text) = path.into_os_string().into_string()
                    {
                        let _ = prompt.reply.send(text);
                    }
                } else if view
                    .update_in(cx, |d, w, cx| {
                        d.prompt(Form::Login(prompt), String::new(), w, cx);
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod connection_tests {
    use super::*;
    #[test]
    fn ssh_form_keeps_per_host_methods_and_order() {
        let mut draft = SshForm {
            method: Auth::KeyPassword,
            automatic: true,
            ..Default::default()
        };
        assert!(draft.push("missing port").is_err());
        draft.push("target 22 user").unwrap();
        draft.push("edge 2022 via").unwrap();
        draft.method = Auth::Mfa;
        draft.push("gateway 22 auto").unwrap();
        let route = draft.finish();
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
    #[cfg(feature = "workflows")]
    #[test]
    fn chinese_workflow_groups_labels_and_hints() {
        for (group, tools) in tools::GROUPS {
            for text in std::iter::once(*group).chain(tools.iter().flat_map(|t| [t.0, t.2])) {
                if !matches!(text, "" | "AI" | "SFTP" | "SCP" | "Zmodem" | "SSH") {
                    assert_ne!(Language::Chinese.tr(text), text, "{text}");
                }
            }
        }
    }
}
