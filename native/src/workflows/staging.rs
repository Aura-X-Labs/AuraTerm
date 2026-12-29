//! The service advances its sync base before the desktop applies the copy.
//! Keep a durable barrier across this gap, including crashes and other windows.
use super::*;
use crate::profile::Profile;
use services::connections::SavedConnection;
use sha2::{Digest, Sha256};

const PENDING: &str = "Apply the pending copy or keep local before staging another operation";
const CHANGED: &str = "Workspace changed since staging · Review before typing APPLY REPLACE";
const BUSY: &str = "A sync is already running";

fn fingerprint(profile: &Profile) -> String {
    let data = json!([profile.bookmarks, profile.font_size(), profile.light()]);
    format!("{:x}", Sha256::digest(data.to_string()))
}

fn public(book: &Value) -> Result<Value, String> {
    let connection: SavedConnection =
        serde_json::from_value(book.clone()).map_err(|e| e.to_string())?;
    serde_json::to_value(connection).map_err(|e| e.to_string())
}

fn route_changed(before: &Value, after: &Value) -> bool {
    ["protocol", "host", "port", "user", "authType", "jumpHosts"]
        .iter()
        .any(|key| before[*key] != after[*key])
}

fn label(book: &Value) -> String {
    book["name"]
        .as_str()
        .unwrap_or_default()
        .chars()
        .filter(|ch| {
            !ch.is_control() && !matches!(ch,'\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(80)
        .collect()
}

pub struct Staging<'a> {
    flow: &'a Workflows,
    _lock: File,
    marker: PathBuf,
}

impl Workflows {
    pub fn staging(&self) -> Result<Staging<'_>, String> {
        fs::create_dir_all(&self.root).map_err(|e| e.to_string())?;
        let mut lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.root.join("staging.lock"))
            .map_err(|e| e.to_string())?;
        lock.try_lock().map_err(|_| BUSY.to_owned())?;
        let marker = self.root.join("pending-copy");
        // Older builds could leave an advanced base without a pending marker.
        // Enrol once, under the same lock as prepare. There is no trustworthy
        // source fingerprint, so a differing copy needs explicit confirmation.
        if lock.metadata().map_err(|e| e.to_string())?.len() == 0 {
            if self
                .root
                .join("sync_base.enc")
                .try_exists()
                .map_err(|e| e.to_string())?
                && self
                    .root
                    .join("connections.json")
                    .try_exists()
                    .map_err(|e| e.to_string())?
                && !marker.try_exists().map_err(|e| e.to_string())?
            {
                Self::write_marker(&marker, "legacy")?;
            }
            lock.write_all(b"1")
                .and_then(|_| lock.sync_all())
                .map_err(|e| e.to_string())?;
        }
        Ok(Staging {
            flow: self,
            _lock: lock,
            marker,
        })
    }

    fn write_marker(path: &Path, value: &str) -> Result<(), String> {
        let dir = path.parent().ok_or("Missing staging directory")?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
        tmp.write_all(value.as_bytes()).map_err(|e| e.to_string())?;
        tmp.as_file().sync_all().map_err(|e| e.to_string())?;
        tmp.persist_noclobber(path).map_err(|e| e.to_string())?;
        Ok(())
    }
}

