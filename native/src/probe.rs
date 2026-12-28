//! Opt-in P1 diagnostics. GPUI next-frame timestamps are not display timestamps.
use super::*;
use auraterm_native::session::log_record;
use auraterm_session_core::{
    pty_broker::{CloseReason, EchoProbe, TerminalHandle},
    terminal_event_hub::TerminalEvent,
};
use serde_json::json;
use std::{
    path::PathBuf,
    sync::{Mutex, mpsc},
    thread,
};

const RECORDS: u64 = 600_000;
type Port = Box<dyn LocalTerminalPort>;

#[derive(Clone)]
pub(super) struct Probe {
    mode: String,
    start: Arc<Mutex<Option<Instant>>>,
    end: Arc<Mutex<Option<Instant>>>,
}

struct Load {
    probe: Probe,
    first: Option<Port>,
}

struct Source(Option<mpsc::Receiver<TerminalEvent>>);

impl TerminalHandle for Source {
    fn take_events(&mut self) -> Option<mpsc::Receiver<TerminalEvent>> {
        self.0.take()
    }
    fn write(&self, _: &[u8]) -> Result<(), String> {
        Err("input leaked to load pane".into())
    }
    fn resize(&self, _: TerminalSize) -> Result<(), String> {
        Ok(())
    }
    fn close(&mut self, _: CloseReason) -> Result<(), String> {
        Ok(())
    }
}

impl LocalTerminalPort for Load {
    fn open(&self, req: &OpenTerminalRequest) -> Result<Box<dyn TerminalHandle>, String> {
        if req.session_id == "pane-1"
            && let Some(first) = &self.first
        {
            return first.open(req);
        }
        let (tx, rx) = mpsc::sync_channel(32);
        let probe = self.probe.clone();
        thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(30);
            let start = loop {
                if let Some(t) = *probe.start.lock().unwrap() {
                    break t;
                }
                if Instant::now() > deadline {
                    return;
                }
                thread::sleep(Duration::from_millis(1));
            };
            for n in 1..=RECORDS {
                thread::sleep(
                    (start + Duration::from_millis(n)).saturating_duration_since(Instant::now()),
                );
                if tx
                    .send(TerminalEvent::Output(log_record(n).into_bytes().into()))
                    .is_err()
                {
                    return;
                }
            }
            *probe.end.lock().unwrap() = Some(Instant::now());
            let _ = tx.send(TerminalEvent::Exit("P1 complete".into()));
        });
        Ok(Box::new(Source(Some(rx))))
    }
}

fn micros(d: Duration) -> u64 {
    d.as_micros() as u64
}

impl Probe {
    pub(super) fn parse(args: &[String]) -> Result<(Self, Port), String> {
        let mode = args
            .first()
            .ok_or("expected prompt, stream, idle, quad, ssh, scale1 or scale4")?
            .clone();
        let p = Self {
            mode: mode.clone(),
            start: Arc::default(),
            end: Arc::default(),
        };
        let first: Option<Port> = match mode.as_str() {
            "prompt" | "scale1" | "scale4" if args.len() == 1 => {
                return Ok((p, Box::new(SmokePtyAdapter)));
            }
            "stream" if args.len() == 1 => None,
            #[cfg(feature = "ssh")]
            "ssh" if args.len() == 1 => Some(Box::new(auraterm_native::ssh::numbered_echo()?)),
            "idle" | "quad" if args.len() == 2 => Some(Box::new(EchoProbe {
                python: PathBuf::from(&args[1])
                    .canonicalize()
                    .map_err(|e| e.to_string())?,
                workload: PathBuf::from("scripts/gpui-baseline/workload.py")
                    .canonicalize()
                    .map_err(|e| e.to_string())?,
            })),
            _ => {
                return Err("use --p1 prompt | stream | idle PYTHON | quad PYTHON | ssh (requires --features ssh) | scale1 | scale4".into());
            }
        };
        Ok((p.clone(), Box::new(Load { probe: p, first })))
    }

