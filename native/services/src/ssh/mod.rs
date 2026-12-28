use russh::{
    client,
    keys::agent::{client::AgentClient, AgentIdentity},
    ChannelMsg, MethodKind,
};

use crate::{ServiceContext, State};
use std::collections::HashMap;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use tokio::sync::{mpsc, RwLock};

/// The russh handle for one connection. Every post-authentication method on
/// `client::Handle` takes `&self` and waits on its own reply channel, so the
/// handle is shared without a lock: a channel open that the server is slow to
/// confirm (a SOCKS target that never answers) must not stall every other
/// tunnel, SFTP request and PTY on the same connection.
type SharedSshHandle = Arc<client::Handle<known_hosts::ClientHandler>>;
type LocalAgentStream = Box<dyn russh::keys::agent::client::AgentStream + Send + Unpin + 'static>;
pub(super) const SSH_TRANSFER_PROGRESS_EVENT: &str = "ssh-transfer-progress";
pub(super) const TRANSFER_CHUNK_SIZE: usize = 64 * 1024;
pub(super) const TRANSFER_PROGRESS_EMIT_STEP: u64 = 256 * 1024;
const AURATERM_RECONNECT_SESSION_PREFIX: &str = "at-";
pub(super) const SSH_KNOWN_HOSTS_FILE: &str = "ssh_known_hosts.json";
pub(super) const SECURITY_AUDIT_LOG_FILE: &str = "security_audit.log";

#[cfg(unix)]
pub(super) async fn connect_local_agent_stream() -> Result<LocalAgentStream, String> {
    AgentClient::<tokio::net::UnixStream>::connect_env()
        .await
        .map(AgentClient::into_inner)
        .map_err(|error| format!("SSH agent unavailable: {error}"))
}

#[cfg(windows)]
pub(super) async fn connect_local_agent_stream() -> Result<LocalAgentStream, String> {
    use tokio::net::windows::named_pipe::NamedPipeClient;

    let pipe = std::env::var_os("SSH_AUTH_SOCK")
        .unwrap_or_else(|| std::ffi::OsString::from(r"\\.\pipe\openssh-ssh-agent"));
    if let Ok(client) = AgentClient::<NamedPipeClient>::connect_named_pipe(pipe).await {
        return Ok(client.into_inner());
    }

    AgentClient::connect_pageant()
        .await
        .map(AgentClient::into_inner)
        .map_err(|error| format!("OpenSSH agent and Pageant are unavailable: {error}"))
}

use auraterm_protocols::ssh_auth::{
    self as auth, authenticate_with_decoded_key, decode_private_key,
};
mod forwarding;
mod known_hosts;
pub mod native_link;
mod probe;
#[cfg(test)]
mod test_support;
mod transfer;
mod types;

// Public SSH operations and payloads used by native controls.
use types::InteractiveWriteOutcome;
#[allow(unused_imports)]
pub use types::{
    AutoLoginRule, GeneratedSshKeyPair, JumpHostConfig, KeyboardInteractivePromptPayload,
    PtyExitPayload, ReconnectSessionPromptPayload, RemoteDirectoryListing, RemoteFileEntry,
    SshHostKeyMismatchPromptPayload, SshMfaPrompt, SshTransferDirection, SshTransferMode,
    SshTransferProgressPayload, SshTransferStatus, TerminalDataPayload, TrustedSshHostKeyEntry,
};

pub use forwarding::*;
pub use known_hosts::*;
pub use probe::*;
pub use transfer::*;

pub fn ssh_generate_key_pair(
    passphrase: Option<String>,
    comment: Option<String>,
) -> Result<GeneratedSshKeyPair, String> {
    use russh::keys::ssh_key::LineEnding;
    use russh::keys::{Algorithm, HashAlg, PrivateKey};

    let mut rng = russh::keys::key::safe_rng();
    let mut key = PrivateKey::random(&mut rng, Algorithm::Ed25519)
        .map_err(|error| format!("Failed to generate Ed25519 key: {error}"))?;
    let comment = comment
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    if let Some(comment) = &comment {
        key.set_comment(comment.as_str());
    }
    if let Some(passphrase) = passphrase.filter(|value| !value.is_empty()) {
        key = key
            .encrypt(&mut rng, passphrase.as_bytes())
            .map_err(|error| format!("Failed to encrypt private key: {error}"))?;
    }

    let private_key = key
        .to_openssh(LineEnding::LF)
        .map_err(|error| format!("Failed to encode private key: {error}"))?
        .to_string();
    let mut public = key.public_key().clone();
    if let Some(comment) = comment {
        public.set_comment(comment);
    }
    let public_key = public
        .to_openssh()
        .map_err(|error| format!("Failed to encode public key: {error}"))?;
    let fingerprint = public.fingerprint(HashAlg::Sha256).to_string();
    Ok(GeneratedSshKeyPair {
        private_key,
        public_key,
        fingerprint,
    })
}

/// Per-session state consolidated into a single record.
///
/// Previously these fields lived in eight separate `Arc<Mutex<HashMap>>`s,
/// which produced significant lock contention on the keystroke hot path
/// (`write_ssh_pty_input`) and on the IO loop's teardown. We now store the
/// whole per-id record in a single `Arc<RwLock<HashMap<String, SshSessionState>>>`:
///
/// - Hot-path readers (keystroke / resize dispatch) acquire a `read()` lock,
///   clone the cheap `mpsc::Sender` they need, and release the lock before
///   awaiting on the channel `.send()`. Because `Sender` is `Clone` and just
///   bumps an Arc refcount, the read section is O(1) and non-blocking.
/// - Low-frequency mutators (session insert/remove, reconnect metadata
///   update) take a `write()` lock only briefly.
#[derive(Default)]
pub struct SshSessionState {
    /// PTY input forwarder — the channel whose receiver feeds the IO loop.
    input_tx: Option<mpsc::Sender<Vec<u8>>>,
    /// Window-resize forwarder.
    resize_tx: Option<mpsc::Sender<(u32, u32)>>,
    /// MFA / keyboard-interactive answer forwarder.
    auth_tx: Option<mpsc::Sender<String>>,
    /// Reconnect-session-name picker response forwarder.
    reconnect_prompt_tx: Option<mpsc::Sender<Option<String>>>,
    /// Host-key mismatch trust decision forwarder.
    host_key_prompt_tx: Option<mpsc::Sender<bool>>,
    /// Underlying russh handle shared across PTY / SFTP / kill paths.
    handle: Option<SharedSshHandle>,
    /// When `Some`, an auto-reconnect loop is active; notifying it stops the loop.
    reconnect_flag: Option<Arc<ReconnectCancellation>>,
    /// The `start_ssh_pty` call this record belongs to. A connection attempt
    /// may only register its shell while this is still its own token and not
    /// cancelled; closing the tab (or restarting the same id) cancels it, so
    /// an attempt that finishes afterwards tears itself down instead of
    /// leaving a shell (and a tmux/screen session) behind with no tab.
    owner: Option<Arc<ReconnectCancellation>>,
    /// When `Some`, auto-reconnect is enabled and this config is used on every retry.
    reconnect_config: Option<ReconnectConfig>,
    /// The terminal size the tab last asked for, kept even while no PTY is
    /// connected so a reconnect (or a connect still in progress) opens or
    /// resizes the remote PTY to it instead of the size at start.
    pty_size: Option<(u32, u32)>,
    /// Per-session remote (`-R`) forward registry, shared with the russh
    /// `ClientHandler`. Created lazily and reused across reconnects so the
    /// handler always sees the same map.
    remote_forwards: Option<forwarding::RemoteForwardRegistry>,
}

#[derive(Default)]
struct ReconnectCancellation {
    cancelled: AtomicBool,
    notify: Arc<tokio::sync::Notify>,
}

impl ReconnectCancellation {
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.notify.notify_waiters();
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    /// Resolves once `cancel` has been called (immediately if it already was).
    async fn cancelled(&self) {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            // Register before checking the flag so a cancel in between is not lost.
            notified.as_mut().enable();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }
}

const CLOSED_WHILE_CONNECTING: &str = "SSH session was closed while connecting";

fn owns(session: &SshSessionState, owner: &Arc<ReconnectCancellation>) -> bool {
    !owner.is_cancelled()
        && session
            .owner
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, owner))
}

#[derive(Clone)]
pub struct SshState {
    /// Single source of truth for every live SSH session, keyed by the
    /// frontend-assigned connection id.
    sessions: Arc<RwLock<HashMap<String, SshSessionState>>>,
    hub: Arc<crate::terminal_event_hub::TerminalEventHub>,
    /// Running uploads/downloads by caller-supplied transfer id, for
    /// `ssh_cancel_transfer`.
    transfers: Arc<std::sync::Mutex<HashMap<String, Arc<ReconnectCancellation>>>>,
}

#[derive(Clone)]
struct ReconnectConfig {
    host: String,
    port: u16,
    user: String,
    password: Option<String>,
    private_key: Option<String>,
    passphrase: Option<String>,
    auth_type: Option<String>,
    agent_forwarding: bool,
    jump_hosts: Vec<JumpHostConfig>,
    auto_login_rules: Vec<AutoLoginRule>,
    post_connect_commands: Vec<String>,
    reconnect_type: ReconnectType,
    session_name: String,
    checked_existing_sessions: bool,
    cols: u32,
    rows: u32,
    last_error: Option<String>,
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReconnectType {
    /// Manual reconnect: after disconnect the user can trigger a new connection from the UI.
    Manual,
    /// Reconnect only: no server-side session manager. Running tasks will be lost on disconnect.
    Simple,
    Screen,
    Tmux,
}

impl Default for SshState {
    fn default() -> Self {
        Self::new(Arc::new(crate::terminal_event_hub::TerminalEventHub::new()))
    }
}

impl SshState {
    pub fn new(hub: Arc<crate::terminal_event_hub::TerminalEventHub>) -> Self {
        Self {
            sessions: Arc::new(RwLock::new(HashMap::new())),
            hub,
            transfers: Arc::new(std::sync::Mutex::new(HashMap::new())),
        }
    }

    pub async fn contains(&self, id: &str) -> bool {
        self.input_sender(id).await.is_some()
    }

    pub async fn write_bytes(&self, id: &str, data: &[u8]) -> Result<(), String> {
        let tx = self
            .input_sender(id)
            .await
            .ok_or_else(|| "Connection not found".to_string())?;
        tx.send(data.to_vec())
            .await
            .map_err(|_| "SSH connection lost; bytes were not sent".to_string())
    }

    /// Return a snapshot clone of `T` extracted from the session at `id`,
    /// holding only a read lock during the extraction. Used on hot paths.
    async fn snapshot<T, F>(&self, id: &str, f: F) -> Option<T>
    where
        F: FnOnce(&SshSessionState) -> Option<T>,
    {
        let guard = self.sessions.read().await;
        guard.get(id).and_then(f)
    }

    /// Clone the cheap raw-byte sender for PTY input, if any.
    async fn input_sender(&self, id: &str) -> Option<mpsc::Sender<Vec<u8>>> {
        self.snapshot(id, |s| s.input_tx.clone()).await
    }

    /// Clone the MFA response sender, if any.
    async fn auth_sender(&self, id: &str) -> Option<mpsc::Sender<String>> {
        self.snapshot(id, |s| s.auth_tx.clone()).await
    }

    /// Clone the reconnect-prompt response sender, if any.
    async fn reconnect_prompt_sender(&self, id: &str) -> Option<mpsc::Sender<Option<String>>> {
        self.snapshot(id, |s| s.reconnect_prompt_tx.clone()).await
    }

    /// Clone the host-key-prompt response sender, if any.
    async fn host_key_prompt_sender(&self, id: &str) -> Option<mpsc::Sender<bool>> {
        self.snapshot(id, |s| s.host_key_prompt_tx.clone()).await
    }

    /// Clone the underlying russh handle, if any.
    async fn handle(&self, id: &str) -> Option<SharedSshHandle> {
        self.snapshot(id, |s| s.handle.clone()).await
    }

    /// Clone the reconnect config, if any.
    async fn reconnect_config(&self, id: &str) -> Option<ReconnectConfig> {
        self.snapshot(id, |s| s.reconnect_config.clone()).await
    }

    /// Mutate an existing session record under the write lock. No-op if
    /// the session has already been cleaned up.
    async fn with_session_mut<F, R>(&self, id: &str, f: F) -> Option<R>
    where
        F: FnOnce(&mut SshSessionState) -> R,
    {
        let mut guard = self.sessions.write().await;
        guard.get_mut(id).map(f)
    }

    /// Mutate the record only while `owner` (one `start_ssh_pty` call) still
    /// owns it. No-op once the record was closed or the id started again.
    async fn with_owned_session<F, R>(
        &self,
        id: &str,
        owner: &Arc<ReconnectCancellation>,
        f: F,
    ) -> Option<R>
    where
        F: FnOnce(&mut SshSessionState) -> R,
    {
        let mut guard = self.sessions.write().await;
        guard
            .get_mut(id)
            .filter(|s| {
                s.owner
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(current, owner))
            })
            .map(f)
    }

    /// Ensure a session record exists and apply a mutation closure.
    async fn upsert_session<F>(&self, id: &str, f: F)
    where
        F: FnOnce(&mut SshSessionState),
    {
        let mut guard = self.sessions.write().await;
        let entry = guard.entry(id.to_string()).or_default();
        f(entry);
    }

    /// Get (or lazily create) the per-session remote-forward registry. Used both
    /// by the connect path (handed to the `ClientHandler`) and by the tunnel
    /// commands when registering a remote (`-R`) forward target.
    async fn ensure_remote_forwards(&self, id: &str) -> forwarding::RemoteForwardRegistry {
        let mut guard = self.sessions.write().await;
        let entry = guard.entry(id.to_string()).or_default();
        entry
            .remote_forwards
            .get_or_insert_with(forwarding::new_remote_forward_registry)
            .clone()
    }

    /// The record's remote-forward registry, created if missing — but without
    /// resurrecting a record that was closed meanwhile.
    async fn existing_remote_forwards(self, id: String) -> forwarding::RemoteForwardRegistry {
        self.with_session_mut(&id, |s| {
            s.remote_forwards
                .get_or_insert_with(forwarding::new_remote_forward_registry)
                .clone()
        })
        .await
        .unwrap_or_else(forwarding::new_remote_forward_registry)
    }

    /// Register a finished connection's IO channels and handle, if `owner`
    /// still owns the record. Checked and written under one write lock, so a
    /// concurrent close either sees the handle (and kills the remote session
    /// itself) or makes this return `false`.
    async fn claim_session(
        self,
        id: String,
        owner: Arc<ReconnectCancellation>,
        handle: SharedSshHandle,
        input_tx: mpsc::Sender<Vec<u8>>,
        resize_tx: mpsc::Sender<(u32, u32)>,
        opened_size: (u32, u32),
    ) -> bool {
        let mut guard = self.sessions.write().await;
        match guard.get_mut(&id) {
            Some(s) if owns(s, &owner) => {
                // The tab may have been resized while this attempt connected;
                // queue that size for the IO loop to apply first.
                if let Some(size) = s.pty_size.filter(|size| *size != opened_size) {
                    let _ = resize_tx.try_send(size);
                }
                s.input_tx = Some(input_tx);
                s.resize_tx = Some(resize_tx);
                s.handle = Some(handle);
                true
            }
            _ => false,
        }
    }

