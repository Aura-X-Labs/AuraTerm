//! Optional single-hop test transport. Never reads the stable app's trust
//! database. A pinned host key is mandatory before offering the test key.
#[cfg_attr(feature = "workflows", allow(dead_code))]
#[path = "../services/src/ssh/auth.rs"]
mod auth;
mod loopback;
pub use loopback::numbered_echo;
#[cfg(test)]
mod tests;
use auraterm_session_core::{
    pty_broker::{
        CloseReason, LocalTerminalPort, OpenTerminalRequest, TerminalHandle, TerminalSize,
    },
    terminal_event_hub::TerminalEvent,
};
#[cfg(not(feature = "workflows"))]
use russh::client;
use russh::{ChannelMsg, keys::PrivateKey};
use std::{
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};
use tokio::sync::{mpsc as input, oneshot};

#[derive(Clone)]
pub struct SshPort {
    host: String,
    port: u16,
    user: String,
    pin: String,
    key: Arc<PrivateKey>,
}

#[cfg(not(feature = "workflows"))]
struct Pinned(String);
#[cfg(not(feature = "workflows"))]
impl client::Handler for Pinned {
    type Error = russh::Error;
    async fn check_server_key(
        &mut self,
        key: &russh::keys::PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        Ok(auth::check_fingerprint(key, Some(&self.0)).is_some_and(|(_, accepted)| accepted))
    }
}

enum Input {
    Bytes(Vec<u8>),
    Resize(TerminalSize),
}
struct Handle {
    tx: input::Sender<Input>,
    stop: Option<oneshot::Sender<()>>,
    events: Option<mpsc::Receiver<TerminalEvent>>,
}

impl SshPort {
    pub fn new(
        host: &str,
        port: &str,
        user: &str,
        pin: &str,
        key_file: &str,
    ) -> Result<Self, String> {
        if !pin.starts_with("SHA256:") || pin.len() != 50 {
            return Err("Expected a SHA256 host fingerprint".into());
        }
        let port = port.parse().map_err(|_| "Expected a numeric SSH port")?;
        let pem = std::fs::read_to_string(key_file).map_err(|e| e.to_string())?;
        let key = Arc::new(auth::decode_private_key(&pem, None)?);
        Ok(Self {
            host: host.into(),
            port,
            user: user.into(),
            pin: pin.into(),
            key,
        })
    }

    async fn run(
        self,
        size: TerminalSize,
        _id: &str,
        mut commands: input::Receiver<Input>,
        out: &mpsc::SyncSender<TerminalEvent>,
    ) -> Result<(), String> {
        let connect = async {
            #[cfg(feature = "workflows")]
            let session = auraterm_services::ssh::native_link::Link::connect(
                self.host, self.port, self.user, self.pin, self.key,
            )
            .await?;
            #[cfg(not(feature = "workflows"))]
            let session = {
                let mut session = client::connect(
                    Arc::new(client::Config::default()),
                    (self.host.as_str(), self.port),
                    Pinned(self.pin),
                )
                .await
                .map_err(|e| format!("SSH handshake or host fingerprint check failed ({e})"))?;
                if !auth::authenticate_with_decoded_key(&mut session, self.user, self.key)
                    .await?
                    .success()
                {
                    return Err("SSH public-key authentication failed".to_owned());
                }
                session
            };
            let channel = session
                .channel_open_session()
                .await
                .map_err(|e| e.to_string())?;
            channel
                .request_pty(
                    true,
                    "xterm-256color",
                    size.cols.into(),
                    size.rows.into(),
                    0,
                    0,
                    &[],
                )
                .await
                .map_err(|e| e.to_string())?;
            channel
                .request_shell(true)
                .await
                .map_err(|e| e.to_string())?;
            Ok::<_, String>((session, channel))
        };
        let (_session, mut channel) = tokio::time::timeout(Duration::from_secs(20), connect)
            .await
            .map_err(|_| "SSH connection timed out")??;
        #[cfg(feature = "workflows")]
        if let Some(flow) = crate::workflows::current() {
            _session.attach(&flow.app, _id).await;
        }
        loop {
            tokio::select! {
                message = channel.wait() => match message {
                    Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                        if out.send(TerminalEvent::Output(data.to_vec())).is_err() {
                            break;
                        }
                    }
                    Some(ChannelMsg::Failure) => return Err("SSH PTY or shell request rejected".into()),
                    Some(ChannelMsg::Close | ChannelMsg::Eof) | None => break,
                    _ => {}
                },
                command = commands.recv() => match command {
                    Some(Input::Bytes(bytes)) => channel.data_bytes(bytes).await.map_err(|e| e.to_string())?,
                    Some(Input::Resize(s)) => channel.window_change(s.cols.into(), s.rows.into(), 0, 0)
                        .await.map_err(|e| e.to_string())?,
                    None => break,
                }
            }
        }
        Ok(())
    }
}

impl LocalTerminalPort for SshPort {
    fn open(&self, request: &OpenTerminalRequest) -> Result<Box<dyn TerminalHandle>, String> {
        let (tx, rx) = input::channel(128);
        let (stop, cancel) = oneshot::channel();
        let (out, events) = mpsc::sync_channel(32);
        let port = self.clone();
        let size = request.size;
        let id = request.session_id.clone();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        thread::spawn(move || {
            let result = runtime.block_on(async {
                tokio::select! {
                    _ = cancel => Ok(()),
                    result = port.run(size, &id,rx, &out) => result,
                }
            });
            #[cfg(feature = "workflows")]
            if let Some(flow) = crate::workflows::current() {
                runtime.block_on(auraterm_services::ssh::native_link::detach(&flow.app, &id));
            }
            let _ = out.send(TerminalEvent::Exit(
                result.err().unwrap_or_else(|| "SSH closed".into()),
            ));
        });
        Ok(Box::new(Handle {
            tx,
            stop: Some(stop),
            events: Some(events),
        }))
    }
}

impl TerminalHandle for Handle {
    fn take_events(&mut self) -> Option<mpsc::Receiver<TerminalEvent>> {
        self.events.take()
    }
    fn write(&self, bytes: &[u8]) -> Result<(), String> {
        self.tx
            .try_send(Input::Bytes(bytes.to_vec()))
            .map_err(|e| format!("SSH input rejected ({e})"))
    }
    fn resize(&self, size: TerminalSize) -> Result<(), String> {
        self.tx
            .try_send(Input::Resize(size))
            .map_err(|e| format!("SSH resize rejected ({e})"))
    }
    fn close(&mut self, _: CloseReason) -> Result<(), String> {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        Ok(())
    }
}
