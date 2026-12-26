//! Runtime for the existing Rust desktop services, independent of a webview.
//! Resolve their AppHandle, State, Emitter and command imports against GPUI's
//! process-local state, isolated storage, notification queue and Tokio runtime.
extern crate self as tauri;
pub use async_trait::async_trait;
pub use auraterm_command::command;
use auraterm_session_core::terminal_event_hub;
use serde::Serialize;
use serde_json::Value;
use std::{
    any::{Any, TypeId},
    collections::HashMap,
    future::Future,
    marker::PhantomData,
    ops::Deref,
    path::PathBuf,
    pin::Pin,
    sync::{Arc, OnceLock},
};
pub use tokio;

#[path = "../../../src-tauri/src/logging.rs"]
pub mod logging;
include!("modules.rs");
pub mod shared_session {
    use crate::terminal_event_hub::{SubscriptionToken, TerminalEvent};
    use async_trait::async_trait;
    use serde::{Deserialize, Serialize};
    include!("../../../src-tauri/src/shared_port.rs");
}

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

pub mod async_runtime {
    pub use tokio::task::JoinHandle;
    pub fn spawn<F>(future: F) -> JoinHandle<F::Output>
    where
        F: std::future::Future + Send + 'static,
        F::Output: Send + 'static,
    {
        crate::runtime().spawn(future)
    }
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

pub trait Runtime: Clone + Send + Sync + 'static {}
#[derive(Clone)]
pub struct Native;
impl Runtime for Native {}

type Handler = dyn Fn(&str, Value) + Send + Sync;
struct Services {
    root: PathBuf,
    notify: Box<Handler>,
    states: HashMap<TypeId, Box<dyn Any + Send + Sync>>,
}
#[derive(Clone)]
pub struct AppHandle<R: Runtime = Native>(Arc<Services>, PhantomData<R>);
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
pub trait Manager {
    fn state<T: Send + Sync + 'static>(&self) -> State<'_, T>;
    fn path(&self) -> &Self;
    fn app_config_dir(&self) -> Result<PathBuf, String>;
}
impl<R: Runtime> Manager for AppHandle<R> {
    fn state<T: Send + Sync + 'static>(&self) -> State<'_, T> {
        State {
            value: self.0.states[&TypeId::of::<T>()].downcast_ref().unwrap(),
        }
    }
    fn path(&self) -> &Self {
        self
    }
    fn app_config_dir(&self) -> Result<PathBuf, String> {
        Ok(self.0.root.clone())
    }
}
pub trait Emitter {
    fn emit(&self, name: &str, payload: impl Serialize) -> Result<(), String>;
}
impl<R: Runtime> Emitter for AppHandle<R> {
    fn emit(&self, name: &str, payload: impl Serialize) -> Result<(), String> {
        (self.0.notify)(
            name,
            serde_json::to_value(payload).map_err(|e| e.to_string())?,
        );
        Ok(())
    }
}
impl AppHandle {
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
        Self(Arc::new(services), PhantomData)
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
    call: fn(AppHandle, Value) -> Reply,
}
inventory::collect!(Command);
pub fn fields(name: &str) -> Option<&'static [&'static str]> {
    inventory::iter::<Command>
        .into_iter()
        .find(|c| c.name == name)
        .map(|c| c.keys)
}

/// Convert only public bookmark metadata. Never request the credential store.
pub fn bookmarks(app: &AppHandle) -> Result<Value, String> {
    serde_json::to_value(connections::load_connections(app)?).map_err(|e| e.to_string())
}
pub fn stage(app: &AppHandle, bookmarks: Value) -> Result<(), String> {
    let entries: Vec<connections::SavedConnection> =
        serde_json::from_value(bookmarks).map_err(|e| e.to_string())?;
    connections::write_connections(app, &entries)
}
