use crate::terminal_event_hub::{SubscriptionToken, TerminalEvent};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::sync::Weak;

/// Each local approval belongs to one live browser connection on one share.
/// Even if a relay reuses an ID, the approval has a new identity.
pub struct ConsoleApproval {
    pub(crate) connection: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionProtocol {
    Serial,
    Ssh,
    Telnet,
    Local,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TxPolicy {
    ReadOnly,
    ReadWrite,
    Temporary,
}

#[derive(Clone, Debug)]
pub struct SessionPolicy {
    pub tx: TxPolicy,
    pub tx_expires_at: Option<std::time::SystemTime>,
    pub rx_ring_bytes: usize,
}

impl SessionPolicy {
    pub fn allows_tx(&self, now: std::time::SystemTime) -> bool {
        match self.tx {
            TxPolicy::ReadOnly => false,
            TxPolicy::ReadWrite => true,
            TxPolicy::Temporary => self.tx_expires_at.is_some_and(|expiry| expiry > now),
        }
    }
}

#[async_trait]
pub trait SharedSessionPort: Send + Sync {
    async fn contains(&self, protocol: SessionProtocol, session_id: &str) -> bool;
    fn subscribe_rx(
        &self,
        session_id: &str,
        sink: Box<dyn FnMut(&TerminalEvent) + Send>,
    ) -> SubscriptionToken;
    fn unsubscribe_rx(&self, subscription: &SubscriptionToken);
    async fn write_tx(
        &self,
        protocol: SessionProtocol,
        session_id: &str,
        bytes: &[u8],
    ) -> Result<(), String>;
    async fn write_console_tx(
        &self,
        _protocol: SessionProtocol,
        _session_id: &str,
        _approval: &Weak<ConsoleApproval>,
        _bytes: &[u8],
    ) -> Result<(), String> {
        Err("Browser control has not been approved".into())
    }
}