impl Staging<'_> {
    /// Stage exactly the settings exposed by this preview. Check the barrier
    /// before either write, also for share and import which reuse this store.
    pub fn prepare(&self, source: &Profile, path: &Path) -> Result<(), String> {
        self.check_ready()?;
        source.check_sync_source(path)?;
        let app = &self.flow.app;
        let mut settings = services::settings::get_settings(app.clone())?;
        settings.font_size = source.font_size() as _;
        settings.ui_theme_mode = if source.light() {
            services::settings::UiThemeMode::Light
        } else {
            services::settings::UiThemeMode::Dark
        };
        services::settings::save_settings(app.clone(), settings)?;
        services::stage(app, json!(source.bookmarks))
    }

    /// Expose the fields that change without putting addresses, logins,
    /// fingerprints or raw connection data in the tools transcript.
    pub fn review(
        &self,
        current: &Profile,
        tr: impl Fn(&'static str) -> &'static str,
    ) -> Result<(String, String), String> {
        if !self.marker.try_exists().map_err(|e| e.to_string())? {
            return Err("No pending copy".into());
        }
        let next = self.combined(current)?;
        let mut remaining = current
            .bookmarks
            .iter()
            .map(|b| (b["id"].as_str().unwrap_or_default(), b))
            .collect::<HashMap<_, _>>();
        let mut changes = Vec::new();
        for book in &next.bookmarks {
            match remaining.remove(book["id"].as_str().unwrap_or_default()) {
                None if book["protocol"] == "ssh"
                    && book["host"].as_str().is_some_and(|host| !host.is_empty()) =>
                {
                    changes.push(format!(
                        "+ {} · {}",
                        label(book),
                        tr("Verify SSH fingerprints")
                    ));
                }
                None => changes.push(format!("+ {}", label(book))),
                Some(old) if old != book => {
                    let before = public(old)?;
                    let after = public(book)?;
                    let mut fields = Vec::new();
                    let mut seen = std::collections::HashSet::new();
                    for key in before
                        .as_object()
                        .unwrap()
                        .keys()
                        .chain(after.as_object().unwrap().keys())
                    {
                        if before[key] == after[key] {
                            continue;
                        }
                        let field = match key.as_str() {
                            "name" => "Name",
                            "group" => "Group",
                            "pinned" => "Pinned",
                            "user" => "Account",
                            "port" => "Port",
                            "host" => "Host address",
                            "protocol" => "Protocol",
                            "jumpHosts" => "Jump hosts",
                            "authType" | "agentForwarding" => "Authentication",
                            "tunnels" => "Tunnels",
                            "order" | "pinOrder" => "Bookmark order",
                            "autoReconnect" | "reconnectType" => "Reconnect",
                            "portName"
                            | "baudRate"
                            | "dataBits"
                            | "stopBits"
                            | "parity"
                            | "flowControl"
                            | "adoptServerParams"
                            | "serialAutoReconnect" => "Serial",
                            _ => "Other metadata",
                        };
                        if seen.insert(field) {
                            fields.push(tr(field));
                        }
                    }
                    if route_changed(&before, &after) && after["protocol"] == "ssh" {
                        fields.push(tr("Verify SSH fingerprints again"));
                    }
                    let mut name = label(old);
                    if old["name"] != book["name"] {
                        name.push_str(&format!(" → {}", label(book)));
                    }
                    changes.push(format!("~ {name} · {}", fields.join(" · ")));
                }
                _ => {}
            }
        }
        for book in &current.bookmarks {
            if remaining.contains_key(book["id"].as_str().unwrap_or_default()) {
                changes.push(format!("- {}", label(book)));
            }
        }
        if current.font_size() != next.font_size() {
            changes.push(format!(
                "~ {} · {} → {} px",
                tr("Font size"),
                current.font_size(),
                next.font_size()
            ));
        }
        if current.light() != next.light() {
            let mode = |p: &Profile| tr(if p.light() { "Light" } else { "Dark" });
            changes.push(format!(
                "~ {} · {} → {}",
                tr("Theme"),
                mode(current),
                mode(&next)
            ));
        }
        if changes.is_empty() {
            changes.push(tr("No changes").to_owned());
        }
        // The tools history is bounded. Explicitly flag omitted rows.
        let mut summary = changes.join("\n");
        if summary.len() > 60_000 {
            summary.truncate(summary.floor_char_boundary(60_000));
            summary.push_str(&format!(
                "\n… {} · {}",
                tr("Partial preview"),
                changes.len()
            ));
        }
        Ok((
            summary,
            format!("{}:{}", fingerprint(current), fingerprint(&next)),
        ))
    }

    /// Keep the desktop untouched. The service may already have updated the
    /// cloud, so its advanced base must not turn rejected additions into local
    /// deletions on the next merge. With no base, the engine pulls and unions.
    pub fn keep_local(&self, current: &Profile, path: &Path) -> Result<(), String> {
        current.check_sync_source(path)?;
        if !self.marker.try_exists().map_err(|e| e.to_string())? {
            return Err("No pending copy".into());
        }
        let staged = self.staged()?;
        let archive =
            json!({"nativePreview":1,"settings":staged.settings,"connections":staged.bookmarks});
        let mut file =
            tempfile::NamedTempFile::new_in(&self.flow.root).map_err(|e| e.to_string())?;
        serde_json::to_writer(&mut file, &archive).map_err(|e| e.to_string())?;
        file.as_file().sync_all().map_err(|e| e.to_string())?;
        file.persist(self.flow.root.join("last-skipped-copy.json"))
            .map_err(|e| e.to_string())?;
        match fs::remove_file(self.flow.root.join("sync_base.enc")) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
        // Keep the staged inputs intact until the next prepare() overwrites
        // them, so a crash or I/O failure before this point is retryable.
        self.acknowledge()
    }

    fn staged(&self) -> Result<Profile, String> {
        if !self.flow.root.join("connections.json").is_file() {
            return Err("Pull or merge a copy first".into());
        }
        let s = services::settings::get_settings(self.flow.app.clone())?;
        Profile::import(
            json!({"fontSize":s.font_size,"uiThemeMode":s.ui_theme_mode}),
            services::bookmarks(&self.flow.app)?,
        )
    }

    pub fn check_ready(&self) -> Result<(), String> {
        if self.marker.try_exists().map_err(|e| e.to_string())? {
            return Err(PENDING.into());
        }
        Ok(())
    }

    /// Run under the service lock before invoking the operation. A failed
    /// request can still have changed local data (e.g. a failed upload).
    pub fn begin(&self, source: &Profile) -> Result<(), String> {
        self.check_ready()?;
        Workflows::write_marker(&self.marker, &fingerprint(source))
    }

    pub fn recover(&self, current: &Profile) -> Result<bool, String> {
        if !self.marker.try_exists().map_err(|e| e.to_string())? {
            return Ok(false);
        }
        if fs::read_to_string(&self.marker).map_err(|e| e.to_string())? == "legacy" {
            return self.finish(current);
        }
        Ok(true)
    }

    fn combined(&self, source: &Profile) -> Result<Profile, String> {
        let mut staged = self.staged()?;
        let mut next = source.clone();
        let local: HashMap<_, _> = source
            .bookmarks
            .iter()
            .filter_map(|b| Some((b["id"].as_str()?, b)))
            .collect();
        let mut ids = std::collections::HashSet::new();
        next.bookmarks.clear();
        for mut book in std::mem::take(&mut staged.bookmarks) {
            let id = book["id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or("Invalid bookmarks")?;
            if !ids.insert(id.to_owned()) {
                return Err("Invalid bookmarks".into());
            }
            if let Some(&old) = local.get(id) {
                // Service serialization omits native-only fields such as verified pins.
                // Retain them only for an unchanged public route.
                let before = public(old)?;
                if before == book {
                    book = old.clone();
                } else if !route_changed(&before, &book) {
                    // A rename or move cannot establish trust. Reattach only
                    // pins already verified locally on exactly this route.
                    if let Some(pin) = old.get("hostFingerprint") {
                        book["hostFingerprint"] = pin.clone();
                    }
                    if let Some(hops) = book["jumpHosts"].as_array_mut() {
                        for (i, hop) in hops.iter_mut().enumerate() {
                            if let Some(pin) = old["jumpHosts"][i].get("hostFingerprint") {
                                hop["hostFingerprint"] = pin.clone();
                            }
                        }
                    }
                }
                if old["skipLegacyLogin"] == true {
                    book["skipLegacyLogin"] = json!(true);
                }
            }
            next.bookmarks.push(book);
        }
        if source.font_size() != staged.font_size() {
            next.settings["fontSize"] = staged.settings["fontSize"].clone();
        }
        if source.light() != staged.light() {
            next.settings["uiThemeMode"] = staged.settings["uiThemeMode"].clone();
        }
        Ok(next)
    }

    /// If the service did not change the staged input, no user decision is needed.
    pub fn finish(&self, source: &Profile) -> Result<bool, String> {
        if fingerprint(&self.combined(source)?) == fingerprint(source) {
            self.acknowledge()?;
            return Ok(false);
        }
        Ok(true)
    }

    pub fn apply(&self, current: &Profile, path: &Path, replace: bool) -> Result<Profile, String> {
        current.check_sync_source(path)?;
        let before = fs::read_to_string(&self.marker).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "No pending copy".to_owned()
            } else {
                e.to_string()
            }
        })?;
        let next = self.combined(current)?;
        if !replace && before != fingerprint(current) && fingerprint(&next) != fingerprint(current)
        {
            return Err(CHANGED.into());
        }
        next.save_staged(path, current)?;
        Ok(next)
    }

    // Called only after the caller also installed the persisted profile in memory.
    pub fn acknowledge(&self) -> Result<(), String> {
        fs::remove_file(&self.marker).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn source() -> Profile {
        Profile::import(
            json!({"fontSize":15,"uiThemeMode":"dark"}),
            json!([{"id":"a","name":"A","createdAt":1,"hostFingerprint":"local"}]),
        )
        .unwrap()
    }
    fn stage_ab(flow: &Workflows) {
        services::stage(
            &flow.app,
            json!([{"id":"a","name":"A","createdAt":1},
            {"id":"b","name":"B","createdAt":2}]),
        )
        .unwrap();
    }

    #[test]
    fn pending_survives_restart_and_blocks_second_merge_until_saved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        let root = dir.path().join("services");
        let original = source();
        original.save_copy(&path).unwrap();
        {
            let flow = Workflows::new(root.clone());
            let stage = flow.staging().unwrap();
            stage.begin(&original).unwrap();
            stage_ab(&flow);
            assert!(stage.finish(&original).unwrap());
            assert!(flow.staging().is_err());
        }
        let flow = Workflows::new(root);
        let stage = flow.staging().unwrap();
        assert_eq!(stage.begin(&original).unwrap_err(), PENDING);
        assert!(stage.apply(&original, dir.path(), false).is_err());
        assert!(stage.check_ready().is_err());
        let mut edited = original.clone();
        edited.bookmarks[0]["name"] = json!("edited");
        edited.save_copy(&path).unwrap();
        assert_eq!(stage.apply(&edited, &path, false).err().unwrap(), CHANGED);
        edited.bookmarks = original.bookmarks.clone();
        edited.save_copy(&path).unwrap();
        assert_eq!(stage.review(&original, |s| s).unwrap().0, "+ B");
        let applied = stage.apply(&original, &path, false).unwrap();
        assert_eq!(applied.bookmarks[0]["hostFingerprint"], "local");
        stage.acknowledge().unwrap();
        let reloaded = Profile::load(&path).unwrap();
        assert_eq!(reloaded.bookmarks[1]["id"], "b");
        assert!(stage.prepare(&original, &path).is_err());
        stage.prepare(&reloaded, &path).unwrap();
        stage.begin(&reloaded).unwrap();
        assert!(!stage.finish(&reloaded).unwrap());
        stage.check_ready().unwrap();
    }

    #[test]
    fn upgrade_protects_a_legacy_copy_once_without_assuming_it_is_current() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profile.json");
        let flow = Workflows::new(dir.path().join("profile.services"));
        let original = source();
        original.save_copy(&path).unwrap();
        stage_ab(&flow);
        fs::write(flow.root.join("sync_base.enc"), b"present").unwrap();
        let stage = flow.staging().unwrap();
        assert!(stage.recover(&original).unwrap());
        assert_eq!(stage.prepare(&original, &path).unwrap_err(), PENDING);
        assert_eq!(stage.apply(&original, &path, false).err().unwrap(), CHANGED);
        let applied = stage.apply(&original, &path, true).unwrap();
        assert_eq!(applied.bookmarks[1]["id"], "b");
        stage.acknowledge().unwrap();
        drop(stage);
        flow.staging().unwrap().check_ready().unwrap();
    }

    #[test]
    fn second_stage_cannot_touch_pending_data_and_apply_preserves_unrelated_preferences() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profile.json");
        let flow = Workflows::new(dir.path().join("profile.services"));
        let mut current = source();
        current.settings["shellPath"] = json!("saved");
        current.settings["workspaceState"] = json!({"tabs":["saved"]});
        fs::write(
            &path,
            json!({"nativePreview":1,"settings":current.settings,"connections":current.bookmarks})
                .to_string(),
        )
        .unwrap();
        current.settings["workspaceState"] = json!({"tabs":["draft"]});
        current.settings["shellPath"] = json!("draft");
        let stage = flow.staging().unwrap();
        stage.prepare(&current, &path).unwrap();
        stage.begin(&current).unwrap();
        stage_ab(&flow);
        assert_eq!(stage.prepare(&current, &path).unwrap_err(), PENDING);
        assert_eq!(services::bookmarks(&flow.app).unwrap()[1]["id"], "b");
        let next = stage.apply(&current, &path, false).unwrap();
        assert_eq!(next.settings["shellPath"], "draft");
        let saved = Profile::load(&path).unwrap();
        assert_eq!(saved.settings["shellPath"], "saved");
        assert_eq!(saved.settings["workspaceState"]["tabs"][0], "saved");
        assert_eq!(saved.bookmarks.len(), 2);
    }

    #[test]
    fn rename_preserves_verified_pins_and_changed_route_drops_them_without_leaking_details() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        let flow = Workflows::new(dir.path().join("services"));
        let mut current = source();
        current.bookmarks[0]["skipLegacyLogin"] = json!(true);
        current.bookmarks[0]["host"] = json!("private-target");
        current.bookmarks[0]["jumpHosts"] = json!([{
            "id":"hop", "host":"private-jump", "user":"private-login", "hostFingerprint":"verified"
        }]);
        current.save_copy(&path).unwrap();
        let stage = flow.staging().unwrap();
        stage.prepare(&current, &path).unwrap();
        stage.begin(&current).unwrap();
        let mut books = current.bookmarks.clone();
        books[0]["name"] = json!("B\n");
        books[0]["hostFingerprint"] = json!("foreign");
        services::stage(&flow.app, json!(&books)).unwrap();
        let (summary, token) = stage.review(&current, |s| s).unwrap();
        assert_eq!(summary, "~ A → B · Name");
        let renamed = stage.combined(&current).unwrap();
        assert_eq!(renamed.bookmarks[0]["hostFingerprint"], "local");
        assert_eq!(
            renamed.bookmarks[0]["jumpHosts"][0]["hostFingerprint"],
            "verified"
        );
        books[0]["jumpHosts"][0]["host"] = json!("private-jump-2");
        services::stage(&flow.app, json!(&books)).unwrap();
        let (summary, new_token) = stage.review(&current, |s| s).unwrap();
        assert_ne!(token, new_token);
        assert!(
            summary.contains("Jump hosts") && summary.contains("Verify SSH fingerprints again")
        );
        assert!(
            !summary.contains("private")
                && !summary.contains("verified")
                && !summary.contains("foreign")
        );
        let changed = stage.apply(&current, &path, false).unwrap();
        assert!(changed.bookmarks[0]["hostFingerprint"].is_null());
        assert!(changed.bookmarks[0]["jumpHosts"][0]["hostFingerprint"].is_null());
        assert_eq!(changed.bookmarks[0]["skipLegacyLogin"], true);
    }

    #[test]
    fn keep_local_archives_resets_advanced_base_and_does_not_change_the_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        let root = dir.path().join("services");
        let current = source();
        current.save_copy(&path).unwrap();
        let before = fs::read(&path).unwrap();
        {
            let flow = Workflows::new(root.clone());
            let stage = flow.staging().unwrap();
            stage.prepare(&current, &path).unwrap();
            stage.begin(&current).unwrap();
            stage_ab(&flow);
            let mut settings = services::settings::get_settings(flow.app.clone()).unwrap();
            settings.font_size = 22;
            settings.ui_theme_mode = services::settings::UiThemeMode::Light;
            services::settings::save_settings(flow.app.clone(), settings).unwrap();
            let (summary, _) = stage.review(&current, |s| s).unwrap();
            assert!(summary.contains("15 → 22 px") && summary.contains("Dark → Light"));
            let base = root.join("sync_base.enc");
            fs::create_dir(&base).unwrap();
            assert!(stage.keep_local(&current, &path).is_err());
            assert_eq!(stage.check_ready().unwrap_err(), PENDING);
            fs::remove_dir(&base).unwrap();
            fs::write(&base, b"advanced").unwrap();
            stage.keep_local(&current, &path).unwrap();
            assert_eq!(fs::read(&path).unwrap(), before);
            assert!(!base.exists());
            let archived = Profile::load(&root.join("last-skipped-copy.json")).unwrap();
            assert_eq!(archived.bookmarks.len(), 2);
            assert!(archived.bookmarks[0]["hostFingerprint"].is_null());
        }
        let flow = Workflows::new(root);
        let stage = flow.staging().unwrap();
        assert!(!stage.recover(&current).unwrap());
        stage.prepare(&current, &path).unwrap();
        assert_eq!(
            services::bookmarks(&flow.app)
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(stage.staged().unwrap().font_size(), 15.);
    }

    #[test]
    fn migration_report_is_local_and_survives_review_import_and_independent_saves() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        let root = dir.path().join("services");
        let report = json!({"bookmarks":1,"offline":2,"skipped":3});
        let mut current = source();
        current.settings["nativeMigration"] = report.clone();
        let tabs = crate::workspace::Workspace::new(json!({"id":"p"}));
        current.save(&path, &tabs).unwrap();
        let mut concurrent = Profile::load(&path).unwrap();
        concurrent.settings["quickButtons"] = json!([]);
        concurrent.save_input_bar(&path).unwrap();
        let flow = Workflows::new(root.clone());
        let stage = flow.staging().unwrap();
        stage.prepare(&current, &path).unwrap();
        for file in ["settings.json", "connections.json"] {
            assert!(
                !fs::read_to_string(root.join(file))
                    .unwrap()
                    .contains("nativeMigration")
            );
        }
        stage.begin(&current).unwrap();
        stage_ab(&flow);
        let next = stage.apply(&current, &path, false).unwrap();
        stage.acknowledge().unwrap();
        assert_eq!(next.settings["nativeMigration"], report);
        assert_eq!(
            Profile::load(&path).unwrap().settings["nativeMigration"],
            report
        );
        stage.prepare(&next, &path).unwrap();
        stage.begin(&next).unwrap();
        services::stage(&flow.app, json!([])).unwrap();
        stage.keep_local(&next, &path).unwrap();
        assert!(
            !fs::read_to_string(root.join("last-skipped-copy.json"))
                .unwrap()
                .contains("nativeMigration")
        );
        let mut imported =
            Profile::import(json!({"nativeMigration":{"bookmarks":1234}}), json!([])).unwrap();
        imported.observe_import_target(&path).unwrap();
        imported.save(&path, &tabs).unwrap();
        assert_eq!(
            Profile::load(&path).unwrap().settings["nativeMigration"],
            report
        );
    }
}
