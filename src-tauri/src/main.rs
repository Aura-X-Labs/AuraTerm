// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
// The release profile aborts on panic (see Cargo.toml), so a stray `.unwrap()`
// in production code takes the whole app down. Tests are exempt via clippy.toml.
#![warn(clippy::unwrap_used)]

use base64::Engine as _;
#[cfg(unix)]
use std::ffi::CStr;

use serde::Serialize;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tauri::{command, AppHandle, Manager, State};

#[macro_use]
mod logging;
mod account;
mod ai;
mod cloud_sync;
mod cloud_sync_legacy;
mod cloud_bridge;
mod distribution;
mod e2ee;
mod pake;
mod peer_key_auth;
mod assist;
mod assist_host;
mod assist_client;
mod bookmark_share;
mod connection_test;
mod connections;
mod encryption;
mod keychain;
mod menu;
mod relay_client;
mod relay_provider;
mod remote_tab;
mod rfc2217;
mod serial;
mod serial_link;
mod serial_params;
mod settings;
mod ssh;
mod sync_merge;
mod telnet;
mod shared_session;
mod util;
mod window_bounds;
mod zmodem;

use auraterm_session_core::{pty_broker, terminal_event_hub};
use pty_broker::{
    CloseReason, OpenTerminalRequest, PortablePtyAdapter, PtyBroker, TerminalSize, LOCAL_OWNER,
};
use terminal_event_hub::{TerminalEvent, TerminalEventHub};

#[derive(Clone)]
struct AppState {
    /// Owns every local PTY session; shared seam for the Tauri UI today and
    /// the Cloud Console agent later.
    broker: Arc<PtyBroker>,
    /// Each local tab's Tauri UI adapters, retired when the tab's PTY closes.
    ui_adapters: Arc<Mutex<HashMap<String, Vec<terminal_event_hub::SubscriptionToken>>>>,
    startup_dir: Arc<Mutex<Option<String>>>,
}

impl AppState {
    fn retire_ui_adapter(&self, id: &str, subscription: &terminal_event_hub::SubscriptionToken) {
        self.broker.hub().unsubscribe(subscription);
        let mut adapters = self.ui_adapters.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(tokens) = adapters.get_mut(id) {
            tokens.retain(|token| token != subscription);
            if tokens.is_empty() {
                adapters.remove(id);
            }
        }
    }

    /// Unsubscribe every UI adapter of `id`. A closed session's stream runs on
    /// until its killed shell's reader sees EOF; an adapter left subscribed
    /// would emit that session's `pty-exit:<id>` and output to a restarted tab
    /// listening on the same id.
    fn retire_ui_adapters(&self, id: &str) {
        let tokens = self
            .ui_adapters
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id)
            .unwrap_or_default();
        for token in &tokens {
            self.broker.hub().unsubscribe(token);
        }
    }
}

#[derive(Clone, Serialize)]
pub(crate) struct PtyOutputEvent {
    id: String,
    data: String,
}

#[derive(Clone, Serialize)]
pub(crate) struct PtyExitEvent {
    id: String,
    message: String,
}

/// Detect default shell on Windows: Git Bash -> PowerShell -> CMD
fn detect_default_shell_windows() -> String {
    // 1. Check Git Bash in common locations
    let git_bash_paths = vec![
        r"C:\Program Files\Git\bin\bash.exe",
        r"C:\Program Files (x86)\Git\bin\bash.exe",
    ];

    for path in &git_bash_paths {
        if std::path::Path::new(path).exists() {
            return path.to_string();
        }
    }

    // 2. Check via ProgramFiles environment variable
    if let Ok(program_files) = std::env::var("ProgramFiles") {
        let git_bash = format!("{}\\Git\\bin\\bash.exe", program_files);
        if std::path::Path::new(&git_bash).exists() {
            return git_bash;
        }
    }

    if let Ok(program_files_x86) = std::env::var("ProgramFiles(x86)") {
        let git_bash = format!("{}\\Git\\bin\\bash.exe", program_files_x86);
        if std::path::Path::new(&git_bash).exists() {
            return git_bash;
        }
    }

    // 3. Fallback to CMD
    std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".to_string())
}

