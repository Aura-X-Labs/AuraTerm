//! Credential requests are scoped to a single attempt and never enter terminal I/O.
use super::*;
use russh::{
    MethodKind,
    client::{AuthResult, KeyboardInteractiveAuthResponse as Response},
};
use zeroize::Zeroizing;

pub enum Question {
    #[cfg(feature = "workflows")]
    Master(bool),
    #[cfg(feature = "workflows")]
    NativeMaster(bool),
    #[cfg(feature = "workflows")]
    Notice(&'static str),
    #[cfg(feature = "workflows")]
    BookmarkPassword(Arc<std::sync::atomic::AtomicBool>, bool),
    Password,
    KeyFile,
    Passphrase,
    Challenge(String),
}

pub struct Prompt {
    pub label: String,
    pub question: Question,
    pub reply: oneshot::Sender<String>,
}
pub(super) type Sender = async_channel::Sender<Prompt>;

/// One host's optional form input. Never part of a serializable route.
#[derive(Default)]
pub struct LoginInput {
    /// Explicit per-connection opt-in. Never persisted or applied to jump hosts.
    pub forward_agent: bool,
    pub password: Option<Zeroizing<String>>,
    pub key_file: Option<std::path::PathBuf>,
    pub passphrase: Option<Zeroizing<String>>,
}

#[derive(Default)]
pub(super) struct Credentials {
    pub key: Option<Arc<PrivateKey>>,
    pub input: LoginInput,
    #[cfg(feature = "workflows")]
    pub(super) remember: Option<Arc<std::sync::atomic::AtomicBool>>,
    #[cfg(feature = "workflows")]
    pub(super) restored: bool,
    #[cfg(feature = "workflows")]
    pub(super) accepted_password: bool,
    #[cfg(feature = "workflows")]
    pub(super) pem: Option<Zeroizing<String>>,
}

pub(super) async fn ask(tx: &Sender, host: &Host, question: Question) -> Result<String, String> {
    let (reply, rx) = oneshot::channel();
    tx.send(Prompt {
        label: host.label(),
        question,
        reply,
    })
    .await
    .map_err(|_| "SSH login cancelled")?;
    tokio::time::timeout(Duration::from_secs(180), rx)
        .await
        .map_err(|_| "SSH prompt timed out")?
        .map_err(|_| "SSH login cancelled".into())
}

async fn interactive(
    session: &mut Connection,
    host: &Host,
    tx: &Sender,
) -> Result<AuthResult, String> {
    let mut response = session
        .authenticate_keyboard_interactive_start(host.user.clone(), None)
        .await
        .map_err(|e| e.to_string())?;
    for _ in 0..16 {
        match response {
            Response::Success => return Ok(AuthResult::Success),
            Response::Failure {
                remaining_methods,
                partial_success,
            } => {
                return Ok(AuthResult::Failure {
                    remaining_methods,
                    partial_success,
                });
            }
            Response::InfoRequest {
                name,
                instructions,
                prompts,
            } => {
                if prompts.len() > 16 {
                    return Err("Too many SSH prompts".into());
                }
                let mut answers = Vec::new();
                for prompt in prompts {
                    let text = [name.as_str(), instructions.as_str(), prompt.prompt.as_str()]
                        .into_iter()
                        .filter(|s| !s.is_empty())
                        .map(|s| {
                            s.chars()
                                .filter(|c| !c.is_control())
                                .take(160)
                                .collect::<String>()
                        })
                        .collect::<Vec<_>>()
                        .join(" · ");
                    answers.push(ask(tx, host, Question::Challenge(text)).await?);
                }
                response = session
                    .authenticate_keyboard_interactive_respond(answers)
                    .await
                    .map_err(|e| e.to_string())?;
            }
        }
    }
    Err("Too many SSH challenges".into())
}

impl Credentials {
    async fn key(&mut self, host: &Host, tx: &Sender) -> Result<Arc<PrivateKey>, String> {
        if let Some(key) = &self.key {
            return Ok(key.clone());
        }
        #[cfg(feature = "workflows")]
        let stored = self.pem.take();
        #[cfg(not(feature = "workflows"))]
        let stored: Option<Zeroizing<String>> = None;
        let pem = if let Some(pem) = stored {
            pem
        } else {
            let path = match self.input.key_file.take() {
                Some(path) => path,
                None => ask(tx, host, Question::KeyFile).await?.into(),
            };
            tokio::task::spawn_blocking(move || std::fs::read_to_string(path).map(Zeroizing::new))
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string())?
        };
        let passphrase = self.input.passphrase.take();
        // Private-key decryption can take seconds. Keep the shared reactor
        // responsive for established connections and cancellation.
        let (pem, decoded) = tokio::task::spawn_blocking(move || {
            let result = auth::decode_private_key(&pem, None);
            (pem, result)
        })
        .await
        .map_err(|e| e.to_string())?;
        let decoded = match decoded {
            Ok(k) => k,
            Err(_) => {
                let pass = match passphrase {
                    Some(pass) => pass,
                    None => Zeroizing::new(ask(tx, host, Question::Passphrase).await?),
                };
                tokio::task::spawn_blocking(move || auth::decode_private_key(&pem, Some(&pass)))
                    .await
                    .map_err(|e| e.to_string())??
            }
        };
        let key = Arc::new(decoded);
        self.key = Some(key.clone());
        Ok(key)
    }
    pub async fn authenticate(
        &mut self,
        session: &mut Connection,
        host: &Host,
        tx: &Sender,
    ) -> Result<(), String> {
        use MethodKind::{KeyboardInteractive, Password, PublicKey};
        let mut step = match host.auth_type {
            Auth::Agent | Auth::Key | Auth::KeyPassword => PublicKey,
            Auth::Password => Password,
            Auth::Mfa => KeyboardInteractive,
        };
        let mut accepted = Vec::new();
        let mut tried_interactive = false;
        for _ in 0..4 {
            let result = match step {
                PublicKey if host.auth_type == Auth::Agent => {
                    auraterm_protocols::ssh_agent::try_agent_identities(session, &host.user)
                        .await
                        .map_err(|e| e.into_message())?
                }
                PublicKey => {
                    auth::authenticate_with_decoded_key(
                        session,
                        host.user.clone(),
                        self.key(host, tx).await?,
                    )
                    .await?
                }
                Password => {
                    if self.input.password.is_none() {
                        let question = Question::Password;
                        #[cfg(feature = "workflows")]
                        let question = self
                            .remember
                            .clone()
                            .map_or(question, |r| Question::BookmarkPassword(r, false));
                        self.input.password = Some(Zeroizing::new(ask(tx, host, question).await?))
                    }
                    session
                        .authenticate_password(
                            host.user.clone(),
                            self.input
                                .password
                                .as_deref()
                                .ok_or("Missing password")?
                                .clone(),
                        )
                        .await
                        .map_err(|e| e.to_string())?
                }
                _ => {
                    tried_interactive = true;
                    interactive(session, host, tx).await?
                }
            };
            #[cfg(feature = "workflows")]
            if step == Password {
                self.accepted_password = matches!(
                    result,
                    AuthResult::Success
                        | AuthResult::Failure {
                            partial_success: true,
                            ..
                        }
                );
                if self.restored
                    && !self.accepted_password
                    && let AuthResult::Failure {
                        remaining_methods, ..
                    } = &result
                    && remaining_methods.contains(&Password)
                    && let Some(flag) = self.remember.clone()
                {
                    self.restored = false;
                    self.input.password = Some(Zeroizing::new(
                        ask(tx, host, Question::BookmarkPassword(flag, true)).await?,
                    ));
                    continue;
                }
            }
            let AuthResult::Failure {
                remaining_methods,
                partial_success,
            } = result
            else {
                return Ok(());
            };
            if partial_success {
                accepted.push(step);
                let order = if host.auth_type == Auth::KeyPassword {
                    [Password, KeyboardInteractive]
                } else {
                    [KeyboardInteractive, Password]
                };
                step = order
                    .into_iter()
                    .find(|k| remaining_methods.contains(k) && !accepted.contains(k))
                    .ok_or("Unsupported additional SSH authentication factor")?;
            } else if step == Password
                && !tried_interactive
                && remaining_methods.contains(&KeyboardInteractive)
            {
                step = KeyboardInteractive;
            } else {
                return Err("SSH authentication failed".into());
            }
        }
        Err("Too many SSH authentication steps".into())
    }
}

/// Read a direct peer's public fingerprint without trusting it or starting login.
pub async fn probe_fingerprint(host: &str, port: u16) -> Result<String, String> {
    struct Inspect(Option<oneshot::Sender<String>>);
    impl client::Handler for Inspect {
        type Error = russh::Error;
        async fn check_server_key(
            &mut self,
            key: &russh::keys::PublicKeyOrCertificate,
        ) -> Result<bool, Self::Error> {
            if let Some((fingerprint, _)) = auth::check_fingerprint(key, None)
                && let Some(tx) = self.0.take()
            {
                let _ = tx.send(fingerprint);
            }
            Ok(false)
        }
    }
    let (tx, mut rx) = oneshot::channel();
    let attempt = client::connect(
        Arc::new(client::Config::default()),
        (host, port),
        Inspect(Some(tx)),
    );
    let result = timeout(Duration::from_secs(10), attempt)
        .await
        .map_err(|_| "SSH handshake timed out")?;
    rx.try_recv().map_err(|_| {
        result
            .err()
            .map_or_else(|| "SSH handshake failed".into(), |e| e.to_string())
    })
}
