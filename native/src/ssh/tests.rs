use super::*;
use russh::{
    Channel, ChannelId, Pty,
    keys::{Algorithm, HashAlg, key::safe_rng},
    server,
};
use tokio::net::TcpListener;

struct Echo(PublicKey);

impl server::Handler for Echo {
    type Error = russh::Error;
    async fn auth_publickey(
        &mut self,
        user: &str,
        key: &PublicKey,
    ) -> Result<server::Auth, Self::Error> {
        Ok(if user == "test" && key == &self.0 {
            server::Auth::Accept
        } else {
            server::Auth::reject()
        })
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
    async fn pty_request(
        &mut self,
        id: ChannelId,
        term: &str,
        cols: u32,
        rows: u32,
        _: u32,
        _: u32,
        _: &[(Pty, u32)],
        s: &mut server::Session,
    ) -> Result<(), Self::Error> {
        assert_eq!((term, cols, rows), ("xterm-256color", 80, 24));
        s.channel_success(id)
    }
    async fn shell_request(
        &mut self,
        id: ChannelId,
        s: &mut server::Session,
    ) -> Result<(), Self::Error> {
        s.channel_success(id)?;
        s.data(id, b"ready".to_vec())
    }
    async fn window_change_request(
        &mut self,
        id: ChannelId,
        cols: u32,
        rows: u32,
        _: u32,
        _: u32,
        s: &mut server::Session,
    ) -> Result<(), Self::Error> {
        s.data(id, format!("{cols}x{rows}").into_bytes())
    }
    async fn data(
        &mut self,
        id: ChannelId,
        bytes: &[u8],
        s: &mut server::Session,
    ) -> Result<(), Self::Error> {
        s.data(id, bytes.to_vec())
    }
}

async fn loopback(valid_pin: bool) -> (Box<dyn TerminalHandle>, tokio::task::JoinHandle<()>) {
    let key = PrivateKey::random(&mut safe_rng(), Algorithm::Ed25519).unwrap();
    let host = PrivateKey::random(&mut safe_rng(), Algorithm::Ed25519).unwrap();
    let pin = if valid_pin {
        host.public_key()
    } else {
        key.public_key()
    }
    .fingerprint(HashAlg::Sha256)
    .to_string();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let public = key.public_key().clone();
    let task = tokio::spawn(async move {
        let config = server::Config {
            keys: vec![host],
            ..Default::default()
        };
        let (stream, _) = listener.accept().await.unwrap();
        if let Ok(session) = server::run_stream(Arc::new(config), stream, Echo(public)).await {
            let _ = session.await;
        }
    });
    let client = SshPort {
        host: "127.0.0.1".into(),
        port,
        user: "test".into(),
        pin,
        key: Arc::new(key),
    };
    let handle = client
        .open(&OpenTerminalRequest {
            session_id: "loopback".into(),
            size: TerminalSize { cols: 80, rows: 24 },
            shell_path: String::new(),
            cwd: None,
        })
        .unwrap();
    (handle, task)
}

#[tokio::test]
async fn pinned_session_resizes_and_echoes_and_rejects_mismatch() {
    for valid in [true, false] {
        let (mut handle, server) = loopback(valid).await;
        tokio::task::spawn_blocking(move || {
            let events = handle.take_events().unwrap();
            let read = || events.recv_timeout(Duration::from_secs(10)).unwrap();
            if valid {
                assert_eq!(read(), TerminalEvent::Output(b"ready".to_vec()));
                handle
                    .resize(TerminalSize {
                        cols: 100,
                        rows: 30,
                    })
                    .unwrap();
                assert_eq!(read(), TerminalEvent::Output(b"100x30".to_vec()));
                handle.write("你好".as_bytes()).unwrap();
                assert_eq!(read(), TerminalEvent::Output("你好".as_bytes().to_vec()));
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
        tokio::time::timeout(Duration::from_secs(10), server)
            .await
            .unwrap()
            .unwrap();
    }
}