#[cfg(unix)]
fn detect_login_shell_unix() -> String {
    unsafe {
        let passwd = libc::getpwuid(libc::getuid());
        if !passwd.is_null() {
            let shell = CStr::from_ptr((*passwd).pw_shell);
            if let Ok(shell) = shell.to_str() {
                if !shell.trim().is_empty() {
                    return shell.to_string();
                }
            }
        }
    }

    std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string())
}

fn resolve_local_shell_path(app: &AppHandle) -> String {
    let settings = settings::get_settings(app.clone()).unwrap_or_default();

    if let Some(custom_shell) = settings.shell_path {
        if !custom_shell.trim().is_empty() {
            return custom_shell;
        }
    }

    if cfg!(target_os = "windows") {
        detect_default_shell_windows()
    } else {
        #[cfg(unix)]
        {
            detect_login_shell_unix()
        }

        #[cfg(not(unix))]
        {
            std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string())
        }
    }
}

fn user_home_dir() -> std::path::PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from)
        .or_else(|| {
            let drive = std::env::var_os("HOMEDRIVE")?;
            let path = std::env::var_os("HOMEPATH")?;
            let mut combined = std::path::PathBuf::from(drive);
            combined.push(path);
            Some(combined)
        })
        .unwrap_or_else(|| std::path::PathBuf::from("."))
}

fn expand_tilde_path(path: &str) -> std::path::PathBuf {
    if path == "~" {
        return user_home_dir();
    }
    if let Some(stripped) = path.strip_prefix("~/") {
        return user_home_dir().join(stripped);
    }
    std::path::PathBuf::from(path)
}

/// Local Tauri UI adapter: subscribes a session's raw output on the event hub
/// and keeps the historical behaviour — Zmodem routing, streaming UTF-8
/// decode, `pty-output:<id>` / `pty-exit:<id>` events — on the UI side of the
/// raw-byte seam. Zmodem protocol responses are written back through the
/// broker as trusted local input.
fn attach_tauri_ui_adapter(
    app: &AppHandle,
    broker: &Arc<PtyBroker>,
    zmodem: &zmodem::ZmodemState,
    id: &str,
) -> terminal_event_hub::SubscriptionToken {
    let app_handle = app.clone();
    let pty_id = id.to_string();
    let zmodem_state = zmodem.clone();
    let broker_weak = Arc::downgrade(broker);
    let mut decoder = util::Utf8StreamDecoder::new();
    broker.hub().subscribe(id, move |event| match event {
        TerminalEvent::Output(bytes) => {
            let (_, response) = util::pump_stream_chunk(
                &app_handle,
                &pty_id,
                &mut decoder,
                bytes,
                &zmodem_state,
            );
            if !response.is_empty() {
                if let Some(broker) = broker_weak.upgrade() {
                    let _ = broker.input(&pty_id, LOCAL_OWNER, &response, LOCAL_OWNER);
                }
            }
        }
        TerminalEvent::Exit(message) => {
            util::emit_pty_exit(&app_handle, &pty_id, message.clone());
        }
        TerminalEvent::Disconnected(_) | TerminalEvent::Reconnected => {}
    })
}

// Opening a PTY (fork/exec; ConPTY setup on Windows) is async so Tauri runs it
// off the main thread, where any stall freezes every window. Input, resize and
// close stay synchronous: they only queue bytes for the session's writer
// thread, make one ioctl or kill the child, so they never block, and
// synchronous commands keep the order the frontend sent them in (async ones
// run concurrently, so a close could otherwise land after the restart's open).
#[command]
async fn start_pty(
    app: AppHandle,
    state: State<'_, AppState>,
    zmodem: State<'_, zmodem::ZmodemState>,
    cols: u16,
    rows: u16,
    id: String,
    cwd: Option<String>,
) -> Result<String, String> {
    if !distribution::LOCAL_SHELL {
        return Err(distribution::LOCAL_SHELL_UNAVAILABLE.to_string());
    }
    // First, so a close_pty from a tab closed while the shell spawns cancels
    // this open instead of finding nothing to close.
    let ticket = state.broker.begin_open(&id);
    let shell_path = resolve_local_shell_path(&app);
    zmodem.reset_session(&id);
    // Subscribe before opening so the first prompt bytes cannot be missed,
    // and record the adapter before opening so a close retires it either way.
    let subscription = attach_tauri_ui_adapter(&app, &state.broker, zmodem.inner(), &id);
    state
        .ui_adapters
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entry(id.clone())
        .or_default()
        .push(subscription.clone());

    let request = OpenTerminalRequest {
        session_id: id.clone(),
        size: TerminalSize { cols, rows },
        shell_path,
        cwd,
    };
    if let Err(error) = state.broker.open_started(&ticket, request) {
        // Only our own subscription: when the id is still open, the others
        // belong to that live session.
        state.retire_ui_adapter(&id, &subscription);
        return Err(error);
    }

    Ok(id)
}

