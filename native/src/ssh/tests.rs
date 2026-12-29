use super::*;

#[tokio::test]
async fn pinned_session_resizes_and_echoes_and_rejects_mismatch() {
    for valid in [true, false] {
        let attempts = if valid { 2 } else { 1 };
        let (client, server) = loopback::create(valid, false, attempts).await.unwrap();
        for _ in 0..attempts {
            let mut handle = client
                .open(&OpenTerminalRequest {
                    session_id: "loopback".into(),
                    size: TerminalSize { cols: 80, rows: 24 },
                    shell_path: String::new(),
                    cwd: None,
                })
                .unwrap();
            tokio::task::spawn_blocking(move || {
                let events = handle.take_events().unwrap();
                let read = || events.recv_timeout(Duration::from_secs(10)).unwrap();
                if valid {
                    assert_eq!(read(), TerminalEvent::Output(b"ready".to_vec().into()));
                    handle
                        .resize(TerminalSize {
                            cols: 100,
                            rows: 30,
                        })
                        .unwrap();
                    assert_eq!(read(), TerminalEvent::Output(b"100x30".to_vec().into()));
                    handle.write("你好".as_bytes()).unwrap();
                    assert_eq!(
                        read(),
                        TerminalEvent::Output("你好".as_bytes().to_vec().into())
                    );
                    handle.close(CloseReason::LocalRequest).unwrap();
                    assert!(matches!(read(), TerminalEvent::Exit(_)));
                } else {
                    assert!(
                        matches!(read(),TerminalEvent::Exit(error) if error.contains("fingerprint"))
                    );
                }
            })
            .await
            .unwrap();
        }
        tokio::time::timeout(Duration::from_secs(10), server)
            .await
            .unwrap()
            .unwrap();
    }
}

