//! The service advances its sync base before the desktop applies the copy.
//! Keep a durable barrier across this gap, including crashes and other windows.
use super::*;
use crate::profile::Profile;
use services::connections::SavedConnection;
use sha2::{Digest, Sha256};

const PENDING: &str = "Apply the pending copy before staging another operation";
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
    /// Prevent a stale second window from replacing a copy applied elsewhere.
    fn check_disk(&self, source: &Profile, path: &Path) -> Result<(), String> {
        let on_disk = if path.try_exists().map_err(|e| e.to_string())? {
            Profile::load(path)?.bookmarks
        } else {
            vec![]
        };
        if on_disk != source.bookmarks {
            return Err("Bookmarks changed on disk · Reopen the workspace".into());
        }
        Ok(())
    }

    /// Stage exactly the settings exposed by this preview. Check the barrier
    /// before either write, also for share and import which reuse this store.
    pub fn prepare(&self, source: &Profile, path: &Path) -> Result<(), String> {
        self.check_ready()?;
        self.check_disk(source, path)?;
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

    /// Preview names only. Never send bookmark records or authentication data
    /// into the general-purpose tools transcript.
    pub fn preview(&self, current: &Profile) -> Result<String, String> {
        if !self.marker.try_exists().map_err(|e| e.to_string())? {
            return Err("No pending copy".into());
        }
        let next = self.combined(current)?;
        let old = current
            .bookmarks
            .iter()
            .map(|b| (b["id"].as_str().unwrap_or_default(), b))
            .collect::<HashMap<_, _>>();
        let mut remaining = old;
        let mut changes = Vec::new();
        let label = |b: &Value| {
            b["name"]
                .as_str()
                .unwrap_or_default()
                .chars()
                .filter(|ch| !ch.is_control())
                .take(80)
                .collect::<String>()
        };
        for book in &next.bookmarks {
            match remaining.remove(book["id"].as_str().unwrap_or_default()) {
                None => changes.push(format!("+ {}", label(book))),
                Some(previous) if previous != book => changes.push(format!("~ {}", label(book))),
                _ => {}
            }
        }
        for book in remaining.values() {
            changes.push(format!("- {}", label(book)));
        }
        if current.light() != next.light() || current.font_size() != next.font_size() {
            changes.push(format!(
                "~ {} px · {}",
                next.font_size(),
                next.settings["uiThemeMode"]
            ));
        }
        Ok(changes.join("\n"))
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
                if public(old)? == book {
                    book = old.clone();
                } else if old["skipLegacyLogin"] == true {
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
        self.check_disk(current, path)?;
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
        next.save_copy(path)?;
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
        original.save_copy(&path).unwrap();
        assert_eq!(stage.preview(&original).unwrap(), "+ B");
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
}