    pub(super) fn run(
        self,
        d: &mut Desktop,
        done: Arc<AtomicBool>,
        w: &mut Window,
        cx: &mut Context<Desktop>,
    ) {
        if self.mode.starts_with("scale") {
            return self.scale(d, done, w, cx);
        }
        if self.mode == "prompt" {
            d.tabs
                .focused()
                .update(cx, |p, _| p.smoke_marker = Some("> ".into()));
            cx.spawn_in(w, async move |view, cx| {
                let start = Instant::now();
                let mut ready = false;
                loop {
                    Timer::after(Duration::from_millis(2)).await;
                    let stop = view
                        .update_in(cx, |d, w, cx| {
                            if start.elapsed().as_secs() > 15 || d.next != 1 {
                                w.remove_window();
                                return true;
                            }
                            d.tabs.focused().update(cx, |p, _| {
                                if !p.painted {
                                    return false;
                                }
                                if !ready {
                                    println!("P1_PROMPT");
                                    ready = true;
                                    p.painted = false;
                                    p.smoke_marker = Some("P1_INPUT".into());
                                    p.session.send(if cfg!(windows) {
                                        b"echo P1^_INPUT\r"
                                    } else {
                                        b"echo P1''_INPUT\r"
                                    });
                                    return false;
                                }
                                println!("P1_RESULT {}", json!({"mode":"prompt"}));
                                done.store(true, Ordering::Release);
                                w.remove_window();
                                true
                            })
                        })
                        .unwrap_or(true);
                    if stop {
                        break;
                    }
                }
            })
            .detach();
            return;
        }
        let stream = self.mode == "stream";
        if self.mode == "quad" {
            d.act(Action::Four, w, cx)
        }
        for (i, pane) in d.tabs.current().panes.iter().enumerate() {
            pane.update(cx, |p, _| {
                if stream || i > 0 {
                    p.session.screen.lock().unwrap().checked_lines = Some(0)
                }
                if i == 0 {
                    p.frames = Some(Vec::new());
                    p.smoke_marker = Some(
                        if stream {
                            "000600000 AuraTerm"
                        } else {
                            "READY"
                        }
                        .into(),
                    );
                }
            });
        }
        cx.spawn_in(w, async move |view, cx| {
            let opened = Instant::now();
            let mut samples = Vec::new();
            let mut sent = None::<Instant>;
            let mut started = None;
            loop {
                Timer::after(Duration::from_millis(if stream { 50 } else { 2 })).await;
                let mut key = None;
                let stop = view.update_in(cx, |d, w, cx| {
                    let panes = &d.tabs.current().panes;
                    if opened.elapsed().as_secs() > (if stream { 660 } else { 180 })
                        || d.tabs.tabs.len() != 1
                        || panes.len() != (if self.mode == "quad" { 4 } else { 1 })
                        || d.tabs.current().focus != 0
                    {
                        eprintln!(
                            "P1 timeout or layout change: responses={}, pending={}, active={}, focused={}, painted={}",
                            samples.len(), sent.is_some(), w.is_window_active(),
                            panes[0].read(cx).focus.is_focused(w), panes[0].read(cx).painted
                        );
                        w.remove_window();
                        return true;
                    }
                    let target = &panes[0];
                    let p = target.read(cx);
                    // A fast loopback can paint READY before X11 activates the
                    // input context. Do not inject the first key during mapping.
                    // Never retry a dispatched key, even if its echo is late.
                    if !stream && started.is_none()
                        && (opened.elapsed() < Duration::from_millis(200)
                            || !w.is_window_active() || !p.painted)
                    {
                        cx.notify();
                        return false;
                    }
                    if !p.focused_at_draw || !p.focus.is_focused(w) {
                        return false;
                    }
                    let mut output = Vec::new();
                    for pane in panes {
                        let state = pane.read(cx).session.screen.lock().unwrap();
                        if state.status == "Starting" {
                            return false;
                        }
                        if state.checked_lines.is_some() {
                            if !state.status.is_empty() && state.status != "P1 complete" {
                                eprintln!("{}", state.status);
                                w.remove_window();
                                return true;
                            }
                            output.push(json!({
                                "lines": state.checked_lines, "bytes": state.bytes,
                                "peak": state.peak, "lag_us": state.lag_us,
                            }));
                        }
                    }
                    if !p.painted && !stream {
                        return false;
                    }
                    let start = *started.get_or_insert_with(|| {
                        let t = Instant::now();
                        *self.start.lock().unwrap() = Some(t);
                        t
                    });
                    if !p.painted {
                        return false;
                    }
                    if let Some(t) = sent.take() {
                        samples.push(micros(p.painted_at.unwrap() - t));
                    }
                    if !stream && samples.len() < 500 {
                        if output.iter().any(|v| v["lines"] == 0) {
                            return false;
                        }
                        let ch = (b'a' + (samples.len() % 26) as u8) as char;
                        target.update(cx, |p, _| {
                            p.smoke_marker = Some(format!("{:06} {ch}", samples.len() + 1));
                            p.painted = false;
                        });
                        key = Some(ch);
                        return false;
                    }
                    let end = *self.end.lock().unwrap();
                    if stream
                        && (end.is_none() || output[0]["lines"] != RECORDS || output[0]["bytes"] != 64 * RECORDS)
                    {
                        return false;
                    }
                    let mut frames = p
                        .frames
                        .as_ref()
                        .unwrap()
                        .windows(2)
                        .filter(|pair| pair[0] >= start)
                        .map(|pair| micros(pair[1] - pair[0]))
                        .collect::<Vec<_>>();
                    frames.sort_unstable();
                    if frames.is_empty() {
                        return false;
                    }
                    let report = json!({
                        "mode": self.mode, "elapsed_us": micros(start.elapsed()),
                        "producer_us": end.map(|t| micros(t-start)),
                        "last_row_to_next_frame_us": end.map(|t| micros(p.painted_at.unwrap().saturating_duration_since(t))),
                        "load": output, "key_to_next_frame_us": samples,
                        "draw_intervals": frames.len(),
                        "draw_interval_p95_us": frames[(frames.len()*95).div_ceil(100)-1],
                        "draw_interval_max_us": frames.last()
                    });
                    println!("P1_RESULT {report}");
                    done.store(true, Ordering::Release);
                    w.remove_window();
                    true
                }).unwrap_or(true);
                if stop {
                    break;
                }
                if let Some(ch) = key {
                    let _ = cx.update(|w, cx| {
                        sent = Some(Instant::now());
                        w.dispatch_keystroke(
                            gpui::Keystroke {
                                key: ch.to_string(),
                                key_char: Some(ch.to_string()),
                                ..Default::default()
                            },
                            cx,
                        );
                    });
                }
            }
        }).detach();
    }

