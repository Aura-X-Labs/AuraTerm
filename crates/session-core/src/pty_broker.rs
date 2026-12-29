//! Local terminal session broker — the seam between "something that owns a
//! PTY" and everything that talks to one.
//!
//! `PtyBroker` owns a process-local session map used by desktop adapters.
//! The concrete terminal backend hides behind [`LocalTerminalPort`] /
//! [`TerminalHandle`]: production uses [`PortablePtyAdapter`] (portable-pty),
//! tests use `ScriptedTerminalAdapter` so session behaviour can be verified
//! without spawning real shells.
//!
//! The broker publishes raw bytes to the terminal event hub before Zmodem
//! routing or UTF-8 decoding. Local and remote consumers subscribe separately.
//!
//! The broker is also where the device-side write-authority checks live:
//! `input`/`resize` carry an `input_seq` and `fence` so a remote controller's
//! writes can be de-duplicated and fenced *at the device*, not just in the
//! cloud control plane. Local UI callers pass `0` for both, which means
//! "trusted local owner: unsequenced, not fence-checked".

use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;

use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};

use crate::pending_starts::{PendingStarts, StartTicket, CLOSED_WHILE_CONNECTING};
use crate::terminal_event_hub::{PtyAudience, SubscriptionToken, TerminalEvent, TerminalEventHub};

pub type TerminalError = String;

/// `input_seq`/`fence` value used by trusted local callers:
/// unsequenced input that bypasses fencing.
pub const LOCAL_OWNER: u64 = 0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalSize {
    pub cols: u16,
    pub rows: u16,
}

/// Bounds applied to resize requests so a malformed remote frame can never
/// drive the PTY into absurd dimensions.
const MAX_COLS: u16 = 4000;
const MAX_ROWS: u16 = 4000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseReason {
    /// The local user closed the tab / the frontend tore the session down.
    LocalRequest,
    /// A cloud console session ended (End/Revoke/timeout).
    RemoteEnd,
}

/// Everything a backend needs to open one terminal session. The shell is
/// resolved by the caller (settings/platform detection) — remote requests can
/// never inject a program, cwd or environment of their own.
#[derive(Clone, Debug, PartialEq)]
pub struct OpenTerminalRequest {
    pub session_id: String,
    pub size: TerminalSize,
    /// Explicit executable. Empty selects the default login shell on Unix.
    pub shell_path: String,
    /// Optional working directory; ignored unless it is an existing directory.
    pub cwd: Option<String>,
}

/// Acknowledgement for one `input` call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputAck {
    /// Highest sequenced input applied so far (0 while only unsequenced input
    /// has been written).
    pub input_seq: u64,
    /// False when the call was a duplicate that was acknowledged again
    /// without writing to the terminal.
    pub applied: bool,
}

/// Backend seam: opens concrete terminal sessions.
pub trait LocalTerminalPort: Send + Sync {
    fn open(&self, request: &OpenTerminalRequest)
        -> Result<Box<dyn TerminalHandle>, TerminalError>;
}

/// One live terminal session as seen by the broker. Implementations only move
/// bytes; sequencing and fencing are enforced by the broker before these are
/// called.
pub trait TerminalHandle: Send {
    /// Take the event stream exactly once; the broker pumps it into the hub.
    fn take_events(&mut self) -> Option<mpsc::Receiver<TerminalEvent>>;
    fn write(&self, bytes: &[u8]) -> Result<(), TerminalError>;
    fn resize(&self, size: TerminalSize) -> Result<(), TerminalError>;
    fn close(&mut self, reason: CloseReason) -> Result<(), TerminalError>;
}

struct SessionEntry {
    generation: Arc<std::sync::atomic::AtomicBool>,
    handle: Box<dyn TerminalHandle>,
    last_input_seq: u64,
    last_fence: u64,
    audience: Arc<PtyAudience>,
}

/// An asynchronous pane may outlive the PTY it opened. Never resolve a late
/// reply, resize or close by logical id alone.
pub struct PtyLease {
    id: String,
    generation: Arc<std::sync::atomic::AtomicBool>,
}

impl PtyLease {
    pub fn from_ticket(id: &str, ticket: &StartTicket) -> Self {
        assert!(ticket.matches(id));
        Self {
            id: id.to_owned(),
            generation: ticket.generation(),
        }
    }

    fn owns(&self, entry: &SessionEntry) -> bool {
        Arc::ptr_eq(&self.generation, &entry.generation)
    }

    pub fn write(&self, broker: &PtyBroker, bytes: &[u8]) -> Result<(), TerminalError> {
        let sessions = broker.sessions.lock().map_err(|e| e.to_string())?;
        let entry = sessions
            .get(&self.id)
            .filter(|e| self.owns(e))
            .ok_or("PTY session no longer active")?;
        entry.handle.write(bytes)
    }

    pub fn resize(&self, broker: &PtyBroker, size: TerminalSize) -> Result<(), TerminalError> {
        let sessions = broker.sessions.lock().map_err(|e| e.to_string())?;
        if let Some(entry) = sessions.get(&self.id).filter(|e| self.owns(e)) {
            entry.handle.resize(size.bounded())?;
        }
        Ok(())
    }

    pub fn close(&self, broker: &PtyBroker) -> Result<(), TerminalError> {
        let entry = {
            let mut sessions = broker.sessions.lock().map_err(|e| e.to_string())?;
            self.generation
                .store(true, std::sync::atomic::Ordering::SeqCst);
            if !sessions.get(&self.id).is_some_and(|e| self.owns(e)) {
                return Ok(());
            }
            let Some(entry) = sessions.remove(&self.id) else {
                return Ok(());
            };
            broker.hub.retire_pty(&self.id, &entry.audience);
            entry
        };
        let mut handle = entry.handle;
        handle.close(CloseReason::LocalRequest)
    }
}

impl TerminalSize {
    fn bounded(self) -> Self {
        Self {
            cols: self.cols.clamp(1, MAX_COLS),
            rows: self.rows.clamp(1, MAX_ROWS),
        }
    }
}

pub struct PtyBroker {
    port: Box<dyn LocalTerminalPort>,
    hub: Arc<TerminalEventHub>,
    sessions: Arc<Mutex<HashMap<String, SessionEntry>>>,
    /// Opens still spawning their shell, which `close` cancels.
    starts: PendingStarts,
}

