use auraterm_native::{
    layout::Edge,
    profile::{Profile, unique_id},
    transport::Endpoint,
    workspace::Workspace,
};
use auraterm_session_core::{
    pty_broker::{CloseReason, LocalTerminalPort, OpenTerminalRequest, TerminalSize},
    terminal_event_hub::TerminalEvent,
};
use auraterm_terminal_model::TerminalModel;
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    net::TcpListener,
    time::Duration,
};

fn sample() -> (Value, Value) {
    (
        serde_json::from_str(include_str!("fixtures/settings.json")).unwrap(),
        serde_json::from_str(include_str!("fixtures/connections.json")).unwrap(),
    )
}
#[test]
fn legacy_layout_preserves_hidden_tabs_focus_and_metadata() {
    let (mut settings, mut bookmarks) = sample();
    settings["workspaceState"]["tabs"][2]["session"]["sshConfig"]["jumpHosts"] =
        json!([{"password":"REMOVE","privateKey":"REMOVE"}]);
    bookmarks[0]["autoLoginRules"] = json!([{"response":"REMOVE"}]);
    let profile = Profile::import(settings, bookmarks).unwrap();
    let mut ws = profile.restore().unwrap().unwrap();
    assert_eq!(ws.tabs.len(), 2);
    assert_eq!(ws.focused()["id"], "t");
    assert_eq!(ws.tabs[1].panes[0]["id"], "u");
    assert_eq!(ws.current().tree.geometry().0[0].1.w, 0.37);
    assert!(profile.light());
    assert!(matches!(
        Endpoint::from_session(&profile.bookmarks[0]),
        Ok(Endpoint::Rfc(_, 2217, _, true))
    ));
    ws.tabs[0].tree.resize(&[true], 0.72);
    ws.active = 1;
    let path = std::env::temp_dir().join(format!("{}.json", unique_id()));
    profile.save(&path, &ws).unwrap();
    profile.save(&path, &ws).unwrap();
    let data = fs::read_to_string(&path).unwrap();
    assert!(!data.contains("REMOVE"));
    let reloaded = Profile::load(&path).unwrap();
    let restored = reloaded.restore().unwrap().unwrap();
    assert_eq!(restored.tabs[0].tree, ws.tabs[0].tree);
    assert_eq!(restored.tabs[0].panes[0]["extra"], 42);
    assert_eq!(restored.tabs[0].panes[0]["logPath"], "logs/a");
    assert_eq!(restored.tabs[0].focus, 2);
    assert_eq!(restored.focused()["id"], "u");
    assert_eq!(profile.bookmarks, reloaded.bookmarks);
    fs::write(&path, "{}").unwrap();
    assert!(profile.save(&path, &ws).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "{}");
    fs::remove_file(path).unwrap();
}

#[test]
fn cross_tab_moves_keep_leaf_extensions_and_group_metadata_separate() {
    let (mut settings, bookmarks) = sample();
    settings["workspaceState"]["paneLayout"]["first"]["style"] = json!("red");
    let legacy = Profile::import(settings, bookmarks.clone()).unwrap();
    let mut ws = legacy.restore().unwrap().unwrap();
    ws.relocate((0, 0), (1, 0), Edge::Left);
    let mut saved = legacy.snapshot(&ws).unwrap();
    let groups = &mut saved["settings"]["workspaceState"]["nativeGroups"];
    assert_eq!(groups[0]["paneLayout"]["splitId"], "base");
    assert_eq!(groups[1]["paneLayout"]["splitId"], "root");
    assert_eq!(groups[1]["paneLayout"]["first"]["paneId"], "west");
    assert_eq!(groups[1]["paneLayout"]["first"]["style"], "red");

    groups[0]["name"] = json!("A");
    groups[1]["name"] = json!("B");
    groups[1]["paneLayout"]["second"]["style"] = json!("blue");
    let native = Profile::import(saved["settings"].take(), bookmarks.clone()).unwrap();
    let mut ws = native.restore().unwrap().unwrap().map(Value::clone);
    ws.relocate((1, 0), (0, 0), Edge::Center);
    let mut saved = native.snapshot(&ws).unwrap();
    let groups = &saved["settings"]["workspaceState"]["nativeGroups"];
    assert_eq!(groups[0]["name"], "A");
    assert_eq!(groups[1]["name"], "B");
    assert_eq!(groups[0]["paneLayout"]["first"]["style"], "red");
    assert_eq!(groups[0]["focusedPaneId"], "west");
    assert_eq!(groups[1]["paneLayout"]["first"]["paneId"], "north");
    assert_eq!(groups[1]["paneLayout"]["second"]["style"], "blue");
    let restored = Profile::import(saved["settings"].take(), bookmarks).unwrap();
    assert_eq!(restored.restore().unwrap().unwrap().focused()["id"], "l");
}