#[command]
fn write_pty_input(state: State<'_, AppState>, id: String, data: String) -> Result<(), String> {
    state
        .broker
        .input(&id, LOCAL_OWNER, data.as_bytes(), LOCAL_OWNER)
        .map(|_| ())
}

#[command]
fn write_pty_bytes(state: State<'_, AppState>, id: String, data: Vec<u8>) -> Result<(), String> {
    state
        .broker
        .input(&id, LOCAL_OWNER, &data, LOCAL_OWNER)
        .map(|_| ())
}

#[command]
fn resize_pty(state: State<'_, AppState>, id: String, cols: u16, rows: u16) -> Result<(), String> {
    state
        .broker
        .resize(&id, TerminalSize { cols, rows }, LOCAL_OWNER)
}

#[command]
fn close_pty(
    state: State<'_, AppState>,
    zmodem: State<'_, zmodem::ZmodemState>,
    id: String,
) -> Result<(), String> {
    // Before closing, so the killed shell's exit cannot reach the UI.
    state.retire_ui_adapters(&id);
    state.broker.close(&id, CloseReason::LocalRequest)?;
    zmodem.reset_session(&id);
    Ok(())
}

/// Credential-protection state the frontend queries on startup to decide
/// whether to prompt for a master password.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CredentialSecurityState {
    /// A master password is configured (vs. the device-local-key default).
    password_enabled: bool,
    /// Credentials are accessible right now without prompting.
    unlocked: bool,
    /// The master password is cached in the OS keychain for auto-unlock.
    remember_enabled: bool,
    /// This platform supports keychain storage (macOS / Windows).
    remember_available: bool,
}

#[command]
fn get_credential_security_state(
    app: AppHandle,
    master_state: State<'_, encryption::MasterPasswordState>,
) -> Result<CredentialSecurityState, String> {
    let settings = settings::get_settings(app)?;
    let password_enabled = settings.master_password_hash.is_some();
    Ok(CredentialSecurityState {
        password_enabled,
        unlocked: !password_enabled || master_state.is_unlocked(),
        remember_enabled: settings.remember_master_password,
        remember_available: keychain::is_available(),
    })
}

/// Try to unlock silently from the OS keychain (the "remember" feature).
/// Returns whether credentials are now accessible. Local-key mode is always
/// accessible, so it returns `true` with nothing to do.
#[command]
fn try_auto_unlock(
    app: AppHandle,
    master_state: State<'_, encryption::MasterPasswordState>,
) -> Result<bool, String> {
    if master_state.is_unlocked() {
        return Ok(true);
    }
    let settings = settings::get_settings(app)?;
    let Some(stored_hash) = settings.master_password_hash else {
        return Ok(true); // 无密码模式，无需解锁
    };
    if !settings.remember_master_password || !keychain::is_available() {
        return Ok(false);
    }
    let Some(password) = keychain::load_password()? else {
        return Ok(false);
    };
    if encryption::verify_master_password(&password, &stored_hash)? {
        master_state.set(password);
        Ok(true)
    } else {
        // 钥匙串里的密码已失效（例如主密码被改），清掉避免反复失败。
        let _ = keychain::clear();
        Ok(false)
    }
}

