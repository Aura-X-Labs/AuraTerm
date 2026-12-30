//! Protect the per-workspace device key. Password changes replace one file,
//! never rewriting individual connections or the legacy credential store.
use super::bookmark::{WRITE, read};
use super::{MasterUnlock, Question, login};
use auraterm_services::{encryption as crypto, util::write_private_atomic};
use crypto::CredentialStore;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};
use zeroize::Zeroizing;
type Key = Zeroizing<[u8; 32]>;
#[derive(Clone)]
pub struct Vault {
    dir: PathBuf,
    master: Arc<MasterUnlock>,
}
impl Vault {
    pub fn new(profile: &Path, master: Arc<MasterUnlock>) -> Self {
        Self {
            dir: profile.with_added_extension("ssh"),
            master,
        }
    }
    fn file(&self) -> PathBuf {
        self.dir.join("credentials.key")
    }
    pub fn protected(&self) -> bool {
        self.file().metadata().is_ok_and(|m| m.len() != 32)
    }
    pub(super) fn needs_unlock(&self) -> bool {
        self.protected() && self.master.session_password().is_none()
    }
    fn key(&self, password: &str, create: bool) -> Result<Key, String> {
        let file = self.file();
        if create && !file.try_exists().map_err(|e| e.to_string())? {
            return crypto::load_or_create_key_file(file);
        }
        let raw = Zeroizing::new(read(&file).map_err(|_| "Could not read the device key")?);
        Self::decode_key(raw, password)
    }
    // The caller holds WRITE. Never downgrade master-protected credentials or
    // replace the key of an existing vault whose key file has gone missing.
    pub(super) fn migration_key(
        &self,
        legacy: Option<&str>,
        current: Option<&str>,
    ) -> Result<Key, String> {
        let file = self.file();
        if !file
            .try_exists()
            .map_err(|_| "Cannot read native credentials")?
        {
            use std::io::Write;
            let create_error = "Cannot create native vault";
            fs::create_dir_all(&self.dir).map_err(|_| create_error)?;
            for entry in fs::read_dir(&self.dir).map_err(|_| "Cannot read native credentials")? {
                let path = entry.map_err(|_| "Cannot read native credentials")?.path();
                if path.extension().is_some_and(|s| s == "enc") {
                    return Err("Cannot read native credentials".into());
                }
            }
            let key = crypto::generate_device_key();
            let mut temp = tempfile::NamedTempFile::new_in(&self.dir).map_err(|_| create_error)?;
            if let Some(password) = legacy {
                if password.chars().count() < 8 {
                    return Err("Set a native master password before migrating".into());
                }
                let wrapped = crypto::encrypt_credentials_envelope(&key[..], password)?;
                temp.write_all(&wrapped).map_err(|_| create_error)?;
            } else {
                temp.write_all(&key[..]).map_err(|_| create_error)?;
            }
            temp.as_file().sync_all().map_err(|_| create_error)?;
            temp.persist_noclobber(file).map_err(|_| create_error)?;
            if let Some(password) = legacy {
                // Only the newly initialized vault shares the verified source password.
                // Keep it for this session without opting in to OS credential storage.
                self.master.verified(password, false)?;
            }
            return Ok(key);
        }
        if legacy.is_some() && !self.protected() {
            return Err("Set a native master password before migrating".into());
        }
        match current {
            Some(password) => self.key(password, false),
            None => self
                .cached_key(false)
                .map_err(|_| "Unlock the native vault before migrating".into()),
        }
    }
    pub(super) fn view_key(
        &self,
        password: Option<&str>,
        authenticate: impl FnOnce() -> Result<(), super::PasswordError>,
    ) -> Result<Key, super::PasswordError> {
        use super::{PasswordError::*, PasswordSource};
        let raw = Zeroizing::new(read(&self.file()).map_err(|_| Unavailable)?);
        if raw.len() == 32 {
            authenticate()?;
            Self::decode_key(raw, "").map_err(|_| Unavailable)
        } else {
            Self::decode_key(raw, password.unwrap_or_default())
                .map_err(|_| MasterRequired(PasswordSource::Native))
        }
    }
    fn decode_key(raw: Zeroizing<Vec<u8>>, password: &str) -> Result<Key, String> {
        let key = if raw.len() == 32 {
            raw
        } else {
            if password.is_empty() {
                return Err("Enter your current master password".into());
            }
            Zeroizing::new(
                crypto::decrypt_credentials_envelope(&raw, password)
                    .map_err(|_| "Could not unlock credentials")?,
            )
        };
        Ok(Zeroizing::new(
            key.as_slice()
                .try_into()
                .map_err(|_| "Invalid device key")?,
        ))
    }
    pub(super) fn cached_key(&self, create: bool) -> Result<Key, ()> {
        self.key(
            self.master
                .session_password()
                .as_deref()
                .map_or("", String::as_str),
            create,
        )
        .map_err(|_| ())
    }
    pub(super) async fn unlock(&self, host: &super::Host, tx: &login::Sender) -> Result<(), ()> {
        if !self.protected() {
            return Ok(());
        }
        if let Some(p) = self.master.candidate()
            && self.key(&p, false).is_ok()
        {
            self.master.verified(&p, false).map_err(|_| ())?;
            return Ok(());
        }
        for retry in [false, true] {
            let p = Zeroizing::new(
                login::ask(tx, host, Question::NativeMaster(retry))
                    .await
                    .map_err(|_| ())?,
            );
            if p.is_empty() {
                return Err(());
            }
            if self.key(&p, false).is_ok() {
                self.master.verified(&p, true).map_err(|_| ())?;
                return Ok(());
            }
        }
        Err(())
    }
    pub fn change(&self, current: &str, next: Option<&str>) -> Result<(), String> {
        let _guard = WRITE.lock().map_err(|_| "Credential store busy")?;
        if next.is_some_and(|s| s.chars().count() < 8) {
            return Err("Use at least 8 characters".into());
        }
        if next.is_none() && !self.protected() {
            return Err("No master password set".into());
        }
        let key = self.key(current, true)?;
        if let Some(next) = next {
            let wrapped = crypto::encrypt_credentials_envelope(&key[..], next)?;
            write_private_atomic(&self.file(), &wrapped)?;
            self.master.verified(next, true)?;
        } else {
            if self.master.enabled() == Some(true) {
                self.master.set_enabled(false)?;
            }
            write_private_atomic(&self.file(), &key[..])?;
            self.master.lock();
        }
        Ok(())
    }
    pub fn backup(
        &self,
        path: &Path,
        current: &str,
        password: &str,
        restore: bool,
    ) -> Result<(), String> {
        use std::collections::BTreeMap;
        use std::io::Write;
        if password.chars().count() < 8 {
            return Err("Use at least 8 characters".into());
        }
        let _guard = WRITE.lock().map_err(|_| "Credential store busy")?;
        let filename = |s: &str| {
            s.strip_suffix(".enc")
                .is_some_and(|hash| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
        };
        let err = |e: std::io::Error| e.to_string();
        if restore {
            let blob = read(path).map_err(|_| "Cannot read backup")?;
            let plain = Zeroizing::new(
                crypto::decrypt_credentials_envelope(&blob, password)
                    .map_err(|_| "Cannot unlock backup")?,
            );
            let entries: BTreeMap<String, CredentialStore> =
                serde_json::from_slice(&plain).map_err(|_| "Invalid backup")?;
            if entries.is_empty() || !entries.keys().all(|s| filename(s)) {
                return Err("Invalid backup".into());
            }
            let key = self.key(current, true)?;
            for (name, entry) in entries {
                let mut restored = entry.clone();
                let dest = self.dir.join(name);
                if dest.try_exists().map_err(err)? {
                    let original = Zeroizing::new(crypto::decrypt_data(
                        &read(&dest).map_err(|_| "Cannot read credentials")?,
                        &key,
                    )?);
                    let mut local: CredentialStore =
                        serde_json::from_slice(&original).map_err(|_| "Invalid credential data")?;
                    restored.credentials.retain(|v| {
                        !local
                            .credentials
                            .iter()
                            .any(|l| l.connection_id == v.connection_id)
                    });
                    restored.credentials.append(&mut local.credentials);
                }
                let data =
                    Zeroizing::new(serde_json::to_vec(&restored).map_err(|e| e.to_string())?);
                write_private_atomic(&dest, &crypto::encrypt_data(&data, &key)?)?;
            }
        } else {
            let key = self.key(current, false)?;
            let mut items = BTreeMap::new();
            for file in fs::read_dir(&self.dir).map_err(err)? {
                let file = file.map_err(err)?;
                let name = file.file_name().to_string_lossy().to_string();
                if !filename(&name) {
                    continue;
                }
                let bytes = Zeroizing::new(crypto::decrypt_data(
                    &read(&file.path()).map_err(|_| "Cannot read credentials")?,
                    &key,
                )?);
                let store: CredentialStore =
                    serde_json::from_slice(&bytes).map_err(|_| "Invalid credential data")?;
                items.insert(name, store);
            }
            if items.is_empty() {
                return Err("No saved passwords".into());
            }
            let plain = Zeroizing::new(serde_json::to_vec(&items).map_err(|e| e.to_string())?);
            let blob = crypto::encrypt_credentials_envelope(&plain, password)?;
            if blob.len() > 8 * 1024 * 1024 {
                return Err("Backup exceeds 8 MiB".into());
            }
            fs::File::create_new(path)
                .and_then(|mut f| f.write_all(&blob))
                .map_err(err)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changing_protection_and_restoring_preserve_credentials() {
        let tmp = tempfile::tempdir().unwrap();
        let master = Arc::new(MasterUnlock::default());
        let vault = Vault::new(&tmp.path().join("one"), master.clone());
        let key = vault.cached_key(true).unwrap();
        let name = format!("{}.enc", "a".repeat(64));
        let data = br#"{"credentials":[{"connection_id":"demo","password":"private fixture"}]}"#;
        write_private_atomic(
            &vault.dir.join(&name),
            &crypto::encrypt_data(data, &key).unwrap(),
        )
        .unwrap();
        vault.change("", Some("test-only")).unwrap();
        assert!(vault.protected());
        assert!(vault.change("incorrect", None).is_err());
        assert_eq!(&*key, &*vault.cached_key(false).unwrap());
        master.lock();
        assert!(vault.cached_key(false).is_err());
        vault.change("test-only", Some("new-password")).unwrap();
        let backup = tmp.path().join("backup");
        vault
            .backup(&backup, "new-password", "backup-secret", false)
            .unwrap();
        assert!(!String::from_utf8_lossy(&fs::read(&backup).unwrap()).contains("private fixture"));
        let other = Vault::new(&tmp.path().join("two"), Default::default());
        assert!(other.backup(&backup, "", "incorrect", true).is_err());
        assert!(!other.dir.exists());
        other.backup(&backup, "", "backup-secret", true).unwrap();
        let plain = crypto::decrypt_data(
            &fs::read(other.dir.join(name)).unwrap(),
            &other.cached_key(false).unwrap(),
        )
        .unwrap();
        assert!(String::from_utf8_lossy(&plain).contains("private fixture"));
        vault.change("new-password", None).unwrap();
        assert!(!vault.protected());
        assert_eq!(&*key, &*vault.cached_key(false).unwrap());
    }
}
