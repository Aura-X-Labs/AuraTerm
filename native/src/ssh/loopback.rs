use super::*;
use russh::{
    Channel, ChannelId, Pty,
    keys::{Algorithm, HashAlg, PublicKey, key::safe_rng},
    server,
};
use tokio::net::TcpListener;

struct Echo(PublicKey, Option<u32>);

impl server::Handler for Echo {
    type Error = russh::Error;
    async fn auth_publickey(
        &mut self,
        user: &str,
        key: server::VerifiedPublicKey<'_>,
    ) -> Result<server::Auth, Self::Error> {
        Ok(if user == "test" && key.public_key == &self.0 {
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
        if self.1.is_none() {
            assert_eq!((term, cols, rows), ("xterm-256color", 80, 24));
        }
        s.channel_success(id)
    }
    async fn shell_request(
        &mut self,
        id: ChannelId,
        s: &mut server::Session,
    ) -> Result<(), Self::Error> {
        s.channel_success(id)?;
        if self.1.is_some() {
            s.data(id, b"READY\r\n".to_vec())
        } else {
            s.data(id, b"ready".to_vec())
        }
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
        if self.1.is_some() {
            return Ok(());
        }
        s.data(id, format!("{cols}x{rows}").into_bytes())
    }
    async fn data(
        &mut self,
        id: ChannelId,
        bytes: &[u8],
        s: &mut server::Session,
    ) -> Result<(), Self::Error> {
        if let Some(n) = &mut self.1 {
            for &b in bytes {
                *n += 1;
                s.data(id, format!("{n:06} {}\r\n", b as char).into_bytes())?;
            }
            Ok(())
        } else {
            s.data(id, bytes.to_vec())
        }
    }
}

pub(super) async fn create(
    valid_pin: bool,
    numbered: bool,
    connections: usize,
) -> Result<(SshPort, tokio::task::JoinHandle<()>), String> {
    let key = PrivateKey::random(&mut safe_rng(), Algorithm::Ed25519).map_err(|e| e.to_string())?;
    let host =
        PrivateKey::random(&mut safe_rng(), Algorithm::Ed25519).map_err(|e| e.to_string())?;
    let pin = if valid_pin {
        host.public_key()
    } else {
        key.public_key()
    }
    .fingerprint(HashAlg::Sha256)
    .to_string();
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let public = key.public_key().clone();
    let task = tokio::spawn(async move {
        let mut config = server::Config::default();
        config.keys = vec![host];
        let config = Arc::new(config);
        for _ in 0..connections {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            if let Ok(session) = server::run_stream(
                config.clone(),
                stream,
                Echo(public.clone(), numbered.then_some(0)),
            )
            .await
            {
                let _ = session.await;
            }
        }
    });
    let client = SshPort::with_key(
        Host {
            host: "127.0.0.1".into(),
            port,
            user: "test".into(),
            host_fingerprint: pin,
            auth_type: Auth::Key,
        },
        Arc::new(key),
    );
    Ok((client, task))
}

/// In-memory test keys. One loopback connection, no executable shell or filesystem.
pub fn numbered_echo() -> Result<SshPort, String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let (port, server) = rt.block_on(create(true, true, 1))?;
    thread::spawn(move || {
        rt.block_on(async {
            let _ = tokio::time::timeout(Duration::from_secs(190), server).await;
        })
    });
    Ok(port)
}
