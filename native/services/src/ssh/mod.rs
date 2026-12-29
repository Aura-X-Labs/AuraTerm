//! Live, pinned native connections shared by SFTP, SCP and tunnels.
//! The native transport owns authentication, PTYs, cancellation and reconnect.
use crate::ServiceContext;
use auraterm_protocols::ssh_agent::{try_agent_identities, AgentAuthError};
use russh::client;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};
use tokio::sync::RwLock;
/// The russh handle for one connection. Every post-authentication method on
/// `client::Handle` takes `&self` and waits on its own reply channel, so the
/// handle is shared without a lock: a channel open that the server is slow to
/// confirm (a SOCKS target that never answers) must not stall every other
/// tunnel, SFTP request and PTY on the same connection.
type SharedSshHandle = Arc<client::Handle<known_hosts::ClientHandler>>;
pub(super) const SSH_TRANSFER_PROGRESS_EVENT: &str = "ssh-transfer-progress";
pub(super) const TRANSFER_CHUNK_SIZE: usize = 64 * 1024;
pub(super) const TRANSFER_PROGRESS_EMIT_STEP: u64 = 256 * 1024;
pub(super) const SSH_KNOWN_HOSTS_FILE: &str = "ssh_known_hosts.json";

use auraterm_protocols::ssh_auth::{
    self as auth, authenticate_with_decoded_key, decode_private_key,
};
mod forwarding;
mod known_hosts;
pub mod native_link;
mod probe;
#[cfg(test)]
mod test_support;
mod transfer;
mod types;

// Public SSH operations and payloads used by native controls.

pub use forwarding::*;
pub use known_hosts::*;
pub use probe::*;
pub use transfer::*;
pub use types::{
    GeneratedSshKeyPair, JumpHostConfig, RemoteDirectoryListing, RemoteFileEntry,
    SshTransferDirection, SshTransferMode, SshTransferProgressPayload, SshTransferStatus,
    TrustedSshHostKeyEntry,
};

pub fn ssh_generate_key_pair(
    passphrase: Option<String>,
    comment: Option<String>,
) -> Result<GeneratedSshKeyPair, String> {
    use russh::keys::ssh_key::LineEnding;
    use russh::keys::{Algorithm, HashAlg, PrivateKey};

    let mut rng = russh::keys::key::safe_rng();
    let mut key = PrivateKey::random(&mut rng, Algorithm::Ed25519)
        .map_err(|error| format!("Failed to generate Ed25519 key: {error}"))?;
    let comment = comment
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    if let Some(comment) = &comment {
        key.set_comment(comment.as_str());
    }
    if let Some(passphrase) = passphrase.filter(|value| !value.is_empty()) {
        key = key
            .encrypt(&mut rng, passphrase.as_bytes())
            .map_err(|error| format!("Failed to encrypt private key: {error}"))?;
    }

    let private_key = key
        .to_openssh(LineEnding::LF)
        .map_err(|error| format!("Failed to encode private key: {error}"))?
        .to_string();
    let mut public = key.public_key().clone();
    if let Some(comment) = comment {
        public.set_comment(comment);
    }
    let public_key = public
        .to_openssh()
        .map_err(|error| format!("Failed to encode public key: {error}"))?;
    let fingerprint = public.fingerprint(HashAlg::Sha256).to_string();
    Ok(GeneratedSshKeyPair {
        private_key,
        public_key,
        fingerprint,
    })
}

#[derive(Default)]
struct SshSessionState {
    handle: Option<SharedSshHandle>,
    remote_forwards: Option<forwarding::RemoteForwardRegistry>,
}
#[derive(Default)]
struct TransferCancellation {
    cancelled: AtomicBool,
    notify: Arc<tokio::sync::Notify>,
}

impl TransferCancellation {
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.notify.notify_waiters();
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    /// Resolves once `cancel` has been called (immediately if it already was).
    async fn cancelled(&self) {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            // Register before checking the flag so a cancel in between is not lost.
            notified.as_mut().enable();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }
}

#[derive(Clone, Default)]
pub struct SshState {
    sessions: Arc<RwLock<HashMap<String, SshSessionState>>>,
    transfers: Arc<std::sync::Mutex<HashMap<String, Arc<TransferCancellation>>>>,
}