/// Enable a master password from the default no-password (local-key) mode.
/// Existing credentials are re-encrypted under the new password — never wiped.
#[command]
fn set_master_password(
    app: AppHandle,
    password: String,
    remember: bool,
    master_state: State<'_, encryption::MasterPasswordState>,
) -> Result<(), String> {
    use rand::Rng;

    let mut settings = settings::get_settings(app.clone())?;
    if settings.master_password_hash.is_some() {
        return Err("A master password is already set; use change_master_password.".to_string());
    }

    // 迁移而非清空：用当前的本地密钥解出现有凭据，再用新主密码重加密。
    let local_secret =
        encryption::CredentialSecret::LocalKey(encryption::load_or_create_local_key(&app)?);
    let store = encryption::load_encrypted_credentials(&app, &local_secret)?;

    let mut rng = rand::thread_rng();
    let salt: Vec<u8> = (0..32).map(|_| rng.gen()).collect();
    let password_hash = encryption::hash_master_password(&password, &salt)
        .map_err(|e| format!("Failed to hash password: {}", e))?;
    let pw_secret =
        encryption::CredentialSecret::Password(zeroize::Zeroizing::new(password.clone()));
    encryption::save_encrypted_credentials(&app, &store, &pw_secret)?;

    let remember = remember && keychain::is_available();
    settings.master_password_hash = Some(password_hash);
    settings.master_password_salt = Some(base64::engine::general_purpose::STANDARD.encode(&salt));
    settings.credentials_initialized = true;
    settings.remember_master_password = remember;
    settings::save_security_settings(app.clone(), &settings)?;

    if remember {
        keychain::store_password(&password)?;
    }
    master_state.set(password);
    Ok(())
}

/// Change an existing master password (re-encrypts the credential store).
#[command]
fn change_master_password(
    app: AppHandle,
    current_password: String,
    new_password: String,
    remember: bool,
    master_state: State<'_, encryption::MasterPasswordState>,
) -> Result<(), String> {
    use rand::Rng;

    let mut settings = settings::get_settings(app.clone())?;
    let Some(stored_hash) = settings.master_password_hash.clone() else {
        return Err("No master password is set.".to_string());
    };
    if !encryption::verify_master_password(&current_password, &stored_hash)? {
        return Err("Incorrect master password".to_string());
    }

    let old_secret =
        encryption::CredentialSecret::Password(zeroize::Zeroizing::new(current_password));
    let store = encryption::load_encrypted_credentials(&app, &old_secret)?;

    let mut rng = rand::thread_rng();
    let salt: Vec<u8> = (0..32).map(|_| rng.gen()).collect();
    let new_hash = encryption::hash_master_password(&new_password, &salt)?;
    let new_secret =
        encryption::CredentialSecret::Password(zeroize::Zeroizing::new(new_password.clone()));
    encryption::save_encrypted_credentials(&app, &store, &new_secret)?;

    let remember = remember && keychain::is_available();
    settings.master_password_hash = Some(new_hash);
    settings.master_password_salt = Some(base64::engine::general_purpose::STANDARD.encode(&salt));
    settings.remember_master_password = remember;
    settings::save_security_settings(app.clone(), &settings)?;

    if remember {
        keychain::store_password(&new_password)?;
    } else {
        let _ = keychain::clear();
    }
    // Drop the previous password's memoized derived keys.
    encryption::clear_kdf_cache();
    master_state.set(new_password);
    Ok(())
}

/// Remove the master password, switching back to device-local-key mode.
/// Existing credentials are re-encrypted under the local key — never wiped.
#[command]
fn disable_master_password(
    app: AppHandle,
    current_password: String,
    master_state: State<'_, encryption::MasterPasswordState>,
) -> Result<(), String> {
    let mut settings = settings::get_settings(app.clone())?;
    let Some(stored_hash) = settings.master_password_hash.clone() else {
        return Ok(()); // 已是无密码模式
    };
    if !encryption::verify_master_password(&current_password, &stored_hash)? {
        return Err("Incorrect master password".to_string());
    }

    let pw_secret =
        encryption::CredentialSecret::Password(zeroize::Zeroizing::new(current_password));
    let store = encryption::load_encrypted_credentials(&app, &pw_secret)?;
    let local_secret =
        encryption::CredentialSecret::LocalKey(encryption::load_or_create_local_key(&app)?);
    encryption::save_encrypted_credentials(&app, &store, &local_secret)?;

    settings.master_password_hash = None;
    settings.master_password_salt = None;
    settings.remember_master_password = false;
    settings::save_security_settings(app.clone(), &settings)?;
    let _ = keychain::clear();
    master_state.clear();
    encryption::clear_kdf_cache();
    Ok(())
}