    fn scale(
        self,
        d: &mut Desktop,
        done: Arc<AtomicBool>,
        w: &mut Window,
        cx: &mut Context<Desktop>,
    ) {
        let visible = if self.mode == "scale4" { 4 } else { 1 };
        if visible == 4 {
            d.act(Action::Four, w, cx)
        }
        cx.spawn_in(w, async move |view, cx| {
            for count in [1, 10, 50, 100].into_iter().filter(|&n| n >= visible) {
                let limit = Instant::now() + Duration::from_secs(60);
                loop {
                    Timer::after(Duration::from_millis(50)).await;
                    match view
                        .update_in(cx, |d, w, cx| {
                            if Instant::now() > limit || d.tabs.tabs[0].panes.len() != visible {
                                w.remove_window();
                                return None;
                            }
                            let n = d.tabs.tabs.len() + visible - 1;
                            if n < count {
                                let pane = new_pane(&d.broker, &mut d.next, cx);
                                d.tabs.add(pane);
                                d.tabs.active = 0;
                                cx.notify();
                                return Some(false);
                            }
                            Some(
                                n == count
                                    && d.tabs.active == 0
                                    && d.tabs.tabs.iter().flat_map(|t| &t.panes).all(|p| {
                                        let s = p.read(cx).session.screen.lock().unwrap();
                                        s.bytes > 0 && s.status.is_empty()
                                    }),
                            )
                        })
                        .ok()
                        .flatten()
                    {
                        Some(true) => break,
                        Some(false) => continue,
                        None => return,
                    }
                }
                Timer::after(Duration::from_secs(60)).await;
                println!("P1_SAMPLE {count} {visible}");
                Timer::after(Duration::from_secs(5)).await;
                if count > 1 {
                    let t = Instant::now();
                    let switched = Arc::new(AtomicBool::new(false));
                    let ack = switched.clone();
                    if view
                        .update_in(cx, |d, w, cx| {
                            d.act(Action::Select(1), w, cx);
                            cx.on_next_frame(w, move |_, w, cx| {
                                cx.on_next_frame(w, move |d, w, cx| {
                                    println!("P1_SWITCH {count} {}", micros(t.elapsed()));
                                    d.act(Action::Select(0), w, cx);
                                    ack.store(true, Ordering::Release);
                                });
                                cx.notify();
                            });
                        })
                        .is_err()
                    {
                        return;
                    }
                    // Don't truncate the target tab while a slow renderer still
                    // has a pending frame. An unconfirmed switch fails the run.
                    while !switched.load(Ordering::Acquire) {
                        Timer::after(Duration::from_millis(25)).await;
                        if !view
                            .update_in(cx, |_, w, cx| {
                                if t.elapsed() >= Duration::from_secs(10) {
                                    eprintln!("Unconfirmed tab switch at {count} sessions");
                                    w.remove_window();
                                    return false;
                                }
                                cx.notify();
                                true
                            })
                            .unwrap_or(false)
                        {
                            return;
                        }
                    }
                }
            }
            if view
                .update_in(cx, |d, w, cx| {
                    d.tabs.active = 0;
                    d.tabs.tabs.truncate(1);
                    d.tabs.tabs[0].panes.truncate(1);
                    d.tabs.tabs[0].tree = auraterm_native::layout::Tree::Leaf(0);
                    d.act(Action::Focus(0), w, cx);
                })
                .is_err()
            {
                return;
            }
            Timer::after(Duration::from_secs(4)).await;
            println!("P1_SAMPLE 1 1");
            Timer::after(Duration::from_secs(5)).await;
            let _ = view.update_in(cx, |d, w, _| {
                if d.broker.contains("pane-1")
                    && (2..=100).all(|i| !d.broker.contains(&format!("pane-{i}")))
                {
                    println!("P1_RESULT {}", json!({"mode":self.mode,"remaining":1}));
                    done.store(true, Ordering::Release);
                }
                w.remove_window();
            });
        })
        .detach();
    }
}
