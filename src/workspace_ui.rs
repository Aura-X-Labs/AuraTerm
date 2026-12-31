mod bookmarks;
mod drop_zone;
use drop_zone::DropZone;
mod input_bar;
mod menu;
mod preferences;
#[cfg(target_os = "macos")]
pub(crate) use menu::mac;
mod new_session;
#[cfg(feature = "ssh")]
mod ssh_dialog;
mod studio;
mod titlebar;
use new_session::{Picker, Protocol};
#[cfg(feature = "workflows")]
mod tools;
use super::*;
use crate::field::Field;
use crate::i18n::Language;
#[cfg(feature = "ssh")]
use auraterm_native::ssh::{Prompt, Question, SshPort};
use auraterm_native::transport::route::{Route, valid_pin};
use auraterm_native::{
    layout::{Divider, Edge},
    profile::{self, Profile},
    transport::{Endpoint, MAC_SANDBOX, SHELL_DISABLED},
    workspace::MAX_PANES_PER_TAB,
};
use gpui::{MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, canvas, relative};
use serde_json::{Value, json};
use std::path::PathBuf;

#[cfg(windows)]
pub(crate) fn menu_shortcut(key: &gpui::Keystroke) -> bool {
    let m = key.modifiers;
    key.key == "f10" && m.control && m.shift && !m.alt && !m.platform
}

#[derive(Default)]
struct LoginPlan {
    bookmark: Option<String>,
    #[cfg(feature = "ssh")]
    inputs: Vec<auraterm_native::ssh::LoginInput>,
    #[cfg(feature = "workflows")]
    remember: bool,
}

// Keep the destination with each draft, including host verification retries.
// Dropping a draft must never change where the next session opens.
#[derive(Clone, Copy, PartialEq)]
enum Placement {
    NewTab,
    Replace,
    Split(gpui::EntityId, Edge),
}

impl Placement {
    fn install<T>(self, tabs: &mut Workspace<T>, pane: T, placeholder: bool) {
        match self {
            Self::Split(_, edge) => tabs.split(pane, edge),
            Self::NewTab if !placeholder => tabs.add(pane),
            Self::Replace | Self::NewTab => {
                let tab = &mut tabs.tabs[tabs.active];
                tab.panes[tab.focus] = pane;
            }
        }
    }
}

enum Form {
    Studio(studio::Input),
    #[cfg(feature = "workflows")]
    Tool(tools::Tool),
    Target(Protocol, Vec<String>, Placement),
    Find,
    Bookmark,
    Rename(usize),
    Title,
    Pin(Route, Placement, LoginPlan),
    #[cfg(feature = "ssh")]
    Login(Prompt),
}
impl Form {
    fn hint(&self) -> &'static str {
        match self {
            #[cfg(feature = "workflows")]
            Self::Tool(t) => t.2,
            Self::Studio(i) => i.hint(),
            Self::Target(protocol, ..) => protocol.hint(),
            Self::Find => "Search history  ·  F3 next  ·  Shift F3 previous",
            Self::Bookmark => "Bookmark name",
            Self::Rename(_) => "Rename bookmark",
            Self::Title => "Pane title",
            Self::Pin(..) => "Enter the verified SHA256 host fingerprint",
            #[cfg(feature = "ssh")]
            Self::Login(p) => match p.question {
                #[cfg(feature = "workflows")]
                Question::NativeMaster(false) => "Master password",
                #[cfg(feature = "workflows")]
                Question::NativeMaster(true) => "Could not unlock credentials",
                #[cfg(feature = "workflows")]
                Question::Master(false) => "Legacy master password · Leave blank for manual login",
                #[cfg(feature = "workflows")]
                Question::Master(true) => "Unlock failed · Retry master password or leave blank",
                #[cfg(feature = "workflows")]
                Question::BookmarkPassword(_, true) => {
                    "Saved password rejected · Enter a new password"
                }
                #[cfg(feature = "workflows")]
                Question::BookmarkPassword(_, false) => "SSH password",
                #[cfg(feature = "workflows")]
                Question::Notice(message) => message,
                Question::Password => "SSH password",
                Question::Passphrase => "Private key passphrase",
                Question::KeyFile => "Choose SSH key",
                Question::Challenge(_) => "SSH verification",
            },
        }
    }
}
#[derive(Clone, Copy, PartialEq)]
enum Cmd {
    Studio(studio::Op),
    Menu(menu::Page),
    #[cfg(any(windows, target_os = "macos"))]
    SearchBookmarks,
    Manual,
    Shortcuts,
    About,
    #[cfg(windows)]
    Quit,
    #[cfg(feature = "workflows")]
    Panel(tools::Panel),
    #[cfg(feature = "workflows")]
    RevealShare,
    #[cfg(feature = "workflows")]
    DiscardContext,
    #[cfg(feature = "workflows")]
    ClosePanel,
    #[cfg(feature = "workflows")]
    AiSettings,
    #[cfg(feature = "workflows")]
    Results,
    #[cfg(feature = "workflows")]
    Run(usize, tools::Tool),
    #[cfg(feature = "workflows")]
    Browse(Option<usize>),
    #[cfg(feature = "workflows")]
    FilePage(usize),
    #[cfg(feature = "workflows")]
    ClearTools,
    #[cfg(feature = "workflows")]
    CopyTools,
    Act(Action),
    Palette,
    NewSession,
    ToggleInput,
    QuickCommands,
    QuickFilter(input_bar::Filter),
    Target(Protocol),
    Split(Edge),
    Arrange(menu::Arrange),
    Ssh,
    OpenLink,
    CopyLinkAddress,
    CopySelection,
    PasteClipboard,
    ClearScreen,
    Reconnect,
    Disconnect,
    Title,
    Mark(usize),
    Broadcast,
    Find,
    Repeat(bool),
    Save,
    Bookmarks,
    ManageBookmarks,
    Settings,
    Bookmark,
    Open(usize),
    Rename(usize),
    #[cfg(feature = "workflows")]
    AutoUnlock,
    #[cfg(feature = "workflows")]
    Remember,
    #[cfg(feature = "workflows")]
    Forget(usize),
    ConfirmDelete(usize),
    Delete(usize),
    Theme,
    Font(i8),
    Submit,
    Cancel,
}
enum Drag {
    Input(Pixels, f32),
    Move(usize, usize, Point<Pixels>),
    Resize(Divider),
}

#[derive(Default)]
pub(super) struct Ui {
    studio: studio::Studio,
    pub path: Option<PathBuf>,
    #[cfg(feature = "workflows")]
    tools: tools::Tools,
    #[cfg(feature = "workflows")]
    hub: menu::Hub,
    profile: Profile,
    #[cfg(feature = "workflows")]
    master: Arc<auraterm_native::ssh::MasterUnlock>,
    #[cfg(feature = "workflows")]
    changing_unlock: bool,
    #[cfg(feature = "workflows")]
    native_master: Arc<auraterm_native::ssh::MasterUnlock>,
    #[cfg(feature = "workflows")]
    legacy_login: bool,
    imported: bool,
    bookmarks: Option<bookmarks::Sidebar>,
    preferences: Option<preferences::Dialog>,
    menu: Option<menu::Dropdown>,
    #[cfg(target_os = "macos")]
    menu_language: Option<Language>,
    tab_strip: titlebar::TabStrip,
    input: input_bar::InputBar,
    picker: Option<Picker>,
    recent: new_session::History,
    #[cfg(feature = "ssh")]
    ssh_dialog: Option<ssh_dialog::SshDialog>,
    form: Option<(Form, Entity<Field>)>,
    message: String,
    query: String,
    history_task: Option<gpui::Task<()>>,
    live: bool,
    drag: Option<Drag>,
    drop_zone: Option<DropZone>,
    area: Bounds<Pixels>,
}

fn make_broker(port: impl LocalTerminalPort + 'static) -> Arc<PtyBroker> {
    Arc::new(PtyBroker::new(
        Box::new(port),
        Arc::new(TerminalEventHub::new()),
    ))
}

impl Ui {
    // Imported previews are drafts until the explicit workspace Save action.
    fn edit_bookmark(
        &mut self,
        change: impl FnOnce(&mut Profile) -> Result<String, String>,
    ) -> Result<(), String> {
        let mut next = self.profile.clone();
        let id = change(&mut next)?;
        if !self.imported
            && let Some(path) = &self.path
        {
            next.save_bookmark(path, &id)?;
        }
        self.install_profile(next);
        Ok(())
    }

    // Only called after persistence succeeds. A cleanup error must never restore
    // stale bookmarks in memory or cause a successful edit to be submitted twice.
    fn install_profile(&mut self, next: Profile) {
        #[cfg(feature = "workflows")]
        let removed = {
            let retained = next
                .bookmarks
                .iter()
                .filter_map(|v| v["id"].as_str())
                .collect::<std::collections::HashSet<_>>();
            self.profile
                .bookmarks
                .iter()
                .filter_map(|b| {
                    let id = b["id"].as_str()?;
                    if retained.contains(id) {
                        return None;
                    }
                    self.bookmark_login(id, false)
                })
                .collect::<Vec<_>>()
        };
        self.profile = next;
        if let Some(sidebar) = &mut self.bookmarks {
            sidebar.removing = None;
        }
        #[cfg(feature = "workflows")]
        for login in removed {
            if login.forget().is_err() {
                self.message = "Bookmarks saved · Could not remove a saved login".into();
            }
        }
    }

    fn add_bookmark(&mut self, name: &str, target: &Endpoint) -> Result<(), String> {
        self.edit_bookmark(|next| {
            next.bookmark(name, target)?;
            next.bookmarks
                .last()
                .and_then(|b| b["id"].as_str())
                .map(str::to_owned)
                .ok_or_else(|| "Bookmark changed".into())
        })
    }

