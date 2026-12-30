//! Rebind only password fields to the native bookmark ID, pinned route and hop.
//! Repeating migration fills gaps, never replacing a native login.
use super::*;
use serde_json::Value;

#[derive(Default)]
pub struct MigrationReport {
    pub migrated: usize,
    pub unchanged: usize,
    pub failed: usize,
}

impl BookmarkLogin {
    pub(super) fn legacy_record<'a>(
        &self,
        store: &'a CredentialStore,
    ) -> Result<Option<&'a StoredCredential>> {
        let mut entries = store
            .credentials
            .iter()
            .filter(|c| c.connection_id == self.id);
        let entry = entries.next();
        if entries.next().is_some() {
            return Err(());
        }
        Ok(entry)
    }

    fn passwords(
        &self,
        route: &Route,
        source: &Value,
        record: &StoredCredential,
    ) -> Result<Vec<StoredCredential>> {
        let mut passwords = vec![];
        for (i, host) in route.hosts().enumerate() {
            if !matches!(host.auth_type, Auth::Password | Auth::KeyPassword) {
                continue;
            }
            let password = if i == route.jump_hosts.len() {
                &record.password
            } else {
                let id = source["jumpHosts"][i]["id"].as_str().ok_or(())?;
                let mut hops = record.jump_hosts.iter().filter(|h| h.id == id);
                let Some(hop) = hops.next() else { continue };
                if hops.next().is_some() {
                    return Err(());
                }
                &hop.password
            };
            if let Some(password) = password.as_ref().filter(|p| !p.is_empty()) {
                passwords.push(password_entry(binding(&self.id, route, i), password));
            }
        }
        Ok(passwords)
    }

    // The caller holds WRITE across the read/merge/atomic replacement.
    fn merge_passwords(&self, passwords: Vec<StoredCredential>, key: &[u8; 32]) -> Result<bool> {
        let mut store = if self.file().try_exists().map_err(|_| ())? {
            self.local_with_key(key)?
        } else {
            CredentialStore {
                credentials: vec![],
            }
        };
        let before = store.credentials.len();
        for password in passwords {
            if !store
                .credentials
                .iter()
                .any(|c| c.connection_id == password.connection_id)
            {
                store.credentials.push(password);
            }
        }
        if store.credentials.len() == before {
            return Ok(false);
        }
        self.write_store(&store, key)?;
        Ok(true)
    }

    pub(super) fn migrate_one(
        &self,
        route: &Route,
        source: &Value,
        record: &StoredCredential,
        legacy: Option<&str>,
    ) -> Result<bool> {
        let passwords = self.passwords(route, source, record)?;
        if passwords.is_empty() {
            return Ok(false);
        }
        let _guard = WRITE.lock().map_err(|_| ())?;
        let key = self.vault.migration_key(legacy, None).map_err(|_| ())?;
        self.merge_passwords(passwords, &key)
    }

    pub fn has_legacy_passwords() -> bool {
        startup::legacy_dir().is_some_and(|dir| dir.join("credentials.enc").is_file())
    }

    /// Only the default workspace can inherit credentials from this distribution.
    pub fn migrate_passwords(
        legacy: &str,
        current: &str,
    ) -> std::result::Result<MigrationReport, String> {
        let profile = crate::profile::default_path().ok_or("No legacy settings")?;
        let dir = startup::legacy_dir().ok_or("No legacy settings")?;
        Self::migrate_from(&profile, &dir, legacy, current)
    }

    fn migrate_from(
        profile: &Path,
        dir: &Path,
        legacy: &str,
        current: &str,
    ) -> std::result::Result<MigrationReport, String> {
        let bookmarks = crate::profile::Profile::load(profile)?.bookmarks;
        let list = legacy_json(dir, "connections.json").map_err(|_| "No legacy settings")?;
        let known = legacy_json(dir, "ssh_known_hosts.json")
            .map_err(|_| "Check the saved SSH host and fingerprint")?;
        let bytes = read(&dir.join("credentials.enc")).map_err(|_| "No legacy passwords found")?;
        let protected = encryption::requires_master_password(&bytes)
            .map_err(|_| "Cannot read legacy credentials")?;
        let secret = if protected {
            if legacy.is_empty() {
                return Err("Enter the legacy master password".into());
            }
            CredentialSecret::Password(Zeroizing::new(legacy.to_owned()))
        } else {
            CredentialSecret::LocalKey(
                device_key(dir).map_err(|_| "Cannot read legacy credentials")?,
            )
        };
        let (store, _) = encryption::decode_store(&bytes, &secret)
            .map_err(|_| "Could not unlock legacy credentials")?;
        let mut report = MigrationReport::default();
        let mut pending = vec![];
        for b in &bookmarks {
            if b["protocol"].as_str().unwrap_or("ssh") != "ssh" {
                continue;
            }
            let id = b["id"].as_str().unwrap_or_default();
            let login = Self::new(profile, id, false, Default::default(), false);
            let matched = || -> Result<Vec<StoredCredential>> {
                if id.trim().is_empty()
                    || b["skipLegacyLogin"] == true
                    || bookmarks.iter().filter(|v| v["id"] == id).count() != 1
                {
                    return Err(());
                }
                let route = Route::from_config(b.get("sshConfig").unwrap_or(b)).map_err(|_| ())?;
                let source = login.match_source(&route, &list, &known)?.ok_or(())?;
                let record = login.legacy_record(&store)?.ok_or(())?;
                login.passwords(&route, &source, record)
            };
            match matched() {
                Ok(passwords) if !passwords.is_empty() => pending.push((login, passwords)),
                _ => report.unchanged += 1,
            }
        }
        if let Some((first, _)) = pending.first() {
            let _guard = WRITE.lock().map_err(|_| "Credential store busy")?;
            let key = first
                .vault
                .migration_key(protected.then_some(legacy), Some(current))?;
            for (login, passwords) in pending {
                match login.merge_passwords(passwords, &key) {
                    Ok(true) => report.migrated += 1,
                    Ok(false) => report.unchanged += 1,
                    Err(()) => report.failed += 1,
                }
            }
        }
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflows::Workflows;
    use serde_json::json;

    #[tokio::test]
    async fn bulk_migration_preserves_native_logins_and_works_without_the_old_store() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("legacy");
        fs::create_dir(&dir).unwrap();
        let profile = temp.path().join("workspace.json");
        let pin = format!("SHA256:{}", "a".repeat(43));
        let mut rows = vec![];
        let mut records = vec![];
        for id in ["one", "two", "forgotten", "changed", "corrupt"] {
            rows.push(
                json!({"id":id,"protocol":"ssh","user":"dev","host":"db.test","hostFingerprint":pin,
                "jumpHosts":[{"id":"hop","host":"proxy.test","user":"ssh","hostFingerprint":pin}]}),
            );
            records.push(json!({"connection_id":id,"password":"old target","private_key":"do not copy",
                "jump_hosts":[{"id":"hop","password":"old hop"}],"post_connect_commands":["do not copy"]}));
        }
        fs::write(dir.join("connections.json"), json!(rows).to_string()).unwrap();
        fs::write(
            dir.join("ssh_known_hosts.json"),
            json!({"hosts":{"db.test:22":pin,"proxy.test:22":pin}}).to_string(),
        )
        .unwrap();
        rows[2]["skipLegacyLogin"] = json!(true);
        rows[3]["jumpHosts"][0]["user"] = json!("other");
        fs::write(
            &profile,
            json!({"nativePreview":1,"settings":{},"connections":rows}).to_string(),
        )
        .unwrap();
        let store: CredentialStore =
            serde_json::from_value(json!({"credentials":records})).unwrap();
        let app = Workflows::new(dir.clone()).app;
        let secret = CredentialSecret::Password(Zeroizing::new("old master".into()));
        encryption::save_encrypted_credentials(&app, &store, &secret).unwrap();
        let original = read(&dir.join("credentials.enc")).unwrap();
        let login = |id| BookmarkLogin::new(&profile, id, false, Default::default(), false);
        let one = login("one");
        let route = Route::from_config(&rows[0]).unwrap();
        let migrate = |old, new| BookmarkLogin::migrate_from(&profile, &dir, old, new);
        assert!(migrate("wrong", "").is_err());
        assert!(!one.dir.exists());
        let key = one.vault.cached_key(true).unwrap();
        one.write_store(
            &CredentialStore {
                credentials: vec![password_entry(binding("one", &route, 1), "new target")],
            },
            &key,
        )
        .unwrap();
        let before = read(&one.file()).unwrap();
        assert!(migrate("old master", "").is_err());
        one.vault.change("", Some("new master")).unwrap();
        assert!(migrate("old master", "wrong").is_err());
        assert_eq!(read(&one.file()).unwrap(), before);
        fs::write(login("corrupt").file(), b"corrupt").unwrap();
        let report = migrate("old master", "new master").unwrap();
        assert_eq!(
            (report.migrated, report.unchanged, report.failed),
            (2, 2, 1)
        );
        let after = read(&one.file()).unwrap();
        assert!(!String::from_utf8_lossy(&after).contains("old hop"));
        let again = migrate("old master", "new master").unwrap();
        assert_eq!((again.migrated, again.unchanged, again.failed), (0, 4, 1));
        assert_eq!(read(&one.file()).unwrap(), after);
        assert_eq!(read(&login("corrupt").file()).unwrap(), b"corrupt");
        assert!(!login("changed").file().exists() && !login("forgotten").file().exists());
        assert_eq!(read(&dir.join("credentials.enc")).unwrap(), original);
        fs::rename(&dir, temp.path().join("offline")).unwrap();
        let (tx, rx) = async_channel::bounded(1);
        let mut c = [Credentials::default(), Credentials::default()];
        one.prepare(&route, &mut c, &tx).await.unwrap();
        assert!(rx.is_empty());
        assert_eq!(c[0].input.password.as_deref().unwrap().as_str(), "old hop");
        assert_eq!(
            c[1].input.password.as_deref().unwrap().as_str(),
            "new target"
        );
        let two = login("two");
        let saved = two.local_with_key(&key).unwrap();
        assert_eq!(saved.credentials.len(), 2);
        assert!(
            saved
                .credentials
                .iter()
                .all(|v| v.private_key.is_none() && v.post_connect_commands.is_empty())
        );
        assert_eq!(
            two.view_password(
                &route,
                Some((PasswordSource::Native, "new master")),
                "fixture"
            )
            .unwrap()
            .0
            .as_str(),
            "old target"
        );
    }
}