#[test]
fn merged_groups_disambiguate_pane_ids_before_restoring_background_focus() {
    let (mut settings, bookmarks) = sample();
    settings["workspaceState"]["nativeGroups"] = json!([
        {"paneLayout":{"kind":"leaf","tabId":"l","paneId":"main"}},
        {"paneLayout":{"kind":"leaf","tabId":"t","paneId":"main","style":"red"}}
    ]);
    let profile = Profile::import(settings, bookmarks.clone()).unwrap();
    let mut ws = profile.restore().unwrap().unwrap();
    ws.relocate((0, 0), (1, 0), Edge::Left);
    assert_eq!(ws.focused()["id"], "l");
    ws.active = 1;
    let mut saved = profile.snapshot(&ws).unwrap();
    let tree = &saved["settings"]["workspaceState"]["nativeGroups"][0]["paneLayout"];
    assert_ne!(tree["first"]["paneId"], tree["second"]["paneId"]);
    assert_eq!(tree["second"]["style"], "red");
    let reloaded = Profile::import(saved["settings"].take(), bookmarks).unwrap();
    let mut restored = reloaded.restore().unwrap().unwrap();
    restored.active = 0;
    assert_eq!(restored.focused()["id"], "l");
}

#[test]
fn malformed_group_can_be_saved_after_restoring_the_fallback_layout() {
    let (mut settings, bookmarks) = sample();
    settings["paneLayout"]["root"] = settings["workspaceState"]["paneLayout"].clone();
    settings["workspaceState"]["nativeGroups"] = json!(["bad"]);
    let profile = Profile::import(settings, bookmarks).unwrap();
    let ws = profile.restore().unwrap().unwrap();
    let saved = profile.snapshot(&ws).unwrap();
    let group = &saved["settings"]["workspaceState"]["nativeGroups"][0];
    assert_eq!(group["paneLayout"]["first"]["paneId"], "west");
    assert_eq!(group["focusedPaneId"], "east");
}

#[test]
fn malformed_layout_deduplicates_collapses_and_excludes_transient_sessions() {
    let (mut settings, b) = sample();
    let tabs = settings["workspaceState"]["tabs"].as_array_mut().unwrap();
    tabs[0]["session"] = json!({"protocol":"assist","assistConfig":{"code":"REMOVE"}});
    tabs[1]["session"] = json!({"protocol":"relay"});
    tabs[2]["id"] = json!("u");
    let mut p = Profile::import(settings, b).unwrap();
    let w = p.restore().unwrap().unwrap();
    assert_eq!(w.tabs.len(), 1);
    assert_eq!(w.current().panes.len(), 1);
    assert!(!p.snapshot(&w).unwrap().to_string().contains("REMOVE"));
    p.settings["restoreTabsOnStartup"] = json!(false);
    assert!(p.restore().unwrap().is_none());
    p.settings["restoreTabsOnStartup"] = json!(true);
    p.settings["workspaceState"]["version"] = json!(2);
    assert!(p.restore().is_err());
}
#[test]
fn drag_across_tabs_swap_resize_and_close_keep_indices_valid() {
    let mut w = Workspace::new(1);
    w.add(2);
    w.split(3, Edge::Bottom);
    w.relocate((0, 0), (1, 1), Edge::Right);
    assert_eq!(w.tabs.len(), 1);
    assert_eq!(*w.focused(), 1);
    w.relocate((0, 0), (0, 2), Edge::Center);
    assert_eq!(*w.focused(), 2);
    w.relocate((0, 0), (0, 2), Edge::Top);
    w.tabs[0].tree.resize(&[], 5.);
    let (leaves, bars) = w.current().tree.geometry();
    assert_eq!(bars[0].ratio, 0.85);
    assert_eq!(leaves.len(), 3);
    assert_eq!(leaves[0].1.edge(0.5, 0.05), Some(Edge::Top));
    while w.close() {
        let mut ids = w
            .current()
            .tree
            .geometry()
            .0
            .iter()
            .map(|(i, _)| *i)
            .collect::<Vec<_>>();
        ids.sort();
        assert_eq!(ids, (0..w.current().panes.len()).collect::<Vec<_>>());
    }
}

