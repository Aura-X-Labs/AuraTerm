use auraterm_native::session::Session;
use auraterm_session_core::{
    pty_broker::{
        OpenTerminalRequest, PtyBroker, ScriptedTerminalAdapter, SmokePtyAdapter, TerminalSize,
    },
    terminal_event_hub::TerminalEventHub,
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
