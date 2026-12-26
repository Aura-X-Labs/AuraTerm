//! Register the same pinned connection used for the native terminal.
use super::*;
use crate::Manager;

pub struct Link {
    connection: SharedSshHandle,
    forwards: forwarding::RemoteForwardRegistry,
}

impl Link {
    pub async fn connect(
        host: String,
        port: u16,
        user: String,
        pin: String,
        key: Arc<russh::keys::PrivateKey>,
    ) -> Result<Self, String> {
        let forwards = forwarding::new_remote_forward_registry();
        let handler =
            known_hosts::ClientHandler::new(Some(pin), Default::default(), forwards.clone(), false);
        let mut connection = client::connect(
            Arc::new(client::Config::default()),
            (host.as_str(), port),
            handler,
        )
        .await
        .map_err(|e| format!("SSH handshake or host fingerprint check failed ({e})"))?;
        if !auth::authenticate_with_decoded_key(&mut connection, user, key)
            .await?
            .success()
        {
            return Err("SSH public-key authentication failed".into());
        }
        Ok(Self {
            connection: Arc::new(connection),
            forwards,
        })
    }
    pub async fn channel_open_session(&self) -> Result<russh::Channel<client::Msg>, russh::Error> {
        self.connection.channel_open_session().await
    }
    pub async fn attach(&self, app: &AppHandle, id: &str) {
        app.state::<SshState>()
            .upsert_session(id, |s| {
                s.handle = Some(self.connection.clone());
                s.remote_forwards = Some(self.forwards.clone());
            })
            .await;
    }
}
pub async fn detach(app: &AppHandle, id: &str) {
    forwarding::stop_session_tunnels(app.state::<ForwardingState>().inner(), id).await;
    stop_and_cleanup_ssh_session(app.state::<SshState>().inner(), id).await;
}
pub async fn connected(app: &AppHandle, id: &str) -> bool {
    app.state::<SshState>().handle(id).await.is_some()
}
