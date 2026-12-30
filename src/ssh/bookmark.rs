//! Device-only passwords are separate from snapshots, cloud services and the
//! read-only 0.4.2 credential store. The viewer requires fresh authentication for one target.
use super::{
    Auth, MasterUnlock, Route,
    login::{self, Credentials, Question},
};
use crate::migration::startup;
use auraterm_services::encryption::{self, CredentialSecret, CredentialStore, StoredCredential};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
};
use zeroize::Zeroizing;

mod migrate;
mod viewer;
pub use migrate::MigrationReport;
pub use viewer::{PasswordError, PasswordSource};

type Result<T> = std::result::Result<T, ()>;
pub(super) static WRITE: Mutex<()> = Mutex::new(());

// Sessions and the bookmark editor create independent handles. Forgetting
// must invalidate outstanding saves, including a login waiting for a prompt.
static PENDING_LOGINS: LazyLock<Mutex<HashMap<PathBuf, Weak<AtomicBool>>>> =
    LazyLock::new(Default::default);

#[derive(Clone)]
pub struct BookmarkLogin {
    dir: PathBuf,
    revoked: Arc<AtomicBool>,
    vault: super::Vault,
    id: String,
    legacy: Option<PathBuf>,
    master: Arc<MasterUnlock>,
    remember: bool,
}

pub(super) fn read(path: &Path) -> Result<Vec<u8>> {
    let m = fs::symlink_metadata(path).map_err(|_| ())?;
    if !m.is_file() || m.len() > 8 * 1024 * 1024 {
        return Err(());
    }
    fs::read(path).map_err(|_| ())
}

fn legacy_json(dir: &Path, name: &str) -> Result<serde_json::Value> {
    serde_json::from_slice(&Zeroizing::new(read(&dir.join(name))?)).map_err(|_| ())
}

fn device_key(dir: &Path) -> Result<Zeroizing<[u8; 32]>> {
    let bytes = Zeroizing::new(read(&dir.join("credentials.key"))?);
    Ok(Zeroizing::new(bytes.as_slice().try_into().map_err(|_| ())?))
}

