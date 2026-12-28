#![cfg(feature = "workflows")]
use auraterm_native::{profile::unique_id, workflows::Workflows};
use auraterm_services::{
    self as svc,
    settings::{self, AiConfig},
    shared_session::SessionProtocol,
};
use auraterm_session_core::{
    pty_broker::{OpenTerminalRequest, PtyBroker, PtyLease, ScriptedTerminalAdapter, TerminalSize},
    terminal_event_hub::{TerminalEvent, TerminalEventHub},
};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    net::TcpListener,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("auraterm-p3-{}", unique_id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn request() -> OpenTerminalRequest {
    OpenTerminalRequest {
        session_id: "pane-1".into(),
        size: TerminalSize { cols: 80, rows: 24 },
        shell_path: String::new(),
        cwd: None,
    }
}

#[test]
fn native_and_services_share_rfc2217_negotiation_state() {
    use auraterm_native::{transport::Endpoint, util::TelnetIacFilter};
    use svc::rfc2217::{ComPortState, SET_BAUDRATE, subnegotiation};

    let Endpoint::Rfc(_, _, params, adopt) =
        Endpoint::parse("rfc2217 localhost 2217 115200").unwrap()
    else {
        panic!("expected RFC 2217 endpoint");
    };
    let mut codec = TelnetIacFilter::with_com_port(ComPortState::new(params, adopt));
    codec.initial_negotiation();
    codec.push(&[255, 253, 44]); // IAC DO COM-PORT-OPTION
    let reply = subnegotiation(SET_BAUDRATE + 100, &9600_u32.to_be_bytes());
    let filtered: svc::util::TelnetFiltered = codec.push(&reply);
    assert!(filtered.data.is_empty());
    let state = codec.com_port().unwrap();
    assert_eq!(state.requested().baud_rate, 115200);
    assert_eq!(state.effective().baud_rate, 9600);
    assert!(state.confirmed().baud_rate);
}

#[test]
fn view_only_expiry_revoke_and_stale_lease() {
    let temp = Temp::new();
    let flow = Workflows::new(temp.0.clone());
    let p = ScriptedTerminalAdapter::new();
    let state = p.state.clone();
    let broker = Arc::new(PtyBroker::new(
        Box::new(p),
        Arc::new(TerminalEventHub::new()),
    ));
    let id = "pane-1";
    let ticket = broker.begin_open(id);
    let lease = Arc::new(PtyLease::from_ticket(id, &ticket));
    broker.open_started(&ticket, request()).unwrap();
    let stream = flow.register(id, &broker, lease.clone());
    stream.identify(SessionProtocol::Local);
    let port = flow.share_port();
    let received = Arc::new(Mutex::new(vec![]));
    let sink = received.clone();
    let token = port.subscribe_rx(id, Box::new(move |e| sink.lock().unwrap().push(e.clone())));
    stream.observe(b"readable");
    assert_eq!(
        received.lock().unwrap()[0],
        TerminalEvent::Output(b"readable".to_vec().into())
    );
    svc::runtime().block_on(async {
        let write = || port.write_tx(SessionProtocol::Local, id, b"ok");
        assert!(write().await.is_err());
        stream.grant(Some(0));
        assert!(write().await.is_err());
        stream.grant(Some(60));
        assert!(
            port.write_tx(SessionProtocol::Ssh, id, b"bad")
                .await
                .is_err()
        );
        write().await.unwrap();
        let epoch = flow.generation();
        flow.enable_bridge(epoch).unwrap();
        flow.revoke();
        assert!(flow.enable_bridge(epoch).is_err());
        assert!(flow.approve(id, epoch, 60).is_err());
        assert!(write().await.is_err());
        stream.grant(Some(60));
        lease.close(&broker).unwrap();
        broker.open(request()).unwrap();
        assert!(write().await.is_err());
        flow.end(id);
        assert!(!port.contains(SessionProtocol::Local, id).await);
    });
    port.unsubscribe_rx(&token);
    assert_eq!(state.lock().unwrap().writes.len(), 1);
}

#[test]
fn stream_log_rule_unicode_boundary_and_cooldown() {
    let temp = Temp::new();
    let flow = Workflows::new(temp.0.clone());
    let p = ScriptedTerminalAdapter::new();
    let state = p.state.clone();
    let broker = Arc::new(PtyBroker::new(
        Box::new(p),
        Arc::new(TerminalEventHub::new()),
    ));
    let id = "pane-1";
    let ticket = broker.begin_open(id);
    let lease = Arc::new(PtyLease::from_ticket(id, &ticket));
    broker.open_started(&ticket, request()).unwrap();
    let stream = flow.register(id, &broker, lease);
    stream.arm(true).unwrap();
    stream.arm(false).unwrap();
    assert!(state.lock().unwrap().writes.is_empty());
    assert!(stream.rule("[", 2000, None).is_err());
    stream.rule("中文\\d+", 2000, Some("seen".into())).unwrap();
    stream.observe(b"not logged");
    let path = flow.log(id, true).unwrap();
    let duplicate = broker.begin_open(id);
    let _stale = flow.register(id, &broker, Arc::new(PtyLease::from_ticket(id, &duplicate)));
    assert!(Arc::ptr_eq(&flow.stream(id).unwrap(), &stream));
    assert!(flow.stream(id).unwrap().recording());
    for b in "中文1中文2".as_bytes() {
        stream.observe(&[*b])
    }
    flow.log(id, false).unwrap();
    stream.observe(b"after");
    assert_eq!(fs::read_to_string(path).unwrap(), "中文1中文2");
    assert_eq!(
        flow.drain()
            .iter()
            .filter(|(k, _)| k == "rule-match")
            .count(),
        1
    );
    assert_eq!(state.lock().unwrap().writes[0].1, b"seen");
    flow.end(id);
}
#[test]
fn preview_bookmarks_and_offline_sync_failure_preserve_local_changes() {
    let temp = Temp::new();
    let flow = Workflows::new(temp.0.clone());
    let app = &flow.app;
    let sample: Value = serde_json::from_str(include_str!("fixtures/connections.json")).unwrap();
    svc::stage(app, sample).unwrap();
    let before = svc::bookmarks(app).unwrap();
    svc::runtime().block_on(async{
        let v=app.invoke("get_sync_config",json!({})).await.unwrap();
        assert_eq!(v["autoSync"],false);
        assert!(app.invoke("cloud_sync_now",json!({"confirm_deletes":false})).await.is_err());
        assert!(app.invoke("assist_start",json!({"control_policy":"view_only","protocol":"local","label":"test","local_session_id":"gone"})).await.is_err());
        assert!(app.invoke("write_assist_input",json!({"id":"gone","data":"x"})).await.is_err());
        assert!(app.invoke("ssh_list_remote_dir",json!({"id":"gone"})).await.is_err());
    });
    assert_eq!(svc::bookmarks(app).unwrap(), before);
}
#[test]
fn ai_loopback_stream_and_cancellation() {
    let temp = Temp::new();
    let flow = Workflows::new(temp.0.clone());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let mut config = settings::get_settings(flow.app.clone()).unwrap();
    config.ai_config = AiConfig {
        enabled: true,
        provider: "openai-compatible".into(),
        base_url: Some(url.clone()),
        model: "loopback".into(),
        max_tokens: Some(64),
    };
    settings::save_settings(flow.app.clone(), config).unwrap();
    // Keep the listener accepting connections until the second request is
    // cancelled. A refused connection would otherwise race the cancel event.
    let _keep_alive = listener.try_clone().unwrap();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        let mut b = [0; 8192];
        let n = socket.read(&mut b).unwrap();
        assert!(String::from_utf8_lossy(&b[..n]).contains("/chat/completions"));
        let body = "data: {\"choices\":[{\"delta\":{\"content\":\"answer\"}}]}\n\ndata: [DONE]\n\n";
        write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",body.len(),body).unwrap();
    });
    svc::runtime().block_on(async {
        let app = &flow.app;
        app.invoke(
            "ai_set_api_key",
            json!({"api_key":"synthetic-test-key","provider":"openai-compatible","base_url":url}),
        )
        .await
        .unwrap();
        let ask = |id: &str| {
            app.invoke(
                "ai_chat_start",
                json!({"messages":[{"role":"user","content":"hello"}],"request_id":id}),
            )
        };
        ask("first").await.unwrap();
        let mut events = vec![];
        for _ in 0..100 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            events.extend(flow.drain());
            if events.iter().any(|(_, v)| v["kind"] == "done") {
                break;
            }
        }
        assert!(
            events.iter().any(|(_, v)| v["text"] == "answer"),
            "{events:?}"
        );
        assert!(events.iter().any(|(_, v)| v["kind"] == "done"));
        ask("second").await.unwrap();
        app.invoke("ai_chat_cancel", json!({"request_id":"second"}))
            .await
            .unwrap();
        assert!(flow.drain().iter().any(|(_, v)| v["kind"] == "cancelled"));
        assert!(
            !fs::read_to_string(temp.0.join("settings.json"))
                .unwrap()
                .contains("synthetic-test-key")
        );
    });
    server.join().unwrap();
}

