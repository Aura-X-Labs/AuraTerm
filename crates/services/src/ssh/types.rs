//! SSH probe, transfer and trusted-host payloads.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JumpHostConfig {
    pub id: String,
    pub host: String,
    #[serde(default = "default_ssh_port")]
    pub port: u16,
    pub user: String,
    #[serde(default = "default_password_auth")]
    pub auth_type: String,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub private_key: Option<String>,
    #[serde(default)]
    pub passphrase: Option<String>,
}

fn default_ssh_port() -> u16 {
    22
}
fn default_password_auth() -> String {
    "password".to_string()
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeneratedSshKeyPair {
    pub private_key: String,
    pub public_key: String,
    pub fingerprint: String,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SshTransferMode {
    Sftp,
    Scp,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SshTransferDirection {
    Upload,
    Download,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SshTransferStatus {
    Started,
    Progress,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshTransferProgressPayload {
    pub id: String,
    /// The caller's id for this transfer, when it supplied one (needed to
    /// cancel it and to tell concurrent transfers apart).
    pub transfer_id: Option<String>,
    pub direction: SshTransferDirection,
    pub status: SshTransferStatus,
    pub mode: SshTransferMode,
    pub file_name: String,
    pub remote_path: String,
    pub local_path: Option<String>,
    pub transferred_bytes: u64,
    pub total_bytes: Option<u64>,
    /// Why a `failed` or `cancelled` transfer stopped.
    pub message: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFileEntry {
    pub name: String,
    pub path: String,
    pub kind: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified_at: Option<u64>,
    pub permissions: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDirectoryListing {
    pub path: String,
    pub parent: Option<String>,
    pub entries: Vec<RemoteFileEntry>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrustedSshHostKeyEntry {
    pub host: String,
    pub port: u16,
    pub fingerprint: String,
    pub fingerprint_summary: String,
}
