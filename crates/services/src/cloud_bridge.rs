//! Cloud Console bridge: device identity, relay admission and the explicit
//! local-session -> shared-session mapping.
//!
//! RX frames are sent directly from a bounded process-local channel to the
//! relay HTTP adapter. No terminal bytes are written to disk, application
//! settings, or logs. The device credential itself *is* persisted — encrypted
//! under the device-local key like `sync_config.enc` — so a restart does not
//! force re-enrollment.

use crate::account::auraxlab_origin;
use crate::e2ee::{PeerCipher, DIRECTION_AGENT, DIRECTION_BROWSER};
use crate::encryption;
use crate::shared_session::{
    ConsoleApproval, SessionPolicy, SessionProtocol, SharedSessionPort, TxPolicy,
};
use crate::terminal_event_hub::{SubscriptionToken, TerminalEvent};
use crate::{ServiceContext, State};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use hkdf::Hkdf;
use p256::{ecdh::EphemeralSecret, elliptic_curve::sec1::ToEncodedPoint, PublicKey};
use rand::{distributions::Alphanumeric, Rng};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use uuid::Uuid;
use zeroize::Zeroizing;

const DEVICE_CONFIG_FILE: &str = "console_device.enc";

#[derive(Clone)]
pub(crate) struct DeviceConfig {
    pub(crate) base_url: String,
    account_subject: String,
    /// URL-safe base64 of the Ed25519 private seed (32 bytes). Signs every
    /// proof-of-possession; never leaves the device after enrollment.
    pub(crate) identity_key: String,
    /// URL-safe base64 of the Ed25519 public key uploaded at enrollment.
    identity_public: String,
    pub(crate) credential: String,
    pub(crate) device_id: String,
    key_version: u32,
    pub(crate) label: String,
    boot_id: String,
    pub(crate) relay_connection: String,
    /// kid -> Ed25519 public key bytes (authority verification material).
    pub(crate) authority_keys: HashMap<String, Vec<u8>>,
}

/// On-disk form of the device identity (encrypted with the device-local
/// key). `boot_id` and `relay_connection` are runtime-only and never stored.
#[derive(Serialize, Deserialize)]
struct PersistedDevice {
    /// Read-only compatibility field for one migration release.
    #[serde(default, skip_serializing)]
    base_url: String,
    #[serde(default)]
    account_subject: String,
    identity_key: String,
    #[serde(default)]
    identity_public: String,
    credential: String,
    device_id: String,
    key_version: u32,
    #[serde(default)]
    label: String,
    /// kid -> URL-safe base64 verification key, as served at enrollment.
    authority_keys: HashMap<String, String>,
}

#[derive(Clone)]
struct PendingEnrollment {
    base_url: String,
    identity_key: String,
    identity_public: String,
    pkce_verifier: String,
    device_code: String,
    user_code: String,
    label: String,
}

pub(crate) const DEFAULT_RX_RING_BYTES: usize = 256 * 1024;
const MAX_RX_RING_BYTES: usize = 4 * 1024 * 1024;
const MAX_E2EE_SNAPSHOT_BYTES: usize = 20 * 1024;
pub(crate) const MAX_TX_BYTES: usize = 16 * 1024;
/// Idle mode (no shares): presence ping cadence and how long a share-less
/// relay connection is kept before downgrading, so a quick unshare/re-share
/// does not flap the connection.
const IDLE_PING_INTERVAL_SECS: u64 = 30;
const IDLE_DOWNGRADE_GRACE_SECS: u64 = 60;

pub(crate) struct RxRing {
    pub(crate) chunks: VecDeque<(u64, crate::terminal_event_hub::Bytes)>,
    bytes: usize,
    capacity: usize,
    next_seq: u64,
    pub(crate) delivered_seq: u64,
}

impl RxRing {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            chunks: VecDeque::new(),
            bytes: 0,
            capacity,
            next_seq: 1,
            delivered_seq: 0,
        }
    }

    pub(crate) fn push(&mut self, bytes: impl Into<crate::terminal_event_hub::Bytes>) {
        let mut bytes = bytes.into();
        while !bytes.is_empty() {
            let chunk = bytes.split_to(bytes.len().min(MAX_TX_BYTES));
            let seq = self.next_seq;
            self.next_seq += 1;
            self.bytes += chunk.len();
            self.chunks.push_back((seq, chunk));
            while self.bytes > self.capacity && self.chunks.len() > 1 {
                if let Some((_, removed)) = self.chunks.pop_front() {
                    self.bytes -= removed.len();
                }
            }
        }
    }

    fn snapshot(&self) -> (u64, Vec<u8>) {
        let mut bytes = Vec::with_capacity(self.bytes);
        for (_, chunk) in &self.chunks {
            bytes.extend_from_slice(chunk);
        }
        (self.next_seq.saturating_sub(1), bytes)
    }

    pub(crate) fn e2ee_snapshot(&self) -> (u64, Vec<u8>) {
        let (seq, bytes) = self.snapshot();
        let start = bytes.len().saturating_sub(MAX_E2EE_SNAPSHOT_BYTES);
        (seq, bytes[start..].to_vec())
    }
}

pub(crate) struct SharedSession {
    pub(crate) cloud_session_id: String,
    pub(crate) label: String,
    pub(crate) protocol: SessionProtocol,
    subscription: SubscriptionToken,
    pub(crate) policy: SessionPolicy,
    pub(crate) ring: Arc<Mutex<RxRing>>,
    // Sole sender. A new relay requests a snapshot from the existing pump.
    // Dropping the share cancels even an idle pump or a blocked send.
    output_reset: tokio::sync::watch::Sender<()>,
    pub(crate) peers: HashMap<String, PeerCipher>,
    /// connection_id -> viewer role as reported by the relay in E2EE_INIT
    /// ("controller", "shared_viewer", "observer", "relay_viewer"). Drives
    /// the local Monitor/Control status pill; absent on servers that
    /// predate roles.
    pub(crate) peer_roles: HashMap<String, String>,
    console_approval: Option<Arc<ConsoleApproval>>,
    last_fence: u64,
    last_input_seq: u64,
}

impl SharedSession {
    fn detach_controller(&mut self, connection: &str) {
        if self
            .console_approval
            .as_ref()
            .is_some_and(|a| a.connection == connection)
        {
            self.console_approval = None;
        }
    }

    fn stop(self, port: &dyn SharedSessionPort) -> String {
        port.unsubscribe_rx(&self.subscription);
        self.cloud_session_id
    }
}

/// How agent frames reach the relay right now. Hot-swapped on reconnect so
/// long-lived pumps always send through the *current* connection.
#[derive(Clone)]
enum AgentTransport {
    /// Development HTTP polling adapter (`/console-relay/v1`).
    Http {
        base_url: String,
        connection: String,
    },
    /// Standalone wss relay: frames go through the writer task's channel.
    Ws {
        outbound: tokio::sync::mpsc::Sender<serde_json::Value>,
    },
}

#[derive(Default)]
pub(crate) struct BridgeInner {
    pub(crate) sharing_changed: tokio::sync::watch::Sender<()>,
    pub(crate) device: Option<DeviceConfig>,
    pending: Option<PendingEnrollment>,
    pub(crate) shares: HashMap<String, SharedSession>,
    transport: Option<AgentTransport>,
    /// Remote Assist host session (at most one per device).
    pub(crate) assist: Option<crate::assist_host::AssistHost>,
    /// Last terminal size reported by the UI per local session; snapshots
    /// and RESIZE frames use it so viewers/guests render the real grid.
    pub(crate) terminal_sizes: HashMap<String, (u16, u16)>,
    /// The supervisor keeps the agent online while this is true; unbind and
    /// explicit disconnect clear it.
    pub(crate) want_online: bool,
    supervisor_running: bool,
    connecting: bool,
    /// Global "Allow Remote Send" gate mirrored from the persisted frontend
    /// setting (`allowRemoteSend`). Defaults to `false` so remote INPUT stays
    /// blocked until the frontend pushes the real value — fail closed.
    pub(crate) allow_remote_send: bool,
    /// Live Relay provider state (policy mirror, pending knocks, admitted
    /// peers). The policy defaults to all-closed until the frontend pushes
    /// the persisted value — fail closed; the summary derived from it is
    /// reported to the server as an early-reject optimisation, never as
    /// the authority.
    pub(crate) relay: crate::relay_provider::RelayProviderState,
}

/// What the server needs to pre-screen Live Relay grant requests: is the
/// device reachable at all, may peers attach to existing shares, and which
/// open-target kinds are enabled. Never more than that — the full policy
/// (approval, concurrency, timeouts) stays local.
#[derive(Clone, Default, PartialEq, Serialize)]
pub(crate) struct RelayPolicySummary {
    enabled: bool,
    allow_attach: bool,
    open_kinds: Vec<String>,
    /// What a peer's picker may list. Reported only for the kinds the user
    /// switched on, so enabling one is also the moment its labels become
    /// visible to the account's own server.
    open_targets: Vec<crate::relay_provider::RelayOpenTarget>,
}

impl RelayPolicySummary {
    pub(crate) fn from_state(relay: &crate::relay_provider::RelayProviderState) -> Self {
        let policy = &relay.policy;
        let mut open_kinds = Vec::new();
        if policy.allow_open_shell {
            open_kinds.push("local_shell".to_string());
        }
        if policy.allow_open_serial {
            open_kinds.push("serial".to_string());
        }
        if policy.allow_open_bookmark {
            open_kinds.push("bookmark".to_string());
        }
        let open_targets = if policy.enabled {
            relay
                .targets
                .iter()
                .filter(|target| open_kinds.iter().any(|kind| kind == &target.kind))
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
        Self {
            enabled: policy.enabled,
            allow_attach: policy.allow_attach,
            open_kinds,
            open_targets,
        }
    }
}

impl BridgeInner {
    fn install_transport(&mut self, transport: AgentTransport) {
        self.transport = Some(transport);
        for share in self.shares.values_mut() {
            share.console_approval = None;
            share.output_reset.send_replace(());
        }
    }

    /// (cols, rows) for a local session, defaulting to the classic 80x24
    /// until the UI reports a real fit.
    pub(crate) fn terminal_size(&self, local_session_id: &str) -> (u16, u16) {
        self.terminal_sizes
            .get(local_session_id)
            .copied()
            .unwrap_or((80, 24))
    }

