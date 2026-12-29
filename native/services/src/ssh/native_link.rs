//! Register the same pinned connection used for the native terminal.
use super::*;

pub use super::known_hosts::ClientHandler;

/// Keep forwarding state paired with the native connection across terminal,
/// SFTP and tunnel operations. Authentication is owned by the native transport.
#[derive(Default)]
pub struct Link {
    forwards: forwarding::RemoteForwardRegistry,
}

impl Link {
    pub fn handler(&self, pin: String, forward_agent: bool) -> ClientHandler {
        ClientHandler::new(
            Some(pin),
            Default::default(),
            self.forwards.clone(),
            forward_agent,
        )
    }

    pub async fn attach(
        &self,
        app: &ServiceContext,
        id: &str,
        connection: Arc<client::Handle<ClientHandler>>,
    ) {
        app.state::<SshState>()
            .upsert_session(id, |s| {
                s.handle = Some(connection);
                s.remote_forwards = Some(self.forwards.clone());
            })
            .await;
    }
}
pub async fn detach(app: &ServiceContext, id: &str) {
    forwarding::stop_session_tunnels(app.state::<ForwardingState>().inner(), id).await;
    stop_and_cleanup_ssh_session(app.state::<SshState>().inner(), id).await;
}
/// A non-blocking snapshot for the toolbar. Operations still check the live handle.
pub fn connected_now(app: &ServiceContext, id: &str) -> bool {
    app.state::<SshState>()
        .sessions
        .try_read()
        .is_ok_and(|sessions| sessions.get(id).is_some_and(|s| s.handle.is_some()))
}

pub async fn connected(app: &ServiceContext, id: &str) -> bool {
    app.state::<SshState>().handle(id).await.is_some()
}