use russh::{
    Channel, ChannelId, MethodKind,
    keys::{Algorithm, HashAlg, key::safe_rng},
    server,
};
use std::borrow::Cow;
struct TestServer {
    upstream: Option<u16>,
    otp: bool,
    accepted: bool,
}
impl server::Handler for TestServer {
    type Error = russh::Error;
    async fn auth_publickey(
        &mut self,
        user: &str,
        _: server::VerifiedPublicKey<'_>,
    ) -> Result<server::Auth, Self::Error> {
        Ok(server::Auth::Reject {
            partial_success: user == "demo",
            proceed_with_methods: Some(russh::MethodSet::from(
                &[MethodKind::KeyboardInteractive, MethodKind::Password][..],
            )),
        })
    }
    async fn auth_password(
        &mut self,
        user: &str,
        password: &str,
    ) -> Result<server::Auth, Self::Error> {
        if user != "demo" || password != " demo password " {
            return Ok(server::Auth::Reject {
                partial_success: false,
                proceed_with_methods: Some(russh::MethodSet::from(&[MethodKind::Password][..])),
            });
        }
        self.accepted = true;
        if self.otp {
            Ok(server::Auth::Reject {
                partial_success: true,
                proceed_with_methods: Some(russh::MethodSet::from(
                    &[MethodKind::KeyboardInteractive][..],
                )),
            })
        } else {
            Ok(server::Auth::Accept)
        }
    }
    async fn auth_keyboard_interactive<'a>(
        &'a mut self,
        _: &str,
        _: &str,
        response: Option<server::Response<'a>>,
    ) -> Result<server::Auth, Self::Error> {
        if !self.accepted {
            return Ok(server::Auth::reject());
        }
        Ok(match response {
            None => server::Auth::Partial {
                name: Cow::Borrowed("MFA"),
                instructions: Cow::Borrowed("Confirm"),
                prompts: Cow::Owned(vec![
                    (Cow::Borrowed("OTP"), false),
                    (Cow::Borrowed("PIN"), false),
                ]),
            },
            Some(mut answers) => {
                if answers.next().as_deref() == Some(&b"1357"[..])
                    && answers.next().as_deref() == Some(&b"42"[..])
                {
                    server::Auth::Accept
                } else {
                    server::Auth::reject()
                }
            }
        })
    }
    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<server::Msg>,
        host: &str,
        port: u32,
        _: &str,
        _: u32,
        reply: server::ChannelOpenHandle,
        _: &mut server::Session,
    ) -> Result<(), Self::Error> {
        assert_eq!(host, "remote.invalid");
        assert_eq!(Some(port as u16), self.upstream);
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port as u16)).await?;
        reply.accept().await;
        tokio::spawn(async move {
            let _ = tokio::io::copy_bidirectional(&mut channel.into_stream(), &mut stream).await;
        });
        Ok(())
    }
    async fn channel_open_session(
        &mut self,
        _: Channel<server::Msg>,
        reply: server::ChannelOpenHandle,
        _: &mut server::Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }
    async fn agent_request(
        &mut self,
        id: ChannelId,
        s: &mut server::Session,
    ) -> Result<bool, Self::Error> {
        s.data(id, b"forward requested".to_vec())?;
        Ok(true)
    }
    async fn shell_request(
        &mut self,
        id: ChannelId,
        s: &mut server::Session,
    ) -> Result<(), Self::Error> {
        s.channel_success(id)?;
        s.data(id, b"connected".to_vec())
    }
    async fn pty_request(
        &mut self,
        id: ChannelId,
        _: &str,
        _: u32,
        _: u32,
        _: u32,
        _: u32,
        _: &[(russh::Pty, u32)],
        s: &mut server::Session,
    ) -> Result<(), Self::Error> {
        s.channel_success(id)
    }
    async fn data(
        &mut self,
        id: ChannelId,
        bytes: &[u8],
        s: &mut server::Session,
    ) -> Result<(), Self::Error> {
        if self.upstream.is_some() {
            return Ok(());
        }
        s.data(id, bytes.to_vec())
    }
}
async fn fixture(
    upstream: Option<u16>,
    otp: bool,
) -> (Host, input::UnboundedReceiver<std::net::TcpStream>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let key = PrivateKey::random(&mut safe_rng(), Algorithm::Ed25519).unwrap();
    let host = Host {
        host: "127.0.0.1".into(),
        port: listener.local_addr().unwrap().port(),
        user: "demo".into(),
        auth_type: Auth::Password,
        host_fingerprint: key.public_key().fingerprint(HashAlg::Sha256).to_string(),
    };
    let (tx, rx) = input::unbounded_channel();
    tokio::spawn(async move {
        let mut config = server::Config::default();
        config.auth_rejection_time = Duration::ZERO;
        config.keys = vec![key];
        let config = Arc::new(config);
        while let Ok((stream, _)) = listener.accept().await {
            let stream = stream.into_std().unwrap();
            if tx.send(stream.try_clone().unwrap()).is_err() {
                return;
            }
            let stream = tokio::net::TcpStream::from_std(stream).unwrap();
            let config = config.clone();
            tokio::spawn(async move {
                if let Ok(session) = server::run_stream(
                    config,
                    stream,
                    TestServer {
                        upstream,
                        otp,
                        accepted: false,
                    },
                )
                .await
                {
                    let _ = session.await;
                }
            });
        }
    });
    (host, rx)
}
fn open(
    route: Route,
) -> (
    Box<dyn TerminalHandle>,
    mpsc::Receiver<TerminalEvent>,
    async_channel::Receiver<Prompt>,
) {
    let (port, rx) = SshPort::interactive(route);
    let mut h = port
        .open(&OpenTerminalRequest {
            session_id: "synthetic".into(),
            size: TerminalSize { cols: 80, rows: 24 },
            shell_path: String::new(),
            cwd: None,
        })
        .unwrap();
    let events = h.take_events().unwrap();
    (h, events, rx)
}
async fn next(rx: &async_channel::Receiver<Prompt>) -> Prompt {
    timeout(Duration::from_secs(6), rx.recv())
        .await
        .unwrap()
        .unwrap()
}
async fn event(events: &mpsc::Receiver<TerminalEvent>) -> TerminalEvent {
    timeout(Duration::from_secs(6), async {
        loop {
            match events.try_recv() {
                Ok(e) => return e,
                Err(mpsc::TryRecvError::Empty) => {
                    tokio::time::sleep(Duration::from_millis(10)).await
                }
                Err(_) => panic!("closed"),
            }
        }
    })
    .await
    .unwrap()
}
#[tokio::test]
async fn password_then_two_challenges_through_two_jump_hosts() {
    let (mut target, _target_socket) = fixture(None, true).await;
    let (mut jump, _jump_socket) = fixture(Some(target.port), false).await;
    let (edge, _edge_socket) = fixture(Some(jump.port), false).await;
    jump.host = "remote.invalid".into();
    target.host = "remote.invalid".into();
    let (mut h, events, rx) = open(Route {
        target: target.clone(),
        jump_hosts: vec![edge.clone(), jump.clone()],
        auto_reconnect: false,
    });
    for host in [edge, jump, target] {
        let prompt = next(&rx).await;
        assert_eq!(prompt.label, host.label());
        assert!(matches!(prompt.question, Question::Password));
        prompt.reply.send(" demo password ".into()).unwrap();
    }
    for (name, answer) in [("OTP", "1357"), ("PIN", "42")] {
        let prompt = next(&rx).await;
        assert!(matches!(prompt.question,Question::Challenge(ref text) if text.ends_with(name)));
        prompt.reply.send(answer.into()).unwrap();
    }
    assert_eq!(
        event(&events).await,
        TerminalEvent::Output(b"connected".to_vec().into())
    );
    h.close(CloseReason::LocalRequest).unwrap();
}
#[tokio::test]
async fn connection_loss_reauthenticates_without_replaying_offline_input() {
    let (target, mut sockets) = fixture(None, false).await;
    let (mut h, events, rx) = open(Route {
        target,
        jump_hosts: vec![],
        auto_reconnect: true,
    });
    next(&rx)
        .await
        .reply
        .send(" demo password ".into())
        .unwrap();
    assert_eq!(
        event(&events).await,
        TerminalEvent::Output(b"connected".to_vec().into())
    );
    sockets
        .recv()
        .await
        .unwrap()
        .shutdown(std::net::Shutdown::Both)
        .unwrap();
    let lost = event(&events).await;
    assert!(matches!(lost, TerminalEvent::Disconnected(_)), "{lost:?}");
    assert!(h.write(b"stale").is_err());
    assert_eq!(event(&events).await, TerminalEvent::Reconnected);
    assert_eq!(
        event(&events).await,
        TerminalEvent::Output(b"connected".to_vec().into())
    );
    assert!(
        h.write(&vec![
            0;
            auraterm_session_core::pty_broker::MAX_INPUT_BYTES + 1
        ])
        .unwrap_err()
        .contains("8 MiB")
    );
    h.write(b"ok").unwrap();
    assert_eq!(
        event(&events).await,
        TerminalEvent::Output(b"ok".to_vec().into())
    );
    h.close(CloseReason::LocalRequest).unwrap();
}
#[tokio::test]
async fn cancelling_login_or_rejecting_host_stops_retries() {
    for mismatch in [false, true] {
        let (mut target, _socket) = fixture(None, false).await;
        if mismatch {
            target.host_fingerprint = format!("SHA256:{}", "b".repeat(43))
        }
        let (_handle, events, rx) = open(Route {
            target,
            jump_hosts: vec![],
            auto_reconnect: true,
        });
        if !mismatch {
            drop(next(&rx).await)
        }
        assert!(matches!(event(&events).await, TerminalEvent::Exit(_)));
        assert!(rx.is_empty());
    }
}