impl PtyBroker {
    pub fn new(port: Box<dyn LocalTerminalPort>, hub: Arc<TerminalEventHub>) -> Self {
        Self {
            port,
            hub,
            sessions: Arc::default(),
            starts: PendingStarts::default(),
        }
    }

    pub fn hub(&self) -> &Arc<TerminalEventHub> {
        &self.hub
    }

    /// Open a new session and start pumping its raw output into the hub.
    /// Subscribe to the hub *before* calling this to observe the first bytes.
    pub fn open(&self, request: OpenTerminalRequest) -> Result<(), TerminalError> {
        let ticket = self.begin_open(&request.session_id);
        self.open_started(&ticket, request)
    }

    /// Record that `session_id` is about to open, so a `close` that arrives
    /// while the shell is still spawning cancels the open rather than finding
    /// nothing to close. Take the ticket as early as possible, then pass it to
    /// [`open_started`](Self::open_started).
    pub fn begin_open(&self, session_id: &str) -> StartTicket {
        self.starts.begin(session_id)
    }

    /// [`open`](Self::open) under a ticket from [`begin_open`](Self::begin_open).
    /// Fails with [`CLOSED_WHILE_CONNECTING`], and kills the shell it spawned,
    /// when the session was closed before it could be registered.
    pub fn open_started(
        &self,
        ticket: &StartTicket,
        request: OpenTerminalRequest,
    ) -> Result<(), TerminalError> {
        self.open_with(ticket, request, |_, _| ())
    }

    /// Subscribe after a successful open, before starting the event pump.
    /// A failed duplicate must not see the live session's output.
    pub fn open_subscribed(
        &self,
        ticket: &StartTicket,
        request: OpenTerminalRequest,
        callback: impl FnMut(&TerminalEvent) + Send + 'static,
    ) -> Result<SubscriptionToken, TerminalError> {
        self.open_with(ticket, request, |hub, id| hub.subscribe(id, callback))
    }

    fn open_with<T>(
        &self,
        ticket: &StartTicket,
        request: OpenTerminalRequest,
        register: impl FnOnce(&TerminalEventHub, &str) -> T,
    ) -> Result<T, TerminalError> {
        let session_id = request.session_id.clone();
        if !ticket.matches(&session_id) {
            return Err("PTY ticket belongs to another session".into());
        }
        {
            let sessions = self.sessions.lock().map_err(|e| e.to_string())?;
            if ticket.is_cancelled() {
                return Err(CLOSED_WHILE_CONNECTING.to_string());
            }
            if sessions.contains_key(&session_id) {
                return Err(format!("PTY session already exists: {session_id}"));
            }
        }

        let mut handle = self.port.open(&request)?;
        let events = handle
            .take_events()
            .ok_or_else(|| "terminal backend produced no event stream".to_string())?;

        let audience = Arc::new(PtyAudience::default());
        let registration;
        {
            let mut sessions = self.sessions.lock().map_err(|e| e.to_string())?;
            // Checked under the session lock, which `close` cancels under: a
            // close either sees this session registered or has cancelled it.
            if ticket.is_cancelled() {
                drop(sessions);
                let _ = handle.close(CloseReason::LocalRequest);
                return Err(CLOSED_WHILE_CONNECTING.to_string());
            }
            if sessions.contains_key(&session_id) {
                drop(sessions);
                let _ = handle.close(CloseReason::LocalRequest);
                return Err(format!("PTY session already exists: {session_id}"));
            }
            registration = register(&self.hub, &session_id);
            sessions.insert(
                session_id.clone(),
                SessionEntry {
                    generation: ticket.generation(),
                    handle,
                    last_input_seq: 0,
                    last_fence: 0,
                    audience: Arc::clone(&audience),
                },
            );
        }

        let hub = Arc::clone(&self.hub);
        let sessions = Arc::downgrade(&self.sessions);
        thread::spawn(move || {
            // A natural exit must also release the handle and reap its child.
            // If the id was reused, close() already retired this audience.
            let mut exit = None;
            while let Ok(event) = events.recv() {
                if matches!(event, TerminalEvent::Exit(_)) {
                    exit = Some(event);
                    break;
                }
                hub.publish_pty(&session_id, &event, &audience);
            }
            if let Some(sessions) = sessions.upgrade() {
                let mut sessions = sessions.lock().unwrap_or_else(|e| e.into_inner());
                if sessions
                    .get(&session_id)
                    .is_some_and(|entry| Arc::ptr_eq(&entry.audience, &audience))
                {
                    hub.retire_pty(&session_id, &audience);
                    let entry = sessions.remove(&session_id);
                    drop(sessions);
                    drop(entry);
                }
            }
            if let Some(event) = exit {
                hub.publish_pty(&session_id, &event, &audience);
            }
            hub.drop_pty(&session_id, &audience);
        });

        Ok(registration)
    }

    /// Write `bytes` to the session. Sequenced input (`input_seq > 0`) must
    /// arrive strictly in order: duplicates are re-acknowledged without a
    /// second write, gaps are rejected so a lost frame can never be silently
    /// skipped over.
    pub fn input(
        &self,
        session_id: &str,
        input_seq: u64,
        bytes: &[u8],
        fence: u64,
    ) -> Result<InputAck, TerminalError> {
        let mut sessions = self.sessions.lock().map_err(|e| e.to_string())?;
        let entry = sessions
            .get_mut(session_id)
            .ok_or_else(|| "PTY session not found".to_string())?;
        Self::check_fence(entry, fence)?;

        if input_seq == LOCAL_OWNER {
            entry.handle.write(bytes)?;
            return Ok(InputAck {
                input_seq: entry.last_input_seq,
                applied: true,
            });
        }
        if input_seq <= entry.last_input_seq {
            return Ok(InputAck {
                input_seq: entry.last_input_seq,
                applied: false,
            });
        }
        if input_seq != entry.last_input_seq + 1 {
            return Err(format!(
                "INPUT_SEQ_GAP: expected {}, got {input_seq}",
                entry.last_input_seq + 1
            ));
        }
        entry.handle.write(bytes)?;
        entry.last_input_seq = input_seq;
        Ok(InputAck {
            input_seq,
            applied: true,
        })
    }