    fn change_bookmark(&mut self, index: usize, name: Option<&str>) -> Result<(), String> {
        self.edit_bookmark(|next| {
            let id = next
                .bookmarks
                .get(index)
                .and_then(|b| b["id"].as_str())
                .filter(|id| !id.is_empty())
                .ok_or("Bookmark changed")?
                .to_owned();
            if next.bookmarks.iter().filter(|b| b["id"] == id).count() != 1 {
                return Err("Bookmark changed".into());
            }
            if let Some(name) = name {
                if name.trim().is_empty() {
                    return Err("Enter a bookmark name".into());
                }
                next.bookmarks[index]["name"] = json!(name.trim());
            } else {
                next.bookmarks.remove(index);
            }
            Ok(id)
        })
    }

    #[cfg(feature = "workflows")]
    fn bookmark_login(
        &self,
        id: &str,
        remember: bool,
    ) -> Option<auraterm_native::ssh::BookmarkLogin> {
        if self.imported || id.is_empty() {
            return None;
        }
        let mut items = self.profile.bookmarks.iter().filter(|b| b["id"] == id);
        let b = items.next()?;
        if items.next().is_some() || b["protocol"].as_str().unwrap_or("ssh") != "ssh" {
            return None;
        }
        Some(
            auraterm_native::ssh::BookmarkLogin::new(
                self.path.as_ref()?,
                id,
                self.legacy_login && b["skipLegacyLogin"] != true,
                self.master.clone(),
                remember,
            )
            .with_vault(auraterm_native::ssh::Vault::new(
                self.path.as_ref()?,
                self.native_master.clone(),
            )),
        )
    }

    #[cfg(feature = "workflows")]
    fn forget_login(&mut self, index: usize) -> Result<(), String> {
        let Some(id) = self.profile.bookmarks[index]["id"]
            .as_str()
            .map(str::to_owned)
        else {
            return Ok(());
        };
        if let Some(login) = self.bookmark_login(&id, false) {
            self.edit_bookmark(|next| {
                next.bookmarks[index]["skipLegacyLogin"] = json!(true);
                Ok(id)
            })?;
            login.forget()?;
            self.message = "Saved login removed for this bookmark".into();
        }
        Ok(())
    }

    #[cfg(feature = "workflows")]
    fn save_login_bookmark(&mut self, config: &Value) -> Result<(), String> {
        let Some(id) = config["savedConnectionId"].as_str() else {
            return Ok(());
        };
        let path = self.path.as_ref().ok_or("No workspace in this mode")?;
        let mut next = self.profile.clone();
        let b = next
            .bookmarks
            .iter_mut()
            .find(|v| v["id"] == id)
            .ok_or("Bookmark changed")?;
        let route = Route::from_config(config)?;
        let original = Route::from_config(b)?;
        if original.hosts().count() != route.hosts().count()
            || !original.hosts().zip(route.hosts()).all(|(a, b)| {
                a.host == b.host
                    && a.port == b.port
                    && a.user == b.user
                    && a.auth_type == b.auth_type
                    && (a.host_fingerprint.is_empty() || a.host_fingerprint == b.host_fingerprint)
            })
        {
            return Err("Bookmark changed".into());
        }
        b["hostFingerprint"] = json!(route.target.host_fingerprint);
        for (i, hop) in route.jump_hosts.iter().enumerate() {
            b["jumpHosts"][i]["hostFingerprint"] = json!(hop.host_fingerprint);
        }
        next.save_bookmark(path, id)?;
        self.profile = next;
        Ok(())
    }

    fn ssh_dialog_open(&self) -> bool {
        #[cfg(feature = "ssh")]
        {
            self.ssh_dialog.is_some()
        }
        #[cfg(not(feature = "ssh"))]
        {
            false
        }
    }
    pub fn load(args: &[String]) -> Result<(Self, Option<Workspace<Value>>), String> {
        let mut ui = Self::default();
        let path = match args {
            [] => profile::default_path(),
            [flag, file] if flag == "--profile" => Some(PathBuf::from(file)),
            [flag, settings, bookmarks] if flag == "--import" => {
                ui.imported = true;
                ui.profile = Profile::import(
                    profile::read(settings.as_ref())?,
                    profile::read(bookmarks.as_ref())?,
                )?;
                if let Some(s) = ui.profile.settings.as_object_mut() {
                    s.remove("shellPath");
                }
                ui.message =
                    "Imported a copy · Review before saving · Reconnect external sessions manually"
                        .into();
                ui.path = profile::default_path();
                if let Some(path) = &ui.path {
                    ui.profile.observe_import_target(path)?;
                }
                let tabs = ui.profile.restore()?;
                return Ok((ui, tabs));
            }
            _ => return Ok((ui, None)),
        };
        #[cfg(feature = "workflows")]
        if args.is_empty()
            && let Some(file) = &path
        {
            ui.legacy_login = true;
            ui.native_master =
                Arc::new(auraterm_native::ssh::MasterUnlock::for_native_profile(file));
            ui.master = Arc::new(auraterm_native::ssh::MasterUnlock::for_default_profile(
                file,
            ));
            match auraterm_native::migration::migrate_default(file) {
                Ok(true) => {
                    ui.studio.page = Some(studio::Page::Migration);
                    ui.message =
                        "Previous settings and bookmarks imported · Open a bookmark to sign in"
                            .into()
                }
                Err(e) => ui.message = format!("Migration failed · {e}"),
                Ok(false) => {}
            }
        }
        if let Some(file) = &path
            && file.try_exists().map_err(|e| e.to_string())?
        {
            ui.profile = Profile::load(file)?;
        }
        ui.recent = new_session::History::load(path.as_deref());
        ui.path = path;
        let tabs = ui.profile.restore()?;
        if ui.message.is_empty() && tabs.is_some() {
            ui.message = "Workspace restored · Reconnect external sessions manually".into()
        } else if MAC_SANDBOX && ui.message.is_empty() {
            ui.message = "Choose + to start a session · Save keeps your workspace".into()
        }
        Ok((ui, tabs))
    }
    #[cfg(feature = "ssh")]
    fn tools_modal(&self) -> bool {
        #[cfg(feature = "workflows")]
        {
            self.tools.editor.is_some()
        }
        #[cfg(not(feature = "workflows"))]
        {
            false
        }
    }
    pub(super) fn pane_config(&self, refresh_services: bool) -> PaneConfig<'_> {
        // Display changes never need disk access or a reset of the output matchers.
        #[cfg(feature = "workflows")]
        let prefs = auraterm_native::workflows::current()
            .filter(|_| refresh_services)
            .and_then(|flow| flow.pane_preferences().ok());
        #[cfg(not(feature = "workflows"))]
        let _ = refresh_services;
        PaneConfig {
            profile: &self.profile,
            language: Language::from_settings(&self.profile.settings),
            #[cfg(feature = "workflows")]
            prefs,
        }
    }
    pub fn local(&self, broker: &Arc<PtyBroker>, next: &mut usize, cx: &mut App) -> Entity<Pane> {
        self.pane_config(true).local(broker, next, cx)
    }
    pub fn launch(
        &self,
        tabs: Option<Workspace<Value>>,
        broker: &Arc<PtyBroker>,
        next: &mut usize,
        cx: &mut App,
    ) -> Workspace<Entity<Pane>> {
        let config = self.pane_config(true);
        let Some(records) = tabs else {
            return Workspace::new(config.local(broker, next, cx));
        };
        records.map(|record| {
            let session = &record["session"];
            if session["protocol"] == "local" && session["startOffline"] != true {
                config.start(broker, next, record.clone(), cx)
            } else {
                config.start(
                    &make_broker(Endpoint::Inactive("Offline · Reconnect to start".into())),
                    next,
                    record.clone(),
                    cx,
                )
            }
        })
    }
}

// One snapshot per launch, split batch or preferences refresh.
pub(super) struct PaneConfig<'a> {
    profile: &'a Profile,
    language: Language,
    #[cfg(feature = "workflows")]
    prefs: Option<auraterm_native::workflows::PanePreferences>,
}

impl PaneConfig<'_> {
    pub(super) fn local(
        &self,
        broker: &Arc<PtyBroker>,
        next: &mut usize,
        cx: &mut App,
    ) -> Entity<Pane> {
        self.start(broker, next, local_record(), cx)
    }

    fn start(
        &self,
        broker: &Arc<PtyBroker>,
        next: &mut usize,
        mut record: Value,
        cx: &mut App,
    ) -> Entity<Pane> {
        if MAC_SANDBOX && record["session"]["protocol"] == "local" {
            record["title"] = json!("New connection");
        }
        let pane = start_pane(
            broker,
            next,
            self.profile.settings["shellPath"].as_str(),
            record,
            #[cfg(feature = "workflows")]
            self.prefs.as_ref(),
            cx,
        );
        pane.update(cx, |p, cx| self.display(p, cx));
        pane
    }

    fn display(&self, pane: &mut Pane, cx: &mut Context<Pane>) {
        pane.configure(
            &self.profile.settings,
            self.profile.font_size(),
            self.profile.light(),
            self.language,
            cx.text_system(),
        );
        cx.notify();
    }
}

impl Desktop {
    fn refresh_panes(&self, refresh_services: bool, cx: &mut App) {
        let config = self.ui.pane_config(refresh_services);
        for pane in self.tabs.tabs.iter().flat_map(|t| &t.panes) {
            pane.update(cx, |p, cx| {
                #[cfg(feature = "workflows")]
                if let Some(prefs) = &config.prefs {
                    p.configure_services(prefs);
                }
                config.display(p, cx)
            });
        }
    }