    /// Any cloud-facing activity that needs the relay link held up.
    pub(crate) fn has_cloud_sessions(&self) -> bool {
        !self.shares.is_empty() || self.assist.is_some()
    }
}

pub struct CloudBridgeState {
    pub(crate) port: Arc<dyn SharedSessionPort>,
    pub(crate) inner: Arc<Mutex<BridgeInner>>,
    pub(crate) client: reqwest::Client,
}

impl CloudBridgeState {
    pub fn new(port: Arc<dyn SharedSessionPort>) -> Self {
        Self {
            port,
            inner: Arc::new(Mutex::new(BridgeInner::default())),
            client: reqwest::Client::new(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EnrollmentView {
    pub(crate) user_code: String,
    pub(crate) fingerprint: String,
    pub(crate) expires_in: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RedeemOutcome {
    /// "ok" | "pending" | "denied" | "expired"
    pub(crate) status: String,
}

pub(crate) struct BridgeAccountSnapshot {
    pub(crate) enrolled: bool,
    pub(crate) account_subject: String,
    pub(crate) device_id: Option<String>,
    pub(crate) device_label: Option<String>,
    pub(crate) connected: bool,
}

pub(crate) fn account_snapshot(state: &CloudBridgeState) -> Result<BridgeAccountSnapshot, String> {
    let inner = state.inner.lock().map_err(|e| e.to_string())?;
    let device = inner.device.as_ref();
    Ok(BridgeAccountSnapshot {
        enrolled: device.is_some(),
        account_subject: device
            .map(|d| d.account_subject.clone())
            .unwrap_or_default(),
        device_id: device.map(|d| d.device_id.clone()),
        device_label: device.map(|d| d.label.clone()),
        connected: device.is_some_and(|d| !d.relay_connection.is_empty()),
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeStatus {
    enrolled: bool,
    connected: bool,
    reconnecting: bool,
    /// Enrolled and online-by-ping, holding no relay connection (no shares).
    standby: bool,
    pending_user_code: Option<String>,
    device_id: Option<String>,
    device_label: Option<String>,
    account_subject: Option<String>,
    fingerprint: Option<String>,
    shares: Vec<ShareView>,
    /// Remote Assist host session, when one is running.
    assist: Option<crate::assist_host::AssistStatusView>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShareView {
    local_session_id: String,
    cloud_session_id: String,
    label: String,
    protocol: SessionProtocol,
    tx_policy: TxPolicy,
    tx_expires_at: Option<u64>,
    tx_allowed: bool,
    /// Attached E2EE peers (viewers and controllers alike).
    viewer_count: usize,
    /// At least one attached peer connected in the controller role.
    controller_attached: bool,
    /// Console connections only; Relay peers are excluded in this same snapshot.
    console_viewer_count: usize,
    /// Controller-role Console connections allowed by the local TX gates.
    /// A valid server lease is still required for each INPUT frame.
    console_controller_count: usize,
}

#[derive(Deserialize)]
struct EnrollmentResponse {
    user_code: String,
    device_code: String,
    fingerprint: String,
    expires_in: u64,
}
#[derive(Deserialize)]
struct RedeemResponse {
    account_subject: String,
    device_id: String,
    credential: String,
    key_version: u32,
    authority_keys: HashMap<String, String>,
}
#[derive(Deserialize)]
struct ChallengeResponse {
    nonce: String,
}
#[derive(Deserialize)]
struct RotateResponse {
    credential: String,
    key_version: u32,
}
#[derive(Deserialize)]
struct GrantResponse {
    relay_grant: String,
    #[serde(default)]
    relay_url: Option<String>,
    /// Server-advertised heartbeat cadence in seconds (see the AuraXLab
    /// connect-grant response); absent on older servers.
    #[serde(default)]
    heartbeat_interval: Option<u64>,
}

/// Heartbeat cadence for this connection: what the server advertised in the
/// connect grant, defaulting to 60s, clamped so a misconfigured server can
/// neither flood nor silence the beat (presence would flap either way).
fn heartbeat_period(grant: &GrantResponse) -> std::time::Duration {
    std::time::Duration::from_secs(grant.heartbeat_interval.unwrap_or(60).clamp(5, 600))
}
#[derive(Deserialize)]
struct RelayConnectResponse {
    connection_id: String,
}
#[derive(Deserialize)]
struct ShareResponse {
    session_id: String,
}
#[derive(Deserialize)]
struct RelayFramesResponse {
    frames: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
struct LeaseClaims {
    session_id: String,
    device_id: String,
    lease_id: String,
    fence: u64,
    holder_key_hash: String,
    permissions: Vec<String>,
    exp: i64,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RemoteTxEvent {
    pub(crate) local_session_id: String,
    pub(crate) byte_count: usize,
    pub(crate) fence: u64,
}

fn device_config_path(app: &ServiceContext) -> Result<std::path::PathBuf, String> {
    let dir = app.config_dir();
    Ok(dir.join(DEVICE_CONFIG_FILE))
}

fn save_device_config(app: &ServiceContext, device: &DeviceConfig) -> Result<(), String> {
    let persisted = PersistedDevice {
        base_url: String::new(),
        account_subject: device.account_subject.clone(),
        identity_key: device.identity_key.clone(),
        identity_public: device.identity_public.clone(),
        credential: device.credential.clone(),
        device_id: device.device_id.clone(),
        key_version: device.key_version,
        label: device.label.clone(),
        authority_keys: device
            .authority_keys
            .iter()
            .map(|(kid, key)| (kid.clone(), URL_SAFE_NO_PAD.encode(key)))
            .collect(),
    };
    let path = device_config_path(app)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let key = encryption::load_or_create_local_key(app)?;
    let plaintext = Zeroizing::new(
        serde_json::to_vec(&persisted).map_err(|e| format!("serialize device config: {e}"))?,
    );
    let encrypted = encryption::encrypt_data(&plaintext, &key)?;
    std::fs::write(&path, &encrypted).map_err(|e| format!("write device config: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

fn load_device_config(app: &ServiceContext) -> Result<Option<DeviceConfig>, String> {
    let path = device_config_path(app)?;
    if !path.exists() {
        return Ok(None);
    }
    let encrypted = std::fs::read(&path).map_err(|e| format!("read device config: {e}"))?;
    let key = encryption::load_or_create_local_key(app)?;
    let plaintext = Zeroizing::new(
        encryption::decrypt_data(&encrypted, &key)
            .map_err(|_| "device config is corrupt or from another machine".to_string())?,
    );
    let persisted: PersistedDevice =
        serde_json::from_slice(&plaintext).map_err(|e| format!("parse device config: {e}"))?;
    let legacy_origin = persisted.base_url.trim().trim_end_matches('/');
    if !legacy_device_config_allowed(legacy_origin, &persisted.credential) {
        delete_device_config(app)?;
        return Ok(None);
    }
    let authority_keys = persisted
        .authority_keys
        .into_iter()
        .map(|(kid, encoded)| {
            URL_SAFE_NO_PAD
                .decode(encoded)
                .map(|key| (kid, key))
                .map_err(|e| format!("invalid stored authority key: {e}"))
        })
        .collect::<Result<HashMap<_, _>, _>>()?;
    Ok(Some(DeviceConfig {
        base_url: auraxlab_origin(),
        account_subject: persisted.account_subject,
        identity_key: persisted.identity_key,
        identity_public: persisted.identity_public,
        credential: persisted.credential,
        device_id: persisted.device_id,
        key_version: persisted.key_version,
        label: persisted.label,
        boot_id: Uuid::new_v4().to_string(),
        relay_connection: String::new(),
        authority_keys,
    }))
}

fn delete_device_config(app: &ServiceContext) -> Result<(), String> {
    let path = device_config_path(app)?;
    if path.exists() {
        std::fs::remove_file(&path).map_err(|e| format!("remove device config: {e}"))?;
    }
    Ok(())
}

fn random_secret(length: usize) -> String {
    rand::thread_rng()
        .sample_iter(&Alphanumeric)
        .take(length)
        .map(char::from)
        .collect()
}

pub(crate) fn sha256_hex(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}

/// Generate a fresh Ed25519 device identity: (private seed b64, public b64).
fn ed25519_keypair() -> (String, String) {
    let signing = ed25519_dalek::SigningKey::generate(&mut rand::rngs::OsRng);
    (
        URL_SAFE_NO_PAD.encode(signing.to_bytes()),
        URL_SAFE_NO_PAD.encode(signing.verifying_key().to_bytes()),
    )
}

/// Sign a domain-separated context with the device's Ed25519 private seed;
/// returns a URL-safe base64 signature matching the server's `_unb64` proof
/// format.
pub(crate) fn ed25519_sign_b64(seed_b64: &str, message: &str) -> Result<String, String> {
    use ed25519_dalek::Signer;
    let seed: [u8; 32] = URL_SAFE_NO_PAD
        .decode(seed_b64)
        .map_err(|_| "invalid identity key".to_string())?
        .try_into()
        .map_err(|_| "invalid identity key length".to_string())?;
    let signing = ed25519_dalek::SigningKey::from_bytes(&seed);
    Ok(URL_SAFE_NO_PAD.encode(signing.sign(message.as_bytes()).to_bytes()))
}

/// Verify an Ed25519 signature (e.g. a `cav1` lease grant) with a 32-byte
/// public key. Any malformed input fails closed.
pub(crate) fn ed25519_verify(public_key: &[u8], message: &[u8], signature: &[u8]) -> bool {
    use ed25519_dalek::Verifier;
    let Ok(public_bytes) = <[u8; 32]>::try_from(public_key) else {
        return false;
    };
    let Ok(verifying) = ed25519_dalek::VerifyingKey::from_bytes(&public_bytes) else {
        return false;
    };
    let Ok(sig_bytes) = <[u8; 64]>::try_from(signature) else {
        return false;
    };
    verifying
        .verify(message, &ed25519_dalek::Signature::from_bytes(&sig_bytes))
        .is_ok()
}

pub(crate) fn decode_hex(value: &str) -> Result<Vec<u8>, String> {
    if value.is_empty() || !value.len().is_multiple_of(2) || value.len() > MAX_TX_BYTES * 2 {
        return Err("invalid TX byte length".into());
    }
    (0..value.len())
        .step_by(2)
        .map(|index| {
            u8::from_str_radix(&value[index..index + 2], 16)
                .map_err(|_| "invalid TX hex bytes".to_string())
        })
        .collect()
}

fn verify_input_frame(
    share: &mut SharedSession,
    device: &DeviceConfig,
    frame: &serde_json::Value,
) -> Result<(Vec<u8>, u64, u64), String> {
    if !share.policy.allows_tx(std::time::SystemTime::now()) {
        return Err("remote TX is disabled by local policy".into());
    }
    let token = frame
        .get("lease_grant")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing TX lease".to_string())?;
    let parts = token.split('.').collect::<Vec<_>>();
    if parts.len() != 4 || parts[0] != "cav1" {
        return Err("malformed TX lease".into());
    }
    let key = device
        .authority_keys
        .get(parts[1])
        .ok_or_else(|| "unknown TX lease signer".to_string())?;
    let signature = URL_SAFE_NO_PAD
        .decode(parts[3])
        .map_err(|_| "malformed TX lease signature".to_string())?;
    let signed = format!("lease-grant.{}", parts[2]);
    if !ed25519_verify(key, signed.as_bytes(), &signature) {
        return Err("invalid TX lease signature".into());
    }
    let claims: LeaseClaims = serde_json::from_slice(
        &URL_SAFE_NO_PAD
            .decode(parts[2])
            .map_err(|_| "malformed TX lease claims".to_string())?,
    )
    .map_err(|_| "invalid TX lease claims".to_string())?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_secs() as i64;
    let frame_fence = frame
        .get("fence")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| "missing TX fence".to_string())?;
    let input_seq = frame
        .get("input_seq")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| "missing TX input sequence".to_string())?;
    if claims.exp < now
        || claims.session_id != share.cloud_session_id
        || claims.device_id != device.device_id
        || frame.get("lease_id").and_then(|v| v.as_str()) != Some(&claims.lease_id)
        || frame_fence != claims.fence
        || !claims.permissions.iter().any(|p| p == "input")
        || claims.holder_key_hash.is_empty()
    {
        return Err("TX lease claims do not match this session".into());
    }
    if frame_fence < share.last_fence {
        return Err("stale TX fence".into());
    }
    if frame_fence > share.last_fence {
        share.last_fence = frame_fence;
        share.last_input_seq = 0;
    }
    if input_seq <= share.last_input_seq {
        return Err("duplicate or stale TX input sequence".into());
    }
    let bytes = decode_hex(
        frame
            .get("data_hex")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "missing TX bytes".to_string())?,
    )?;
    share.last_input_seq = input_seq;
    Ok((bytes, frame_fence, input_seq))
}

pub(crate) async fn json_response<T: for<'de> Deserialize<'de>>(
    response: reqwest::Response,
) -> Result<T, String> {
    let status = response.status();
    let body = response.text().await.map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(format!("Cloud Console returned {}: {}", status, body));
    }
    serde_json::from_str(&body).map_err(|e| format!("Invalid Cloud Console response: {e}"))
}

pub(crate) async fn begin_enrollment(
    state: &CloudBridgeState,
    label: String,
    platform: String,
) -> Result<EnrollmentView, String> {
    let base_url = auraxlab_origin();
    let (identity_key, identity_public) = ed25519_keypair();
    let pkce_verifier = random_secret(48);
    let response = state
        .client
        .post(format!("{base_url}/api/v1/auraterm/console/enrollments"))
        .json(&json!({
            "device_public_key": identity_public,
            "pkce_challenge": sha256_hex(&pkce_verifier),
            "label": label,
            "platform": platform,
            "app_version": env!("CARGO_PKG_VERSION"),
        }))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let result: EnrollmentResponse = json_response(response).await?;
    state.inner.lock().map_err(|e| e.to_string())?.pending = Some(PendingEnrollment {
        base_url,
        identity_key,
        identity_public,
        pkce_verifier,
        device_code: result.device_code,
        user_code: result.user_code.clone(),
        label,
    });
    Ok(EnrollmentView {
        user_code: result.user_code,
        fingerprint: result.fingerprint,
        expires_in: result.expires_in,
    })
}

pub(crate) async fn redeem_enrollment(
    app: &ServiceContext,
    state: &CloudBridgeState,
    expected_subject: Option<&str>,
) -> Result<RedeemOutcome, String> {
    let pending = state
        .inner
        .lock()
        .map_err(|e| e.to_string())?
        .pending
        .clone()
        .ok_or_else(|| "No Cloud Console enrollment is pending.".to_string())?;
    let response = state
        .client
        .post(format!(
            "{}/api/v1/auraterm/console/enrollments/token",
            pending.base_url
        ))
        .json(&json!({"device_code": pending.device_code, "pkce_verifier": pending.pkce_verifier}))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    match response.status().as_u16() {
        428 => {
            return Ok(RedeemOutcome {
                status: "pending".into(),
            })
        }
        403 => {
            state.inner.lock().map_err(|e| e.to_string())?.pending = None;
            return Ok(RedeemOutcome {
                status: "denied".into(),
            });
        }
        410 => {
            state.inner.lock().map_err(|e| e.to_string())?.pending = None;
            return Ok(RedeemOutcome {
                status: "expired".into(),
            });
        }
        _ => {}
    }
    let result: RedeemResponse = json_response(response).await?;
    if let Some(expected) = expected_subject {
        if result.account_subject != expected {
            state.inner.lock().map_err(|e| e.to_string())?.pending = None;
            return Err("AuraXLab account mismatch while binding this device.".to_string());
        }
    }
    let authority_keys = result
        .authority_keys
        .into_iter()
        .map(|(kid, encoded)| {
            URL_SAFE_NO_PAD
                .decode(encoded)
                .map(|key| (kid, key))
                .map_err(|e| format!("Invalid authority verification key: {e}"))
        })
        .collect::<Result<HashMap<_, _>, _>>()?;
    let device = DeviceConfig {
        base_url: pending.base_url,
        account_subject: result.account_subject,
        identity_key: pending.identity_key,
        identity_public: pending.identity_public,
        credential: result.credential,
        device_id: result.device_id,
        key_version: result.key_version,
        label: pending.label,
        boot_id: Uuid::new_v4().to_string(),
        relay_connection: String::new(),
        authority_keys,
    };
    save_device_config(app, &device)?;
    let mut inner = state.inner.lock().map_err(|e| e.to_string())?;
    inner.device = Some(device);
    inner.pending = None;
    Ok(RedeemOutcome {
        status: "ok".into(),
    })
}

pub(crate) async fn connect(app: &ServiceContext, state: &CloudBridgeState) -> Result<(), String> {
    {
        let mut inner = state.inner.lock().map_err(|e| e.to_string())?;
        if inner.device.is_none() {
            return Err("Enroll this AuraTerm device first.".to_string());
        }
        inner.want_online = true;
    }
    connect_inner(
        state.client.clone(),
        Arc::clone(&state.inner),
        Arc::clone(&state.port),
        app.clone(),
    )
    .await?;
    ensure_supervisor(
        state.client.clone(),
        Arc::clone(&state.inner),
        Arc::clone(&state.port),
        app.clone(),
    );
    Ok(())
}

/// Restore the persisted device identity at startup and bring the bridge
/// online in the background. Missing/undecryptable config is not an error:
/// the bridge simply stays unenrolled.
pub(crate) fn restore(app: &ServiceContext, state: &CloudBridgeState) -> Result<bool, String> {
    let Some(device) = load_device_config(app).unwrap_or(None) else {
        return Ok(false);
    };
    {
        let mut inner = state.inner.lock().map_err(|e| e.to_string())?;
        if inner.device.is_some() {
            return Ok(true); // already restored
        }
        inner.device = Some(device);
        inner.want_online = false;
    }
    Ok(true)
}

fn legacy_device_config_allowed(origin: &str, credential: &str) -> bool {
    (origin.is_empty() || origin == auraxlab_origin()) && credential.starts_with("axdev_")
}

/// Stop local sharing before attempting server-side device revocation.
pub(crate) async fn unbind(app: &ServiceContext, state: &CloudBridgeState) -> Result<(), String> {
    let (device, shares) = {
        let mut inner = state.inner.lock().map_err(|e| e.to_string())?;
        inner.want_online = false;
        inner.pending = None;
        inner.transport = None;
        inner.sharing_changed.send_replace(());
        (inner.device.take(), std::mem::take(&mut inner.shares))
    };
    for share in shares.into_values() {
        share.stop(state.port.as_ref());
    }
    if let Some(device) = &device {
        let _ = state
            .client
            .delete(format!(
                "{}/api/v1/auraterm/console/device",
                device.base_url
            ))
            .header("Authorization", format!("Bearer {}", device.credential))
            .send()
            .await;
    }
    delete_device_config(app)?;
    Ok(())
}

/// Stop all live sharing and relay traffic while retaining the enrolled
/// device identity for a later explicit resume.
pub(crate) async fn pause(state: &CloudBridgeState) -> Result<(), String> {
    let (device, shares) = {
        let mut inner = state.inner.lock().map_err(|e| e.to_string())?;
        inner.want_online = false;
        inner.sharing_changed.send_replace(());
        (inner.device.clone(), std::mem::take(&mut inner.shares))
    };
    // Cancel all local pumps before any network cleanup can block.
    let cloud_ids: Vec<_> = shares
        .into_values()
        .map(|share| share.stop(state.port.as_ref()))
        .collect();
    if let Some(device) = &device {
        for cloud_id in cloud_ids {
            let _ = remove_cloud_share(&state.client, device, &cloud_id).await;
        }
    }
    disconnect_transport(&state.client, &state.inner).await;
    Ok(())
}

/// Rotate the device credential and identity key. The *old* Ed25519 key
/// signs the rotation, so a leaked credential alone cannot rotate; the server
/// advances key_version and auth_epoch atomically, invalidating the old
/// material. The new encrypted config is written before returning.
pub async fn cloud_bridge_rotate_credential(
    app: ServiceContext,
    state: State<'_, CloudBridgeState>,
) -> Result<(), String> {
    let device = state
        .inner
        .lock()
        .map_err(|e| e.to_string())?
        .device
        .clone()
        .ok_or_else(|| "This AuraTerm device is not bound.".to_string())?;
    let bearer = format!("Bearer {}", device.credential);
    let challenge: ChallengeResponse = json_response(
        state
            .client
            .post(format!(
                "{}/api/v1/auraterm/console/connect-challenge",
                device.base_url
            ))
            .header("Authorization", &bearer)
            .json(&json!({}))
            .send()
            .await
            .map_err(|e| e.to_string())?,
    )
    .await?;
    let (new_seed, new_public) = ed25519_keypair();
    let context = format!(
        "auraxlab-console|rotate|{}|{}|{}",
        device.device_id,
        sha256_hex(&new_public),
        challenge.nonce
    );
    let proof = ed25519_sign_b64(&device.identity_key, &context)?;
    let result: RotateResponse = json_response(
        state
            .client
            .post(format!(
                "{}/api/v1/auraterm/console/rotate",
                device.base_url
            ))
            .header("Authorization", &bearer)
            .json(&json!({
                "nonce": challenge.nonce,
                "new_identity_public_key": new_public,
                "proof": proof,
            }))
            .send()
            .await
            .map_err(|e| e.to_string())?,
    )
    .await?;
    let mut rotated = device.clone();
    rotated.identity_key = new_seed;
    rotated.identity_public = new_public;
    rotated.credential = result.credential;
    rotated.key_version = result.key_version;
    save_device_config(&app, &rotated)?;
    state.inner.lock().map_err(|e| e.to_string())?.device = Some(rotated);
    Ok(())
}

pub(crate) async fn connect_inner(
    client: reqwest::Client,
    inner: Arc<Mutex<BridgeInner>>,
    port: Arc<dyn SharedSessionPort>,
    app: ServiceContext,
) -> Result<(), String> {
    // Single-flight: a second caller while a connect is in progress is a
    // no-op instead of racing for the relay connection.
    {
        let mut guard = inner.lock().map_err(|e| e.to_string())?;
        if guard.connecting {
            return Ok(());
        }
        if guard
            .device
            .as_ref()
            .is_some_and(|device| !device.relay_connection.is_empty())
        {
            return Ok(());
        }
        guard.connecting = true;
    }
    let result = connect_attempt(&client, &inner, &port, &app).await;
    if let Ok(mut guard) = inner.lock() {
        guard.connecting = false;
    }
    result
}

async fn connect_attempt(
    client: &reqwest::Client,
    inner: &Arc<Mutex<BridgeInner>>,
    port: &Arc<dyn SharedSessionPort>,
    app: &ServiceContext,
) -> Result<(), String> {
    let mut device = inner
        .lock()
        .map_err(|e| e.to_string())?
        .device
        .clone()
        .ok_or_else(|| "Enroll this AuraTerm device first.".to_string())?;
    let bearer = format!("Bearer {}", device.credential);
    let challenge: ChallengeResponse = json_response(
        client
            .post(format!(
                "{}/api/v1/auraterm/console/connect-challenge",
                device.base_url
            ))
            .header("Authorization", &bearer)
            .json(&json!({}))
            .send()
            .await
            .map_err(|e| e.to_string())?,
    )
    .await?;
    let context = format!(
        "auraxlab-console|connect-grant|{}|{}|{}|{}|relay:inmemory",
        device.device_id, device.boot_id, device.key_version, challenge.nonce
    );
    let proof = ed25519_sign_b64(&device.identity_key, &context)?;
    // A relay-connected agent sends no presence pings, so the Live Relay
    // capability summary also rides along with the connect grant.
    let relay_policy = inner
        .lock()
        .map_err(|e| e.to_string())
        .map(|guard| RelayPolicySummary::from_state(&guard.relay))?;
    let grant: GrantResponse = json_response(
        client
            .post(format!(
                "{}/api/v1/auraterm/console/connect-grant",
                device.base_url
            ))
            .header("Authorization", &bearer)
            .json(&json!({
                "boot_id": device.boot_id, "key_version": device.key_version,
                "nonce": challenge.nonce, "proof": proof,
                "relay_policy": relay_policy,
            }))
            .send()
            .await
            .map_err(|e| e.to_string())?,
    )
    .await?;
    let relay_url = grant.relay_url.clone().unwrap_or_default();
    if relay_url.starts_with("ws://") || relay_url.starts_with("wss://") {
        connect_websocket(client, inner, port, app, device, &grant, &relay_url).await?;
    } else {
        let relay: RelayConnectResponse = json_response(
            client
                .post(format!(
                    "{}/console-relay/v1/agent/connect",
                    device.base_url
                ))
                .json(&json!({"relay_grant": grant.relay_grant, "boot_id": device.boot_id}))
                .send()
                .await
                .map_err(|e| e.to_string())?,
        )
        .await?;
        device.relay_connection = relay.connection_id;
        {
            let mut guard = inner.lock().map_err(|e| e.to_string())?;
            guard.device = Some(device.clone());
            guard.install_transport(AgentTransport::Http {
                base_url: device.base_url.clone(),
                connection: device.relay_connection.clone(),
            });
        }
        spawn_control_pump(
            client.clone(),
            Arc::clone(inner),
            Arc::clone(port),
            app.clone(),
            device.clone(),
            heartbeat_period(&grant),
        );
    }
    let _ = app.emit("cloud-bridge-connected", ());
    Ok(())
}

async fn connect_websocket(
    client: &reqwest::Client,
    inner: &Arc<Mutex<BridgeInner>>,
    port: &Arc<dyn SharedSessionPort>,
    app: &ServiceContext,
    mut device: DeviceConfig,
    grant: &GrantResponse,
    relay_url: &str,
) -> Result<(), String> {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;

    let (mut socket, _) = tokio_tungstenite::connect_async(relay_url)
        .await
        .map_err(|e| format!("relay websocket connect failed: {e}"))?;
    socket
        .send(Message::Text(
            json!({"kind": "AUTH", "relay_grant": grant.relay_grant,
                   "boot_id": device.boot_id})
            .to_string(),
        ))
        .await
        .map_err(|e| format!("relay AUTH send failed: {e}"))?;
    let reply = tokio::time::timeout(std::time::Duration::from_secs(10), socket.next())
        .await
        .map_err(|_| "relay AUTH timed out".to_string())?
        .ok_or_else(|| "relay closed during AUTH".to_string())?
        .map_err(|e| format!("relay AUTH failed: {e}"))?;
    let Message::Text(text) = reply else {
        return Err("unexpected relay AUTH reply".into());
    };
    let reply: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    if reply.get("kind").and_then(|v| v.as_str()) != Some("AUTH_OK") {
        return Err(format!(
            "relay refused the agent: {}",
            reply
                .get("error")
                .and_then(|v| v.as_str())
                .unwrap_or("AUTH_FAILED")
        ));
    }
    device.relay_connection = reply
        .get("connection_id")
        .and_then(|v| v.as_str())
        .unwrap_or("ws")
        .to_string();
    let (outbound_tx, outbound_rx) = tokio::sync::mpsc::channel(64);
    {
        let mut guard = inner.lock().map_err(|e| e.to_string())?;
        guard.device = Some(device.clone());
        guard.install_transport(AgentTransport::Ws {
            outbound: outbound_tx,
        });
    }
    spawn_ws_pumps(
        client.clone(),
        Arc::clone(inner),
        Arc::clone(port),
        app.clone(),
        device,
        socket,
        outbound_rx,
        heartbeat_period(grant),
    );
    Ok(())
}

/// Deliberately drop the relay connection for idle mode. Clearing the
/// transport closes the websocket writer channel (the writer then closes
/// the socket) and makes the HTTP pump exit at its next tick; an HTTP relay
/// connection is also deleted server-side so presence drops immediately.
async fn disconnect_transport(client: &reqwest::Client, inner: &Arc<Mutex<BridgeInner>>) {
    let transport = {
        let Ok(mut guard) = inner.lock() else { return };
        if let Some(device) = guard.device.as_mut() {
            device.relay_connection.clear();
        }
        guard.transport.take()
    };
    if let Some(AgentTransport::Http {
        base_url,
        connection,
    }) = transport
    {
        let _ = client
            .delete(format!("{base_url}/console-relay/v1/agent/{connection}"))
            .send()
            .await;
    }
}

#[derive(Deserialize)]
struct PresencePingResponse {
    #[serde(default)]
    ping_interval: Option<u64>,
}

/// Idle-mode liveness: one authenticated POST carrying only the Live Relay
/// capability summary. The server stages liveness in Redis with a short TTL
/// (no relay connection exists) and persists the summary when it changed.
async fn idle_presence_ping(
    client: &reqwest::Client,
    inner: &Arc<Mutex<BridgeInner>>,
) -> Result<Option<u64>, String> {
    let (device, relay_policy) = {
        let guard = inner.lock().map_err(|e| e.to_string())?;
        let device = guard
            .device
            .clone()
            .ok_or_else(|| "device is not enrolled".to_string())?;
        (device, RelayPolicySummary::from_state(&guard.relay))
    };
    let response = client
        .post(format!(
            "{}/api/v1/auraterm/console/presence",
            device.base_url
        ))
        .header("Authorization", format!("Bearer {}", device.credential))
        .json(&json!({"relay_policy": relay_policy}))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("presence ping rejected: {}", response.status()));
    }
    let body: PresencePingResponse = response.json().await.unwrap_or(PresencePingResponse {
        ping_interval: None,
    });
    Ok(body.ping_interval)
}

/// Keep the agent reachable. With at least one share the relay connection
/// is held up (exponential backoff on failures); with none it is dropped
/// after a grace period and the agent downgrades to lightweight presence
/// pings — no data plane, just liveness. One supervisor per app.
pub(crate) fn ensure_supervisor(
    client: reqwest::Client,
    inner: Arc<Mutex<BridgeInner>>,
    port: Arc<dyn SharedSessionPort>,
    app: ServiceContext,
) {
    {
        let Ok(mut guard) = inner.lock() else { return };
        if guard.supervisor_running {
            return;
        }
        guard.supervisor_running = true;
    }
    crate::runtime().spawn(async move {
        let mut failures: u32 = 0;
        let mut ping_interval = IDLE_PING_INTERVAL_SECS;
        let mut next_ping = std::time::Instant::now();
        let mut idle_connected_since: Option<std::time::Instant> = None;
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            let Some((want_online, has_shares, connected)) = inner.lock().ok().map(|guard| {
                (
                    guard.want_online && guard.device.is_some(),
                    guard.has_cloud_sessions(),
                    guard
                        .device
                        .as_ref()
                        .is_some_and(|device| !device.relay_connection.is_empty()),
                )
            }) else {
                continue;
            };
            if !want_online {
                failures = 0;
                idle_connected_since = None;
                continue;
            }
            if has_shares {
                idle_connected_since = None;
                if connected {
                    failures = 0;
                    continue;
                }
                match connect_inner(
                    client.clone(),
                    Arc::clone(&inner),
                    Arc::clone(&port),
                    app.clone(),
                )
                .await
                {
                    Ok(()) => failures = 0,
                    Err(_) => {
                        failures = failures.saturating_add(1);
                        let backoff = 2_u64.saturating_pow(failures.min(5)).min(60);
                        tokio::time::sleep(std::time::Duration::from_secs(backoff)).await;
                    }
                }
                continue;
            }
            failures = 0;
            if connected {
                let since = *idle_connected_since.get_or_insert_with(std::time::Instant::now);
                if since.elapsed().as_secs() >= IDLE_DOWNGRADE_GRACE_SECS {
                    disconnect_transport(&client, &inner).await;
                    idle_connected_since = None;
                    next_ping = std::time::Instant::now();
                }
                continue;
            }
            idle_connected_since = None;
            if std::time::Instant::now() >= next_ping {
                next_ping =
                    std::time::Instant::now() + std::time::Duration::from_secs(ping_interval);
                if let Ok(Some(interval)) = idle_presence_ping(&client, &inner).await {
                    ping_interval = interval.clamp(10, 300);
                }
            }
        }
    });
}

/// Handle one relay->agent frame. Shared by the HTTP polling pump and the
/// websocket reader so both transports keep identical semantics.
async fn process_inbound_frame(
    client: &reqwest::Client,
    inner: &Arc<Mutex<BridgeInner>>,
    port: &Arc<dyn SharedSessionPort>,
    app: &ServiceContext,
    device: &DeviceConfig,
    frame: serde_json::Value,
) {
    // Remote Assist frames (ASSIST_INIT / PAKE_* and anything addressed to
    // the assist session) are owned by the host module.
    if crate::assist_host::handle_frame(client, inner, port, app, &frame).await {
        return;
    }
    if crate::relay_provider::handle_frame(client, inner, port, app, &frame).await {
        return;
    }
    let kind = frame.get("kind").and_then(|value| value.as_str());
    if kind == Some("E2EE_INIT") {
        let Some(cloud_id) = frame.get("session_id").and_then(|v| v.as_str()) else {
            return;
        };
        let Some(connection_id) = frame.get("connection_id").and_then(|v| v.as_str()) else {
            return;
        };
        let Some(peer_public) = frame.get("peer_public_key").and_then(|v| v.as_str()) else {
            return;
        };
        // The relay routes this key; only the control plane may vouch for
        // it. An unsigned or substituted key never gets a handshake, and the
        // role comes from the signed claims rather than the frame.
        let Ok(authorized) = crate::peer_key_auth::verify_e2ee_init(
            &device.authority_keys,
            &device.device_id,
            &frame,
            crate::peer_key_auth::unix_now(),
        ) else {
            return;
        };
        let role = authorized.role;
        let Ok((peer, agent_public)) = derive_peer_cipher(cloud_id, connection_id, peer_public)
        else {
            return;
        };
        // Resolve the ring WITHOUT registering the peer yet: the moment the
        // peer is in `share.peers` the output pump starts encrypting live
        // terminal output to it, racing the plaintext E2EE_READY below. On a
        // busy session the encrypted frame wins, and the browser (which has
        // no key until READY) treats it as a dead connection. Register the
        // peer only after READY + snapshot are on the wire.
        let ring = inner.lock().ok().and_then(|guard| {
            guard.shares.iter().find_map(|(local, share)| {
                (share.cloud_session_id == cloud_id)
                    .then(|| (Arc::clone(&share.ring), guard.terminal_size(local)))
            })
        });
        let Some((ring, (cols, rows))) = ring else {
            return;
        };
        let Ok(proof) = ed25519_sign_b64(
            &device.identity_key,
            &e2ee_context(
                &device.device_id,
                cloud_id,
                connection_id,
                peer_public,
                &agent_public,
            ),
        ) else {
            return;
        };
        if send_frame(
            client,
            inner,
            cloud_id,
            json!({
                "kind": "E2EE_READY", "connection_id": connection_id,
                "agent_public_key": agent_public, "proof": proof,
            }),
        )
        .await
        .is_err()
        {
            return;
        }
        let (seq, bytes) = ring.lock().map(|r| r.e2ee_snapshot()).unwrap_or_default();
        let snapshot = json!({"kind": "TERMINAL_SNAPSHOT",
            "snapshot_seq": seq, "cols": cols, "rows": rows,
            "data_hex": encode_hex(&bytes)});
        if send_e2ee_frame(client, inner, cloud_id, connection_id, &peer, &snapshot)
            .await
            .is_err()
        {
            return;
        }
        if let Ok(mut guard) = inner.lock() {
            for share in guard.shares.values_mut() {
                if share.cloud_session_id != cloud_id {
                    continue;
                }
                share.detach_controller(connection_id);
                share.peers.insert(connection_id.to_string(), peer.clone());
                share
                    .peer_roles
                    .insert(connection_id.to_string(), role.clone());
            }
        }
        let _ = app.emit("cloud-bridge-peers-changed", ());
        return;
    }
    if kind == Some("E2EE_CLOSE") {
        if let Some(connection_id) = frame.get("connection_id").and_then(|v| v.as_str()) {
            let mut changed = false;
            if let Ok(mut guard) = inner.lock() {
                for share in guard.shares.values_mut() {
                    changed |= share.peers.remove(connection_id).is_some();
                    share.peer_roles.remove(connection_id);
                    share.detach_controller(connection_id);
                }
            }
            if changed {
                let _ = app.emit("cloud-bridge-peers-changed", ());
            }
        }
        return;
    }
    if kind == Some("E2EE_FRAME") {
        let Some(cloud_id) = frame
            .get("session_id")
            .and_then(|v| v.as_str())
            .map(str::to_string)
        else {
            return;
        };
        let Some(connection_id) = frame
            .get("connection_id")
            .and_then(|v| v.as_str())
            .map(str::to_string)
        else {
            return;
        };
        let peer = inner.lock().ok().and_then(|guard| {
            guard
                .shares
                .values()
                .find(|share| share.cloud_session_id == cloud_id)
                .and_then(|share| share.peers.get(&connection_id).cloned())
        });
        let Some(peer) = peer else {
            return;
        };
        let Ok(decrypted) = peer.decrypt(&cloud_id, &connection_id, DIRECTION_BROWSER, &frame)
        else {
            return;
        };
        // Routing belongs to the authenticated envelope. Older browsers
        // omitted the inner ID. Never dispatch another command from a viewer.
        if decrypted["kind"] != "INPUT"
            || decrypted
                .get("session_id")
                .is_some_and(|id| id != &cloud_id)
        {
            return;
        }
        let validated = inner.lock().ok().and_then(|mut guard| {
            if !guard.allow_remote_send {
                return None;
            }
            let (local_id, share) = guard
                .shares
                .iter_mut()
                .find(|(_, s)| s.cloud_session_id == cloud_id)?;
            let approval = share.console_approval.as_ref()?;
            if approval.connection != connection_id
                || share.peer_roles.get(&connection_id)?.as_str() != "controller"
                || !Arc::ptr_eq(&share.peers.get(&connection_id)?.send_lock, &peer.send_lock)
            {
                return None;
            }
            let approval = Arc::downgrade(approval);
            let input = verify_input_frame(share, device, &decrypted).ok()?;
            Some((local_id.clone(), share.protocol, approval, input))
        });
        if let Some((local_id, protocol, approval, (bytes, fence, input_seq))) = validated {
            let byte_count = bytes.len();
            if port
                .write_console_tx(protocol, &local_id, &approval, &bytes)
                .await
                .is_ok()
            {
                let _ = app.emit(
                    "cloud-bridge-remote-tx",
                    RemoteTxEvent {
                        local_session_id: local_id,
                        byte_count,
                        fence,
                    },
                );
                let ack = json!({
                    "kind": "INPUT_ACK", "input_seq": input_seq,
                    "fence": fence, "byte_count": byte_count
                });
                let _ =
                    send_e2ee_frame(client, inner, &cloud_id, &connection_id, &peer, &ack).await;
            }
        }
        return;
    }
    if kind != Some("SESSION_UNSHARE") {
        return;
    }
    let Some(cloud_id) = frame.get("session_id").and_then(|value| value.as_str()) else {
        return;
    };
    let removed = if let Ok(mut guard) = inner.lock() {
        let local_id = guard.shares.iter().find_map(|(local_id, share)| {
            (share.cloud_session_id == cloud_id).then(|| local_id.clone())
        });
        local_id.and_then(|local_id| {
            guard.sharing_changed.send_replace(());
            guard.shares.remove(&local_id)
        })
    } else {
        None
    };
    if let Some(share) = removed {
        share.stop(port.as_ref());
        let _ = app.emit("cloud-bridge-peers-changed", ());
    }
}

/// Clear the connection-level state when a transport ends, so the status
/// pill flips to reconnecting and the supervisor dials again.
fn mark_disconnected(inner: &Arc<Mutex<BridgeInner>>, relay_connection: &str) {
    if let Ok(mut guard) = inner.lock() {
        if guard
            .device
            .as_ref()
            .is_some_and(|configured| configured.relay_connection == relay_connection)
        {
            if let Some(configured) = guard.device.as_mut() {
                configured.relay_connection.clear();
            }
            guard.transport = None;
        }
    }
}

fn spawn_control_pump(
    client: reqwest::Client,
    inner: Arc<Mutex<BridgeInner>>,
    port: Arc<dyn SharedSessionPort>,
    app: ServiceContext,
    device: DeviceConfig,
    heartbeat_every: std::time::Duration,
) {
    // Inbound frames arrive via a long poll: the server holds each GET open
    // (up to LONG_POLL_WAIT) and returns the moment a frame lands, so an
    // idle agent costs ~2 requests/minute while a browser's E2EE handshake
    // is still picked up sub-second. The server hold is the loop's only
    // pacing. Terminal output (RX) is pushed by the output pump and never
    // waits on this loop.
    const LONG_POLL_WAIT: std::time::Duration = std::time::Duration::from_secs(25);
    crate::runtime().spawn(async move {
        let mut last_heartbeat_at = std::time::Instant::now();
        loop {
            let current = inner
                .lock()
                .ok()
                .and_then(|guard| guard.device.as_ref().map(|d| d.relay_connection.clone()));
            if current.as_deref() != Some(device.relay_connection.as_str()) {
                break; // deliberately downgraded to idle, or replaced
            }
            let response = match client
                .get(format!(
                    "{}/console-relay/v1/agent/{}/frames?wait={}",
                    device.base_url,
                    device.relay_connection,
                    LONG_POLL_WAIT.as_secs()
                ))
                .timeout(LONG_POLL_WAIT + std::time::Duration::from_secs(15))
                .send()
                .await
            {
                Ok(response) if response.status().is_success() => response,
                _ => break,
            };
            let frames: RelayFramesResponse = match response.json().await {
                Ok(frames) => frames,
                Err(_) => break,
            };
            for frame in frames.frames {
                process_inbound_frame(&client, &inner, &port, &app, &device, frame).await;
            }
            if last_heartbeat_at.elapsed() >= heartbeat_every {
                let heartbeat = client
                    .post(format!(
                        "{}/console-relay/v1/agent/{}/heartbeat",
                        device.base_url, device.relay_connection
                    ))
                    .json(&json!({}))
                    .send()
                    .await;
                if !heartbeat.is_ok_and(|response| response.status().is_success()) {
                    break;
                }
                last_heartbeat_at = std::time::Instant::now();
            }
        }
        mark_disconnected(&inner, &device.relay_connection);
    });
}

/// Websocket transport: one writer task (channel -> sink, plus heartbeats)
/// and one reader task feeding `process_inbound_frame`.
#[allow(clippy::too_many_arguments)]
fn spawn_ws_pumps(
    client: reqwest::Client,
    inner: Arc<Mutex<BridgeInner>>,
    port: Arc<dyn SharedSessionPort>,
    app: ServiceContext,
    device: DeviceConfig,
    socket: tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    mut outbound_rx: tokio::sync::mpsc::Receiver<serde_json::Value>,
    heartbeat_every: std::time::Duration,
) {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;

    let (mut sink, mut stream) = socket.split();
    let writer_connection = device.relay_connection.clone();
    let writer_inner = Arc::clone(&inner);
    crate::runtime().spawn(async move {
        let mut heartbeat = tokio::time::interval(heartbeat_every);
        loop {
            tokio::select! {
                envelope = outbound_rx.recv() => {
                    let Some(envelope) = envelope else { break };
                    let Ok(text) = serde_json::to_string(&envelope) else { continue };
                    if sink.send(Message::Text(text)).await.is_err() {
                        break;
                    }
                }
                _ = heartbeat.tick() => {
                    let ping = serde_json::json!({"kind": "HEARTBEAT"}).to_string();
                    if sink.send(Message::Text(ping)).await.is_err() {
                        break;
                    }
                }
            }
        }
        let _ = sink.close().await;
        mark_disconnected(&writer_inner, &writer_connection);
    });

    crate::runtime().spawn(async move {
        while let Some(message) = stream.next().await {
            let Ok(message) = message else { break };
            let Message::Text(text) = message else {
                continue;
            };
            let Ok(frame) = serde_json::from_str::<serde_json::Value>(&text) else {
                continue;
            };
            if frame.get("kind").and_then(|v| v.as_str()) == Some("HEARTBEAT_ACK") {
                continue;
            }
            process_inbound_frame(&client, &inner, &port, &app, &device, frame).await;
        }
        mark_disconnected(&inner, &device.relay_connection);
    });
}

#[allow(clippy::too_many_arguments)]
#[crate::command]
pub async fn cloud_bridge_share_session(
    app: ServiceContext,
    state: State<'_, CloudBridgeState>,
    local_session_id: String,
    protocol: SessionProtocol,
    label: String,
    tx_policy: TxPolicy,
    tx_expires_in_seconds: Option<u64>,
    rx_ring_bytes: Option<usize>,
) -> Result<ShareView, String> {
    if !state.port.contains(protocol, &local_session_id).await {
        return Err(format!("{:?} session is not connected.", protocol));
    }
    // Global "Allow Remote Send" gate: while it is off every new share is
    // clamped to view-only, so the server and console UI reflect the same
    // policy the INPUT path enforces locally.
    let tx_policy = if state
        .inner
        .lock()
        .map_err(|e| e.to_string())?
        .allow_remote_send
    {
        tx_policy
    } else {
        TxPolicy::ReadOnly
    };
    let tx_expires_at = match tx_policy {
        TxPolicy::Temporary => {
            let seconds = tx_expires_in_seconds.unwrap_or(900).clamp(1, 86_400);
            Some(std::time::SystemTime::now() + std::time::Duration::from_secs(seconds))
        }
        _ => None,
    };
    let policy = SessionPolicy {
        tx: tx_policy.clone(),
        tx_expires_at,
        rx_ring_bytes: rx_ring_bytes
            .unwrap_or(DEFAULT_RX_RING_BYTES)
            .clamp(4096, MAX_RX_RING_BYTES),
    };
    let allow_tx = policy.allows_tx(std::time::SystemTime::now());
    let device = {
        let mut inner = state.inner.lock().map_err(|e| e.to_string())?;
        let device = inner
            .device
            .clone()
            .ok_or_else(|| "Enroll this AuraTerm device first.".to_string())?;
        inner.want_online = true;
        device
    };
    // Idle mode holds no relay connection; sharing dials on demand.
    if device.relay_connection.is_empty() {
        connect_inner(
            state.client.clone(),
            Arc::clone(&state.inner),
            Arc::clone(&state.port),
            app.clone(),
        )
        .await?;
        ensure_supervisor(
            state.client.clone(),
            Arc::clone(&state.inner),
            Arc::clone(&state.port),
            app,
        );
        let connected = state
            .inner
            .lock()
            .map_err(|e| e.to_string())?
            .device
            .as_ref()
            .is_some_and(|d| !d.relay_connection.is_empty());
        if !connected {
            return Err("Cloud Console connection failed.".into());
        }
    }
    if state
        .inner
        .lock()
        .map_err(|e| e.to_string())?
        .shares
        .contains_key(&local_session_id)
    {
        return Err("This session is already shared.".into());
    }
    let response = state
        .client
        .post(format!(
            "{}/api/v1/auraterm/console/shared-sessions",
            device.base_url
        ))
        .header("Authorization", format!("Bearer {}", device.credential))
        .json(&json!({
            "protocol_version": 1,
            "capabilities": if allow_tx {
                vec!["snapshot_v1", "tx_v1", "e2ee_v1", "multi_viewer_v1"]
            } else {
                vec!["snapshot_v1", "e2ee_v1", "multi_viewer_v1"]
            },
            "tx_allowed": allow_tx,
            "source_protocol": protocol,
            "share_label": label.clone(),
            "tx_policy": tx_policy.clone(),
            "tx_expires_at": system_time_seconds(policy.tx_expires_at),
        }))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let shared: ShareResponse = json_response(response).await?;
    // Another share, pause or device change can win while the POST is in flight.
    // Never overwrite a live subscription or leave a new pump after a pause.
    let rejected = {
        let mut inner = state.inner.lock().map_err(|e| e.to_string())?;
        if !inner.want_online
            || inner
                .device
                .as_ref()
                .is_none_or(|current| current.device_id != device.device_id)
        {
            Some("Cloud Console device changed or paused.")
        } else if let std::collections::hash_map::Entry::Vacant(slot) =
            inner.shares.entry(local_session_id.clone())
        {
            slot.insert(start_share(
                &state,
                &local_session_id,
                shared.session_id.clone(),
                label.clone(),
                protocol,
                policy.clone(),
            ));
            inner.sharing_changed.send_replace(());
            None
        } else {
            Some("This session is already shared.")
        }
    };
    if let Some(reason) = rejected {
        let _ = remove_cloud_share(&state.client, &device, &shared.session_id).await;
        return Err(reason.into());
    }
    Ok(ShareView {
        local_session_id,
        cloud_session_id: shared.session_id,
        label,
        protocol,
        tx_policy: policy.tx,
        tx_expires_at: system_time_seconds(policy.tx_expires_at),
        tx_allowed: allow_tx,
        viewer_count: 0,
        controller_attached: false,
        console_viewer_count: 0,
        console_controller_count: 0,
    })
}

// Called under the bridge lock. The pump can only see the fully installed share.
fn start_share(
    state: &CloudBridgeState,
    local_session_id: &str,
    cloud_session_id: String,
    label: String,
    protocol: SessionProtocol,
    policy: SessionPolicy,
) -> SharedSession {
    let ring = Arc::new(Mutex::new(RxRing::new(policy.rx_ring_bytes)));
    let output_notify = Arc::new(tokio::sync::Notify::new());
    let callback_ring = Arc::clone(&ring);
    let callback_notify = Arc::clone(&output_notify);
    let subscription = state.port.subscribe_rx(
        local_session_id,
        Box::new(move |event| {
            if let TerminalEvent::Output(bytes) = event {
                if let Ok(mut ring) = callback_ring.lock() {
                    ring.push(bytes.clone());
                }
                callback_notify.notify_one();
            }
        }),
    );
    SharedSession {
        cloud_session_id,
        label,
        protocol,
        subscription,
        policy,
        output_reset: spawn_output_pump(
            state,
            local_session_id.to_owned(),
            Arc::clone(&ring),
            output_notify,
        ),
        ring,
        peers: HashMap::new(),
        peer_roles: HashMap::new(),
        console_approval: None,
        last_fence: 0,
        last_input_seq: 0,
    }
}

pub(crate) fn system_time_seconds(value: Option<std::time::SystemTime>) -> Option<u64> {
    value.and_then(|time| {
        time.duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|d| d.as_secs())
    })
}

pub(crate) fn encode_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(crate) fn e2ee_context(
    device_id: &str,
    session_id: &str,
    connection_id: &str,
    peer_public_key: &str,
    agent_public_key: &str,
) -> String {
    format!(
        "auraxlab-console|e2ee-v1|{device_id}|{session_id}|{connection_id}|{}|{}",
        sha256_hex(peer_public_key),
        sha256_hex(agent_public_key)
    )
}

pub(crate) fn derive_peer_cipher(
    session_id: &str,
    connection_id: &str,
    peer_public_key: &str,
) -> Result<(PeerCipher, String), String> {
    let peer_bytes = URL_SAFE_NO_PAD
        .decode(peer_public_key)
        .map_err(|_| "invalid browser E2EE public key".to_string())?;
    let peer = PublicKey::from_sec1_bytes(&peer_bytes)
        .map_err(|_| "invalid browser E2EE public key".to_string())?;
    let secret = EphemeralSecret::random(&mut rand::rngs::OsRng);
    let agent_public = secret.public_key();
    let shared = secret.diffie_hellman(&peer);
    let mut key = [0_u8; 32];
    let info = format!("auraxlab-console|e2ee-v1|{session_id}|{connection_id}");
    Hkdf::<Sha256>::new(Some(&[0_u8; 32]), shared.raw_secret_bytes())
        .expand(info.as_bytes(), &mut key)
        .map_err(|_| "could not derive E2EE key".to_string())?;
    Ok((
        PeerCipher::new(key),
        URL_SAFE_NO_PAD.encode(agent_public.to_encoded_point(false).as_bytes()),
    ))
}

pub(crate) async fn send_e2ee_frame(
    client: &reqwest::Client,
    inner: &Arc<Mutex<BridgeInner>>,
    session_id: &str,
    connection_id: &str,
    peer: &PeerCipher,
    frame: &serde_json::Value,
) -> Result<(), String> {
    let transport = current_transport(inner)?;
    send_encrypted(client, &transport, session_id, connection_id, peer, frame).await
}

async fn send_encrypted(
    client: &reqwest::Client,
    transport: &AgentTransport,
    session_id: &str,
    connection_id: &str,
    peer: &PeerCipher,
    frame: &serde_json::Value,
) -> Result<(), String> {
    let _guard = peer.send_lock.lock().await;
    let envelope = peer.encrypt(session_id, connection_id, DIRECTION_AGENT, frame)?;
    send_via(client, transport, session_id, envelope).await
}

fn spawn_output_pump(
    state: &CloudBridgeState,
    local_session_id: String,
    ring: Arc<Mutex<RxRing>>,
    notify: Arc<tokio::sync::Notify>,
) -> tokio::sync::watch::Sender<()> {
    let client = state.client.clone();
    let inner = Arc::downgrade(&state.inner);
    let (reset, mut changes) = tokio::sync::watch::channel(());
    crate::runtime().spawn(async move {
        let mut snapshot = false;
        loop {
            let next = {
                let Ok(ring) = ring.lock() else { return };
                if snapshot
                    || ring
                        .chunks
                        .front()
                        .is_some_and(|(seq, _)| *seq > ring.delivered_seq + 1)
                {
                    let (seq, bytes) = ring.e2ee_snapshot();
                    Some((seq, bytes.into(), true))
                } else {
                    ring.chunks
                        .iter()
                        .find(|(seq, _)| *seq > ring.delivered_seq)
                        .map(|(seq, bytes)| (*seq, bytes.clone(), false))
                }
            };
            let Some((seq, bytes, full)) = next else {
                tokio::select! {
                    changed = changes.changed() => {
                        if changed.is_err() { return; }
                        snapshot = true;
                    }
                    _ = notify.notified() => {}
                }
                continue;
            };
            // Capture transport and share identity together. A stale iteration
            // cannot send old output on a new connection or a reused pane id.
            let Some((cloud_id, peers, transport, size)) = inner.upgrade().and_then(|owner| {
                let guard = owner.lock().ok()?;
                let share = guard.shares.get(&local_session_id)?;
                Arc::ptr_eq(&ring, &share.ring).then(|| {
                    (
                        share.cloud_session_id.clone(),
                        share.peers.clone(),
                        guard.transport.clone(),
                        guard.terminal_size(&local_session_id),
                    )
                })
            }) else {
                return;
            };
            let send = async {
                if let Some(transport) = transport.filter(|_| !peers.is_empty()) {
                    let frame = if full {
                        json!({"kind": "TERMINAL_SNAPSHOT", "snapshot_seq": seq,
                                   "cols": size.0, "rows": size.1, "data_hex": encode_hex(&bytes)})
                    } else {
                        json!({"kind": "OUTPUT", "output_seq": seq, "data_hex": encode_hex(&bytes)})
                    };
                    for (id, peer) in peers {
                        let _ = send_encrypted(&client, &transport, &cloud_id, &id, &peer, &frame)
                            .await;
                    }
                }
            };
            tokio::select! {
                biased;
                changed = changes.changed() => {
                    if changed.is_err() { return; }
                    snapshot = true;
                }
                _ = send => {
                    snapshot = false;
                    if let Ok(mut ring) = ring.lock() {
                        ring.delivered_seq = seq;
                    }
                }
            }
        }
    });
    reset
}

pub(crate) async fn send_frame(
    client: &reqwest::Client,
    inner: &Arc<Mutex<BridgeInner>>,
    session_id: &str,
    frame: serde_json::Value,
) -> Result<(), String> {
    let transport = current_transport(inner)?;
    send_via(client, &transport, session_id, frame).await
}

fn current_transport(inner: &Mutex<BridgeInner>) -> Result<AgentTransport, String> {
    inner
        .lock()
        .map_err(|e| e.to_string())?
        .transport
        .clone()
        .ok_or_else(|| "relay is not connected".to_string())
}

async fn send_via(
    client: &reqwest::Client,
    transport: &AgentTransport,
    session_id: &str,
    frame: serde_json::Value,
) -> Result<(), String> {
    match transport {
        AgentTransport::Http {
            base_url,
            connection,
        } => {
            let response = client
                .post(format!(
                    "{base_url}/console-relay/v1/agent/{connection}/frames"
                ))
                .json(&json!({"session_id": session_id, "frame": frame}))
                .send()
                .await
                .map_err(|e| e.to_string())?;
            if response.status().is_success() {
                Ok(())
            } else {
                Err(format!("Relay rejected RX frame: {}", response.status()))
            }
        }
        AgentTransport::Ws { outbound } => outbound
            .send(json!({"session_id": session_id, "frame": frame}))
            .await
            .map_err(|_| "relay websocket writer is closed".to_string()),
    }
}

#[crate::command]
pub async fn cloud_bridge_stop_share(
    state: State<'_, CloudBridgeState>,
    local_session_id: String,
) -> Result<(), String> {
    let (device, share) = {
        let mut inner = state.inner.lock().map_err(|e| e.to_string())?;
        let device = inner
            .device
            .clone()
            .ok_or_else(|| "Device is not enrolled.".to_string())?;
        let share = inner
            .shares
            .remove(&local_session_id)
            .ok_or_else(|| "Serial session is not shared.".to_string())?;
        inner.sharing_changed.send_replace(());
        (device, share)
    };
    let cloud_id = share.stop(state.port.as_ref());
    remove_cloud_share(&state.client, &device, &cloud_id).await
}

async fn remove_cloud_share(
    client: &reqwest::Client,
    device: &DeviceConfig,
    cloud_id: &str,
) -> Result<(), String> {
    let response = client
        .delete(format!(
            "{}/api/v1/auraterm/console/shared-sessions/{}",
            device.base_url, cloud_id
        ))
        .header("Authorization", format!("Bearer {}", device.credential))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if response.status().is_success() {
        Ok(())
    } else {
        Err(format!("Could not stop cloud share: {}", response.status()))
    }
}

/// The UI reports the fitted terminal grid of a local session. Cloud
/// Console viewers and Remote Assist guests get a RESIZE frame when it
/// changes, so they render the same cols/rows as the host instead of a
/// hard-coded 80x24.
pub async fn cloud_bridge_report_size(
    state: State<'_, CloudBridgeState>,
    local_session_id: String,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    if cols == 0 || rows == 0 {
        return Ok(());
    }
    let (changed, console_peers, assist_targets) = {
        let mut inner = state.inner.lock().map_err(|e| e.to_string())?;
        let previous = inner
            .terminal_sizes
            .insert(local_session_id.clone(), (cols, rows));
        let changed = previous != Some((cols, rows));
        let console_peers = inner
            .shares
            .get(&local_session_id)
            .map(|share| (share.cloud_session_id.clone(), share.peers.clone()))
            .filter(|_| changed);
        let assist_targets = inner
            .assist
            .as_ref()
            .filter(|assist| assist.local_session_id == local_session_id && changed)
            .map(|assist| (assist.assist_id.clone(), assist.active_ciphers()));
        (changed, console_peers, assist_targets)
    };
    if !changed {
        return Ok(());
    }
    let resize = json!({"kind": "RESIZE", "cols": cols, "rows": rows});
    if let Some((cloud_id, peers)) = console_peers {
        for (connection_id, peer) in &peers {
            let _ = send_e2ee_frame(
                &state.client,
                &state.inner,
                &cloud_id,
                connection_id,
                peer,
                &resize,
            )
            .await;
        }
    }
    if let Some((assist_id, guests)) = assist_targets {
        for (connection_id, cipher) in &guests {
            let _ = crate::assist_host::send_to_guest(
                &state.client,
                &state.inner,
                &assist_id,
                connection_id,
                cipher,
                &resize,
            )
            .await;
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod test_support {
    //! Seams for in-process host tests: a fake enrolled device and a relay
    //! transport whose outbound frames land in a channel instead of a socket.
    use super::*;

    pub(crate) fn install_fake_device(
        inner: &Arc<Mutex<BridgeInner>>,
        base_url: &str,
    ) -> tokio::sync::mpsc::Receiver<serde_json::Value> {
        let (tx, rx) = tokio::sync::mpsc::channel(256);
        let mut guard = inner.lock().unwrap();
        guard.device = Some(DeviceConfig {
            base_url: base_url.to_string(),
            account_subject: "acc_test".into(),
            identity_key: String::new(),
            identity_public: String::new(),
            credential: "axdev_test".into(),
            device_id: "device-test".into(),
            key_version: 1,
            label: "Test Host".into(),
            boot_id: "boot-test".into(),
            relay_connection: "conn-test".into(),
            authority_keys: crate::peer_key_auth::test_support::authority_keys(),
        });
        guard.install_transport(AgentTransport::Ws { outbound: tx });
        guard.want_online = true;
        rx
    }

    /// A live shared session backed by a fresh ring, for relay-provider
    /// admission tests. Returns the ring so tests can seed scrollback.
    pub(crate) fn install_fake_share(
        state: &CloudBridgeState,
        local_id: &str,
        cloud_id: &str,
        label: &str,
        tx: TxPolicy,
    ) -> Arc<Mutex<RxRing>> {
        let subscription = state.port.subscribe_rx(local_id, Box::new(|_| {}));
        let ring = Arc::new(Mutex::new(RxRing::new(DEFAULT_RX_RING_BYTES)));
        let mut guard = state.inner.lock().unwrap();
        guard.shares.insert(
            local_id.to_string(),
            SharedSession {
                cloud_session_id: cloud_id.into(),
                label: label.into(),
                protocol: SessionProtocol::Local,
                subscription,
                policy: SessionPolicy {
                    tx,
                    tx_expires_at: None,
                    rx_ring_bytes: DEFAULT_RX_RING_BYTES,
                },
                ring: Arc::clone(&ring),
                output_reset: tokio::sync::watch::Sender::default(),
                peers: HashMap::new(),
                peer_roles: HashMap::new(),
                console_approval: None,
                last_fence: 0,
                last_input_seq: 0,
            },
        );
        ring
    }
}

/// Mirror the persisted "Allow Remote Send" setting into the bridge. The
/// frontend pushes it on startup and on every toggle; until the first push
/// the bridge keeps its fail-closed default and drops all remote INPUT.
pub fn cloud_bridge_set_allow_remote_send(
    state: State<'_, CloudBridgeState>,
    allowed: bool,
) -> Result<(), String> {
    let mut guard = state.inner.lock().map_err(|e| e.to_string())?;
    guard.allow_remote_send = allowed;
    if !allowed {
        for share in guard.shares.values_mut() {
            share.console_approval = None;
        }
    }
    Ok(())
}

/// Called only by the local approval dialog, never by the remote dispatcher.
pub fn approve_console(
    state: State<'_, CloudBridgeState>,
    local_id: &str,
    connection: &str,
) -> Result<std::sync::Weak<ConsoleApproval>, String> {
    let mut guard = state.inner.lock().map_err(|e| e.to_string())?;
    let enabled = guard.allow_remote_send;
    let share = guard.shares.get_mut(local_id).ok_or("No active share")?;
    if !enabled || !share.policy.allows_tx(std::time::SystemTime::now()) {
        return Err("Remote input is disabled or expired".into());
    }
    if !share.peers.contains_key(connection)
        || share.peer_roles.get(connection).map(String::as_str) != Some("controller")
    {
        return Err("No matching browser controller on this pane".into());
    }
    let approval = Arc::new(ConsoleApproval {
        connection: connection.to_owned(),
    });
    let handle = Arc::downgrade(&approval);
    share.console_approval = Some(approval);
    Ok(handle)
}

/// Mirror the Live Relay open targets the frontend can enumerate (its
/// resolved shell, the serial ports it sees, its bookmarks) into the
/// bridge. This is the whitelist a remote open request is checked against:
/// a peer may only name an id that is already on this list.
pub fn cloud_bridge_set_relay_targets(
    state: State<'_, CloudBridgeState>,
    targets: Vec<crate::relay_provider::RelayOpenTarget>,
) -> Result<(), String> {
    let enrolled = {
        let mut guard = state.inner.lock().map_err(|e| e.to_string())?;
        guard.relay.targets = targets;
        guard.device.is_some()
    };
    if enrolled {
        let client = state.client.clone();
        let inner = Arc::clone(&state.inner);
        crate::runtime().spawn(async move {
            let _ = idle_presence_ping(&client, &inner).await;
        });
    }
    Ok(())
}

/// Mirror the persisted `liveRelay` settings block into the bridge. The
/// derived capability summary reaches the server with the next presence
/// ping or connect-grant; an enrolled device also reports it right away so
/// the server-side early-reject stays fresh while relay-connected.
#[crate::command]
pub fn cloud_bridge_set_relay_policy(
    state: State<'_, CloudBridgeState>,
    policy: crate::settings::LiveRelaySettings,
) -> Result<(), String> {
    let enrolled = {
        let mut guard = state.inner.lock().map_err(|e| e.to_string())?;
        guard.relay.policy = policy;
        guard.device.is_some()
    };
    if enrolled {
        let client = state.client.clone();
        let inner = Arc::clone(&state.inner);
        crate::runtime().spawn(async move {
            let _ = idle_presence_ping(&client, &inner).await;
        });
    }
    Ok(())
}

/// Derive display counts from one locked snapshot, never by subtracting a
/// separately fetched Relay status. Only admitted E2EE channels are counted.
fn share_status_view(local: &str, share: &SharedSession, allow_remote_send: bool) -> ShareView {
    // Preserve tx_allowed's per-share meaning: the client can downgrade
    // writable shares after the global gate is turned off.
    let tx_allowed = share.policy.allows_tx(std::time::SystemTime::now());
    let mut console_viewer_count = 0;
    let mut console_controller_count = 0;
    for id in share.peers.keys() {
        match share.peer_roles.get(id).map(String::as_str) {
            Some("relay_viewer") => {}
            Some("controller")
                if allow_remote_send
                    && tx_allowed
                    && share
                        .console_approval
                        .as_ref()
                        .is_some_and(|a| a.connection == *id) =>
            {
                console_controller_count += 1
            }
            Some("controller" | "shared_viewer" | "observer") => console_viewer_count += 1,
            _ => {}
        }
    }
    ShareView {
        local_session_id: local.into(),
        cloud_session_id: share.cloud_session_id.clone(),
        label: share.label.clone(),
        protocol: share.protocol,
        tx_policy: share.policy.tx.clone(),
        tx_expires_at: system_time_seconds(share.policy.tx_expires_at),
        tx_allowed,
        viewer_count: share.peers.len(),
        controller_attached: share.peer_roles.values().any(|role| role == "controller"),
        console_viewer_count,
        console_controller_count,
    }
}

/// Subscribe before reading the initial snapshot to avoid missing a change.
pub fn sharing_changes(state: State<'_, CloudBridgeState>) -> tokio::sync::watch::Receiver<()> {
    state
        .inner
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .sharing_changed
        .subscribe()
}

/// Session IDs only. The title bar never needs invite codes, tokens or peer details.
pub fn sharing_sessions(
    state: State<'_, CloudBridgeState>,
) -> Result<(Option<String>, Vec<String>), String> {
    let inner = state.inner.lock().map_err(|e| e.to_string())?;
    let mut shares = inner.shares.keys().cloned().collect::<Vec<_>>();
    shares.sort();
    Ok((
        inner.assist.as_ref().map(|a| a.local_session_id.clone()),
        shares,
    ))
}

#[crate::command]
pub fn cloud_bridge_status(state: State<'_, CloudBridgeState>) -> Result<BridgeStatus, String> {
    let inner = state.inner.lock().map_err(|e| e.to_string())?;
    let mut shares = inner
        .shares
        .iter()
        .map(|(local, share)| share_status_view(local, share, inner.allow_remote_send))
        .collect::<Vec<_>>();
    shares.sort_by(|a, b| a.local_session_id.cmp(&b.local_session_id));
    let connected = inner
        .device
        .as_ref()
        .is_some_and(|d| !d.relay_connection.is_empty());
    let has_shares = inner.has_cloud_sessions();
    Ok(BridgeStatus {
        enrolled: inner.device.is_some(),
        connected,
        reconnecting: inner.want_online && !connected && inner.device.is_some() && has_shares,
        standby: inner.want_online && !connected && inner.device.is_some() && !has_shares,
        pending_user_code: inner
            .pending
            .as_ref()
            .map(|pending| pending.user_code.clone()),
        device_id: inner.device.as_ref().map(|d| d.device_id.clone()),
        device_label: inner.device.as_ref().map(|d| d.label.clone()),
        account_subject: inner.device.as_ref().map(|d| d.account_subject.clone()),
        fingerprint: inner
            .device
            .as_ref()
            .map(|d| sha256_hex(&d.identity_public)),
        shares,
        assist: inner.assist.as_ref().map(|assist| assist.status_view()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_device_migration_only_accepts_official_scoped_credentials() {
        assert!(legacy_device_config_allowed("", "axdev_secret"));
        assert!(legacy_device_config_allowed(
            crate::account::AURAXLAB_ORIGIN,
            "axdev_secret"
        ));
        assert!(!legacy_device_config_allowed(
            "https://other.example",
            "axdev_secret"
        ));
        assert!(!legacy_device_config_allowed(
            crate::account::AURAXLAB_ORIGIN,
            "legacy-token"
        ));
    }

    fn authority_signing_key() -> ed25519_dalek::SigningKey {
        // Deterministic test authority key (fixed seed).
        ed25519_dalek::SigningKey::from_bytes(&[7_u8; 32])
    }

    fn fixture() -> (DeviceConfig, SharedSession) {
        let public = authority_signing_key().verifying_key().to_bytes().to_vec();
        let device = DeviceConfig {
            base_url: String::new(),
            account_subject: String::new(),
            identity_key: String::new(),
            identity_public: String::new(),
            credential: String::new(),
            device_id: "device-1".into(),
            key_version: 1,
            label: String::new(),
            boot_id: String::new(),
            relay_connection: String::new(),
            authority_keys: HashMap::from([("k1".into(), public)]),
        };
        let hub = crate::terminal_event_hub::TerminalEventHub::new();
        let share = SharedSession {
            cloud_session_id: "session-1".into(),
            label: "COM1".into(),
            protocol: SessionProtocol::Serial,
            subscription: hub.subscribe("local-1", |_| {}),
            policy: SessionPolicy {
                tx: TxPolicy::ReadWrite,
                tx_expires_at: None,
                rx_ring_bytes: DEFAULT_RX_RING_BYTES,
            },
            ring: Arc::new(Mutex::new(RxRing::new(DEFAULT_RX_RING_BYTES))),
            output_reset: tokio::sync::watch::Sender::default(),
            peers: HashMap::new(),
            peer_roles: HashMap::new(),
            console_approval: None,
            last_fence: 0,
            last_input_seq: 0,
        };
        (device, share)
    }

    #[test]
    fn status_counts_console_separately_from_relay_and_respects_tx_gates() {
        let (_, mut share) = fixture();
        for (id, role) in [
            ("relay", "relay_viewer"),
            ("browser", "controller"),
            ("watcher", "observer"),
        ] {
            share.peers.insert(id.into(), PeerCipher::new([1; 32]));
            share.peer_roles.insert(id.into(), role.into());
        }
        share
            .peer_roles
            .insert("disconnected".into(), "controller".into());
        assert_eq!(
            share_status_view("local", &share, true).console_controller_count,
            0
        );
        share.console_approval = Some(Arc::new(ConsoleApproval {
            connection: "browser".into(),
        }));
        let view = share_status_view("local", &share, true);
        assert_eq!(
            (view.console_viewer_count, view.console_controller_count),
            (1, 1)
        );
        assert_eq!(view.viewer_count, 3);
        let blocked = share_status_view("local", &share, false);
        assert_eq!(
            (
                blocked.console_viewer_count,
                blocked.console_controller_count
            ),
            (2, 0)
        );
        assert!(blocked.tx_allowed); // Per-share policy, independent of the global gate.
        share.policy.tx = TxPolicy::Temporary;
        share.policy.tx_expires_at = Some(std::time::UNIX_EPOCH);
        let expired = share_status_view("local", &share, true);
        assert_eq!(
            (
                expired.console_viewer_count,
                expired.console_controller_count
            ),
            (2, 0)
        );
        assert!(!expired.tx_allowed);
        let json = serde_json::to_value(expired).unwrap();
        assert_eq!(json["consoleViewerCount"], 2);
        assert_eq!(json["consoleControllerCount"], 0);
    }

    fn lease(_device: &DeviceConfig, fence: u64, exp: i64) -> String {
        use ed25519_dalek::Signer;
        let claims = json!({
            "session_id": "session-1", "device_id": "device-1",
            "lease_id": format!("lease-{fence}"), "fence": fence,
            "holder_key_hash": "holder", "permissions": ["input"],
            "exp": exp
        });
        let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims).unwrap());
        let signature = authority_signing_key().sign(format!("lease-grant.{payload}").as_bytes());
        format!(
            "cav1.k1.{payload}.{}",
            URL_SAFE_NO_PAD.encode(signature.to_bytes())
        )
    }

    fn input(device: &DeviceConfig, fence: u64, seq: u64, exp: i64) -> serde_json::Value {
        json!({"kind": "INPUT", "lease_id": format!("lease-{fence}"),
               "fence": fence, "input_seq": seq, "data_hex": "410d0a",
               "lease_grant": lease(device, fence, exp)})
    }

    #[test]
    fn tx_lease_accepts_bytes_and_rejects_duplicates_and_stale_fences() {
        let (device, mut share) = fixture();
        let exp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
            + 60;
        let (bytes, fence, seq) =
            verify_input_frame(&mut share, &device, &input(&device, 2, 1, exp)).unwrap();
        assert_eq!(bytes, b"A\r\n");
        assert_eq!((fence, seq), (2, 1));
        assert!(verify_input_frame(&mut share, &device, &input(&device, 2, 1, exp)).is_err());
        assert!(verify_input_frame(&mut share, &device, &input(&device, 1, 2, exp)).is_err());
    }

    #[test]
    fn tx_policy_signature_and_expiry_fail_closed() {
        let (device, mut share) = fixture();
        let expired = input(&device, 1, 1, 0);
        assert!(verify_input_frame(&mut share, &device, &expired).is_err());
        share.policy.tx = TxPolicy::ReadOnly;
        let future = i64::MAX;
        assert!(verify_input_frame(&mut share, &device, &input(&device, 1, 1, future)).is_err());
    }

    #[tokio::test]
    async fn only_the_locally_approved_browser_gets_an_ack_after_a_successful_write() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        #[derive(Default)]
        struct Port(AtomicUsize);
        #[crate::async_trait]
        impl SharedSessionPort for Port {
            async fn contains(&self, _: SessionProtocol, _: &str) -> bool {
                true
            }
            fn subscribe_rx(
                &self,
                _: &str,
                _: Box<dyn FnMut(&TerminalEvent) + Send>,
            ) -> SubscriptionToken {
                unreachable!()
            }
            fn unsubscribe_rx(&self, _: &SubscriptionToken) {
                unreachable!()
            }
            async fn write_tx(&self, _: SessionProtocol, _: &str, _: &[u8]) -> Result<(), String> {
                panic!("console input must not borrow another channel's grant");
            }
            async fn write_console_tx(
                &self,
                protocol: SessionProtocol,
                local: &str,
                approval: &std::sync::Weak<ConsoleApproval>,
                bytes: &[u8],
            ) -> Result<(), String> {
                assert_eq!(protocol, SessionProtocol::Serial);
                assert_eq!(local, "local-1");
                assert_eq!(approval.upgrade().unwrap().connection, "browser");
                assert_eq!(bytes, b"A\r\n");
                if self.0.fetch_add(1, Ordering::SeqCst) == 2 {
                    return Err("closed".into());
                }
                Ok(())
            }
        }
        let env = crate::testsupport::Fixture::new();
        let app = &env.context;
        let state = app.state::<CloudBridgeState>();
        let record = Arc::new(Port::default());
        let port: Arc<dyn SharedSessionPort> = record.clone();
        let (device, mut share) = fixture();
        let (outbound, mut rx) = tokio::sync::mpsc::channel(8);
        for (id, role) in [("browser", "controller"), ("viewer", "observer")] {
            share.peers.insert(id.into(), PeerCipher::new([3; 32]));
            share.peer_roles.insert(id.into(), role.into());
        }
        {
            let mut guard = state.inner.lock().unwrap();
            guard.install_transport(AgentTransport::Ws { outbound });
            guard.shares.insert("local-1".into(), share);
        }
        let browser = PeerCipher::new([3; 32]);
        let deliver =
            |frame| process_inbound_frame(&state.client, &state.inner, &port, app, &device, frame);
        let send = |seq, session: Option<&str>| {
            let mut frame = input(&device, 2, seq, i64::MAX);
            if let Some(session) = session {
                frame["session_id"] = json!(session);
            }
            let mut envelope = browser
                .encrypt("session-1", "browser", DIRECTION_BROWSER, &frame)
                .unwrap();
            envelope["session_id"] = json!("session-1");
            deliver(envelope)
        };
        let approve = |id| approve_console(app.state(), "local-1", id);
        assert!(approve("browser").is_err());
        cloud_bridge_set_allow_remote_send(app.state(), true).unwrap();
        assert!(approve("viewer").is_err());
        assert!(approve_console(app.state(), "wrong-pane", "browser").is_err());
        send(1, None).await;
        assert_eq!(record.0.load(Ordering::SeqCst), 0);
        let approved = approve("browser").unwrap();
        send(1, Some("other-session")).await;
        assert_eq!(record.0.load(Ordering::SeqCst), 0);
        for (seq, id) in [(1, Some("session-1")), (2, None)] {
            send(seq, id).await;
            let msg = rx.try_recv().unwrap();
            assert_eq!(msg["session_id"], "session-1");
            let ack = browser
                .decrypt("session-1", "browser", DIRECTION_AGENT, &msg["frame"])
                .unwrap();
            assert_eq!(
                ack,
                json!({"kind":"INPUT_ACK","input_seq":seq,"fence":2,"byte_count":3})
            );
        }
        send(3, None).await; // The terminal returned an error.
        assert!(rx.try_recv().is_err());
        cloud_bridge_set_allow_remote_send(app.state(), false).unwrap();
        assert!(approved.upgrade().is_none());
        cloud_bridge_set_allow_remote_send(app.state(), true).unwrap();
        send(4, None).await;
        assert_eq!(record.0.load(Ordering::SeqCst), 3);
        let renewed = approve("browser").unwrap();
        deliver(json!({"kind":"E2EE_CLOSE","connection_id":"browser"})).await;
        assert!(renewed.upgrade().is_none());
    }

    #[test]
    fn rx_ring_is_bounded_and_keeps_monotonic_sequences() {
        let mut ring = RxRing::new(4);
        ring.push(b"abc".to_vec());
        ring.push(b"def".to_vec());
        assert_eq!(ring.chunks.front().unwrap().0, 2);
        assert_eq!(ring.snapshot(), (2, b"def".to_vec()));
    }

    fn attach_pump(
        state: &CloudBridgeState,
        cloud_id: &str,
        peer: PeerCipher,
    ) -> (Arc<Mutex<RxRing>>, Arc<tokio::sync::Notify>) {
        let ring =
            test_support::install_fake_share(state, "pane", cloud_id, "Test", TxPolicy::ReadOnly);
        let notify = Arc::new(tokio::sync::Notify::new());
        let mut guard = state.inner.lock().unwrap();
        let share = guard.shares.get_mut("pane").unwrap();
        share.peers.insert("browser".into(), peer);
        share.output_reset = spawn_output_pump(state, "pane".into(), ring.clone(), notify.clone());
        (ring, notify)
    }

    #[tokio::test]
    async fn unbind_releases_idle_subscription_and_pump_without_terminal_output() {
        let fixture = crate::testsupport::Fixture::new();
        let state = fixture.context.state::<CloudBridgeState>();
        let weak = {
            let mut guard = state.inner.lock().unwrap();
            let share = start_share(
                &state,
                "pane",
                "cloud".into(),
                "Test".into(),
                SessionProtocol::Local,
                SessionPolicy {
                    tx: TxPolicy::ReadOnly,
                    tx_expires_at: None,
                    rx_ring_bytes: DEFAULT_RX_RING_BYTES,
                },
            );
            assert_eq!(share.output_reset.receiver_count(), 1);
            let weak = Arc::downgrade(&share.ring);
            guard.shares.insert("pane".into(), share);
            weak
        };
        unbind(&fixture.context, &state).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while weak.upgrade().is_some() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("unbind should release both the subscriber and the pump");
    }

    #[tokio::test]
    async fn reconnect_snapshots_and_deltas_use_one_pump_until_idle_pause() {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            let fixture = crate::testsupport::Fixture::new();
            let state = fixture.context.state::<CloudBridgeState>();
            let (ring, notify) = attach_pump(&state, "cloud", PeerCipher::new([1; 32]));
            let browser = PeerCipher::new([1; 32]);
            let decode = |msg: serde_json::Value| {
                assert_eq!(msg["session_id"], "cloud");
                browser
                    .decrypt("cloud", "browser", DIRECTION_AGENT, &msg["frame"])
                    .unwrap()
            };

            for n in 0..3 {
                let (outbound, mut rx) = tokio::sync::mpsc::channel(4);
                {
                    let mut guard = state.inner.lock().unwrap();
                    guard.install_transport(AgentTransport::Ws { outbound });
                    assert_eq!(guard.shares["pane"].output_reset.receiver_count(), 1);
                }
                let snapshot = decode(rx.recv().await.unwrap());
                assert_eq!(snapshot["kind"], "TERMINAL_SNAPSHOT");
                assert_eq!(snapshot["snapshot_seq"], n * 2);
                for _ in 0..2 {
                    ring.lock().unwrap().push(b"hello".to_vec());
                    notify.notify_one();
                }
                for seq in [n * 2 + 1, n * 2 + 2] {
                    let output = decode(rx.recv().await.unwrap());
                    assert_eq!(output["kind"], "OUTPUT");
                    assert_eq!(output["output_seq"], seq);
                }
            }
            let weak = Arc::downgrade(&ring);
            drop(ring);
            pause(&state).await.unwrap();
            while weak.upgrade().is_some() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("idle output task must release the ring without another output event");
    }

    #[tokio::test]
    async fn removing_share_cancels_backpressured_send_without_touching_reused_pane() {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            let fixture = crate::testsupport::Fixture::new();
            let state = fixture.context.state::<CloudBridgeState>();
            let (outbound, mut rx) = tokio::sync::mpsc::channel(1);
            state
                .inner
                .lock()
                .unwrap()
                .install_transport(AgentTransport::Ws { outbound });
            let peer = PeerCipher::new([1; 32]);
            let (ring, notify) = attach_pump(&state, "old", peer.clone());
            ring.lock().unwrap().push(b"one".to_vec());
            ring.lock().unwrap().push(b"two".to_vec());
            notify.notify_one();
            while ring.lock().unwrap().delivered_seq != 1 || peer.send_lock.try_lock().is_ok() {
                tokio::task::yield_now().await;
            }
            let weak = Arc::downgrade(&ring);
            drop(ring);
            state
                .inner
                .lock()
                .unwrap()
                .shares
                .remove("pane")
                .unwrap()
                .stop(state.port.as_ref());
            let (new_ring, new_notify) = attach_pump(&state, "new", PeerCipher::new([2; 32]));
            new_ring.lock().unwrap().push(b"next".to_vec());
            new_notify.notify_one();
            while weak.upgrade().is_some() {
                tokio::task::yield_now().await;
            }
            assert_eq!(rx.recv().await.unwrap()["session_id"], "old");
            assert_eq!(rx.recv().await.unwrap()["session_id"], "new");
            pause(&state).await.unwrap();
        })
        .await
        .expect("a full transport must not pin the old share");
    }

    #[test]
    fn e2ee_envelope_round_trips_and_authenticates_direction() {
        let browser_secret = EphemeralSecret::random(&mut rand::rngs::OsRng);
        let browser_public = URL_SAFE_NO_PAD.encode(
            browser_secret
                .public_key()
                .to_encoded_point(false)
                .as_bytes(),
        );
        let (agent_peer, agent_public) =
            derive_peer_cipher("session-1", "connection-1", &browser_public).unwrap();
        let agent_public =
            PublicKey::from_sec1_bytes(&URL_SAFE_NO_PAD.decode(agent_public).unwrap()).unwrap();
        let shared = browser_secret.diffie_hellman(&agent_public);
        let mut browser_key = [0_u8; 32];
        Hkdf::<Sha256>::new(Some(&[0_u8; 32]), shared.raw_secret_bytes())
            .expand(
                b"auraxlab-console|e2ee-v1|session-1|connection-1",
                &mut browser_key,
            )
            .unwrap();
        assert_eq!(agent_peer.key, browser_key);

        let input = json!({"kind": "INPUT", "data_hex": "410d0a"});
        let envelope = PeerCipher::new(browser_key)
            .encrypt("session-1", "connection-1", DIRECTION_BROWSER, &input)
            .unwrap();
        assert_eq!(
            agent_peer
                .decrypt("session-1", "connection-1", DIRECTION_BROWSER, &envelope)
                .unwrap(),
            input
        );
        assert!(agent_peer
            .decrypt("session-1", "connection-1", DIRECTION_BROWSER, &envelope)
            .is_err());
        assert!(agent_peer
            .decrypt(
                "session-1",
                "other-connection",
                DIRECTION_BROWSER,
                &envelope
            )
            .is_err());
    }
}