#[test]
fn search_history_handles_wide_combining_and_wrap() {
    let mut m = TerminalModel::new(20, 2);
    m.feed("中e\u{301} A a\r\nrow2\r\nrow3\r\nrow4".as_bytes());
    let hit = m.find("中E\u{301}", None, false).unwrap();
    assert_eq!((hit.start, hit.end), (0, 2));
    assert!(hit.line < 0);
    assert_eq!(
        m.selection((hit.start, hit.row), (hit.end, hit.row)),
        "中e\u{301}"
    );
    let first = m.find("a", None, false).unwrap();
    let second = m.find("A", Some(first), false).unwrap();
    assert!(first.start < second.start);
    assert_eq!(m.find("A", Some(second), false), Some(first));
    assert_eq!(m.find("a", Some(first), true), Some(second));
    assert!(m.find("absent", None, true).is_none());
}
#[test]
fn connections_roundtrip_as_sessions_and_flat_bookmarks() {
    let mut p = Profile::default();
    for line in [
        "local",
        "tcp localhost 90",
        "telnet localhost 23",
        "serial COM100 115200 7 2 odd hardware",
        "rfc2217 localhost 2217 57600",
        "rfc2217 localhost 2217 adopt",
        "ssh localhost 22 demo SHA256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    ] {
        let ep = Endpoint::parse(line).unwrap();
        assert_eq!(Endpoint::from_session(&ep.session()).unwrap(), ep);
        p.bookmark("A", &ep).unwrap();
        assert_eq!(
            Endpoint::from_session(p.bookmarks.last().unwrap()).unwrap(),
            ep
        );
    }
    for s in [
        "tcp a 0",
        "serial COM100 0",
        "rfc2217 h 0",
        "ssh host 22 user invalid",
        "telnet host 65536",
    ] {
        assert!(Endpoint::parse(s).is_err(), "{s}")
    }
}

#[test]
fn legacy_rfc2217_bookmark_keeps_its_port_and_line_settings() {
    // The old bookmarks store a flat port, while sessions use serialConfig.netPort.
    let (settings, mut bookmarks) = sample();
    let bridge = &mut bookmarks[0];
    bridge["adoptServerParams"] = json!(false);
    bridge["baudRate"] = json!(57600);
    bridge["dataBits"] = json!(7);
    bridge["stopBits"] = Value::Null;
    bridge["parity"] = json!("odd");
    bridge["flowControl"] = json!("hardware");

    let mut profile = Profile::import(settings, bookmarks).unwrap();
    let endpoint = Endpoint::from_session(&profile.bookmarks[0]).unwrap();
    assert_eq!(
        endpoint,
        Endpoint::parse("rfc2217 127.0.0.1 2217 57600 7 1 odd hardware").unwrap()
    );
    let session = endpoint.session();
    assert_eq!(session["serialConfig"]["netPort"], 2217);
    let restored = Endpoint::from_session(&session).unwrap();
    profile.bookmark("Restored bridge", &restored).unwrap();
    let saved = profile.bookmarks.last().unwrap();
    assert_eq!(saved["port"], 2217);
    assert!(saved.get("netPort").is_none());
    assert_eq!(Endpoint::from_session(saved).unwrap(), endpoint);
}

