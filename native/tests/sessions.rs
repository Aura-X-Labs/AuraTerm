use auraterm_native::session::Session;
use auraterm_session_core::{
    pty_broker::{
        OpenTerminalRequest, PtyBroker, ScriptedTerminalAdapter, SmokePtyAdapter, TerminalSize,
    },
    terminal_event_hub::{TerminalEvent, TerminalEventHub},
};
use std::{
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

fn eventually(mut condition: impl FnMut() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(start.elapsed() < Duration::from_secs(10));
        thread::sleep(Duration::from_millis(5));
    }
}

fn request(id: &str) -> OpenTerminalRequest {
    OpenTerminalRequest {
        session_id: id.into(),
        size: TerminalSize { cols: 80, rows: 24 },
        shell_path: "test".into(),
        cwd: None,
    }
}

fn setup() -> (ScriptedTerminalAdapter, Arc<PtyBroker>) {
    let adapter = ScriptedTerminalAdapter::new();
    let shared = ScriptedTerminalAdapter {
        state: adapter.state.clone(),
    };
    let broker = Arc::new(PtyBroker::new(
        Box::new(shared),
        Arc::new(TerminalEventHub::new()),
    ));
    (adapter, broker)
}

#[test]
fn window_probe_uses_a_fixed_shell_and_receives_its_unicode_output() {
    let broker = Arc::new(PtyBroker::new(
        Box::new(SmokePtyAdapter),
        Arc::new(TerminalEventHub::new()),
    ));
    let (tx, _) = async_channel::bounded(1);
    let mut req = request("probe");
    req.shell_path = "never-run-this-personal-shell".into();
    let pane = Session::start(broker.clone(), req, tx);
    eventually(|| pane.screen.lock().unwrap().bytes > 0);
    // The terminal echo of the input alone cannot satisfy the assertion.
    let command = if cfg!(windows) {
        "echo AURA^_OK_0 中文\r"
    } else {
        "echo AURA''_OK_0 中文\r"
    };
    pane.send(command.as_bytes());
    eventually(|| {
        let screen = pane.screen.lock().unwrap();
        screen
            .model
            .selection((0, 0), (79, 23))
            .contains("AURA_OK_0 中文")
    });
    drop(pane);
    assert!(!broker.contains("probe"));
}

#[test]
fn four_panes_keep_parsing_with_no_ui_and_route_replies_once() {
    let (adapter, broker) = setup();
    let (tx, rx) = async_channel::bounded(1);
    let panes: Vec<_> = (0..4)
        .map(|i| Session::start(broker.clone(), request(&i.to_string()), tx.clone()))
        .collect();
    eventually(|| (0..4).all(|i| broker.contains(&i.to_string())));
    for i in 0..4 {
        let id = i.to_string();
        for n in 0..512 {
            adapter.emit_output(&id, format!("{i}-{n:03}\r\n").as_bytes());
        }
        adapter.emit_output(&id, b"\x1b[6n");
    }
    eventually(|| adapter.state.lock().unwrap().writes.len() >= 4);
    let writes = adapter.state.lock().unwrap().writes.clone();
    assert_eq!(writes.len(), 4);
    assert_eq!(rx.len(), 1);
    for (i, pane) in panes.iter().enumerate() {
        assert!(writes.contains(&(i.to_string(), b"\x1b[24;1R".to_vec())));
        let screen = pane.screen.lock().unwrap();
        assert_eq!(screen.bytes, 512 * 7 + 4);
        assert_eq!(screen.model.selection((0, 22), (4, 22)), format!("{i}-511"));
    }
    panes[2].send(b"hello");
    assert_eq!(
        adapter.state.lock().unwrap().writes.last().unwrap(),
        &("2".into(), b"hello".to_vec())
    );
    drop(panes);
    assert_eq!(adapter.state.lock().unwrap().closes.len(), 4);
}

#[test]
fn first_activity_distinguishes_output_from_an_early_exit() {
    let (adapter, broker) = setup();
    let (tx, _) = async_channel::bounded(1);
    let active = Session::start(broker.clone(), request("active"), tx.clone());
    let cancelled = Session::start(broker.clone(), request("cancelled"), tx);
    let first = active.first_activity();
    let failed = cancelled.first_activity();
    eventually(|| broker.contains("active") && broker.contains("cancelled"));
    assert!(first.is_empty() && failed.is_empty());
    adapter.emit_exit("cancelled", "cancelled");
    adapter.emit_output("active", b"first");
    adapter.emit_output("active", b"second");
    eventually(|| first.is_closed() && failed.is_closed());
    assert_eq!(first.len(), 1);
    assert!(failed.is_empty());
}

