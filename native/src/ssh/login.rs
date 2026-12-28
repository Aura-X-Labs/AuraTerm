//! Credential requests are scoped to a single attempt and never enter terminal I/O.
use super::*;
use russh::{
    MethodKind,
    client::{AuthResult, KeyboardInteractiveAuthResponse as Response},
};
use zeroize::Zeroizing;

pub enum Question {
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

#[derive(Default)]
pub(super) struct Credentials {
    pub key: Option<Arc<PrivateKey>>,
    password: Option<Zeroizing<String>>,
}

async fn ask(tx: &Sender, host: &Host, question: Question) -> Result<String, String> {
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
        let path = ask(tx, host, Question::KeyFile).await?;
        let pem = Zeroizing::new(std::fs::read_to_string(path).map_err(|e| e.to_string())?);
        let decoded = match auth::decode_private_key(&pem, None) {
            Ok(k) => k,
            Err(_) => {
                let pass = Zeroizing::new(ask(tx, host, Question::Passphrase).await?);
                auth::decode_private_key(&pem, Some(&pass))?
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
            Auth::Key | Auth::KeyPassword => PublicKey,
            Auth::Password => Password,
            Auth::Mfa => KeyboardInteractive,
        };
        let mut accepted = Vec::new();
        let mut tried_interactive = false;
        for _ in 0..4 {
            let result = match step {
                PublicKey => {
                    auth::authenticate_with_decoded_key(
                        session,
                        host.user.clone(),
                        self.key(host, tx).await?,
                    )
                    .await?
                }
                Password => {
                    if self.password.is_none() {
                        self.password =
                            Some(Zeroizing::new(ask(tx, host, Question::Password).await?))
                    }
                    session
                        .authenticate_password(
                            host.user.clone(),
                            self.password.as_deref().unwrap().clone(),
                        )
                        .await
                        .map_err(|e| e.to_string())?
                }
                _ => {
                    tried_interactive = true;
                    interactive(session, host, tx).await?
                }
            };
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
