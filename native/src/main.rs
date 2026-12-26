mod pane;
mod probe;
use auraterm_native::workspace::Workspace;
use auraterm_session_core::{
    pty_broker::{
        LocalTerminalPort, OpenTerminalRequest, PortablePtyAdapter, PtyBroker, SmokePtyAdapter,
        TerminalSize,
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
}

fn new_pane(broker: &Arc<PtyBroker>, next: &mut usize, cx: &mut App) -> Entity<Pane> {
    *next += 1;
    let request = OpenTerminalRequest {
        session_id: format!("pane-{next}"),
        size: TerminalSize {
            cols: 100,
            rows: 30,
        },
        #[cfg(windows)]
        shell_path: std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into()),
        #[cfg(unix)]
        shell_path: std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into()),
        cwd: None,
    };
    cx.new(|cx| Pane::new(broker.clone(), request, cx))
}

#[derive(Clone, Copy)]
enum Action {
    Add,
    Four,
    Close,
    Select(usize),
    Focus(usize),
}

impl Desktop {
    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            Action::Add => self.tabs.add(new_pane(&self.broker, &mut self.next, cx)),
            Action::Four => self
                .tabs
                .four(|| new_pane(&self.broker, &mut self.next, cx)),
            Action::Close => {
                if !self.tabs.close() {
                    window.remove_window();
                    return;
                }
            }
            Action::Select(i) => self.tabs.active = i,
            Action::Focus(i) => self.tabs.tabs[self.tabs.active].focus = i,
        }
        self.tabs.focused().read(cx).focus.focus(window);
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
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
                            && pane.read(cx).session.screen.lock().unwrap().bytes > 0;
                        if start.elapsed() > Duration::from_secs(20) {
                            let view = pane.read(cx);
                            let screen = view.session.screen.lock().unwrap();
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

impl Render for Desktop {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let button = |title: String, action: Action, active: bool| {
            div()
                .px_3()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .bg(rgb(if active { 0x28433f } else { 0x222931 }))
                .text_color(rgb(if active { 0x9ee4d3 } else { 0xc1ccd7 }))
                .child(title)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| this.act(action, window, cx)),
                )
        };
        let tabs = self
            .tabs
            .tabs
            .iter()
            .enumerate()
            .map(|(i, _)| {
                button(
                    format!("{} {}", self.label, i + 1),
                    Action::Select(i),
                    i == self.tabs.active,
                )
            })
            .collect::<Vec<_>>();
        let tab = self.tabs.current();
        let cols = if tab.panes.len() == 1 { 1 } else { 2 };
        let mut root = div()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(0x161b21))
            .text_sm()
            .on_key_down(cx.listener(Self::key))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .p_2()
                    .flex_none()
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .gap_1()
                            .id("tabs")
                            .overflow_x_scroll()
                            .children(tabs),
                    )
                    .child(button("+ Tab".into(), Action::Add, false))
                    .child(button("2 × 2".into(), Action::Four, false))
                    .child(button("Close".into(), Action::Close, false)),
            );
        for (r, row) in tab.panes.chunks(cols).enumerate() {
            let mut line = div().flex().flex_1().min_h_0();
            for (c, pane) in row.iter().enumerate() {
                let i = r * cols + c;
                line = line.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .p_1()
                        .bg(rgb(0))
                        .border_1()
                        .border_color(rgb(if tab.focus == i { 0x60bda6 } else { 0x333b44 }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                this.act(Action::Focus(i), window, cx)
                            }),
                        )
                        .child(pane.clone()),
                );
            }
            root = root.child(line);
        }
        root
    }
}

fn main() -> Result<(), String> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let smoke = args == ["--window-smoke"];
    let mut probe = None;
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
        _ if smoke => (Box::new(SmokePtyAdapter), "Smoke"),
        [] => (Box::new(PortablePtyAdapter), "Local"),
        _ => {
            return Err(concat!(
                "Use no arguments, --window-smoke, or with the ssh feature use ",
                "--ssh HOST PORT USER SHA256:FINGERPRINT TEST_KEY",
            )
            .into());
        }
    };
    let monitor = smoke || probe.is_some();
    let passed = Arc::new(AtomicBool::new(false));
    let success = passed.clone();
    Application::new().run(move |cx: &mut App| {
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
        cx.on_window_closed(|cx| cx.quit()).detach();
        let bounds = Bounds::centered(None, size(px(1100.), px(720.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                app_id: Some("com.auraterm.native.preview".into()),
                window_min_size: Some(size(px(420.), px(240.))),
                ..Default::default()
            },
            move |window, cx| {
                window.set_window_title("AuraTerm · Native Preview");
                let broker = Arc::new(PtyBroker::new(port, Arc::new(TerminalEventHub::new())));
                let mut next = 0;
                let pane = new_pane(&broker, &mut next, cx);
                pane.read(cx).focus.focus(window);
                cx.new(|cx| {
                    let mut desktop = Desktop {
                        tabs: Workspace::new(pane),
                        broker,
                        next,
                        label,
                    };
                    if smoke {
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
    if monitor && !passed.load(Ordering::Acquire) {
        return Err("window smoke failed".into());
    }
    Ok(())
}