    /// Remember the tab's size, connected or not, and return the live PTY's
    /// resize sender if there is one.
    async fn record_pty_size(
        &self,
        id: &str,
        cols: u32,
        rows: u32,
    ) -> Option<Option<mpsc::Sender<(u32, u32)>>> {
        self.with_session_mut(id, |s| {
            s.pty_size = Some((cols, rows));
            if let Some(config) = s.reconnect_config.as_mut() {
                config.cols = cols;
                config.rows = rows;
            }
            s.resize_tx.clone()
        })
        .await
    }

    /// Read-only access to the remote-forward registry, if one exists.
    async fn remote_forwards_opt(&self, id: &str) -> Option<forwarding::RemoteForwardRegistry> {
        let guard = self.sessions.read().await;
        guard.get(id).and_then(|s| s.remote_forwards.clone())
    }
}

fn shell_escape(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

fn build_screen_attach_command(session_name: &str) -> String {
    let escaped_session_name = shell_escape(session_name);
    let screen_term_candidates = [
        "screen.xterm-256color",
        "screen-256color",
        "screen",
        "xterm-256color",
        "vt100",
    ]
    .iter()
    .map(|candidate| shell_escape(candidate))
    .collect::<Vec<_>>()
    .join(" ");
    format!(
        concat!(
            "screen_term=''; ",
            "for candidate in {candidates}; do ",
            "if infocmp \"$candidate\" >/dev/null 2>&1 || TERM=\"$candidate\" tput longname >/dev/null 2>&1; then ",
            "screen_term=\"$candidate\"; break; ",
            "fi; ",
            "done; ",
            "[ -n \"$screen_term\" ] || screen_term='vt100'; ",
            "tmp_rc=$(mktemp /tmp/auraterm-screenrc.XXXXXX 2>/dev/null || mktemp -t auraterm-screenrc.XXXXXX) || exit 1; ",
            "printf '%s\\n%s\\n%s\\n%s\\n' \"term $screen_term\" 'termcapinfo xterm* ti@:te@' 'defscrollback 10000' 'escape ^Bb' > \"$tmp_rc\"; ",
            "printf '\\033[32m[AuraTerm] Screen mode: TERM=%s, wheel scroll and 10000 lines scrollback enabled. Escape key is Ctrl+B.\\033[0m\\n' \"$screen_term\"; ",
            "screen -S {sess} -X eval \"term $screen_term\" 'termcapinfo xterm* ti@:te@' 'defscrollback 10000' 'escape ^Bb' >/dev/null 2>&1 || true; ",
            "screen -T \"$screen_term\" -dr {sess} 2>/dev/null || screen -c \"$tmp_rc\" -T \"$screen_term\" -S {sess}; ",
            "status=$?; rm -f \"$tmp_rc\"; exit $status"
        ),
        sess = escaped_session_name,
        candidates = screen_term_candidates,
    )
}

// Probe the client without starting a server. tmux 3.2+ accepts per-client
// features. Older tmux needs a server option before the first client attaches,
// so queue it with new-session (which also starts the server if necessary).
const TMUX_ATTACH: &str = r#"
session=$1
set --
if tmux -T RGB -V >/dev/null 2>&1; then
    set -- -T RGB
elif ! tmux show-options -s terminal-overrides 2>/dev/null | grep -Fq "xterm-256color:Tc"; then
    set -- set-option -as terminal-overrides ",xterm-256color:Tc" ";"
fi
tmux "$@" new-session -A -s "$session" 2>/dev/null ||
    tmux attach-session -t "$session" 2>/dev/null ||
    tmux new-session -s "$session"
tmux set -g mouse on 2>/dev/null
true
"#;

fn build_tmux_attach_command(session_name: &str) -> String {
    // Keep the session name out of the script and pass it as $1.
    format!(
        "sh -c {} sh {}",
        shell_escape(TMUX_ATTACH),
        shell_escape(session_name)
    )
}

fn auraterm_reconnect_session_name(id: &str) -> String {
    format!("{AURATERM_RECONNECT_SESSION_PREFIX}{id}")
}

/// Clear all transient channels/handles for a session while keeping the
/// reconnect config and reconnect flag (so auto-reconnect can restart).
///
/// Like every cleanup run by a connect attempt or reconnect loop, it only
/// touches the record while `owner` still owns it: after a restart of the
/// same id the record belongs to the new session, which an old task's
/// cleanup must not strip. Returns whether it applied.
async fn cleanup_ssh_runtime_state(
    state: &SshState,
    id: &str,
    owner: &Arc<ReconnectCancellation>,
) -> bool {
    state
        .with_owned_session(id, owner, |s| {
            s.input_tx = None;
            s.resize_tx = None;
            s.auth_tx = None;
            s.handle = None;
            s.reconnect_prompt_tx = None;
            s.host_key_prompt_tx = None;
        })
        .await
        .is_some()
}

/// Clear transient state plus the reconnect config. Auto-reconnect flag is
/// preserved so the reconnect loop can observe cancellation. Owner-scoped
/// like [`cleanup_ssh_runtime_state`].
async fn cleanup_ssh_session(
    state: &SshState,
    id: &str,
    owner: &Arc<ReconnectCancellation>,
) -> bool {
    state
        .with_owned_session(id, owner, |s| {
            s.input_tx = None;
            s.resize_tx = None;
            s.auth_tx = None;
            s.handle = None;
            s.reconnect_prompt_tx = None;
            s.host_key_prompt_tx = None;
            s.reconnect_config = None;
        })
        .await
        .is_some()
    // Do NOT clear reconnect_flag here — that's handled only in close_ssh_pty
    // to allow the reconnect loop to restart the connection.
}

/// Stop reconnect loop for a session and clean up all state, finally dropping
/// the entire session record. Returns the record's remote-forward registry so
/// a restart of the same tab can carry its `-R` forwards over.
async fn stop_and_cleanup_ssh_session(
    state: &SshState,
    id: &str,
) -> Option<forwarding::RemoteForwardRegistry> {
    let session = state.sessions.write().await.remove(id)?;
    if let Some(notify) = session.reconnect_flag {
        notify.cancel();
    }
    if let Some(owner) = session.owner {
        owner.cancel();
    }
    // The IO task owns another handle/channel reference. Removing the
    // record alone cannot close it; disconnect also wakes channel.wait().
    if let Some(handle) = session.handle {
        if let Err(error) = handle
            .disconnect(russh::Disconnect::ByApplication, "Session closed", "en")
            .await
        {
            crate::warn_log!("[ssh] {} disconnect failed: {}", id, error);
        }
    }
    session.remote_forwards
}

async fn get_ssh_handle(state: &SshState, id: &str) -> Result<SharedSshHandle, String> {
    state
        .handle(id)
        .await
        .ok_or_else(|| "SSH session is not ready yet".to_string())
}

async fn set_reconnect_session_metadata(
    state: SshState,
    id: String,
    session_name: Option<String>,
    checked_existing_sessions: Option<bool>,
) {
    state
        .with_session_mut(&id, |s| {
            if let Some(config) = s.reconnect_config.as_mut() {
                if let Some(name) = session_name {
                    config.session_name = name;
                }
                if let Some(checked) = checked_existing_sessions {
                    config.checked_existing_sessions = checked;
                }
            }
        })
        .await;
}

async fn open_ssh_channel(
    state: &SshState,
    id: &str,
) -> Result<russh::Channel<client::Msg>, String> {
    let handle = get_ssh_handle(state, id).await?;
    handle
        .channel_open_session()
        .await
        .map_err(|error| format!("Failed to open SSH channel: {error}"))
}

pub async fn answer_ssh_mfa(
    state: State<'_, SshState>,
    id: String,
    responses: Vec<String>,
) -> Result<(), String> {
    // Clone the sender under the read lock so the mpsc awaits run lock-free.
    let tx = state
        .auth_sender(&id)
        .await
        .ok_or_else(|| "Auth response channel not found".to_string())?;
    for response in responses {
        tx.send(response)
            .await
            .map_err(|_| "Failed to send MFA response".to_string())?;
    }
    Ok(())
}

pub async fn answer_ssh_reconnect_choice(
    state: State<'_, SshState>,
    id: String,
    session_name: Option<String>,
) -> Result<(), String> {
    let tx = state
        .reconnect_prompt_sender(&id)
        .await
        .ok_or_else(|| "Reconnect prompt channel not found".to_string())?;

    tx.send(session_name.filter(|value| !value.trim().is_empty()))
        .await
        .map_err(|_| "Failed to send reconnect choice".to_string())
}

pub async fn answer_ssh_host_key_mismatch(
    state: State<'_, SshState>,
    id: String,
    trust_new_fingerprint: bool,
) -> Result<(), String> {
    let tx = state
        .host_key_prompt_sender(&id)
        .await
        .ok_or_else(|| "Host key prompt channel not found".to_string())?;

    tx.send(trust_new_fingerprint)
        .await
        .map_err(|_| "Failed to send host key decision".to_string())
}

pub async fn rename_ssh_session(
    state: State<'_, SshState>,
    id: String,
    new_name: String,
) -> Result<(), String> {
    let new_name = new_name.trim().to_string();
    if new_name.is_empty() {
        return Err("New session name cannot be empty".to_string());
    }

    let (old_name, reconnect_type) = state
        .reconnect_config(&id)
        .await
        .map(|c| (c.session_name.clone(), c.reconnect_type))
        .ok_or_else(|| "SSH session not found or not in reconnect mode".to_string())?;

    if old_name == new_name {
        return Ok(());
    }

    let rename_cmd = match reconnect_type {
        ReconnectType::Tmux => format!(
            "tmux rename-session -t {} {} 2>/dev/null || true",
            shell_escape(&old_name),
            shell_escape(&new_name),
        ),
        ReconnectType::Screen => format!(
            "screen -S {} -X sessionname {} 2>/dev/null; true",
            shell_escape(&old_name),
            shell_escape(&new_name),
        ),
        _ => return Err("Session is not in screen/tmux mode".to_string()),
    };

    let handle = get_ssh_handle(&state, &id).await?;
    run_remote_command_capture(handle, rename_cmd).await?;

    state
        .with_session_mut(&id, |s| {
            if let Some(config) = s.reconnect_config.as_mut() {
                config.session_name = new_name;
            }
        })
        .await;

    Ok(())
}

pub async fn write_ssh_pty_input(
    app: ServiceContext,
    state: State<'_, SshState>,
    id: String,
    data: String,
) -> Result<(), String> {
    // Hot path: acquire the read lock only long enough to clone the cheap
    // mpsc::Sender, then drop the lock before awaiting on `.send()`. This
    // lets concurrent keystrokes and IO-loop teardown proceed in parallel.
    let tx = state.input_sender(&id).await;

    if let Some(tx) = tx {
        if tx.send(data.into_bytes()).await.is_err() {
            let message = "SSH connection lost; input was not sent".to_string();
            let _ = app.emit(
                &crate::util::session_event("pty-output", &id),
                TerminalDataPayload {
                    id,
                    data: format!("\r\n\x1b[31m[{message}]\x1b[0m\r\n"),
                },
            );
            Err(message)
        } else {
            Ok(())
        }
    } else {
        Err("Connection not found".to_string())
    }
}

pub async fn write_ssh_pty_bytes(
    state: State<'_, SshState>,
    id: String,
    data: Vec<u8>,
) -> Result<(), String> {
    let tx = state
        .input_sender(&id)
        .await
        .ok_or_else(|| "Connection not found".to_string())?;
    tx.send(data)
        .await
        .map_err(|_| "SSH connection lost; bytes were not sent".to_string())
}

pub async fn resize_ssh_pty(
    state: State<'_, SshState>,
    id: String,
    cols: u32,
    rows: u32,
) -> Result<(), String> {
    // Record the size even while disconnected or still connecting — it is
    // applied when the PTY (re)opens — and send to a live PTY lock-free.
    let tx = state
        .record_pty_size(&id, cols, rows)
        .await
        .ok_or_else(|| "Connection not found".to_string())?;
    if let Some(tx) = tx {
        let _ = tx.send((cols, rows)).await;
    }
    Ok(())
}

pub async fn close_ssh_pty(
    state: State<'_, SshState>,
    forwarding: State<'_, ForwardingState>,
    zmodem: State<'_, crate::zmodem::ZmodemState>,
    id: String,
) -> Result<(), String> {
    // Tear down any port forwards bound to this session before the handle dies.
    forwarding::stop_session_tunnels(forwarding.inner(), &id).await;
    zmodem.reset_session(&id);

    // Cancel any connection attempt still in flight before looking for a
    // handle: from here on it cannot register, so it either already did (and
    // the handle is seen below) or it tears itself down.
    let (config, handle) = {
        let guard = state.sessions.write().await;
        match guard.get(&id) {
            Some(s) => {
                if let Some(owner) = &s.owner {
                    owner.cancel();
                }
                (s.reconnect_config.clone(), s.handle.clone())
            }
            None => (None, None),
        }
    };

    // For session-persistence modes (tmux/screen), try to destroy the remote session first.
    if let Some(cfg) = config {
        let kill_cmd = multiplexer_kill_command(cfg.reconnect_type, &cfg.session_name);
        if let Some(cmd) = kill_cmd {
            if let Some(handle) = handle {
                // Best-effort: open a channel, run the kill command, ignore errors.
                let _ = async {
                    let channel = handle.channel_open_session().await?;
                    channel.exec(true, cmd).await?;
                    // Drain until EOF so the server has time to process the command.
                    let mut ch = channel;
                    loop {
                        match ch.wait().await {
                            Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) | None => break,
                            _ => {}
                        }
                    }
                    Ok::<_, russh::Error>(())
                }
                .await;
            }
        }
    }
    stop_and_cleanup_ssh_session(state.inner(), &id).await;
    Ok(())
}

/// The command that ends the tmux/screen session a tab was attached to.
fn multiplexer_kill_command(reconnect_type: ReconnectType, session_name: &str) -> Option<String> {
    match reconnect_type {
        ReconnectType::Manual | ReconnectType::Simple => None,
        ReconnectType::Tmux => Some(format!(
            "tmux kill-session -t {} 2>/dev/null; exit 0",
            shell_escape(session_name)
        )),
        ReconnectType::Screen => Some(format!(
            "screen -S {} -X quit 2>/dev/null; exit 0",
            shell_escape(session_name)
        )),
    }
}

/// Tear down a connection whose tab went away before it could register: end
/// the tmux/screen session it attached to or created, then the transport.
async fn abandon_unclaimed_connection(
    handle: SharedSshHandle,
    mut channel: russh::Channel<client::Msg>,
    multiplexer: Option<(ReconnectType, String)>,
) {
    if let Some(command) =
        multiplexer.and_then(|(kind, name)| multiplexer_kill_command(kind, &name))
    {
        // The attach command was just sent; give it a moment to create the
        // session (its first screen draw says it has) so the kill finds it.
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                match channel.wait().await {
                    Some(ChannelMsg::Data { .. }) | Some(ChannelMsg::ExtendedData { .. }) => break,
                    Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) | None => break,
                    _ => {}
                }
            }
        })
        .await;
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            run_remote_command_capture(handle.clone(), command),
        )
        .await;
    }
    let _ = channel.close().await;
    let _ = handle
        .disconnect(russh::Disconnect::ByApplication, "Session closed", "en")
        .await;
}

/// Why a connection attempt failed, and whether the reconnect loop should try
/// again with the same settings.
#[derive(Debug)]
struct ConnectError {
    message: String,
    /// `false` for failures that will repeat verbatim on every retry — wrong
    /// credentials, a key that will not decode, no ssh-agent, a host key the
    /// user refused — so the loop stops instead of retrying every 5 s forever.
    retryable: bool,
}