#[test]
fn serial_sessions_default_missing_and_null_fields_individually() {
    let serial = json!({"protocol": "serial", "serialConfig": {"portName": "COM100"}});
    assert_eq!(
        Endpoint::from_session(&serial).unwrap(),
        Endpoint::parse("serial COM100 9600 8 1 none none").unwrap()
    );

    let rfc = json!({
        "protocol": "rfc2217",
        "serialConfig": {
            "host": "localhost", "netPort": 2217,
            "baudRate": null, "dataBits": 7, "stopBits": null,
            "parity": "odd", "flowControl": null
        }
    });
    assert_eq!(
        Endpoint::from_session(&rfc).unwrap(),
        Endpoint::parse("rfc2217 localhost 2217 9600 7 1 odd none").unwrap()
    );
}

#[test]
fn serial_validation_preserves_session_and_command_errors() {
    for (key, value) in [
        ("baudRate", 0),
        ("dataBits", 4),
        ("dataBits", 9),
        ("stopBits", 0),
        ("stopBits", 3),
    ] {
        let mut session = json!({"protocol": "serial", "serialConfig": {"portName": "COM100"}});
        session["serialConfig"][key] = json!(value);
        assert_eq!(
            Endpoint::from_session(&session).unwrap_err(),
            "Invalid serial settings",
            "{key}={value}"
        );
    }
    for (args, message) in [
        ("0 4 3 bad", "Baud rate must be greater than zero"),
        ("9600 4 3 bad", "Unsupported data bits: 4"),
        ("9600 8 3 bad", "Unsupported stop bits: 3"),
        ("9600 8 1 bad", "Unsupported parity: bad"),
    ] {
        assert_eq!(
            Endpoint::parse(&format!("serial COM100 {args}")).unwrap_err(),
            message
        );
    }
}

const LIMIT: Duration = Duration::from_secs(5);
fn request() -> OpenTerminalRequest {
    OpenTerminalRequest {
        session_id: unique_id(),
        size: TerminalSize { cols: 80, rows: 24 },
        shell_path: String::new(),
        cwd: None,
    }
}
fn has(bytes: &[u8], pattern: &[u8]) -> bool {
    bytes.windows(pattern.len()).any(|p| p == pattern)
}
fn network(protocol: &str) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = Endpoint::parse(&format!(
        "{protocol} 127.0.0.1 {}",
        listener.local_addr().unwrap().port()
    ))
    .unwrap();
    for _ in 0..2 {
        let mut h = endpoint.open(&request()).unwrap();
        let events = h.take_events().unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(LIMIT)).unwrap();
        let data = match protocol {
            "telnet" => b"\xff\xfd\x1fOK".as_slice(),
            "rfc2217" => b"\xff\xfb\x00\xff\xfd\x00\xff\xfd\x2cOK",
            _ => b"OK",
        };
        peer.write_all(data).unwrap();
        let mut connected = false;
        let mut output = vec![];
        while !connected || output.len() < 2 {
            match events.recv_timeout(LIMIT).unwrap() {
                TerminalEvent::Output(b) => output.extend(b),
                TerminalEvent::Reconnected => connected = true,
                e => panic!("{protocol} {e:?}"),
            }
        }
        assert_eq!(output, b"OK");
        h.resize(TerminalSize {
            cols: 120,
            rows: 40,
        })
        .unwrap();
        h.write(b"data\xff\r").unwrap();
        let want = match protocol {
            "telnet" => b"data\xff\xff\r\0".as_slice(),
            "rfc2217" => b"data\xff\xff\r",
            _ => b"data\xff\r",
        };
        let mut wire = vec![];
        let mut buf = [0; 512];
        while !has(&wire, want) {
            let n = peer.read(&mut buf).unwrap();
            assert!(n > 0);
            wire.extend_from_slice(&buf[..n]);
        }
        match protocol {
            "telnet" => assert!(has(&wire, b"\xff\xfa\x1f\x00\x78\x00\x28\xff\xf0")),
            "rfc2217" => assert!(has(&wire, b"\xff\xfa\x2c\x01")),
            _ => assert_eq!(wire, want),
        }
        drop(peer);
        assert!(matches!(
            events.recv_timeout(LIMIT).unwrap(),
            TerminalEvent::Exit(_)
        ));
        h.close(CloseReason::LocalRequest).unwrap();
    }
}
#[test]
fn raw_tcp_lifecycle() {
    network("tcp")
}
#[test]
fn telnet_lifecycle() {
    network("telnet")
}
#[test]
fn rfc2217_lifecycle() {
    network("rfc2217")
}