#[cfg(unix)]
#[test]
#[ignore = "Run via native/tests/p3_loopback.py on an isolated Linux test host"]
fn isolated_openssh() {
    use auraterm_native::{ssh::SshPort, workflows};
    use auraterm_session_core::pty_broker::{CloseReason, LocalTerminalPort};
    use std::net::TcpStream;
    let env = |key: &str| std::env::var(format!("AURA_P3_{key}")).unwrap();
    let dir = PathBuf::from(env("FIXTURE"));
    let remote = dir.join("remote");
    let local = dir.join("local");
    let downloads = dir.join("downloads");
    fs::create_dir(&remote).unwrap();
    fs::create_dir(&local).unwrap();
    fs::create_dir(&downloads).unwrap();
    workflows::initialize(dir.join("preview")).unwrap();
    let flow = workflows::current().unwrap();
    let app = &flow.app;
    let connect = |port: &str| {
        SshPort::new(
            "127.0.0.1",
            port,
            &env("USER"),
            &env("PIN"),
            dir.join("client").to_str().unwrap(),
        )
        .unwrap()
        .open(&request())
        .unwrap()
    };
    let mut h = connect(&env("PORT"));
    let events = h.take_events().unwrap();
    let id = "pane-1";
    let rt = svc::runtime();
    let ready = || {
        for _ in 0..100 {
            if rt.block_on(svc::ssh::native_link::connected(app, id)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("SSH failed to attach");
    };
    ready();
    let execute = |name: &str, args: Value| {
        rt.block_on(async {
            tokio::time::timeout(Duration::from_secs(12), app.invoke(name, args))
                .await
                .unwrap()
                .unwrap()
        })
    };
    for mode in ["sftp", "scp"] {
        let name = format!("test {mode}.txt");
        let file = local.join(&name);
        let bytes = "中文 test\n".repeat(12000).into_bytes();
        fs::write(&file, &bytes).unwrap();
        execute(
            "ssh_upload_file",
            json!({"id":id,"remote_dir":remote,"local_path":file,"mode":mode,"transfer_id":mode,"resume":false}),
        );
        assert_eq!(fs::read(remote.join(&name)).unwrap(), bytes);
        let listing = execute("ssh_list_remote_dir", json!({"id":id,"path":remote}));
        assert!(listing.to_string().contains(&name));
        execute(
            "ssh_download_file",
            json!({"id":id,"remote_path":remote.join(&name),"local_dir":downloads,"mode":mode,"transfer_id":mode,"resume":false}),
        );
        assert_eq!(fs::read(downloads.join(&name)).unwrap(), bytes);
        if mode == "sftp" {
            fs::write(downloads.join(&name), &bytes[..512]).unwrap();
            execute(
                "ssh_download_file",
                json!({"id":id,"remote_path":remote.join(&name),"local_dir":downloads,"mode":mode,"resume":true}),
            );
            assert_eq!(fs::read(downloads.join(&name)).unwrap(), bytes);
        }
        println!("CHECK {mode} list, upload, download and byte comparison");
    }
    execute(
        "ssh_create_remote_dir",
        json!({"id":id,"parent_path":remote,"name":"notes"}),
    );
    let notes = remote.join("notes");
    let path = notes.join("one.txt");
    fs::write(&path, b"initial").unwrap();
    execute(
        "ssh_write_remote_text_file",
        json!({"id":id,"path":path,"content":"revision"}),
    );
    assert!(
        execute("ssh_read_remote_text_file", json!({"id":id,"path":path}))
            .to_string()
            .contains("revision")
    );
    execute(
        "ssh_remove_remote_entry",
        json!({"id":id,"path":path,"is_dir":false}),
    );
    execute(
        "ssh_remove_remote_entry",
        json!({"id":id,"path":notes,"is_dir":true}),
    );
    assert!(!notes.exists());
    println!("CHECK SFTP directory and text operations");
    let big = local.join("cancel.bin");
    fs::File::create(&big)
        .unwrap()
        .set_len(64 * 1024 * 1024)
        .unwrap();
    rt.block_on(async{
        let transfer=tokio::spawn({let app=app.clone();let remote=remote.clone();async move{
            app.invoke("ssh_upload_file",json!({"id":id,"remote_dir":remote,"local_path":big,"mode":"sftp","resume":false,"transfer_id":"cancel"})).await
        }});
        for _ in 0..200{
            if flow.drain().iter().any(|(_,v)|v["transferId"]=="cancel"&&v["status"]=="progress"){break}
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        app.invoke("ssh_cancel_transfer",json!({"transfer_id":"cancel"})).await.unwrap();
        assert!(transfer.await.unwrap().unwrap_err().contains("cancel"));
    });
    println!("CHECK SFTP cancelled while sending");
    let echo = TcpListener::bind("127.0.0.1:0").unwrap();
    let destination = echo.local_addr().unwrap().port();
    let free_port = || {
        TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    };
    for mode in ["local", "remote", "dynamic"] {
        let bind = free_port();
        let spec = json!({"id":mode,"type":mode,"bindAddress":"127.0.0.1","bindPort":bind,"destHost":"127.0.0.1","destPort":destination});
        execute("ssh_start_tunnel", json!({"session_id":id,"spec":spec}));
        let mut client = TcpStream::connect(("127.0.0.1", bind)).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        if mode == "dynamic" {
            client.write_all(&[5, 1, 0]).unwrap();
            let mut answer = [0; 2];
            client.read_exact(&mut answer).unwrap();
            assert_eq!(answer, [5, 0]);
            let mut req = vec![5, 1, 0, 1, 127, 0, 0, 1];
            req.extend(destination.to_be_bytes());
            client.write_all(&req).unwrap();
            let mut answer = [0; 10];
            client.read_exact(&mut answer).unwrap();
            assert_eq!(answer[1], 0);
        }
        client.write_all(b"ping").unwrap();
        let (mut peer, _) = echo.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut b = [0; 4];
        peer.read_exact(&mut b).unwrap();
        assert_eq!(&b, b"ping");
        peer.write_all(b"pong").unwrap();
        client.read_exact(&mut b).unwrap();
        assert_eq!(&b, b"pong");
        drop(peer);
        drop(client);
        execute("ssh_stop_tunnel", json!({"session_id":id,"tunnel_id":mode}));
        std::thread::sleep(Duration::from_millis(120));
        assert!(TcpStream::connect(("127.0.0.1", bind)).is_err());
        println!("CHECK {mode} forwarding and listener shutdown");
    }
    let bind = free_port();
    execute(
        "ssh_start_tunnel",
        json!({"session_id":id,"spec":{"id":"exit","type":"dynamic","bindPort":bind}}),
    );
    h.close(CloseReason::LocalRequest).unwrap();
    while !matches!(
        events.recv_timeout(Duration::from_secs(6)).unwrap(),
        TerminalEvent::Exit(_)
    ) {}
    std::thread::sleep(Duration::from_millis(150));
    assert!(TcpStream::connect(("127.0.0.1", bind)).is_err());
    assert!(
        execute("ssh_list_tunnels", json!({"session_id":id}))
            .as_array()
            .unwrap()
            .is_empty()
    );
    // Interrupt only our own loopback connection while a listener is live.
    let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy_port = proxy.local_addr().unwrap().port().to_string();
    let service_port = env("PORT").parse::<u16>().unwrap();
    let mut second = connect(&proxy_port);
    let messages = second.take_events().unwrap();
    let (mut local, _) = proxy.accept().unwrap();
    let mut server = TcpStream::connect(("127.0.0.1", service_port)).unwrap();
    let mut down = server.try_clone().unwrap();
    let mut up = local.try_clone().unwrap();
    let disconnect = local.try_clone().unwrap();
    let copy1 = std::thread::spawn(move || {
        let _ = std::io::copy(&mut local, &mut server);
        let _ = server.shutdown(std::net::Shutdown::Both);
    });
    let copy2 = std::thread::spawn(move || {
        let _ = std::io::copy(&mut down, &mut up);
    });
    ready();
    execute("ssh_list_remote_dir", json!({"id":id,"path":remote}));
    execute(
        "ssh_start_tunnel",
        json!({"session_id":id,"spec":{"id":"outage","type":"dynamic","bindPort":bind}}),
    );
    disconnect.shutdown(std::net::Shutdown::Both).unwrap();
    while !matches!(
        messages.recv_timeout(Duration::from_secs(8)).unwrap(),
        TerminalEvent::Exit(_)
    ) {}
    copy1.join().unwrap();
    copy2.join().unwrap();
    assert!(!rt.block_on(svc::ssh::native_link::connected(app, id)));
    std::thread::sleep(Duration::from_millis(150));
    assert!(TcpStream::connect(("127.0.0.1", bind)).is_err());
    let mut third = connect(&env("PORT"));
    let events = third.take_events().unwrap();
    ready();
    let listing = execute("ssh_list_remote_dir", json!({"id":id,"path":remote}));
    assert!(listing.to_string().contains("test sftp.txt"));
    third.close(CloseReason::LocalRequest).unwrap();
    while !matches!(
        events.recv_timeout(Duration::from_secs(6)).unwrap(),
        TerminalEvent::Exit(_)
    ) {}
    println!("CHECK teardown, TCP interruption, listener cleanup, reconnect and SFTP");
}

#[test]
fn zmodem_binary_roundtrip_and_cancel() {
    use svc::zmodem::ZmodemState;
    let temp = Temp::new();
    let flow = Workflows::new(temp.0.clone());
    let app = &flow.app;
    let z = app.state::<ZmodemState>();
    let partial = z.process_incoming(app, "rx", b"prompt **\x18");
    assert_eq!(partial.terminal, b"prompt ");
    let ready = z.process_incoming(app, "rx", b"B00000000000000\r\x8a\x11");
    assert!(ready.terminal.is_empty());
    assert!(!ready.response.is_empty());
    let begin = z.process_incoming(app, "tx", &ready.response);
    assert!(begin.terminal.is_empty());
    let payload: Vec<u8> = (0..=255).cycle().take(85000).collect();
    let mut wire = z
        .start_send(app, "tx", "sample.bin".into(), payload.clone())
        .unwrap();
    for _ in 0..200 {
        let ack = z.process_incoming(app, "rx", &wire);
        assert!(ack.terminal.is_empty());
        if ack.response.is_empty() {
            break;
        }
        let data = z.process_incoming(app, "tx", &ack.response);
        assert!(data.terminal.is_empty());
        wire = data.response;
        if wire.is_empty() {
            break;
        }
    }
    let events = flow.drain();
    assert!(
        events
            .iter()
            .any(|(_, v)| v["status"] == "completed" && v["direction"] == "download"),
        "{events:?}"
    );
    assert_eq!(
        fs::read(temp.0.join("downloads/sample.bin")).unwrap(),
        payload
    );
    let ready = z.process_incoming(app, "partial", b"**\x18B00000000000000\r\x8a\x11");
    z.process_incoming(app, "sender", &ready.response);
    let header = z
        .start_send(app, "sender", "cancelled.bin".into(), vec![0; 100_000])
        .unwrap();
    let ack = z.process_incoming(app, "partial", &header);
    assert!(!ack.response.is_empty());
    assert!(
        flow.drain()
            .iter()
            .any(|(_, v)| v["id"] == "partial" && v["status"] == "started")
    );
    assert!(!temp.0.join("downloads/cancelled.bin").exists());
    z.cancel(app, "partial");
    z.cancel(app, "sender");
    assert_eq!(fs::read_dir(temp.0.join("downloads")).unwrap().count(), 1);
    z.process_incoming(app, "other", &ready.response);
    assert!(z.cancel(app, "other").starts_with(&[0x18; 8]));
    assert_eq!(z.process_incoming(app, "other", b"back").terminal, b"back");
}

#[test]
fn bookmark_share_preview_is_inert_until_applied() {
    let temp = Temp::new();
    let flow = Workflows::new(temp.0.clone());
    let app = &flow.app;
    let sample: Value = serde_json::from_str(include_str!("fixtures/connections.json")).unwrap();
    let bundle = json!({"format":"auraterm-bookmarks","version":1,"connections":sample});
    assert!(svc::fields("auraxlab_account_delete").is_none());
    assert!(svc::fields("cloud_bridge_set_allow_remote_send").is_none());
    svc::runtime().block_on(async {
        let plan=app.invoke("preview_bookmark_import",json!({"format":"auraterm","content":bundle.to_string()})).await.unwrap();
        assert_eq!(plan["entries"].as_array().unwrap().len(),2);
        assert_eq!(svc::bookmarks(app).unwrap(),json!([]));
        let input=json!({"plan_id":plan["planId"],"decisions":[],"trust":{"allowCommands":false,"allowCredentials":false}});
        app.invoke("apply_bookmark_import",input.clone()).await.unwrap();
        assert_eq!(svc::bookmarks(app).unwrap().as_array().unwrap().len(),2);
        assert!(app.invoke("apply_bookmark_import",input).await.is_err());
    });
}