impl ConnectError {
    fn terminal(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            retryable: false,
        }
    }

    fn map_message(self, f: impl FnOnce(String) -> String) -> Self {
        Self {
            message: f(self.message),
            retryable: self.retryable,
        }
    }
}

/// Plain messages are network-level failures unless they read like a
/// server's authentication rejection.
impl From<String> for ConnectError {
    fn from(message: String) -> Self {
        let retryable = !is_auth_error(&message);
        Self { message, retryable }
    }
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// Where keyboard-interactive (MFA) prompts are shown. The payload's `id` is
/// filled in by the sink.
type PromptSink = Arc<dyn Fn(KeyboardInteractivePromptPayload) + Send + Sync>;

fn app_prompt_sink(app: ServiceContext, id: String) -> PromptSink {
    Arc::new(move |mut payload: KeyboardInteractivePromptPayload| {
        payload.id = id.clone();
        let _ = app.emit(&crate::util::session_event("ssh-mfa-prompt", &id), payload);
    })
}

/// Authenticate an SSH session and return a connected handle.
#[allow(clippy::too_many_arguments)]
fn authenticate_ssh(
    host: String,
    port: u16,
    user: String,
    password: Option<String>,
    private_key: Option<String>,
    passphrase: Option<String>,
    auth_type: Option<String>,
    agent_forwarding: bool,
    jump_hosts: Vec<JumpHostConfig>,
    app: ServiceContext,
    id: String,
    auth_response_rx: &mut mpsc::Receiver<String>,
    remote_forwards: forwarding::RemoteForwardRegistry,
) -> std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<SharedSshHandle, ConnectError>> + Send + '_>,
> {
    Box::pin(async move {
        let mut current: Option<SharedSshHandle> = None;
        let prompts = app_prompt_sink(app.clone(), id.clone());

        for jump in jump_hosts {
            let (mut session, observed) = if let Some(previous) = current.as_ref() {
                let channel =
                    open_proxy_channel(previous.clone(), jump.host.clone(), jump.port).await?;
                known_hosts::connect_stream_with_expected_fingerprint(
                    channel.into_stream(),
                    None,
                    forwarding::new_remote_forward_registry(),
                    false,
                )
                .await
                .map_err(|(error, _)| error)?
            } else {
                known_hosts::connect_with_expected_fingerprint(
                    jump.host.clone(),
                    jump.port,
                    None,
                    forwarding::new_remote_forward_registry(),
                    false,
                )
                .await
                .map_err(|(error, _)| error)?
            };

            verify_host_fingerprint(
                app.clone(),
                id.clone(),
                jump.host.clone(),
                jump.port,
                observed,
            )
            .await?;
            session = authenticate_connected_session(
                session,
                jump.user.clone(),
                Some(jump.auth_type.clone()),
                jump.password.clone(),
                jump.private_key.clone(),
                jump.passphrase.clone(),
                &prompts,
                auth_response_rx,
            )
            .await
            .map_err(|error| {
                error.map_message(|message| {
                    format!(
                        "ProxyJump {}@{}:{}: {message}",
                        jump.user, jump.host, jump.port
                    )
                })
            })?;
            current = Some(Arc::new(session));
        }

        let (mut session, observed) = if let Some(previous) = current.as_ref() {
            let channel = open_proxy_channel(previous.clone(), host.clone(), port).await?;
            known_hosts::connect_stream_with_expected_fingerprint(
                channel.into_stream(),
                None,
                remote_forwards,
                agent_forwarding,
            )
            .await
            .map_err(|(error, _)| error)?
        } else {
            known_hosts::connect_with_expected_fingerprint(
                host.clone(),
                port,
                None,
                remote_forwards,
                agent_forwarding,
            )
            .await
            .map_err(|(error, _)| error)?
        };

        verify_host_fingerprint(app.clone(), id.clone(), host.clone(), port, observed).await?;
        session = authenticate_connected_session(
            session,
            user,
            auth_type,
            password,
            private_key,
            passphrase,
            &prompts,
            auth_response_rx,
        )
        .await?;

        Ok(Arc::new(session))
    })
}

async fn open_proxy_channel(
    handle: SharedSshHandle,
    host: String,
    port: u16,
) -> Result<russh::Channel<client::Msg>, String> {
    // The jump host connects to the next hop before confirming the channel; a
    // next hop that drops SYNs would otherwise leave this waiting on the jump
    // host's own connect timeout, or forever.
    let limit = known_hosts::SSH_TCP_CONNECT_TIMEOUT;
    match tokio::time::timeout(
        limit,
        handle.channel_open_direct_tcpip(host.clone(), port.into(), "127.0.0.1".to_string(), 0),
    )
    .await
    {
        Ok(result) => {
            result.map_err(|error| format!("ProxyJump channel to {host}:{port} failed: {error}"))
        }
        Err(_) => Err(format!(
            "ProxyJump channel to {host}:{port} failed: no answer within {}",
            crate::connection_test::describe_duration(limit)
        )),
    }
}

async fn verify_host_fingerprint(
    app: ServiceContext,
    id: String,
    host: String,
    port: u16,
    observed: Option<String>,
) -> Result<(), ConnectError> {
    let observed =
        observed.ok_or_else(|| format!("SSH server {host}:{port} did not present a host key"))?;
    let scope = known_hosts::known_host_scope(&host, port);
    // A trust store that cannot be read stays unreadable on the next attempt.
    let store = known_hosts::load_known_hosts(&app)
        .await
        .map_err(ConnectError::terminal)?;

    if let Some(expected) = store.hosts.get(&scope).cloned() {
        if expected == observed {
            return Ok(());
        }
        let trust = known_hosts::prompt_for_host_key_override(
            &app,
            app.state::<SshState>().inner().clone(),
            &id,
            &host,
            port,
            &expected,
            &observed,
        )
        .await
        .map_err(ConnectError::terminal)?;
        if !trust {
            // The same key will be presented again; asking every 5 s would
            // just repeat the question the user already answered.
            return Err(ConnectError::terminal(format!(
                "SSH host key changed for {scope}. Connection cancelled by user."
            )));
        }
        known_hosts::append_host_key_override_audit_log(&app, &host, port, &expected, &observed)
            .await?;
        // The user approved exactly this replacement.
        known_hosts::update_known_hosts(&app, |store| {
            store.hosts.insert(scope, observed);
            Ok(())
        })
        .await?;
        return Ok(());
    }

    // First contact: trust on first use, unless another connection recorded
    // a different key for this host in the meantime.
    let newly_trusted = known_hosts::update_known_hosts(&app, |store| match store.hosts.get(&scope) {
        Some(recorded) if *recorded != observed => Err(format!(
            "SSH host key for {scope} was just recorded with a different fingerprint; reconnect to review it"
        )),
        Some(_) => Ok(false),
        None => {
            store.hosts.insert(scope.clone(), observed.clone());
            Ok(true)
        }
    })
    .await
    .map_err(ConnectError::terminal)?;
    // The key is already trusted; a log that cannot be written must not undo
    // that or fail the connection.
    if newly_trusted {
        if let Err(error) =
            known_hosts::append_host_key_first_trust_audit_log(&app, &host, port, &observed).await
        {
            crate::warn_log!("[ssh] could not record the first-use trust of {scope}: {error}");
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn authenticate_connected_session<'a>(
    mut session: client::Handle<known_hosts::ClientHandler>,
    user: String,
    auth_type: Option<String>,
    password: Option<String>,
    private_key: Option<String>,
    passphrase: Option<String>,
    prompts: &'a PromptSink,
    auth_response_rx: &'a mut mpsc::Receiver<String>,
) -> std::pin::Pin<
    Box<
        dyn std::future::Future<
                Output = Result<client::Handle<known_hosts::ClientHandler>, ConnectError>,
            > + Send
            + 'a,
    >,
> {
    Box::pin(async move {
        let password = password.filter(|value| !value.is_empty());
        let private_key = private_key.filter(|value| !value.trim().is_empty());
        let method = effective_auth_method(auth_type, &password, &private_key);

        // Decode up front: a key that will not decode is a local problem and must
        // not cost a round trip (or a retry).
        let decoded_key = match method.as_str() {
            "key" => {
                let key = private_key
                    .as_deref()
                    .ok_or_else(|| ConnectError::terminal("Private key is required"))?;
                // A wrong or missing passphrase fails identically on every retry.
                Some(Arc::new(
                    decode_private_key(key, passphrase.as_deref())
                        .map_err(ConnectError::terminal)?,
                ))
            }
            "password" if password.is_none() => {
                return Err(ConnectError::terminal("Password is required"))
            }
            "agent" | "password" | "none" => None,
            other => {
                return Err(ConnectError::terminal(format!(
                    "Unsupported SSH auth type: {other}"
                )))
            }
        };

        // Factors the server already accepted (`partial_success`), and whether
        // keyboard-interactive was tried at all.
        let mut accepted = Vec::<MethodKind>::new();
        let mut tried_interactive = false;
        let mut step = match method.as_str() {
            "key" => MethodKind::PublicKey,
            "agent" => MethodKind::PublicKey,
            "password" => MethodKind::Password,
            _ => MethodKind::KeyboardInteractive,
        };
        // Each round answers one factor; a server asking for more than a few
        // (publickey, then password, then OTP) is not one we can satisfy anyway.
        for _ in 0..4 {
            tried_interactive |= step == MethodKind::KeyboardInteractive;
            let result = match step {
                MethodKind::PublicKey => match &decoded_key {
                    Some(key) => {
                        authenticate_with_decoded_key(&mut session, user.clone(), key.clone())
                            .await?
                    }
                    None => match try_agent_identities(&mut session, &user).await {
                        Ok(result) => result,
                        // No agent, or an empty one: retrying every 5 s will not start one.
                        Err(AgentAuthError::Unavailable(message)) => {
                            return Err(ConnectError::terminal(message))
                        }
                        Err(error) => return Err(error.into_message().into()),
                    },
                },
                MethodKind::Password => {
                    let password = password.clone().unwrap_or_default();
                    session
                        .authenticate_password(user.clone(), password)
                        .await
                        .map_err(|error| format!("Password auth error: {error}"))?
                }
                _ => {
                    let started = session
                        .authenticate_keyboard_interactive_start(user.clone(), None)
                        .await;
                    run_keyboard_interactive(&mut session, started, prompts, auth_response_rx)
                        .await?
                }
            };

            let (remaining, partial_success) = match result {
                client::AuthResult::Success => return Ok(session),
                client::AuthResult::Failure {
                    remaining_methods,
                    partial_success,
                } => (remaining_methods, partial_success),
            };

            step = if partial_success {
                // This factor was accepted and the server wants another one, e.g.
                // publickey followed by a keyboard-interactive OTP.
                accepted.push(step);
                match next_auth_factor(
                    &remaining,
                    &accepted,
                    decoded_key.is_some() || method == "agent",
                    password.is_some(),
                ) {
                    Some(next) => next,
                    None => {
                        let offered = remaining
                            .iter()
                            .map(<&str>::from)
                            .collect::<Vec<_>>()
                            .join(", ");
                        return Err(ConnectError::terminal(format!(
                        "The server requires another authentication step ({offered}) that this connection cannot provide"
                    )));
                    }
                }
            } else if step == MethodKind::Password && !tried_interactive {
                // Many servers reject the plain password method but take the same
                // password (or an OTP) through keyboard-interactive.
                MethodKind::KeyboardInteractive
            } else {
                return Err(ConnectError::terminal(match (step, method.as_str()) {
                    (MethodKind::PublicKey, "agent") => {
                        "SSH agent authentication failed for every identity"
                    }
                    (MethodKind::PublicKey, _) => "Private key authentication failed",
                    _ => "Authentication failed",
                }));
            };
        }
        Err(ConnectError::terminal(
            "Authentication failed: too many authentication steps",
        ))
    })
}

/// After a factor was accepted with `partial_success`, pick the next method
/// the server still offers and this connection can answer, without repeating
/// one that already passed. A method that was *rejected* earlier may be tried
/// again: with `AuthenticationMethods keyboard-interactive,password` the
/// password is refused until the OTP step is done. Keyboard-interactive comes
/// first: it is how OTPs and most second factors are asked for.
fn next_auth_factor(
    remaining: &[MethodKind],
    accepted: &[MethodKind],
    has_public_key: bool,
    has_password: bool,
) -> Option<MethodKind> {
    [
        (MethodKind::KeyboardInteractive, true),
        (MethodKind::Password, has_password),
        (MethodKind::PublicKey, has_public_key),
    ]
    .into_iter()
    .find(|(kind, available)| *available && remaining.contains(kind) && !accepted.contains(kind))
    .map(|(kind, _)| kind)
}

/// The auth method to use when the caller did not name one: a key beats a
/// password beats keyboard-interactive. Expects blank values already dropped.
///
/// Shared with the connection test so both paths pick the same method.
fn effective_auth_method(
    auth_type: Option<String>,
    password: &Option<String>,
    private_key: &Option<String>,
) -> String {
    auth_type.unwrap_or_else(|| {
        if private_key.is_some() {
            "key".to_string()
        } else if password.is_some() {
            "password".to_string()
        } else {
            "none".to_string()
        }
    })
}

/// Why agent authentication never got a verdict from the server.
enum AgentAuthError {
    /// No agent to talk to, or one with no keys in it.
    Unavailable(String),
    /// The agent or the server broke off mid-way.
    Failed(String),
}

impl AgentAuthError {
    fn into_message(self) -> String {
        match self {
            Self::Unavailable(message) | Self::Failed(message) => message,
        }
    }
}

/// Offer every agent identity in turn until one is accepted.
///
/// Returns the server's verdict: `Success` on the first accepted key, or the
/// last `Failure` once every identity was refused (with `partial_success` set
/// if any of them got that far).
fn try_agent_identities<'a>(
    session: &'a mut client::Handle<known_hosts::ClientHandler>,
    user: &'a str,
) -> std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<client::AuthResult, AgentAuthError>> + Send + 'a>,
> {
    Box::pin(async move {
        let stream = connect_local_agent_stream()
            .await
            .map_err(AgentAuthError::Unavailable)?;
        offer_agent_identities(session, user, stream).await
    })
}

/// [`try_agent_identities`] against an already connected agent.
fn offer_agent_identities<'a>(
    session: &'a mut client::Handle<known_hosts::ClientHandler>,
    user: &'a str,
    stream: LocalAgentStream,
) -> std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<client::AuthResult, AgentAuthError>> + Send + 'a>,
> {
    Box::pin(async move {
        let mut agent = AgentClient::connect(stream);
        let identities = agent.request_identities().await.map_err(|error| {
            AgentAuthError::Unavailable(format!("Failed to list SSH agent identities: {error}"))
        })?;
        if identities.is_empty() {
            return Err(AgentAuthError::Unavailable(
                "SSH agent has no identities".to_string(),
            ));
        }
        let rsa_hash = session
            .best_supported_rsa_hash()
            .await
            .map_err(|error| {
                AgentAuthError::Failed(format!("Failed to determine RSA hash algorithm: {error}"))
            })?
            .flatten();

        let mut remaining = russh::MethodSet::empty();
        let mut partial = false;
        for identity in identities {
            // `authenticate_*_with` is generic over a `Signer` whose signing
            // future is RPITIT (`impl Future + Send`). Awaiting it directly inside
            // this boxed `Send` future trips a rustc higher-ranked-lifetime
            // limitation, so we box the call to erase the opaque type first.
            let auth: std::pin::Pin<
                Box<
                    dyn std::future::Future<
                            Output = Result<client::AuthResult, russh::AgentAuthError>,
                        > + Send,
                >,
            > = match identity {
                AgentIdentity::PublicKey { key, .. } => {
                    Box::pin(session.authenticate_publickey_with(
                        user.to_string(),
                        key,
                        rsa_hash,
                        &mut agent,
                    ))
                }
                // Offer a certificate as a certificate: servers that trust the
                // CA (TrustedUserCAKeys) usually do not list the bare key.
                AgentIdentity::Certificate { certificate, .. } => {
                    Box::pin(session.authenticate_certificate_with(
                        user.to_string(),
                        certificate,
                        rsa_hash,
                        &mut agent,
                    ))
                }
            };
            match auth.await {
                Ok(client::AuthResult::Success) => return Ok(client::AuthResult::Success),
                Ok(client::AuthResult::Failure {
                    remaining_methods,
                    partial_success,
                }) => {
                    remaining = remaining_methods;
                    partial |= partial_success;
                }
                Err(error) => {
                    return Err(AgentAuthError::Failed(format!(
                        "SSH agent signing failed: {error}"
                    )))
                }
            }
        }
        Ok(client::AuthResult::Failure {
            remaining_methods: remaining,
            partial_success: partial,
        })
    })
}

async fn run_keyboard_interactive(
    session: &mut client::Handle<known_hosts::ClientHandler>,
    result: Result<client::KeyboardInteractiveAuthResponse, russh::Error>,
    prompt_sink: &PromptSink,
    auth_response_rx: &mut mpsc::Receiver<String>,
) -> Result<client::AuthResult, ConnectError> {
    let mut response =
        result.map_err(|error| format!("Keyboard interactive init failed: {error}"))?;
    loop {
        match response {
            client::KeyboardInteractiveAuthResponse::Success => {
                return Ok(client::AuthResult::Success)
            }
            client::KeyboardInteractiveAuthResponse::Failure {
                remaining_methods,
                partial_success,
            } => {
                return Ok(client::AuthResult::Failure {
                    remaining_methods,
                    partial_success,
                })
            }
            client::KeyboardInteractiveAuthResponse::InfoRequest {
                name,
                instructions,
                prompts,
            } => {
                prompt_sink(KeyboardInteractivePromptPayload {
                    id: String::new(),
                    name,
                    instruction: instructions,
                    prompts: prompts
                        .iter()
                        .map(|prompt| SshMfaPrompt {
                            text: prompt.prompt.clone(),
                            echo: prompt.echo,
                        })
                        .collect(),
                });
                let mut answers = Vec::with_capacity(prompts.len());
                for _ in &prompts {
                    // The sender lives in the session record; it is gone once
                    // the tab closed or the session was restarted.
                    answers.push(
                        auth_response_rx.recv().await.ok_or_else(|| {
                            ConnectError::terminal("Failed to collect MFA response")
                        })?,
                    );
                }
                response = session
                    .authenticate_keyboard_interactive_respond(answers)
                    .await
                    .map_err(|error| format!("Failed auth step: {error}"))?;
            }
        }
    }
}

/// Re-issue `tcpip-forward` requests for every registered remote (`-R`) forward
/// on a freshly connected handle. Used after a reconnect so server-side
/// listeners are recreated. Returns a line per forward the server refused.
async fn reissue_remote_forwards(
    handle: SharedSshHandle,
    registry: forwarding::RemoteForwardRegistry,
) -> Vec<String> {
    let binds: Vec<(String, u32)> = match registry.lock() {
        Ok(map) => map
            .iter()
            .map(|(port, target)| (target.bind_address.clone(), *port))
            .collect(),
        Err(_) => return Vec::new(),
    };
    let mut failures = Vec::new();
    for (bind_address, bind_port) in binds {
        if let Err(error) = handle.tcpip_forward(bind_address.clone(), bind_port).await {
            failures.push(format!("{bind_address}:{bind_port}: {error}"));
        }
    }
    failures
}

/// Check whether a command exists on the remote host.
async fn run_remote_command_capture(
    handle: SharedSshHandle,
    command: String,
) -> Result<String, String> {
    let Ok(channel) = handle.channel_open_session().await else {
        return Err("Failed to open remote command channel".to_string());
    };

    channel
        .exec(true, command)
        .await
        .map_err(|error| format!("Remote command failed: {error}"))?;

    let mut output = String::new();
    let mut ch = channel;
    loop {
        match ch.wait().await {
            Some(ChannelMsg::Data { ref data })
            | Some(ChannelMsg::ExtendedData { ref data, .. }) => {
                output.push_str(&String::from_utf8_lossy(data));
            }
            Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) | None => break,
            _ => {}
        }
    }