#[cfg(unix)]
#[test]
fn serial_lifecycle_on_virtual_uart() {
    use serialport::SerialPort;
    let (mut master, slave) = serialport::TTYPort::pair().unwrap();
    master.set_timeout(LIMIT).unwrap();
    let ep = Endpoint::parse(&format!("serial {} 9600", slave.name().unwrap())).unwrap();
    // macOS PTYs have no hardware clock. serialport uses zero to skip the
    // IOSSIOSPEED ioctl, which otherwise fails with ENOTTY on the test pair.
    #[cfg(target_os = "macos")]
    let ep = {
        let Endpoint::Serial(device, mut params) = ep else {
            panic!("Expected a serial endpoint");
        };
        params.baud_rate = 0;
        Endpoint::Serial(device, params)
    };
    drop(slave);
    for _ in 0..2 {
        let mut h = ep.open(&request()).unwrap();
        let events = h.take_events().unwrap();
        assert_eq!(
            events.recv_timeout(LIMIT).unwrap(),
            TerminalEvent::Reconnected
        );
        h.resize(TerminalSize {
            cols: 140,
            rows: 40,
        })
        .unwrap();
        h.write(b"TX").unwrap();
        let mut bytes = [0; 2];
        master.read_exact(&mut bytes).unwrap();
        assert_eq!(&bytes, b"TX");
        master.write_all(b"RX").unwrap();
        assert_eq!(
            events.recv_timeout(LIMIT).unwrap(),
            TerminalEvent::Output(b"RX".to_vec().into())
        );
        h.close(CloseReason::LocalRequest).unwrap();
        assert!(h.write(b"closed").is_err());
        assert!(matches!(
            events.recv_timeout(LIMIT).unwrap(),
            TerminalEvent::Exit(_)
        ));
        assert!(matches!(
            events.recv_timeout(LIMIT),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
        ));
    }
}

