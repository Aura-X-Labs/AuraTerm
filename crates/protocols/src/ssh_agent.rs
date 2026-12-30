//! Shared SSH agent signing for native sessions and connection probes.
use russh::{
    client,
    keys::agent::{client::AgentClient, AgentIdentity},
};

pub type LocalAgentStream =
    Box<dyn russh::keys::agent::client::AgentStream + Send + Unpin + 'static>;
#[cfg(unix)]
pub async fn connect_local_agent_stream() -> Result<LocalAgentStream, String> {
    AgentClient::<tokio::net::UnixStream>::connect_env()
        .await
        .map(AgentClient::into_inner)
        .map_err(|error| format!("SSH agent unavailable: {error}"))
}

#[cfg(windows)]
pub async fn connect_local_agent_stream() -> Result<LocalAgentStream, String> {
    use tokio::net::windows::named_pipe::NamedPipeClient;

    let pipe = std::env::var_os("SSH_AUTH_SOCK")
        .unwrap_or_else(|| std::ffi::OsString::from(r"\\.\pipe\openssh-ssh-agent"));
    if let Ok(client) = AgentClient::<NamedPipeClient>::connect_named_pipe(pipe).await {
        return Ok(client.into_inner());
    }

    AgentClient::connect_pageant()
        .await
        .map(AgentClient::into_inner)
        .map_err(|error| format!("OpenSSH agent and Pageant are unavailable: {error}"))
}
/// Why agent authentication never got a verdict from the server.
#[derive(Debug)]
pub enum AgentAuthError {
    /// No agent to talk to, or one with no keys in it.
    Unavailable(String),
    /// The agent or the server broke off mid-way.
    Failed(String),
}

impl AgentAuthError {
    pub fn into_message(self) -> String {
        match self {
            Self::Unavailable(message) | Self::Failed(message) => message,
        }
    }
}

/// Offer every agent identity in turn until one is accepted.
///
/// Returns the server's verdict: `Success` on the first accepted key, or the
/// last `Failure` once every identity was refused (with `partial_success` set
/// if any of them got that far).
pub fn try_agent_identities<'a, H: client::Handler + 'a>(
    session: &'a mut client::Handle<H>,
    user: &'a str,
) -> std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<client::AuthResult, AgentAuthError>> + Send + 'a>,
> {
    Box::pin(async move {
        let stream = connect_local_agent_stream()
            .await
            .map_err(AgentAuthError::Unavailable)?;
        offer_agent_identities(session, user, stream).await
    })
}

/// [`try_agent_identities`] against an already connected agent.
pub fn offer_agent_identities<'a, H: client::Handler + 'a>(
    session: &'a mut client::Handle<H>,
    user: &'a str,
    stream: LocalAgentStream,
) -> std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<client::AuthResult, AgentAuthError>> + Send + 'a>,
> {
    Box::pin(async move {
        let mut agent = AgentClient::connect(stream);
        let identities = agent.request_identities().await.map_err(|error| {
            AgentAuthError::Unavailable(format!("Failed to list SSH agent identities: {error}"))
        })?;
        if identities.is_empty() {
            return Err(AgentAuthError::Unavailable(
                "SSH agent has no identities".to_string(),
            ));
        }
        let rsa_hash = session
            .best_supported_rsa_hash()
            .await
            .map_err(|error| {
                AgentAuthError::Failed(format!("Failed to determine RSA hash algorithm: {error}"))
            })?
            .flatten();

        let mut remaining = russh::MethodSet::empty();

        for identity in identities {
            // `authenticate_*_with` is generic over a `Signer` whose signing
            // future is RPITIT (`impl Future + Send`). Awaiting it directly inside
            // this boxed `Send` future trips a rustc higher-ranked-lifetime
            // limitation, so we box the call to erase the opaque type first.
            let auth: std::pin::Pin<
                Box<
                    dyn std::future::Future<
                            Output = Result<client::AuthResult, russh::AgentAuthError>,
                        > + Send,
                >,
            > = match identity {
                AgentIdentity::PublicKey { key, .. } => {
                    Box::pin(session.authenticate_publickey_with(
                        user.to_string(),
                        key,
                        rsa_hash,
                        &mut agent,
                    ))
                }
                // Offer a certificate as a certificate: servers that trust the
                // CA (TrustedUserCAKeys) usually do not list the bare key.
                AgentIdentity::Certificate { certificate, .. } => {
                    Box::pin(session.authenticate_certificate_with(
                        user.to_string(),
                        certificate,
                        rsa_hash,
                        &mut agent,
                    ))
                }
            };
            match auth.await {
                Ok(client::AuthResult::Success) => return Ok(client::AuthResult::Success),
                Ok(client::AuthResult::Failure {
                    remaining_methods,
                    partial_success,
                }) => {
                    remaining = remaining_methods;
                    if partial_success || !remaining.contains(&russh::MethodKind::PublicKey) {
                        return Ok(client::AuthResult::Failure {
                            remaining_methods: remaining,
                            partial_success,
                        });
                    }
                }
                Err(error) => {
                    return Err(AgentAuthError::Failed(format!(
                        "SSH agent signing failed: {error}"
                    )))
                }
            }
        }
        Ok(client::AuthResult::Failure {
            remaining_methods: remaining,
            partial_success: false,
        })
    })
}

use russh::ChannelOpenFailure;
pub async fn forward(
    enabled: bool,
    channel: russh::Channel<client::Msg>,
    reply: client::ChannelOpenHandle,
) {
    if enabled {
        tokio::spawn(async move {
            let Ok(mut agent) = connect_local_agent_stream().await else {
                reply.reject(ChannelOpenFailure::ConnectFailed).await;
                return;
            };
            reply.accept().await;
            let mut stream = channel.into_stream();
            let _ = tokio::io::copy_bidirectional(&mut stream, &mut agent).await;
        });
    } else {
        reply
            .reject(ChannelOpenFailure::AdministrativelyProhibited)
            .await;
    }
}
