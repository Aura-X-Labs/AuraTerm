mod field;
mod i18n;
mod pane;
mod probe;
mod title_icons;
mod workspace_ui;
use auraterm_native::MutexExt as _;
use auraterm_native::workspace::Workspace;
use auraterm_session_core::{
    pty_broker::{
        LocalTerminalPort, OpenTerminalRequest, PtyBroker, SmokePtyAdapter, TerminalSize,
    },
    terminal_event_hub::TerminalEventHub,
};
use gpui::{
    App, Application, Bounds, Context, Entity, KeyDownEvent, MouseButton, Timer, Window,
    WindowBounds, WindowOptions, div, prelude::*, px, rgb, size,
};
use pane::Pane;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

struct Desktop {
    tabs: Workspace<Entity<Pane>>,
    broker: Arc<PtyBroker>,
    next: usize,
    label: &'static str,
    ui: workspace_ui::Ui,
}

fn new_pane(broker: &Arc<PtyBroker>, next: &mut usize, cx: &mut App) -> Entity<Pane> {
    start_pane(
        broker,
        next,
        None,
        local_record(),
        #[cfg(feature = "workflows")]
        None,
        cx,
    )
}
fn local_record() -> serde_json::Value {
    serde_json::json!({
        "id": auraterm_native::profile::unique_id(),
        "title": "Local",
        "session": {"protocol":"local"}
    })
}
fn start_pane(
    broker: &Arc<PtyBroker>,
    next: &mut usize,
    shell: Option<&str>,
    record: serde_json::Value,
    #[cfg(feature = "workflows")] prefs: Option<&auraterm_native::workflows::PanePreferences>,
    cx: &mut App,
) -> Entity<Pane> {
    *next += 1;
    let session = &record["session"];
    let cwd = session["cwd"]
        .as_str()
        .filter(|s| !s.is_empty() && session["protocol"] == "local")
        .map(str::to_owned);
    let mut request = OpenTerminalRequest {
        session_id: format!("pane-{next}"),
        size: TerminalSize {
            cols: 100,
            rows: 30,
        },
        #[cfg(windows)]
        shell_path: std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into()),
        #[cfg(unix)]
        shell_path: String::new(),
        cwd,
    };
    if let Some(path) = shell.filter(|p| !p.is_empty()) {
        request.shell_path = path.to_owned();
    }
    cx.new(|cx| {
        Pane::new(
            broker.clone(),
            request,
            record,
            #[cfg(feature = "workflows")]
            prefs,
            cx,
        )
    })
}

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Add,
    Four,
    Close,
    CloseSplit(usize),
    DetachPane,
    Unsplit,
    Select(usize),
    Focus(usize),
}

