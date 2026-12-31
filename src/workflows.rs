//! Native services are enabled only for interactive windows. A pane
//! owns a lease, never credentials, and disappears from the router on exit.
use crate::MutexExt as _;
use auraterm_services::{
    self as services, ServiceContext,
    shared_session::{ConsoleApproval, SessionProtocol, SharedSessionPort},
    zmodem::ZmodemState,
};
use auraterm_session_core::{
    pty_broker::{
        CloseReason, InputBudget, InputChunk, LocalTerminalPort, OpenTerminalRequest, PtyBroker,
        PtyLease, TerminalHandle, TerminalSize,
    },
    terminal_event_hub::{Bytes, SubscriptionToken, TerminalEvent, TerminalEventHub},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

mod notices;
mod preferences;
mod recording;
mod staging;
pub use preferences::{Highlight, PanePreferences};
pub use staging::Staging;
static FLOW: OnceLock<Workflows> = OnceLock::new();
pub fn current() -> Option<&'static Workflows> {
    FLOW.get()
}
pub fn initialize(root: PathBuf) -> Result<(), String> {
    let flow = Workflows::new(root);
    if let Ok(s) = services::settings::get_settings(flow.app.clone()) {
        services::cloud_bridge::cloud_bridge_set_relay_policy(flow.app.state(), s.live_relay)?;
    }
    FLOW.set(flow)
        .map_err(|_| "Services already started".to_string())
}

#[derive(Default)]
struct Router {
    streams: Mutex<HashMap<String, Arc<Stream>>>,
    events: TerminalEventHub,
    notices: Mutex<notices::Notices>,
    notice_ready: tokio::sync::Notify,
    guests: Mutex<HashMap<String, mpsc::SyncSender<TerminalEvent>>>,
}
impl Router {
    fn guest_event(&self, id: &str, event: TerminalEvent) {
        let mut guests = self.guests.lock_recover();
        // A lagging guest cannot skip grid or data events and stay in sync.
        // Closing the queue lets the broker retire it without blocking Tokio.
        if guests.get(id).is_some_and(|tx| tx.try_send(event).is_err()) {
            guests.remove(id);
        }
    }
    fn notify(&self, name: &str, value: Value) {
        if let Some(id) = name
            .strip_prefix("pty-output:")
            .or_else(|| name.strip_prefix("pty-exit:"))
        {
            if value["id"] == id {
                let event = if let Some(text) = value["data"].as_str() {
                    TerminalEvent::Output(text.as_bytes().to_owned().into())
                } else {
                    TerminalEvent::Exit(value["message"].as_str().unwrap_or("Ended").to_string())
                };
                self.guest_event(id, event);
            }
            return;
        }
        if let Some(id) = name
            .strip_prefix("assist-client-state:")
            .or_else(|| name.strip_prefix("relay-client-state:"))
            && value["id"] == id
            && value["state"] == "active"
            && let Some((cols, rows)) = services::remote_tab::shared_grid(&value)
        {
            self.guest_event(id, TerminalEvent::HostGrid(TerminalSize { cols, rows }));
        }
        self.notices.lock_recover().push(name, value);
        self.notice_ready.notify_one();
    }
    fn get(&self, id: &str) -> Result<Arc<Stream>, String> {
        self.streams
            .lock_recover()
            .get(id)
            .cloned()
            .ok_or_else(|| "Session ended".into())
    }
}
#[services::async_trait]
impl SharedSessionPort for Router {
    async fn contains(&self, protocol: SessionProtocol, id: &str) -> bool {
        self.get(id).is_ok_and(|s| s.matches(protocol))
    }
    fn subscribe_rx(
        &self,
        id: &str,
        mut sink: Box<dyn FnMut(&TerminalEvent) + Send>,
    ) -> SubscriptionToken {
        self.events.subscribe(id, move |e| sink(e))
    }
    fn unsubscribe_rx(&self, token: &SubscriptionToken) {
        self.events.unsubscribe(token)
    }
    async fn write_tx(
        &self,
        protocol: SessionProtocol,
        id: &str,
        bytes: &[u8],
    ) -> Result<(), String> {
        self.get(id)?.write_remote(protocol, None, bytes)
    }
    async fn write_console_tx(
        &self,
        protocol: SessionProtocol,
        id: &str,
        approval: &Weak<ConsoleApproval>,
        bytes: &[u8],
    ) -> Result<(), String> {
        self.get(id)?.write_remote(protocol, Some(approval), bytes)
    }
}