    Ok(output)
}

async fn remote_command_exists(handle: SharedSshHandle, cmd: String) -> bool {
    let check_cmd = format!("command -v {} >/dev/null 2>&1 && echo __EXISTS__", cmd);
    match run_remote_command_capture(handle, check_cmd).await {
        Ok(output) => output.contains("__EXISTS__"),
        Err(_) => false,
    }
}

async fn list_detached_auraterm_sessions(
    handle: SharedSshHandle,
    reconnect_type: ReconnectType,
) -> Result<Vec<String>, String> {
    let output = match reconnect_type {
        ReconnectType::Manual => return Ok(vec![]),
        ReconnectType::Simple => return Ok(vec![]),
        ReconnectType::Tmux => run_remote_command_capture(
            handle.clone(),
            "tmux list-sessions -F '#{session_name} #{?session_attached,1,0}' 2>/dev/null || true"
                .to_string(),
        )
        .await?,
        ReconnectType::Screen => {
            run_remote_command_capture(handle, "screen -ls 2>/dev/null || true".to_string()).await?
        }
    };

    let mut sessions = match reconnect_type {
        ReconnectType::Manual => vec![],
        ReconnectType::Simple => vec![],
        ReconnectType::Tmux => output
            .lines()
            .filter_map(|line| {
                let mut parts = line.split_whitespace();
                let name = parts.next()?;
                let attached = parts.next()?;
                (attached == "0" && name.starts_with(AURATERM_RECONNECT_SESSION_PREFIX))
                    .then(|| name.to_string())
            })
            .collect::<Vec<_>>(),
        ReconnectType::Screen => output
            .lines()
            .filter(|line| line.contains("Detached"))
            .filter_map(|line| {
                let token = line.split_whitespace().next()?;
                let (_, name) = token.split_once('.')?;
                name.starts_with(AURATERM_RECONNECT_SESSION_PREFIX)
                    .then(|| name.to_string())
            })
            .collect::<Vec<_>>(),
    };

    sessions.sort();
    sessions.dedup();
    Ok(sessions)
}

async fn prompt_for_existing_reconnect_session(
    app: ServiceContext,
    state: SshState,
    id: String,
    reconnect_type: ReconnectType,
    sessions: Vec<String>,
) -> Result<Option<String>, String> {
    if sessions.is_empty() {
        return Ok(None);
    }

    let (tx, mut rx) = mpsc::channel::<Option<String>>(1);
    // `with_session_mut`, not upsert: a record closed meanwhile stays closed.
    if state
        .with_session_mut(&id, |s| s.reconnect_prompt_tx = Some(tx))
        .await
        .is_none()
    {
        return Ok(None);
    }

    let tool = match reconnect_type {
        ReconnectType::Manual => "manual",
        ReconnectType::Simple => "simple",
        ReconnectType::Tmux => "tmux",
        ReconnectType::Screen => "screen",
    };

    if app
        .emit(
            &crate::util::session_event("ssh-reconnect-session-prompt", &id),
            ReconnectSessionPromptPayload {
                id: id.clone(),
                tool: tool.to_string(),
                sessions,
            },
        )
        .is_err()
    {
        state
            .with_session_mut(&id, |s| s.reconnect_prompt_tx = None)
            .await;
        return Ok(None);
    }

    let response = tokio::time::timeout(tokio::time::Duration::from_secs(120), rx.recv())
        .await
        .ok()
        .flatten()
        .flatten();

    state
        .with_session_mut(&id, |s| s.reconnect_prompt_tx = None)
        .await;
    Ok(response)
}

/// Open a PTY channel and attach/create a screen or tmux session.
/// For Manual/Simple mode or when the multiplexer is unavailable, falls back to a plain shell.
/// Returns (channel, used_multiplexer: bool).
async fn open_pty_channel(
    handle: SharedSshHandle,
    session_name: String,
    cols: u32,
    rows: u32,
    reconnect_type: Option<ReconnectType>,
    agent_forwarding: bool,
) -> Result<(russh::Channel<client::Msg>, bool), String> {
    let channel = handle
        .channel_open_session()
        .await
        .map_err(|error| format!("Channel error: {error}"))?;

    channel
        .request_pty(false, "xterm-256color", cols, rows, 0, 0, &[])
        .await
        .map_err(|error| format!("PTY request failed: {error}"))?;

    if agent_forwarding {
        channel
            .agent_forward(false)
            .await
            .map_err(|error| format!("Agent forwarding request failed: {error}"))?;
    }

    if let Some(rt) = reconnect_type {
        match rt {
            // Manual/Simple modes skip the multiplexer and go straight to the shell.
            ReconnectType::Manual => {}
            ReconnectType::Simple => {}
            ReconnectType::Tmux | ReconnectType::Screen => {
                let tool_name = match rt {
                    ReconnectType::Tmux => "tmux",
                    ReconnectType::Screen => "screen",
                    ReconnectType::Manual => unreachable!(),
                    ReconnectType::Simple => unreachable!(),
                };
                let tool_available =
                    remote_command_exists(handle.clone(), tool_name.to_string()).await;

                if tool_available {
                    let attach_cmd = match rt {
                        ReconnectType::Tmux => build_tmux_attach_command(&session_name),
                        ReconnectType::Screen => build_screen_attach_command(&session_name),
                        ReconnectType::Manual => unreachable!(),
                        ReconnectType::Simple => unreachable!(),
                    };
                    channel
                        .exec(false, attach_cmd)
                        .await
                        .map_err(|error| format!("Failed to start {}: {error}", tool_name))?;
                    return Ok((channel, true));
                }
                // Tool not available — fall through to plain shell with a notice (written after returning).
            }
        }
    }

    // Plain shell fallback (Simple mode or multiplexer unavailable).
    channel
        .request_shell(true)
        .await
        .map_err(|error| format!("Shell request failed: {error}"))?;
    Ok((channel, false))
}

#[allow(clippy::too_many_arguments)]
pub async fn start_ssh_pty(
    app: ServiceContext,
    state: State<'_, SshState>,
    zmodem: State<'_, crate::zmodem::ZmodemState>,
    id: String,
    host: String,
    port: u16,
    user: String,
    password: Option<String>,
    private_key: Option<String>,
    passphrase: Option<String>,
    auth_type: Option<String>,
    agent_forwarding: Option<bool>,
    jump_hosts: Option<Vec<JumpHostConfig>>,
    auto_login_rules: Option<Vec<AutoLoginRule>>,
    post_connect_commands: Option<Vec<String>>,
    cols: u32,
    rows: u32,
    auto_reconnect: Option<bool>,
    reconnect_type: Option<ReconnectType>,
) -> Result<(), String> {
    crate::debug_log!("Starting SSH connection to {}@{}:{}", user, host, port);

    // Stop any previous session for this id. Its remote (`-R`) forwards stay
    // registered in the tunnel manager across a manual reconnect, so keep
    // their targets: the new connection re-requests them from the server and
    // routes the forwarded channels with them.
    let carried_remote_forwards = stop_and_cleanup_ssh_session(state.inner(), &id).await;
    zmodem.reset_session(&id);

    let rt = reconnect_type.unwrap_or_else(|| {
        if auto_reconnect.unwrap_or(false) {
            ReconnectType::Simple
        } else {
            ReconnectType::Manual
        }
    });
    let use_reconnect = !matches!(rt, ReconnectType::Manual);

    // This call's ownership token; closing the tab or starting the id again
    // cancels it. In reconnect modes it also stops the reconnect loop.
    let owner = Arc::new(ReconnectCancellation::default());

    // Always create a fresh auth-response channel registered under this id.
    let (auth_response_tx, auth_response_rx) = mpsc::channel::<String>(4);
    {
        let owner = owner.clone();
        state
            .upsert_session(&id, |s| {
                s.auth_tx = Some(auth_response_tx);
                s.owner = Some(owner);
                s.remote_forwards = carried_remote_forwards;
            })
            .await;
    }

    if use_reconnect {
        // Store reconnect configuration + cancellation notifier in a single
        // write-lock acquisition.
        let cancel_notify = owner.clone();
        let cancel_notify_clone = cancel_notify.clone();
        state
            .upsert_session(&id, |s| {
                s.reconnect_config = Some(ReconnectConfig {
                    host: host.clone(),
                    port,
                    user: user.clone(),
                    password: password.clone(),
                    private_key: private_key.clone(),
                    passphrase: passphrase.clone(),
                    auth_type: auth_type.clone(),
                    agent_forwarding: agent_forwarding.unwrap_or(false),
                    jump_hosts: jump_hosts.clone().unwrap_or_default(),
                    auto_login_rules: auto_login_rules.clone().unwrap_or_default(),
                    post_connect_commands: post_connect_commands.clone().unwrap_or_default(),
                    reconnect_type: rt,
                    session_name: auraterm_reconnect_session_name(&id),
                    checked_existing_sessions: false,
                    cols,
                    rows,
                    last_error: None,
                });
                s.reconnect_flag = Some(cancel_notify_clone);
            })
            .await;

        let state_clone = state.inner().clone();
        let zmodem_clone = zmodem.inner().clone();
        let app_clone = app.clone();
        let id_clone = id.clone();

        drop(auth_response_rx); // will be recreated fresh each reconnect attempt
        tokio::spawn(async move {
            run_reconnect_loop(
                app_clone,
                state_clone,
                zmodem_clone,
                id_clone,
                cancel_notify,
            )
            .await;
        });

        Ok(())
    } else {
        // Single-shot connection (no reconnect).
        // For Manual/Simple mode, no multiplexer is needed even in single-shot mode.
        let mux_type = match rt {
            ReconnectType::Manual => None,
            ReconnectType::Simple => None,
            other => Some(other),
        };
        let result = do_single_ssh_connect(
            app.clone(),
            state.inner().clone(),
            zmodem.inner().clone(),
            id.clone(),
            host.clone(),
            port,
            user.clone(),
            password.clone(),
            private_key.clone(),
            passphrase.clone(),
            auth_type.clone(),
            agent_forwarding.unwrap_or(false),
            jump_hosts.unwrap_or_default(),
            auto_login_rules.unwrap_or_default(),
            post_connect_commands.unwrap_or_default(),
            cols,
            rows,
            mux_type,
            None,
            false,
            auth_response_rx,
            owner.clone(),
        )
        .await;

        match result {
            Ok(_) => Ok(()),
            Err(err) => {
                cleanup_ssh_session(state.inner(), &id, &owner).await;
                Err(err.message)
            }
        }
    }
}