#[tokio::test]
async fn rejected_password_stops_without_retries_or_secret_in_status() {
    let (target, mut sockets) = fixture(None, false).await;
    let (_h, events, rx) = open(Route {
        target,
        jump_hosts: vec![],
        auto_reconnect: true,
    });
    next(&rx).await.reply.send("wrong-secret".into()).unwrap();
    let TerminalEvent::Exit(msg) = event(&events).await else {
        panic!("authentication failure must end the session")
    };
    assert!(msg.ends_with("SSH authentication failed"));
    assert!(!msg.contains("wrong-secret"));
    assert!(rx.is_empty());
    assert!(sockets.try_recv().is_ok());
    assert!(sockets.try_recv().is_err());
}

#[cfg(feature = "workflows")]
#[tokio::test]
async fn encrypted_key_then_additional_password() {
    let (mut target, _sockets) = fixture(None, false).await;
    target.auth_type = Auth::KeyPassword;
    let key = PrivateKey::random(&mut safe_rng(), Algorithm::Ed25519)
        .unwrap()
        .encrypt(&mut safe_rng(), "temporary phrase")
        .unwrap();
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(
        file.path(),
        key.to_openssh(russh::keys::ssh_key::LineEnding::LF)
            .unwrap()
            .as_bytes(),
    )
    .unwrap();
    let (mut h, events, rx) = open(Route {
        target,
        jump_hosts: vec![],
        auto_reconnect: false,
    });
    let prompt = next(&rx).await;
    assert!(matches!(prompt.question, Question::KeyFile));
    prompt
        .reply
        .send(file.path().to_str().unwrap().into())
        .unwrap();
    let prompt = next(&rx).await;
    assert!(matches!(prompt.question, Question::Passphrase));
    prompt.reply.send("temporary phrase".into()).unwrap();
    let prompt = next(&rx).await;
    assert!(matches!(prompt.question, Question::Password));
    prompt.reply.send(" demo password ".into()).unwrap();
    assert_eq!(
        event(&events).await,
        TerminalEvent::Output(b"connected".to_vec().into())
    );
    h.close(CloseReason::LocalRequest).unwrap();
}