impl SshState {
    async fn handle(&self, id: &str) -> Option<SharedSshHandle> {
        self.sessions.read().await.get(id)?.handle.clone()
    }
    /// Ensure a session record exists and apply a mutation closure.
    async fn upsert_session<F>(&self, id: &str, f: F)
    where
        F: FnOnce(&mut SshSessionState),
    {
        let mut guard = self.sessions.write().await;
        let entry = guard.entry(id.to_string()).or_default();
        f(entry);
    }

    /// Get (or lazily create) the per-session remote-forward registry. Used both
    /// by the connect path (handed to the `ClientHandler`) and by the tunnel
    /// commands when registering a remote (`-R`) forward target.
    async fn ensure_remote_forwards(&self, id: &str) -> forwarding::RemoteForwardRegistry {
        let mut guard = self.sessions.write().await;
        let entry = guard.entry(id.to_string()).or_default();
        entry
            .remote_forwards
            .get_or_insert_with(forwarding::new_remote_forward_registry)
            .clone()
    }

    async fn remote_forwards_opt(&self, id: &str) -> Option<forwarding::RemoteForwardRegistry> {
        let guard = self.sessions.read().await;
        guard.get(id).and_then(|s| s.remote_forwards.clone())
    }
}

fn shell_escape(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

async fn stop_and_cleanup_ssh_session(state: &SshState, id: &str) {
    let session = state.sessions.write().await.remove(id);
    if let Some(handle) = session.and_then(|s| s.handle) {
        let _ = handle
            .disconnect(russh::Disconnect::ByApplication, "Session closed", "en")
            .await;
    }
}
async fn get_ssh_handle(state: &SshState, id: &str) -> Result<SharedSshHandle, String> {
    state
        .handle(id)
        .await
        .ok_or_else(|| "SSH session is not ready yet".to_string())
}

async fn open_ssh_channel(
    state: &SshState,
    id: &str,
) -> Result<russh::Channel<client::Msg>, String> {
    let handle = get_ssh_handle(state, id).await?;
    handle
        .channel_open_session()
        .await
        .map_err(|error| format!("Failed to open SSH channel: {error}"))
}

async fn open_proxy_channel(
    handle: SharedSshHandle,
    host: String,
    port: u16,
) -> Result<russh::Channel<client::Msg>, String> {
    // The jump host connects to the next hop before confirming the channel; a
    // next hop that drops SYNs would otherwise leave this waiting on the jump
    // host's own connect timeout, or forever.
    let limit = known_hosts::SSH_TCP_CONNECT_TIMEOUT;
    match tokio::time::timeout(
        limit,
        handle.channel_open_direct_tcpip(host.clone(), port.into(), "127.0.0.1".to_string(), 0),
    )
    .await
    {
        Ok(result) => {
            result.map_err(|error| format!("ProxyJump channel to {host}:{port} failed: {error}"))
        }
        Err(_) => Err(format!(
            "ProxyJump channel to {host}:{port} failed: no answer within {}",
            crate::connection_test::describe_duration(limit)
        )),
    }
}

fn effective_auth_method(
    auth_type: Option<String>,
    password: &Option<String>,
    private_key: &Option<String>,
) -> String {
    auth_type.unwrap_or_else(|| {
        if private_key.is_some() {
            "key".to_string()
        } else if password.is_some() {
            "password".to_string()
        } else {
            "none".to_string()
        }
    })
}

/// Export the trusted SSH host-key fingerprints (`"host:port" -> "SHA256:..."`)
/// as a flat map, for inclusion in an encrypted cloud-sync bundle.
pub async fn export_known_hosts(app: &ServiceContext) -> Result<HashMap<String, String>, String> {
    Ok(known_hosts::load_known_hosts(app).await?.hosts)
}

/// Merge synced host-key fingerprints into the local trust store. Local entries
/// always win on conflict — sync must never silently override a fingerprint that
/// was trusted on this device. Returns the number of newly added entries.
pub async fn import_known_hosts(
    app: &ServiceContext,
    incoming: HashMap<String, String>,
) -> Result<usize, String> {
    known_hosts::update_known_hosts(app, |store| {
        let mut added = 0usize;
        for (scope, fingerprint) in incoming {
            if let std::collections::hash_map::Entry::Vacant(e) = store.hosts.entry(scope) {
                e.insert(fingerprint);
                added += 1;
            }
        }
        Ok(added)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::known_hosts::{known_host_scope, parse_known_host_scope, summarize_fingerprint};

    use super::{shell_escape, ssh_generate_key_pair};
    #[cfg(unix)]
    use auraterm_protocols::ssh_agent::{offer_agent_identities, LocalAgentStream};
    #[tokio::test]
    async fn stopping_manual_session_disconnects_idle_transport() {
        use super::*;
        use russh::{server, Channel, ChannelId};
        use std::time::Duration;

        struct Server;
        impl server::Handler for Server {
            type Error = russh::Error;

            async fn auth_none(&mut self, _: &str) -> Result<server::Auth, Self::Error> {
                Ok(server::Auth::Accept)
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

            async fn shell_request(
                &mut self,
                channel: ChannelId,
                session: &mut server::Session,
            ) -> Result<(), Self::Error> {
                session.channel_success(channel)?;
                Ok(())
            }
        }

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let key = russh::keys::PrivateKey::random(
            &mut russh::keys::key::safe_rng(),
            russh::keys::Algorithm::Ed25519,
        )
        .unwrap();
        let mut config = server::Config::default();
        config.keys = vec![key];
        let config = Arc::new(config);
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            server::run_stream(config, stream, Server)
                .await
                .unwrap()
                .await
                .unwrap();
        });
        let handler = known_hosts::ClientHandler::new(
            None,
            Arc::new(std::sync::Mutex::new(None)),
            forwarding::new_remote_forward_registry(),
            false,
        );
        let mut client = client::connect(Arc::new(client::Config::default()), address, handler)
            .await
            .unwrap();
        assert!(client.authenticate_none("test").await.unwrap().success());
        let channel = client.channel_open_session().await.unwrap();
        channel.request_shell(true).await.unwrap();
        let handle = Arc::new(client);
        let state = SshState::default();
        state
            .upsert_session("manual", |s| {
                s.handle = Some(handle.clone());
            })
            .await;

        stop_and_cleanup_ssh_session(&state, "manual").await;
        let mut server = server;
        let ended = tokio::time::timeout(Duration::from_secs(1), &mut server).await;
        if ended.is_err() {
            server.abort();
        }
        assert!(
            ended.is_ok(),
            "closing a Manual tab must end the remote SSH connection"
        );
        assert!(state.handle("manual").await.is_none());
        drop(channel);
    }

    #[tokio::test]
    async fn a_stalled_channel_open_does_not_block_other_channels() {
        use super::*;
        use russh::{server, Channel};
        use std::time::Duration;

        /// Accepts session channels at once but never answers a direct-tcpip
        /// open, like a server whose SOCKS target silently drops SYNs.
        struct Server {
            parked: Vec<server::ChannelOpenHandle>,
        }
        impl server::Handler for Server {
            type Error = russh::Error;

            async fn auth_none(&mut self, _: &str) -> Result<server::Auth, Self::Error> {
                Ok(server::Auth::Accept)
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

            async fn channel_open_direct_tcpip(
                &mut self,
                _: Channel<server::Msg>,
                _: &str,
                _: u32,
                _: &str,
                _: u32,
                reply: server::ChannelOpenHandle,
                _: &mut server::Session,
            ) -> Result<(), Self::Error> {
                self.parked.push(reply);
                Ok(())
            }
        }

        let (address, server) = test_support::spawn_server(Server { parked: Vec::new() }).await;
        let mut client = test_support::connect(address).await;
        assert!(client.authenticate_none("test").await.unwrap().success());
        let handle: SharedSshHandle = Arc::new(client);
        let state = SshState::default();
        state
            .upsert_session("tab", |s| s.handle = Some(handle.clone()))
            .await;

        let stalled = tokio::spawn(open_proxy_channel(
            handle.clone(),
            "10.255.255.1".to_string(),
            9,
        ));
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            !stalled.is_finished(),
            "the test server must keep the open pending"
        );

        let session =
            tokio::time::timeout(Duration::from_secs(2), open_ssh_channel(&state, "tab")).await;
        assert!(
            matches!(session, Ok(Ok(_))),
            "a pending direct-tcpip open must not hold up an SFTP/session channel"
        );

        stalled.abort();
        server.abort();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn agent_certificates_are_offered_as_certificates() {
        use super::*;
        use russh::server;
        use std::process::{Command, Stdio};

        /// Trusts certificates (as with TrustedUserCAKeys) but no bare keys.
        struct Server;
        impl server::Handler for Server {
            type Error = russh::Error;

            async fn auth_openssh_certificate(
                &mut self,
                _: &str,
                _: &russh::keys::Certificate,
            ) -> Result<server::Auth, Self::Error> {
                Ok(server::Auth::Accept)
            }
        }

        let tool = |name: &str| {
            Command::new(name)
                .arg("-?")
                .stderr(Stdio::null())
                .stdout(Stdio::null())
                .status()
                .is_ok()
        };
        if !(tool("ssh-keygen") && tool("ssh-agent") && tool("ssh-add")) {
            eprintln!("skipped: OpenSSH client tools not installed");
            return;
        }
        let dir = std::env::temp_dir().join(format!(
            "auraterm-agent-{}",
            &uuid::Uuid::new_v4().simple().to_string()[..8]
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let keygen = |args: &[&str]| {
            assert!(Command::new("ssh-keygen")
                .args(args)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .unwrap()
                .success());
        };
        let ca = dir.join("ca");
        let user_key = dir.join("id");
        keygen(&["-q", "-t", "ed25519", "-N", "", "-f", ca.to_str().unwrap()]);
        keygen(&[
            "-q",
            "-t",
            "ed25519",
            "-N",
            "",
            "-f",
            user_key.to_str().unwrap(),
        ]);
        keygen(&[
            "-q",
            "-s",
            ca.to_str().unwrap(),
            "-I",
            "test",
            "-n",
            "alice",
            &format!("{}.pub", user_key.display()),
        ]);

        let socket = dir.join("agent.sock");
        let mut agent = Command::new("ssh-agent")
            .args(["-D", "-a", socket.to_str().unwrap()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        for _ in 0..50 {
            if socket.exists() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        // Loads id and id-cert.pub: the agent then lists the key and the cert.
        let added = Command::new("ssh-add")
            .arg(user_key.to_str().unwrap())
            .env("SSH_AUTH_SOCK", &socket)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(added.success());

        let (address, server) = test_support::spawn_server(Server).await;
        let mut session = test_support::connect(address).await;
        let stream: LocalAgentStream =
            Box::new(tokio::net::UnixStream::connect(&socket).await.unwrap());
        let result = offer_agent_identities(&mut session, "alice", stream).await;

        let _ = agent.kill();
        let _ = agent.wait();
        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            matches!(result, Ok(client::AuthResult::Success)),
            "{:?}",
            result.err().map(|error| error.into_message())
        );
    }

    #[test]
    fn shell_escape_handles_single_quotes() {
        assert_eq!(shell_escape("a'b"), "'a'\"'\"'b'");
    }

    #[test]
    fn known_host_scope_round_trips_ipv4_and_hostname() {
        let cases = [
            ("example.com", 22u16),
            ("10.0.0.1", 2222u16),
            ("host-with-dash.internal", 65535u16),
        ];

        for (host, port) in cases {
            let scope = known_host_scope(host, port);
            assert_eq!(scope, format!("{host}:{port}"));

            let parsed = parse_known_host_scope(&scope).expect("scope should parse");
            assert_eq!(parsed, (host.to_string(), port));
        }
    }

    #[test]
    fn parse_known_host_scope_handles_ipv6_with_port_suffix() {
        // rsplit_once(':') intentionally splits on the last colon, which is
        // exactly how `host:port` is preserved even for bracketed IPv6.
        let scope = known_host_scope("[fe80::1]", 22);
        assert_eq!(scope, "[fe80::1]:22");
        let parsed = parse_known_host_scope(&scope).expect("scope should parse");
        assert_eq!(parsed, ("[fe80::1]".to_string(), 22u16));
    }

    #[test]
    fn parse_known_host_scope_rejects_invalid_input() {
        // Missing port
        assert!(parse_known_host_scope("example.com").is_none());
        // Non-numeric port
        assert!(parse_known_host_scope("example.com:http").is_none());
        // Port out of u16 range
        assert!(parse_known_host_scope("example.com:70000").is_none());
        // Empty string
        assert!(parse_known_host_scope("").is_none());
    }

    #[test]
    fn summarize_fingerprint_shortens_long_values() {
        let long = "SHA256:1234567890abcdefghijklmnopqrstuvwxyz1234567890ABCDEF";
        let short = summarize_fingerprint(long);
        assert!(short.contains("..."));
        assert!(short.len() < long.len());
    }

    #[test]
    fn summarize_fingerprint_leaves_short_values_intact() {
        let short = "SHA256:abcdef";
        assert_eq!(summarize_fingerprint(short), short);
    }

    // ---------------------------------------------------------------------
    // Reconnect state machine helpers
    // ---------------------------------------------------------------------

    #[test]
    fn generated_ed25519_key_uses_the_separate_passphrase() {
        let generated = ssh_generate_key_pair(
            Some("key-passphrase".to_string()),
            Some("alice@example".to_string()),
        )
        .expect("key generation should succeed");

        assert!(generated.private_key.contains("OPENSSH PRIVATE KEY"));
        assert!(generated.public_key.starts_with("ssh-ed25519 "));
        assert!(generated.public_key.ends_with(" alice@example"));
        assert!(
            russh::keys::decode_secret_key(&generated.private_key, Some("key-passphrase")).is_ok()
        );
        assert!(russh::keys::decode_secret_key(&generated.private_key, Some("wrong")).is_err());
    }

    // ---------------------------------------------------------------------
    // Helpers shared by the real auth path and the connection test
    // ---------------------------------------------------------------------

    #[test]
    fn an_unnamed_auth_method_prefers_a_key_then_a_password_then_keyboard_interactive() {
        use super::effective_auth_method;
        let key = Some("-----BEGIN OPENSSH PRIVATE KEY-----".to_string());
        let password = Some("hunter2".to_string());

        assert_eq!(effective_auth_method(None, &password, &key), "key");
        assert_eq!(effective_auth_method(None, &password, &None), "password");
        assert_eq!(effective_auth_method(None, &None, &key), "key");
        assert_eq!(effective_auth_method(None, &None, &None), "none");
        // A named method always wins, even one the secrets do not fit.
        assert_eq!(
            effective_auth_method(Some("agent".to_string()), &password, &key),
            "agent"
        );
        assert_eq!(
            effective_auth_method(Some("password".to_string()), &None, &key),
            "password"
        );
        // Passed through unvalidated: the caller rejects unknown names.
        assert_eq!(
            effective_auth_method(Some("bogus".to_string()), &None, &None),
            "bogus"
        );
    }

    #[test]
    fn decoding_a_private_key_treats_an_empty_passphrase_as_none() {
        use super::decode_private_key;
        let plain = ssh_generate_key_pair(None, None).expect("unencrypted key");
        assert!(decode_private_key(&plain.private_key, None).is_ok());
        // The dialog sends "" for an untouched passphrase field.
        assert!(decode_private_key(&plain.private_key, Some("")).is_ok());

        let locked = ssh_generate_key_pair(Some("pw".to_string()), None).expect("encrypted key");
        assert!(decode_private_key(&locked.private_key, Some("pw")).is_ok());
        for passphrase in [None, Some(""), Some("s3cr3t-guess")] {
            let error = decode_private_key(&locked.private_key, passphrase)
                .expect_err("an encrypted key needs its passphrase");
            assert!(error.starts_with("Private key parse error: "), "{error}");
            // The message never echoes the secret back.
            assert!(!error.contains("s3cr3t-guess"), "{error}");
        }

        let garbage = decode_private_key("not a key", None).expect_err("garbage");
        assert!(
            garbage.starts_with("Private key parse error: "),
            "{garbage}"
        );
    }
}