/// The reconnect loop: keeps trying to connect every 5 seconds until cancelled.
async fn run_reconnect_loop(
    app: ServiceContext,
    state: SshState,
    zmodem: crate::zmodem::ZmodemState,
    id: String,
    cancel_notify: Arc<ReconnectCancellation>,
) {
    let mut first_attempt = true;

    loop {
        // Check for cancellation before each attempt.
        if cancel_notify.is_cancelled() {
            break;
        }

        if !first_attempt {
            // Get the last error if available
            let last_error = state
                .with_owned_session(&id, &cancel_notify, |s| {
                    s.reconnect_config
                        .as_mut()
                        .and_then(|c| c.last_error.take())
                })
                .await
                .flatten();

            let notice = if let Some(err) = last_error {
                format!("\r\n\x1b[31m[Disconnected: {err}]\x1b[0m\r\n\x1b[33m[Reconnecting in 5 s...]\x1b[0m\r\n")
            } else {
                "\r\n\x1b[33m[Disconnected; reconnecting in 5 s...]\x1b[0m\r\n".to_string()
            };

            // Emit a notice to the terminal.
            let _ = app.emit(
                &crate::util::session_event("pty-output", &id),
                TerminalDataPayload {
                    id: id.clone(),
                    data: notice,
                },
            );

            // Wait 5 seconds, but abort early if cancelled.
            tokio::select! {
                _ = tokio::time::sleep(tokio::time::Duration::from_secs(5)) => {}
                _ = cancel_notify.cancelled() => { break; }
            }

            if cancel_notify.is_cancelled() {
                break;
            }
        }
        first_attempt = false;

        // Retrieve the latest reconnect config (cols/rows may have been updated by resize).
        let cfg = match state.reconnect_config(&id).await {
            Some(c) => c,
            None => break,
        };

        // Ensure a fresh auth-response channel is available. Never in a
        // record that now belongs to a restarted session with the same id.
        let (auth_tx, rx) = mpsc::channel::<String>(4);
        if state
            .with_owned_session(&id, &cancel_notify, |s| s.auth_tx = Some(auth_tx))
            .await
            .is_none()
        {
            break;
        }

        // For Manual/Simple mode, pass None as reconnect_type so no multiplexer is used.
        let mux_type = match cfg.reconnect_type {
            ReconnectType::Manual => None,
            ReconnectType::Simple => None,
            other => Some(other),
        };
        let result = do_single_ssh_connect(
            app.clone(),
            state.clone(),
            zmodem.clone(),
            id.clone(),
            cfg.host.clone(),
            cfg.port,
            cfg.user.clone(),
            cfg.password.clone(),
            cfg.private_key.clone(),
            cfg.passphrase.clone(),
            cfg.auth_type.clone(),
            cfg.agent_forwarding,
            cfg.jump_hosts.clone(),
            cfg.auto_login_rules.clone(),
            cfg.post_connect_commands.clone(),
            cfg.cols,
            cfg.rows,
            mux_type,
            Some(cfg.session_name.clone()),
            !cfg.checked_existing_sessions,
            rx,
            cancel_notify.clone(),
        )
        .await;

        match result {
            Ok(connected) => {
                // Connection is running; wait until it drops (the IO loop
                // clears its own handle from the record) or we're cancelled.
                // Compare by pointer: after a restart of this id the record
                // holds the new session's handle, which is not ours to wait on.
                loop {
                    tokio::select! {
                        _ = tokio::time::sleep(tokio::time::Duration::from_millis(500)) => {
                            let ours = state
                                .handle(&id)
                                .await
                                .is_some_and(|current| Arc::ptr_eq(&current, &connected));
                            if !ours { break; }
                        }
                        _ = cancel_notify.cancelled() => { return; }
                    }
                }
            }
            Err(err) => {
                crate::debug_log!(
                    "[ssh-debug] {} do_single_ssh_connect returned Err: {}",
                    id,
                    err
                );
                cleanup_ssh_runtime_state(&state, &id, &cancel_notify).await;

                // Errors such as rejected credentials, an undecodable key, a
                // missing agent or a refused host key are not recoverable by
                // retrying with the same settings. Stop the reconnect loop and
                // let the frontend show the password-retry overlay via pty-exit.
                if !err.retryable {
                    if cleanup_ssh_session(&state, &id, &cancel_notify).await {
                        let _ = app.emit(
                            &crate::util::session_event("pty-exit", &id),
                            PtyExitPayload {
                                id: id.clone(),
                                message: err.message,
                            },
                        );
                    }
                    return;
                }

                let _ = app.emit(
                    &crate::util::session_event("pty-output", &id),
                    TerminalDataPayload {
                        id: id.clone(),
                        data: format!("\r\n\x1b[31m[Reconnect failed: {}]\x1b[0m\r\n", err),
                    },
                );
            }
        }
    }

    // Loop exited — do final cleanup, and report the exit, but only for our
    // own record: a closed tab needs neither, and a restarted one must not be
    // told its new session ended.
    if cleanup_ssh_session(&state, &id, &cancel_notify).await {
        let _ = app.emit(
            &crate::util::session_event("pty-exit", &id),
            PtyExitPayload {
                id: id.clone(),
                message: "SSH session ended".to_string(),
            },
        );
    }
}

/// Detect authentication-related error messages so the reconnect loop can
/// bail out instead of retrying with invalid credentials forever.
fn is_auth_error(err: &str) -> bool {
    let lower = err.to_lowercase();
    lower.contains("authentication failed")
        || lower.contains("auth failed")
        || lower.contains("incorrect password")
        || lower.contains("permission denied")
        || lower.contains("password authentication failed")
        || lower.contains("private key authentication failed")
}

/// Connect once to SSH, open a PTY, and spawn the IO loop.
/// Returns Ok(auth_response_rx) on success (ownership moved into caller for reuse),
/// or Err on failure.
#[allow(clippy::too_many_arguments)]
fn do_single_ssh_connect(
    app: ServiceContext,
    state: SshState,
    zmodem: crate::zmodem::ZmodemState,
    id: String,
    host: String,
    port: u16,
    user: String,
    password: Option<String>,
    private_key: Option<String>,
    passphrase: Option<String>,
    auth_type: Option<String>,
    agent_forwarding: bool,
    jump_hosts: Vec<JumpHostConfig>,
    auto_login_rules: Vec<AutoLoginRule>,
    post_connect_commands: Vec<String>,
    cols: u32,
    rows: u32,
    reconnect_type: Option<ReconnectType>,
    reconnect_session_name: Option<String>,
    should_prompt_existing_sessions: bool,
    mut auth_response_rx: mpsc::Receiver<String>,
    owner: Arc<ReconnectCancellation>,
) -> std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<SharedSshHandle, ConnectError>> + Send + 'static>,
> {
    Box::pin(async move {
        let addr = format!("{host}:{port}");
        crate::debug_log!("Connecting to {}...", addr);

        // Everything up to the PTY request only talks to the server (and maybe the
        // user, for MFA or a session pick), so a close simply abandons it: the
        // dropped handles end the connection.
        let prepared = async {
            // Per-session remote-forward registry, reused across reconnects. Empty on a
            // fresh connect; populated once the user starts a remote (`-R`) tunnel.
            let remote_forwards = state.clone().existing_remote_forwards(id.clone()).await;
            let session_handle = authenticate_ssh(
                host.clone(),
                port,
                user.clone(),
                password.clone(),
                private_key.clone(),
                passphrase.clone(),
                auth_type.clone(),
                agent_forwarding,
                jump_hosts.clone(),
                app.clone(),
                id.clone(),
                &mut auth_response_rx,
                remote_forwards.clone(),
            )
            .await?;
            crate::debug_log!("[ssh-debug] {} authenticated; opening PTY channel", id);

            // Re-establish any remote (`-R`) forwards that survived a reconnect. The
            // server-side listener is lost when the transport drops, so re-issue the
            // `tcpip-forward` request for each registered bind port (no-op on a fresh
            // connect where the registry is empty).
            for failure in
                reissue_remote_forwards(session_handle.clone(), remote_forwards.clone()).await
            {
                let _ = app.emit(
            &crate::util::session_event("pty-output", &id),
            TerminalDataPayload {
                id: id.clone(),
                data: format!("\r\n\x1b[33m[Remote forward {failure} could not be restored]\x1b[0m\r\n"),
            },
        );
            }

            crate::debug_log!("Requesting PTY and shell...");
            let mut selected_session_name =
                reconnect_session_name.unwrap_or_else(|| auraterm_reconnect_session_name(&id));

            if let Some(rt) = reconnect_type {
                let tool_name = match rt {
                    ReconnectType::Manual => "",
                    ReconnectType::Simple => "",
                    ReconnectType::Tmux => "tmux",
                    ReconnectType::Screen => "screen",
                };

                if should_prompt_existing_sessions {
                    if remote_command_exists(session_handle.clone(), tool_name.to_string()).await {
                        let sessions =
                            list_detached_auraterm_sessions(session_handle.clone(), rt).await?;
                        if let Some(existing_session) = prompt_for_existing_reconnect_session(
                            app.clone(),
                            state.clone(),
                            id.clone(),
                            rt,
                            sessions,
                        )
                        .await?
                        {
                            selected_session_name = existing_session;
                        }
                    }

                    set_reconnect_session_metadata(
                        state.clone(),
                        id.clone(),
                        Some(selected_session_name.clone()),
                        Some(true),
                    )
                    .await;
                }
            }
            Ok::<_, ConnectError>((session_handle, selected_session_name))
        };
        let (session_handle, selected_session_name) = tokio::select! {
            biased;
            _ = owner.cancelled() => return Err(ConnectError::terminal(CLOSED_WHILE_CONNECTING)),
            prepared = prepared => prepared?,
        };
        if owner.is_cancelled() {
            let _ = session_handle
                .disconnect(russh::Disconnect::ByApplication, "Session closed", "en")
                .await;
            return Err(ConnectError::terminal(CLOSED_WHILE_CONNECTING));
        }

        let (channel, used_multiplexer) = open_pty_channel(
            session_handle.clone(),
            selected_session_name.clone(),
            cols,
            rows,
            reconnect_type,
            agent_forwarding,
        )
        .await?;

        if reconnect_type.is_some() {
            set_reconnect_session_metadata(
                state.clone(),
                id.clone(),
                Some(selected_session_name.clone()),
                None,
            )
            .await;
        }

        let (input_tx, input_rx) = mpsc::channel::<Vec<u8>>(512);
        let (resize_tx, resize_rx) = mpsc::channel::<(u32, u32)>(32);

        // Register all runtime channels/handles for this session in a single
        // write-lock acquisition — unless the tab was closed (or the id started
        // again) while this attempt was connecting.
        let claimed = state
            .clone()
            .claim_session(
                id.clone(),
                owner.clone(),
                session_handle.clone(),
                input_tx,
                resize_tx,
                (cols, rows),
            )
            .await;
        if !claimed {
            crate::debug_log!(
                "[ssh-debug] {} closed while connecting; abandoning the new shell",
                id
            );
            let multiplexer = match (used_multiplexer, reconnect_type) {
                (true, Some(kind)) => Some((kind, selected_session_name.clone())),
                _ => None,
            };
            abandon_unclaimed_connection(session_handle, channel, multiplexer).await;
            return Err(ConnectError::terminal(CLOSED_WHILE_CONNECTING));
        }

        let _ = app.emit(
            &crate::util::session_event("ssh-connected", &id),
            TerminalDataPayload {
                id: id.clone(),
                data: String::new(),
            },
        );

        if !used_multiplexer {
            if let Some(rt) = reconnect_type {
                let tool = match rt {
                    ReconnectType::Tmux => Some("tmux"),
                    ReconnectType::Screen => Some("screen"),
                    ReconnectType::Manual => None,
                    ReconnectType::Simple => None,
                };
                if let Some(tool_name) = tool {
                    let _ = app.emit(
                    &crate::util::session_event("pty-output", &id),
                    TerminalDataPayload {
                        id: id.clone(),
                        data: format!(
                            "\r\n\x1b[33m[Reconnect mode: {} not found on remote host, using plain shell]\x1b[0m\r\n",
                            tool_name
                        ),
                    },
                );
                }
            }
        }

        let connection_id = id;
        let app_handle = app;
        let state_clone = state;
        let session_handle_for_io = session_handle.clone();
        let automation_rules = auto_login_rules;
        let automation_commands = post_connect_commands;

        crate::debug_log!(
            "[ssh-debug] {} PTY channel established (used_multiplexer={}); entering IO loop",
            connection_id,
            used_multiplexer
        );

        tokio::spawn(async move {
            run_channel_io_loop(
                app_handle,
                state_clone,
                zmodem,
                connection_id,
                session_handle_for_io,
                channel,
                input_rx,
                resize_rx,
                automation_rules,
                automation_commands,
            )
            .await;
        });

        Ok(session_handle)
    })
}

struct LoginAutomation {
    rules: Vec<AutoLoginRule>,
    next_rule: usize,
    buffer: String,
    post_connect_commands: Vec<String>,
    post_commands_sent: bool,
    deadline: tokio::time::Instant,
    cancelled: bool,
}

impl LoginAutomation {
    fn new(rules: Vec<AutoLoginRule>, post_connect_commands: Vec<String>) -> Self {
        let timeout = rules
            .first()
            .map(|rule| rule.timeout_secs)
            .unwrap_or(30)
            .max(1);
        Self {
            rules,
            next_rule: 0,
            buffer: String::new(),
            post_connect_commands,
            post_commands_sent: false,
            deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(timeout),
            cancelled: false,
        }
    }

    fn initial_inputs(&mut self) -> Vec<String> {
        if self.rules.is_empty() {
            return self.take_post_commands();
        }
        Vec::new()
    }

    fn on_output(&mut self, output: &str) -> Vec<String> {
        if !self.is_waiting() {
            return Vec::new();
        }
        self.buffer.push_str(output);
        if self.buffer.len() > 16 * 1024 {
            let mut keep_from = self.buffer.len() - 16 * 1024;
            while keep_from < self.buffer.len() && !self.buffer.is_char_boundary(keep_from) {
                keep_from += 1;
            }
            self.buffer.drain(..keep_from);
        }

        let rule = &self.rules[self.next_rule];
        let matched = if rule.case_sensitive {
            self.buffer.contains(&rule.expect)
        } else {
            self.buffer
                .to_lowercase()
                .contains(&rule.expect.to_lowercase())
        };
        if !matched {
            return Vec::new();
        }

        let mut inputs = vec![line_input(rule.response.as_deref().unwrap_or_default())];
        self.next_rule += 1;
        self.buffer.clear();
        if self.next_rule < self.rules.len() {
            let timeout = self.rules[self.next_rule].timeout_secs.max(1);
            self.deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(timeout);
        } else {
            inputs.extend(self.take_post_commands());
        }
        inputs
    }

    fn take_post_commands(&mut self) -> Vec<String> {
        if self.post_commands_sent {
            return Vec::new();
        }
        self.post_commands_sent = true;
        self.post_connect_commands
            .iter()
            .filter(|command| !command.trim().is_empty())
            .map(|command| line_input(command))
            .collect()
    }

    fn is_waiting(&self) -> bool {
        !self.cancelled && self.next_rule < self.rules.len()
    }

    fn deadline(&self) -> tokio::time::Instant {
        self.deadline
    }

    fn cancel(&mut self) {
        self.cancelled = true;
        self.buffer.clear();
    }
}

fn line_input(value: &str) -> String {
    if value.ends_with('\n') || value.ends_with('\r') {
        value.to_string()
    } else {
        format!("{value}\r")
    }
}