    fn disarm(&mut self, cx: &mut Context<Self>) {
        if self.ui.live {
            self.tabs.focused().update(cx, |p, cx| {
                p.recipients.clear();
                p.broadcast_error = None;
                cx.notify();
            });
            self.ui.message.clear();
            self.ui.live = false;
        }
    }
    pub fn reset_input(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.ui.history_task = None;
        self.disarm(cx);
        self.ui.menu = None;
        #[cfg(feature = "workflows")]
        {
            self.ui.tools.editor = None;
        }
        self.ui.drag = None;
        self.ui.drop_zone = None;
        self.ui.form = None;
        #[cfg(feature = "ssh")]
        {
            self.ui.ssh_dialog = None;
        }
        self.ui.message.clear();
        self.tabs.focused().read(cx).focus.focus(w);
    }
    fn prompt(&mut self, form: Form, value: String, w: &mut Window, cx: &mut Context<Self>) {
        self.reset_input(w, cx);
        let f = cx.new(|cx| Field::new(value, cx));
        if matches!(form, Form::Studio(_)) {
            f.update(cx, |field, _| field.literal = true);
        }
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
        let target = self.tabs.focused().downgrade();
        let (ready, screen, previous, interaction) = self.tabs.focused().update(cx, |pane, cx| {
            cx.notify();
            (
                pane.after_layout(),
                pane.session.screen.clone(),
                if repeat { pane.hit } else { None },
                pane.interaction,
            )
        });
        let query: Arc<str> = self.ui.query.as_str().into();
        self.ui.message = "Searching history…".into();
        // Replacing this task cancels the old scan at the next yield. Keep
        // only the screen alive, never the pane or its PTY lease.
        self.ui.history_task = Some(cx.spawn(async move |desktop, cx| {
            if ready.recv().await.is_err() {
                return;
            }
            for attempt in 0..3 {
                let screen = screen.clone();
                let query = query.clone();
                let (search, hit) = cx
                    .background_executor()
                    .spawn(async move {
                        let mut search = screen
                            .lock_recover()
                            .model
                            .search(&query, previous, reverse);
                        loop {
                            let result = screen.lock_recover().model.scan(&mut search);
                            if let std::task::Poll::Ready(hit) = result {
                                return (search, hit);
                            }
                            futures_lite::future::yield_now().await;
                        }
                    })
                    .await;
                // Check the revision at the actual commit point. A resize or
                // incoming PTY output can race the handoff to the UI thread.
                let retry = desktop.update(cx, |d, cx| {
                    if d.ui.message != "Searching history…" {
                        return false;
                    }
                    let pane = d.tabs.focused();
                    if pane.downgrade() != target || pane.read(cx).interaction != interaction {
                        d.ui.message.clear();
                    } else {
                        let found = pane.update(cx, |p, cx| {
                            let found = p.apply_search(&search, hit);
                            cx.notify();
                            found
                        });
                        d.ui.message = match found {
                            Some(true) => "Match · F3 next · Shift F3 previous",
                            Some(false) => "No match",
                            None if attempt < 2 => return true,
                            None => "History changed · F3 to retry",
                        }
                        .into();
                    }
                    cx.notify();
                    false
                });
                if !matches!(retry, Ok(true)) {
                    break;
                }
            }
        }));
    }
    fn connect_bookmark(
        &mut self,
        i: usize,
        placement: Placement,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let mut b = self.ui.profile.bookmarks[i].clone();
        if b["protocol"].is_null() {
            b["protocol"] = json!("ssh")
        }
        let endpoint = Endpoint::from_session(&b)?;
        let plan = LoginPlan {
            bookmark: b["id"].as_str().map(str::to_owned),
            ..LoginPlan::default()
        };
        self.connect_with_input(endpoint, placement, plan, w, cx)
    }

    fn connect(
        &mut self,
        target: Endpoint,
        placement: Placement,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.connect_with_input(target, placement, LoginPlan::default(), w, cx)
    }

    fn connect_with_input(
        &mut self,
        target: Endpoint,
        placement: Placement,
        plan: LoginPlan,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.reset_input(w, cx);
        if let Placement::Split(id, _) = placement {
            self.check_split_target(id)?;
        }
        if MAC_SANDBOX && target == Endpoint::Local {
            return Err(SHELL_DISABLED.into());
        }
        #[cfg(feature = "ssh")]
        let mut prompts = None;
        let mut device = None;
        let broker = if let Endpoint::Ssh(route) = &target {
            if route.hosts().any(|h| h.host_fingerprint.is_empty()) {
                self.prompt(
                    Form::Pin(route.clone(), placement, plan),
                    String::new(),
                    w,
                    cx,
                );
                return Ok(());
            }
            #[cfg(feature = "ssh")]
            {
                let (port, rx) = SshPort::with_logins(route.clone(), plan.inputs);
                #[cfg(feature = "workflows")]
                let port = {
                    let mut port = port;
                    port.set_bookmark(
                        plan.bookmark
                            .as_deref()
                            .and_then(|id| self.ui.bookmark_login(id, plan.remember)),
                    );
                    port
                };
                prompts = Some(rx);
                make_broker(port)
            }
            #[cfg(not(feature = "ssh"))]
            return Err("Build with --features ssh".into());
        } else if matches!(
            target,
            Endpoint::Serial(..) | Endpoint::Rfc(..) | Endpoint::Tcp(..)
        ) {
            let (port, ctrl) = auraterm_native::transport::Device::port(target.clone());
            device = Some(ctrl);
            make_broker(port)
        } else if target == Endpoint::Local && self.label == "Local" {
            // Local bookmarks and reconnects must use the same adapter as new
            // tabs. In smoke windows this keeps personal login scripts out.
            self.broker.clone()
        } else {
            make_broker(target.clone())
        };
        let mut record = if placement == Placement::Replace {
            self.tabs.focused().read(cx).record.clone()
        } else {
            json!({"id":profile::unique_id(),"title":target.title(),"session":target.session()})
        };
        if let Endpoint::Ssh(route) = &target {
            let c = &mut record["session"]["sshConfig"];
            if let Some(id) = &plan.bookmark {
                c["savedConnectionId"] = json!(id);
                if let Some(book) = self
                    .ui
                    .profile
                    .bookmarks
                    .iter()
                    .find(|b| b["id"] == id.as_str())
                {
                    c["savedConnectionGroup"] = book["group"].clone();
                }
            }
            c["hostFingerprint"] = json!(route.target.host_fingerprint);
            c["jumpHosts"] = json!(route.jump_hosts);
        }
        let p = self
            .ui
            .pane_config(true)
            .start(&broker, &mut self.next, record, cx);
        #[cfg(feature = "ssh")]
        if let Some(rx) = prompts {
            Self::watch_login(p.downgrade(), rx, w, cx);
        }
        p.update(cx, |pane, _| pane.device = device);
        self.track_recent(&p, target, plan.bookmark, cx);
        let placeholder =
            MAC_SANDBOX && self.tabs.focused().read(cx).record["session"]["protocol"] == "local";
        placement.install(&mut self.tabs, p, placeholder);

        self.tabs.focused().read(cx).focus.focus(w);
        Ok(())
    }