fn digest(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

fn login_file(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{}.enc", digest(id.as_bytes())))
}

// Bind ciphertext to the complete pinned route, including jump order.
// Reconnect preferences, display names and folders may change independently.
fn binding(id: &str, route: &Route, index: usize) -> String {
    let hosts: Vec<_> = route.hosts().collect();
    digest(&serde_json::to_vec(&(id, hosts, index)).expect("serializable SSH metadata"))
}

fn password_entry(connection_id: String, password: &str) -> StoredCredential {
    StoredCredential {
        connection_id,
        password: Some(password.to_owned()),
        private_key: None,
        passphrase: None,
        jump_hosts: vec![],
        auto_login_responses: vec![],
        post_connect_commands: vec![],
    }
}

impl BookmarkLogin {
    pub fn new(
        profile: &Path,
        id: &str,
        legacy: bool,
        master: Arc<MasterUnlock>,
        remember: bool,
    ) -> Self {
        let dir = profile.with_added_extension("ssh");
        let mut pending = PENDING_LOGINS.lock().unwrap_or_else(|e| e.into_inner());
        if pending.len() == pending.capacity() {
            pending.retain(|_, token| token.strong_count() != 0);
        }
        let token = pending.entry(login_file(&dir, id)).or_default();
        let revoked = token.upgrade().unwrap_or_else(|| {
            let flag = Arc::new(AtomicBool::new(false));
            *token = Arc::downgrade(&flag);
            flag
        });
        Self {
            dir,
            revoked,
            vault: super::Vault::new(profile, Default::default()),
            id: id.to_owned(),
            legacy: legacy.then(startup::legacy_dir).flatten(),
            master,
            remember,
        }
    }

    pub fn with_vault(mut self, vault: super::Vault) -> Self {
        self.vault = vault;
        self
    }
    fn file(&self) -> PathBuf {
        login_file(&self.dir, &self.id)
    }

    pub fn forget(&self) -> std::result::Result<(), String> {
        let _guard = WRITE.lock().unwrap_or_else(|e| e.into_inner());
        let mut pending = PENDING_LOGINS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(active) = pending.remove(&self.file()).and_then(|t| t.upgrade()) {
            active.store(true, Ordering::Release);
        }
        match fs::remove_file(self.file()) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err("Could not remove saved passwords".into()),
        }
    }

    fn local(&self) -> Result<CredentialStore> {
        if !self.file().try_exists().map_err(|_| ())? {
            return Ok(CredentialStore {
                credentials: vec![],
            });
        }
        let key = self.vault.cached_key(false)?;
        self.local_with_key(&key)
    }

    fn local_with_key(&self, key: &[u8; 32]) -> Result<CredentialStore> {
        let bytes =
            Zeroizing::new(encryption::decrypt_data(&read(&self.file())?, key).map_err(|_| ())?);
        serde_json::from_slice(&bytes).map_err(|_| ())
    }

    pub(super) async fn save_after_login(
        &self,
        route: &Route,
        credentials: &[Credentials],
        tx: &login::Sender,
    ) -> Result<()> {
        if !credentials
            .iter()
            .any(|c| c.remembering() && !c.restored && c.accepted_password)
        {
            return Ok(());
        }
        // A user may opt in on the password prompt after prepare() ran.
        // Ask only for a password we actually need to write, outside the lock.
        if self.vault.needs_unlock() {
            self.vault.unlock(&route.target, tx).await?;
        }
        self.save(route, credentials)
    }

    fn save(&self, route: &Route, credentials: &[Credentials]) -> Result<()> {
        let _guard = WRITE.lock().map_err(|_| ())?;
        if self.revoked.load(Ordering::Acquire) {
            return Err(());
        }
        // An unreadable file or a missing key is never silently replaced.
        let mut store = self.local()?;
        for (i, c) in credentials.iter().enumerate() {
            if c.restored || !c.remembering() || !c.accepted_password {
                continue;
            }
            if let Some(password) = c.input.password.as_deref().filter(|p| !p.is_empty()) {
                let connection_id = binding(&self.id, route, i);
                store
                    .credentials
                    .retain(|v| v.connection_id != connection_id);
                store
                    .credentials
                    .push(password_entry(connection_id, password));
            }
        }
        let key = self.vault.cached_key(true)?;
        self.write_store(&store, &key)
    }

    fn write_store(&self, store: &CredentialStore, key: &[u8; 32]) -> Result<()> {
        if self.revoked.load(Ordering::Acquire) {
            return Err(());
        }
        let bytes = Zeroizing::new(serde_json::to_vec(store).map_err(|_| ())?);
        let encrypted = encryption::encrypt_data(&bytes, key).map_err(|_| ())?;
        if encrypted.len() > 8 * 1024 * 1024 {
            return Err(());
        }
        auraterm_services::util::write_private_atomic(&self.file(), &encrypted).map_err(|_| ())
    }

    pub(super) async fn prepare(
        &self,
        route: &Route,
        credentials: &mut [Credentials],
        tx: &login::Sender,
    ) -> Result<()> {
        for (host, c) in route.hosts().zip(credentials.iter_mut()) {
            if matches!(host.auth_type, Auth::Password | Auth::KeyPassword) {
                c.remember = Some(Arc::new(AtomicBool::new(self.remember)));
            }
        }
        if self.file().exists() {
            self.vault.unlock(&route.target, tx).await?;
        }
        let store = self.local()?;
        for (i, c) in credentials.iter_mut().enumerate() {
            if c.input.password.is_some() || c.remember.is_none() {
                continue;
            }
            let key = binding(&self.id, route, i);
            if let Some(entry) = store.credentials.iter().find(|v| v.connection_id == key) {
                c.restore_password(&entry.password);
            }
        }
        if let Some(dir) = &self.legacy
            && credentials.iter().zip(route.hosts()).any(|(c, h)| {
                (c.remember.is_some() && c.input.password.is_none())
                    || (matches!(h.auth_type, Auth::Key | Auth::KeyPassword)
                        && c.input.key_file.is_none())
            })
        {
            self.legacy_logins(dir, route, credentials, tx).await?;
        }
        Ok(())
    }

    fn legacy_source(&self, dir: &Path, route: &Route) -> Result<Option<serde_json::Value>> {
        self.match_source(
            route,
            &legacy_json(dir, "connections.json")?,
            &legacy_json(dir, "ssh_known_hosts.json")?,
        )
    }

    fn match_source(
        &self,
        route: &Route,
        list: &serde_json::Value,
        known: &serde_json::Value,
    ) -> Result<Option<serde_json::Value>> {
        let mut matches = list
            .as_array()
            .ok_or(())?
            .iter()
            .filter(|b| b["id"] == self.id);
        let Some(mut source) = matches.next().cloned() else {
            return Ok(None);
        };
        if matches.next().is_some() || source["protocol"].as_str().unwrap_or("ssh") != "ssh" {
            return Err(());
        }
        startup::restore_route(&mut source, known);
        let old = Route::from_config(&source).map_err(|_| ())?;
        if !old.hosts().eq(route.hosts()) || old.hosts().any(|h| h.host_fingerprint.is_empty()) {
            return Err(());
        }

        let mut ids = std::collections::HashSet::new();
        for i in 0..old.jump_hosts.len() {
            let id = source["jumpHosts"][i]["id"].as_str().ok_or(())?;
            if id.is_empty() || !ids.insert(id) {
                return Err(());
            }
        }
        Ok(Some(source))
    }

    async fn legacy_logins(
        &self,
        dir: &Path,
        route: &Route,
        credentials: &mut [Credentials],
        tx: &login::Sender,
    ) -> Result<()> {
        let file = dir.join("credentials.enc");
        if !file.try_exists().map_err(|_| ())? {
            return Ok(());
        }
        let Some(source) = self.legacy_source(dir, route)? else {
            return Ok(());
        };
        let bytes = read(&file)?;
        let (store, legacy_master) =
            if encryption::requires_master_password(&bytes).map_err(|_| ())? {
                let mut password = self.master.candidate();
                let mut tried = 0;
                loop {
                    let secret = match password.take() {
                        Some(p) => p,
                        None => {
                            let Ok(p) =
                                login::ask(tx, &route.target, Question::Master(tried > 0)).await
                            else {
                                return Ok(());
                            };
                            if p.is_empty() {
                                return Ok(());
                            }
                            tried += 1;
                            Zeroizing::new(p)
                        }
                    };
                    let secret = CredentialSecret::Password(secret);
                    if let Ok((store, _)) = encryption::decode_store(&bytes, &secret) {
                        let CredentialSecret::Password(p) = secret else {
                            return Err(());
                        };
                        if let Err(message) = self.master.verified(&p, tried > 0) {
                            let _ = tx.try_send(login::Prompt {
                                label: route.target.label(),
                                question: Question::Notice(message),
                                reply: tokio::sync::oneshot::channel().0,
                            });
                        }
                        break (store, Some(p));
                    }
                    // A wrong password does not change the source or trigger an SSH attempt.
                    if tried >= 2 {
                        return Err(());
                    }
                }
            } else {
                (
                    encryption::decode_store(&bytes, &CredentialSecret::LocalKey(device_key(dir)?))
                        .map_err(|_| ())?
                        .0,
                    None,
                )
            };
        let Some(record) = self.legacy_record(&store)? else {
            return Ok(());
        };
        if self
            .migrate_one(
                route,
                &source,
                record,
                legacy_master.as_deref().map(String::as_str),
            )
            .is_err()
        {
            let _ = tx.try_send(login::Prompt {
                label: route.target.label(),
                question: Question::Notice("Migrate SSH passwords in Settings → Security"),
                reply: tokio::sync::oneshot::channel().0,
            });
        }
        for (i, (c, host)) in credentials.iter_mut().zip(route.hosts()).enumerate() {
            let (password, key, pass) = if i == route.jump_hosts.len() {
                (&record.password, &record.private_key, &record.passphrase)
            } else {
                let id = source["jumpHosts"][i]["id"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or(())?;
                let mut hops = record.jump_hosts.iter().filter(|h| h.id == id);
                let Some(hop) = hops.next() else { continue };
                if hops.next().is_some() {
                    return Err(());
                }
                (&hop.password, &hop.private_key, &hop.passphrase)
            };
            c.restore_password(password);
            if matches!(host.auth_type, Auth::Key | Auth::KeyPassword)
                && c.input.key_file.is_none()
                && let Some(pem) = key.as_ref().filter(|s| !s.trim().is_empty())
            {
                c.pem = Some(Zeroizing::new(pem.clone()));
                c.input.passphrase = pass.clone().map(Zeroizing::new);
            }
        }
        Ok(())
    }
}

impl Credentials {
    fn restore_password(&mut self, password: &Option<String>) {
        if self.remember.is_some()
            && self.input.password.is_none()
            && let Some(password) = password.as_ref().filter(|s| !s.is_empty())
        {
            self.input.password = Some(Zeroizing::new(password.clone()));
            self.restored = true;
        }
    }

    fn remembering(&self) -> bool {
        self.remember
            .as_ref()
            .is_some_and(|v| v.load(Ordering::Acquire))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{transport::route::Host, workflows::Workflows};
    use serde_json::json;
    use std::sync::atomic::Ordering;

    fn sample_route() -> Route {
        let host = |host: &str| Host {
            host: host.into(),
            user: "demo".into(),
            port: 22,
            auth_type: Auth::Password,
            host_fingerprint: format!("SHA256:{}", "x".repeat(43)),
        };
        Route {
            target: host("db.test"),
            jump_hosts: vec![host("gateway.test")],
            auto_reconnect: false,
        }
    }

    #[test]
    fn forgetting_prevents_a_late_login_from_restoring_the_password() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("profile.json");
        let login = || BookmarkLogin::new(&file, "one", false, Default::default(), true);
        let in_flight = login();
        let mut c = Credentials::default();
        c.input.password = Some(Zeroizing::new("demo".into()));
        c.accepted_password = true;
        c.remember = Some(Arc::new(AtomicBool::new(true)));
        let credentials = [c];
        login().forget().unwrap();
        assert!(in_flight.save(&sample_route(), &credentials).is_err());
        assert!(!in_flight.file().exists());
        login().save(&sample_route(), &credentials).unwrap();
        assert!(in_flight.file().is_file());
    }

    #[tokio::test]
    async fn remember_selected_in_password_prompt_unlocks_on_first_write() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("profile.json");
        let login = BookmarkLogin::new(&file, "one", false, Default::default(), false);
        login.vault.change("", Some("test password")).unwrap();
        let login = BookmarkLogin::new(&file, "one", false, Default::default(), false);
        let route = sample_route();
        let (tx, rx) = async_channel::bounded(1);
        let mut c = [Credentials::default(), Credentials::default()];
        login.prepare(&route, &mut c, &tx).await.unwrap();
        c[0].input.password = Some(Zeroizing::new("demo".to_string()));
        c[0].accepted_password = true;
        login.save_after_login(&route, &c, &tx).await.unwrap();
        assert!(rx.is_empty() && !login.file().exists());
        c[0].remember
            .as_ref()
            .unwrap()
            .store(true, Ordering::Release);
        let prompt = async {
            let q: login::Prompt = rx.recv().await.unwrap();
            assert!(matches!(q.question, Question::NativeMaster(false)));
            q.reply.send("test password".into()).unwrap();
        };
        let (result, _) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            tokio::join!(login.save_after_login(&route, &c, &tx), prompt)
        })
        .await
        .unwrap();
        result.unwrap();
        let mut restored = [Credentials::default(), Credentials::default()];
        login.prepare(&route, &mut restored, &tx).await.unwrap();
        assert_eq!(
            restored[0].input.password.as_deref().unwrap().as_str(),
            "demo"
        );
    }

    #[tokio::test]
    async fn ciphertext_is_private_and_bound_to_bookmark_route_and_hop() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("profile.json");
        let login = BookmarkLogin::new(&file, "one", false, Default::default(), true);
        let mut route = sample_route();
        let (tx, _) = async_channel::bounded(1);
        let mut c = [Credentials::default(), Credentials::default()];
        login.prepare(&route, &mut c, &tx).await.unwrap();
        for (c, p) in c.iter_mut().zip(["hop-test-secret", "target-test-secret"]) {
            c.input.password = Some(Zeroizing::new(p.to_owned()));
            c.accepted_password = true;
        }
        login.save_after_login(&route, &c, &tx).await.unwrap();
        let bytes = read(&login.file()).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("test-secret"));
        #[cfg(unix)]
        for f in [login.file(), login.dir.join("credentials.key")] {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(f).unwrap().permissions().mode() & 0o077, 0);
        }
        let mut c = [Credentials::default(), Credentials::default()];
        route.auto_reconnect = true;
        login.prepare(&route, &mut c, &tx).await.unwrap();
        assert_eq!(
            c[0].input.password.as_deref().unwrap().as_str(),
            "hop-test-secret"
        );
        assert_eq!(
            c[1].input.password.as_deref().unwrap().as_str(),
            "target-test-secret"
        );
        let mut c = [Credentials::default(), Credentials::default()];
        route.target.user = "changed".into();
        login.prepare(&route, &mut c, &tx).await.unwrap();
        assert!(c.iter().all(|c| c.input.password.is_none()));
        let other = BookmarkLogin::new(&file, "two", false, Default::default(), true);
        fs::copy(login.file(), other.file()).unwrap();
        other.prepare(&sample_route(), &mut c, &tx).await.unwrap();
        assert!(c.iter().all(|c| c.input.password.is_none()));
        let mut corrupt = bytes;
        *corrupt.last_mut().unwrap() ^= 1;
        fs::write(login.file(), &corrupt).unwrap();
        assert!(login.prepare(&route, &mut c, &tx).await.is_err());
        c[0].input.password = Some(Zeroizing::new("new".to_owned()));
        c[0].accepted_password = true;
        assert!(login.save_after_login(&route, &c, &tx).await.is_err());
        assert_eq!(read(&login.file()).unwrap(), corrupt);
    }

    #[tokio::test]
    async fn viewer_requires_fresh_auth_and_only_returns_the_pinned_target() {
        use PasswordError::*;
        use PasswordSource::Native;
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("profile.json");
        let login = BookmarkLogin::new(&file, "one", false, Default::default(), true);
        let mut route = sample_route();
        let (tx, _) = async_channel::bounded(1);
        let mut c = [Credentials::default(), Credentials::default()];
        login.prepare(&route, &mut c, &tx).await.unwrap();
        assert_eq!(
            login.view_with(&route, None, || panic!()).unwrap_err(),
            Missing
        );
        for (c, p) in c.iter_mut().zip(["hop fixture", "target fixture"]) {
            c.input.password = Some(Zeroizing::new(p.into()));
            c.accepted_password = true;
        }
        login.save(&route, &c).unwrap();
        let before = read(&login.file()).unwrap();
        assert_eq!(
            login
                .view_with(&route, None, || Err(DeviceDenied))
                .unwrap_err(),
            DeviceDenied
        );
        assert_eq!(
            login.view_with(&route, None, || Ok(())).unwrap().0.as_str(),
            "target fixture"
        );
        login.vault.change("", Some("master fixture")).unwrap();
        // change() also unlocked the session. The viewer must not use that cache.
        for attempt in [
            None,
            Some((Native, "wrong")),
            Some((PasswordSource::Legacy, "master fixture")),
        ] {
            assert_eq!(
                login.view_with(&route, attempt, || panic!()).unwrap_err(),
                MasterRequired(Native)
            );
        }
        let correct = Some((Native, "master fixture"));
        assert_eq!(
            login
                .view_password(&route, correct, "test")
                .unwrap()
                .0
                .as_str(),
            "target fixture"
        );
        route.jump_hosts[0].user = "changed".into();
        assert_eq!(
            login.view_password(&route, correct, "test").unwrap_err(),
            Missing
        );
        route.target.host_fingerprint.clear();
        assert_eq!(
            login.view_password(&route, correct, "test").unwrap_err(),
            Unavailable
        );
        assert_eq!(read(&login.file()).unwrap(), before);
    }

    #[tokio::test]
    async fn legacy_unlock_migrates_pinned_hops_without_modifying_the_source() {
        for master in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path();
            let app = Workflows::new(dir.to_owned()).app;
            let mut login = BookmarkLogin::new(
                &dir.join("profile.json"),
                "one",
                false,
                Default::default(),
                false,
            );
            login.legacy = Some(dir.to_owned());
            let mut route = sample_route();
            let mut b = serde_json::to_value(&route).unwrap();
            b["id"] = json!("one");
            b["jumpHosts"][0]["id"] = json!("hop");
            fs::write(dir.join("connections.json"), json!([b]).to_string()).unwrap();
            fs::write(dir.join("ssh_known_hosts.json"),json!({"hosts":{
                "db.test:22":route.target.host_fingerprint,"gateway.test:22":route.jump_hosts[0].host_fingerprint
            }}).to_string()).unwrap();
            let store: CredentialStore = serde_json::from_value(json!({"credentials":[
                {"connection_id":"one","password":"target-test-secret","jump_hosts":[
                    {"id":"other","password":"unrelated"},{"id":"hop","password":"hop-test-secret"}
                ],"post_connect_commands":["never run"],"auto_login_responses":["never send"]}
            ]}))
            .unwrap();
            let secret = if master {
                CredentialSecret::Password(Zeroizing::new(" test master ".into()))
            } else {
                CredentialSecret::LocalKey(encryption::load_or_create_local_key(&app).unwrap())
            };
            encryption::save_encrypted_credentials(&app, &store, &secret).unwrap();
            let file = dir.join("credentials.enc");
            let before = fs::read(&file).unwrap();
            let (tx, rx) = async_channel::bounded(1);
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            let keyring = Arc::new(keyring::Entry::new_with_credential(Box::<
                keyring::mock::MockCredential,
            >::default(
            )));
            for attempt in 0..2 {
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                if master {
                    // A fresh in-memory session on each pass models an app restart.
                    login.master = Arc::new(MasterUnlock::simulated(
                        &dir.join("default.json"),
                        keyring.clone(),
                    ));
                    if attempt == 0 {
                        login.master.set_enabled(true).unwrap();
                    }
                    assert_eq!(login.master.enabled(), Some(true));
                }
                let mut c = [Credentials::default(), Credentials::default()];
                let load = login.prepare(&route, &mut c, &tx);
                let unlock = async {
                    if master && attempt == 0 {
                        for (retry, p) in [(false, "incorrect"), (true, " test master ")] {
                            let q: login::Prompt = rx.recv().await.unwrap();
                            assert!(matches!(q.question,Question::Master(r) if r==retry));
                            #[cfg(any(target_os = "macos", target_os = "windows"))]
                            assert!(matches!(
                                keyring.get_password(),
                                Err(keyring::Error::NoEntry)
                            ));
                            q.reply.send(p.to_string()).unwrap();
                        }
                    }
                };
                let (result, _) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
                    tokio::join!(load, unlock)
                })
                .await
                .unwrap();
                result.unwrap();
                assert!(rx.is_empty());
                assert_eq!(
                    c[0].input.password.as_deref().unwrap().as_str(),
                    "hop-test-secret"
                );
                assert_eq!(
                    c[1].input.password.as_deref().unwrap().as_str(),
                    "target-test-secret"
                );
                assert!(!c[0].remember.as_ref().unwrap().load(Ordering::Acquire));
                login.save_after_login(&route, &c, &tx).await.unwrap();
                assert!(login.file().exists());
                assert_eq!(login.vault.protected(), master);
                let mut native_only = login.clone();
                native_only.legacy = None;
                let mut restored = [Credentials::default(), Credentials::default()];
                native_only
                    .prepare(&route, &mut restored, &tx)
                    .await
                    .unwrap();
                assert!(rx.is_empty());
                for i in 0..2 {
                    assert_eq!(restored[i].input.password, c[i].input.password);
                }
                login = BookmarkLogin::new(
                    &dir.join(format!("fresh-{attempt}.json")),
                    "one",
                    false,
                    login.master,
                    false,
                );
                login.legacy = Some(dir.to_owned());
            }
            let supplied = master.then_some((PasswordSource::Legacy, " test master "));
            if master {
                assert_eq!(
                    login.view_with(&route, None, || panic!()).unwrap_err(),
                    PasswordError::MasterRequired(PasswordSource::Legacy)
                );
            }
            assert_eq!(
                login
                    .view_with(&route, supplied, || Ok(()))
                    .unwrap()
                    .0
                    .as_str(),
                "target-test-secret"
            );
            let mut migrated = login.clone();
            migrated.legacy = None;
            let current = master.then_some((PasswordSource::Native, " test master "));
            assert_eq!(
                migrated
                    .view_with(&route, current, || Ok(()))
                    .unwrap()
                    .0
                    .as_str(),
                "target-test-secret"
            );
            login = BookmarkLogin::new(
                &dir.join("mismatch.json"),
                "one",
                false,
                Default::default(),
                false,
            );
            login.legacy = Some(dir.to_owned());
            route.target.host_fingerprint = format!("SHA256:{}", "y".repeat(43));
            assert!(login.view_with(&route, supplied, || panic!()).is_err());
            let mut c = [Credentials::default(), Credentials::default()];
            assert!(login.prepare(&route, &mut c, &tx).await.is_err());
            assert!(c.iter().all(|v| v.input.password.is_none()));
            assert_eq!(fs::read(file).unwrap(), before);
        }
    }
}
