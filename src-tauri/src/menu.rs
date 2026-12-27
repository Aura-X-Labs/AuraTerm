//! Native menu state, macOS menubar construction and menu event dispatch.

use std::sync::Mutex;

use tauri::{command, menu::MenuEvent, AppHandle, Emitter, Manager, State};

#[cfg(target_os = "macos")]
use crate::{distribution, settings};

/// Everything the native menubar renders beyond static labels: the UI locale
/// plus the Cloud menu's account / toggle state. The frontend keeps it fresh
/// via `set_menu_language` and `sync_cloud_menu_state`; each update rebuilds
/// the menu (macOS only), which is how checkmarks and the Sign In / My
/// Account swap stay canonical.
#[derive(Default)]
struct MenuModel {
    locale: String,
    cloud_signed_in: bool,
    cloud_console_on: bool,
    cloud_remote_send_on: bool,
    /// The Live Relay master gate, mirrored so its checkmark stays canonical.
    relay_enabled: bool,
}

#[derive(Default)]
pub(crate) struct MenuModelState(Mutex<MenuModel>);

/// Build the native macOS menubar from the menu model (`locale` is `"en"` or
/// `"zh-CN"`; anything else falls back to English). Keep the item IDs and
/// accelerators stable across languages — only visible text and check state
/// change.
#[cfg(target_os = "macos")]
fn build_app_menu(
    app: &AppHandle,
    model: &MenuModel,
) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{CheckMenuItem, MenuBuilder, MenuItem, PredefinedMenuItem, SubmenuBuilder};

    let zh = model.locale == "zh-CN";
    // Pick the Chinese label when the locale is zh-CN, otherwise English.
    let l = |en: &'static str, cn: &'static str| -> &'static str { if zh { cn } else { en } };

    let new_window_item = MenuItem::with_id(app, "menu-new-window", l("New Window", "新建窗口"), true, Some("Cmd+N"))?;
    let close_window_item = MenuItem::with_id(app, "menu-close-window", l("Close Window", "关闭窗口"), true, Some("Cmd+W"))?;
    let minimize_item = MenuItem::with_id(app, "minimize", l("Minimize", "最小化"), true, Some("Cmd+M"))?;
    let zoom_item = MenuItem::with_id(app, "maximize", l("Zoom", "缩放"), true, None::<&str>)?;

    let new_local_item = MenuItem::with_id(app, "menu-new-local", l("Local Shell", "本地终端"), true, None::<&str>)?;
    let new_ssh_item = MenuItem::with_id(app, "menu-new-ssh", l("SSH", "SSH"), true, None::<&str>)?;
    let new_telnet_item = MenuItem::with_id(app, "menu-new-telnet", l("Telnet", "Telnet"), true, None::<&str>)?;
    let new_serial_item = MenuItem::with_id(app, "menu-new-serial", l("Serial", "串口"), true, None::<&str>)?;
    let new_rfc2217_item = MenuItem::with_id(app, "menu-new-rfc2217", l("Network Serial", "网络串口"), true, None::<&str>)?;
    let new_raw_tcp_item = MenuItem::with_id(app, "menu-new-raw-tcp", l("Raw TCP", "裸 TCP"), true, None::<&str>)?;
    let close_tab_item = MenuItem::with_id(app, "menu-close-tab", l("Close Tab", "关闭标签页"), true, None::<&str>)?;
    let settings_item = MenuItem::with_id(app, "menu-open-settings", l("Settings", "设置"), true, None::<&str>)?;

    // Live Sync menu: account → sync → Console → Share → Relay. One account
    // entry whose label follows the sign-in state; the toggles render as
    // checkmarks fed by `sync_cloud_menu_state`.
    let account_item = MenuItem::with_id(
        app,
        "menu-open-account",
        if model.cloud_signed_in { l("My Account…", "我的账户…") } else { l("Sign In…", "登录…") },
        true,
        None::<&str>,
    )?;
    let sync_now_item = MenuItem::with_id(app, "menu-sync-now", l("Sync Now", "立即同步"), true, None::<&str>)?;
    let sync_settings_item = MenuItem::with_id(app, "menu-open-cloud-sync", l("Sync Settings…", "同步设置…"), true, None::<&str>)?;
    let cloud_console_item = CheckMenuItem::with_id(
        app,
        "menu-toggle-cloud-console",
        "Live Console",
        true,
        model.cloud_console_on,
        None::<&str>,
    )?;
    let remote_send_item = CheckMenuItem::with_id(
        app,
        "menu-toggle-remote-send",
        l("Allow Remote Send", "允许远程发送"),
        true,
        model.cloud_remote_send_on,
        None::<&str>,
    )?;
    let remote_assist_item = MenuItem::with_id(app, "menu-remote-assist", l("Live Share…", "Live Share…"), true, None::<&str>)?;
    let join_assist_item = MenuItem::with_id(app, "menu-join-assist", l("Join Live Share…", "加入 Live Share…"), true, None::<&str>)?;
    let console_web_item = MenuItem::with_id(app, "menu-open-console-web", l("Open Live Console on the web…", "打开 Live Console 网页…"), true, None::<&str>)?;
    // Live Relay: the outbound entry, the inbound master gate, and the panic
    // button. Same three the in-app titlebar menu and the palette expose.
    let live_relay_item = MenuItem::with_id(app, "menu-live-relay", l("Live Relay: connect to my devices…", "Live Relay：连接我的设备…"), true, None::<&str>)?;
    let relay_enabled_item = CheckMenuItem::with_id(
        app,
        "menu-toggle-relay-enabled",
        l("Allow my devices to attach here", "允许本账号设备接入本机"),
        true,
        model.relay_enabled,
        None::<&str>,
    )?;
    let relay_revoke_item = MenuItem::with_id(app, "menu-live-relay-revoke", l("Take control back from every device", "收回全部设备的控制权"), true, None::<&str>)?;

    let toggle_bookmarks_item = MenuItem::with_id(app, "menu-toggle-bookmarks", l("Toggle Bookmarks", "切换书签栏"), true, None::<&str>)?;
    let bookmark_manager_item = MenuItem::with_id(app, "menu-bookmark-manager", l("Bookmark Manager…", "书签管理…"), true, None::<&str>)?;
    let command_palette_item = MenuItem::with_id(app, "menu-open-command-palette", l("Command Palette", "命令面板"), true, Some("Cmd+Shift+P"))?;
    let toggle_remote_files_item = MenuItem::with_id(app, "menu-toggle-remote-files", l("Toggle Remote Files", "切换远程文件"), true, None::<&str>)?;
    let toggle_tunnels_item = MenuItem::with_id(app, "menu-toggle-tunnels", l("Port Forwarding…", "端口转发…"), true, None::<&str>)?;
    let increase_font_size_item = MenuItem::with_id(app, "menu-increase-font-size", l("Increase Terminal Font Size", "增大终端字号"), true, Some("Cmd+="))?;
    let decrease_font_size_item = MenuItem::with_id(app, "menu-decrease-font-size", l("Decrease Terminal Font Size", "减小终端字号"), true, Some("Cmd+-"))?;
    let reset_font_size_item = MenuItem::with_id(app, "menu-reset-font-size", l("Reset Terminal Font Size", "重置终端字号"), true, Some("Cmd+0"))?;
    let exit_item = MenuItem::with_id(app, "exit", l("Exit", "退出"), true, None::<&str>)?;
    let about_item = MenuItem::with_id(app, "about", l("About AuraTerm", "关于 AuraTerm"), true, None::<&str>)?;
    let fullscreen_item = PredefinedMenuItem::fullscreen(app, None)?;

    let undo_item = PredefinedMenuItem::undo(app, None)?;
    let redo_item = PredefinedMenuItem::redo(app, None)?;
    let cut_item = PredefinedMenuItem::cut(app, None)?;
    let copy_item = PredefinedMenuItem::copy(app, None)?;
    let paste_item = PredefinedMenuItem::paste(app, None)?;
    let select_all_item = PredefinedMenuItem::select_all(app, None)?;

    let mut new_session_menu = SubmenuBuilder::new(app, l("New Session", "新建会话"));
    if distribution::LOCAL_SHELL {
        new_session_menu = new_session_menu.item(&new_local_item);
    }
    let new_session_menu = new_session_menu
        .item(&new_ssh_item)
        .item(&new_telnet_item)
        .item(&new_serial_item)
        .item(&new_rfc2217_item)
        .item(&new_raw_tcp_item)
        .build()?;

    let file_menu = SubmenuBuilder::new(app, l("File", "文件"))
        .item(&new_session_menu)
        .item(&close_tab_item)
        .separator()
        .item(&settings_item)
        .separator()
        .item(&exit_item)
        .build()?;
    let edit_menu = SubmenuBuilder::new(app, l("Edit", "编辑"))
        .item(&undo_item)
        .item(&redo_item)
        .separator()
        .item(&cut_item)
        .item(&copy_item)
        .item(&paste_item)
        .item(&select_all_item)
        .build()?;
    let view_menu = SubmenuBuilder::new(app, l("View", "视图"))
        .item(&toggle_bookmarks_item)
        .item(&bookmark_manager_item)
        .item(&command_palette_item)
        .separator()
        .item(&increase_font_size_item)
        .item(&decrease_font_size_item)
        .item(&reset_font_size_item)
        .separator()
        .item(&fullscreen_item)
        .build()?;
    let tools_menu = SubmenuBuilder::new(app, l("Tools", "工具"))
        .item(&toggle_remote_files_item)
        .item(&toggle_tunnels_item)
        .build()?;
    let cloud_menu = SubmenuBuilder::new(app, l("Live Sync", "Live Sync"))
        .item(&account_item)
        .separator()
        .item(&sync_now_item)
        .item(&sync_settings_item)
        .separator()
        .item(&cloud_console_item)
        .item(&remote_send_item)
        .item(&console_web_item)
        .separator()
        .item(&remote_assist_item)
        .item(&join_assist_item)
        .separator()
        .item(&live_relay_item)
        .item(&relay_enabled_item)
        .item(&relay_revoke_item)
        .build()?;
    let window_menu = SubmenuBuilder::new(app, l("Window", "窗口"))
        .item(&new_window_item)
        .item(&close_window_item)
        .separator()
        .item(&minimize_item)
        .item(&zoom_item)
        .build()?;
    let help_menu = SubmenuBuilder::new(app, l("Help", "帮助"))
        .item(&about_item)
        .build()?;
    MenuBuilder::new(app)
        .item(&file_menu)
        .item(&edit_menu)
        .item(&view_menu)
        .item(&tools_menu)
        .item(&cloud_menu)
        .item(&window_menu)
        .item(&help_menu)
        .build()
}