pub struct Workflows {
    pub app: ServiceContext,
    router: Arc<Router>,
    pub root: PathBuf,
    pub sync: tokio::sync::Mutex<()>,
    epoch: Arc<Mutex<u64>>,
    pane_preferences: Mutex<PanePreferences>,
}
impl Workflows {
    pub fn new(root: PathBuf) -> Self {
        let router = Arc::new(Router::default());
        let sink = Arc::downgrade(&router);
        let app = ServiceContext::new(root.clone(), router.clone(), move |name, v| {
            if let Some(r) = sink.upgrade() {
                r.notify(name, v)
            }
        });
        Self {
            app,
            router,
            root,
            epoch: Arc::default(),
            pane_preferences: Mutex::default(),
            sync: tokio::sync::Mutex::new(()),
        }
    }
    pub fn register(&self, id: &str, broker: &Arc<PtyBroker>, lease: Arc<PtyLease>) -> Arc<Stream> {
        let stream = Arc::new(Stream {
            id: id.into(),
            broker: Arc::downgrade(broker),
            lease,
            router: Arc::downgrade(&self.router),
            app: self.app.clone(),
            protocol: Mutex::new(None),
            grid: OnceLock::new(),
            control: Mutex::new(None),
            armed: AtomicBool::new(false),
            retired: AtomicBool::new(false),
            output: Mutex::default(),
        });
        let mut streams = self.router.streams.lock_recover();
        // A failed duplicate open must not replace a live recording.
        if !streams.contains_key(id) || !broker.contains(id) {
            if let Some(old) = streams.insert(id.into(), stream.clone()) {
                old.retired.store(true, Ordering::Release);
            }
        } else {
            stream.retired.store(true, Ordering::Release);
        }
        stream
    }
    pub fn stream(&self, id: &str) -> Result<Arc<Stream>, String> {
        self.router.get(id)
    }
    pub fn end(&self, id: &str) {
        self.end_matching(id, None);
    }
    pub(crate) fn end_lease(&self, id: &str, lease: &Arc<PtyLease>) {
        self.end_matching(id, Some(lease));
    }
    fn end_matching(&self, id: &str, lease: Option<&Arc<PtyLease>>) {
        let s = {
            let mut streams = self.router.streams.lock_recover();
            if let Some(lease) = lease
                && !streams
                    .get(id)
                    .is_some_and(|s| Arc::ptr_eq(lease, &s.lease))
            {
                return;
            }
            if let Some(stream) = streams.get(id) {
                stream.retired.store(true, Ordering::Release);
            }
            streams.remove(id)
        };
        if let Some(s) = s {
            s.grant(None);
            if s.protocol.lock_recover().is_some() {
                self.stop_sharing(id);
            }
            self.router
                .events
                .publish(id, &TerminalEvent::Exit("Disconnected".into()));
            self.router.events.drop_session(id);
            self.app.state::<ZmodemState>().reset_session(id);
        }
    }
    pub fn stop_sharing(&self, id: &str) {
        let app = self.app.clone();
        let id = id.to_owned();
        services::runtime().spawn(async move {
            if let Ok(Some(status)) = services::assist_host::assist_status(app.state())
                && status.local_session_id == id
            {
                let _ = services::assist_host::assist_stop(
                    app.clone(),
                    app.state(),
                    Some("Session closed".into()),
                )
                .await;
            }
            let _ = services::cloud_bridge::cloud_bridge_stop_share(app.state(), id).await;
        });
    }
    pub fn generation(&self) -> u64 {
        *self.epoch.lock_recover()
    }
    pub fn approve(&self, id: &str, expected: u64, seconds: u64) -> Result<(), String> {
        self.approve_control(id, expected, seconds, None)
    }
    pub fn approve_console(&self, id: &str, expected: u64, connection: &str) -> Result<(), String> {
        self.approve_control(id, expected, 60, Some(connection))
    }
    fn approve_control(
        &self,
        id: &str,
        expected: u64,
        seconds: u64,
        browser: Option<&str>,
    ) -> Result<(), String> {
        let generation = self.epoch.lock_recover();
        if *generation != expected {
            return Err("Grant was revoked before approval".into());
        }
        let stream = self.stream(id)?;
        let browser = browser
            .map(|connection| {
                services::cloud_bridge::approve_console(self.app.state(), id, connection)
            })
            .transpose()?;
        *stream.control.lock_recover() = Some(Control::new(seconds, browser));
        let weak = Arc::downgrade(&stream);
        services::runtime().spawn(async move {
            tokio::time::sleep(Duration::from_secs(seconds)).await;
            if let Some(s) = weak.upgrade()
                && !s.can_control()
                && let Some(r) = s.router.upgrade()
            {
                r.notify("control-expired", json!({"id":s.id}));
            }
        });
        Ok(())
    }
    pub fn enable_bridge(&self, expected: u64) -> Result<(), String> {
        let generation = self.epoch.lock_recover();
        if *generation != expected {
            return Err("Sharing request was revoked".into());
        }
        services::cloud_bridge::cloud_bridge_set_allow_remote_send(self.app.state(), true)?;
        let app = self.app.clone();
        let epoch = self.epoch.clone();
        services::runtime().spawn(async move {
            tokio::time::sleep(Duration::from_secs(60)).await;
            let generation = epoch.lock_recover();
            if *generation == expected {
                let _ =
                    services::cloud_bridge::cloud_bridge_set_allow_remote_send(app.state(), false);
            }
        });
        Ok(())
    }
    pub fn cancel_bridge(&self, expected: u64) {
        let generation = self.epoch.lock_recover();
        if *generation == expected {
            let _ =
                services::cloud_bridge::cloud_bridge_set_allow_remote_send(self.app.state(), false);
        }
    }
    pub fn revoke(&self) {
        let mut epoch = self.epoch.lock_recover();
        *epoch = epoch.wrapping_add(1);
        let _ = services::cloud_bridge::cloud_bridge_set_allow_remote_send(self.app.state(), false);
        for stream in self.router.streams.lock_recover().values() {
            stream.grant(None)
        }
    }
    pub async fn wait_for_notices(&self) {
        self.router.notice_ready.notified().await;
    }
    pub fn drain(&self) -> Vec<(String, Value)> {
        self.router.notices.lock_recover().drain()
    }
    pub fn report_result(&self, name: &str, value: Value) {
        self.router.notices.lock_recover().result(name, value);
        self.router.notice_ready.notify_one();
    }
    pub fn report(&self, name: &str, value: Value) {
        self.router.notify(name, value)
    }
    pub fn share_port(&self) -> Arc<dyn SharedSessionPort> {
        self.router.clone()
    }
    pub fn log(&self, id: &str, on: bool) -> Result<String, String> {
        let stream = self.stream(id)?;
        if !on {
            let writer = stream.output.lock_recover().file.take();
            if let Some(writer) = writer {
                writer.finish()?;
            }
            return Ok("Log stopped".into());
        }
        let settings = services::settings::get_settings(self.app.clone())?;
        let dir =
            services::util::configured_directory(&settings.log_save_path, &self.root.join("logs"));
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let mut path = dir.join(preferences::filename(
            &stream.output.lock_recover(),
            &settings.log_file_name_template,
        ));
        if path.exists() {
            path.set_extension(format!("{}.log", crate::profile::unique_id()));
        }
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(&path).map_err(|e| e.to_string())?;
        let router = stream.router.clone();
        let name = id.to_owned();
        let writer = recording::Writer::start(file, move |message| {
            if let Some(router) = router.upgrade() {
                router.notify("log-error", json!({"id":name,"message":message}));
            }
        })?;
        stream.output.lock_recover().file = Some(writer);
        Ok(path.display().to_string())
    }