/// Drive the SSH channel: forward data to the frontend, forward input/resize to the channel.
#[allow(clippy::too_many_arguments)]
async fn run_channel_io_loop(
    app: ServiceContext,
    state: SshState,
    zmodem: crate::zmodem::ZmodemState,
    id: String,
    handle: SharedSshHandle,
    mut channel: russh::Channel<client::Msg>,
    mut input_rx: mpsc::Receiver<Vec<u8>>,
    mut resize_rx: mpsc::Receiver<(u32, u32)>,
    auto_login_rules: Vec<AutoLoginRule>,
    post_connect_commands: Vec<String>,
) {
    state
        .hub
        .publish(&id, &crate::terminal_event_hub::TerminalEvent::Reconnected);
    let mut last_write_error_notice_at: Option<std::time::Instant> = None;
    let final_exit_message;
    let loop_started_at = std::time::Instant::now();
    let mut data_bytes_total: u64 = 0;
    let mut data_msg_count: u64 = 0;
    // Separate decoders for stdout (Data) and stderr (ExtendedData) so an
    // incomplete multi-byte sequence on one stream is never spliced onto the
    // other. Each buffers trailing bytes of a UTF-8 char split across packets.
    let mut stdout_decoder = crate::util::Utf8StreamDecoder::new();
    let mut stderr_decoder = crate::util::Utf8StreamDecoder::new();
    let mut automation = LoginAutomation::new(auto_login_rules, post_connect_commands);

    for input in automation.initial_inputs() {
        let _ = write_interactive_input(&mut channel, &handle, input.as_bytes()).await;
    }

    crate::debug_log!("[ssh-debug] {} run_channel_io_loop started", id);

    loop {
        tokio::select! {
            msg = channel.wait() => {
                match msg {
                    Some(ChannelMsg::Data { ref data }) => {
                        state.hub.publish(&id, &crate::terminal_event_hub::TerminalEvent::Output(data.to_vec().into()));
                        data_msg_count += 1;
                        data_bytes_total += data.len() as u64;
                        let (output, response) = crate::util::pump_stream_chunk(
                            &app,
                            &id,
                            &mut stdout_decoder,
                            data,
                            &zmodem,
                        );
                        if !response.is_empty() {
                            let _ = write_interactive_input(&mut channel, &handle, &response).await;
                        }
                        if !output.is_empty() {
                            for input in automation.on_output(&output) {
                                let _ = write_interactive_input(&mut channel, &handle, input.as_bytes()).await;
                            }
                        }
                    }
                    Some(ChannelMsg::ExtendedData { ref data, ext }) => {
                        state.hub.publish(&id, &crate::terminal_event_hub::TerminalEvent::Output(data.to_vec().into()));
                        data_msg_count += 1;
                        data_bytes_total += data.len() as u64;
                        crate::debug_log!(
                            "[ssh-debug] {} ExtendedData ext={} ({} bytes)",
                            id, ext, data.len()
                        );
                        let output = stderr_decoder.push(data);
                        if !output.is_empty() {
                            let _ = app.emit(
                                &crate::util::session_event("pty-output", &id),
                                TerminalDataPayload {
                                    id: id.clone(),
                                    data: output.clone(),
                                },
                            );
                            for input in automation.on_output(&output) {
                                let _ = write_interactive_input(&mut channel, &handle, input.as_bytes()).await;
                            }
                        }
                    }
                    Some(ChannelMsg::Eof) => {
                        crate::debug_log!(
                            "[ssh-debug] {} received ChannelMsg::Eof after {:?} (msgs={}, bytes={})",
                            id, loop_started_at.elapsed(), data_msg_count, data_bytes_total
                        );
                        final_exit_message = Some("SSH connection closed by remote (EOF)".to_string());
                        break;
                    }
                    Some(ChannelMsg::Close) => {
                        crate::debug_log!(
                            "[ssh-debug] {} received ChannelMsg::Close after {:?} (msgs={}, bytes={})",
                            id, loop_started_at.elapsed(), data_msg_count, data_bytes_total
                        );
                        final_exit_message = Some("SSH connection closed by remote (Close)".to_string());
                        break;
                    }
                    Some(ChannelMsg::ExitStatus { exit_status }) => {
                        crate::debug_log!(
                            "[ssh-debug] {} received ExitStatus={} after {:?}",
                            id, exit_status, loop_started_at.elapsed()
                        );
                    }
                    Some(ChannelMsg::ExitSignal { ref signal_name, core_dumped, ref error_message, ref lang_tag }) => {
                        crate::debug_log!(
                            "[ssh-debug] {} received ExitSignal signal={:?} core_dumped={} error={:?} lang={:?}",
                            id, signal_name, core_dumped, error_message, lang_tag
                        );
                        final_exit_message = Some(format!(
                            "SSH remote shell killed by signal {:?}: {}",
                            signal_name, error_message
                        ));
                        break;
                    }
                    Some(ChannelMsg::Success) => {
                        // Normal reply to a channel request (e.g. pty-req / shell). Ignore.
                    }
                    Some(ChannelMsg::Failure) => {
                        crate::debug_log!("[ssh-debug] {} received ChannelMsg::Failure (server rejected a channel request)", id);
                    }
                    Some(ChannelMsg::OpenFailure(reason)) => {
                        crate::debug_log!("[ssh-debug] {} received ChannelMsg::OpenFailure: {:?}", id, reason);
                        final_exit_message = Some(format!("SSH channel open failure: {:?}", reason));
                        break;
                    }
                    Some(other) => {
                        // Log unknown / unhandled ChannelMsg variants to diagnose unexpected disconnects.
                        crate::debug_log!(
                            "[ssh-debug] {} unhandled ChannelMsg variant: {:?}",
                            id, std::mem::discriminant(&other)
                        );
                    }
                    None => {
                        crate::debug_log!(
                            "[ssh-debug] {} channel.wait() returned None after {:?} (msgs={}, bytes={}); likely transport closed (keepalive timeout or TCP reset)",
                            id, loop_started_at.elapsed(), data_msg_count, data_bytes_total
                        );
                        final_exit_message = Some("SSH channel closed (transport ended)".to_string());
                        break;
                    }
                }
            }
            Some(input) = input_rx.recv() => {
                match write_interactive_input(&mut channel, &handle, input.as_slice()).await {
                    InteractiveWriteOutcome::Sent => {}
                    InteractiveWriteOutcome::Dropped(message) => {
                        crate::debug_log!("[ssh-debug] {} write dropped: {}", id, message);
                        let should_emit = last_write_error_notice_at
                            .map(|t| t.elapsed() >= std::time::Duration::from_secs(2))
                            .unwrap_or(true);
                        if should_emit {
                            last_write_error_notice_at = Some(std::time::Instant::now());
                            let _ = app.emit(
                                &crate::util::session_event("pty-output", &id),
                                TerminalDataPayload {
                                    id: id.clone(),
                                    data: format!("\r\n\x1b[33m[{message}]\x1b[0m\r\n"),
                                },
                            );
                        }
                    }
                }
            }
            Some((c, r)) = resize_rx.recv() => {
                let _ = channel.window_change(c, r, 0, 0).await;
                // Keep cols/rows up-to-date for reconnect.
                state
                    .with_session_mut(&id, |s| {
                        if let Some(cfg) = s.reconnect_config.as_mut() {
                            cfg.cols = c;
                            cfg.rows = r;
                        }
                    })
                    .await;
            }
            _ = tokio::time::sleep_until(automation.deadline()), if automation.is_waiting() => {
                automation.cancel();
                let _ = app.emit(
                    &crate::util::session_event("pty-output", &id),
                    TerminalDataPayload {
                        id: id.clone(),
                        data: "\r\n\x1b[33m[Login automation timed out; continuing interactively]\x1b[0m\r\n".to_string(),
                    },
                );
            }
            else => {
                crate::debug_log!("[ssh-debug] {} select!/else branch hit — all sources closed", id);
                final_exit_message = Some("Interactive IO loop ended unexpectedly".to_string());
                break;
            }
        }
    }

    crate::debug_log!(
        "[ssh-debug] {} IO loop exit after {:?}; final_message={:?}; msgs={}, bytes={}",
        id,
        loop_started_at.elapsed(),
        final_exit_message,
        data_msg_count,
        data_bytes_total
    );

    if let Err(error) = channel.close().await {
        crate::warn_log!("[ssh] {} channel close failed: {}", id, error);
    }
    if let Err(error) = handle
        .disconnect(russh::Disconnect::ByApplication, "PTY closed", "en")
        .await
    {
        crate::warn_log!("[ssh] {} transport close failed: {}", id, error);
    }

    // Connection dropped — drop transient handles so the reconnect loop detects it,
    // and update the last-error in a single write-lock acquisition.
    let has_reconnect = {
        let mut guard = state.sessions.write().await;
        match guard.get_mut(&id) {
            Some(s)
                if s.handle
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(current, &handle)) =>
            {
                s.input_tx = None;
                s.resize_tx = None;
                s.handle = None;
                if let Some(ref msg) = final_exit_message {
                    if let Some(cfg) = s.reconnect_config.as_mut() {
                        cfg.last_error = Some(msg.clone());
                    }
                }
                s.reconnect_flag.is_some()
            }
            // This IO task must not tear down or emit exit for a replacement.
            _ => return,
        }
    };
    if !has_reconnect {
        let message = final_exit_message
            .clone()
            .unwrap_or_else(|| "SSH connection closed".to_string());
        state.hub.publish(
            &id,
            &crate::terminal_event_hub::TerminalEvent::Exit(message),
        );
        let _ = app.emit(
            &crate::util::session_event("pty-exit", &id),
            PtyExitPayload {
                id: id.clone(),
                message: final_exit_message.unwrap_or_else(|| "SSH connection closed".to_string()),
            },
        );
    } else {
        state.hub.publish(
            &id,
            &crate::terminal_event_hub::TerminalEvent::Disconnected(
                final_exit_message.unwrap_or_else(|| "SSH connection interrupted".to_string()),
            ),
        );
    }
}

/// Try to write interactive input to the SSH channel.
///
/// **Important**: We intentionally do NOT cancel / abort `channel.data()` via a
/// short timeout.  In russh the channel internally manages an SSH window; when
/// the window is full (fast typing / slow consumer) the write future blocks
/// until the server sends a window-adjust.  Cancelling the future mid-flight
/// corrupts the channel and produces "channel closed" errors on subsequent
/// writes — which is exactly the bug the user reported.
///
/// Any write error here is treated as non-fatal for session lifetime.
/// We keep the read loop alive and wait for explicit `Eof`/`Close` from the
/// remote side before exiting, which avoids false session exits.
async fn write_interactive_input(
    channel: &mut russh::Channel<client::Msg>,
    _handle: &SharedSshHandle,
    input_bytes: &[u8],
) -> InteractiveWriteOutcome {
    match channel.data(input_bytes).await {
        // Write succeeded — everything is fine.
        Ok(()) => InteractiveWriteOutcome::Sent,

        // Do not terminate the whole session on a single write failure.
        // If the session is really gone, channel.wait() will soon emit Close/Eof.
        Err(error) => {
            InteractiveWriteOutcome::Dropped(format!("SSH write failed: {error}; input dropped"))
        }
    }
}

/// Export the trusted SSH host-key fingerprints (`"host:port" -> "SHA256:..."`)
/// as a flat map, for inclusion in an encrypted cloud-sync bundle.
pub async fn export_known_hosts(app: &ServiceContext) -> Result<HashMap<String, String>, String> {
    Ok(known_hosts::load_known_hosts(app).await?.hosts)
}