/// Rebuild the native menubar from the current menu model. No-op on
/// platforms without a native app menu.
fn rebuild_app_menu(app: &AppHandle, state: &MenuModelState) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let menu = {
            let model = state.0.lock().map_err(|e| e.to_string())?;
            build_app_menu(app, &model).map_err(|e| e.to_string())?
        };
        app.set_menu(menu).map_err(|e| e.to_string())?;
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, state);
    }
    Ok(())
}

/// Rebuild the native menubar in the given locale. Invoked by the frontend
/// whenever the UI language changes (and on startup to resolve `System`).
#[command]
pub(crate) fn set_menu_language(
    app: AppHandle,
    state: State<'_, MenuModelState>,
    locale: String,
) -> Result<(), String> {
    state.0.lock().map_err(|e| e.to_string())?.locale = locale;
    rebuild_app_menu(&app, &state)
}

/// Keep the native Live Sync menu in sync with the frontend: sign-in state
/// picks the account item's label, the three booleans drive the checkmarks.
/// Invoked on startup and after every auth change or toggle.
#[command]
pub(crate) fn sync_cloud_menu_state(
    app: AppHandle,
    state: State<'_, MenuModelState>,
    signed_in: bool,
    console_on: bool,
    remote_send_on: bool,
    relay_on: bool,
) -> Result<(), String> {
    {
        let mut model = state.0.lock().map_err(|e| e.to_string())?;
        model.cloud_signed_in = signed_in;
        model.cloud_console_on = console_on;
        model.cloud_remote_send_on = remote_send_on;
        model.relay_enabled = relay_on;
    }
    rebuild_app_menu(&app, &state)
}