    /// Resize the session. Missing sessions are ignored (the tab may already
    /// have exited), matching the historical `resize_pty` behaviour.
    pub fn resize(
        &self,
        session_id: &str,
        size: TerminalSize,
        fence: u64,
    ) -> Result<(), TerminalError> {
        let mut sessions = self.sessions.lock().map_err(|e| e.to_string())?;
        let Some(entry) = sessions.get_mut(session_id) else {
            return Ok(());
        };
        Self::check_fence(entry, fence)?;
        entry.handle.resize(size.bounded())
    }

    /// Close and forget the session, or cancel its open if the shell is still
    /// spawning. Idempotent: closing an unknown session is a no-op. The
    /// backend's read loop delivers the final `Exit` event.
    pub fn close(&self, session_id: &str, reason: CloseReason) -> Result<(), TerminalError> {
        let entry = {
            let mut sessions = self.sessions.lock().map_err(|e| e.to_string())?;
            self.starts.cancel(session_id);
            let entry = sessions.remove(session_id);
            // Retire under the session lock, before the id can be reopened:
            // anything subscribed from here on is for a newer session.
            if let Some(entry) = &entry {
                self.hub.retire_pty(session_id, &entry.audience);
            }
            entry
        };
        if let Some(mut entry) = entry {
            entry.handle.close(reason)?;
        }
        Ok(())
    }

    pub fn contains(&self, session_id: &str) -> bool {
        self.sessions
            .lock()
            .map(|sessions| sessions.contains_key(session_id))
            .unwrap_or(false)
    }

    fn check_fence(entry: &mut SessionEntry, fence: u64) -> Result<(), TerminalError> {
        if fence == LOCAL_OWNER {
            return Ok(());
        }
        if fence < entry.last_fence {
            return Err(format!(
                "STALE_FENCE: fence {fence} is older than {}",
                entry.last_fence
            ));
        }
        entry.last_fence = fence;
        Ok(())
    }
}

// ── Production backend: portable-pty ────────────────────────────────────────

/// Local PTY writes are nonblocking. If the queue is full or a single input
/// exceeds 8 MiB, the whole write is rejected and can be retried by the caller.
pub struct PortablePtyAdapter;

// At most 256 KiB waiting between the reader and its synchronous subscribers.
const OUTPUT_QUEUE_CAPACITY: usize = 64;

// A stopped foreground program can leave the writer blocked indefinitely.
// Bound both tiny keystrokes and large pastes without blocking the broker.
pub const INPUT_QUEUE_CAPACITY: usize = 128;
pub const MAX_INPUT_BYTES: usize = 8 * 1024 * 1024;
const INPUT_FULL: &str = "PTY input queue full. Retry when the program resumes reading.";

struct PtyInput {
    tx: mpsc::SyncSender<InputChunk>,
    budget: InputBudget,
}

/// Each transport owns one budget. The reservation follows the chunk through
/// the queue and the actual write, including cancellation and stale SSH epochs.
pub struct InputBudget(Arc<AtomicUsize>);

impl Default for InputBudget {
    fn default() -> Self {
        Self(Arc::new(AtomicUsize::new(MAX_INPUT_BYTES)))
    }
}

pub struct InputChunk {
    bytes: Vec<u8>,
    reservation: InputReservation,
}

pub struct InputReservation {
    len: usize,
    remaining: Arc<AtomicUsize>,
}

impl InputChunk {
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// For APIs taking ownership of the bytes. Hold the guard across the await.
    pub fn into_parts(self) -> (Vec<u8>, InputReservation) {
        (self.bytes, self.reservation)
    }
}

impl Drop for InputReservation {
    fn drop(&mut self) {
        // Includes the in-flight write until it finishes. Failed sends and
        // pending chunks discarded on writer exit refund their budget too.
        self.remaining.fetch_add(self.len, Ordering::Relaxed);
    }
}

impl PtyInput {
    fn channel() -> (Self, mpsc::Receiver<InputChunk>) {
        let (tx, rx) = mpsc::sync_channel(INPUT_QUEUE_CAPACITY);
        (
            Self {
                tx,
                budget: InputBudget::default(),
            },
            rx,
        )
    }

    fn write(&self, bytes: &[u8]) -> Result<(), TerminalError> {
        self.tx
            .try_send(self.budget.reserve(bytes, "PTY")?)
            .map_err(|error| match error {
                mpsc::TrySendError::Full(_) => INPUT_FULL.into(),
                mpsc::TrySendError::Disconnected(_) => "PTY input is closed".into(),
            })
    }
}

impl InputBudget {
    pub fn reserve(&self, bytes: &[u8], transport: &str) -> Result<InputChunk, TerminalError> {
        if bytes.len() > MAX_INPUT_BYTES {
            return Err(format!("{transport} input exceeds the 8 MiB limit"));
        }
        // Reserve the entire write atomically on both Rust 1.93 and newer toolchains.
        let mut free = self.0.load(Ordering::Relaxed);
        loop {
            let Some(next) = free.checked_sub(bytes.len()) else {
                return Err(if transport == "PTY" {
                    INPUT_FULL.to_owned()
                } else {
                    format!("{transport} input queue full. Retry later.")
                });
            };
            match self
                .0
                .compare_exchange_weak(free, next, Ordering::Relaxed, Ordering::Relaxed)
            {
                Ok(_) => break,
                Err(actual) => free = actual,
            }
        }
        Ok(InputChunk {
            reservation: InputReservation {
                len: bytes.len(),
                remaining: self.0.clone(),
            },
            bytes: bytes.to_vec(),
        })
    }
}