    /// Closing the sender lets the writer drain asynchronously. Its error
    /// callback remains live until flush completes, even after the tab closes.
    pub fn stop_recording(&self, id: &str) -> Result<(), String> {
        self.stream(id)?.output.lock_recover().file = None;
        Ok(())
    }
}

struct Control {
    until: Instant,
    browser: Option<Weak<ConsoleApproval>>,
}
impl Control {
    fn new(seconds: u64, browser: Option<Weak<ConsoleApproval>>) -> Self {
        Self {
            until: Instant::now() + Duration::from_secs(seconds.min(600)),
            browser,
        }
    }
    fn active(&self) -> bool {
        self.until > Instant::now() && self.browser.as_ref().is_none_or(|a| a.strong_count() > 0)
    }
    fn allows(&self, browser: Option<&Weak<ConsoleApproval>>) -> bool {
        self.active()
            && match (&self.browser, browser) {
                (None, None) => true,
                (Some(approved), Some(actual)) => approved.ptr_eq(actual),
                _ => false,
            }
    }
}

pub struct Stream {
    id: String,
    lease: Arc<PtyLease>,
    broker: Weak<PtyBroker>,
    router: Weak<Router>,
    app: ServiceContext,
    protocol: Mutex<Option<SessionProtocol>>,
    grid: OnceLock<tokio::sync::watch::Sender<TerminalSize>>,
    control: Mutex<Option<Control>>,
    output: Mutex<Output>,
    armed: AtomicBool,
    retired: AtomicBool,
}
impl Stream {
    fn matches(&self, protocol: SessionProtocol) -> bool {
        *self.protocol.lock_recover() == Some(protocol)
            && self.broker.upgrade().is_some_and(|b| b.contains(&self.id))
    }
    pub fn identify(&self, protocol: SessionProtocol) {
        *self.protocol.lock_recover() = Some(protocol)
    }
    pub fn report_size(&self, size: TerminalSize) {
        if self.protocol.lock_recover().is_none() {
            return;
        }
        // Keep a single ordered sender per host. A burst of local split
        // drags may skip intermediate frames, never the latest dimensions.
        let sender = self.grid.get_or_init(|| {
            let (tx, mut rx) = tokio::sync::watch::channel(size);
            let app = self.app.clone();
            let id = self.id.clone();
            services::runtime().spawn(async move {
                while rx.changed().await.is_ok() {
                    let next = *rx.borrow_and_update();
                    let _ = services::cloud_bridge::cloud_bridge_report_size(
                        app.state(),
                        id.clone(),
                        next.cols,
                        next.rows,
                    )
                    .await;
                }
            });
            tx
        });
        sender.send_replace(size);
    }
    pub fn grant(&self, seconds: Option<u64>) {
        *self.control.lock_recover() = seconds.map(|n| Control::new(n, None))
    }
    fn write_remote(
        &self,
        protocol: SessionProtocol,
        browser: Option<&Weak<ConsoleApproval>>,
        bytes: &[u8],
    ) -> Result<(), String> {
        let control = self
            .control
            .lock()
            .map_err(|_| "Remote control unavailable")?;
        if !self.matches(protocol) || !control.as_ref().is_some_and(|c| c.allows(browser)) {
            return Err("Remote input is disabled or expired".into());
        }
        self.write(bytes)
    }
    pub fn recording(&self) -> bool {
        self.output
            .lock_recover()
            .file
            .as_ref()
            .is_some_and(recording::Writer::active)
    }
    pub fn badges(&self) -> String {
        let mut badges = String::new();
        if self.can_control() {
            badges.push_str(" CONTROL")
        }
        if self.armed.load(Ordering::Acquire) {
            badges.push_str(" ZMODEM")
        }
        let out = self.output.lock_recover();
        if out.file.as_ref().is_some_and(recording::Writer::active) {
            badges.push_str(" REC")
        }
        if out.reply.is_some() {
            badges.push_str(" REPLY")
        }
        badges
    }
    pub fn can_control(&self) -> bool {
        self.control
            .lock_recover()
            .as_ref()
            .is_some_and(Control::active)
    }
    pub fn write(&self, bytes: &[u8]) -> Result<(), String> {
        if bytes.is_empty() {
            return Ok(());
        }
        self.lease.write(
            self.broker.upgrade().ok_or("Session closed")?.as_ref(),
            bytes,
        )
    }
    pub fn rule(&self, pattern: &str, cooldown: u64, reply: Option<String>) -> Result<(), String> {
        let regex = if pattern.is_empty() {
            None
        } else {
            Some(
                regex::RegexBuilder::new(pattern)
                    .size_limit(512 * 1024)
                    .build()
                    .map_err(|e| e.to_string())?,
            )
        };
        let mut out = self.output.lock_recover();
        out.decoder = Default::default();
        out.rule = regex;
        out.reply = reply;
        out.last = None;
        out.tail.clear();
        out.cooldown = Duration::from_millis(cooldown.max(500));
        Ok(())
    }
    pub fn arm(&self, on: bool) -> Result<(), String> {
        if self.armed.swap(on, Ordering::AcqRel) && !on {
            let state = self.app.state::<ZmodemState>();
            if state.active(&self.id) {
                self.write(&state.cancel(&self.app, &self.id))?;
            } else {
                state.reset_session(&self.id);
            }
        }
        Ok(())
    }
    pub fn send_file(&self, path: &Path) -> Result<(), String> {
        if !self.armed.load(Ordering::Acquire) {
            return Err("Enable Zmodem first".into());
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("Invalid file name")?;
        let meta = path.metadata().map_err(|e| e.to_string())?;
        if !meta.is_file() || meta.len() > 256 * 1024 * 1024 {
            return Err("Expected a file up to 256 MiB".into());
        }
        let b = fs::read(path).map_err(|e| e.to_string())?;
        let response =
            self.app
                .state::<ZmodemState>()
                .start_send(&self.app, &self.id, name.into(), b)?;
        self.write(&response)
    }
    pub fn decode(&self, bytes: Bytes) -> Result<Bytes, String> {
        if self.retired.load(Ordering::Acquire) && self.armed.load(Ordering::Acquire) {
            return Err("Session closed".into());
        }
        if !self.armed.load(Ordering::Acquire) {
            return Ok(bytes);
        }
        let chunk = self
            .app
            .state::<ZmodemState>()
            .process_incoming(&self.app, &self.id, &bytes);
        self.write(&chunk.response)?;
        Ok(chunk.terminal.into())
    }
    pub fn observe(&self, bytes: &[u8]) {
        self.observe_shared(&Bytes::copy_from_slice(bytes));
    }
    pub(crate) fn observe_shared(&self, bytes: &Bytes) {
        if bytes.is_empty() {
            return;
        }
        let Some(router) = self.router.upgrade() else {
            return;
        };
        if !self.retired.load(Ordering::Acquire) && self.protocol.lock_recover().is_some() {
            router
                .events
                .publish(&self.id, &TerminalEvent::Output(bytes.clone()));
        }
        let mut output = self.output.lock_recover();
        if let Some(file) = &output.file
            && let Err(message) = file.enqueue(bytes)
        {
            output.file = None;
            router.notify("log-error", json!({"id":self.id,"message":message}));
        }
        // Drain the old recording without delivering its tail to a new
        // session using the same logical id.
        if self.retired.load(Ordering::Acquire) {
            return;
        }
        self.run_triggers(&mut output, bytes, &router);
        if let Some(hit) = output.check(bytes) {
            let reply = output.reply.clone();
            drop(output);
            router.notify("rule-match", json!({"id":self.id,"text":hit}));
            if let Some(reply) = reply
                && let Err(e) = self.write(reply.as_bytes())
            {
                router.notify("reply-error", json!(e));
            }
        }
    }
}
#[derive(Default)]
struct Output {
    triggers: Vec<preferences::Trigger>,
    label: String,
    host: String,
    user: String,
    protocol: String,
    file: Option<recording::Writer>,
    decoder: services::util::Utf8StreamDecoder,
    rule: Option<regex::Regex>,
    tail: String,
    last: Option<Instant>,
    cooldown: Duration,
    reply: Option<String>,
}
impl Output {
    fn check(&mut self, b: &[u8]) -> Option<String> {
        let rule = self.rule.as_ref()?;
        let old = self.tail.len();
        self.tail.push_str(&self.decoder.push(b));
        let hit = rule
            .find_iter(&self.tail)
            .find(|m| m.end() > old && !m.is_empty())
            .map(|m| m.as_str().chars().take(160).collect());
        if self.tail.len() > 4096 {
            let n = self.tail.ceil_char_boundary(self.tail.len() - 4096);
            self.tail.drain(..n);
        }
        if hit.is_some() && self.last.is_none_or(|v| v.elapsed() >= self.cooldown) {
            self.last = Some(Instant::now());
            return hit;
        }
        None
    }
}

/// Guest tabs are intentionally transient. Never put an invitation in a
/// workspace snapshot or keep it on the broker after joining.
pub struct GuestPort(pub Mutex<Option<(bool, Value)>>);
struct GuestHandle {
    id: String,
    relay: bool,
    tx: tokio::sync::mpsc::Sender<InputChunk>,
    budget: InputBudget,
    events: Option<mpsc::Receiver<TerminalEvent>>,
    closed: bool,
}
impl LocalTerminalPort for GuestPort {
    fn open(&self, r: &OpenTerminalRequest) -> Result<Box<dyn TerminalHandle>, String> {
        let flow = current().ok_or("No interactive service runtime")?;
        let (relay, mut args) = self.0.lock_recover().take().ok_or("Invite already used")?;
        let id = r.session_id.clone();
        args["id"] = json!(id);
        let (out, events) = mpsc::sync_channel(128);
        flow.router.guests.lock_recover().insert(id.clone(), out);
        let (tx, mut rx) = tokio::sync::mpsc::channel::<InputChunk>(64);
        let name = id.clone();
        services::runtime().spawn(async move {
            let id = name;
            let join = if relay {
                "relay_connect"
            } else {
                "assist_join"
            };
            let input = if relay {
                "write_relay_input"
            } else {
                "write_assist_input"
            };
            match flow.app.invoke(join, args).await {
                Ok(_) if !flow.router.guests.lock_recover().contains_key(&id) => {
                    // The tab closed before the asynchronous admission completed.
                    let close = if relay {
                        "close_relay_session"
                    } else {
                        "close_assist_session"
                    };
                    let _ = flow.app.invoke(close, json!({"id":id})).await;
                    return;
                }
                Ok(v) => flow.report(join, v),
                Err(e) => {
                    flow.report(&format!("pty-exit:{id}"), json!({"id":id,"message":e}));
                    return;
                }
            }
            while let Some(bytes) = rx.recv().await {
                if let Err(e) = flow
                    .app
                    .invoke(
                        input,
                        json!({"id":id,"data":String::from_utf8_lossy(bytes.bytes())}),
                    )
                    .await
                {
                    flow.report("guest-input", json!({"id":id,"message":e}));
                }
            }
        });
        Ok(Box::new(GuestHandle {
            budget: InputBudget::default(),
            id,
            relay,
            tx,
            events: Some(events),
            closed: false,
        }))
    }
}
impl TerminalHandle for GuestHandle {
    fn take_events(&mut self) -> Option<mpsc::Receiver<TerminalEvent>> {
        self.events.take()
    }
    fn write(&self, b: &[u8]) -> Result<(), String> {
        self.tx
            .try_send(self.budget.reserve(b, "Guest")?)
            .map_err(|e| e.to_string())
    }
    // The host owns the shared grid.
    fn resize(&self, _: TerminalSize) -> Result<(), String> {
        Ok(())
    }
    fn close(&mut self, _: CloseReason) -> Result<(), String> {
        if !self.closed
            && let Some(flow) = current()
        {
            self.closed = true;
            flow.router.guests.lock_recover().remove(&self.id);
            let id = self.id.clone();
            let name = if self.relay {
                "close_relay_session"
            } else {
                "close_assist_session"
            };
            services::runtime().spawn(async move {
                let _ = flow.app.invoke(name, json!({"id":id})).await;
            });
        }
        Ok(())
    }
}
impl Drop for GuestHandle {
    fn drop(&mut self) {
        let _ = self.close(CloseReason::LocalRequest);
    }
}

#[tokio::test]
async fn notices_wake_without_losing_results_sent_before_wait() {
    let root = tempfile::tempdir().unwrap();
    let flow = Workflows::new(root.path().to_owned());
    flow.report_result("result", json!(true));
    tokio::time::timeout(Duration::from_secs(1), flow.wait_for_notices())
        .await
        .unwrap();
    assert_eq!(flow.drain(), [("result".into(), json!(true))]);
    flow.report("rule-match", json!(1));
    flow.report("rule-match", json!(2));
    tokio::time::timeout(Duration::from_secs(1), flow.wait_for_notices())
        .await
        .unwrap();
    assert_eq!(flow.drain().len(), 2);
    assert!(
        futures_lite::future::poll_once(flow.wait_for_notices())
            .await
            .is_none()
    );
}

#[test]
fn guest_grid_precedes_output_for_assist_and_relay_and_rejects_invalid_dimensions() {
    let router = Router::default();
    let (tx, rx) = mpsc::sync_channel(8);
    router.guests.lock_recover().insert("tab".into(), tx);
    for (cols, rows) in [(0, 24), (65538, 20), (80, 65537), (4000, 4000)] {
        router.notify(
            "assist-client-state:tab",
            json!({"id":"tab","state":"active","cols":cols,"rows":rows}),
        );
    }
    router.notify(
        "assist-client-state:other",
        json!({"id":"tab","state":"active","cols":11,"rows":11}),
    );
    router.notify(
        "assist-client-state:tab",
        json!({"id":"tab","state":"pending_approval","cols":80,"rows":24}),
    );
    assert!(rx.try_recv().is_err());
    for source in ["assist", "relay"] {
        router.notify(
            &format!("{source}-client-state:tab"),
            json!({"id":"tab","state":"active","cols":120,"rows":40}),
        );
        router.notify("pty-output:tab", json!({"id":"tab","data":"X"}));
        assert_eq!(
            rx.try_recv().unwrap(),
            TerminalEvent::HostGrid(TerminalSize {
                cols: 120,
                rows: 40
            })
        );
        assert_eq!(
            rx.try_recv().unwrap(),
            TerminalEvent::Output(Bytes::from_static(b"X"))
        );
    }
}