#[cfg(target_os = "macos")]
pub(crate) fn initialize(app: &AppHandle) -> Result<(), String> {
    // Seed the menu model from persisted settings and build the
    // native menubar. `System` resolves to English here; the
    // frontend re-applies the actual locale via
    // `set_menu_language` and pushes the sign-in state via
    // `sync_cloud_menu_state` once it loads (see App.vue).
    let saved = settings::get_settings(app.clone()).ok();
    let state = app.state::<MenuModelState>();
    if let Ok(mut model) = state.0.lock() {
        model.locale = saved
            .as_ref()
            .map(|settings| settings.language.to_locale().to_string())
            .unwrap_or_else(|| "en".to_string());
        model.cloud_console_on = saved
            .as_ref()
            .is_some_and(|settings| settings.auto_share_to_cloud);
        model.cloud_remote_send_on = saved
            .as_ref()
            .is_none_or(|settings| settings.allow_remote_send);
    }
    rebuild_app_menu(app, &state)
}

/// The window that has keyboard focus. The native menubar belongs to the app,
/// not to a window, so window-scoped menu actions (minimize, zoom, close) must
/// look it up; with no focused window they do nothing rather than guess.
fn focused_webview_window(app: &AppHandle) -> Option<tauri::WebviewWindow> {
    app.webview_windows()
        .into_values()
        .find(|window| window.is_focused().unwrap_or(false))
}

pub(crate) fn handle_menu_event(app: &AppHandle, event: MenuEvent) {
    match event.id().as_ref() {
        "minimize" => {
            if let Some(window) = focused_webview_window(app) {
                let _ = window.minimize();
            }
        }
        "maximize" => {
            if let Some(window) = focused_webview_window(app) {
                if let Ok(is_maximized) = window.is_maximized() {
                    if is_maximized {
                        let _ = window.unmaximize();
                    } else {
                        let _ = window.maximize();
                    }
                }
            }
        }
        "about" => {
            let _ = app.emit("show-about", ());
        }
        "menu-new-window" => {
            let _ = tauri::WebviewWindowBuilder::new(
                app,
                format!("window-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis())),
                tauri::WebviewUrl::App("index.html?role=child".into())
            )
            .title("AuraTerm")
            .inner_size(1000.0, 800.0)
            .decorations(false)
            .shadow(true)
            .visible(true)
            .build();
        }
        "menu-close-window" => {
            if let Some(window) = focused_webview_window(app) {
                let _ = window.close();
            }
        }
        "exit" => {
            app.exit(0);
        }
        // Every other `menu-*` id is forwarded verbatim as an app
        // event; `useAppEventListeners.ts` maps events to handlers.
        // (A per-id list here silently dropped newly added items.)
        id if id.starts_with("menu-") => {
            let _ = app.emit(id, ());
        }
        _ => {}
    }
}