#[tokio::test]
async fn reconnect_reprompts_for_mfa_and_manual_close_interrupts_backoff() {
    let (target, mut sockets) = fixture(None, true).await;
    let (mut h, events, rx) = open(Route {
        target,
        jump_hosts: vec![],
        auto_reconnect: true,
    });
    next(&rx)
        .await
        .reply
        .send(" demo password ".into())
        .unwrap();
    for attempt in 0..2 {
        for answer in ["1357", "42"] {
            let prompt = next(&rx).await;
            assert!(matches!(prompt.question, Question::Challenge(_)));
            prompt.reply.send(answer.into()).unwrap();
        }
        if attempt == 1 {
            assert_eq!(event(&events).await, TerminalEvent::Reconnected);
        }
        assert_eq!(
            event(&events).await,
            TerminalEvent::Output(b"connected".to_vec().into())
        );
        sockets
            .recv()
            .await
            .unwrap()
            .shutdown(std::net::Shutdown::Both)
            .unwrap();
        let TerminalEvent::Disconnected(reason) = event(&events).await else {
            panic!("expected backoff")
        };
        assert!(reason.contains(&format!("{}/6", attempt + 1)));
    }
    h.close(CloseReason::LocalRequest).unwrap();
    assert_eq!(
        event(&events).await,
        TerminalEvent::Exit("SSH closed".into())
    );
    assert!(rx.is_empty());
}

#[tokio::test]
async fn dialog_probe_and_login_keep_hop_credentials_scoped() {
    let (mut target, _target_socket) = fixture(None, false).await;
    let (jump, _jump_socket) = fixture(Some(target.port), false).await;
    assert_eq!(
        probe_fingerprint(&jump.host, jump.port).await.unwrap(),
        jump.host_fingerprint
    );
    target.host = "remote.invalid".into();
    let route = Route {
        target: target.clone(),
        jump_hosts: vec![jump],
        auto_reconnect: false,
    };
    let (port, rx) = SshPort::with_logins(
        route,
        vec![
            LoginInput {
                password: Some(zeroize::Zeroizing::new(" demo password ".into())),
                ..Default::default()
            },
            LoginInput::default(),
        ],
    );
    let mut h = port
        .open(&OpenTerminalRequest {
            session_id: "form".into(),
            size: TerminalSize { cols: 80, rows: 24 },
            shell_path: String::new(),
            cwd: None,
        })
        .unwrap();
    let events = h.take_events().unwrap();
    let prompt = next(&rx).await;
    assert_eq!(prompt.label, target.label());
    prompt.reply.send(" demo password ".into()).unwrap();
    assert_eq!(
        event(&events).await,
        TerminalEvent::Output(b"connected".to_vec().into())
    );
    h.close(CloseReason::LocalRequest).unwrap();
}