#[test]
fn repeated_frames_reuse_the_grid_and_resize_the_pty_once() {
    let (adapter, broker) = setup();
    let (tx, _) = async_channel::bounded(1);
    let pane = Session::start(broker, request("viewport"), tx);
    eventually(|| pane.screen.lock().unwrap().status.is_empty());
    let size = TerminalSize {
        cols: 100,
        rows: 32,
    };
    for _ in 0..2 {
        let frame = pane.with_resized_screen(size, |screen| screen.model.snapshot());
        assert_eq!(frame.lines.len(), 32);
        assert!(frame.lines.iter().all(|row| row.len() == 100));
    }
    let state = adapter.state.lock().unwrap();
    assert_eq!(
        state.resizes,
        [
            ("viewport".into(), request("viewport").size),
            ("viewport".into(), size)
        ]
    );
}

#[test]
fn shared_grid_is_applied_before_output_and_survives_guest_window_resize() {
    let (adapter, broker) = setup();
    let (tx, _) = async_channel::bounded(1);
    let guest = Session::start(broker, request("guest"), tx);
    eventually(|| guest.screen.lock().unwrap().status.is_empty());
    let stream = adapter.hold_stream("guest");
    for size in [
        TerminalSize {
            cols: 120,
            rows: 40,
        },
        TerminalSize { cols: 60, rows: 16 },
    ] {
        stream.send(TerminalEvent::HostGrid(size)).unwrap();
        let output = format!("\x1b[2J\x1b[{};{}HX", size.rows, size.cols);
        stream.send(TerminalEvent::Output(output.into())).unwrap();
        let pos = (size.cols as usize - 1, size.rows as usize - 1);
        eventually(|| {
            let state = guest.screen.lock().unwrap();
            state.size == size && state.model.selection(pos, pos) == "X"
        });
        guest.with_resized_screen(TerminalSize { cols: 38, rows: 8 }, |screen| {
            assert!(screen.host_grid);
            assert_eq!(screen.size, size);
            assert_eq!(screen.model.selection(pos, pos), "X");
        });
    }
    assert_eq!(adapter.state.lock().unwrap().resizes.len(), 1);
}

#[test]
fn rejected_input_clears_on_retry_without_hiding_disconnects() {
    let (adapter, broker) = setup();
    let (tx, _) = async_channel::bounded(1);
    let pane = Session::start(broker, request("retry"), tx);
    eventually(|| pane.screen.lock().unwrap().status.is_empty());
    adapter.state.lock().unwrap().fail_next_write = true;
    assert_eq!(
        pane.try_send(b"rejected").unwrap_err(),
        "scripted write failure"
    );
    assert_eq!(
        pane.screen.lock().unwrap().display_status(),
        "scripted write failure"
    );
    pane.try_send(b"retry").unwrap();
    assert!(pane.screen.lock().unwrap().display_status().is_empty());
    let stream = adapter.hold_stream("retry");
    stream
        .send(TerminalEvent::Disconnected("offline".into()))
        .unwrap();
    eventually(|| pane.screen.lock().unwrap().status == "offline");
    adapter.state.lock().unwrap().fail_next_write = true;
    pane.send(b"rejected");
    pane.send(b"accepted");
    assert_eq!(pane.screen.lock().unwrap().display_status(), "offline");
    assert_eq!(adapter.state.lock().unwrap().writes.len(), 2);
    pane.disconnect();
    assert!(pane.try_send(b"closed").is_err());
}

#[test]
fn closing_detaches_the_lease_even_when_the_parser_is_busy() {
    let (_, broker) = setup();
    let (entered, busy) = std::sync::mpsc::channel();
    let (resume, wait) = std::sync::mpsc::channel::<()>();
    let pane = Session::start_notifying(broker.clone(), request("busy"), move || {
        let _ = entered.send(());
        let _ = wait.recv_timeout(Duration::from_secs(5));
    });
    busy.recv_timeout(Duration::from_secs(5)).unwrap();
    let (finished, closed) = std::sync::mpsc::channel();
    let closer = thread::spawn(move || {
        drop(pane);
        finished.send(()).unwrap();
    });
    closed.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(!broker.contains("busy"));
    drop(resume);
    closer.join().unwrap();
    auraterm_native::session::drain_workers();
}