/// Toggle whether the master password is cached in the OS keychain.
#[command]
fn set_remember_master_password(
    app: AppHandle,
    enabled: bool,
    master_state: State<'_, encryption::MasterPasswordState>,
) -> Result<(), String> {
    let mut settings = settings::get_settings(app.clone())?;
    if settings.master_password_hash.is_none() {
        return Err("No master password is set.".to_string());
    }
    if enabled {
        if !keychain::is_available() {
            return Err("Keychain is not available on this platform.".to_string());
        }
        let password = master_state.get()?;
        keychain::store_password(&password)?;
        settings.remember_master_password = true;
    } else {
        let _ = keychain::clear();
        settings.remember_master_password = false;
    }
    settings::save_security_settings(app.clone(), &settings)?;
    Ok(())
}

#[command]
fn verify_master_password(
    app: AppHandle,
    password: String,
    remember: bool,
    master_state: State<'_, encryption::MasterPasswordState>,
) -> Result<bool, String> {
    let mut settings = settings::get_settings(app.clone())?;

    let Some(stored_hash) = settings.master_password_hash.clone() else {
        return Err("Master password not set".to_string());
    };

    let ok = encryption::verify_master_password(&password, &stored_hash)?;
    if ok {
        if remember && keychain::is_available() {
            keychain::store_password(&password)?;
            settings.remember_master_password = true;
            settings::save_security_settings(app.clone(), &settings)?;
        }
        master_state.set(password);
    }
    Ok(ok)
}

/// 锁定主密码（清除会话缓存），下次访问凭据需要重新输入主密码。
#[command]
fn lock_master_password(
    master_state: State<'_, encryption::MasterPasswordState>,
) -> Result<(), String> {
    master_state.clear();
    encryption::clear_kdf_cache();
    Ok(())
}

#[command]
fn export_connections(
    app: AppHandle,
    password: String,
    master_state: State<'_, encryption::MasterPasswordState>,
) -> Result<String, String> {
    // 备份用用户提供的备份密码加密；读取本地库用当前解锁方式（主密码或本地密钥）。
    let secret = encryption::resolve_secret(&app, &master_state)?;
    encryption::export_credentials_backup(&app, &password, &secret)
}

#[command]
fn import_connections(
    app: AppHandle,
    password: String,
    encrypted_data: String,
    master_state: State<'_, encryption::MasterPasswordState>,
) -> Result<(), String> {
    let secret = encryption::resolve_secret(&app, &master_state)?;
    encryption::import_credentials_backup(&app, &password, &encrypted_data, &secret)
}

#[command]
fn append_to_log(path: String, content: String) -> Result<(), String> {
    let expanded = expand_tilde_path(&path);

    if let Some(parent) = expanded.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&expanded)
        .map_err(|e| e.to_string())?;
    file.write_all(content.as_bytes()).map_err(|e| e.to_string())?;
    Ok(())
}

#[derive(Serialize)]
struct VersionInfo {
    version: &'static str,
    build_time: &'static str,
}

#[command]
fn get_version_info() -> VersionInfo {
    VersionInfo {
        version: env!("CARGO_PKG_VERSION"),
        build_time: env!("BUILD_TIME"),
    }
}

#[command]
fn get_startup_dir(state: State<'_, AppState>) -> Option<String> {
    state.startup_dir.lock().ok().and_then(|guard| guard.clone())
}

/// The release profile builds with `panic = "abort"` and, on Windows, without
/// a console (`windows_subsystem` above), so a panic would otherwise vanish
/// without a trace. Append the panic message and location (plus a backtrace
/// when `RUST_BACKTRACE` is set) to `<app config dir>/panic.log` before the
/// default hook runs and the process aborts.
fn install_panic_log(app: &tauri::AppHandle) {
    let Ok(config_dir) = app.path().app_config_dir() else {
        return;
    };
    let log_path = config_dir.join("panic.log");
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let unix_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_secs())
            .unwrap_or(0);
        let mut entry = format!("[{unix_secs}] AuraTerm {} {info}\n", env!("CARGO_PKG_VERSION"));
        let backtrace = std::backtrace::Backtrace::capture();
        if backtrace.status() == std::backtrace::BacktraceStatus::Captured {
            entry.push_str(&backtrace.to_string());
            entry.push('\n');
        }
        // Nothing below may panic: a panic inside the hook aborts on the spot.
        let _ = std::fs::create_dir_all(&config_dir);
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
        {
            let _ = std::io::Write::write_all(&mut file, entry.as_bytes());
        }
        default_hook(info);
    }));
}