    fn submit(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        if let Some((Form::Studio(_), field)) = &self.ui.form
            && let Some(error) = field.read(cx).input_error
        {
            return Err(error.into());
        }
        let Some((form, field)) = self.ui.form.take() else {
            return Ok(());
        };
        let input = field.update(cx, |f, _| f.take_text());
        self.reset_input(w, cx);
        #[cfg(feature = "ssh")]
        if let Form::Login(p) = form {
            #[cfg(feature = "workflows")]
            if let Question::BookmarkPassword(flag, _) = &p.question
                && flag.load(Ordering::Acquire)
                && self
                    .ui
                    .save_login_bookmark(
                        &self.tabs.focused().read(cx).record["session"]["sshConfig"],
                    )
                    .is_err()
            {
                flag.store(false, Ordering::Release);
                self.ui.message =
                    "Bookmark could not be saved · Password will not be remembered".into();
            }
            return p.reply.send(input).map_err(|_| "SSH prompt expired".into());
        }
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
            Form::Target(protocol, _, placement) => {
                let endpoint = protocol.parse(text);
                match endpoint {
                    Ok(ep) => self.connect(ep, placement, w, cx)?,
                    Err(e) => {
                        self.prompt(form, input, w, cx);
                        return Err(e);
                    }
                }
            }
            Form::Pin(mut route, placement, plan) => {
                if !valid_pin(text) {
                    self.prompt(Form::Pin(route, placement, plan), String::new(), w, cx);
                    return Err("Invalid SSH host fingerprint".into());
                }
                let host = route
                    .jump_hosts
                    .iter_mut()
                    .find(|h| h.host_fingerprint.is_empty())
                    .unwrap_or(&mut route.target);
                host.host_fingerprint = text.into();
                self.connect_with_input(Endpoint::Ssh(route), placement, plan, w, cx)?
            }
            #[cfg(feature = "ssh")]
            Form::Login(_) => unreachable!(),
            Form::Studio(op) => {
                if let Err(e) = self.submit_studio(op, text, w, cx) {
                    self.prompt(Form::Studio(op), input, w, cx);
                    return Err(e);
                }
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
                self.ui.add_bookmark(text, &ep)?;
                let sidebar = bookmarks::Sidebar::new(cx);
                sidebar.scroll.scroll_to_bottom();
                self.ui.bookmarks = Some(sidebar);
            }
            Form::Rename(i) => self.ui.change_bookmark(i, Some(text))?,
        }
        Ok(())
    }
    fn command(&mut self, cmd: Cmd, w: &mut Window, cx: &mut Context<Self>) {
        #[cfg(feature = "workflows")]
        if self.ui.tools.editor.is_some() {
            return;
        }
        if self.ui.preferences.is_some() {
            #[cfg(feature = "workflows")]
            if !matches!(cmd, Cmd::AutoUnlock) {
                return;
            }
            #[cfg(not(feature = "workflows"))]
            return;
        }
        if let Cmd::Menu(page) = cmd {
            self.show_menu(page, w, cx);
            return;
        }
        if matches!(cmd, Cmd::OpenLink | Cmd::CopyLinkAddress) {
            self.pane_link_command(cmd, w, cx);
            return;
        }
        #[cfg(windows)]
        if self.edit_field(cmd, w, cx) {
            return;
        }
        if self.ui.menu.is_some() {
            self.dismiss_menu(w, cx);
        }
        if let Some((Form::Find, field)) = &self.ui.form
            && matches!(cmd, Cmd::Find | Cmd::Repeat(_))
        {
            let field = field.read(cx);
            if matches!(cmd, Cmd::Find) || field.composing() || field.text.is_empty() {
                field.focus.focus(w);
                return;
            }
            self.ui.query.clone_from(&field.text);
        }
        let preserve_form = matches!(cmd, Cmd::NewSession | Cmd::Submit | Cmd::Cancel);
        #[cfg(feature = "workflows")]
        let preserve_form = preserve_form
            || matches!(
                cmd,
                Cmd::Results | Cmd::ClearTools | Cmd::CopyTools | Cmd::Remember | Cmd::AutoUnlock
            );
        if self.ui.form.is_some() && !preserve_form {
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
        if !matches!(cmd, Broadcast | QuickFilter(_)) {
            self.disarm(cx)
        }
        let current = self.tabs.focused().clone();
        match cmd {
            Menu(_) | OpenLink | CopyLinkAddress => {
                unreachable!("menu actions are handled before dismissal")
            }
            #[cfg(any(windows, target_os = "macos"))]
            SearchBookmarks => {
                let sidebar = self
                    .ui
                    .bookmarks
                    .get_or_insert_with(|| bookmarks::Sidebar::new(cx));
                sidebar.filter.read(cx).focus.focus(w);
            }
            Manual => cx.open_url(menu::USER_MANUAL_URL),
            Shortcuts | About => self.show_help(matches!(cmd, Shortcuts), w, cx),
            #[cfg(windows)]
            Quit => w.remove_window(),
            QuickFilter(filter) => self.ui.input.select_filter(filter),
            #[cfg(feature = "workflows")]
            Panel(panel) => {
                self.close_studio(cx);
                self.open_tool_panel(panel, w, cx)?
            }
            Studio(op) => self.run_studio(op, w, cx)?,
            #[cfg(feature = "workflows")]
            RevealShare => self.reveal_share(w, cx)?,
            #[cfg(feature = "workflows")]
            DiscardContext => self.ui.tools.excerpt = None,
            #[cfg(feature = "workflows")]
            ClosePanel => self.ui.tools.panel = None,
            #[cfg(feature = "workflows")]
            AiSettings => self.open_ai_settings(w, cx),
            #[cfg(feature = "workflows")]
            Results => {
                if self.ui.tools.output.is_empty() {
                    self.ui.message = "No tool results yet".into();
                } else {
                    self.ui.tools.visible = !self.ui.tools.visible;
                }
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
            Run(group, t) => self.launch_tool(group, t, w, cx)?,
            ToggleInput => self.toggle_input(w, cx),
            QuickCommands => self.open_editor(None, w, cx),
            Palette => self.open_palette(w, cx),
            NewSession => self.open_picker(w, cx),
            Target(protocol) => self.prompt_target(protocol, Placement::NewTab, w, cx),
            Act(a) => self.act(a, w, cx),
            Cancel => self.reset_input(w, cx),
            Submit => self.submit(w, cx)?,
            Split(edge) => self.show_split_menu(edge, w, cx)?,
            Arrange(action) => self.arrange(action, w, cx)?,
            Title => self.prompt(Form::Title, title(&current, cx), w, cx),
            #[cfg(feature = "ssh")]
            Ssh => self.open_ssh(None, Placement::NewTab, w, cx),
            #[cfg(not(feature = "ssh"))]
            Ssh => return Err("Build with --features ssh".into()),
            Disconnect => {
                current.read(cx).session.disconnect();
                self.ui.message = "Disconnected · Use Reconnect to start a new session".into()
            }
            CopySelection => current.update(cx, |p, cx| p.copy(cx))?,
            PasteClipboard => current.update(cx, |p, cx| p.paste(cx))?,
            ClearScreen => current.update(cx, |p, cx| p.clear(cx)),
            Reconnect => {
                if MAC_SANDBOX && current.read(cx).record["session"]["protocol"] == "local" {
                    self.open_picker(w, cx);
                    return Ok(());
                }
                if self.label != "Local" {
                    return Err("Reconnect from the main window".into());
                }
                let session = &current.read(cx).record["session"];
                let plan = LoginPlan {
                    bookmark: session["sshConfig"]["savedConnectionId"]
                        .as_str()
                        .map(str::to_owned),
                    #[cfg(feature = "ssh")]
                    inputs: vec![],
                    #[cfg(feature = "workflows")]
                    remember: false,
                };
                self.connect_with_input(
                    Endpoint::from_session(session)?,
                    Placement::Replace,
                    plan,
                    w,
                    cx,
                )?
            }
            Find => self.prompt(Form::Find, String::new(), w, cx),
            Repeat(_) if self.ui.query.is_empty() => self.prompt(Form::Find, String::new(), w, cx),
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
            Settings | ManageBookmarks => {
                self.open_preferences(matches!(cmd, ManageBookmarks), w, cx)
            }
            Bookmarks => self.toggle_bookmarks(w, cx),
            Bookmark => self.prompt(Form::Bookmark, String::new(), w, cx),
            Open(i) => self.connect_bookmark(i, Placement::NewTab, w, cx)?,
            Rename(i) => self.prompt(
                Form::Rename(i),
                self.ui.profile.bookmarks[i]["name"]
                    .as_str()
                    .unwrap_or("")
                    .into(),
                w,
                cx,
            ),
            #[cfg(feature = "workflows")]
            AutoUnlock => {
                let master = self.ui.master.clone();
                if !self.ui.changing_unlock
                    && let Some(previous) = master.enabled()
                {
                    self.ui.changing_unlock = true;
                    cx.spawn(async move |view, cx| {
                        let result = cx
                            .background_executor()
                            .spawn(async move { master.set_enabled(!previous) })
                            .await;
                        let _ = view.update(cx, |d, cx| {
                            d.ui.changing_unlock = false;
                            d.ui.message = match result {
                                Err(message) => message,
                                Ok(()) if previous => {
                                    "Auto-unlock off · Master password removed from this device"
                                }
                                Ok(()) => {
                                    "Auto-unlock on · Only verified master passwords are remembered"
                                }
                            }
                            .into();
                            if let Some(dlg) = &mut d.ui.preferences {
                                dlg.message = d.ui.message.clone();
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                }
            }
            #[cfg(feature = "workflows")]
            Remember => {
                if let Some((
                    Form::Login(Prompt {
                        question: Question::BookmarkPassword(flag, _),
                        ..
                    }),
                    _,
                )) = &self.ui.form
                {
                    flag.fetch_xor(true, Ordering::AcqRel);
                }
            }
            #[cfg(feature = "workflows")]
            Forget(i) => self.ui.forget_login(i)?,
            ConfirmDelete(i) => {
                if let Some(sidebar) = &mut self.ui.bookmarks {
                    sidebar.removing = Some(i);
                }
            }
            Delete(i) => self.ui.change_bookmark(i, None)?,
            Save => {
                let path = self.ui.path.as_ref().ok_or("No workspace in this mode")?;
                let mut records = self.tabs.map(|p| p.read(cx).record.clone());
                if !records.retain(|p| {
                    !matches!(p["session"]["protocol"].as_str(), Some("assist" | "relay"))
                }) {
                    return Err("Guest sessions cannot be saved".into());
                }
                self.ui.profile.save(path, &records)?;
                self.ui.message = format!("Saved {}", path.display());
            }
            Theme | Font(_) => {
                let profile = &mut self.ui.profile;
                match cmd {
                    Theme => {
                        profile.settings["uiThemeMode"] =
                            json!(if profile.light() { "dark" } else { "light" })
                    }
                    Font(delta) => {
                        profile.settings["fontSize"] =
                            json!((profile.font_size() as i32 + delta as i32).clamp(8, 72))
                    }
                    _ => unreachable!(),
                }
                self.refresh_panes(false, cx);
            }
        }
        Ok(())
    }
    pub fn ui_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) -> bool {
        #[cfg(feature = "workflows")]
        if self.ui.tools.editor.is_some() {
            return self.editor_tool_key(e, w, cx);
        }
        if self.ui.preferences.is_some() {
            return self.preferences_key(e, w, cx);
        }
        if self.ui.input.dialog.is_some() {
            return self.editor_key(e, w, cx);
        }
        if self.ui.picker.is_some() {
            return self.picker_key(e, w, cx);
        }
        #[cfg(feature = "ssh")]
        if self.ui.ssh_dialog.is_some() {
            self.ssh_key(e, w, cx);
            // GPUI delivers ordinary text to the focused Field after key dispatch.
            return e.keystroke.modifiers.control
                || matches!(e.keystroke.key.as_str(), "escape" | "enter" | "tab");
        }
        #[cfg(windows)]
        if menu_shortcut(&e.keystroke) {
            if !e.is_held {
                if self.ui.menu.is_some() {
                    self.dismiss_menu(w, cx);
                } else {
                    self.command(Cmd::Menu(menu::Page::File), w, cx);
                }
            }
            return true;
        }
        if self.ui.menu.is_some() {
            self.menu_key(e, w, cx);
            return true;
        }
        if self.label == "Local" && self.ui.form.is_none() {
            let k = &e.keystroke;
            let m = k.modifiers;
            if m.shift
                && !m.alt
                && ((m.control && !m.platform && k.key == "k")
                    || (cfg!(target_os = "macos") && m.platform && !m.control && k.key == "p"))
            {
                if !e.is_held {
                    self.command(Cmd::Palette, w, cx)
                }
                return true;
            }
            let command =
                cfg!(target_os = "macos") && m.platform && !m.alt && !m.control && !m.shift;
            if (command || (m.control && m.shift && !m.alt)) && k.key == "n" {
                if !e.is_held {
                    self.command(Cmd::NewSession, w, cx);
                }
                return true;
            }
            if command && k.key == "t" {
                if !e.is_held {
                    self.command(
                        if MAC_SANDBOX {
                            Cmd::NewSession
                        } else {
                            Cmd::Act(Action::Add)
                        },
                        w,
                        cx,
                    );
                }
                return true;
            }
        }
        if self
            .ui
            .bookmarks
            .as_ref()
            .is_some_and(|bar| bar.filter.read(cx).focus.is_focused(w))
        {
            match e.keystroke.key.as_str() {
                "escape" | "tab" => self.tabs.focused().read(cx).focus.focus(w),
                "enter" if !e.is_held => {
                    if let Some(index) = self.first_matching_bookmark(cx) {
                        self.command(Cmd::Open(index), w, cx);
                    }
                }
                _ => return e.keystroke.modifiers.control,
            }
            cx.notify();
            return true;
        }
        if self.ui.input.focused(w, cx) {
            return self.input_key(e, w, cx);
        }
        if self.label != "Local" && self.ui.form.is_none() {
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
                "e" => Cmd::Split(Edge::Right),
                "o" => Cmd::Split(Edge::Bottom),
                "r" => Cmd::Reconnect,
                "x" => Cmd::Disconnect,
                #[cfg(feature = "workflows")]
                "p" if auraterm_native::workflows::current().is_some() => Cmd::Results,
                #[cfg(feature = "workflows")]
                "m" if auraterm_native::workflows::current().is_some() => {
                    Cmd::Menu(menu::Page::Tools)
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
#[cfg(feature = "workflows")]
fn ssh_available(pane: &Pane) -> bool {
    pane.record["session"]["protocol"] == "ssh"
        && pane.session.screen.lock_recover().status.is_empty()
        && auraterm_native::workflows::current().is_some_and(|flow| {
            auraterm_services::ssh::native_link::connected_now(&flow.app, &pane.session.id)
        })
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
    // Move GPUI focus and the workspace target together before a paste or
    // terminal mouse report. Changing panes also disarms the old broadcast.
    fn terminal_press(
        &mut self,
        target: gpui::EntityId,
        e: &MouseDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The layout may have changed since the last draw. Never paste into
        // a replacement session that happens to occupy the old slot.
        let tab = self.tabs.current();
        let Some(i) = tab.panes.iter().position(|p| p.entity_id() == target) else {
            self.tabs.focused().read(cx).focus.focus(w);
            return;
        };
        if tab.focus != i || self.ui.form.is_some() {
            self.act(Action::Focus(i), w, cx);
        } else {
            self.tabs.focused().read(cx).focus.focus(w);
        }
        if matches!(e.button, MouseButton::Middle | MouseButton::Right) {
            let pane = self.tabs.focused();
            let reported = pane.update(cx, |p, cx| p.auxiliary_press(e, cx));
            if !reported && e.button == MouseButton::Right {
                let link = pane.read(cx).link_at(e.position);
                self.show_pane_menu(i, e.position, link, w, cx);
            }
        }
    }

    fn begin_move(
        &mut self,
        tab: usize,
        pane: usize,
        e: &MouseDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        self.reset_input(w, cx);
        self.ui.drag = Some(Drag::Move(tab, pane, e.position));
        cx.notify();
    }
    fn point(&self, p: Point<Pixels>) -> (f32, f32) {
        let b = self.ui.area;
        (
            (p.x - b.left()) / b.size.width,
            (p.y - b.top()) / b.size.height,
        )
    }
    fn motion(&mut self, e: &MouseMoveEvent, w: &mut Window, cx: &mut Context<Self>) {
        if !e.dragging() {
            if self.ui.drag.take().is_some() {
                self.ui.drop_zone = None;
                cx.notify()
            }
            return;
        }
        if let Some(Drag::Input(start, height)) = self.ui.drag {
            self.set_height(height + f32::from(start - e.position.y), w, cx);
            return;
        }
        let (x, y) = self.point(e.position);
        if let Some(Drag::Move(t, i, _)) = self.ui.drag {
            let zone = DropZone::at(&self.tabs, (t, i), x, y);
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
        if matches!(self.ui.drag, Some(Drag::Input(..))) {
            self.persist_bar();
        }
        let Some(Drag::Move(t, i, start)) = self.ui.drag.take() else {
            return;
        };
        let (x, y) = self.point(e.position);
        if (start.x - e.position.x).abs() + (start.y - e.position.y).abs() < px(5.) {
            self.tabs.active = t;
            self.tabs.tabs[t].focus = i;
        } else {
            match DropZone::at(&self.tabs, (t, i), x, y) {
                Some(DropZone::Pane(dst, edge)) => {
                    self.tabs.relocate((t, i), (self.tabs.active, dst), edge);
                }
                Some(DropZone::Full) => self.ui.message = "16 panes per tab".into(),
                None => {}
            }
        }
        self.tabs.focused().read(cx).focus.focus(w);
        cx.notify();
    }
}

impl Render for Desktop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = Language::from_settings(&self.ui.profile.settings);
        #[cfg(windows)]
        self.refresh_overflow(window, lang, cx);
        let light = self.ui.profile.light();
        let (base, subtle, fg, accent, selected) = if light {
            (0xe9eef4, 0xfafcff, 0x223242, 0x006957, 0xc1eade)
        } else {
            (0x13191f, 0x202933, 0xc9d6df, 0x77dfc6, 0x20463e)
        };
        #[cfg(target_os = "macos")]
        if self.ui.menu_language != Some(lang) {
            mac::install_system_menu(lang, self.label == "Local", cx);
            self.ui.menu_language = Some(lang);
        }
        let input_bar = (self.label == "Local"
            && self.ui.profile.settings["showInputBar"] != false
            && self.ui.form.is_none())
        .then(|| self.input_bar(window, cx, lang, light));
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
            #[cfg(feature = "workflows")]
            let text = if matches!(cmd, Cmd::Browse(_)) {
                text
            } else {
                lang.tr(text)
            };
            #[cfg(not(feature = "workflows"))]
            let text = lang.tr(text);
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
        // Keyboard focus and the pane under the pointer can differ in a split.
        let link_modifier = window.modifiers().secondary();
        let mut root = div()
            .on_modifiers_changed(move |event, window, _| {
                if event.modifiers.secondary() != link_modifier {
                    window.refresh();
                }
            })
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
            .child(self.titlebar(window, cx));
        #[cfg(target_os = "macos")]
        {
            root = self.with_system_menu(root, cx);
        }
        let mut content = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden();
        if self.ui.live {
            content =
                content.child(row("broadcast").child(btn("Broadcast ON", Cmd::Broadcast, true)));
        }
        #[cfg(feature = "workflows")]
        let mut workflow_panel = div().flex().flex_col().flex_none();
        #[cfg(feature = "workflows")]
        if self.ui.tools.visible && !self.ui.tools.output.is_empty() {
            let header = div()
                .flex()
                .items_center()
                .h(px(32.))
                .px_3()
                .gap_2()
                .text_xs()
                .border_t_1()
                .border_color(rgb(subtle))
                .child(
                    div()
                        .flex_1()
                        .text_color(rgb(accent))
                        .child(lang.tr("Tool results")),
                )
                .child(btn("Copy", Cmd::CopyTools, false))
                .child(btn("Clear", Cmd::ClearTools, false))
                .child(btn("×", Cmd::Results, false));
            workflow_panel = workflow_panel.child(header);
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
        }
        if let Some((form, field)) = &self.ui.form {
            if let Form::Target(Protocol::Serial, ports, _) = form
                && !ports.is_empty()
            {
                let mut devices = row("serial-ports");
                for port in ports {
                    let name = port.clone();
                    devices = devices.child(chip(name.clone(), false).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |d, _, w, cx| {
                            cx.stop_propagation();
                            if let Some((Form::Target(Protocol::Serial, ..), field)) =
                                &mut d.ui.form
                            {
                                *field = cx.new(|cx| Field::new(format!("{name} "), cx));
                                field.read(cx).focus.focus(w);
                                cx.notify();
                            }
                        }),
                    ));
                }
                content = content.child(devices);
            }
            content = content
                .child(div().flex_none().px_3().text_xs().child({
                    let hint = lang.tr(form.hint());
                    match form {
                        Form::Pin(route, ..) => format!(
                            "{} · {hint}",
                            route
                                .hosts()
                                .find(|h| h.host_fingerprint.is_empty())
                                .unwrap_or(&route.target)
                                .label()
                        ),
                        #[cfg(feature = "ssh")]
                        Form::Login(p) => match &p.question {
                            Question::Challenge(text) => format!("{} · {hint} · {text}", p.label),
                            _ => format!("{} · {hint}", p.label),
                        },
                        _ => hint.to_owned(),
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
                        .children({
                            #[cfg(feature = "workflows")]
                            let action = match form {
                                Form::Login(Prompt {
                                    question: Question::Master(_),
                                    ..
                                }) => self.ui.master.enabled().map(|on| {
                                    btn(
                                        if on {
                                            "✓ Auto-unlock credentials"
                                        } else {
                                            "Auto-unlock credentials"
                                        },
                                        Cmd::AutoUnlock,
                                        on,
                                    )
                                }),
                                Form::Login(Prompt {
                                    question: Question::BookmarkPassword(flag, _),
                                    ..
                                }) => Some(btn(
                                    if flag.load(Ordering::Acquire) {
                                        "✓ Remember password"
                                    } else {
                                        "Remember password"
                                    },
                                    Cmd::Remember,
                                    flag.load(Ordering::Acquire),
                                )),
                                Form::Rename(i)
                                    if self.ui.profile.bookmarks[*i]["id"]
                                        .as_str()
                                        .and_then(|id| self.ui.bookmark_login(id, false))
                                        .is_some() =>
                                {
                                    Some(btn("Forget saved login", Cmd::Forget(*i), false))
                                }
                                _ => None,
                            };
                            #[cfg(not(feature = "workflows"))]
                            let action: Option<gpui::Div> = None;
                            action
                        })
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
            let target = pane.entity_id();
            let active = tab.focus == i;
            let marked = pane.read(cx).target;
            #[cfg(feature = "workflows")]
            let badges = auraterm_native::workflows::current()
                .and_then(|f| f.stream(&pane.read(cx).session.id).ok())
                .map(|s| s.badges())
                .unwrap_or_default();
            #[cfg(not(feature = "workflows"))]
            let badges = String::new();
            let split = tab.panes.len() > 1;
            let show_header = self.label == "Local" && (split || marked || !badges.is_empty());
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
                .flex()
                .flex_col()
                .overflow_hidden()
                .when(show_header || self.label != "Local", |f| {
                    f.p(px(2.)).border_1().border_color(rgb(color))
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |d, _, w, cx| {
                        if d.tabs.current().focus != i || d.ui.form.is_some() {
                            d.act(Action::Focus(i), w, cx)
                        }
                    }),
                );
            frame = frame.on_mouse_down(
                MouseButton::Right,
                cx.listener(move |d, e: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    // Output may scroll before the user chooses a menu action.
                    let link = d.tabs.current().panes[i].read(cx).link_at(e.position);
                    d.show_pane_menu(i, e.position, link, w, cx);
                }),
            );
            if show_header {
                frame = frame.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .flex_none()
                        .overflow_hidden()
                        .child(btn(if marked { "●" } else { "○" }, Cmd::Mark(i), marked))
                        .child(
                            chip(
                                format!("⠿  {}{badges}", display_title(pane, lang, cx)),
                                active,
                            )
                            .flex_initial()
                            .min_w_0()
                            .truncate()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener({
                                    let tab = self.tabs.active;
                                    move |d, e: &MouseDownEvent, w, cx| {
                                        d.begin_move(tab, i, e, w, cx)
                                    }
                                }),
                            ),
                        )
                        .when(split, |header| {
                            header.child(div().flex_1()).child(
                                div()
                                    .id(("close-pane", i))
                                    .flex_none()
                                    .size(px(22.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(rgb(selected)))
                                    .child(
                                        gpui::svg().path("close").size(px(14.)).text_color(rgb(fg)),
                                    )
                                    .tooltip(move |_, cx| {
                                        cx.new(|_| {
                                            titlebar::Hint(
                                                lang.tr("Close Pane").to_owned(),
                                                subtle,
                                                fg,
                                            )
                                        })
                                        .into()
                                    })
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(move |d, _, w, cx| {
                                        d.command(Cmd::Act(Action::CloseSplit(i)), w, cx)
                                    })),
                            )
                        }),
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
                        .on_any_mouse_down(cx.listener(move |d, e, w, cx| {
                            cx.stop_propagation();
                            d.terminal_press(target, e, w, cx);
                        }))
                        .child(pane.clone()),
                ),
            );
        }
        if let Some(zone) = self.ui.drop_zone
            && let Some(preview) = zone.preview(&tab.tree, lang, accent, base)
        {
            grid = grid.child(preview);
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
        content = content.child(grid);
        #[cfg(feature = "workflows")]
        if auraterm_native::workflows::current().is_some() {
            content = content.child(workflow_panel);
        }
        if let Some(bar) = input_bar {
            content = content.child(bar);
        }
        if self.ui.live || !self.ui.message.is_empty() {
            let status = if self.ui.live {
                let pane = self.tabs.focused().read(cx);
                if let Some(error) = &pane.broadcast_error {
                    error.clone()
                } else {
                    format!(
                        "{} ({})  {}",
                        lang.tr("Broadcast active · sending to all orange panes"),
                        pane.recipients.len() + 1,
                        self.ui.message
                    )
                }
            } else {
                lang.status(&self.ui.message)
            };
            content = content.child(
                div()
                    .flex_none()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(rgb(if self.ui.live { 0xe5863f } else { fg }))
                    .child(status),
            );
        }
        let mut workspace = div().flex().flex_1().min_h_0().w_full().overflow_hidden();
        if let Some(sidebar) = &self.ui.bookmarks {
            workspace = workspace.child(sidebar.render(
                &self.ui.profile.bookmarks,
                window,
                lang,
                light,
                cx,
            ));
        }
        workspace = workspace.child(content);
        if let Some(side) = self.studio_panel(window, lang, cx) {
            workspace = workspace.child(side);
        }
        #[cfg(feature = "workflows")]
        if self.ui.studio.page.is_none()
            && let Some(side) = self.tool_panel(window, lang, cx)
        {
            workspace = workspace.child(side);
        }
        root = root.child(workspace);
        let modal = |dialog| titlebar::modal(window, dialog);
        #[cfg(feature = "workflows")]
        if let Some(editor) = self.tool_editor(window, lang, cx) {
            root = root.child(modal(editor));
        }
        #[cfg(feature = "ssh")]
        if let Some(dialog) = &self.ui.ssh_dialog {
            root = root.child(modal(dialog.render(window, cx, lang, light)));
        }
        if let Some(dialog) = &self.ui.input.dialog {
            root = root.child(modal(dialog.render(window, lang, light, cx)));
        }
        if let Some(menu) = &self.ui.menu {
            root = root.child(menu.render(window, lang, light, cx));
        }
        if let Some(picker) = &self.ui.picker {
            root = root.child(modal(self.session_dialog(picker, window, cx)));
        }
        if let Some(dialog) = &self.ui.preferences {
            root = root.child(modal(dialog.render(window, lang, light, &self.ui, cx)));
        }
        root
    }
}

// Separate process so the test exercises the platform IME, focus and real PTYs.
impl Desktop {
    #[cfg(feature = "workflows")]
    fn pane_pointer_smoke(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        // The four restored panes are offline and middle paste is disabled.
        let panes = self.tabs.current().panes.clone();
        for i in [0, 3] {
            self.command(Cmd::Mark(i), w, cx);
            let mut screen = panes[i].read(cx).session.screen.lock_recover();
            screen.model.feed(b"keep");
        }
        self.command(Cmd::Broadcast, w, cx);
        assert!(self.ui.live);
        panes[1]
            .read(cx)
            .session
            .screen
            .lock_recover()
            .model
            .feed(b"\x1b[?1000hclear");
        for (i, button) in [
            (0, MouseButton::Middle),
            (1, MouseButton::Right),
            (3, MouseButton::Left),
        ] {
            let event = MouseDownEvent {
                button,
                ..Default::default()
            };
            self.terminal_press(panes[i].entity_id(), &event, w, cx);
            assert!(
                panes[i].read(cx).focus.is_focused(w),
                "{button:?} keyboard focus"
            );
            assert_eq!(self.tabs.focused(), &panes[i], "{button:?} menu target");
            assert!(
                self.ui.menu.is_none() && !self.ui.live && panes[3].read(cx).recipients.is_empty()
            );
        }
        // Shift bypasses mouse reporting. Clear must use the clicked pane
        // and restore its keyboard focus when the context menu closes.
        let mut event = MouseDownEvent {
            button: MouseButton::Right,
            ..Default::default()
        };
        event.modifiers.shift = true;
        self.terminal_press(panes[1].entity_id(), &event, w, cx);
        assert!(self.ui.menu.is_some() && panes[1].read(cx).context_text().contains("clear"));
        self.command(Cmd::ClearScreen, w, cx);
        assert!(panes[1].read(cx).focus.is_focused(w));
        assert!(!panes[1].read(cx).context_text().contains("clear"));
        assert!(panes[3].read(cx).context_text().contains("keep"));
        self.act(Action::Focus(3), w, cx);
        println!("AURATERM_POINTER_SMOKE middle=ok mouse_report=ok left=ok broadcast=off menu=ok");
    }

    pub fn workspace_smoke(
        &mut self,
        passed: Arc<AtomicBool>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.act(Action::Four, w, cx);
        cx.spawn_in(w,async move|view,cx|{
            let until=Instant::now()+Duration::from_secs(28);
            #[cfg(feature="workflows")]
            let layouts=tempfile::tempdir().expect("isolated layout fixture");
            #[cfg(all(unix,feature="workflows"))]
            let mut loopback=studio::smoke::Loopback::default();
            let mut step=0;
            let mut original_area=gpui::Bounds::default();
            #[cfg(feature="ssh")]
            let mut answer = None;
            loop{
                Timer::after(Duration::from_millis(120)).await;
                // An occluded window may not receive display-link callbacks. Lay
                // out the new form and install its IME handler before sending keys.
                let _ = cx.update(|w,cx| w.draw(cx).clear());
                let mut input=None;
                let after = if matches!(step, 17 | 21) { "ctrl-enter" } else { "enter" };
                let stop=view.update_in(cx,|d,w,cx|{
                    if Instant::now()>until{
                        eprintln!("P2 timed out at step {step}, {} · form={} bookmarks={} area={:?} initial={:?}",d.ui.message,d.ui.form.is_some(),d.ui.profile.bookmarks.len(),d.ui.area,original_area);
                        w.remove_window();
                        return true
                    }
                    #[cfg(feature="ssh")]
                    if step==22 && d.confirm_review_smoke(w,cx){ return false }
                    let tab=d.tabs.current();
                    let contains=|p:&Entity<Pane>,text:&str|p.read(cx).session.screen.lock_recover().model.snapshot().lines.iter().any(|row|row.iter().map(|cell|cell.text.as_str()).collect::<String>().contains(text));
                    match step{
                        0=>{
                            if !d.tabs.focused().read(cx).focused_at_draw || tab.panes.iter().any(|p|p.read(cx).session.screen.lock_recover().bytes==0){return false}
                            original_area=d.ui.area;
                            for i in [0,2]{d.command(Cmd::Mark(i),w,cx)}
                            d.command(Cmd::Broadcast,w,cx);
                            input=Some(if cfg!(windows){"echo AURA^_BCAST"}else{"echo AURA''_BCAST"});
                        }
                        1=>{
                            for (i,p) in tab.panes.iter().enumerate(){
                                if contains(p,"AURA_BCAST")!=matches!(i,0|2){return false}
                            }
                            #[cfg(feature="ssh")]
                            {
                                if !d.scoped_review_smoke(w,cx) {
                                    eprintln!("P2 command review did not match scoped delivery");
                                    w.remove_window();
                                    return true
                                }
                                println!("AURATERM_SCOPED_SEND_SMOKE selected=4 included=2 excluded=2 stale=zero edited=ok");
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
                            let b=d.ui.area;
                            if d.ui.bookmarks.is_none() || b.left()<=original_area.left() || b.right()!=original_area.right() {return false}
                            d.command(Cmd::Theme,w,cx);
                            d.command(Cmd::Font(1),w,cx);
                            d.ui.drag=Some(Drag::Move(0,0,b.origin));
                            d.release(&MouseUpEvent{button:MouseButton::Left,position:gpui::point(b.left()+b.size.width*0.75,b.top()+b.size.height*0.75),modifiers:Default::default(),click_count:1},w,cx);
                        }
                        6=>{
                            if tab.focus!=3 || !contains(&tab.panes[3],"AURA_BCAST") || !d.ui.profile.light(){return false}
                            let b=d.ui.area;
                            d.ui.drag=Some(Drag::Resize(tab.tree.geometry().1[0].clone()));
                            d.motion(&MouseMoveEvent{position:gpui::point(b.left(),b.top()+b.size.height*0.4),pressed_button:Some(MouseButton::Left),modifiers:Default::default()},w,cx);
                            d.ui.drag=None;
                            #[cfg(not(feature="ssh"))]
                            d.command(Cmd::Bookmarks,w,cx);
                        }
                        #[cfg(feature="ssh")]
                        7=>{
                            if !tab.panes[3].read(cx).focused_at_draw{return false}
                            d.ui.profile.settings["language"]=json!("zh-CN");
                            let (tx, rx)=async_channel::bounded(1);
                            let (reply, result)=tokio::sync::oneshot::channel();
                            answer=Some(result);
                            #[cfg(feature="workflows")]
                            let question=Question::BookmarkPassword(Arc::new(AtomicBool::new(false)),false);
                            #[cfg(not(feature="workflows"))]
                            let question=Question::Password;
                            let prompt=Prompt {label:"local test".into(),question,reply};
                            if tx.try_send(prompt).is_err(){return false}
                            Self::watch_login(d.tabs.focused().downgrade(),rx,w,cx);
                        }
                        #[cfg(feature="ssh")]
                        8=>{
                            let Some((form,field))=&d.ui.form else{return false};
                            let language=Language::from_settings(&d.ui.profile.settings);
                            if !field.read(cx).secret || !field.read(cx).focus.is_focused(w)
                                || language.tr(form.hint())!="SSH 登录密码" {return false}
                            #[cfg(feature="workflows")]
                            {
                                let Form::Login(Prompt{question:Question::BookmarkPassword(flag,_),..})=form else{return false};
                                let flag=flag.clone();
                                d.command(Cmd::Remember,w,cx);
                                if !flag.load(Ordering::Acquire) || d.ui.form.is_none(){return false}
                            }
                            input=Some(" test-only ");
                        }
                        #[cfg(feature="ssh")]
                        9=>{
                            if d.ui.form.is_some() || answer.as_mut().unwrap().try_recv().as_deref()!=Ok(" test-only ")
                                || tab.panes.iter().any(|p|contains(p,"test-only")){return false}
                            println!("AURATERM_LOGIN_SMOKE language=zh-CN masked=ok isolated=ok");
                            d.command(Cmd::Ssh,w,cx);
                        }
                        #[cfg(feature="ssh")]
                        10=>{
                            if d.ui.ssh_dialog.is_none() || d.tabs.focused().read(cx).focused_at_draw {return false}
                            input=Some("demo.invalid\t");
                        }
                        // Allow GPUI to install each newly focused field's IME handler.
                        #[cfg(feature="ssh")]
                        11=>input=Some("\t"),
                        #[cfg(feature="ssh")]
                        12=>input=Some("alice\t"),
                        #[cfg(feature="ssh")]
                        13=>input=Some("form-only"),
                        #[cfg(feature="ssh")]
                        14=>{
                            if !d.ui.ssh_dialog.as_ref().is_some_and(|s|s.smoke_fields(cx))
                                || tab.panes.iter().any(|p|contains(p,"form-only")) {return false}
                            println!("AURATERM_SSH_DIALOG_SMOKE fields=ok isolated=ok");
                            input=Some("escape");
                        }
                        #[cfg(feature="ssh")]
                        15=>{
                            if d.ui.ssh_dialog.is_some() || !tab.panes[3].read(cx).focused_at_draw {return false}
                            d.command(Cmd::QuickCommands,w,cx);
                        }
                        #[cfg(feature="ssh")]
                        16=>input=Some("Sample\t"),
                        #[cfg(feature="ssh")]
                        17=>{
                            input=Some("echo AURA_{{value}}");
                        }
                        #[cfg(feature="ssh")]
                        18=>{
                            if d.ui.input.dialog.is_some() || d.ui.profile.settings["quickButtons"][0]["label"]!="Sample" {return false}
                            d.run_button(0,w,cx);
                        }
                        #[cfg(feature="ssh")]
                        19=>input=Some("SNIPPET"),
                        #[cfg(feature="ssh")]
                        20=>{
                            if !contains(&tab.panes[3],"AURA_SNIPPET") || !d.ui.input.focused(w,cx){return false}
                            input=Some("echo AURA_FIRST");
                        }
                        #[cfg(feature="ssh")]
                        21=>{
                            if d.ui.input.draft(cx)!="echo AURA_FIRST\n" || contains(&tab.panes[3],"AURA_FIRST"){return false}
                            input=Some("echo AURA_SECOND");
                        }
                        #[cfg(feature="ssh")]
                        22=>{
                            if !contains(&d.tabs.current().panes[3],"AURA_SECOND") || !d.ui.input.draft(cx).is_empty(){return false}
                            input=Some("up");
                        }
                        #[cfg(feature="ssh")]
                        23=>{
                            if d.ui.input.draft(cx)!="echo AURA_FIRST\necho AURA_SECOND" || tab.panes[..3].iter().any(|p|contains(p,"AURA_SNIPPET")||contains(p,"AURA_SECOND")){return false}
                            println!("AURATERM_INPUT_SMOKE editor=ok variables=ok multiline=ok history=ok isolated=ok");
                            input=Some("escape");
                        }
                        #[cfg(feature="ssh")]
                        24=>{
                            let Some(sidebar)=&d.ui.bookmarks else{return false};
                            sidebar.filter.read(cx).focus.focus(w);
                            cx.notify();
                        }
                        #[cfg(feature="ssh")]
                        25=>input=Some("中文"),
                        #[cfg(feature="ssh")]
                        26=>{
                            if d.tabs.tabs.len()!=2 || d.ui.bookmarks.is_none() || d.ui.area.left()<=original_area.left() {return false}
                            // Check the reopened bookmark before closing it.
                            let session=&d.tabs.focused().read(cx).session;
                            let ready = {
                                let screen = session.screen.lock_recover();
                                if screen.status == "Starting" { return false }
                                screen.bytes > 0
                            };
                            if !d.broker.contains(&session.id) {
                                eprintln!("P2 local bookmark bypassed the workspace PTY broker");
                                w.remove_window();
                                return true
                            }
                            if !ready {return false}
                            println!("AURATERM_LOCAL_BOOKMARK_SMOKE isolated=ok output=ok");
                            d.act(Action::Close,w,cx);
                            d.command(Cmd::Bookmarks,w,cx);
                        }
                        #[cfg(feature="workflows")]
                        27..=42=>{
                            if !d.dialog_smoke(step,w,cx){return false}
                        }
                        #[cfg(feature="workflows")]
                        43=>input=Some("ctrl-shift-n"),
                        #[cfg(feature="workflows")]
                        44=>{
                            if d.ui.picker.is_none() || tab.panes[3].read(cx).focused_at_draw{return false}
                            input=Some("alice@demo.invalid:2222");
                        }
                        #[cfg(feature="workflows")]
                        45=>{
                            if d.ui.picker.is_some() || !d.ui.ssh_dialog.as_ref().is_some_and(|s|s.smoke_draft(cx))
                                || tab.panes.iter().any(|p|contains(p,"alice@demo.invalid")){return false}
                            input=Some("escape");
                        }
                        #[cfg(feature="workflows")]
                        46=>{
                            if d.ui.ssh_dialog.is_some() || !tab.panes[3].read(cx).focused_at_draw{return false}
                            d.command(Cmd::NewSession,w,cx);
                        }
                        #[cfg(feature="workflows")]
                        47=>{
                            if d.ui.picker.is_none(){return false}
                            input=Some("local");
                        }
                        #[cfg(feature="workflows")]
                        48=>{
                            if d.ui.picker.is_some() || d.tabs.tabs.len()!=2{return false}
                            let session=&d.tabs.focused().read(cx).session;
                            if !d.broker.contains(&session.id) || session.screen.lock_recover().bytes==0{return false}
                            d.act(Action::Close,w,cx);
                            println!("AURATERM_NEW_SESSION_SMOKE shortcut=ok prefill=ok isolated=ok local=ok");
                        }
                        #[cfg(feature="workflows")]
                        49=>{
                            d.ui.path=Some(layouts.path().join("smoke.json"));
                            d.command(Cmd::Studio(studio::Op::Open(studio::Page::Layouts)),w,cx);
                        }
                        #[cfg(feature="workflows")]
                        50=>{
                            if d.ui.area.right()>=original_area.right(){return false}
                            d.command(Cmd::Studio(studio::Op::Edit(studio::Input::Name)),w,cx);
                            input=Some("four panes");
                        }
                        #[cfg(feature="workflows")]
                        51=>{
                            if d.ui.form.is_some(){return false}
                            d.ui.profile.settings["middleClickPaste"]=json!(false);
                            d.command(Cmd::Studio(studio::Op::Load(0)),w,cx);
                        }
                        #[cfg(feature="workflows")]
                        52=>{
                            if d.ui.studio.page!=Some(studio::Page::Recovery) || d.tabs.tabs.len()!=2 || tab.panes.len()!=4 ||
                               tab.focus!=3 || (tab.tree.geometry().1[0].ratio-0.4).abs()>0.01 ||
                               tab.panes.iter().any(|p|!p.read(cx).session.is_closed()){return false}
                            d.pane_pointer_smoke(w,cx);
                            let id=d.tabs.focused().entity_id();
                            d.command(Cmd::Studio(studio::Op::Reconnect(id)),w,cx);
                        }
                        #[cfg(feature="workflows")]
                        53=>{
                            let live=&d.tabs.focused().read(cx).session;
                            if !d.broker.contains(&live.id) || live.screen.lock_recover().bytes==0 ||
                                tab.panes[..3].iter().any(|p|!p.read(cx).session.is_closed()){return false}
                            for _ in 0..4{d.act(Action::Close,w,cx);}
                            d.command(Cmd::Studio(studio::Op::Open(studio::Page::Events)),w,cx);
                            d.command(Cmd::Studio(studio::Op::Capture(true)),w,cx);
                            input=Some("echo PANE_PROBE");
                        }
                        #[cfg(feature="workflows")]
                        54=>{
                            let Some(event)=tab.panes[3].read(cx).session.trace.recent("PANE_PROBE",1).pop() else{return false};
                            if tab.panes[..3].iter().any(|p|!p.read(cx).session.trace.recent("PANE_PROBE",1).is_empty()){return false}
                            let id=tab.panes[3].entity_id();
                            d.act(Action::Focus(0),w,cx);
                            d.command(Cmd::Studio(studio::Op::Jump(id,event.sequence)),w,cx);
                        }
                        #[cfg(feature="workflows")]
                        55=>{
                            if tab.focus!=3{return false}
                            d.command(Cmd::Studio(studio::Op::Close),w,cx);
                            d.ui.path=None;
                            if d.tabs.current().panes.iter().any(|p|p.read(cx).session.trace.enabled()){return false}
                            println!("AURATERM_LAYOUT_SMOKE quad=ok offline=4 reconnect=1 capture=isolated focus=ok");
                        }
                        #[cfg(all(unix,feature="workflows"))]
                        56..=61=>{
                            if !loopback.step(step,d,w,cx,&mut input){return false}
                        }
                        _=>{
                            #[cfg(feature="ssh")]
                            if d.ui.ssh_dialog.is_some(){return false}
                            if d.ui.bookmarks.is_some() || d.ui.area.left()!=original_area.left() || d.ui.area.right()!=original_area.right(){return false}
                            if (tab.tree.geometry().1[0].ratio-0.4).abs()>0.01 || !tab.panes[3].read(cx).focused_at_draw{return false}
                            // Simulate a target closing between arming and submitting.
                            let other = tab.panes[0].clone();
                            other.read(cx).session.disconnect();
                            let paused = tab.panes[3].update(cx, |p,cx| {
                                p.recipients = vec![other.downgrade()];
                                let partial = p.send_command(b" ",cx);
                                let again = p.send_command(b" ",cx);
                                partial.accepted == 1 && partial.failures.len() == 1
                                    && again.accepted == 0 && p.broadcast_error.is_some()
                            });
                            if !paused {
                                eprintln!("P2 failed to pause after partial broadcast");
                                w.remove_window();
                                return true
                            }
                            d.split_menu_smoke(w,cx);
                            println!("AURATERM_P2_SMOKE selected=2 excluded=2 search=ok bookmark=ok sidebar=ok theme=ok swap=ok resize=ok partial_broadcast=paused");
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
                        if matches!(text,"ctrl-shift-f"|"ctrl-shift-n"|"escape"|"up"){w.dispatch_keystroke(gpui::Keystroke::parse(text).unwrap(),cx);}
                        else{
                            for c in text.chars(){
                                if c=='\t' {w.dispatch_keystroke(gpui::Keystroke::parse("tab").unwrap(),cx);}
                                else {w.dispatch_keystroke(gpui::Keystroke{key:c.to_string(),key_char:Some(c.to_string()),..Default::default()},cx);}
                            }
                            if !text.ends_with('\t') {
                                w.dispatch_keystroke(gpui::Keystroke::parse(after).unwrap(),cx);
                            }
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
                #[cfg(feature="workflows")]
                if let Question::Notice(message) = prompt.question {
                    let _ = view.update_in(cx, |d, _, cx| {
                        d.ui.message = format!("{}: {message}", prompt.label);
                        cx.notify();
                    });
                    continue;
                }
                // Never take input from another pane or replace a form being edited.
                loop {
                    if prompt.reply.is_closed() || pane.upgrade().is_none() {
                        return;
                    }
                    let ready = view
                        .update_in(cx, |d, w, _| {
                            d.ui.form.is_none() && d.ui.preferences.is_none() && d.ui.input.dialog.is_none() && d.ui.menu.is_none() && d.ui.picker.is_none() && !d.ui.tools_modal() && d.ui.ssh_dialog.is_none()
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

#[cfg(all(test, feature = "workflows"))]
mod connection_tests {
    use super::*;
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

#[cfg(all(test, feature = "workflows"))]
mod login_tests {
    use super::*;

    #[test]
    fn sidebar_edits_persist_only_the_changed_bookmark_and_preserve_layout() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        let mut ui = Ui {
            path: Some(path.clone()),
            ..Default::default()
        };
        ui.profile.settings["workspaceState"] = json!({"tabs":["draft"]});
        ui.add_bookmark("first", &Endpoint::Local).unwrap();
        ui.change_bookmark(0, Some("changed")).unwrap();
        let saved = Profile::load(&path).unwrap();
        assert_eq!(saved.bookmarks[0]["name"], "changed");
        assert!(saved.settings["workspaceState"].is_null());
        ui.change_bookmark(0, None).unwrap();
        assert!(Profile::load(&path).unwrap().bookmarks.is_empty());
        ui.imported = true;
        ui.add_bookmark("draft", &Endpoint::Local).unwrap();
        assert!(Profile::load(&path).unwrap().bookmarks.is_empty());
    }

    #[test]
    fn failed_bookmark_write_keeps_credentials_and_memory_intact() {
        use sha2::{Digest, Sha256};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        let mut ui = Ui {
            path: Some(path.clone()),
            ..Default::default()
        };
        ui.profile
            .bookmarks
            .push(json!({"id":"one","protocol":"ssh","name":"old"}));
        let vault = path.with_added_extension("ssh");
        std::fs::create_dir(&vault).unwrap();
        let file = vault.join(format!("{:x}.enc", Sha256::digest(b"one")));
        std::fs::write(&file, b"test sentinel").unwrap();
        std::fs::write(&path, "{}").unwrap();
        assert!(ui.change_bookmark(0, None).is_err());
        assert!(ui.change_bookmark(0, Some("changed")).is_err());
        assert!(ui.forget_login(0).is_err());
        assert!(file.is_file());
        assert_eq!(ui.profile.bookmarks[0]["name"], "old");
        assert!(ui.profile.bookmarks[0]["skipLegacyLogin"].is_null());
        std::fs::write(
            &path,
            json!({"nativePreview":1,"settings":{},"connections":ui.profile.bookmarks}).to_string(),
        )
        .unwrap();
        ui.profile = Profile::load(&path).unwrap();
        ui.change_bookmark(0, None).unwrap();
        assert!(!file.exists());
        assert!(Profile::load(&path).unwrap().bookmarks.is_empty());
    }

    #[test]
    fn remembering_stores_only_public_route_and_forgetting_disables_legacy_lookup() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("profile.json");
        let mut ui = Ui {
            path: Some(path.clone()),
            legacy_login: true,
            ..Default::default()
        };
        let pin = format!("SHA256:{}", "x".repeat(43));
        ui.profile.bookmarks.push(json!({"id":"one","protocol":"ssh","host":"host.test","user":"user","password":"SENSITIVE"}));
        ui.profile
            .bookmarks
            .push(json!({"id":"other","name":"Pending changes"}));
        ui.save_login_bookmark(&json!({"savedConnectionId":"one","host":"host.test","user":"user","hostFingerprint":pin})).unwrap();
        let doc = profile::read(&path).unwrap();
        assert!(!doc.to_string().contains("SENSITIVE"));
        assert_eq!(doc["connections"].as_array().unwrap().len(), 1);
        assert_eq!(doc["connections"][0]["hostFingerprint"], pin);
        ui.forget_login(0).unwrap();
        let reloaded = Profile::load(&path).unwrap();
        assert_eq!(reloaded.bookmarks[0]["skipLegacyLogin"], true);
        assert!(ui.save_login_bookmark(&json!({"savedConnectionId":"one","host":"changed","user":"user","hostFingerprint":pin})).is_err());
    }
}
