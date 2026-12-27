//! In-process GPUI services with isolated storage and a Tokio runtime.
pub use async_trait::async_trait;
pub use auraterm_command::command;
pub use auraterm_protocols::{connection_test, rfc2217, serial_params};
use auraterm_session_core::terminal_event_hub;
use serde::Serialize;
use serde_json::Value;
use std::{
    any::{Any, TypeId},
    collections::HashMap,
    future::Future,
    ops::Deref,
    path::PathBuf,
    pin::Pin,
    sync::{Arc, OnceLock},
};
pub use tokio;

pub mod account;
pub mod ai;
pub mod assist;
pub mod assist_client;
pub mod assist_host;
pub mod bookmark_share;
pub mod cloud_bridge;
pub mod cloud_sync;
pub mod cloud_sync_legacy;
pub mod connections;
pub mod distribution;
pub mod e2ee;
pub mod encryption;
pub mod logging;
pub mod pake;
pub mod peer_key_auth;
pub mod relay_client;
pub mod relay_provider;
pub mod remote_tab;
pub mod settings;
pub mod shared_session;
pub mod ssh;
pub mod sync_merge;
#[allow(dead_code)]
pub mod util;
pub mod zmodem;

#[derive(Clone, Serialize)]
struct PtyOutputEvent {
    id: String,
    data: String,
}
#[derive(Clone, Serialize)]
struct PtyExitEvent {
    id: String,
    message: String,
}

pub fn runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(3)
            .enable_all()
            .build()
            .expect("native service runtime")
    })
}

type Handler = dyn Fn(&str, Value) + Send + Sync;
struct Services {
    root: PathBuf,
    notify: Box<Handler>,
    states: HashMap<TypeId, Box<dyn Any + Send + Sync>>,
}
#[derive(Clone)]
pub struct ServiceContext(Arc<Services>);
pub struct State<'a, T> {
    value: &'a T,
}
impl<'a, T> State<'a, T> {
    pub fn inner(&self) -> &'a T {
        self.value
    }
}
impl<T> Deref for State<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.value
    }
}
impl ServiceContext {
    pub fn state<T: Send + Sync + 'static>(&self) -> State<'_, T> {
        State {
            value: self.0.states[&TypeId::of::<T>()].downcast_ref().unwrap(),
        }
    }

    pub fn config_dir(&self) -> &std::path::Path {
        &self.0.root
    }

    pub fn emit(&self, name: &str, payload: impl Serialize) -> Result<(), String> {
        (self.0.notify)(
            name,
            serde_json::to_value(payload).map_err(|e| e.to_string())?,
        );
        Ok(())
    }

    pub fn new(
        root: PathBuf,
        port: Arc<dyn shared_session::SharedSessionPort>,
        notify: impl Fn(&str, Value) + Send + Sync + 'static,
    ) -> Self {
        let mut services = Services {
            root,
            notify: Box::new(notify),
            states: HashMap::new(),
        };
        fn add<T: Send + Sync + 'static>(s: &mut Services, value: T) {
            s.states.insert(TypeId::of::<T>(), Box::new(value));
        }
        add(&mut services, ai::AiState::default());
        add(&mut services, connections::ImportPlanState::default());
        add(&mut services, assist_client::AssistClientState::default());
        add(&mut services, relay_client::RelayClientState::default());
        add(&mut services, cloud_bridge::CloudBridgeState::new(port));
        add(&mut services, encryption::MasterPasswordState::default());
        add(&mut services, ssh::SshState::default());
        add(&mut services, ssh::ForwardingState::default());
        add(&mut services, zmodem::ZmodemState::default());
        Self(Arc::new(services))
    }
    pub async fn invoke(&self, name: &str, values: Value) -> Result<Value, String> {
        let cmd = inventory::iter::<Command>
            .into_iter()
            .find(|c| c.name == name)
            .ok_or("Unknown service")?;
        (cmd.call)(self.clone(), values).await
    }
}
type Reply = Pin<Box<dyn Future<Output = Result<Value, String>> + Send>>;
pub struct Command {
    pub name: &'static str,
    pub keys: &'static [&'static str],
    call: fn(ServiceContext, Value) -> Reply,
}
inventory::collect!(Command);
pub fn fields(name: &str) -> Option<&'static [&'static str]> {
    inventory::iter::<Command>
        .into_iter()
        .find(|c| c.name == name)
        .map(|c| c.keys)
}

/// Convert only public bookmark metadata. Never request the credential store.
pub fn bookmarks(app: &ServiceContext) -> Result<Value, String> {
    serde_json::to_value(connections::load_connections(app)?).map_err(|e| e.to_string())
}
pub fn stage(app: &ServiceContext, bookmarks: Value) -> Result<(), String> {
    let entries: Vec<connections::SavedConnection> =
        serde_json::from_value(bookmarks).map_err(|e| e.to_string())?;
    connections::write_connections(app, &entries)
}

#[cfg(test)]
mod testsupport {
    use super::*;
    use shared_session::{SessionProtocol, SharedSessionPort};
    use terminal_event_hub::{SubscriptionToken, TerminalEvent, TerminalEventHub};

    struct OfflinePort(TerminalEventHub);
    #[async_trait]
    impl SharedSessionPort for OfflinePort {
        async fn contains(&self, _: SessionProtocol, _: &str) -> bool {
            false
        }
        fn subscribe_rx(
            &self,
            id: &str,
            mut sink: Box<dyn FnMut(&TerminalEvent) + Send>,
        ) -> SubscriptionToken {
            self.0.subscribe(id, move |event| sink(event))
        }
        fn unsubscribe_rx(&self, token: &SubscriptionToken) {
            self.0.unsubscribe(token);
        }
        async fn write_tx(&self, _: SessionProtocol, _: &str, _: &[u8]) -> Result<(), String> {
            Err("No test session".into())
        }
    }
    pub struct Fixture {
        pub context: ServiceContext,
        _dir: tempfile::TempDir,
    }
    impl Fixture {
        pub fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let context = ServiceContext::new(
                dir.path().to_owned(),
                Arc::new(OfflinePort(TerminalEventHub::new())),
                |_, _| {},
            );
            Self { context, _dir: dir }
        }
    }
}
