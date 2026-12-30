//! A pinned route owns its jump connections, interactive prompts and reconnect loop.
#[cfg(feature = "workflows")]
mod bookmark;
#[cfg(feature = "workflows")]
pub use bookmark::{BookmarkLogin, MigrationReport, PasswordError, PasswordSource};
#[cfg(feature = "workflows")]
mod unlock;
#[cfg(feature = "workflows")]
mod vault;
#[cfg(feature = "workflows")]
pub use unlock::MasterUnlock;
#[cfg(feature = "workflows")]
pub use vault::Vault;
mod login;
mod loopback;
pub use login::{LoginInput, Prompt, Question, probe_fingerprint};
pub use loopback::numbered_echo;
#[cfg(test)]
mod tests;
use crate::MutexExt as _;
use crate::transport::route::{Auth, Host, Route};
use auraterm_protocols::ssh_auth as auth;
#[cfg(feature = "workflows")]
use auraterm_services::ssh::native_link::{ClientHandler as Pinned, Link};
use auraterm_session_core::pty_broker::{INPUT_QUEUE_CAPACITY, InputBudget, InputChunk};
use auraterm_session_core::{
    pty_broker::{
        CloseReason, LocalTerminalPort, OpenTerminalRequest, TerminalHandle, TerminalSize,
    },
    terminal_event_hub::TerminalEvent,
};
use russh::{ChannelMsg, client, keys::PrivateKey};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::Duration,
};
use tokio::sync::{mpsc as input, oneshot, watch};
use tokio::time::timeout;

#[cfg(not(feature = "workflows"))]
struct Pinned(String, bool);
#[cfg(not(feature = "workflows"))]
impl client::Handler for Pinned {
    type Error = russh::Error;
    async fn server_channel_open_agent_forward(
        &mut self,
        channel: russh::Channel<client::Msg>,
        reply: client::ChannelOpenHandle,
        _: &mut client::Session,
    ) -> Result<(), Self::Error> {
        auraterm_protocols::ssh_agent::forward(self.1, channel, reply).await;
        Ok(())
    }
    async fn check_server_key(
        &mut self,
        key: &russh::keys::PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        Ok(auth::check_fingerprint(key, Some(&self.0)).is_some_and(|(_, ok)| ok))
    }
}
type Connection = client::Handle<Pinned>;
const DEADLINE: Duration = Duration::from_secs(20);
#[derive(Clone)]
pub struct SshPort {
    route: Route,
    key: Option<Arc<PrivateKey>>,
    prompts: login::Sender,
    initial: Arc<std::sync::Mutex<Vec<LoginInput>>>,
    #[cfg(feature = "workflows")]
    bookmark: Option<BookmarkLogin>,
}

struct Handle {
    tx: input::Sender<(usize, InputChunk)>,
    budget: InputBudget,
    size: watch::Sender<TerminalSize>,
    generation: Arc<AtomicUsize>,
    stop: Option<oneshot::Sender<()>>,
    events: Option<mpsc::Receiver<TerminalEvent>>,
}
struct Worker {
    port: SshPort,
    #[cfg(feature = "workflows")]
    id: String,
    connected_at: Option<std::time::Instant>,
    credentials: Vec<login::Credentials>,
    commands: input::Receiver<(usize, InputChunk)>,
    size: watch::Receiver<TerminalSize>,
    generation: Arc<AtomicUsize>,
    out: mpsc::SyncSender<TerminalEvent>,
}

impl SshPort {
    #[cfg(feature = "workflows")]
    pub fn set_bookmark(&mut self, bookmark: Option<BookmarkLogin>) {
        self.bookmark = bookmark;
    }

    fn with_key(host: Host, key: Arc<PrivateKey>) -> Self {
        Self {
            route: Route {
                target: host,
                jump_hosts: vec![],
                auto_reconnect: false,
            },
            key: Some(key),
            prompts: async_channel::bounded(1).0,
            #[cfg(feature = "workflows")]
            bookmark: None,
            initial: Default::default(),
        }
    }
    pub fn new(
        host: &str,
        port: &str,
        user: &str,
        pin: &str,
        key_file: &str,
    ) -> Result<Self, String> {
        let target = Host {
            host: host.into(),
            port: port.parse().map_err(|_| "Expected a numeric SSH port")?,
            user: user.into(),
            host_fingerprint: pin.into(),
            auth_type: Auth::Key,
        };
        if !crate::transport::route::valid_pin(pin) {
            return Err("Expected a SHA256 host fingerprint".into());
        }
        let pem =
            zeroize::Zeroizing::new(std::fs::read_to_string(key_file).map_err(|e| e.to_string())?);
        Ok(Self::with_key(
            target,
            Arc::new(auth::decode_private_key(&pem, None)?),
        ))
    }
    pub fn interactive(route: Route) -> (Self, async_channel::Receiver<Prompt>) {
        Self::with_logins(route, Vec::new())
    }