#[test]
fn command_bar_preferences_preserve_saved_layout_and_exclude_transient_edits() {
    let root = std::env::temp_dir().join(unique_id());
    let file = root.join("workspace.json");
    let (settings, bookmarks) = sample();
    let mut profile = Profile::import(settings, bookmarks).unwrap();
    profile
        .save(&file, &profile.restore().unwrap().unwrap())
        .unwrap();
    let saved = Profile::load(&file).unwrap();
    profile.bookmarks.clear();
    profile.settings["inputHistory"] = json!(["temporary"]);
    profile.settings["workspaceState"] = Value::Null;
    profile.settings["quickButtons"] =
        json!([{"id":"test","label":"Interrupt","command":"^C","sendMode":"raw"}]);
    profile.settings["inputBarHeight"] = json!(0);
    profile.settings["showInputBar"] = json!(true);
    profile.save_input_bar(&file).unwrap();
    let next = Profile::load(&file).unwrap();
    assert_eq!(
        next.settings["workspaceState"],
        saved.settings["workspaceState"]
    );
    assert_eq!(next.bookmarks, saved.bookmarks);
    assert_eq!(
        next.settings["quickButtons"],
        profile.settings["quickButtons"]
    );
    assert_eq!(next.settings["inputBarHeight"], 0);
    assert!(next.settings["inputHistory"].is_null());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn dialog_saves_only_its_own_settings_or_public_bookmarks() {
    let (settings, bookmarks) = sample();
    let mut profile = Profile::import(settings, bookmarks).unwrap();
    let ws = profile.restore().unwrap().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workspace.json");
    profile.save(&path, &ws).unwrap();
    let before = Profile::load(&path).unwrap();
    profile.settings["fontSize"] = json!(21);
    profile.settings["nativeRenderer"] = json!("cell");
    profile.settings["workspaceState"] = Value::Null;
    profile.settings["apiKey"] = json!("secret-marker");
    profile.bookmarks[0]["name"] = json!("Renamed");
    profile.bookmarks[0]["password"] = json!("secret-marker");
    profile.save_preferences(&path, true, false).unwrap();
    let saved = Profile::load(&path).unwrap();
    assert_eq!(saved.settings["fontSize"], 21);
    assert_eq!(saved.settings["nativeRenderer"], "cell");
    assert_eq!(
        saved.settings["workspaceState"],
        before.settings["workspaceState"]
    );
    assert_eq!(saved.bookmarks, before.bookmarks);
    profile.settings["fontSize"] = json!(19);
    profile.save_preferences(&path, false, true).unwrap();
    let saved = Profile::load(&path).unwrap();
    assert_eq!(saved.settings["fontSize"], 21);
    assert_eq!(saved.bookmarks[0]["name"], "Renamed");
    assert!(!fs::read_to_string(&path).unwrap().contains("secret-marker"));
}

#[test]
fn device_controls_and_binary_send_use_the_same_negotiated_session() {
    use auraterm_native::{
        rfc2217::{ComPortState, SET_BAUDRATE, subnegotiation},
        transport::{Control, Device, parse_hex},
    };
    use std::time::Instant;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = Endpoint::parse(&format!(
        "rfc2217 127.0.0.1 {} 9600",
        listener.local_addr().unwrap().port()
    ))
    .unwrap();
    let (port, dev) = Device::port(endpoint);
    let mut handle = port.open(&request()).unwrap();
    let events = handle.take_events().unwrap();
    let mut peer = listener.accept().unwrap().0;
    peer.set_read_timeout(Some(LIMIT)).unwrap();
    peer.write_all(b"\xff\xfb\x00\xff\xfd\x00\xff\xfd\x2c")
        .unwrap();
    assert_eq!(
        events.recv_timeout(LIMIT).unwrap(),
        TerminalEvent::Reconnected
    );
    let deadline = Instant::now() + LIMIT;
    while dev.status().is_none() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut p = dev.status().unwrap().requested;
    p.baud_rate = 115200;
    for op in [
        Control::Params(p),
        Control::Dtr(false),
        Control::Rts(false),
        Control::Break,
    ] {
        dev.control(op).unwrap();
    }
    let frame = parse_hex("00 80 FF 0D 0A").unwrap();
    handle.write(&frame).unwrap();
    let mut wire = vec![];
    let mut buf = [0; 512];
    while !wire.ends_with(b"\x00\x80\xff\xff\r\n") {
        let n = peer.read(&mut buf).unwrap();
        assert!(n > 0 && Instant::now() < deadline);
        wire.extend_from_slice(&buf[..n]);
    }
    let mut tail = &wire[..];
    for expected in [
        subnegotiation(SET_BAUDRATE, &115200u32.to_be_bytes()),
        ComPortState::dtr_frame(false),
        ComPortState::rts_frame(false),
        ComPortState::break_frame(true),
        ComPortState::break_frame(false),
    ] {
        let start = tail
            .windows(expected.len())
            .position(|b| b == expected)
            .expect("missing or reordered control");
        tail = &tail[start + expected.len()..];
    }
    assert_eq!(tail, b"\x00\x80\xff\xff\r\n");
    peer.write_all(tail).unwrap();
    assert_eq!(
        events.recv_timeout(LIMIT).unwrap(),
        TerminalEvent::Output(frame.into())
    );
    handle.close(CloseReason::LocalRequest).unwrap();
    assert!(dev.control(Control::Break).is_err());
}