fn forward_pty_output(mut reader: impl Read, sender: mpsc::SyncSender<TerminalEvent>) {
    let mut buffer = [0_u8; 4096];
    let reason = loop {
        match reader.read(&mut buffer) {
            Ok(0) => break "PTY closed",
            Ok(size) => {
                if sender
                    .send(TerminalEvent::Output(buffer[..size].to_vec().into()))
                    .is_err()
                {
                    return;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break "PTY read error",
        }
    };
    let _ = sender.send(TerminalEvent::Exit(reason.into()));
}

struct PortablePtyHandle {
    master: Box<dyn MasterPty + Send>,
    input: PtyInput,
    child: Option<Box<dyn Child + Send>>,
    events: Option<mpsc::Receiver<TerminalEvent>>,
}

impl LocalTerminalPort for PortablePtyAdapter {
    fn open(
        &self,
        request: &OpenTerminalRequest,
    ) -> Result<Box<dyn TerminalHandle>, TerminalError> {
        Self::open_shell(request, None)
    }
}

impl PortablePtyAdapter {
    pub fn open_shell(
        request: &OpenTerminalRequest,
        version: Option<&str>,
    ) -> Result<Box<dyn TerminalHandle>, TerminalError> {
        // Only the implicit default is a login shell. An explicit path must
        // resolve to that program or report an error, never silently fall back.
        #[cfg(unix)]
        let mut command = if request.shell_path.is_empty() {
            CommandBuilder::new_default_prog()
        } else {
            let mut cmd = CommandBuilder::new(&request.shell_path);
            cmd.env("SHELL", &request.shell_path);
            cmd
        };
        #[cfg(windows)]
        let mut command = CommandBuilder::new(&request.shell_path);
        if let Some(version) = version {
            command.env("TERM_PROGRAM_VERSION", version);
        }

        if let Some(dir) = &request.cwd {
            if std::path::Path::new(dir).is_dir() {
                command.cwd(dir);
            }
        }
        Self::spawn(request.size, command)
    }
}

/// Real PTY for the automated window probe. Never use the user's shell,
/// login scripts, history, prompt or requested working directory.
pub struct SmokePtyAdapter;

impl LocalTerminalPort for SmokePtyAdapter {
    fn open(
        &self,
        request: &OpenTerminalRequest,
    ) -> Result<Box<dyn TerminalHandle>, TerminalError> {
        #[cfg(unix)]
        let command = {
            // An explicit program avoids portable-pty's login-shell argv[0].
            let mut cmd = CommandBuilder::new("/bin/sh");
            cmd.arg("-i");
            cmd.env_clear();
            cmd.env("HOME", "/");
            cmd.env("SHELL", "/bin/sh");
            cmd.env("PATH", "/usr/bin:/bin");
            cmd.env("PS1", "> ");
            cmd.env("HISTFILE", "/dev/null");
            cmd.env("INPUTRC", "/dev/null");
            #[cfg(target_os = "macos")]
            cmd.env("LC_ALL", "en_US.UTF-8");
            #[cfg(not(target_os = "macos"))]
            cmd.env("LC_ALL", "C.UTF-8");
            cmd
        };
        #[cfg(windows)]
        let command = {
            let root = std::env::var_os("SystemRoot").ok_or("Missing SystemRoot")?;
            let shell = std::path::Path::new(&root).join("System32").join("cmd.exe");
            let mut cmd = CommandBuilder::new(&shell);
            cmd.arg("/D"); // Disable Command Processor AutoRun.
            cmd.env_clear();
            cmd.env("SystemRoot", &root);
            cmd.env("COMSPEC", shell);
            cmd.env("PROMPT", "$G ");
            cmd.cwd(root);
            cmd
        };
        PortablePtyAdapter::spawn(request.size, command)
    }
}

/// Launch a fixed, unbuffered echo workload directly in a PTY. No login shell.
pub struct EchoProbe {
    pub python: std::path::PathBuf,
    pub workload: std::path::PathBuf,
}

impl LocalTerminalPort for EchoProbe {
    fn open(
        &self,
        request: &OpenTerminalRequest,
    ) -> Result<Box<dyn TerminalHandle>, TerminalError> {
        let mut cmd = CommandBuilder::new(&self.python);
        cmd.env_clear();
        #[cfg(windows)]
        cmd.env(
            "SystemRoot",
            std::env::var_os("SystemRoot").ok_or("Missing SystemRoot")?,
        );
        cmd.arg("-I");
        cmd.arg("-u");
        cmd.arg(&self.workload);
        cmd.arg("echo");
        PortablePtyAdapter::spawn(request.size, cmd)
    }
}

impl PortablePtyAdapter {
    fn spawn(
        size: TerminalSize,
        mut command: CommandBuilder,
    ) -> Result<Box<dyn TerminalHandle>, TerminalError> {
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");
        command.env("TERM_PROGRAM", "AuraTerm");
        let pty_pair = native_pty_system()
            .openpty(PtySize {
                rows: size.rows,
                cols: size.cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|error| error.to_string())?;

        // Obtain both streams before spawning so setup failures cannot orphan
        // a child that has no handle registered with the broker.
        let mut writer = pty_pair
            .master
            .take_writer()
            .map_err(|error| error.to_string())?;
        let reader = pty_pair
            .master
            .try_clone_reader()
            .map_err(|error| error.to_string())?;
        let child = pty_pair
            .slave
            .spawn_command(command)
            .map_err(|error| error.to_string())?;
        drop(pty_pair.slave);

        let (input, input_queue) = PtyInput::channel();
        // Ends when the handle (the only sender) is dropped, or when a write
        // fails because the child is gone; later writes then report an error.
        thread::spawn(move || {
            while let Ok(chunk) = input_queue.recv() {
                if writer
                    .write_all(&chunk.bytes)
                    .and_then(|()| writer.flush())
                    .is_err()
                {
                    break;
                }
            }
        });
        let (sender, receiver) = mpsc::sync_channel(OUTPUT_QUEUE_CAPACITY);
        thread::spawn(move || forward_pty_output(reader, sender));

        Ok(Box::new(PortablePtyHandle {
            master: pty_pair.master,
            input,
            child: Some(child),
            events: Some(receiver),
        }))
    }
}

impl TerminalHandle for PortablePtyHandle {
    fn take_events(&mut self) -> Option<mpsc::Receiver<TerminalEvent>> {
        self.events.take()
    }

    fn write(&self, bytes: &[u8]) -> Result<(), TerminalError> {
        self.input.write(bytes)
    }

    fn resize(&self, size: TerminalSize) -> Result<(), TerminalError> {
        self.master
            .resize(PtySize {
                rows: size.rows,
                cols: size.cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|error| error.to_string())
    }

    fn close(&mut self, _reason: CloseReason) -> Result<(), TerminalError> {
        if let Some(mut child) = self.child.take() {
            if !matches!(child.try_wait(), Ok(Some(_))) {
                let _ = child.kill();
                // Do not make a UI caller wait for the child's final cleanup.
                thread::spawn(move || {
                    let _ = child.wait();
                });
            }
        }
        Ok(())
    }
}

impl Drop for PortablePtyHandle {
    fn drop(&mut self) {
        let _ = self.close(CloseReason::LocalRequest);
    }
}

// ── Test backend: scripted sessions ─────────────────────────────────────────

/// Test double for [`LocalTerminalPort`]: records every call and lets a test
/// feed arbitrary raw bytes (including invalid UTF-8) into a session's event
/// stream.
#[cfg(any(test, feature = "test-support"))]
#[derive(Default)]
pub struct ScriptedTerminalAdapter {
    pub state: Arc<Mutex<ScriptedState>>,
}

#[cfg(any(test, feature = "test-support"))]
#[derive(Default)]
pub struct ScriptedState {
    pub opens: Vec<OpenTerminalRequest>,
    pub writes: Vec<(String, Vec<u8>)>,
    pub resizes: Vec<(String, TerminalSize)>,
    pub closes: Vec<(String, CloseReason)>,
    pub fail_next_open: bool,
    pub fail_next_write: bool,
    senders: HashMap<String, mpsc::SyncSender<TerminalEvent>>,
}

#[cfg(any(test, feature = "test-support"))]
impl ScriptedTerminalAdapter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Push a raw output chunk into an open session, as if the shell wrote it.
    pub fn emit_output(&self, session_id: &str, bytes: &[u8]) {
        let sender = self.state.lock().unwrap().senders.get(session_id).cloned();
        if let Some(sender) = sender {
            let _ = sender.send(TerminalEvent::Output(bytes.to_vec().into()));
        }
    }

    /// A second handle on a session's stream, which keeps it open after the
    /// session is closed: a killed shell's reader takes a moment to see EOF.
    pub fn hold_stream(&self, session_id: &str) -> mpsc::SyncSender<TerminalEvent> {
        self.state.lock().unwrap().senders[session_id].clone()
    }

    /// End a session's stream, as if the shell exited on its own.
    pub fn emit_exit(&self, session_id: &str, message: &str) {
        let sender = self.state.lock().unwrap().senders.get(session_id).cloned();
        if let Some(sender) = sender {
            let _ = sender.send(TerminalEvent::Exit(message.to_string()));
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
struct ScriptedHandle {
    session_id: String,
    state: Arc<Mutex<ScriptedState>>,
    events: Option<mpsc::Receiver<TerminalEvent>>,
}

#[cfg(any(test, feature = "test-support"))]
impl LocalTerminalPort for ScriptedTerminalAdapter {
    fn open(
        &self,
        request: &OpenTerminalRequest,
    ) -> Result<Box<dyn TerminalHandle>, TerminalError> {
        let mut state = self.state.lock().unwrap();
        if state.fail_next_open {
            state.fail_next_open = false;
            return Err("scripted spawn failure".to_string());
        }
        state.opens.push(request.clone());
        let (sender, receiver) = mpsc::sync_channel(OUTPUT_QUEUE_CAPACITY);
        state.senders.insert(request.session_id.clone(), sender);
        Ok(Box::new(ScriptedHandle {
            session_id: request.session_id.clone(),
            state: Arc::clone(&self.state),
            events: Some(receiver),
        }))
    }
}

#[cfg(any(test, feature = "test-support"))]
impl TerminalHandle for ScriptedHandle {
    fn take_events(&mut self) -> Option<mpsc::Receiver<TerminalEvent>> {
        self.events.take()
    }

    fn write(&self, bytes: &[u8]) -> Result<(), TerminalError> {
        let mut state = self.state.lock().unwrap();
        if std::mem::take(&mut state.fail_next_write) {
            return Err("scripted write failure".into());
        }
        state.writes.push((self.session_id.clone(), bytes.to_vec()));
        Ok(())
    }

    fn resize(&self, size: TerminalSize) -> Result<(), TerminalError> {
        let mut state = self.state.lock().unwrap();
        state.resizes.push((self.session_id.clone(), size));
        Ok(())
    }

    fn close(&mut self, reason: CloseReason) -> Result<(), TerminalError> {
        let mut state = self.state.lock().unwrap();
        state.closes.push((self.session_id.clone(), reason));
        // Dropping the sender ends the event stream, like a killed child's EOF.
        state.senders.remove(&self.session_id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn scripted_broker() -> (
        Arc<ScriptedTerminalAdapter>,
        PtyBroker,
        Arc<TerminalEventHub>,
    ) {
        let adapter = Arc::new(ScriptedTerminalAdapter::new());
        let hub = Arc::new(TerminalEventHub::new());
        let port = ScriptedTerminalAdapter {
            state: Arc::clone(&adapter.state),
        };
        let broker = PtyBroker::new(Box::new(port), Arc::clone(&hub));
        (adapter, broker, hub)
    }

    fn open_request(id: &str) -> OpenTerminalRequest {
        OpenTerminalRequest {
            session_id: id.to_string(),
            size: TerminalSize { cols: 80, rows: 24 },
            shell_path: "/bin/test-shell".to_string(),
            cwd: None,
        }
    }

    fn subscribe_events(hub: &TerminalEventHub, id: &str) -> mpsc::Receiver<TerminalEvent> {
        let (sender, receiver) = mpsc::channel();
        hub.subscribe(id, move |event| {
            let _ = sender.send(event.clone());
        });
        receiver
    }

    #[test]
    fn owned_async_input_holds_credit_until_completion_and_is_session_local() {
        let first = InputBudget::default();
        let other = InputBudget::default();
        let bytes = vec![1; MAX_INPUT_BYTES];
        let (payload, credit) = first.reserve(&bytes, "SSH").unwrap().into_parts();
        drop(payload);
        assert!(first.reserve(b"x", "SSH").is_err());
        assert!(other.reserve(b"x", "SSH").is_ok());
        drop(credit);
        assert!(first.reserve(&bytes, "SSH").is_ok());
    }

    #[test]
    fn pty_input_bounds_queued_and_in_flight_bytes_and_recovers() {
        let (tx, rx) = PtyInput::channel();
        let half = vec![42; MAX_INPUT_BYTES / 2];
        tx.write(&half).unwrap();
        let writing = rx.try_recv().unwrap();
        tx.write(&half).unwrap();
        assert_eq!(tx.write(b"over budget").unwrap_err(), INPUT_FULL);
        drop(writing);
        tx.write(&half).unwrap();
        assert_eq!(rx.try_iter().count(), 2);
        drop(rx);
        assert_eq!(tx.write(b"x").unwrap_err(), "PTY input is closed");
    }

    #[test]
    fn pty_input_bounds_tiny_writes_and_refunds_failed_sends() {
        let (tx, rx) = PtyInput::channel();
        for _ in 0..INPUT_QUEUE_CAPACITY {
            tx.write(b"x").unwrap();
        }
        assert_eq!(tx.write(b"full").unwrap_err(), INPUT_FULL);
        assert_eq!(rx.try_iter().count(), INPUT_QUEUE_CAPACITY);
        let too_large = vec![0; MAX_INPUT_BYTES + 1];
        assert!(tx.write(&too_large).is_err());
        tx.write(&too_large[..MAX_INPUT_BYTES]).unwrap();
        drop(rx);
        assert_eq!(tx.write(b"x").unwrap_err(), "PTY input is closed");
    }

    #[test]
    fn pty_reader_retries_interrupted_reads_before_reporting_exit() {
        struct OnceInterrupted(bool);
        impl Read for OnceInterrupted {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                if std::mem::take(&mut self.0) {
                    return Err(std::io::ErrorKind::Interrupted.into());
                }
                Ok(0)
            }
        }
        let (tx, rx) = mpsc::sync_channel(4);
        forward_pty_output(OnceInterrupted(true).chain(&b"after"[..]), tx);
        assert_eq!(
            rx.try_recv().unwrap(),
            TerminalEvent::Output(b"after".to_vec().into())
        );
        assert_eq!(
            rx.try_recv().unwrap(),
            TerminalEvent::Exit("PTY closed".into())
        );
    }

    #[test]
    fn open_publishes_raw_output_bytes_to_hub() {
        let (adapter, broker, hub) = scripted_broker();
        let events = subscribe_events(&hub, "s1");
        broker.open(open_request("s1")).unwrap();

        // Raw bytes with invalid UTF-8 must arrive untouched (the raw-byte
        // seam is the whole point of the hub).
        let chunk = vec![b'o', b'k', 0xFF, 0xC3];
        adapter.emit_output("s1", &chunk);
        assert_eq!(
            events.recv_timeout(Duration::from_secs(5)).unwrap(),
            TerminalEvent::Output(chunk.into())
        );
    }

    #[test]
    fn duplicate_session_id_is_rejected() {
        let (_adapter, broker, _hub) = scripted_broker();
        broker.open(open_request("s1")).unwrap();
        assert!(broker.open(open_request("s1")).is_err());
    }

    #[test]
    fn failed_open_does_not_register_session() {
        let (adapter, broker, _hub) = scripted_broker();
        adapter.state.lock().unwrap().fail_next_open = true;
        assert!(broker.open(open_request("s1")).is_err());
        assert!(!broker.contains("s1"));
    }

    #[test]
    fn local_owner_input_writes_through() {
        let (adapter, broker, _hub) = scripted_broker();
        broker.open(open_request("s1")).unwrap();
        let ack = broker
            .input("s1", LOCAL_OWNER, b"ls\n", LOCAL_OWNER)
            .unwrap();
        assert!(ack.applied);
        assert_eq!(
            adapter.state.lock().unwrap().writes,
            vec![("s1".to_string(), b"ls\n".to_vec())]
        );
    }

    #[test]
    fn input_on_unknown_session_is_an_error() {
        let (_adapter, broker, _hub) = scripted_broker();
        let error = broker.input("nope", 0, b"x", 0).unwrap_err();
        assert_eq!(error, "PTY session not found");
    }

    #[test]
    fn sequenced_input_dedupes_and_rejects_gaps() {
        let (adapter, broker, _hub) = scripted_broker();
        broker.open(open_request("s1")).unwrap();

        let first = broker.input("s1", 1, b"a", 1).unwrap();
        assert!(first.applied);
        assert_eq!(first.input_seq, 1);

        // A retransmitted frame is acknowledged but never written twice.
        let duplicate = broker.input("s1", 1, b"a", 1).unwrap();
        assert!(!duplicate.applied);
        assert_eq!(duplicate.input_seq, 1);

        // A gap means a lost frame: refuse rather than skip.
        let gap = broker.input("s1", 3, b"c", 1).unwrap_err();
        assert!(gap.starts_with("INPUT_SEQ_GAP"), "{gap}");

        assert_eq!(broker.input("s1", 2, b"b", 1).unwrap().input_seq, 2);
        assert_eq!(
            adapter.state.lock().unwrap().writes,
            vec![
                ("s1".to_string(), b"a".to_vec()),
                ("s1".to_string(), b"b".to_vec()),
            ]
        );
    }

    #[test]
    fn stale_fence_is_rejected_even_out_of_order() {
        let (adapter, broker, _hub) = scripted_broker();
        broker.open(open_request("s1")).unwrap();

        broker.input("s1", 1, b"new", 5).unwrap();
        let stale = broker.input("s1", 2, b"old", 4).unwrap_err();
        assert!(stale.starts_with("STALE_FENCE"), "{stale}");
        // Local owner (fence 0) still writes: the machine's user always wins.
        assert!(
            broker
                .input("s1", LOCAL_OWNER, b"local", LOCAL_OWNER)
                .unwrap()
                .applied
        );
        assert_eq!(adapter.state.lock().unwrap().writes.len(), 2);
    }

    #[test]
    fn resize_is_fenced_bounded_and_ignores_missing_sessions() {
        let (adapter, broker, _hub) = scripted_broker();
        broker.open(open_request("s1")).unwrap();

        broker
            .resize(
                "s1",
                TerminalSize {
                    cols: 0,
                    rows: 9999,
                },
                3,
            )
            .unwrap();
        assert_eq!(
            adapter.state.lock().unwrap().resizes,
            vec![(
                "s1".to_string(),
                TerminalSize {
                    cols: 1,
                    rows: 4000
                }
            )]
        );

        let stale = broker
            .resize("s1", TerminalSize { cols: 80, rows: 24 }, 2)
            .unwrap_err();
        assert!(stale.starts_with("STALE_FENCE"), "{stale}");

        // Unknown session: no-op, like the historical resize_pty command.
        broker
            .resize("gone", TerminalSize { cols: 80, rows: 24 }, 0)
            .unwrap();
    }

    #[test]
    fn close_is_idempotent_and_forgets_the_session() {
        let (adapter, broker, _hub) = scripted_broker();
        broker.open(open_request("s1")).unwrap();

        broker.close("s1", CloseReason::LocalRequest).unwrap();
        assert!(!broker.contains("s1"));
        assert!(broker.input("s1", 0, b"x", 0).is_err());
        // Closing again (or closing a session that never existed) is fine.
        broker.close("s1", CloseReason::LocalRequest).unwrap();
        broker.close("never", CloseReason::RemoteEnd).unwrap();

        assert_eq!(
            adapter.state.lock().unwrap().closes,
            vec![("s1".to_string(), CloseReason::LocalRequest)]
        );
    }

    #[test]
    fn exit_event_reaches_subscribers_then_session_is_dropped_from_hub() {
        let (adapter, broker, hub) = scripted_broker();
        let events = subscribe_events(&hub, "s1");
        broker.open(open_request("s1")).unwrap();

        adapter.emit_exit("s1", "shell exited");
        assert_eq!(
            events.recv_timeout(Duration::from_secs(5)).unwrap(),
            TerminalEvent::Exit("shell exited".to_string())
        );
        assert!(!broker.contains("s1"));
        assert_eq!(
            events.recv_timeout(Duration::from_secs(5)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
    }

    /// Real end-to-end smoke test over portable-pty on Unix and ConPTY.
    #[test]
    fn portable_pty_adapter_round_trips_real_bytes() {
        let hub = Arc::new(TerminalEventHub::new());
        let broker = PtyBroker::new(Box::new(PortablePtyAdapter), Arc::clone(&hub));
        let events = subscribe_events(&hub, "real");

        broker
            .open(OpenTerminalRequest {
                session_id: "real".to_string(),
                size: TerminalSize { cols: 80, rows: 24 },
                #[cfg(unix)]
                shell_path: "/bin/cat".to_string(),
                #[cfg(windows)]
                shell_path: std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into()),
                cwd: None,
            })
            .unwrap();

        #[cfg(unix)]
        let input = b"hello\n";
        #[cfg(windows)]
        let input = b"echo hello\r";
        broker
            .input("real", LOCAL_OWNER, input, LOCAL_OWNER)
            .unwrap();

        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut collected = Vec::new();
        let mut saw_hello = false;
        while std::time::Instant::now() < deadline {
            match events.recv_timeout(Duration::from_millis(250)) {
                Ok(TerminalEvent::Output(bytes)) => {
                    collected.extend_from_slice(&bytes);
                    if String::from_utf8_lossy(&collected).contains("hello") {
                        saw_hello = true;
                        break;
                    }
                }
                Ok(TerminalEvent::Exit(_)) => break,
                Ok(_) => continue,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        assert!(saw_hello, "expected echoed output, got {collected:?}");

        broker.close("real", CloseReason::LocalRequest).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut saw_exit = false;
        while std::time::Instant::now() < deadline {
            match events.recv_timeout(Duration::from_millis(250)) {
                Ok(TerminalEvent::Exit(_)) => {
                    saw_exit = true;
                    break;
                }
                Ok(_) => continue,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        assert!(saw_exit, "expected Exit after close");
        assert_eq!(
            events.recv_timeout(Duration::from_secs(5)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
    }

    #[test]
    fn slow_subscriber_backpressures_only_its_session_and_preserves_order() {
        let (adapter, broker, hub) = scripted_broker();
        let (started, waiting) = mpsc::channel();
        let (resume, paused) = mpsc::channel();
        let timeout = Duration::from_secs(5);
        hub.subscribe("slow", move |event| {
            if matches!(event, TerminalEvent::Output(bytes) if bytes.as_ref() == [0]) {
                started.send(()).unwrap();
                paused.recv_timeout(timeout).unwrap();
            }
        });
        let events = subscribe_events(&hub, "slow");
        broker.open(open_request("slow")).unwrap();
        let sender = adapter.hold_stream("slow");
        adapter.emit_output("slow", &[0]);
        waiting.recv_timeout(timeout).unwrap();
        for n in 1..=OUTPUT_QUEUE_CAPACITY {
            sender
                .try_send(TerminalEvent::Output(vec![n as u8].into()))
                .unwrap();
        }
        let exit = TerminalEvent::Exit("done".into());
        assert_eq!(
            sender.try_send(exit.clone()),
            Err(mpsc::TrySendError::Full(exit.clone()))
        );

        broker.close("slow", CloseReason::LocalRequest).unwrap();
        let fresh = subscribe_events(&hub, "slow");
        broker.open(open_request("slow")).unwrap();
        adapter.emit_output("slow", b"fresh session");
        assert_eq!(
            fresh.recv_timeout(timeout).unwrap(),
            TerminalEvent::Output(b"fresh session".to_vec().into())
        );
        resume.send(()).unwrap();
        sender.send(exit.clone()).unwrap();
        for n in 0..=OUTPUT_QUEUE_CAPACITY {
            assert_eq!(
                events.recv_timeout(timeout).unwrap(),
                TerminalEvent::Output(vec![n as u8].into())
            );
        }
        assert_eq!(events.recv_timeout(timeout).unwrap(), exit);
        assert_eq!(
            events.recv_timeout(timeout),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        assert!(broker.contains("slow"));
        assert_eq!(fresh.try_recv(), Err(mpsc::TryRecvError::Empty));
    }

    #[test]
    fn a_closed_session_winding_down_leaves_its_reused_id_alone() {
        let (adapter, broker, hub) = scripted_broker();
        let old_events = subscribe_events(&hub, "s1");
        broker.open(open_request("s1")).unwrap();
        let old_stream = adapter.hold_stream("s1");
        broker.close("s1", CloseReason::LocalRequest).unwrap();

        // The tab restarts under the same id before the old shell's reader
        // has noticed it was killed.
        let new_events = subscribe_events(&hub, "s1");
        broker.open(open_request("s1")).unwrap();
        old_stream
            .send(TerminalEvent::Exit("old shell killed".into()))
            .unwrap();
        drop(old_stream);

        // The old session's subscribers still hear how it ended...
        assert_eq!(
            old_events.recv_timeout(Duration::from_secs(5)).unwrap(),
            TerminalEvent::Exit("old shell killed".to_string())
        );
        // ...but the new session neither sees that exit nor loses its
        // subscription when the old stream is torn down.
        assert_eq!(
            old_events.recv_timeout(Duration::from_secs(5)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        adapter.emit_output("s1", b"new prompt");
        assert_eq!(
            new_events.recv_timeout(Duration::from_secs(5)).unwrap(),
            TerminalEvent::Output(b"new prompt".to_vec().into())
        );
    }

    #[test]
    fn a_close_before_spawn_avoids_opening_the_shell() {
        let (adapter, broker, _hub) = scripted_broker();
        // start_pty takes its ticket, then the tab closes before the open
        // (fork/exec) finishes: close finds no session to close yet.
        let ticket = broker.begin_open("s1");
        broker.close("s1", CloseReason::LocalRequest).unwrap();

        let result = broker.open_started(&ticket, open_request("s1"));

        assert_eq!(result, Err(CLOSED_WHILE_CONNECTING.to_string()));
        assert!(!broker.contains("s1"));
        assert!(adapter.state.lock().unwrap().opens.is_empty());
    }

    #[test]
    fn a_close_while_the_shell_spawns_cancels_the_open() {
        struct SlowOpen {
            adapter: ScriptedTerminalAdapter,
            spawned: mpsc::Sender<()>,
            resume: Mutex<mpsc::Receiver<()>>,
        }
        impl LocalTerminalPort for SlowOpen {
            fn open(
                &self,
                request: &OpenTerminalRequest,
            ) -> Result<Box<dyn TerminalHandle>, TerminalError> {
                let handle = self.adapter.open(request)?;
                self.spawned.send(()).unwrap();
                self.resume
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap();
                Ok(handle)
            }
        }
        let (spawned, ready) = mpsc::channel();
        let (resume, paused) = mpsc::channel();
        let adapter = ScriptedTerminalAdapter::new();
        let state = adapter.state.clone();
        let port = SlowOpen {
            adapter,
            spawned,
            resume: Mutex::new(paused),
        };
        let broker = Arc::new(PtyBroker::new(Box::new(port), Arc::default()));
        let opener = broker.clone();
        let opening = thread::spawn(move || opener.open(open_request("s1")));
        ready.recv_timeout(Duration::from_secs(5)).unwrap();
        broker.close("s1", CloseReason::LocalRequest).unwrap();
        resume.send(()).unwrap();
        assert_eq!(
            opening.join().unwrap(),
            Err(CLOSED_WHILE_CONNECTING.to_string())
        );
        assert!(!broker.contains("s1"));
        let state = state.lock().unwrap();
        assert_eq!(state.opens.len(), 1);
        assert_eq!(
            state.closes,
            vec![("s1".to_string(), CloseReason::LocalRequest)]
        );
    }

    #[test]
    fn a_close_before_a_restart_leaves_the_restart_alone() {
        let (_adapter, broker, _hub) = scripted_broker();
        broker.open(open_request("s1")).unwrap();
        // Restart: the old session is closed before the new open begins.
        broker.close("s1", CloseReason::LocalRequest).unwrap();
        let ticket = broker.begin_open("s1");
        broker.open_started(&ticket, open_request("s1")).unwrap();
        assert!(broker.contains("s1"));
    }

    #[cfg(unix)]
    #[test]
    fn explicit_shell_receives_terminal_environment() {
        let mut request = open_request("env");
        request.shell_path = "/usr/bin/env".into();
        let mut handle = PortablePtyAdapter::open_shell(&request, Some("test-version")).unwrap();
        let events = handle.take_events().unwrap();
        let mut bytes = Vec::new();
        while let Ok(TerminalEvent::Output(chunk)) = events.recv_timeout(Duration::from_secs(3)) {
            bytes.extend_from_slice(&chunk);
        }
        let env = String::from_utf8_lossy(&bytes);
        for expected in [
            "SHELL=/usr/bin/env",
            "COLORTERM=truecolor",
            "TERM_PROGRAM=AuraTerm",
            "TERM_PROGRAM_VERSION=test-version",
        ] {
            assert!(
                env.lines().any(|line| line == expected),
                "missing {expected}"
            );
        }
        request.shell_path = "/nonexistent/auraterm-shell".into();
        assert!(PortablePtyAdapter.open(&request).is_err());
    }

    /// A paste larger than the PTY input buffer, sent while the foreground
    /// program is not reading, must not block the caller: the input handler
    /// used to run on the main thread and froze every window.
    #[cfg(unix)]
    #[test]
    fn input_does_not_block_when_the_program_is_not_reading() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("auraterm-pty-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("never-reads.sh");
        std::fs::write(&script, "#!/bin/sh\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let hub = Arc::new(TerminalEventHub::new());
        let broker = Arc::new(PtyBroker::new(
            Box::new(PortablePtyAdapter),
            Arc::clone(&hub),
        ));
        broker
            .open(OpenTerminalRequest {
                session_id: "stuck".to_string(),
                size: TerminalSize { cols: 80, rows: 24 },
                shell_path: script.to_string_lossy().into_owned(),
                cwd: None,
            })
            .unwrap();

        // Far more than any tty input queue holds. Complete lines: canonical
        // mode silently drops the excess of one over-long line instead.
        let paste = b"# a comment line the stuck program never reads\n".repeat(32 * 1024);
        let (done_tx, done_rx) = mpsc::channel();
        let writer_broker = Arc::clone(&broker);
        thread::spawn(move || {
            let result = writer_broker.input("stuck", LOCAL_OWNER, &paste, LOCAL_OWNER);
            let _ = done_tx.send(result.map(|_| ()));
        });
        let outcome = done_rx.recv_timeout(Duration::from_secs(3));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(matches!(outcome, Ok(Ok(()))), "input blocked: {outcome:?}");

        // Nor is anything else on the broker held up behind the paste.
        let (closed_tx, closed_rx) = mpsc::channel();
        let closer = Arc::clone(&broker);
        thread::spawn(move || {
            let _ = closed_tx.send(closer.close("stuck", CloseReason::LocalRequest));
        });
        assert!(matches!(
            closed_rx.recv_timeout(Duration::from_secs(3)),
            Ok(Ok(()))
        ));
        assert!(!broker.contains("stuck"));
    }
}
