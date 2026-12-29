//! Remote Assist — host side (design `docs/plans/remote-assist-design.md` §9).
//!
//! The host mints a code whose secret segment lives only in this process,
//! registers metadata with AuraXLab, and then authenticates every guest
//! with SPAKE2 through the relay. After the handshake the guest is a peer
//! of the existing E2EE envelope (`e2ee::PeerCipher`, direction host/guest)
//! and the shared session's RX ring is fanned out to it exactly like a
//! Cloud Console viewer. Every authorization decision — admit, deny, grant
//! control, revoke, kick — is taken here, never by the server.

use crate::assist::{self, PROTOCOL_VERSION};
use crate::cloud_bridge::{
    connect_inner, encode_hex, ensure_supervisor, json_response, send_frame, system_time_seconds,
    BridgeInner, CloudBridgeState, DeviceConfig, RemoteTxEvent, RxRing, DEFAULT_RX_RING_BYTES,
    MAX_TX_BYTES,
};
use crate::e2ee::{PeerCipher, DIRECTION_GUEST, DIRECTION_HOST};
use crate::pake::Spake2Keys;
use crate::remote_tab::decode_hex;
use crate::shared_session::{SessionProtocol, SharedSessionPort};
use crate::terminal_event_hub::{SubscriptionToken, TerminalEvent};
use crate::{ServiceContext, State};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use zeroize::Zeroizing;