impl Desktop {
    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        self.reset_input(window, cx);
        match action {
            Action::Add => self
                .tabs
                .add(self.ui.local(&self.broker, &mut self.next, cx)),
            Action::Four => {
                let config = self.ui.pane_config(true);
                self.tabs
                    .four(|| config.local(&self.broker, &mut self.next, cx))
            }
            Action::Close => {
                if !self.tabs.close() {
                    window.remove_window();
                    return;
                }
            }
            Action::CloseSplit(i) => self.tabs.close_split(i),
            Action::DetachPane => self.tabs.detach_focused(),
            Action::Unsplit => self.tabs.unsplit(),
            Action::Select(i) => self.tabs.active = i,
            Action::Focus(i) => self.tabs.tabs[self.tabs.active].focus = i,
        }
        if matches!(action, Action::Add | Action::Four)
            && self.label == "Local"
            && !auraterm_native::transport::MAC_SANDBOX
        {
            self.track_recent(
                self.tabs.focused(),
                auraterm_native::transport::Endpoint::Local,
                None,
                cx,
            );
        }
        self.tabs.focused().read(cx).focus.focus(window);
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.ui_key(event, window, cx) {
            cx.stop_propagation();
            return;
        }
        let k = &event.keystroke;
        let m = k.modifiers;
        let action = match k.key.as_str() {
            "tab" if m.control => {
                let count = self.tabs.tabs.len();
                Action::Select((self.tabs.active + if m.shift { count - 1 } else { 1 }) % count)
            }
            "t" if m.control && m.shift => Action::Add,
            "w" if m.control && m.shift => Action::Close,
            "d" if m.control && m.shift => Action::Four,
            _ => return,
        };
        if !event.is_held {
            self.act(action, window, cx);
        }
        cx.stop_propagation();
    }

    // Exercise the real prompt, parser and draw callback on each pane. The
    // literal marker never occurs in the command line echoed by the shell.
    fn smoke(&mut self, passed: Arc<AtomicBool>, window: &mut Window, cx: &mut Context<Self>) {
        self.act(Action::Four, window, cx);
        cx.spawn_in(window, async move |view, cx| {
            let start = Instant::now();
            let mut sent = false;
            let mut expected = 0;
            loop {
                Timer::after(Duration::from_millis(100)).await;
                let mut command = None;
                let stop = view
                    .update_in(cx, |this, window, cx| {
                        let panes = &this.tabs.current().panes;
                        let current = this.tabs.current().focus;
                        if panes.len() != 4 || current != expected || this.tabs.tabs.len() != 1 {
                            eprintln!("Window smoke interrupted by a focus or layout change");
                            window.remove_window();
                            return true;
                        }
                        let pane = &panes[current];
                        let ready = pane.read(cx).focused_at_draw
                            && pane.read(cx).focus.is_focused(window)
                            && pane.read(cx).session.screen.lock_recover().bytes > 0;
                        if start.elapsed() > Duration::from_secs(20) {
                            let view = pane.read(cx);
                            let screen = view.session.screen.lock_recover();
                            let marker = format!("AURA_OK_{current} 中文");
                            let grid = screen.model.snapshot().lines.iter().any(|row| {
                                row.iter()
                                    .map(|cell| cell.text.as_str())
                                    .collect::<String>()
                                    .contains(&marker)
                            });
                            eprintln!(
                                "Timed out on pane {} (ready={ready}, sent={sent}, active={}, \
                                 grid={grid}, waiting_for_draw={}, painted={}, size={}x{})",
                                current + 1,
                                window.is_window_active(),
                                view.smoke_marker.is_some(),
                                view.painted,
                                screen.size.cols,
                                screen.size.rows
                            );
                            drop(screen);
                            window.remove_window();
                            return true;
                        }
                        if !sent && ready {
                            sent = true;
                            command = Some(if cfg!(windows) {
                                format!("echo AURA^_OK_{current} 中文")
                            } else {
                                format!("echo AURA''_OK_{current} 中文")
                            });
                            pane.update(cx, |pane, _| {
                                pane.smoke_marker = Some(format!("AURA_OK_{current} 中文"));
                            });
                        } else if sent && pane.read(cx).painted {
                            expected += 1;
                            if expected == panes.len() {
                                // AppKit may terminate the process in cx.quit() instead
                                // of returning from Application::run. Report here.
                                let size = window.viewport_size();
                                let report = serde_json::json!({
                                    "panes": expected,
                                    "width": f32::from(size.width),
                                    "height": f32::from(size.height),
                                    "scale_factor": window.scale_factor(),
                                    "gpu": window.gpu_specs(),
                                });
                                println!("AURATERM_WINDOW_SMOKE {report}");
                                passed.store(true, Ordering::Release);
                                window.remove_window();
                                return true;
                            }
                            this.act(Action::Focus(expected), window, cx);
                            sent = false;
                        }
                        false
                    })
                    .unwrap_or(true);
                if stop {
                    break;
                }
                if let Some(command) = command {
                    // Dispatch outside the entity update so keyboard listeners can
                    // borrow the window's views. GPUI simulates text composition.
                    if cx
                        .update(|window, cx| {
                            for ch in command.chars() {
                                window.dispatch_keystroke(
                                    gpui::Keystroke {
                                        key: ch.to_string(),
                                        key_char: Some(ch.to_string()),
                                        ..Default::default()
                                    },
                                    cx,
                                );
                            }
                            window.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx);
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            }
        })
        .detach();
    }
}

/// A standalone Cargo binary has no Info.plist to supply its Dock icon.
#[cfg(target_os = "macos")]
fn set_dock_icon() {
    use objc2::{AnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::{NSBundle, NSData, ns_string};

    if NSBundle::mainBundle()
        .objectForInfoDictionaryKey(ns_string!("CFBundleIconFile"))
        .is_some()
    {
        return;
    }
    let main = MainThreadMarker::new().expect("GPUI starts on the AppKit main thread");
    let app = NSApplication::sharedApplication(main);
    let data = NSData::with_bytes(include_bytes!("../icons/icon.icns"));
    let Some(icon) = NSImage::initWithData(NSImage::alloc(), &data) else {
        eprintln!("Could not load the AuraTerm Dock icon");
        return;
    };
    // SAFETY: AppKit runs on the main thread and the image is retained for the call.
    unsafe { app.setApplicationIconImage(Some(&icon)) };
}

fn main() -> Result<(), String> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if args == ["--version"] {
        println!(
            "AuraTerm {} {} {}",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH
        );
        return Ok(());
    }
    #[cfg(feature = "workflows")]
    if let [op, rest @ ..] = args.as_slice()
        && matches!(op.as_str(), "--data" | "--preview-data")
    {
        return auraterm_native::migration::run(rest);
    }
    use auraterm_native::transport::{Endpoint, MAC_SANDBOX, SHELL_DISABLED};
    if MAC_SANDBOX {
        if args == ["--store-policy-check"] {
            let request = OpenTerminalRequest {
                session_id: "policy-test".into(),
                size: TerminalSize { cols: 80, rows: 24 },
                shell_path: String::new(),
                cwd: None,
            };
            if Endpoint::Local.open(&request).err().as_deref() != Some(SHELL_DISABLED) {
                return Err("Local shell policy failed".into());
            }
            println!("AURATERM_STORE_POLICY local=blocked");
            return Ok(());
        }
        if matches!(
            args.first().map(String::as_str),
            Some("--p1" | "--window-smoke" | "--p2-smoke" | "--p3-smoke")
        ) {
            return Err(SHELL_DISABLED.into());
        }
    }
    let p3 = cfg!(feature = "workflows") && args == ["--p3-smoke"];
    let p2 = args == ["--p2-smoke"];
    let smoke = args == ["--window-smoke"];
    let mut probe = None;
    let (ui, tabs) = workspace_ui::Ui::load(&args)?;
    let (port, label): (Box<dyn LocalTerminalPort>, _) = match args.as_slice() {
        [flag, rest @ ..] if flag == "--p1" => {
            let (p, port) = probe::Probe::parse(rest)?;
            probe = Some(p);
            (port, "P1")
        }
        #[cfg(feature = "ssh")]
        [flag, host, port, user, fingerprint, key] if flag == "--ssh" => {
            let ssh = auraterm_native::ssh::SshPort::new(host, port, user, fingerprint, key)?;
            (Box::new(ssh), "SSH")
        }
        _ if p2 || p3 => (Box::new(SmokePtyAdapter), "Local"),
        _ if smoke => (Box::new(SmokePtyAdapter), "Smoke"),
        _ if MAC_SANDBOX && (ui.path.is_some() || args.is_empty()) => (
            Box::new(Endpoint::Inactive(
                "Choose + to open a remote or serial session".into(),
            )),
            "Local",
        ),
        _ if ui.path.is_some() || args.is_empty() => (Box::new(Endpoint::Local), "Local"),
        _ => {
            return Err(concat!(
                "Use --profile FILE, --import SETTINGS CONNECTIONS, --window-smoke, or with the ssh feature use ",
                "--ssh HOST PORT USER SHA256:FINGERPRINT TEST_KEY",
            )
            .into());
        }
    };
    let monitor = p3 || p2 || smoke || probe.is_some();
    #[cfg(feature = "workflows")]
    if p3 {
        let root = std::env::temp_dir().join(format!(
            "auraterm-smoke-{}",
            auraterm_native::profile::unique_id()
        ));
        std::fs::create_dir(&root).map_err(|e| e.to_string())?;
        auraterm_native::workflows::initialize(root)?;
    } else if !monitor && let Some(path) = ui.path.as_ref() {
        auraterm_native::workflows::initialize(path.with_extension("services"))?;
    }
    let passed = Arc::new(AtomicBool::new(false));
    let success = passed.clone();
    let application = Application::new().with_assets(title_icons::Icons);
    application.run(move |cx: &mut App| {
        cx.on_app_quit(|_| async { auraterm_native::session::drain_workers() })
            .detach();
        #[cfg(target_os = "macos")]
        set_dock_icon();
        #[cfg(target_os = "macos")]
        workspace_ui::mac::bind_actions(cx, label == "Local");
        // AppKit terminates the process rather than returning from run().
        // GPUI drops the windows and sessions before polling quit futures.
        #[cfg(target_os = "macos")]
        if monitor {
            let done = success.clone();
            cx.on_app_quit(move |_| {
                let failed = !done.load(Ordering::Acquire);
                async move {
                    if failed {
                        eprintln!("window smoke failed");
                        std::process::exit(1);
                    }
                }
            })
            .detach();
        }
        cx.on_window_closed(|cx| {
            // X11 still holds the platform borrow during WM_DELETE_WINDOW.
            // Return to the event loop before asking the platform to quit.
            cx.spawn(async move |cx| {
                let _ = cx.update(|cx| {
                    if cx.windows().is_empty() {
                        cx.quit();
                    }
                });
            })
            .detach();
        })
        .detach();
        let bounds = Bounds::centered(None, size(px(1100.), px(720.)), cx);
        cx.open_window(
            WindowOptions {
                #[cfg(any(windows, target_os = "macos"))]
                titlebar: Some(gpui::TitlebarOptions {
                    appears_transparent: true,
                    #[cfg(target_os = "macos")]
                    traffic_light_position: Some(gpui::point(px(14.), px(15.))),
                    ..Default::default()
                }),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                app_id: Some(auraterm_native::APP_ID.into()),
                window_min_size: Some(size(px(420.), px(240.))),
                ..Default::default()
            },
            move |window, cx| {
                window.set_window_title("AuraTerm");
                let broker = Arc::new(PtyBroker::new(port, Arc::new(TerminalEventHub::new())));
                let mut next = 0;
                let tabs = ui.launch(tabs, &broker, &mut next, cx);
                tabs.focused().read(cx).focus.focus(window);
                cx.new(|cx| {
                    let mut desktop = Desktop {
                        tabs,
                        ui,
                        broker,
                        next,
                        label,
                    };
                    #[cfg(feature = "workflows")]
                    desktop.watch_services(cx);
                    #[cfg(feature = "workflows")]
                    if p3 {
                        desktop.workflow_smoke(success.clone(), window, cx);
                    }
                    if p2 {
                        desktop.workspace_smoke(success, window, cx)
                    } else if smoke {
                        desktop.smoke(success, window, cx);
                    } else if let Some(probe) = probe {
                        probe.run(&mut desktop, success, window, cx);
                    }
                    desktop
                })
            },
        )
        .expect("failed to open GPUI window");
        cx.activate(true);
    });
    auraterm_native::session::drain_workers();
    if monitor && !passed.load(Ordering::Acquire) {
        return Err("window smoke failed".into());
    }
    Ok(())
}