/// Merge synced host-key fingerprints into the local trust store. Local entries
/// always win on conflict — sync must never silently override a fingerprint that
/// was trusted on this device. Returns the number of newly added entries.
pub async fn import_known_hosts(
    app: &ServiceContext,
    incoming: HashMap<String, String>,
) -> Result<usize, String> {
    known_hosts::update_known_hosts(app, |store| {
        let mut added = 0usize;
        for (scope, fingerprint) in incoming {
            if let std::collections::hash_map::Entry::Vacant(e) = store.hosts.entry(scope) {
                e.insert(fingerprint);
                added += 1;
            }
        }
        Ok(added)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::known_hosts::{known_host_scope, parse_known_host_scope, summarize_fingerprint};
    use super::{
        auraterm_reconnect_session_name, build_screen_attach_command, build_tmux_attach_command,
        is_auth_error, shell_escape, ssh_generate_key_pair, AutoLoginRule, LoginAutomation,
        ReconnectType, AURATERM_RECONNECT_SESSION_PREFIX,
    };

    #[tokio::test]
    async fn stopping_manual_session_disconnects_idle_transport() {
        use super::*;
        use russh::{server, Channel, ChannelId};
        use std::time::Duration;

        struct Server;
        impl server::Handler for Server {
            type Error = russh::Error;

            async fn auth_none(&mut self, _: &str) -> Result<server::Auth, Self::Error> {
                Ok(server::Auth::Accept)
            }

            async fn channel_open_session(
                &mut self,
                _: Channel<server::Msg>,
                reply: server::ChannelOpenHandle,
                _: &mut server::Session,
            ) -> Result<(), Self::Error> {
                reply.accept().await;
                Ok(())
            }

            async fn shell_request(
                &mut self,
                channel: ChannelId,
                session: &mut server::Session,
            ) -> Result<(), Self::Error> {
                session.channel_success(channel)?;
                Ok(())
            }
        }

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let key = russh::keys::PrivateKey::random(
            &mut russh::keys::key::safe_rng(),
            russh::keys::Algorithm::Ed25519,
        )
        .unwrap();
        let mut config = server::Config::default();
        config.keys = vec![key];
        let config = Arc::new(config);
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            server::run_stream(config, stream, Server)
                .await
                .unwrap()
                .await
                .unwrap();
        });
        let handler = known_hosts::ClientHandler::new(
            None,
            Arc::new(std::sync::Mutex::new(None)),
            forwarding::new_remote_forward_registry(),
            false,
        );
        let mut client = client::connect(Arc::new(client::Config::default()), address, handler)
            .await
            .unwrap();
        assert!(client.authenticate_none("test").await.unwrap().success());
        let channel = client.channel_open_session().await.unwrap();
        channel.request_shell(true).await.unwrap();
        let handle = Arc::new(client);
        let state = SshState::new(Arc::new(
            crate::terminal_event_hub::TerminalEventHub::default(),
        ));
        let (input_tx, _input_rx) = mpsc::channel(1);
        state
            .upsert_session("manual", |s| {
                s.handle = Some(handle.clone());
                s.input_tx = Some(input_tx);
            })
            .await;

        stop_and_cleanup_ssh_session(&state, "manual").await;
        let mut server = server;
        let ended = tokio::time::timeout(Duration::from_secs(1), &mut server).await;
        if ended.is_err() {
            server.abort();
        }
        assert!(
            ended.is_ok(),
            "closing a Manual tab must end the remote SSH connection"
        );
        assert!(!state.contains("manual").await);
        drop(channel);
    }

    #[tokio::test]
    async fn a_stalled_channel_open_does_not_block_other_channels() {
        use super::*;
        use russh::{server, Channel};
        use std::time::Duration;

        /// Accepts session channels at once but never answers a direct-tcpip
        /// open, like a server whose SOCKS target silently drops SYNs.
        struct Server {
            parked: Vec<server::ChannelOpenHandle>,
        }
        impl server::Handler for Server {
            type Error = russh::Error;

            async fn auth_none(&mut self, _: &str) -> Result<server::Auth, Self::Error> {
                Ok(server::Auth::Accept)
            }

            async fn channel_open_session(
                &mut self,
                _: Channel<server::Msg>,
                reply: server::ChannelOpenHandle,
                _: &mut server::Session,
            ) -> Result<(), Self::Error> {
                reply.accept().await;
                Ok(())
            }

            async fn channel_open_direct_tcpip(
                &mut self,
                _: Channel<server::Msg>,
                _: &str,
                _: u32,
                _: &str,
                _: u32,
                reply: server::ChannelOpenHandle,
                _: &mut server::Session,
            ) -> Result<(), Self::Error> {
                self.parked.push(reply);
                Ok(())
            }
        }

        let (address, server) = test_support::spawn_server(Server { parked: Vec::new() }).await;
        let mut client = test_support::connect(address).await;
        assert!(client.authenticate_none("test").await.unwrap().success());
        let handle: SharedSshHandle = Arc::new(client);
        let state = SshState::default();
        state
            .upsert_session("tab", |s| s.handle = Some(handle.clone()))
            .await;

        let stalled = tokio::spawn(open_proxy_channel(
            handle.clone(),
            "10.255.255.1".to_string(),
            9,
        ));
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            !stalled.is_finished(),
            "the test server must keep the open pending"
        );

        let session =
            tokio::time::timeout(Duration::from_secs(2), open_ssh_channel(&state, "tab")).await;
        assert!(
            matches!(session, Ok(Ok(_))),
            "a pending direct-tcpip open must not hold up an SFTP/session channel"
        );

        stalled.abort();
        server.abort();
    }

    #[tokio::test]
    async fn credential_errors_stop_the_reconnect_loop() {
        use super::*;
        use russh::server;

        struct Server;
        impl server::Handler for Server {
            type Error = russh::Error;
        }

        let locked = ssh_generate_key_pair(Some("right".to_string()), None).unwrap();
        // (auth type, password, private key, passphrase)
        type Case<'a> = (&'a str, Option<&'a str>, Option<&'a str>, Option<&'a str>);
        let cases: [Case; 3] = [
            (
                "key",
                None,
                Some(locked.private_key.as_str()),
                Some("wrong"),
            ),
            ("key", None, Some(locked.private_key.as_str()), None),
            ("password", None, None, None),
        ];
        for (auth_type, password, key, passphrase) in cases {
            let (address, server) = test_support::spawn_server(Server).await;
            let session = test_support::connect(address).await;
            let prompts: PromptSink = Arc::new(|_| panic!("no prompt expected"));
            let (_tx, mut rx) = mpsc::channel(1);
            let error = authenticate_connected_session(
                session,
                "user".to_string(),
                Some(auth_type.to_string()),
                password.map(str::to_string),
                key.map(str::to_string),
                passphrase.map(str::to_string),
                &prompts,
                &mut rx,
            )
            .await
            .err()
            .expect("authentication cannot succeed");
            assert!(
                !error.retryable,
                "{auth_type}/{passphrase:?}: {}",
                error.message
            );
            server.abort();
        }

        // Network trouble is still worth another attempt.
        assert!(ConnectError::from("Connection error: Connection refused".to_string()).retryable);
        assert!(!ConnectError::from("Permission denied (publickey)".to_string()).retryable);
    }

    #[tokio::test]
    async fn a_partially_accepted_factor_continues_to_the_next_one() {
        use super::*;
        use russh::server;
        use std::borrow::Cow;

        /// `AuthenticationMethods keyboard-interactive,password`: an OTP first,
        /// then the password. (russh's server clears `partial_success` on
        /// publickey replies, so publickey+OTP is covered by the factor-choice
        /// test below; the client path after a partial success is the same.)
        #[derive(Default)]
        struct Server {
            otp_accepted: bool,
        }
        impl server::Handler for Server {
            type Error = russh::Error;

            async fn auth_password(
                &mut self,
                _: &str,
                password: &str,
            ) -> Result<server::Auth, Self::Error> {
                if self.otp_accepted && password == "pw" {
                    return Ok(server::Auth::Accept);
                }
                Ok(server::Auth::Reject {
                    proceed_with_methods: Some(russh::MethodSet::from(
                        &[MethodKind::KeyboardInteractive][..],
                    )),
                    partial_success: false,
                })
            }

            async fn auth_keyboard_interactive<'a>(
                &'a mut self,
                _: &str,
                _: &str,
                response: Option<server::Response<'a>>,
            ) -> Result<server::Auth, Self::Error> {
                match response {
                    None => Ok(server::Auth::Partial {
                        name: Cow::Borrowed(""),
                        instructions: Cow::Borrowed(""),
                        prompts: Cow::Owned(vec![(Cow::Borrowed("Verification code: "), false)]),
                    }),
                    Some(mut answers) => match answers.next().as_deref() == Some(&b"123456"[..]) {
                        true => {
                            self.otp_accepted = true;
                            Ok(server::Auth::Reject {
                                proceed_with_methods: Some(russh::MethodSet::from(
                                    &[MethodKind::Password][..],
                                )),
                                partial_success: true,
                            })
                        }
                        false => Ok(server::Auth::reject()),
                    },
                }
            }
        }

        let (address, server) = test_support::spawn_server(Server::default()).await;
        let session = test_support::connect(address).await;

        let prompted = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (tx, mut rx) = mpsc::channel(4);
        let prompts: PromptSink = {
            let prompted = prompted.clone();
            Arc::new(move |payload: KeyboardInteractivePromptPayload| {
                prompted
                    .lock()
                    .unwrap()
                    .extend(payload.prompts.into_iter().map(|prompt| prompt.text));
                let _ = tx.try_send("123456".to_string());
            })
        };

        let session = authenticate_connected_session(
            session,
            "user".to_string(),
            Some("password".to_string()),
            Some("pw".to_string()),
            None,
            None,
            &prompts,
            &mut rx,
        )
        .await
        .map_err(|error| error.message);
        assert!(session.is_ok(), "{:?}", session.err());
        assert_eq!(
            *prompted.lock().unwrap(),
            vec!["Verification code: ".to_string()]
        );
        server.abort();
    }

    #[test]
    fn the_next_factor_is_one_the_server_offers_and_we_can_answer() {
        use super::next_auth_factor;
        use russh::MethodKind::{KeyboardInteractive, Password, PublicKey};

        assert_eq!(
            next_auth_factor(&[KeyboardInteractive], &[PublicKey], true, false),
            Some(KeyboardInteractive)
        );
        assert_eq!(
            next_auth_factor(&[Password], &[PublicKey], true, true),
            Some(Password)
        );
        assert_eq!(
            next_auth_factor(&[Password], &[PublicKey], true, false),
            None
        );
        assert_eq!(
            next_auth_factor(&[PublicKey], &[Password], false, true),
            None
        );
        assert_eq!(
            next_auth_factor(
                &[PublicKey, KeyboardInteractive],
                &[KeyboardInteractive],
                true,
                false
            ),
            Some(PublicKey)
        );
    }

    /// Accepts any session channel and exec; records each exec command. An
    /// attach command draws a screen; anything else exits at once.
    #[derive(Clone, Default)]
    struct ExecRecorder {
        commands: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    }

    impl russh::server::Handler for ExecRecorder {
        type Error = russh::Error;

        async fn auth_none(&mut self, _: &str) -> Result<russh::server::Auth, Self::Error> {
            Ok(russh::server::Auth::Accept)
        }

        async fn channel_open_session(
            &mut self,
            _: russh::Channel<russh::server::Msg>,
            reply: russh::server::ChannelOpenHandle,
            _: &mut russh::server::Session,
        ) -> Result<(), Self::Error> {
            reply.accept().await;
            Ok(())
        }

        async fn exec_request(
            &mut self,
            channel: russh::ChannelId,
            data: &[u8],
            session: &mut russh::server::Session,
        ) -> Result<(), Self::Error> {
            let command = String::from_utf8_lossy(data).into_owned();
            self.commands.lock().unwrap().push(command.clone());
            session.channel_success(channel)?;
            if command.contains("new-session") {
                session.data(channel, b"[tmux screen]".to_vec())?;
            } else {
                session.exit_status_request(channel, 0)?;
                session.eof(channel)?;
                session.close(channel)?;
            }
            Ok(())
        }
    }

    #[tokio::test]
    async fn a_shell_that_finishes_connecting_after_close_is_torn_down() {
        use super::*;
        use std::time::Duration;

        let recorder = ExecRecorder::default();
        let (address, server) = test_support::spawn_server(recorder.clone()).await;

        // start_ssh_pty registered the tab, then the user closed it while the
        // connection (tmux mode) was still being set up.
        let state = SshState::default();
        let owner = Arc::new(ReconnectCancellation::default());
        state
            .upsert_session("tab", |s| s.owner = Some(owner.clone()))
            .await;

        let mut client = test_support::connect(address).await;
        assert!(client.authenticate_none("test").await.unwrap().success());
        let handle: SharedSshHandle = Arc::new(client);
        let channel = handle.channel_open_session().await.unwrap();
        channel
            .exec(false, build_tmux_attach_command("at-tab"))
            .await
            .unwrap();

        stop_and_cleanup_ssh_session(&state, "tab").await;

        let (input_tx, _input_rx) = mpsc::channel(1);
        let (resize_tx, _resize_rx) = mpsc::channel(1);
        let claimed = state
            .clone()
            .claim_session(
                "tab".to_string(),
                owner,
                handle.clone(),
                input_tx,
                resize_tx,
                (80, 24),
            )
            .await;
        assert!(!claimed, "a closed tab must not get its shell back");
        assert!(!state.contains("tab").await, "no record is resurrected");

        abandon_unclaimed_connection(
            handle,
            channel,
            Some((ReconnectType::Tmux, "at-tab".to_string())),
        )
        .await;
        let mut server = server;
        let ended = tokio::time::timeout(Duration::from_secs(2), &mut server).await;
        if ended.is_err() {
            server.abort();
        }
        assert!(ended.is_ok(), "the abandoned connection must be closed");
        let commands = recorder.commands.lock().unwrap().clone();
        assert!(
            commands
                .iter()
                .any(|command| command.starts_with("tmux kill-session -t 'at-tab'")),
            "the tmux session it created must be killed: {commands:?}"
        );
    }

    #[tokio::test]
    async fn the_live_owner_claims_its_session() {
        use super::*;

        let (address, server) = test_support::spawn_server(ExecRecorder::default()).await;
        let mut client = test_support::connect(address).await;
        assert!(client.authenticate_none("test").await.unwrap().success());
        let handle: SharedSshHandle = Arc::new(client);

        let state = SshState::default();
        let stale = Arc::new(ReconnectCancellation::default());
        let owner = Arc::new(ReconnectCancellation::default());
        state
            .upsert_session("tab", |s| s.owner = Some(owner.clone()))
            .await;

        let (input_tx, _input_rx) = mpsc::channel(1);
        let (resize_tx, _resize_rx) = mpsc::channel(1);
        assert!(
            !state
                .clone()
                .claim_session(
                    "tab".to_string(),
                    stale,
                    handle.clone(),
                    input_tx.clone(),
                    resize_tx.clone(),
                    (80, 24)
                )
                .await,
            "an attempt from an earlier start of the same id must not register"
        );
        assert!(
            state
                .clone()
                .claim_session(
                    "tab".to_string(),
                    owner.clone(),
                    handle,
                    input_tx,
                    resize_tx,
                    (80, 24)
                )
                .await
        );
        assert!(state.contains("tab").await);

        owner.cancel();
        tokio::time::timeout(std::time::Duration::from_secs(1), owner.cancelled())
            .await
            .expect("cancelled() resolves once cancelled");
        server.abort();
    }

    #[tokio::test]
    async fn an_old_session_cleanup_leaves_a_restarted_session_alone() {
        use super::*;

        let state = SshState::default();
        let old = Arc::new(ReconnectCancellation::default());
        state
            .upsert_session("tab", |s| s.owner = Some(old.clone()))
            .await;

        // The user restarts the tab with the same id.
        stop_and_cleanup_ssh_session(&state, "tab").await;
        assert!(old.is_cancelled());
        let new = Arc::new(ReconnectCancellation::default());
        let (input_tx, _input_rx) = mpsc::channel(1);
        state
            .upsert_session("tab", |s| {
                s.owner = Some(new.clone());
                s.input_tx = Some(input_tx);
            })
            .await;

        // The old reconnect loop / connect attempt now winds down.
        assert!(!cleanup_ssh_runtime_state(&state, "tab", &old).await);
        assert!(!cleanup_ssh_session(&state, "tab", &old).await);
        assert!(
            state.contains("tab").await,
            "the new session keeps its input channel"
        );

        assert!(cleanup_ssh_session(&state, "tab", &new).await);
        assert!(!state.contains("tab").await);
    }

    #[tokio::test]
    async fn remote_forwards_survive_a_manual_reconnect() {
        use super::*;
        use russh::server;

        #[derive(Clone, Default)]
        struct Server {
            forwards: Arc<std::sync::Mutex<Vec<(String, u32)>>>,
        }
        impl server::Handler for Server {
            type Error = russh::Error;

            async fn auth_none(&mut self, _: &str) -> Result<server::Auth, Self::Error> {
                Ok(server::Auth::Accept)
            }

            async fn tcpip_forward(
                &mut self,
                address: &str,
                port: &mut u32,
                _: &mut server::Session,
            ) -> Result<bool, Self::Error> {
                self.forwards
                    .lock()
                    .unwrap()
                    .push((address.to_string(), *port));
                Ok(true)
            }
        }

        // A -R forward is registered on the tab's first connection.
        let state = SshState::default();
        let registry = state.ensure_remote_forwards("tab").await;
        registry.lock().unwrap().insert(
            8022,
            forwarding::RemoteForwardTarget {
                bind_address: "127.0.0.1".to_string(),
                host: "localhost".to_string(),
                port: 22,
            },
        );

        // Manual reconnect: start_ssh_pty stops the old record first.
        let carried = stop_and_cleanup_ssh_session(&state, "tab")
            .await
            .expect("registry carried over");
        assert!(Arc::ptr_eq(&carried, &registry));
        state
            .upsert_session("tab", |s| s.remote_forwards = Some(carried))
            .await;
        let reused = state
            .clone()
            .existing_remote_forwards("tab".to_string())
            .await;
        assert_eq!(
            reused.lock().unwrap().len(),
            1,
            "the new connection still knows the forward"
        );

        // ... and asks the new server to listen again.
        let server_state = Server::default();
        let (address, server) = test_support::spawn_server(server_state.clone()).await;
        let mut client = test_support::connect(address).await;
        assert!(client.authenticate_none("test").await.unwrap().success());
        let failures = reissue_remote_forwards(Arc::new(client), reused).await;
        assert!(failures.is_empty(), "{failures:?}");
        assert_eq!(
            *server_state.forwards.lock().unwrap(),
            vec![("127.0.0.1".to_string(), 8022)]
        );
        server.abort();
    }

    #[tokio::test]
    async fn a_resize_while_disconnected_reaches_the_next_pty() {
        use super::*;

        let (address, server) = test_support::spawn_server(ExecRecorder::default()).await;
        let mut client = test_support::connect(address).await;
        assert!(client.authenticate_none("test").await.unwrap().success());
        let handle: SharedSshHandle = Arc::new(client);

        let state = SshState::default();
        let owner = Arc::new(ReconnectCancellation::default());
        state
            .upsert_session("tab", |s| {
                s.owner = Some(owner.clone());
                s.reconnect_config = Some(ReconnectConfig {
                    host: "h".into(),
                    port: 22,
                    user: "u".into(),
                    password: None,
                    private_key: None,
                    passphrase: None,
                    auth_type: None,
                    agent_forwarding: false,
                    jump_hosts: vec![],
                    auto_login_rules: vec![],
                    post_connect_commands: vec![],
                    reconnect_type: ReconnectType::Simple,
                    session_name: "at-tab".into(),
                    checked_existing_sessions: false,
                    cols: 80,
                    rows: 24,
                    last_error: None,
                });
            })
            .await;

        // No PTY yet (between reconnect attempts): the size is kept, not dropped.
        assert!(matches!(
            state.record_pty_size("tab", 132, 43).await,
            Some(None)
        ));
        let config = state.reconnect_config("tab").await.unwrap();
        assert_eq!(
            (config.cols, config.rows),
            (132, 43),
            "the next attempt opens at the new size"
        );

        // An attempt that opened its PTY at the old size gets it applied.
        let (input_tx, _input_rx) = mpsc::channel(1);
        let (resize_tx, mut resize_rx) = mpsc::channel(4);
        assert!(
            state
                .clone()
                .claim_session(
                    "tab".to_string(),
                    owner,
                    handle,
                    input_tx,
                    resize_tx,
                    (80, 24)
                )
                .await
        );
        assert_eq!(resize_rx.try_recv().ok(), Some((132, 43)));
        server.abort();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn agent_certificates_are_offered_as_certificates() {
        use super::*;
        use russh::server;
        use std::process::{Command, Stdio};

        /// Trusts certificates (as with TrustedUserCAKeys) but no bare keys.
        struct Server;
        impl server::Handler for Server {
            type Error = russh::Error;

            async fn auth_openssh_certificate(
                &mut self,
                _: &str,
                _: &russh::keys::Certificate,
            ) -> Result<server::Auth, Self::Error> {
                Ok(server::Auth::Accept)
            }
        }

        let tool = |name: &str| {
            Command::new(name)
                .arg("-?")
                .stderr(Stdio::null())
                .stdout(Stdio::null())
                .status()
                .is_ok()
        };
        if !(tool("ssh-keygen") && tool("ssh-agent") && tool("ssh-add")) {
            eprintln!("skipped: OpenSSH client tools not installed");
            return;
        }
        let dir = std::env::temp_dir().join(format!(
            "auraterm-agent-{}",
            &uuid::Uuid::new_v4().simple().to_string()[..8]
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let keygen = |args: &[&str]| {
            assert!(Command::new("ssh-keygen")
                .args(args)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .unwrap()
                .success());
        };
        let ca = dir.join("ca");
        let user_key = dir.join("id");
        keygen(&["-q", "-t", "ed25519", "-N", "", "-f", ca.to_str().unwrap()]);
        keygen(&[
            "-q",
            "-t",
            "ed25519",
            "-N",
            "",
            "-f",
            user_key.to_str().unwrap(),
        ]);
        keygen(&[
            "-q",
            "-s",
            ca.to_str().unwrap(),
            "-I",
            "test",
            "-n",
            "alice",
            &format!("{}.pub", user_key.display()),
        ]);

        let socket = dir.join("agent.sock");
        let mut agent = Command::new("ssh-agent")
            .args(["-D", "-a", socket.to_str().unwrap()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        for _ in 0..50 {
            if socket.exists() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        // Loads id and id-cert.pub: the agent then lists the key and the cert.
        let added = Command::new("ssh-add")
            .arg(user_key.to_str().unwrap())
            .env("SSH_AUTH_SOCK", &socket)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(added.success());

        let (address, server) = test_support::spawn_server(Server).await;
        let mut session = test_support::connect(address).await;
        let stream: LocalAgentStream =
            Box::new(tokio::net::UnixStream::connect(&socket).await.unwrap());
        let result = offer_agent_identities(&mut session, "alice", stream).await;

        let _ = agent.kill();
        let _ = agent.wait();
        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            matches!(result, Ok(client::AuthResult::Success)),
            "{:?}",
            result.err().map(|error| error.into_message())
        );
    }

    #[test]
    fn shell_escape_handles_single_quotes() {
        assert_eq!(shell_escape("a'b"), "'a'\"'\"'b'");
    }

    #[test]
    fn build_tmux_attach_command_prefers_existing_session() {
        let command = build_tmux_attach_command("at-tab-0");
        // Session name must be shell-escaped, and the order must be
        // attach-or-create → enable mouse.
        assert!(command.ends_with(" sh 'at-tab-0'"));
        assert!(command.contains(r#"new-session -A -s "$session""#));
        assert!(command.contains(r#"tmux attach-session -t "$session""#));
        assert!(command.contains("tmux set -g mouse on"));
        let attach_or_create = command.find("new-session -A").unwrap();
        let mouse = command.find("mouse on").unwrap();
        assert!(
            attach_or_create < mouse,
            "attach must come before enabling mouse"
        );
    }

    #[cfg(unix)]
    #[test]
    fn tmux_attach_negotiates_rgb_and_preserves_legacy_fallbacks() {
        // Record argv on fd 3 so the probe can still redirect stdout/stderr.
        let stub = r#"
exec 3>&1
tmux() {
    case "$1" in
        -T) if [ "$3" = -V ]; then [ "$mode" = modern ]; return; fi ;;
        show-options) echo "$overrides"; return ;;
    esac
    echo "$*" >&3
    [ "$mode" != unsupported ] || [ "$1" = new-session ]
}
"#;
        let run = |mode: &str, overrides: &str| {
            let output = std::process::Command::new("sh")
                .arg("-c")
                .arg(format!("{stub}{}", super::TMUX_ATTACH))
                .args(["sh", "at-demo"])
                .env("mode", mode)
                .env("overrides", overrides)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            String::from_utf8(output.stdout).unwrap()
        };
        assert_eq!(
            run("modern", ""),
            "-T RGB new-session -A -s at-demo\nset -g mouse on\n"
        );
        let legacy =
            "set-option -as terminal-overrides ,xterm-256color:Tc ; new-session -A -s at-demo\n";
        assert_eq!(
            run("legacy", "other:Tc"),
            format!("{legacy}set -g mouse on\n")
        );
        assert_eq!(
            run("legacy", "terminal-overrides[2] xterm-256color:Tc"),
            "new-session -A -s at-demo\nset -g mouse on\n"
        );
        assert_eq!(
            run("unsupported", ""),
            format!("{legacy}attach-session -t at-demo\nnew-session -s at-demo\nset -g mouse on\n")
        );
    }

    #[test]
    fn build_tmux_attach_command_escapes_session_name() {
        let command = build_tmux_attach_command("evil'; rm -rf /");
        // The injected quote must be escaped, never passed through raw.
        assert!(command.contains("'evil'\"'\"'; rm -rf /'"));
    }

    #[test]
    fn build_screen_attach_command_prefers_known_screen_terms() {
        let command = build_screen_attach_command("demo");

        assert!(command.contains("screen.xterm-256color"));
        assert!(command.contains("screen-256color"));
        assert!(command.contains("screen -T \"$screen_term\" -dr"));
        assert!(command.contains("\"term $screen_term\""));
    }

    // ---------------------------------------------------------------------
    // known_hosts scope (host:port ←→ string) — round-trip parsing
    // ---------------------------------------------------------------------

    #[test]
    fn known_host_scope_round_trips_ipv4_and_hostname() {
        let cases = [
            ("example.com", 22u16),
            ("10.0.0.1", 2222u16),
            ("host-with-dash.internal", 65535u16),
        ];

        for (host, port) in cases {
            let scope = known_host_scope(host, port);
            assert_eq!(scope, format!("{host}:{port}"));

            let parsed = parse_known_host_scope(&scope).expect("scope should parse");
            assert_eq!(parsed, (host.to_string(), port));
        }
    }

    #[test]
    fn parse_known_host_scope_handles_ipv6_with_port_suffix() {
        // rsplit_once(':') intentionally splits on the last colon, which is
        // exactly how `host:port` is preserved even for bracketed IPv6.
        let scope = known_host_scope("[fe80::1]", 22);
        assert_eq!(scope, "[fe80::1]:22");
        let parsed = parse_known_host_scope(&scope).expect("scope should parse");
        assert_eq!(parsed, ("[fe80::1]".to_string(), 22u16));
    }

    #[test]
    fn parse_known_host_scope_rejects_invalid_input() {
        // Missing port
        assert!(parse_known_host_scope("example.com").is_none());
        // Non-numeric port
        assert!(parse_known_host_scope("example.com:http").is_none());
        // Port out of u16 range
        assert!(parse_known_host_scope("example.com:70000").is_none());
        // Empty string
        assert!(parse_known_host_scope("").is_none());
    }

    #[test]
    fn summarize_fingerprint_shortens_long_values() {
        let long = "SHA256:1234567890abcdefghijklmnopqrstuvwxyz1234567890ABCDEF";
        let short = summarize_fingerprint(long);
        assert!(short.contains("..."));
        assert!(short.len() < long.len());
    }

    #[test]
    fn summarize_fingerprint_leaves_short_values_intact() {
        let short = "SHA256:abcdef";
        assert_eq!(summarize_fingerprint(short), short);
    }

    // ---------------------------------------------------------------------
    // Reconnect state machine helpers
    // ---------------------------------------------------------------------

    #[test]
    fn auraterm_reconnect_session_name_uses_known_prefix() {
        let name = auraterm_reconnect_session_name("abc-123");
        assert!(name.starts_with(AURATERM_RECONNECT_SESSION_PREFIX));
        assert_eq!(name, format!("{AURATERM_RECONNECT_SESSION_PREFIX}abc-123"));
    }

    #[test]
    fn is_auth_error_detects_common_messages() {
        assert!(is_auth_error("Authentication failed"));
        assert!(is_auth_error("SSH: auth failed"));
        assert!(is_auth_error("Incorrect password"));
        assert!(is_auth_error("Permission denied (publickey,password)."));
        assert!(is_auth_error("password authentication failed"));
        assert!(is_auth_error("private key authentication failed"));
        // case-insensitive match
        assert!(is_auth_error("PERMISSION DENIED"));
    }

    #[test]
    fn is_auth_error_ignores_transient_failures() {
        // These are precisely the cases where the reconnect loop MUST keep retrying.
        assert!(!is_auth_error("connection refused"));
        assert!(!is_auth_error("no route to host"));
        assert!(!is_auth_error("timed out"));
        assert!(!is_auth_error("connection reset by peer"));
        assert!(!is_auth_error(""));
    }

    #[test]
    fn reconnect_type_serializes_lowercase() {
        let manual = serde_json::to_string(&ReconnectType::Manual).unwrap();
        let simple = serde_json::to_string(&ReconnectType::Simple).unwrap();
        let screen = serde_json::to_string(&ReconnectType::Screen).unwrap();
        let tmux = serde_json::to_string(&ReconnectType::Tmux).unwrap();

        assert_eq!(manual, "\"manual\"");
        assert_eq!(simple, "\"simple\"");
        assert_eq!(screen, "\"screen\"");
        assert_eq!(tmux, "\"tmux\"");
    }

    #[test]
    fn reconnect_type_roundtrips_from_frontend_strings() {
        // The frontend emits the lowercase tag; ensure backend accepts exactly those.
        for raw in ["manual", "simple", "screen", "tmux"] {
            let quoted = format!("\"{raw}\"");
            let parsed: ReconnectType = serde_json::from_str(&quoted)
                .unwrap_or_else(|e| panic!("failed to parse {raw}: {e}"));

            // Round-trip back through Serialize and confirm we end where we started.
            let re_encoded = serde_json::to_string(&parsed).unwrap();
            assert_eq!(re_encoded, quoted);
        }
    }

    #[test]
    fn reconnect_type_rejects_unknown_variant() {
        assert!(serde_json::from_str::<ReconnectType>("\"bogus\"").is_err());
        assert!(serde_json::from_str::<ReconnectType>("\"Manual\"").is_err()); // case sensitive
    }

    #[test]
    fn login_automation_runs_rules_in_order_then_commands() {
        let rules = vec![
            AutoLoginRule {
                expect: "login:".to_string(),
                response: Some("admin".to_string()),
                case_sensitive: false,
                timeout_secs: 30,
            },
            AutoLoginRule {
                expect: "Password:".to_string(),
                response: Some("secret".to_string()),
                case_sensitive: true,
                timeout_secs: 30,
            },
        ];
        let mut automation = LoginAutomation::new(rules, vec!["enable".to_string()]);

        assert!(automation
            .on_output("LOGIN:")
            .contains(&"admin\r".to_string()));
        assert!(automation.on_output("password:").is_empty());
        assert_eq!(
            automation.on_output("Password:"),
            vec!["secret\r".to_string(), "enable\r".to_string()]
        );
        assert!(!automation.is_waiting());
    }

    #[test]
    fn login_automation_without_expect_rules_runs_commands_immediately() {
        let mut automation =
            LoginAutomation::new(Vec::new(), vec!["whoami".to_string(), "".to_string()]);
        assert_eq!(automation.initial_inputs(), vec!["whoami\r".to_string()]);
        assert!(automation.initial_inputs().is_empty());
    }

    #[test]
    fn generated_ed25519_key_uses_the_separate_passphrase() {
        let generated = ssh_generate_key_pair(
            Some("key-passphrase".to_string()),
            Some("alice@example".to_string()),
        )
        .expect("key generation should succeed");

        assert!(generated.private_key.contains("OPENSSH PRIVATE KEY"));
        assert!(generated.public_key.starts_with("ssh-ed25519 "));
        assert!(generated.public_key.ends_with(" alice@example"));
        assert!(
            russh::keys::decode_secret_key(&generated.private_key, Some("key-passphrase")).is_ok()
        );
        assert!(russh::keys::decode_secret_key(&generated.private_key, Some("wrong")).is_err());
    }

    // ---------------------------------------------------------------------
    // Helpers shared by the real auth path and the connection test
    // ---------------------------------------------------------------------

    #[test]
    fn an_unnamed_auth_method_prefers_a_key_then_a_password_then_keyboard_interactive() {
        use super::effective_auth_method;
        let key = Some("-----BEGIN OPENSSH PRIVATE KEY-----".to_string());
        let password = Some("hunter2".to_string());

        assert_eq!(effective_auth_method(None, &password, &key), "key");
        assert_eq!(effective_auth_method(None, &password, &None), "password");
        assert_eq!(effective_auth_method(None, &None, &key), "key");
        assert_eq!(effective_auth_method(None, &None, &None), "none");
        // A named method always wins, even one the secrets do not fit.
        assert_eq!(
            effective_auth_method(Some("agent".to_string()), &password, &key),
            "agent"
        );
        assert_eq!(
            effective_auth_method(Some("password".to_string()), &None, &key),
            "password"
        );
        // Passed through unvalidated: the caller rejects unknown names.
        assert_eq!(
            effective_auth_method(Some("bogus".to_string()), &None, &None),
            "bogus"
        );
    }

    #[test]
    fn decoding_a_private_key_treats_an_empty_passphrase_as_none() {
        use super::decode_private_key;
        let plain = ssh_generate_key_pair(None, None).expect("unencrypted key");
        assert!(decode_private_key(&plain.private_key, None).is_ok());
        // The dialog sends "" for an untouched passphrase field.
        assert!(decode_private_key(&plain.private_key, Some("")).is_ok());

        let locked = ssh_generate_key_pair(Some("pw".to_string()), None).expect("encrypted key");
        assert!(decode_private_key(&locked.private_key, Some("pw")).is_ok());
        for passphrase in [None, Some(""), Some("s3cr3t-guess")] {
            let error = decode_private_key(&locked.private_key, passphrase)
                .expect_err("an encrypted key needs its passphrase");
            assert!(error.starts_with("Private key parse error: "), "{error}");
            // The message never echoes the secret back.
            assert!(!error.contains("s3cr3t-guess"), "{error}");
        }

        let garbage = decode_private_key("not a key", None).expect_err("garbage");
        assert!(
            garbage.starts_with("Private key parse error: "),
            "{garbage}"
        );
    }
}