const APPROVAL_TIMEOUT_SECS: u64 = 60;
const DEFAULT_CONTROL_SECS: u64 = 30 * 60;
const MAX_FAILED_ATTEMPTS: u32 = 3;
const HOUSEKEEPING_SECS: u64 = 2;
/// How long a guest may sit between PAKE_A and PAKE_CONFIRM. A guest that
/// knows the code confirms as soon as PAKE_B arrives; one that never does
/// would otherwise hold a guest slot (handshakes count toward the limits).
const PAKE_TIMEOUT_SECS: u64 = 30;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlPolicy {
    ViewOnly,
    OnRequest,
    AutoGrant,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistPolicy {
    pub control: ControlPolicy,
    pub approval_required: bool,
    pub single_use: bool,
    pub max_guests: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum GuestState {
    PendingApproval,
    Viewer,
    Controller { expires_at: Option<SystemTime> },
}

pub(crate) struct Guest {
    cipher: PeerCipher,
    state: GuestState,
    client: String,
    display_name: String,
    fingerprint: String,
    joined_at: SystemTime,
    control_requested: bool,
    hello_seen: bool,
}

impl Guest {
    fn is_active(&self) -> bool {
        !matches!(self.state, GuestState::PendingApproval)
    }

    fn role_name(&self) -> &'static str {
        match self.state {
            GuestState::PendingApproval => "pending",
            GuestState::Viewer => "viewer",
            GuestState::Controller { .. } => "controller",
        }
    }
}

/// A guest between PAKE_A and PAKE_CONFIRM.
pub(crate) struct PendingPake {
    keys: Spake2Keys,
    started_at: SystemTime,
}

pub(crate) struct AssistHost {
    pub(crate) assist_id: String,
    route_code: String,
    secret: Zeroizing<String>,
    w: Zeroizing<[u8; 32]>,
    pub(crate) local_session_id: String,
    protocol: SessionProtocol,
    label: String,
    subscription: SubscriptionToken,
    ring: Arc<Mutex<RxRing>>,
    output_notify: Arc<tokio::sync::Notify>,
    policy: AssistPolicy,
    follow_active_tab: bool,
    guests: HashMap<String, Guest>,
    /// Handshakes in flight. They count toward `single_use`/`max_guests`
    /// so guests racing through PAKE at the same time cannot overfill the
    /// session.
    pending_pake: HashMap<String, PendingPake>,
    failed_attempts: u32,
    fence: u64,
    join_expires_at: SystemTime,
    join_url_base: String,
    created_at: SystemTime,
    /// Server-side lifetime cap (`max_duration_seconds` from creation);
    /// `assist_extend` pushes it out.
    max_duration_seconds: u64,
    locked: bool,
}

impl AssistHost {
    /// Ciphers of guests that finished admission (viewers + controllers).
    pub(crate) fn active_ciphers(&self) -> Vec<(String, PeerCipher)> {
        self.guests
            .iter()
            .filter(|(_, guest)| guest.is_active())
            .map(|(id, guest)| (id.clone(), guest.cipher.clone()))
            .collect()
    }

    pub(crate) fn status_view(&self) -> AssistStatusView {
        let now = SystemTime::now();
        let mut guests: Vec<GuestView> = self
            .guests
            .iter()
            .map(|(connection_id, guest)| GuestView {
                connection_id: connection_id.clone(),
                role: guest.role_name().to_string(),
                client: guest.client.clone(),
                display_name: guest.display_name.clone(),
                fingerprint: guest.fingerprint.clone(),
                joined_at: system_time_seconds(Some(guest.joined_at)),
                control_expires_at: match guest.state {
                    GuestState::Controller { expires_at } => system_time_seconds(expires_at),
                    _ => None,
                },
                control_requested: guest.control_requested,
            })
            .collect();
        guests.sort_by_key(|guest| guest.joined_at);
        AssistStatusView {
            assist_id: self.assist_id.clone(),
            code: assist::format_code(&self.route_code, &self.secret),
            link: format!(
                "{}#{}",
                self.join_url_base,
                assist::format_code(&self.route_code, &self.secret)
            ),
            local_session_id: self.local_session_id.clone(),
            protocol: self.protocol,
            label: self.label.clone(),
            policy: self.policy.clone(),
            follow_active_tab: self.follow_active_tab,
            join_expires_at: system_time_seconds(Some(self.join_expires_at)).unwrap_or(0),
            join_open: now < self.join_expires_at
                && (!self.policy.single_use || self.guests.is_empty()),
            created_at: system_time_seconds(Some(self.created_at)).unwrap_or(0),
            expires_at: system_time_seconds(Some(
                self.created_at + Duration::from_secs(self.max_duration_seconds),
            ))
            .unwrap_or(0),
            failed_attempts: self.failed_attempts,
            fence: self.fence,
            locked: self.locked,
            guests,
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GuestView {
    pub connection_id: String,
    /// "pending" | "viewer" | "controller"
    pub role: String,
    pub client: String,
    pub display_name: String,
    pub fingerprint: String,
    pub joined_at: Option<u64>,
    pub control_expires_at: Option<u64>,
    pub control_requested: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistStatusView {
    pub assist_id: String,
    pub code: String,
    pub link: String,
    pub local_session_id: String,
    pub protocol: SessionProtocol,
    pub label: String,
    pub policy: AssistPolicy,
    pub follow_active_tab: bool,
    pub join_expires_at: u64,
    pub join_open: bool,
    pub created_at: u64,
    /// When the server will end the session unless extended.
    pub expires_at: u64,
    pub failed_attempts: u32,
    pub fence: u64,
    pub locked: bool,
    pub guests: Vec<GuestView>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct KnockEvent {
    connection_id: String,
    display_name: String,
    client: String,
    fingerprint: String,
    /// "join" | "control"
    kind: String,
}

#[derive(Deserialize)]
struct CreateResponse {
    assist_id: String,
    route_code: String,
    join_expires_at: Option<String>,
    #[serde(default)]
    join_url_base: Option<String>,
    #[serde(default)]
    max_duration_seconds: Option<u64>,
}

#[derive(Deserialize)]
struct ExtendResponse {
    #[serde(default)]
    max_duration_seconds: Option<u64>,
}

/// Default lifetime when the server does not say (matches
/// `ConsoleDefaults.assist_max_duration`).
const DEFAULT_MAX_DURATION_SECS: u64 = 4 * 3600;
/// One press of "extend" in the dialog.
pub const EXTEND_STEP_SECS: u64 = 3600;

fn now_secs() -> u64 {
    system_time_seconds(Some(SystemTime::now())).unwrap_or(0)
}

fn device_of(inner: &Arc<Mutex<BridgeInner>>) -> Result<DeviceConfig, String> {
    inner
        .lock()
        .map_err(|e| e.to_string())?
        .device
        .clone()
        .ok_or_else(|| "Sign in and bind this device first.".to_string())
}

async fn device_post(
    client: &reqwest::Client,
    device: &DeviceConfig,
    path: &str,
    body: serde_json::Value,
) -> Result<reqwest::Response, String> {
    client
        .post(format!("{}/api/v1/auraterm/console{path}", device.base_url))
        .header("Authorization", format!("Bearer {}", device.credential))
        .json(&body)
        .send()
        .await
        .map_err(|e| e.to_string())
}

/// Fire-and-forget metadata event toward the control plane. Never carries
/// terminal payload, PAKE values or the code.
fn report_event(
    client: reqwest::Client,
    inner: Arc<Mutex<BridgeInner>>,
    assist_id: String,
    kind: &'static str,
    connection_id: String,
    extra: serde_json::Value,
) {
    crate::runtime().spawn(async move {
        let Ok(device) = device_of(&inner) else {
            return;
        };
        let mut payload = json!({"connection_id": connection_id});
        if let (Some(target), Some(extra)) = (payload.as_object_mut(), extra.as_object()) {
            for (key, value) in extra {
                target.insert(key.clone(), value.clone());
            }
        }
        let _ = device_post(
            &client,
            &device,
            &format!("/assist/sessions/{assist_id}/events"),
            json!({"kind": kind, "payload": payload}),
        )
        .await;
    });
}

/// Encrypt `frame` for one guest and hand it to the relay.
pub(crate) async fn send_to_guest(
    client: &reqwest::Client,
    inner: &Arc<Mutex<BridgeInner>>,
    assist_id: &str,
    connection_id: &str,
    cipher: &PeerCipher,
    frame: &serde_json::Value,
) -> Result<(), String> {
    let _guard = cipher.send_lock.lock().await;
    let envelope = cipher.encrypt(assist_id, connection_id, DIRECTION_HOST, frame)?;
    send_frame(client, inner, assist_id, envelope).await
}

fn state_frame(assist: &AssistHost, guest: &Guest, size: (u16, u16)) -> serde_json::Value {
    let (state, role) = match guest.state {
        GuestState::PendingApproval => ("pending_approval", "viewer"),
        GuestState::Viewer => ("active", "viewer"),
        GuestState::Controller { .. } => ("active", "controller"),
    };
    json!({
        "kind": "ASSIST_STATE", "state": state, "role": role,
        "cols": size.0, "rows": size.1,
        "host_label": assist.label, "fingerprint": guest.fingerprint,
        "control_policy": assist.policy.control, "fence": assist.fence,
        "control_expires_at": match guest.state {
            GuestState::Controller { expires_at } => system_time_seconds(expires_at),
            _ => None,
        },
    })
}

fn snapshot_frame(ring: &Arc<Mutex<RxRing>>, size: (u16, u16)) -> serde_json::Value {
    let (seq, bytes) = ring.lock().map(|r| r.e2ee_snapshot()).unwrap_or_default();
    json!({"kind": "TERMINAL_SNAPSHOT", "snapshot_seq": seq,
        "cols": size.0, "rows": size.1, "data_hex": encode_hex(&bytes)})
}

fn subscribe_ring(
    port: &Arc<dyn SharedSessionPort>,
    local_session_id: &str,
    notify: &Arc<tokio::sync::Notify>,
) -> (SubscriptionToken, Arc<Mutex<RxRing>>) {
    let ring = Arc::new(Mutex::new(RxRing::new(DEFAULT_RX_RING_BYTES)));
    let callback_ring = Arc::clone(&ring);
    let callback_notify = Arc::clone(notify);
    let subscription = port.subscribe_rx(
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
    (subscription, ring)
}

// ── commands ────────────────────────────────────────────────────────────────

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistStartView {
    pub assist_id: String,
    pub code: String,
    pub link: String,
    pub join_expires_at: u64,
}

#[allow(clippy::too_many_arguments)]
#[crate::command]
pub async fn assist_start(
    app: ServiceContext,
    state: State<'_, CloudBridgeState>,
    local_session_id: String,
    protocol: SessionProtocol,
    label: String,
    control_policy: ControlPolicy,
    approval_required: Option<bool>,
    single_use: Option<bool>,
    max_guests: Option<usize>,
    join_ttl_seconds: Option<u64>,
    follow_active_tab: Option<bool>,
) -> Result<AssistStartView, String> {
    if !state.port.contains(protocol, &local_session_id).await {
        return Err(format!("{:?} session is not connected.", protocol));
    }
    if state
        .inner
        .lock()
        .map_err(|e| e.to_string())?
        .assist
        .is_some()
    {
        return Err("A remote assist session is already running; stop it first.".into());
    }
    let device = {
        let mut inner = state.inner.lock().map_err(|e| e.to_string())?;
        let device = inner
            .device
            .clone()
            .ok_or_else(|| "Sign in and bind this device first.".to_string())?;
        inner.want_online = true;
        device
    };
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
            app.clone(),
        );
        let connected = state
            .inner
            .lock()
            .map_err(|e| e.to_string())?
            .device
            .as_ref()
            .is_some_and(|d| !d.relay_connection.is_empty());
        if !connected {
            return Err("Could not reach the AuraXLab relay.".into());
        }
    } else {
        ensure_supervisor(
            state.client.clone(),
            Arc::clone(&state.inner),
            Arc::clone(&state.port),
            app.clone(),
        );
    }
    let policy = AssistPolicy {
        control: control_policy,
        approval_required: approval_required.unwrap_or(false),
        single_use: single_use.unwrap_or(true),
        max_guests: max_guests.unwrap_or(1).clamp(1, 3),
    };
    let join_ttl = join_ttl_seconds.unwrap_or(600).clamp(60, 3600);
    let label = label
        .chars()
        .filter(|c| !c.is_control())
        .take(96)
        .collect::<String>();
    let response = device_post(
        &state.client,
        &device,
        "/assist/sessions",
        json!({
            "protocol_version": PROTOCOL_VERSION,
            "source_protocol": protocol,
            "share_label": label,
            "control_policy": control_policy,
            "approval_required": policy.approval_required,
            "single_use": policy.single_use,
            "max_guests": policy.max_guests,
            "join_ttl": join_ttl,
        }),
    )
    .await?;
    let created: CreateResponse = json_response(response).await?;
    let secret = assist::generate_secret();
    let w = assist::derive_w(&secret, &created.assist_id);
    let join_expires_at = created
        .join_expires_at
        .as_deref()
        .and_then(parse_iso_seconds)
        .map(|secs| SystemTime::UNIX_EPOCH + Duration::from_secs(secs))
        .unwrap_or_else(|| SystemTime::now() + Duration::from_secs(join_ttl));
    let output_notify = Arc::new(tokio::sync::Notify::new());
    let (subscription, ring) = subscribe_ring(&state.port, &local_session_id, &output_notify);
    let host = AssistHost {
        assist_id: created.assist_id.clone(),
        route_code: created.route_code.clone(),
        secret,
        w,
        local_session_id: local_session_id.clone(),
        protocol,
        label,
        subscription,
        ring,
        output_notify,
        policy,
        follow_active_tab: follow_active_tab.unwrap_or(false),
        guests: HashMap::new(),
        pending_pake: HashMap::new(),
        failed_attempts: 0,
        fence: 0,
        join_expires_at,
        join_url_base: created
            .join_url_base
            .unwrap_or_else(|| "https://auraxlab.com/s".to_string()),
        max_duration_seconds: created
            .max_duration_seconds
            .unwrap_or(DEFAULT_MAX_DURATION_SECS),
        created_at: SystemTime::now(),
        locked: false,
    };
    let view = AssistStartView {
        assist_id: host.assist_id.clone(),
        code: assist::format_code(&host.route_code, &host.secret),
        link: format!(
            "{}#{}",
            host.join_url_base,
            assist::format_code(&host.route_code, &host.secret)
        ),
        join_expires_at: system_time_seconds(Some(join_expires_at)).unwrap_or(0),
    };
    {
        let mut inner = state.inner.lock().map_err(|e| e.to_string())?;
        inner.assist = Some(host);
        inner.sharing_changed.send_replace(());
    }
    spawn_output_pump(
        state.client.clone(),
        Arc::clone(&state.inner),
        created.assist_id.clone(),
    );
    spawn_housekeeping(
        state.client.clone(),
        Arc::clone(&state.inner),
        app.clone(),
        created.assist_id,
    );
    let _ = app.emit("assist-changed", ());
    Ok(view)
}

/// "2026-08-23T12:00:00Z" → epoch seconds (good enough for a deadline).
fn parse_iso_seconds(value: &str) -> Option<u64> {
    let value = value.trim_end_matches('Z');
    let (date, time) = value.split_once('T')?;
    let mut date_parts = date.split('-').map(|p| p.parse::<i64>().ok());
    let (year, month, day) = (
        date_parts.next()??,
        date_parts.next()??,
        date_parts.next()??,
    );
    let mut time_parts = time
        .split(':')
        .map(|p| p.split('.').next().and_then(|q| q.parse::<i64>().ok()));
    let (hour, minute, second) = (
        time_parts.next()??,
        time_parts.next()??,
        time_parts.next()??,
    );
    // Days from civil (Howard Hinnant's algorithm).
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let secs = days * 86_400 + hour * 3600 + minute * 60 + second;
    u64::try_from(secs).ok()
}

#[crate::command]
pub async fn assist_stop(
    app: ServiceContext,
    state: State<'_, CloudBridgeState>,
    reason: Option<String>,
) -> Result<(), String> {
    stop_assist(
        &state.client,
        &state.inner,
        &state.port,
        &app,
        reason.unwrap_or_else(|| "host_ended".into()),
        true,
    )
    .await
}

async fn stop_assist(
    client: &reqwest::Client,
    inner: &Arc<Mutex<BridgeInner>>,
    port: &Arc<dyn SharedSessionPort>,
    app: &ServiceContext,
    reason: String,
    tell_server: bool,
) -> Result<(), String> {
    let (device, assist) = {
        let mut guard = inner.lock().map_err(|e| e.to_string())?;
        let device = guard.device.clone();
        let assist = guard
            .assist
            .take()
            .ok_or_else(|| "No remote assist session is running.".to_string())?;
        guard.sharing_changed.send_replace(());
        (device, assist)
    };
    port.unsubscribe_rx(&assist.subscription);
    assist.output_notify.notify_one();
    let _ = app.emit("assist-ended", json!({"reason": reason}));
    let _ = app.emit("assist-changed", ());
    if tell_server {
        if let Some(device) = device {
            if let Err(failure) =
                end_server_session(client, &device, &assist.assist_id, &reason).await
            {
                if !failure.retryable {
                    return Err(format!("Could not end remote assist: {}", failure.message));
                }
                // The local share is already gone, so the user has nothing
                // left to retry with: keep telling the server until it
                // hears us or the session would have expired anyway.
                let deadline = assist.created_at + Duration::from_secs(assist.max_duration_seconds);
                spawn_server_end_retry(
                    client.clone(),
                    device,
                    assist.assist_id.clone(),
                    reason,
                    deadline,
                );
                return Err(format!(
                    "Remote assist ended on this device, but AuraXLab could not be told yet ({}); retrying in the background.",
                    failure.message
                ));
            }
        }
    }
    Ok(())
}

/// First retry of a server-side end that failed; doubles up to the max.
const END_RETRY_BASE: Duration = Duration::from_secs(2);
const END_RETRY_MAX: Duration = Duration::from_secs(60);

struct EndFailure {
    message: String,
    /// Network errors and server-side/transient statuses are worth another
    /// try; a refusal (bad credential, malformed request) is not.
    retryable: bool,
}

/// Tell AuraXLab the assist session is over (which also closes the
/// guests' relay connections). A 404 means it already is.
async fn end_server_session(
    client: &reqwest::Client,
    device: &DeviceConfig,
    assist_id: &str,
    reason: &str,
) -> Result<(), EndFailure> {
    let response = client
        .delete(format!(
            "{}/api/v1/auraterm/console/assist/sessions/{}",
            device.base_url, assist_id
        ))
        .header("Authorization", format!("Bearer {}", device.credential))
        .json(&json!({"reason": reason}))
        .send()
        .await
        .map_err(|e| EndFailure {
            message: e.to_string(),
            retryable: true,
        })?;
    let status = response.status();
    if status.is_success() || status.as_u16() == 404 {
        return Ok(());
    }
    Err(EndFailure {
        message: status.to_string(),
        retryable: status.is_server_error() || matches!(status.as_u16(), 408 | 425 | 429),
    })
}

fn spawn_server_end_retry(
    client: reqwest::Client,
    device: DeviceConfig,
    assist_id: String,
    reason: String,
    deadline: SystemTime,
) {
    crate::runtime().spawn(async move {
        let mut delay = END_RETRY_BASE;
        loop {
            tokio::time::sleep(delay).await;
            if SystemTime::now() >= deadline {
                crate::warn_log!(
                    "[assist] gave up ending {assist_id} on the server: it has expired by now"
                );
                return;
            }
            match end_server_session(&client, &device, &assist_id, &reason).await {
                Ok(()) => return,
                Err(failure) if failure.retryable => delay = (delay * 2).min(END_RETRY_MAX),
                Err(failure) => {
                    crate::warn_log!(
                        "[assist] could not end {assist_id} on the server: {}",
                        failure.message
                    );
                    return;
                }
            }
        }
    });
}

#[crate::command]
pub fn assist_status(
    state: State<'_, CloudBridgeState>,
) -> Result<Option<AssistStatusView>, String> {
    Ok(state
        .inner
        .lock()
        .map_err(|e| e.to_string())?
        .assist
        .as_ref()
        .map(|a| a.status_view()))
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum JoinDecision {
    AllowView,
    AllowControl,
    Deny,
}

#[crate::command]
pub async fn assist_respond_join(
    app: ServiceContext,
    state: State<'_, CloudBridgeState>,
    connection_id: String,
    decision: JoinDecision,
) -> Result<(), String> {
    match decision {
        JoinDecision::Deny => {
            deny_guest(&state.client, &state.inner, &app, &connection_id, "denied").await
        }
        JoinDecision::AllowView => {
            set_role(
                &state.client,
                &state.inner,
                &app,
                &connection_id,
                GuestState::Viewer,
                true,
            )
            .await
        }
        JoinDecision::AllowControl => {
            let expires = Some(SystemTime::now() + Duration::from_secs(DEFAULT_CONTROL_SECS));
            set_role(
                &state.client,
                &state.inner,
                &app,
                &connection_id,
                GuestState::Controller {
                    expires_at: expires,
                },
                true,
            )
            .await
        }
    }
}

#[crate::command]
pub async fn assist_set_role(
    app: ServiceContext,
    state: State<'_, CloudBridgeState>,
    connection_id: String,
    role: String,
    duration_seconds: Option<u64>,
) -> Result<(), String> {
    let target = match role.as_str() {
        "viewer" => GuestState::Viewer,
        "controller" => GuestState::Controller {
            expires_at: duration_seconds
                .map(|s| SystemTime::now() + Duration::from_secs(s.clamp(60, 8 * 3600)))
                .or(Some(
                    SystemTime::now() + Duration::from_secs(DEFAULT_CONTROL_SECS),
                )),
        },
        _ => return Err("role must be viewer or controller".into()),
    };
    set_role(
        &state.client,
        &state.inner,
        &app,
        &connection_id,
        target,
        false,
    )
    .await
}

#[crate::command]
pub async fn assist_kick(
    app: ServiceContext,
    state: State<'_, CloudBridgeState>,
    connection_id: String,
) -> Result<(), String> {
    deny_guest(&state.client, &state.inner, &app, &connection_id, "kicked").await
}

/// Panic button: every controller drops to viewer and the fence advances so
/// in-flight INPUT frames are discarded.
#[crate::command]
pub async fn assist_revoke_all_control(
    app: ServiceContext,
    state: State<'_, CloudBridgeState>,
) -> Result<(), String> {
    let controllers: Vec<String> = state
        .inner
        .lock()
        .map_err(|e| e.to_string())?
        .assist
        .as_ref()
        .map(|a| {
            a.guests
                .iter()
                .filter(|(_, g)| matches!(g.state, GuestState::Controller { .. }))
                .map(|(id, _)| id.clone())
                .collect()
        })
        .unwrap_or_default();
    for connection_id in controllers {
        set_role(
            &state.client,
            &state.inner,
            &app,
            &connection_id,
            GuestState::Viewer,
            false,
        )
        .await?;
    }
    Ok(())
}

#[crate::command]
pub async fn assist_switch_session(
    app: ServiceContext,
    state: State<'_, CloudBridgeState>,
    local_session_id: String,
    protocol: SessionProtocol,
    label: String,
) -> Result<(), String> {
    if !state.port.contains(protocol, &local_session_id).await {
        return Err(format!("{:?} session is not connected.", protocol));
    }
    let (assist_id, old_subscription, targets, size, ring) = {
        let mut guard = state.inner.lock().map_err(|e| e.to_string())?;
        let size = guard.terminal_size(&local_session_id);
        let changed = guard.sharing_changed.clone();
        let assist = guard
            .assist
            .as_mut()
            .ok_or_else(|| "No remote assist session is running.".to_string())?;
        if assist.local_session_id == local_session_id {
            return Ok(());
        }
        let (subscription, ring) =
            subscribe_ring(&state.port, &local_session_id, &assist.output_notify);
        let old = std::mem::replace(&mut assist.subscription, subscription);
        assist.ring = Arc::clone(&ring);
        assist.local_session_id = local_session_id;
        changed.send_replace(());
        assist.protocol = protocol;
        assist.label = label.chars().filter(|c| !c.is_control()).take(96).collect();
        (
            assist.assist_id.clone(),
            old,
            assist.active_ciphers(),
            size,
            ring,
        )
    };
    state.port.unsubscribe_rx(&old_subscription);
    let switched = json!({"kind": "ASSIST_SESSION_SWITCHED", "cols": size.0, "rows": size.1});
    let snapshot = snapshot_frame(&ring, size);
    for (connection_id, cipher) in &targets {
        let _ = send_to_guest(
            &state.client,
            &state.inner,
            &assist_id,
            connection_id,
            cipher,
            &switched,
        )
        .await;
        let _ = send_to_guest(
            &state.client,
            &state.inner,
            &assist_id,
            connection_id,
            cipher,
            &snapshot,
        )
        .await;
    }
    if let Ok(mut ring) = ring.lock() {
        ring.delivered_seq = ring.chunks.back().map(|(seq, _)| *seq).unwrap_or(0);
    }
    let _ = app.emit("assist-changed", ());
    Ok(())
}

/// Extend the server-side lifetime cap by `seconds` (default one hour)
/// counted from now; the server records `assist.extended`.
#[crate::command]
pub async fn assist_extend(
    app: ServiceContext,
    state: State<'_, CloudBridgeState>,
    seconds: Option<u64>,
) -> Result<u64, String> {
    extend_assist(
        &state.client,
        &state.inner,
        &app,
        seconds.unwrap_or(EXTEND_STEP_SECS),
    )
    .await
}

async fn extend_assist(
    client: &reqwest::Client,
    inner: &Arc<Mutex<BridgeInner>>,
    app: &ServiceContext,
    seconds: u64,
) -> Result<u64, String> {
    let seconds = seconds.clamp(60, 4 * 3600);
    let device = device_of(inner)?;
    let assist_id = {
        let guard = inner.lock().map_err(|e| e.to_string())?;
        guard
            .assist
            .as_ref()
            .map(|a| a.assist_id.clone())
            .ok_or_else(|| "No remote assist session is running.".to_string())?
    };
    let response = device_post(
        client,
        &device,
        &format!("/assist/sessions/{assist_id}/extend"),
        json!({"seconds": seconds}),
    )
    .await?;
    let extended: ExtendResponse = json_response(response).await?;
    let mut guard = inner.lock().map_err(|e| e.to_string())?;
    let Some(assist) = guard.assist.as_mut() else {
        return Err("No remote assist session is running.".into());
    };
    if let Some(total) = extended.max_duration_seconds {
        assist.max_duration_seconds = total;
    } else {
        // Server did not echo the cap: mirror its rule (elapsed + seconds).
        let elapsed = SystemTime::now()
            .duration_since(assist.created_at)
            .unwrap_or_default()
            .as_secs();
        assist.max_duration_seconds = elapsed + seconds;
    }
    let expires_at = system_time_seconds(Some(
        assist.created_at + Duration::from_secs(assist.max_duration_seconds),
    ))
    .unwrap_or(0);
    drop(guard);
    let _ = app.emit("assist-changed", ());
    Ok(expires_at)
}

pub fn assist_set_follow_active_tab(
    state: State<'_, CloudBridgeState>,
    follow: bool,
) -> Result<(), String> {
    if let Some(assist) = state
        .inner
        .lock()
        .map_err(|e| e.to_string())?
        .assist
        .as_mut()
    {
        assist.follow_active_tab = follow;
    }
    Ok(())
}

// ── guest lifecycle helpers ─────────────────────────────────────────────────

async fn set_role(
    client: &reqwest::Client,
    inner: &Arc<Mutex<BridgeInner>>,
    app: &ServiceContext,
    connection_id: &str,
    target: GuestState,
    from_pending: bool,
) -> Result<(), String> {
    let (assist_id, cipher, frames, event, size, ring) = {
        let mut guard = inner.lock().map_err(|e| e.to_string())?;
        let size = guard
            .assist
            .as_ref()
            .map(|a| guard.terminal_size(&a.local_session_id))
            .unwrap_or((80, 24));
        let assist = guard
            .assist
            .as_mut()
            .ok_or_else(|| "No remote assist session is running.".to_string())?;
        let was_pending = assist
            .guests
            .get(connection_id)
            .map(|g| matches!(g.state, GuestState::PendingApproval))
            .unwrap_or(false);
        if from_pending && !was_pending {
            return Err("Guest is no longer waiting for approval.".into());
        }
        if was_pending && !from_pending {
            return Err("Guest is still waiting for host approval.".into());
        }
        let mut frames = Vec::new();
        let mut event = None;
        let granting = matches!(target, GuestState::Controller { .. });
        if granting {
            if assist.policy.control == ControlPolicy::ViewOnly {
                return Err("This assist session is view-only.".into());
            }
            // One controller at a time: demote the current one first.
            let current: Vec<String> = assist
                .guests
                .iter()
                .filter(|(id, g)| {
                    id.as_str() != connection_id && matches!(g.state, GuestState::Controller { .. })
                })
                .map(|(id, _)| id.clone())
                .collect();
            for other in current {
                if let Some(guest) = assist.guests.get_mut(&other) {
                    guest.state = GuestState::Viewer;
                    frames.push((
                        other.clone(),
                        guest.cipher.clone(),
                        json!({"kind": "CONTROL_REVOKE", "reason": "replaced"}),
                    ));
                }
            }
            assist.fence += 1;
        }
        let fence = assist.fence;
        let (had_control, cipher) = {
            let guest = assist
                .guests
                .get_mut(connection_id)
                .ok_or_else(|| "Unknown guest.".to_string())?;
            let had_control = matches!(guest.state, GuestState::Controller { .. });
            guest.state = target.clone();
            guest.control_requested = false;
            (had_control, guest.cipher.clone())
        };
        match &target {
            GuestState::Controller { expires_at } => {
                frames.push((
                    connection_id.to_string(),
                    cipher.clone(),
                    json!({"kind": "CONTROL_GRANT", "fence": fence, "expires_at": system_time_seconds(*expires_at)}),
                ));
                event = Some("control_granted");
            }
            GuestState::Viewer if had_control => {
                assist.fence += 1;
                frames.push((
                    connection_id.to_string(),
                    cipher.clone(),
                    json!({"kind": "CONTROL_REVOKE", "reason": "revoked"}),
                ));
                event = Some("control_revoked");
            }
            _ => {}
        }
        let guest = assist
            .guests
            .get(connection_id)
            .ok_or_else(|| "Unknown guest.".to_string())?;
        let state_frame = state_frame(assist, guest, size);
        (
            assist.assist_id.clone(),
            cipher,
            (frames, state_frame),
            event,
            size,
            Arc::clone(&assist.ring),
        )
    };
    let (extra_frames, state_frame) = frames;
    for (id, peer_cipher, frame) in &extra_frames {
        let _ = send_to_guest(client, inner, &assist_id, id, peer_cipher, frame).await;
    }
    let _ = send_to_guest(
        client,
        inner,
        &assist_id,
        connection_id,
        &cipher,
        &state_frame,
    )
    .await;
    if from_pending {
        let snapshot = snapshot_frame(&ring, size);
        let _ = send_to_guest(client, inner, &assist_id, connection_id, &cipher, &snapshot).await;
    }
    if let Some(kind) = event {
        report_event(
            client.clone(),
            Arc::clone(inner),
            assist_id,
            kind,
            connection_id.to_string(),
            json!({}),
        );
    }
    let _ = app.emit("assist-changed", ());
    Ok(())
}

async fn deny_guest(
    client: &reqwest::Client,
    inner: &Arc<Mutex<BridgeInner>>,
    app: &ServiceContext,
    connection_id: &str,
    reason: &str,
) -> Result<(), String> {
    let (assist_id, removed) = {
        let mut guard = inner.lock().map_err(|e| e.to_string())?;
        let assist = guard
            .assist
            .as_mut()
            .ok_or_else(|| "No remote assist session is running.".to_string())?;
        let removed = assist.guests.remove(connection_id);
        assist.pending_pake.remove(connection_id);
        if removed
            .as_ref()
            .is_some_and(|g| matches!(g.state, GuestState::Controller { .. }))
        {
            assist.fence += 1;
        }
        (assist.assist_id.clone(), removed)
    };
    if let Some(guest) = removed {
        let frame =
            json!({"kind": "ASSIST_STATE", "state": "denied", "role": "viewer", "reason": reason});
        let _ = send_to_guest(
            client,
            inner,
            &assist_id,
            connection_id,
            &guest.cipher,
            &frame,
        )
        .await;
        let kind = if guest.is_active() {
            "guest_kicked"
        } else {
            "guest_denied"
        };
        // The server closes the relay connection for us.
        report_event(
            client.clone(),
            Arc::clone(inner),
            assist_id,
            kind,
            connection_id.to_string(),
            json!({}),
        );
    }
    let _ = app.emit("assist-changed", ());
    Ok(())
}

// ── inbound frames ──────────────────────────────────────────────────────────

fn decode_b64(value: Option<&serde_json::Value>) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(value?.as_str()?).ok()
}

/// Returns true when the frame belonged to the assist session (handled or
/// deliberately dropped), false to let the Cloud Console path see it.
pub(crate) async fn handle_frame(
    client: &reqwest::Client,
    inner: &Arc<Mutex<BridgeInner>>,
    port: &Arc<dyn SharedSessionPort>,
    app: &ServiceContext,
    frame: &serde_json::Value,
) -> bool {
    let kind = frame.get("kind").and_then(|v| v.as_str()).unwrap_or("");
    let session_id = frame
        .get("session_id")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let assist_id = match inner
        .lock()
        .ok()
        .and_then(|g| g.assist.as_ref().map(|a| a.assist_id.clone()))
    {
        Some(id) => id,
        None => return matches!(kind, "ASSIST_INIT" | "PAKE_A" | "PAKE_CONFIRM"),
    };
    if matches!(kind, "ASSIST_INIT" | "PAKE_A" | "PAKE_CONFIRM") {
        if session_id != assist_id {
            return true; // stale frame for a session we no longer host
        }
    } else if session_id != assist_id {
        return false;
    }
    let connection_id = frame
        .get("connection_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    match kind {
        "ASSIST_INIT" => {
            // A guest was admitted by the relay; nothing to do until PAKE_A.
            let version = frame
                .get("protocol_version")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            if version != u64::from(PROTOCOL_VERSION) {
                let _ = send_frame(
                    client,
                    inner,
                    &assist_id,
                    json!({"kind": "PAKE_FAILED", "connection_id": connection_id}),
                )
                .await;
            }
            true
        }
        "PAKE_A" => {
            handle_pake_a(client, inner, app, &assist_id, &connection_id, frame).await;
            true
        }
        "PAKE_CONFIRM" => {
            handle_pake_confirm(client, inner, app, &assist_id, &connection_id, frame).await;
            true
        }
        "E2EE_FRAME" => {
            handle_guest_envelope(client, inner, port, app, &assist_id, &connection_id, frame)
                .await;
            true
        }
        "E2EE_CLOSE" => {
            handle_guest_close(client, inner, app, &assist_id, &connection_id).await;
            true
        }
        "SESSION_UNSHARE" | "SESSION_END" => {
            let reason = frame
                .get("reason")
                .and_then(|v| v.as_str())
                .unwrap_or("server_ended")
                .to_string();
            let _ = stop_assist(client, inner, port, app, reason, false).await;
            true
        }
        _ => true,
    }
}

/// Whether one more guest may start a handshake. Admitted guests (pending
/// approval included) and other handshakes still in flight all count, so
/// concurrent joins cannot slip past `single_use` or `max_guests`.
/// `connection_id` itself is excluded: a resent PAKE_A replaces its own
/// pending handshake rather than taking a second slot.
fn has_room_for(assist: &AssistHost, connection_id: &str) -> bool {
    let occupied = assist.guests.len()
        + assist
            .pending_pake
            .keys()
            .filter(|pending| pending.as_str() != connection_id)
            .count();
    if assist.policy.single_use {
        occupied == 0
    } else {
        occupied < assist.policy.max_guests
    }
}

async fn handle_pake_a(
    client: &reqwest::Client,
    inner: &Arc<Mutex<BridgeInner>>,
    app: &ServiceContext,
    assist_id: &str,
    connection_id: &str,
    frame: &serde_json::Value,
) {
    let failed = json!({"kind": "PAKE_FAILED", "connection_id": connection_id});
    let version = frame
        .get("protocol_version")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let pa = decode_b64(frame.get("pa"));
    let outcome = {
        let Ok(mut guard) = inner.lock() else { return };
        let Some(assist) = guard.assist.as_mut() else {
            return;
        };
        let join_closed = now_secs()
            >= system_time_seconds(Some(assist.join_expires_at)).unwrap_or(0)
            && assist.guests.is_empty();
        if assist.locked
            || version != u64::from(PROTOCOL_VERSION)
            || join_closed
            || !has_room_for(assist, connection_id)
        {
            None
        } else {
            let host = assist::host_pake(&assist.w, assist_id, connection_id).ok();
            match (host, pa) {
                (Some(host), Some(pa)) => {
                    let share = *host.share();
                    match host.finish(&pa) {
                        Ok(keys) => {
                            let confirm = URL_SAFE_NO_PAD.encode(keys.own_confirmation());
                            assist.pending_pake.insert(
                                connection_id.to_string(),
                                PendingPake {
                                    keys,
                                    started_at: SystemTime::now(),
                                },
                            );
                            Some(json!({"kind": "PAKE_B", "connection_id": connection_id,
                                "pb": URL_SAFE_NO_PAD.encode(share), "confirm_b": confirm}))
                        }
                        Err(_) => {
                            assist.failed_attempts += 1;
                            None
                        }
                    }
                }
                _ => {
                    assist.failed_attempts += 1;
                    None
                }
            }
        }
    };
    match outcome {
        Some(pake_b) => {
            let _ = send_frame(client, inner, assist_id, pake_b).await;
        }
        None => {
            let _ = send_frame(client, inner, assist_id, failed).await;
            report_event(
                client.clone(),
                Arc::clone(inner),
                assist_id.to_string(),
                "pake_failed",
                connection_id.to_string(),
                json!({}),
            );
            check_lock(client, inner, app, assist_id).await;
        }
    }
}

async fn handle_pake_confirm(
    client: &reqwest::Client,
    inner: &Arc<Mutex<BridgeInner>>,
    app: &ServiceContext,
    assist_id: &str,
    connection_id: &str,
    frame: &serde_json::Value,
) {
    let confirm = decode_b64(frame.get("confirm_a"));
    let admitted = {
        let Ok(mut guard) = inner.lock() else { return };
        let size = guard
            .assist
            .as_ref()
            .map(|a| guard.terminal_size(&a.local_session_id))
            .unwrap_or((80, 24));
        let Some(assist) = guard.assist.as_mut() else {
            return;
        };
        let Some(PendingPake { keys, .. }) = assist.pending_pake.remove(connection_id) else {
            return;
        };
        let ok = confirm
            .as_deref()
            .is_some_and(|c| keys.verify_peer_confirmation(c));
        if !ok {
            assist.failed_attempts += 1;
            None
        } else {
            let key = assist::session_key(&keys, assist_id, connection_id);
            let fingerprint = assist::fingerprint(&keys);
            let state = if assist.policy.approval_required {
                GuestState::PendingApproval
            } else if assist.policy.control == ControlPolicy::AutoGrant
                && !assist
                    .guests
                    .values()
                    .any(|g| matches!(g.state, GuestState::Controller { .. }))
            {
                assist.fence += 1;
                GuestState::Controller {
                    expires_at: Some(SystemTime::now() + Duration::from_secs(DEFAULT_CONTROL_SECS)),
                }
            } else {
                GuestState::Viewer
            };
            let guest = Guest {
                cipher: PeerCipher::new(*key),
                state,
                client: "unknown".into(),
                display_name: String::new(),
                fingerprint,
                joined_at: SystemTime::now(),
                control_requested: false,
                hello_seen: false,
            };
            let state_frame = state_frame(assist, &guest, size);
            let snapshot = guest
                .is_active()
                .then(|| snapshot_frame(&assist.ring, size));
            let cipher = guest.cipher.clone();
            assist.guests.insert(connection_id.to_string(), guest);
            Some((cipher, state_frame, snapshot))
        }
    };
    match admitted {
        Some((cipher, state_frame, snapshot)) => {
            let _ = send_to_guest(
                client,
                inner,
                assist_id,
                connection_id,
                &cipher,
                &state_frame,
            )
            .await;
            if let Some(snapshot) = snapshot {
                let _ = send_to_guest(client, inner, assist_id, connection_id, &cipher, &snapshot)
                    .await;
            }
            report_event(
                client.clone(),
                Arc::clone(inner),
                assist_id.to_string(),
                "guest_admitted",
                connection_id.to_string(),
                json!({"client": "unknown"}),
            );
            let _ = app.emit("assist-changed", ());
        }
        None => {
            let _ = send_frame(
                client,
                inner,
                assist_id,
                json!({"kind": "PAKE_FAILED", "connection_id": connection_id}),
            )
            .await;
            report_event(
                client.clone(),
                Arc::clone(inner),
                assist_id.to_string(),
                "pake_failed",
                connection_id.to_string(),
                json!({}),
            );
            check_lock(client, inner, app, assist_id).await;
        }
    }
}

/// Three failed guesses end the session locally and tell the server (which
/// independently locks after the same count).
async fn check_lock(
    client: &reqwest::Client,
    inner: &Arc<Mutex<BridgeInner>>,
    app: &ServiceContext,
    assist_id: &str,
) {
    let lock = inner
        .lock()
        .ok()
        .and_then(|mut g| {
            g.assist.as_mut().map(|a| {
                if a.failed_attempts >= MAX_FAILED_ATTEMPTS && !a.locked {
                    a.locked = true;
                    true
                } else {
                    false
                }
            })
        })
        .unwrap_or(false);
    if lock {
        let _ = app.emit("assist-locked", ());
        report_event(
            client.clone(),
            Arc::clone(inner),
            assist_id.to_string(),
            "locked",
            String::new(),
            json!({}),
        );
        // Leave the state in place briefly so the UI can show "locked";
        // housekeeping tears it down.
    }
}

async fn handle_guest_envelope(
    client: &reqwest::Client,
    inner: &Arc<Mutex<BridgeInner>>,
    port: &Arc<dyn SharedSessionPort>,
    app: &ServiceContext,
    assist_id: &str,
    connection_id: &str,
    frame: &serde_json::Value,
) {
    let cipher = inner.lock().ok().and_then(|g| {
        g.assist.as_ref().and_then(|a| {
            a.guests
                .get(connection_id)
                .map(|guest| guest.cipher.clone())
        })
    });
    let Some(cipher) = cipher else { return };
    let Ok(inner_frame) = cipher.decrypt(assist_id, connection_id, DIRECTION_GUEST, frame) else {
        return;
    };
    let kind = inner_frame
        .get("kind")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if kind != "ASSIST_HELLO" {
        let active = inner
            .lock()
            .ok()
            .and_then(|guard| {
                guard.assist.as_ref().and_then(|assist| {
                    assist
                        .guests
                        .get(connection_id)
                        .map(|guest| guest.is_active())
                })
            })
            .unwrap_or(false);
        if !active {
            return;
        }
    }
    match kind {
        "ASSIST_HELLO" => {
            let knock = {
                let Ok(mut guard) = inner.lock() else { return };
                let Some(assist) = guard.assist.as_mut() else {
                    return;
                };
                let Some(guest) = assist.guests.get_mut(connection_id) else {
                    return;
                };
                guest.client = inner_frame
                    .get("client")
                    .and_then(|v| v.as_str())
                    .filter(|c| matches!(*c, "web" | "auraterm"))
                    .unwrap_or("unknown")
                    .to_string();
                guest.display_name = inner_frame
                    .get("display_name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(32)
                    .collect();
                guest.hello_seen = true;
                matches!(guest.state, GuestState::PendingApproval).then(|| KnockEvent {
                    connection_id: connection_id.to_string(),
                    display_name: guest.display_name.clone(),
                    client: guest.client.clone(),
                    fingerprint: guest.fingerprint.clone(),
                    kind: "join".into(),
                })
            };
            if let Some(knock) = knock {
                let _ = app.emit("assist-guest-knock", knock);
            }
            let _ = app.emit("assist-changed", ());
        }
        "CONTROL_REQUEST" => {
            let action = {
                let Ok(mut guard) = inner.lock() else { return };
                let Some(assist) = guard.assist.as_mut() else {
                    return;
                };
                let policy = assist.policy.control;
                let Some(guest) = assist.guests.get_mut(connection_id) else {
                    return;
                };
                if !guest.is_active() || policy == ControlPolicy::ViewOnly {
                    None
                } else if policy == ControlPolicy::AutoGrant {
                    Some(true)
                } else {
                    guest.control_requested = true;
                    Some(false)
                }
                .map(|auto| {
                    (
                        auto,
                        KnockEvent {
                            connection_id: connection_id.to_string(),
                            display_name: guest.display_name.clone(),
                            client: guest.client.clone(),
                            fingerprint: guest.fingerprint.clone(),
                            kind: "control".into(),
                        },
                    )
                })
            };
            match action {
                Some((true, _)) => {
                    let expires =
                        Some(SystemTime::now() + Duration::from_secs(DEFAULT_CONTROL_SECS));
                    let _ = set_role(
                        client,
                        inner,
                        app,
                        connection_id,
                        GuestState::Controller {
                            expires_at: expires,
                        },
                        false,
                    )
                    .await;
                }
                Some((false, knock)) => {
                    let _ = app.emit("assist-guest-knock", knock);
                    let _ = app.emit("assist-changed", ());
                }
                None => {
                    let frame = json!({"kind": "CONTROL_REVOKE", "reason": "view_only"});
                    let _ = send_to_guest(client, inner, assist_id, connection_id, &cipher, &frame)
                        .await;
                }
            }
        }
        "CONTROL_RELEASE" => {
            let _ = set_role(client, inner, app, connection_id, GuestState::Viewer, false).await;
        }
        "INPUT" => {
            let validated = {
                let Ok(mut guard) = inner.lock() else { return };
                let Some(assist) = guard.assist.as_mut() else {
                    return;
                };
                let fence = assist.fence;
                let local = assist.local_session_id.clone();
                let protocol = assist.protocol;
                let Some(guest) = assist.guests.get_mut(connection_id) else {
                    return;
                };
                let live = match guest.state {
                    GuestState::Controller { expires_at } => {
                        expires_at.is_none_or(|t| t > SystemTime::now())
                    }
                    _ => false,
                };
                if !live || inner_frame.get("fence").and_then(|v| v.as_u64()) != Some(fence) {
                    None
                } else {
                    let data = inner_frame
                        .get("data_hex")
                        .and_then(|v| v.as_str())
                        .and_then(|hex| decode_hex(hex).ok())
                        .filter(|bytes| !bytes.is_empty() && bytes.len() <= MAX_TX_BYTES);
                    data.map(|bytes| {
                        (
                            local,
                            protocol,
                            bytes,
                            fence,
                            inner_frame
                                .get("input_seq")
                                .and_then(|v| v.as_u64())
                                .unwrap_or(0),
                        )
                    })
                }
            };
            let Some((local, protocol, bytes, fence, input_seq)) = validated else {
                return;
            };
            let byte_count = bytes.len();
            if port.write_tx(protocol, &local, &bytes).await.is_err() {
                return;
            }
            let _ = app.emit(
                "cloud-bridge-remote-tx",
                RemoteTxEvent {
                    local_session_id: local,
                    byte_count,
                    fence,
                },
            );
            let ack = json!({"kind": "INPUT_ACK", "input_seq": input_seq, "fence": fence, "byte_count": byte_count});
            let _ = send_to_guest(client, inner, assist_id, connection_id, &cipher, &ack).await;
        }
        _ => {}
    }
}

async fn handle_guest_close(
    client: &reqwest::Client,
    inner: &Arc<Mutex<BridgeInner>>,
    app: &ServiceContext,
    assist_id: &str,
    connection_id: &str,
) {
    let (removed, abandoned) = {
        let Ok(mut guard) = inner.lock() else { return };
        let Some(assist) = guard.assist.as_mut() else {
            return;
        };
        // A guest that got PAKE_B and vanished without confirming almost
        // certainly saw its own confirmation check fail (wrong code) — with
        // the host sending cB first, that is the only way a guessing guest
        // ever ends, so it must count as a failed attempt.
        let abandoned = assist.pending_pake.remove(connection_id).is_some();
        if abandoned {
            assist.failed_attempts += 1;
        }
        let removed = assist.guests.remove(connection_id);
        if removed
            .as_ref()
            .is_some_and(|g| matches!(g.state, GuestState::Controller { .. }))
        {
            assist.fence += 1;
        }
        (removed.is_some(), abandoned)
    };
    if abandoned {
        report_event(
            client.clone(),
            Arc::clone(inner),
            assist_id.to_string(),
            "pake_failed",
            connection_id.to_string(),
            json!({}),
        );
        check_lock(client, inner, app, assist_id).await;
    }
    if removed {
        report_event(
            client.clone(),
            Arc::clone(inner),
            assist_id.to_string(),
            "guest_left",
            connection_id.to_string(),
            json!({}),
        );
        let _ = app.emit("assist-changed", ());
    }
}

/// Drop handshakes that never confirmed within [`PAKE_TIMEOUT_SECS`] so they
/// stop holding a guest slot. Counted like an abandoned handshake: the
/// usual reason a guest never confirms is that its check of our
/// confirmation failed, i.e. it guessed the code wrong.
async fn expire_stalled_handshakes(
    client: &reqwest::Client,
    inner: &Arc<Mutex<BridgeInner>>,
    app: &ServiceContext,
    assist_id: &str,
) {
    let expired: Vec<String> = {
        let Ok(mut guard) = inner.lock() else { return };
        let Some(assist) = guard.assist.as_mut().filter(|a| a.assist_id == assist_id) else {
            return;
        };
        let deadline = Duration::from_secs(PAKE_TIMEOUT_SECS);
        let now = SystemTime::now();
        let expired: Vec<String> = assist
            .pending_pake
            .iter()
            .filter(|(_, pending)| {
                now.duration_since(pending.started_at)
                    .is_ok_and(|age| age > deadline)
            })
            .map(|(id, _)| id.clone())
            .collect();
        for connection_id in &expired {
            assist.pending_pake.remove(connection_id);
            assist.failed_attempts += 1;
        }
        expired
    };
    if expired.is_empty() {
        return;
    }
    for connection_id in expired {
        let _ = send_frame(
            client,
            inner,
            assist_id,
            json!({"kind": "PAKE_FAILED", "connection_id": connection_id}),
        )
        .await;
        report_event(
            client.clone(),
            Arc::clone(inner),
            assist_id.to_string(),
            "pake_failed",
            connection_id,
            json!({}),
        );
    }
    check_lock(client, inner, app, assist_id).await;
    let _ = app.emit("assist-changed", ());
}

// ── background tasks ────────────────────────────────────────────────────────

/// Fan the RX ring out to every admitted guest, like the Cloud Console
/// output pump but keyed on the assist session (which may switch tabs).
fn spawn_output_pump(client: reqwest::Client, inner: Arc<Mutex<BridgeInner>>, assist_id: String) {
    crate::runtime().spawn(async move {
        while let Some((ring, notify, targets, size)) = inner.lock().ok().and_then(|guard| {
            guard
                .assist
                .as_ref()
                .filter(|a| a.assist_id == assist_id)
                .map(|a| {
                    (
                        Arc::clone(&a.ring),
                        Arc::clone(&a.output_notify),
                        a.active_ciphers(),
                        guard.terminal_size(&a.local_session_id),
                    )
                })
        }) {
            let next = ring.lock().ok().and_then(|ring| {
                ring.chunks
                    .iter()
                    .find(|(seq, _)| *seq > ring.delivered_seq)
                    .cloned()
            });
            let Some((seq, bytes)) = next else {
                notify.notified().await;
                continue;
            };
            let expected = ring
                .lock()
                .map(|ring| ring.delivered_seq + 1)
                .unwrap_or(seq);
            if seq != expected {
                let snapshot = snapshot_frame(&ring, size);
                let snapshot_seq = snapshot
                    .get("snapshot_seq")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(seq);
                for (connection_id, cipher) in &targets {
                    let _ = send_to_guest(
                        &client,
                        &inner,
                        &assist_id,
                        connection_id,
                        cipher,
                        &snapshot,
                    )
                    .await;
                }
                if let Ok(mut ring) = ring.lock() {
                    ring.delivered_seq = snapshot_seq;
                };
                continue;
            }
            let output =
                json!({"kind": "OUTPUT", "output_seq": seq, "data_hex": encode_hex(&bytes)});
            for (connection_id, cipher) in &targets {
                let _ = send_to_guest(&client, &inner, &assist_id, connection_id, cipher, &output)
                    .await;
            }
            if let Ok(mut ring) = ring.lock() {
                ring.delivered_seq = ring.delivered_seq.max(seq);
            };
        }
    });
}

/// Expire pending approvals and control grants; tear down a locked session.
fn spawn_housekeeping(
    client: reqwest::Client,
    inner: Arc<Mutex<BridgeInner>>,
    app: ServiceContext,
    assist_id: String,
) {
    crate::runtime().spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(HOUSEKEEPING_SECS)).await;
            let now = SystemTime::now();
            let (alive, locked, expired_pending, expired_control) = {
                let Ok(guard) = inner.lock() else { break };
                let Some(assist) = guard.assist.as_ref().filter(|a| a.assist_id == assist_id) else {
                    break;
                };
                let expired_pending: Vec<String> = assist
                    .guests
                    .iter()
                    .filter(|(_, g)| matches!(g.state, GuestState::PendingApproval) && g.joined_at + Duration::from_secs(APPROVAL_TIMEOUT_SECS) < now)
                    .map(|(id, _)| id.clone())
                    .collect();
                let expired_control: Vec<String> = assist
                    .guests
                    .iter()
                    .filter(|(_, g)| matches!(g.state, GuestState::Controller { expires_at: Some(t) } if t < now))
                    .map(|(id, _)| id.clone())
                    .collect();
                (true, assist.locked, expired_pending, expired_control)
            };
            if !alive {
                break;
            }
            if locked {
                let port = app.state::<CloudBridgeState>().port.clone();
                let _ = stop_assist(&client, &inner, &port, &app, "locked".into(), true).await;
                break;
            }
            for connection_id in expired_pending {
                let _ = deny_guest(&client, &inner, &app, &connection_id, "approval_timeout").await;
            }
            expire_stalled_handshakes(&client, &inner, &app, &assist_id).await;
            for connection_id in expired_control {
                let _ = set_role(&client, &inner, &app, &connection_id, GuestState::Viewer, false).await;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    mod paired;

    #[test]
    fn iso_deadline_parses_to_epoch_seconds() {
        assert_eq!(parse_iso_seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_iso_seconds("2026-08-23T12:00:00Z"),
            Some(1_787_486_400)
        );
        assert_eq!(
            parse_iso_seconds("2026-08-23T12:00:00.123456Z"),
            Some(1_787_486_400)
        );
        assert_eq!(parse_iso_seconds("garbage"), None);
    }

    // ── end-to-end host handshake with a simulated guest ───────────────────

    use crate::cloud_bridge::test_support::install_fake_device;
    use crate::terminal_event_hub::TerminalEventHub;
    use async_trait::async_trait;

    struct FakePort {
        hub: Arc<TerminalEventHub>,
        written: Arc<Mutex<Vec<Vec<u8>>>>,
    }

    #[async_trait]
    impl SharedSessionPort for FakePort {
        async fn contains(&self, _protocol: SessionProtocol, _session_id: &str) -> bool {
            true
        }
        fn subscribe_rx(
            &self,
            session_id: &str,
            mut sink: Box<dyn FnMut(&TerminalEvent) + Send>,
        ) -> SubscriptionToken {
            self.hub.subscribe(session_id, move |event| sink(event))
        }
        fn unsubscribe_rx(&self, subscription: &SubscriptionToken) {
            self.hub.unsubscribe(subscription);
        }
        async fn write_tx(
            &self,
            _protocol: SessionProtocol,
            _session_id: &str,
            bytes: &[u8],
        ) -> Result<(), String> {
            self.written.lock().unwrap().push(bytes.to_vec());
            Ok(())
        }
    }

    struct Harness {
        app: crate::testsupport::Fixture,
        state: CloudBridgeState,
        port: Arc<dyn SharedSessionPort>,
        hub: Arc<TerminalEventHub>,
        written: Arc<Mutex<Vec<Vec<u8>>>>,
        outbound: tokio::sync::mpsc::Receiver<serde_json::Value>,
        secret: String,
    }

    const ASSIST_ID: &str = "assist-test-1";
    const LOCAL_ID: &str = "tab-1";

    fn harness(policy: ControlPolicy, approval_required: bool) -> Harness {
        // Unroutable base URL: event reports fail fast and silently.
        harness_at(policy, approval_required, "http://127.0.0.1:9")
    }

    fn harness_at(policy: ControlPolicy, approval_required: bool, base_url: &str) -> Harness {
        let hub = Arc::new(TerminalEventHub::new());
        let written = Arc::new(Mutex::new(Vec::new()));
        let port: Arc<dyn SharedSessionPort> = Arc::new(FakePort {
            hub: Arc::clone(&hub),
            written: Arc::clone(&written),
        });
        let state = CloudBridgeState::new(Arc::clone(&port));
        let outbound = install_fake_device(&state.inner, base_url);
        let secret = assist::generate_secret();
        let w = assist::derive_w(&secret, ASSIST_ID);
        let output_notify = Arc::new(tokio::sync::Notify::new());
        let (subscription, ring) = subscribe_ring(&port, LOCAL_ID, &output_notify);
        state
            .inner
            .lock()
            .unwrap()
            .terminal_sizes
            .insert(LOCAL_ID.into(), (120, 40));
        state.inner.lock().unwrap().assist = Some(AssistHost {
            assist_id: ASSIST_ID.into(),
            route_code: "BCDF".into(),
            secret: secret.clone(),
            w,
            local_session_id: LOCAL_ID.into(),
            protocol: SessionProtocol::Local,
            label: "build box".into(),
            subscription,
            ring,
            output_notify,
            policy: AssistPolicy {
                control: policy,
                approval_required,
                single_use: false,
                max_guests: 3,
            },
            follow_active_tab: false,
            guests: HashMap::new(),
            pending_pake: HashMap::new(),
            failed_attempts: 0,
            fence: 0,
            join_expires_at: SystemTime::now() + Duration::from_secs(600),
            join_url_base: "https://auraxlab.com/s".into(),
            max_duration_seconds: DEFAULT_MAX_DURATION_SECS,
            created_at: SystemTime::now(),
            locked: false,
        });
        Harness {
            app: crate::testsupport::Fixture::new(),
            state,
            port,
            hub,
            written,
            outbound,
            secret: secret.to_string(),
        }
    }

    impl Harness {
        async fn feed(&self, frame: serde_json::Value) {
            let handle = self.app.context.clone();
            handle_frame(
                &self.state.client,
                &self.state.inner,
                &self.port,
                &handle,
                &frame,
            )
            .await;
        }

        async fn next_frame(&mut self) -> serde_json::Value {
            tokio::time::timeout(Duration::from_secs(5), self.outbound.recv())
                .await
                .expect("host frame within 5s")
                .expect("transport open")
        }

        fn b64(bytes: &[u8]) -> String {
            URL_SAFE_NO_PAD.encode(bytes)
        }

        /// Run the guest side of SPAKE2 for `connection_id` with `secret`;
        /// returns the guest cipher when the host accepted it.
        async fn join(&mut self, connection_id: &str, secret: &str) -> Option<PeerCipher> {
            self.feed(json!({"kind": "ASSIST_INIT", "session_id": ASSIST_ID,
                "connection_id": connection_id, "protocol_version": 1}))
                .await;
            let w = assist::derive_w(secret, ASSIST_ID);
            let guest = assist::guest_pake(&w, ASSIST_ID, connection_id).unwrap();
            let share = *guest.share();
            self.feed(json!({"kind": "PAKE_A", "session_id": ASSIST_ID,
                "connection_id": connection_id, "protocol_version": 1,
                "pa": Self::b64(&share)}))
                .await;
            let reply = self.next_frame().await;
            let frame = &reply["frame"];
            if frame["kind"] == "PAKE_FAILED" {
                return None;
            }
            assert_eq!(frame["kind"], "PAKE_B");
            assert_eq!(frame["connection_id"], connection_id);
            let pb = URL_SAFE_NO_PAD
                .decode(frame["pb"].as_str().unwrap())
                .unwrap();
            let keys = guest.finish(&pb).unwrap();
            let confirm_b = URL_SAFE_NO_PAD
                .decode(frame["confirm_b"].as_str().unwrap())
                .unwrap();
            if !keys.verify_peer_confirmation(&confirm_b) {
                return None;
            }
            self.feed(json!({"kind": "PAKE_CONFIRM", "session_id": ASSIST_ID,
                "connection_id": connection_id,
                "confirm_a": Self::b64(keys.own_confirmation())}))
                .await;
            let key = assist::session_key(&keys, ASSIST_ID, connection_id);
            Some(PeerCipher::new(*key))
        }

        async fn next_plain(
            &mut self,
            connection_id: &str,
            cipher: &PeerCipher,
        ) -> serde_json::Value {
            let envelope = self.next_frame().await;
            let frame = &envelope["frame"];
            assert_eq!(frame["kind"], "E2EE_FRAME", "got {frame}");
            assert_eq!(frame["connection_id"], connection_id);
            cipher
                .decrypt(ASSIST_ID, connection_id, DIRECTION_HOST, frame)
                .unwrap()
        }

        async fn send_plain(
            &self,
            connection_id: &str,
            cipher: &PeerCipher,
            inner: serde_json::Value,
        ) {
            let mut envelope = cipher
                .encrypt(ASSIST_ID, connection_id, DIRECTION_GUEST, &inner)
                .unwrap();
            envelope["session_id"] = json!(ASSIST_ID);
            self.feed(envelope).await;
        }
    }

    #[test]
    fn guest_handshake_state_snapshot_input_and_resize() {
        crate::runtime().block_on(async {
            let mut h = harness(ControlPolicy::AutoGrant, false);
            let secret = h.secret.clone();
            let cipher = h
                .join("guest-1", &secret)
                .await
                .expect("correct code is admitted");

            // ASSIST_STATE (auto-grant → controller) then the snapshot with the real grid.
            let state = h.next_plain("guest-1", &cipher).await;
            assert_eq!(state["kind"], "ASSIST_STATE");
            assert_eq!(state["state"], "active");
            assert_eq!(state["role"], "controller");
            assert_eq!(state["cols"], 120);
            assert_eq!(state["rows"], 40);
            assert_eq!(state["fence"], 1);
            let fingerprint = state["fingerprint"].as_str().unwrap().to_string();
            assert_eq!(fingerprint.len(), 9);
            let snapshot = h.next_plain("guest-1", &cipher).await;
            assert_eq!(snapshot["kind"], "TERMINAL_SNAPSHOT");
            assert_eq!(snapshot["cols"], 120);

            // HELLO updates the guest label; the status view reflects it.
            h.send_plain(
                "guest-1",
                &cipher,
                json!({"kind": "ASSIST_HELLO", "client": "web", "display_name": "Ada"}),
            )
            .await;
            let view = h
                .state
                .inner
                .lock()
                .unwrap()
                .assist
                .as_ref()
                .unwrap()
                .status_view();
            assert_eq!(view.guests.len(), 1);
            assert_eq!(view.guests[0].display_name, "Ada");
            assert_eq!(view.guests[0].client, "web");
            assert_eq!(view.guests[0].role, "controller");
            assert_eq!(view.guests[0].fingerprint, fingerprint);

            // Live output reaches the guest through the pump.
            spawn_output_pump(
                h.state.client.clone(),
                Arc::clone(&h.state.inner),
                ASSIST_ID.into(),
            );
            h.hub.publish(
                LOCAL_ID,
                &TerminalEvent::Output(b"hello guest".to_vec().into()),
            );
            let output = h.next_plain("guest-1", &cipher).await;
            assert_eq!(output["kind"], "OUTPUT");
            assert_eq!(output["data_hex"], encode_hex(b"hello guest"));

            // INPUT with the current fence is written to the local session and acked.
            h.send_plain(
                "guest-1",
                &cipher,
                json!({"kind": "INPUT", "fence": 1, "input_seq": 1, "data_hex": "6c730a"}),
            )
            .await;
            let ack = h.next_plain("guest-1", &cipher).await;
            assert_eq!(ack["kind"], "INPUT_ACK");
            assert_eq!(ack["byte_count"], 3);
            assert_eq!(h.written.lock().unwrap().as_slice(), &[b"ls\n".to_vec()]);

            // Stale fence / revoked control: dropped silently.
            let handle = h.app.context.clone();
            set_role(
                &h.state.client,
                &h.state.inner,
                &handle,
                "guest-1",
                GuestState::Viewer,
                false,
            )
            .await
            .unwrap();
            let revoke = h.next_plain("guest-1", &cipher).await;
            assert_eq!(revoke["kind"], "CONTROL_REVOKE");
            let state = h.next_plain("guest-1", &cipher).await;
            assert_eq!(state["role"], "viewer");
            h.send_plain(
                "guest-1",
                &cipher,
                json!({"kind": "INPUT", "fence": 1, "input_seq": 2, "data_hex": "41"}),
            )
            .await;
            h.send_plain(
                "guest-1",
                &cipher,
                json!({"kind": "INPUT", "fence": 2, "input_seq": 3, "data_hex": "41"}),
            )
            .await;
            assert_eq!(h.written.lock().unwrap().len(), 1);

            // A viewer asking for control under auto-grant gets it back.
            h.send_plain("guest-1", &cipher, json!({"kind": "CONTROL_REQUEST"}))
                .await;
            let grant = h.next_plain("guest-1", &cipher).await;
            assert_eq!(grant["kind"], "CONTROL_GRANT");
            let fence = grant["fence"].as_u64().unwrap();
            assert!(fence >= 3);

            // Guest leaving advances the fence and clears it from the view.
            h.feed(
                json!({"kind": "E2EE_CLOSE", "session_id": ASSIST_ID, "connection_id": "guest-1"}),
            )
            .await;
            let guard = h.state.inner.lock().unwrap();
            let assist = guard.assist.as_ref().unwrap();
            assert!(assist.guests.is_empty());
            assert!(assist.fence > fence);
        });
    }

    #[test]
    fn wrong_code_fails_and_three_failures_lock_the_session() {
        crate::runtime().block_on(async {
            let mut h = harness(ControlPolicy::OnRequest, false);
            let secret = h.secret.clone();
            let wrong = if secret.starts_with('B') {
                "CCCCCCCC"
            } else {
                "BBBBBBBB"
            };
            for attempt in 1..=3 {
                // A wrong guess fails the guest's check of cB first (the host
                // sends its confirmation with PAKE_B); the guest then just
                // drops the connection. The host must still count that as a
                // failed attempt when the relay reports the close.
                let cid = format!("bad-{attempt}");
                assert!(h.join(&cid, wrong).await.is_none());
                h.feed(
                    json!({"kind": "E2EE_CLOSE", "session_id": ASSIST_ID, "connection_id": cid}),
                )
                .await;
            }
            {
                let guard = h.state.inner.lock().unwrap();
                let assist = guard.assist.as_ref().unwrap();
                assert_eq!(assist.failed_attempts, 3);
                assert!(assist.locked);
                assert!(assist.guests.is_empty());
            }
            // Locked: even the right code is refused at PAKE_A now, and a
            // confirmation for a connection that never got PAKE_B is ignored.
            assert!(h.join("late", &secret).await.is_none());
            h.feed(
                json!({"kind": "PAKE_CONFIRM", "session_id": ASSIST_ID, "connection_id": "late",
                "confirm_a": Harness::b64(&[0_u8; 32])}),
            )
            .await;
            assert!(
                tokio::time::timeout(Duration::from_millis(200), h.outbound.recv())
                    .await
                    .is_err()
            );
            assert_eq!(
                h.state
                    .inner
                    .lock()
                    .unwrap()
                    .assist
                    .as_ref()
                    .unwrap()
                    .failed_attempts,
                3
            );
        });
    }

    #[test]
    fn bogus_confirmation_is_refused_and_counted() {
        crate::runtime().block_on(async {
            let mut h = harness(ControlPolicy::OnRequest, false);
            let secret = h.secret.clone();
            let w = assist::derive_w(&secret, ASSIST_ID);
            let guest = assist::guest_pake(&w, ASSIST_ID, "bogus").unwrap();
            h.feed(json!({"kind": "ASSIST_INIT", "session_id": ASSIST_ID, "connection_id": "bogus", "protocol_version": 1})).await;
            h.feed(json!({"kind": "PAKE_A", "session_id": ASSIST_ID, "connection_id": "bogus", "protocol_version": 1,
                "pa": Harness::b64(guest.share())})).await;
            assert_eq!(h.next_frame().await["frame"]["kind"], "PAKE_B");
            h.feed(json!({"kind": "PAKE_CONFIRM", "session_id": ASSIST_ID, "connection_id": "bogus",
                "confirm_a": Harness::b64(&[0_u8; 32])})).await;
            let failed = h.next_frame().await;
            assert_eq!(failed["frame"]["kind"], "PAKE_FAILED");
            assert_eq!(failed["frame"]["connection_id"], "bogus");
            let guard = h.state.inner.lock().unwrap();
            let assist = guard.assist.as_ref().unwrap();
            assert_eq!(assist.failed_attempts, 1);
            assert!(!assist.locked);
            assert!(assist.guests.is_empty());
            assert!(assist.pending_pake.is_empty());
        });
    }

    #[test]
    fn approval_required_holds_the_guest_until_the_host_decides() {
        crate::runtime().block_on(async {
            let mut h = harness(ControlPolicy::OnRequest, true);
            let secret = h.secret.clone();
            let cipher = h.join("guest-2", &secret).await.unwrap();
            let state = h.next_plain("guest-2", &cipher).await;
            assert_eq!(state["state"], "pending_approval");
            let handle = h.app.context.clone();
            assert!(set_role(
                &h.state.client,
                &h.state.inner,
                &handle,
                "guest-2",
                GuestState::Viewer,
                false
            )
            .await
            .is_err());
            h.send_plain(
                "guest-2",
                &cipher,
                json!({"kind": "ASSIST_HELLO", "client": "web", "display_name": "Pending"}),
            )
            .await;
            h.send_plain("guest-2", &cipher, json!({"kind": "CONTROL_RELEASE"}))
                .await;
            h.send_plain("guest-2", &cipher, json!({"kind": "CONTROL_REQUEST"}))
                .await;
            h.send_plain(
                "guest-2",
                &cipher,
                json!({"kind": "INPUT", "fence": 0, "input_seq": 1, "data_hex": "41"}),
            )
            .await;
            {
                let guard = h.state.inner.lock().unwrap();
                let guest = &guard.assist.as_ref().unwrap().guests["guest-2"];
                assert!(
                    matches!(guest.state, GuestState::PendingApproval),
                    "guest frames must not bypass host approval"
                );
                assert_eq!(guest.display_name, "Pending");
                assert!(!guest.control_requested);
            }
            assert!(h.written.lock().unwrap().is_empty());
            // No snapshot and no output before approval.
            spawn_output_pump(
                h.state.client.clone(),
                Arc::clone(&h.state.inner),
                ASSIST_ID.into(),
            );
            h.hub.publish(
                LOCAL_ID,
                &TerminalEvent::Output(b"secret output".to_vec().into()),
            );
            assert!(
                tokio::time::timeout(Duration::from_millis(300), h.outbound.recv())
                    .await
                    .is_err()
            );

            let handle = h.app.context.clone();
            set_role(
                &h.state.client,
                &h.state.inner,
                &handle,
                "guest-2",
                GuestState::Viewer,
                true,
            )
            .await
            .unwrap();
            let state = h.next_plain("guest-2", &cipher).await;
            assert_eq!(
                (state["state"].as_str(), state["role"].as_str()),
                (Some("active"), Some("viewer"))
            );
            let snapshot = h.next_plain("guest-2", &cipher).await;
            assert_eq!(snapshot["kind"], "TERMINAL_SNAPSHOT");
            assert_eq!(snapshot["data_hex"], encode_hex(b"secret output"));

            // Denying a pending guest is only valid while pending.
            assert!(set_role(
                &h.state.client,
                &h.state.inner,
                &handle,
                "guest-2",
                GuestState::Viewer,
                true
            )
            .await
            .is_err());
            deny_guest(
                &h.state.client,
                &h.state.inner,
                &handle,
                "guest-2",
                "kicked",
            )
            .await
            .unwrap();
            let denied = h.next_plain("guest-2", &cipher).await;
            assert_eq!(denied["state"], "denied");
            assert!(h
                .state
                .inner
                .lock()
                .unwrap()
                .assist
                .as_ref()
                .unwrap()
                .guests
                .is_empty());
        });
    }

    impl Harness {
        fn set_capacity(&self, single_use: bool, max_guests: usize) {
            let mut guard = self.state.inner.lock().unwrap();
            let policy = &mut guard.assist.as_mut().unwrap().policy;
            policy.single_use = single_use;
            policy.max_guests = max_guests;
        }

        /// First half of a join: PAKE_A only. Returns the guest's PAKE state
        /// when the host answered with PAKE_B, None on PAKE_FAILED.
        async fn start_join(
            &mut self,
            connection_id: &str,
        ) -> Option<(crate::pake::Spake2Keys, Vec<u8>)> {
            let w = assist::derive_w(&self.secret, ASSIST_ID);
            let guest = assist::guest_pake(&w, ASSIST_ID, connection_id).unwrap();
            self.feed(json!({"kind": "PAKE_A", "session_id": ASSIST_ID,
                "connection_id": connection_id, "protocol_version": 1,
                "pa": Self::b64(guest.share())}))
                .await;
            let reply = self.next_frame().await;
            let frame = &reply["frame"];
            assert_eq!(frame["connection_id"], connection_id);
            if frame["kind"] == "PAKE_FAILED" {
                return None;
            }
            let pb = URL_SAFE_NO_PAD
                .decode(frame["pb"].as_str().unwrap())
                .unwrap();
            let keys = guest.finish(&pb).unwrap();
            let confirm_b = URL_SAFE_NO_PAD
                .decode(frame["confirm_b"].as_str().unwrap())
                .unwrap();
            Some((keys, confirm_b))
        }

        async fn finish_join(&mut self, connection_id: &str, keys: &crate::pake::Spake2Keys) {
            self.feed(json!({"kind": "PAKE_CONFIRM", "session_id": ASSIST_ID,
                "connection_id": connection_id,
                "confirm_a": Self::b64(keys.own_confirmation())}))
                .await;
        }

        /// Discard frames already queued for guests (state, snapshot…).
        async fn drain(&mut self) {
            while let Ok(Some(_)) =
                tokio::time::timeout(Duration::from_millis(100), self.outbound.recv()).await
            {
            }
        }

        fn guest_count(&self) -> usize {
            self.state
                .inner
                .lock()
                .unwrap()
                .assist
                .as_ref()
                .unwrap()
                .guests
                .len()
        }
    }

    #[test]
    fn single_use_counts_guests_still_in_the_handshake() {
        crate::runtime().block_on(async {
            let mut h = harness(ControlPolicy::OnRequest, false);
            h.set_capacity(true, 1);
            // Two guests race: both send PAKE_A before either confirms.
            let (first, _) = h
                .start_join("racer-1")
                .await
                .expect("first guest gets PAKE_B");
            assert!(
                h.start_join("racer-2").await.is_none(),
                "single-use share admitted a second handshake"
            );
            h.finish_join("racer-1", &first).await;
            assert_eq!(h.guest_count(), 1);
        });
    }

    #[test]
    fn max_guests_counts_guests_still_in_the_handshake() {
        crate::runtime().block_on(async {
            let mut h = harness(ControlPolicy::OnRequest, false);
            h.set_capacity(false, 2);
            let (a, _) = h.start_join("g-a").await.unwrap();
            let (b, _) = h.start_join("g-b").await.unwrap();
            assert!(
                h.start_join("g-c").await.is_none(),
                "third concurrent handshake exceeded max_guests"
            );
            h.finish_join("g-a", &a).await;
            h.finish_join("g-b", &b).await;
            assert_eq!(h.guest_count(), 2);
            h.drain().await;
            // A slot freed by a guest leaving is available again.
            h.feed(json!({"kind": "E2EE_CLOSE", "session_id": ASSIST_ID, "connection_id": "g-a"}))
                .await;
            assert!(h.start_join("g-d").await.is_some());
        });
    }

    #[test]
    fn a_stalled_handshake_does_not_hold_a_slot_forever() {
        crate::runtime().block_on(async {
            let mut h = harness(ControlPolicy::OnRequest, false);
            h.set_capacity(true, 1);
            assert!(h.start_join("staller").await.is_some());
            // Age the handshake past its deadline and run housekeeping.
            {
                let mut guard = h.state.inner.lock().unwrap();
                let pending = guard
                    .assist
                    .as_mut()
                    .unwrap()
                    .pending_pake
                    .get_mut("staller")
                    .unwrap();
                pending.started_at -= Duration::from_secs(PAKE_TIMEOUT_SECS + 1);
            }
            let handle = h.app.context.clone();
            expire_stalled_handshakes(&h.state.client, &h.state.inner, &handle, ASSIST_ID).await;
            let failed = h.next_frame().await;
            assert_eq!(failed["frame"]["kind"], "PAKE_FAILED");
            assert_eq!(failed["frame"]["connection_id"], "staller");
            {
                let guard = h.state.inner.lock().unwrap();
                let assist = guard.assist.as_ref().unwrap();
                assert!(assist.pending_pake.is_empty());
                // Like an abandoned handshake, it counts as a failed guess.
                assert_eq!(assist.failed_attempts, 1);
            }
            let (keys, _) = h.start_join("next").await.expect("slot is free again");
            h.finish_join("next", &keys).await;
            assert_eq!(h.guest_count(), 1);
        });
    }

    #[test]
    fn hex_decoding_rejects_odd_and_non_hex() {
        assert_eq!(decode_hex("410d0a").unwrap(), b"A\r\n");
        assert!(decode_hex("41f").is_err());
        assert!(decode_hex("zz").is_err());
        // Guest-controlled input: multi-byte text must not panic the host.
        assert!(decode_hex("aé0").is_err());
    }

    #[test]
    fn a_failed_server_end_is_retried_in_the_background() {
        // Fake AuraXLab whose first DELETE fails like a flaky network
        // would; later ones succeed.
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let base_url = format!("http://{}", server.server_addr().to_ip().unwrap());
        let deletes = Arc::new(Mutex::new(0_usize));
        let deletes_seen = Arc::clone(&deletes);
        std::thread::spawn(move || {
            for request in server.incoming_requests() {
                let status = if request.method() == &tiny_http::Method::Delete
                    && request.url().ends_with("/assist/sessions/assist-test-1")
                {
                    let mut count = deletes_seen.lock().unwrap();
                    *count += 1;
                    if *count == 1 {
                        503
                    } else {
                        200
                    }
                } else {
                    404
                };
                let _ = request
                    .respond(tiny_http::Response::from_string("{}").with_status_code(status));
            }
        });
        crate::runtime().block_on(async {
            let h = harness_at(ControlPolicy::OnRequest, false, &base_url);
            let handle = h.app.context.clone();
            let error = stop_assist(
                &h.state.client,
                &h.state.inner,
                &h.port,
                &handle,
                "host_ended".into(),
                true,
            )
            .await
            .expect_err("the failed DELETE is reported");
            assert!(error.contains("retrying"), "{error}");
            // Locally the share is over at once: no output, no guests.
            assert!(h.state.inner.lock().unwrap().assist.is_none());
            // The server is told as soon as it is reachable again.
            for _ in 0..100 {
                if *deletes.lock().unwrap() >= 2 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            assert_eq!(
                *deletes.lock().unwrap(),
                2,
                "the server end was not retried"
            );
        });
    }

    #[test]
    fn extend_pushes_the_server_deadline_out() {
        // Fake AuraXLab answering the extend call like the real coordinator
        // (max_duration = elapsed + seconds) and rejecting other paths.
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let base_url = format!("http://{}", server.server_addr().to_ip().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_by_server = Arc::clone(&seen);
        std::thread::spawn(move || {
            for mut request in server.incoming_requests() {
                let mut body = String::new();
                let _ = std::io::Read::read_to_string(&mut request.as_reader(), &mut body);
                seen_by_server
                    .lock()
                    .unwrap()
                    .push((request.url().to_string(), body.clone()));
                let payload: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
                let response = if request
                    .url()
                    .ends_with("/assist/sessions/assist-test-1/extend")
                {
                    let seconds = payload["seconds"].as_u64().unwrap_or(0);
                    tiny_http::Response::from_string(
                        json!({"assist_id": ASSIST_ID, "max_duration_seconds": 5 + seconds})
                            .to_string(),
                    )
                    .with_status_code(200)
                } else {
                    tiny_http::Response::from_string("{}").with_status_code(404)
                };
                let _ = request.respond(
                    response.with_header(
                        tiny_http::Header::from_bytes(
                            &b"Content-Type"[..],
                            &b"application/json"[..],
                        )
                        .unwrap(),
                    ),
                );
            }
        });
        crate::runtime().block_on(async {
            let h = harness_at(ControlPolicy::OnRequest, false, &base_url);
            let before = h
                .state
                .inner
                .lock()
                .unwrap()
                .assist
                .as_ref()
                .unwrap()
                .status_view();
            assert_eq!(
                before.expires_at,
                before.created_at + DEFAULT_MAX_DURATION_SECS
            );
            let handle = h.app.context.clone();
            let deadline = extend_assist(&h.state.client, &h.state.inner, &handle, 3600)
                .await
                .expect("extend succeeds");
            let after = h
                .state
                .inner
                .lock()
                .unwrap()
                .assist
                .as_ref()
                .unwrap()
                .status_view();
            assert_eq!(deadline, after.expires_at);
            assert_eq!(after.expires_at, after.created_at + 5 + 3600);
            {
                let seen = seen.lock().unwrap();
                assert_eq!(seen.len(), 1);
                assert!(seen[0].0.ends_with("/extend"), "{}", seen[0].0);
                assert_eq!(
                    serde_json::from_str::<serde_json::Value>(&seen[0].1).unwrap()["seconds"],
                    3600
                );
            }
            // Out-of-range requests are clamped, never rejected locally.
            let deadline = extend_assist(&h.state.client, &h.state.inner, &handle, 10)
                .await
                .expect("clamped extend");
            assert_eq!(deadline, after.created_at + 5 + 60);
        });
    }
}
