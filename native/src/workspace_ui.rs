#[cfg(feature = "workflows")]
mod tools;
use super::*;
use crate::field::Field;
use auraterm_native::{
    layout::{Divider, Edge},
    profile::{self, Profile},
    transport::Endpoint,
};
use gpui::{MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, canvas, relative};
use serde_json::{Value, json};
use std::path::PathBuf;

enum Form {
    #[cfg(feature = "workflows")]
    Tool(tools::Tool),
    Connect,
    Find,
    Bookmark,
    Rename(usize),
    Title,
    Key(Endpoint, bool),
}
impl Form {
    fn hint(&self) -> &'static str {
        match self {
            #[cfg(feature = "workflows")]
            Self::Tool(t) => t.2,
            Self::Connect => {
                "local  ·  tcp / telnet HOST PORT  ·  serial DEVICE [BAUD]  ·  rfc2217 HOST PORT [BAUD|adopt]  ·  ssh HOST PORT USER SHA256:PIN"
            }
            Self::Find => "Search history  ·  F3 next  ·  Shift F3 previous",
            Self::Bookmark => "Bookmark name",
            Self::Rename(_) => "Rename bookmark",
            Self::Title => "Pane title",
            Self::Key(Endpoint::Ssh(_, _, _, pin), _) if pin.is_empty() => {
                "Verified SHA256:PIN and key file path separated by a space"
            }
            Self::Key(..) => "SSH test key file path (never saved)",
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

#[cfg(feature = "ssh")]
struct KeyPort(Endpoint, String);
#[cfg(feature = "ssh")]
impl LocalTerminalPort for KeyPort {
    fn open(
        &self,
        r: &OpenTerminalRequest,
    ) -> Result<Box<dyn auraterm_session_core::pty_broker::TerminalHandle>, String> {
        let Endpoint::Ssh(h, p, u, pin) = &self.0 else {
            return Err("Expected SSH endpoint".into());
        };
        auraterm_native::ssh::SshPort::new(h, &p.to_string(), u, pin, &self.1)?.open(r)
    }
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
        if let Some(file) = &path
            && file.try_exists().map_err(|e| e.to_string())?
        {
            ui.profile = Profile::load(file)?;
        }
        ui.path = path;
        let tabs = ui.profile.restore()?;
        if tabs.is_some() {
            ui.message = "Workspace restored · Reconnect external sessions manually".into()
        }
        Ok((ui, tabs))
    }
    fn configure(&self, p: &Entity<Pane>, cx: &mut App) {
        p.update(cx, |p, cx| {
            p.configure(self.profile.font_size(), self.profile.light());
            cx.notify()
        });
    }
    pub fn local(&self, broker: &Arc<PtyBroker>, next: &mut usize, cx: &mut App) -> Entity<Pane> {
        let p = new_pane(broker, next, cx);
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
            let p = if session["protocol"] == "local" {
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
            p.update(cx, |p, _| p.record = record.clone());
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
        key: Option<String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.reset_input(w, cx);
        let broker = if matches!(target, Endpoint::Ssh(..)) {
            if let Some(key) = key {
                #[cfg(feature = "ssh")]
                {
                    make_broker(KeyPort(target.clone(), key))
                }
                #[cfg(not(feature = "ssh"))]
                {
                    let _ = key;
                    return Err("Build with --features ssh".into());
                }
            } else {
                self.prompt(Form::Key(target, replace), String::new(), w, cx);
                return Ok(());
            }
        } else {
            make_broker(target.clone())
        };
        let mut record = if replace {
            self.tabs.focused().read(cx).record.clone()
        } else {
            json!({"id":profile::unique_id(),"title":target.title(),"session":target.session()})
        };
        if let Endpoint::Ssh(_, _, _, pin) = &target {
            record["session"]["sshConfig"]["hostFingerprint"] = json!(pin);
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
        p.update(cx, |pane, _| pane.record = record);
        self.ui.configure(&p, cx);
        if replace {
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
        let input = field.read(cx).text.clone();
        self.reset_input(w, cx);
        let text = input.trim();
        if text.is_empty() {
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
            Form::Connect => match Endpoint::parse(text) {
                Ok(ep) => self.connect(ep, false, None, w, cx)?,
                Err(e) => {
                    self.prompt(Form::Connect, input, w, cx);
                    return Err(e);
                }
            },
            Form::Key(mut ep, replace) => {
                let mut file = text;
                if let Endpoint::Ssh(_, _, _, pin) = &mut ep
                    && pin.is_empty()
                {
                    let (hash, path) = text
                        .split_once(' ')
                        .ok_or("Missing fingerprint or key file")?;
                    *pin = hash.into();
                    file = path.trim();
                }
                self.connect(ep, replace, Some(file.to_owned()), w, cx)?
            }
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
        if self.ui.form.is_some() && !matches!(cmd, Cmd::Submit | Cmd::Cancel) {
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
            Connect => self.prompt(Form::Connect, String::new(), w, cx),
            Disconnect => {
                current.read(cx).session.disconnect();
                self.ui.message = "Disconnected · Use Reconnect to start a new session".into()
            }
            Reconnect => {
                if self.label != "Local" {
                    return Err("Reconnect from the normal preview window".into());
                }
                self.connect(
                    Endpoint::from_session(&current.read(cx).record["session"])?,
                    true,
                    None,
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
                self.connect(Endpoint::from_session(&b)?, false, None, w, cx)?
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
                let focus = records.focused()["id"].clone();
                while let Some((i, k)) = records.tabs.iter().enumerate().find_map(|(i, t)| {
                    t.panes
                        .iter()
                        .position(|p| {
                            matches!(p["session"]["protocol"].as_str(), Some("assist" | "relay"))
                        })
                        .map(|k| (i, k))
                }) {
                    records.active = i;
                    records.tabs[i].focus = k;
                    if !records.close() {
                        return Err("Guest sessions cannot be saved".into());
                    }
                }
                if let Some(i) = records
                    .tabs
                    .iter()
                    .position(|t| t.panes.iter().any(|p| p["id"] == focus))
                {
                    records.active = i
                }
                self.ui.profile.save(path, &records)?;
                self.ui.message = format!("Saved {}", path.display());
            }
            Theme | Font(_) | Restore => {
                let profile = &mut self.ui.profile;
                match cmd {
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
                    title(&tab.panes[tab.focus], cx)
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
                    list = list.child(format!("{} entries", files.len()));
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
                        .child("Save to keep changes"),
                );
            }
            Some(Panel::Bookmarks) => {
                let mut r = row("bookmarks");
                if self.ui.profile.bookmarks.is_empty() {
                    r = r.child("Use ★ Add to save the focused connection")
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
            root = root
                .child(div().flex_none().px_3().text_xs().child(form.hint()))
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
                            format!("⠿  {}{badges}", title(pane, cx)),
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
                    .child(status.to_string()),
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