#[cfg(feature = "workflows")]
#[tokio::test]
async fn remember_only_accepted_password_and_reopen_without_prompt() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("test.json");
    let (target, _socket) = fixture(None, false).await;
    let route = Route {
        target,
        jump_hosts: vec![],
        auto_reconnect: false,
    };
    let login = || BookmarkLogin::new(&path, "demo", false, Default::default(), false);
    let start = || {
        let (mut port, rx) = SshPort::interactive(route.clone());
        port.set_bookmark(Some(login()));
        let mut h = port
            .open(&OpenTerminalRequest {
                session_id: "remember-test".into(),
                size: TerminalSize { cols: 80, rows: 24 },
                shell_path: String::new(),
                cwd: None,
            })
            .unwrap();
        let events = h.take_events().unwrap();
        (h, events, rx)
    };
    for (password, remember, ok) in [
        ("wrong", true, false),
        (" demo password ", false, true),
        (" demo password ", true, true),
    ] {
        let (mut h, events, rx) = start();
        let prompt = next(&rx).await;
        let Question::BookmarkPassword(flag, false) = prompt.question else {
            panic!("missing remember option")
        };
        flag.store(remember, Ordering::Release);
        prompt.reply.send(password.into()).unwrap();
        if ok {
            assert_eq!(
                event(&events).await,
                TerminalEvent::Output(b"connected".to_vec().into())
            );
        } else {
            assert!(matches!(event(&events).await, TerminalEvent::Exit(_)));
        }
        h.close(CloseReason::LocalRequest).unwrap();
        assert_eq!(path.with_added_extension("ssh").exists(), ok && remember);
    }
    let (mut h, events, rx) = start();
    assert_eq!(
        event(&events).await,
        TerminalEvent::Output(b"connected".to_vec().into())
    );
    assert!(rx.is_empty());
    h.close(CloseReason::LocalRequest).unwrap();
    // Simulate a password changed on the server. A saved rejection must
    // offer a single manual retry, then replace the old value on success.
    let mut old = login::Credentials::default();
    old.input.password = Some(zeroize::Zeroizing::new("expired".into()));
    old.remember = Some(Arc::new(std::sync::atomic::AtomicBool::new(true)));
    old.accepted_password = true;
    login()
        .save_after_login(&route, &[old], &async_channel::bounded(1).0)
        .await
        .unwrap();
    let (mut h, events, rx) = start();
    let prompt = next(&rx).await;
    let Question::BookmarkPassword(flag, true) = prompt.question else {
        panic!("expected manual retry")
    };
    flag.store(true, Ordering::Release);
    prompt.reply.send(" demo password ".into()).unwrap();
    assert_eq!(
        event(&events).await,
        TerminalEvent::Output(b"connected".to_vec().into())
    );
    h.close(CloseReason::LocalRequest).unwrap();
    let (mut h, events, rx) = start();
    assert_eq!(
        event(&events).await,
        TerminalEvent::Output(b"connected".to_vec().into())
    );
    assert!(rx.is_empty());
    h.close(CloseReason::LocalRequest).unwrap();
    login().forget().unwrap();
    let (mut h, _, rx) = start();
    assert!(matches!(
        next(&rx).await.question,
        Question::BookmarkPassword(_, false)
    ));
    h.close(CloseReason::LocalRequest).unwrap();
}

#[tokio::test]
async fn forwarding_requires_explicit_login_consent() {
    let (target, _socket) = fixture(None, false).await;
    for forward_agent in [false, true] {
        let route = Route {
            target: target.clone(),
            jump_hosts: vec![],
            auto_reconnect: false,
        };
        let (port, _) = SshPort::with_logins(
            route,
            vec![LoginInput {
                password: Some(zeroize::Zeroizing::new(" demo password ".into())),
                forward_agent,
                ..Default::default()
            }],
        );
        let mut h = port
            .open(&OpenTerminalRequest {
                session_id: "forward".into(),
                size: TerminalSize { cols: 80, rows: 24 },
                shell_path: String::new(),
                cwd: None,
            })
            .unwrap();
        let events = h.take_events().unwrap();
        if forward_agent {
            assert_eq!(
                event(&events).await,
                TerminalEvent::Output(b"forward requested".to_vec().into())
            );
        }
        assert_eq!(
            event(&events).await,
            TerminalEvent::Output(b"connected".to_vec().into())
        );
        h.close(CloseReason::LocalRequest).unwrap();
    }
}