    /// Entries follow Route::hosts() order. The first worker takes ownership.
    pub fn with_logins(
        route: Route,
        inputs: Vec<LoginInput>,
    ) -> (Self, async_channel::Receiver<Prompt>) {
        let (prompts, rx) = async_channel::bounded(1);
        (
            Self {
                route,
                key: None,
                prompts,
                #[cfg(feature = "workflows")]
                bookmark: None,
                initial: Arc::new(std::sync::Mutex::new(inputs)),
            },
            rx,
        )
    }
}

enum Failure {
    Network(String),
    Stop(String),
}
fn network(e: impl std::fmt::Display) -> Failure {
    Failure::Network(e.to_string())
}

// Never block another session's reactor on the synchronous broker queue.
async fn publish(tx: &mpsc::SyncSender<TerminalEvent>, event: TerminalEvent) -> Result<(), ()> {
    match tx.try_send(event) {
        Ok(()) => Ok(()),
        Err(mpsc::TrySendError::Disconnected(_)) => Err(()),
        Err(mpsc::TrySendError::Full(event)) => {
            let tx = tx.clone();
            tokio::task::spawn_blocking(move || tx.send(event))
                .await
                .map_err(|_| ())?
                .map_err(|_| ())
        }
    }
}

#[cfg(feature = "workflows")]
pub fn runtime() -> Result<&'static tokio::runtime::Runtime, String> {
    Ok(auraterm_services::runtime())
}
#[cfg(not(feature = "workflows"))]
pub fn runtime() -> Result<&'static tokio::runtime::Runtime, String> {
    static RT: std::sync::OnceLock<Result<tokio::runtime::Runtime, String>> =
        std::sync::OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(3)
            .enable_all()
            .build()
            .map_err(|e| e.to_string())
    })
    .as_ref()
    .map_err(Clone::clone)
}