#[test]
fn idle_parser_expires_only_pending_synchronized_updates() {
    let (adapter, broker) = setup();
    let (tx, rx) = async_channel::unbounded();
    let pane = Session::start(broker, request("sync"), tx);
    eventually(|| rx.try_recv().is_ok());
    assert!(pane.screen.lock().unwrap().model.sync_deadline().is_none());
    adapter.emit_output("sync", b"\x1b[?2026hhello\x1b[6n");
    eventually(|| !adapter.state.lock().unwrap().writes.is_empty());
    assert_eq!(
        adapter.state.lock().unwrap().writes,
        [("sync".into(), b"\x1b[1;6R".to_vec())]
    );
    assert!(pane.screen.lock().unwrap().model.sync_deadline().is_none());
    eventually(|| rx.len() == 2);
    adapter.emit_output("sync", b"\x1b[?2026h last");
    adapter.emit_exit("sync", "done");
    eventually(|| pane.screen.lock().unwrap().status == "done");
    assert_eq!(
        pane.screen.lock().unwrap().model.selection((0, 0), (9, 0)),
        "hello last"
    );
}

#[test]
fn natural_exit_drains_the_last_bytes_and_partial_signature() {
    let (adapter, broker) = setup();
    let (tx, _) = async_channel::bounded(1);
    let pane = Session::start(broker.clone(), request("a"), tx);
    eventually(|| broker.contains("a"));
    adapter.emit_output("a", b"\x1b[6nlast*");
    adapter.emit_exit("a", "finished");
    eventually(|| pane.screen.lock().unwrap().status == "finished");
    assert_eq!(
        pane.screen.lock().unwrap().model.selection((0, 0), (4, 0)),
        "last*"
    );
}

#[test]
fn stale_pane_and_failed_duplicate_cannot_touch_a_reopened_id() {
    let (adapter, broker) = setup();
    let (tx, _) = async_channel::bounded(1);
    let open = || Session::start(broker.clone(), request("shared"), tx.clone());
    let old = open();
    eventually(|| broker.contains("shared"));
    adapter.emit_exit("shared", "done");
    eventually(|| old.screen.lock().unwrap().status == "done");
    let current = open();
    eventually(|| current.screen.lock().unwrap().status.is_empty());
    let duplicate = open();
    eventually(|| {
        duplicate
            .screen
            .lock()
            .unwrap()
            .status
            .contains("already exists")
    });
    old.send(b"wrong");
    duplicate.send(b"wrong");
    old.resize(TerminalSize {
        cols: 130,
        rows: 45,
    });
    drop(old);
    drop(duplicate);
    assert!(broker.contains("shared"));
    current.send(b"right");
    adapter.emit_output("shared", b"current");
    eventually(|| current.screen.lock().unwrap().bytes == 7);
    let state = adapter.state.lock().unwrap();
    assert_eq!(state.writes, [("shared".into(), b"right".to_vec())]);
    assert!(!state.resizes.iter().any(|(_, s)| s.cols == 130));
}

#[test]
fn split_transfer_header_never_reaches_vt() {
    let (adapter, broker) = setup();
    let (tx, _) = async_channel::bounded(1);
    let pane = Session::start(broker.clone(), request("t"), tx);
    eventually(|| broker.contains("t"));
    adapter.emit_output("t", b"plain**\x18");
    adapter.emit_output("t", b"B00\x1b[2Jbinary");
    eventually(|| pane.screen.lock().unwrap().status.contains("Zmodem"));
    assert!(!broker.contains("t"));
    assert_eq!(
        pane.screen.lock().unwrap().model.selection((0, 0), (20, 0)),
        "plain"
    );
}

#[cfg(feature = "ui")]
#[test]
fn paced_records_match_the_independent_p0_fixtures_and_scrolled_grid() {
    use auraterm_native::session::log_record;
    use auraterm_terminal_model::TerminalModel;

    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("../../plans/gpui-baseline/fixtures/logs.json")).unwrap();
    let mut model = TerminalModel::new(80, 3);
    assert_eq!(model.preceding_row(), None);
    for (number, expected) in fixture["records"].as_object().unwrap() {
        let record = log_record(number.parse().unwrap());
        assert_eq!(record.len(), 64);
        assert_eq!(record, expected.as_str().unwrap());
        for byte in record.as_bytes() {
            model.feed(std::slice::from_ref(byte));
        }
        let row = model.preceding_row().unwrap();
        assert_eq!(
            row.trim_end(),
            record
                .split_once('m')
                .unwrap()
                .1
                .split('\x1b')
                .next()
                .unwrap()
        );
    }
}