fn main() {
    // Parse command line arguments for startup directory
    let startup_dir = std::env::args()
        .nth(1)
        .filter(|arg| !arg.starts_with('-') && std::path::Path::new(arg).is_dir());

    let event_hub = Arc::new(TerminalEventHub::new());
    let serial_state = serial::SerialState::new(event_hub.clone());
    let ssh_state = ssh::SshState::new(event_hub.clone());
    let telnet_state = telnet::TelnetState::new(event_hub.clone());
    let app_state = AppState {
        broker: Arc::new(PtyBroker::new(Box::new(PortablePtyAdapter), event_hub.clone())),
        ui_adapters: Arc::new(Mutex::new(HashMap::new())),
        startup_dir: Arc::new(Mutex::new(startup_dir)),
    };
    let shared_port: Arc<dyn shared_session::SharedSessionPort> = Arc::new(
        shared_session::UnifiedSharedSessionPort::new(
            event_hub.clone(), serial_state.clone(), ssh_state.clone(),
            telnet_state.clone(), app_state.broker.clone(),
        ),
    );

    tauri::Builder::default()
        .setup(|_app| {
            install_panic_log(_app.handle());

            #[cfg(target_os = "macos")]
            menu::initialize(_app.handle())?;

            if let Err(error) = window_bounds::restore_main_window(_app.handle()) {
                crate::warn_log!("failed to restore saved window bounds: {error}");
            }
            window_bounds::watch_monitor_layout(_app.handle());

            Ok(())
        })
        .on_menu_event(menu::handle_menu_event)
        .on_window_event(window_bounds::handle_window_event)
        .manage(menu::MenuModelState::default())
        .manage(window_bounds::WindowPlacementState::default())
        .manage(app_state)
        .manage(ssh_state)
        .manage(ssh::ForwardingState::default())
        .manage(telnet_state)
        .manage(serial_state)
        .manage(cloud_bridge::CloudBridgeState::new(shared_port))
        .manage(assist_client::AssistClientState::default())
        .manage(relay_client::RelayClientState::default())
        .manage(zmodem::ZmodemState::default())
        .manage(encryption::MasterPasswordState::default())
        .manage(connections::ImportPlanState::default())
        .manage(ai::AiState::default())
        .invoke_handler(tauri::generate_handler![
            get_version_info,
            get_startup_dir,
            menu::set_menu_language,
            menu::sync_cloud_menu_state,
            start_pty,
            write_pty_input,
            write_pty_bytes,
            resize_pty,
            close_pty,
            ssh::start_ssh_pty,
            ssh::ssh_generate_key_pair,
            ssh::ssh_pick_private_key_file,
            ssh::write_ssh_pty_input,
            ssh::write_ssh_pty_bytes,
            ssh::resize_ssh_pty,
            ssh::close_ssh_pty,
            ssh::answer_ssh_mfa,
            ssh::answer_ssh_host_key_mismatch,
            ssh::ssh_list_known_hosts,
            ssh::ssh_delete_known_host,
            ssh::ssh_reset_known_hosts,
            ssh::answer_ssh_reconnect_choice,
            ssh::rename_ssh_session,
            ssh::ssh_list_remote_dir,
            ssh::ssh_create_remote_dir,
            ssh::ssh_remove_remote_entry,
            ssh::ssh_read_remote_text_file,
            ssh::ssh_write_remote_text_file,
            ssh::ssh_upload_file,
            ssh::ssh_download_file,
            ssh::ssh_cancel_transfer,
            ssh::ssh_start_tunnel,
            ssh::ssh_stop_tunnel,
            ssh::ssh_list_tunnels,
            ssh::ssh_test_connection,
            telnet::start_telnet_session,
            telnet::write_telnet_input,
            telnet::write_telnet_bytes,
            telnet::resize_telnet,
            telnet::close_telnet_session,
            telnet::telnet_test_connection,
            serial::list_serial_ports,
            serial::start_serial_session,
            serial::write_serial_input,
            serial::write_serial_bytes,
            serial::close_serial_session,
            serial::set_serial_params,
            serial::send_serial_break,
            serial::set_serial_signals,
            serial::purge_serial_buffers,
            serial::serial_test_connection,
            cloud_bridge::cloud_bridge_rotate_credential,
            cloud_bridge::cloud_bridge_share_session,
            cloud_bridge::cloud_bridge_stop_share,
            cloud_bridge::cloud_bridge_status,
            cloud_bridge::cloud_bridge_set_allow_remote_send,
            cloud_bridge::cloud_bridge_set_relay_policy,
            relay_provider::relay_provider_status,
            relay_provider::relay_respond_knock,
            relay_provider::relay_kick,
            relay_provider::relay_set_control,
            relay_provider::relay_revoke_all_control,
            relay_provider::relay_resolve_open,
            cloud_bridge::cloud_bridge_set_relay_targets,
            relay_client::relay_list_devices,
            relay_client::relay_connect,
            relay_client::relay_open,
            relay_client::write_relay_input,
            relay_client::relay_request_control,
            relay_client::relay_release_control,
            relay_client::close_relay_session,
            cloud_bridge::cloud_bridge_report_size,
            assist_host::assist_start,
            assist_host::assist_stop,
            assist_host::assist_status,
            assist_host::assist_respond_join,
            assist_host::assist_set_role,
            assist_host::assist_kick,
            assist_host::assist_revoke_all_control,
            assist_host::assist_switch_session,
            assist_host::assist_set_follow_active_tab,
            assist_host::assist_extend,
            assist_client::assist_join,
            assist_client::write_assist_input,
            assist_client::assist_request_control,
            assist_client::assist_release_control,
            assist_client::close_assist_session,
            zmodem::zmodem_start_send,
            zmodem::zmodem_cancel,
            settings::get_settings,
            settings::save_settings,
            get_credential_security_state,
            try_auto_unlock,
            set_master_password,
            change_master_password,
            disable_master_password,
            set_remember_master_password,
            verify_master_password,
            lock_master_password,
            export_connections,
            import_connections,
            connections::get_connections,
            connections::save_connection,
            connections::delete_connection,
            connections::touch_connection,
            connections::set_connection_pinned,
            connections::reorder_connections,
            connections::import_bookmarks,
            connections::preview_bookmark_import,
            connections::retarget_bookmark_import,
            connections::discard_bookmark_import,
            connections::apply_bookmark_import,
            connections::export_bookmarks,
            connections::export_group_bookmarks,
            bookmark_share::create_bookmark_share,
            bookmark_share::redeem_bookmark_share,
            bookmark_share::list_bookmark_shares,
            bookmark_share::revoke_bookmark_share,
            bookmark_share::remember_bookmark_subscription,
            bookmark_share::list_bookmark_subscriptions,
            bookmark_share::forget_bookmark_subscription,
            bookmark_share::refresh_bookmark_subscription,
            connections::delete_connections,
            connections::move_connections,
            connections::rename_group,
            connections::duplicate_connection,
            cloud_sync::get_sync_config,
            cloud_sync::set_sync_config,
            cloud_sync::acknowledge_legacy_provider_notice,
            cloud_sync_legacy::cloud_sync_migrate_legacy,
            cloud_sync::cloud_sync_push,
            cloud_sync::cloud_sync_pull,
            cloud_sync::cloud_sync_now,
            cloud_sync::cloud_sync_test_connection,
            cloud_sync::auraxlab_request_email_code,
            cloud_sync::auraxlab_verify_email_code,
            cloud_sync::auraxlab_register,
            account::auraxlab_account_state,
            account::auraxlab_account_refresh,
            account::auraxlab_account_restore,
            account::auraxlab_account_login,
            account::auraxlab_account_logout,
            account::auraxlab_account_delete,
            account::auraxlab_account_enable_console,
            account::auraxlab_account_pause_console,
            ai::ai_chat_start,
            ai::ai_chat_cancel,
            ai::ai_complete,
            ai::ai_test_connection,
            ai::ai_set_api_key,
            ai::ai_clear_api_key,
            ai::ai_has_api_key,
            append_to_log,
        ])
        .plugin(tauri_plugin_os::init())
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_dialog::init())
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