impl Worker {
    async fn attempt(&mut self, epoch: usize) -> Result<(), Failure> {
        let mut chain: Vec<Arc<Connection>> = Vec::new();
        #[cfg(feature = "workflows")]
        let link = Link::default();
        let forward = self
            .credentials
            .last()
            .is_some_and(|c| c.input.forward_agent);
        for (i, host) in self.port.route.hosts().enumerate() {
            let pin = host.host_fingerprint.clone();
            #[cfg(feature = "workflows")]
            let handler = if i == self.port.route.jump_hosts.len() {
                link.handler(pin, forward)
            } else {
                Link::default().handler(pin, false)
            };
            #[cfg(not(feature = "workflows"))]
            let handler = Pinned(pin, forward && i == self.port.route.jump_hosts.len());
            let mut settings = client::Config::default();
            settings.keepalive_interval = Some(Duration::from_secs(15));
            settings.keepalive_max = 3;
            let config = Arc::new(settings);
            let handshake = async {
                if let Some(prev) = chain.last() {
                    let channel = prev
                        .channel_open_direct_tcpip(
                            host.host.clone(),
                            u32::from(host.port),
                            "127.0.0.1",
                            0,
                        )
                        .await?;
                    client::connect_stream(config, channel.into_stream(), handler).await
                } else {
                    client::connect(config, (host.host.as_str(), host.port), handler).await
                }
            };
            let mut connection = timeout(DEADLINE, handshake)
                .await
                .map_err(network)?
                .map_err(|e| match e {
                    russh::Error::UnknownKey => {
                        Failure::Stop(format!("{}: SSH host fingerprint mismatch", host.label()))
                    }
                    _ => network(format!("{}: SSH handshake failed ({e})", host.label())),
                })?;
            timeout(
                Duration::from_secs(360),
                self.credentials[i].authenticate(&mut connection, host, &self.port.prompts),
            )
            .await
            .map_err(|_| Failure::Stop("SSH authentication timed out".into()))?
            .map_err(|e| Failure::Stop(format!("{}: {e}", host.label())))?;
            chain.push(Arc::new(connection));
        }
        #[cfg(feature = "workflows")]
        if let Some(bookmark) = self.port.bookmark.take()
            && bookmark
                .save_after_login(&self.port.route, &self.credentials, &self.port.prompts)
                .await
                .is_err()
        {
            self.notice("Login succeeded but the password could not be saved");
        }
        let session = chain
            .last()
            .ok_or_else(|| Failure::Stop("Missing SSH destination".into()))?;
        let size = *self.size.borrow_and_update();
        let mut channel = timeout(DEADLINE, async {
            let channel = session.channel_open_session().await?;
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
                .await?;
            // Require acknowledgements for the PTY, optional forwarding and shell.
            let mut channel = channel;
            for request in 0..(if forward { 3 } else { 2 }) {
                if request == 1 && forward {
                    channel.agent_forward(true).await?;
                } else if request > 0 {
                    channel.request_shell(true).await?;
                }
                loop {
                    match channel.wait().await {
                        Some(ChannelMsg::Success) => break,
                        Some(ChannelMsg::Failure) => return Err(russh::Error::RequestDenied),
                        Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                            let _ = publish(&self.out, TerminalEvent::Output(data.to_vec().into()))
                                .await;
                        }
                        None | Some(ChannelMsg::Close | ChannelMsg::Eof) => {
                            return Err(russh::Error::Disconnect);
                        }
                        _ => {}
                    }
                }
            }
            Ok::<_, russh::Error>(channel)
        })
        .await
        .map_err(network)?
        .map_err(|e| match e {
            russh::Error::RequestDenied => {
                Failure::Stop("SSH PTY, agent forwarding or shell request rejected".into())
            }
            _ => network(e),
        })?;
        #[cfg(feature = "workflows")]
        if let Some(flow) = crate::workflows::current() {
            link.attach(&flow.app, &self.id, session.clone()).await;
            if epoch == 1
                && auraterm_services::settings::get_settings(flow.app.clone())
                    .is_ok_and(|s| s.auto_open_sftp)
            {
                let id = self.id.clone();
                auraterm_services::runtime().spawn(async move {
                    let listing = flow
                        .app
                        .invoke(
                            "ssh_list_remote_dir",
                            serde_json::json!({"id":id,"path":"."}),
                        )
                        .await;
                    if flow.stream(&id).is_ok() {
                        match listing {
                            Ok(listing) => flow.report(
                                "remote-directory",
                                serde_json::json!({"id":id,"listing":listing}),
                            ),
                            Err(e) => flow.report("SFTP", serde_json::json!(e)),
                        }
                    }
                });
            }
        }
        self.connected_at = Some(std::time::Instant::now());
        self.generation.store(epoch, Ordering::Release);
        if epoch > 1 {
            let _ = publish(&self.out, TerminalEvent::Reconnected).await;
        }
        let mut exited = false;
        loop {
            tokio::select! {
                message=channel.wait()=>match message{
                    Some(ChannelMsg::Data{data}|ChannelMsg::ExtendedData{data,..})=>{
                        if publish(&self.out,TerminalEvent::Output(data.to_vec().into())).await.is_err(){return Ok(())}
                    }
                    Some(ChannelMsg::Failure)=>return Err(Failure::Stop("SSH PTY, agent forwarding or shell request rejected".into())),
                    Some(ChannelMsg::ExitStatus{..}|ChannelMsg::ExitSignal{..})=>exited=true,
                    Some(ChannelMsg::Eof|ChannelMsg::Close)=>return Ok(()),
                    None if exited=>return Ok(()),
                    None=>return Err(network("SSH connection lost")),
                    _=>{}
                },
                command=self.commands.recv()=>match command{
                    Some((n,chunk)) if n==epoch=>{
                        let (bytes, _reserved) = chunk.into_parts();
                        channel.data_bytes(bytes).await.map_err(network)?;
                    },
                    Some(_)=>continue,
                    None=>return Ok(())
                },
                resized=self.size.changed()=>{
                    if resized.is_err(){return Ok(())}
                    let size=*self.size.borrow_and_update();
                    channel.window_change(size.cols.into(),size.rows.into(),0,0).await.map_err(network)?;
                }
            }
        }
    }
    #[cfg(feature = "workflows")]
    fn notice(&self, message: &'static str) {
        let _ = self.port.prompts.try_send(Prompt {
            label: self.port.route.target.label(),
            question: Question::Notice(message),
            reply: oneshot::channel().0,
        });
    }

    async fn run(&mut self) -> Result<(), String> {
        #[cfg(feature = "workflows")]
        if let Some(bookmark) = &self.port.bookmark
            && bookmark
                .prepare(&self.port.route, &mut self.credentials, &self.port.prompts)
                .await
                .is_err()
        {
            self.notice("Saved login unavailable · Enter credentials manually");
        }
        let mut retries = 0;
        for epoch in 1.. {
            let result = self.attempt(epoch).await;
            self.generation.store(0, Ordering::Release);
            let connected = self.connected_at.take();
            match result {
                Ok(()) => return Ok(()),
                Err(Failure::Stop(e)) => return Err(e),
                Err(Failure::Network(e)) => {
                    if connected.is_some_and(|t| t.elapsed() >= Duration::from_secs(30)) {
                        retries = 0;
                    }
                    if !self.port.route.auto_reconnect || retries >= 6 {
                        return Err(e);
                    }
                    #[cfg(feature = "workflows")]
                    if connected.is_some()
                        && let Some(flow) = crate::workflows::current()
                    {
                        auraterm_services::ssh::native_link::detach(&flow.app, &self.id).await;
                    }
                    let seconds = (1u64 << retries).min(30);
                    retries += 1;
                    if publish(
                        &self.out,
                        TerminalEvent::Disconnected(format!(
                            "SSH reconnect {retries}/6 · {seconds}s · {e}"
                        )),
                    )
                    .await
                    .is_err()
                    {
                        return Ok(());
                    }
                    tokio::time::sleep(Duration::from_secs(seconds)).await;
                }
            }
        }
        Ok(())
    }
}
impl LocalTerminalPort for SshPort {
    fn open(&self, request: &OpenTerminalRequest) -> Result<Box<dyn TerminalHandle>, String> {
        self.route.validate()?;
        if self.route.hosts().any(|h| h.host_fingerprint.is_empty()) {
            return Err("Missing SSH host fingerprint".into());
        }
        let (tx, commands) = input::channel(INPUT_QUEUE_CAPACITY);
        let (size, sizes) = watch::channel(request.size);
        let (stop, cancel) = oneshot::channel();
        let (out, events) = mpsc::sync_channel(32);
        let generation = Arc::new(AtomicUsize::new(0));
        let mut inputs = std::mem::take(&mut *self.initial.lock_recover());
        if !inputs.is_empty() && inputs.len() != self.route.hosts().count() {
            return Err("Invalid SSH login count".into());
        }
        inputs.resize_with(self.route.hosts().count(), LoginInput::default);
        let mut credentials = inputs
            .into_iter()
            .map(|input| login::Credentials {
                input,
                ..Default::default()
            })
            .collect::<Vec<_>>();
        credentials.last_mut().ok_or("Missing SSH login")?.key = self.key.clone();
        let mut worker = Worker {
            port: self.clone(),
            #[cfg(feature = "workflows")]
            id: request.session_id.clone(),
            connected_at: None,
            credentials,
            commands,
            size: sizes,
            generation: generation.clone(),
            out,
        };
        let runtime = runtime()?;
        runtime.spawn(async move {
            let result = tokio::select! {biased; _=cancel=>Ok(()),result=worker.run()=>result};
            worker.generation.store(0, Ordering::Release);
            #[cfg(feature = "workflows")]
            if let Some(flow) = crate::workflows::current() {
                auraterm_services::ssh::native_link::detach(&flow.app, &worker.id).await;
            }
            let _ = publish(
                &worker.out,
                TerminalEvent::Exit(result.err().unwrap_or_else(|| "SSH closed".into())),
            )
            .await;
        });
        Ok(Box::new(Handle {
            budget: InputBudget::default(),
            tx,
            size,
            generation,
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
        let epoch = self.generation.load(Ordering::Acquire);
        if epoch == 0 {
            return Err("SSH is offline".into());
        }
        self.tx
            .try_send((epoch, self.budget.reserve(bytes, "SSH")?))
            .map_err(|e| format!("SSH input rejected ({e})"))
    }
    fn resize(&self, size: TerminalSize) -> Result<(), String> {
        self.size.send(size).map_err(|_| "SSH closed".into())
    }
    fn close(&mut self, _: CloseReason) -> Result<(), String> {
        self.generation.store(0, Ordering::Release);
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        Ok(())
    }
}
