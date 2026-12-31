//! Optimistic writes with a per-workspace advisory lock. An instance only
//! advances the baseline of values that it actually wrote. Copying the latest
//! disk document into the baseline would let a still-stale UI undo it later.
use super::*;
use std::sync::{Arc, Mutex};

const CHANGED: &str = "Workspace changed on disk · Reopen before saving";
const BUSY: &str = "Workspace is being saved · Try again";

#[derive(Default)]
pub(super) struct Baseline(Mutex<Option<Arc<Revision>>>);

struct Revision {
    path: PathBuf,
    doc: Value,
}

impl Clone for Baseline {
    fn clone(&self) -> Self {
        Self(Mutex::new(
            self.0.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        ))
    }
}

fn empty() -> Value {
    json!({"nativePreview":1,"settings":{},"connections":[]})
}

fn load_doc(path: &Path) -> Result<Value, String> {
    let mut doc = read(path)?;
    if doc["nativePreview"] != 1 || !doc["settings"].is_object() || !doc["connections"].is_array() {
        return Err("Not an AuraTerm workspace snapshot".into());
    }
    clean(&mut doc);
    Ok(doc)
}

fn latest(path: &Path, seen: bool) -> Result<Value, String> {
    if path.try_exists().map_err(|e| e.to_string())? {
        load_doc(path)
    } else if seen {
        Err(CHANGED.into())
    } else {
        Ok(empty())
    }
}

#[cfg(feature = "workflows")]
fn check_display(base: &Value, disk: &Value, source: &Profile) -> Result<(), String> {
    for key in ["fontSize", "uiThemeMode", "theme"] {
        let actual = disk["settings"].get(key);
        if actual != base["settings"].get(key) && actual != source.settings.get(key) {
            return Err(CHANGED.into());
        }
    }
    Ok(())
}

pub(crate) fn write_lock(path: &Path) -> Result<fs::File, String> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    // Lock a stable sidecar: the snapshot inode changes on each atomic rename.
    let mut opts = fs::OpenOptions::new();
    opts.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let lock = opts
        .open(path.with_added_extension("lock"))
        .map_err(|e| e.to_string())?;
    lock.try_lock().map_err(|_| BUSY.to_owned())?;
    Ok(lock)
}

enum Books<'a> {
    None,
    One(&'a str),
    All,
    #[cfg(feature = "workflows")]
    Sync(&'a Profile),
}

fn indexed(books: &Value) -> Result<HashMap<&str, &Value>, String> {
    let mut by_id = HashMap::new();
    for item in books.as_array().ok_or("Invalid bookmarks")? {
        let id = item["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("Invalid bookmarks")?;
        if by_id.insert(id, item).is_some() {
            return Err("Invalid bookmarks".into());
        }
    }
    Ok(by_id)
}

fn merge_books(
    base: &mut Value,
    disk: &mut Value,
    local: &Value,
    books: Books<'_>,
) -> Result<(), String> {
    if matches!(books, Books::None) {
        return Ok(());
    }
    #[cfg(feature = "workflows")]
    if let Books::Sync(current) = books {
        // Check under the write lock as well as before opening the review.
        if disk != &json!(current.bookmarks) {
            return Err(CHANGED.into());
        }
        *base = local.clone();
        *disk = local.clone();
        return Ok(());
    }
    if matches!(books, Books::All) && base == disk {
        *base = local.clone();
        *disk = local.clone();
        return Ok(());
    }
    let old = indexed(base)?;
    let ours = indexed(local)?;
    let theirs = indexed(disk)?;
    let mut changes = HashSet::new();
    for &id in old.keys().chain(ours.keys()) {
        if matches!(books, Books::One(one) if one != id) || old.get(id) == ours.get(id) {
            continue;
        }
        if old.get(id) != theirs.get(id) && ours.get(id) != theirs.get(id) {
            return Err(CHANGED.into());
        }
        changes.insert(id.to_owned());
    }
    for list in [disk, base] {
        let mut added = HashSet::new();
        let entries = list.as_array_mut().unwrap();
        entries.retain_mut(|b| {
            let id = b["id"].as_str().unwrap();
            if !changes.contains(id) {
                return true;
            }
            let Some(next) = ours.get(id) else {
                return false;
            };
            added.insert(id.to_owned());
            *b = (*next).clone();
            true
        });
        for b in local.as_array().unwrap() {
            let id = b["id"].as_str().unwrap();
            if changes.contains(id) && !added.contains(id) {
                entries.push(b.clone());
            }
        }
    }
    Ok(())
}

impl Profile {
    pub fn load(path: &Path) -> Result<Self, String> {
        let doc = load_doc(path)?;
        let p = Self::import(doc["settings"].clone(), doc["connections"].clone())?;
        p.remember(path, doc);
        Ok(p)
    }

    fn remember(&self, path: &Path, doc: Value) {
        *self.baseline.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(Revision {
            path: path.to_owned(),
            doc,
        }));
    }

    /// An explicit import is a draft against the target at import time.
    pub fn observe_import_target(&mut self, path: &Path) -> Result<(), String> {
        // Only the local startup migration can produce a first-launch report.
        // Never accept one from imported data or erase the existing receipt.
        self.settings
            .as_object_mut()
            .ok_or("Invalid settings")?
            .remove("nativeMigration");
        if path.try_exists().map_err(|e| e.to_string())? {
            let doc = load_doc(path)?;
            if let Some(report) = doc["settings"].get("nativeMigration") {
                self.settings["nativeMigration"] = report.clone();
            }
            self.remember(path, doc);
        }
        Ok(())
    }

    pub fn save(&self, path: &Path, tabs: &Workspace<Value>) -> Result<(), String> {
        self.persist(path, self.snapshot(tabs)?, None, Books::All)
    }

    pub fn save_bookmark(&self, path: &Path, id: &str) -> Result<(), String> {
        if id.is_empty() {
            return Err("Invalid bookmarks".into());
        }
        self.persist(path, self.fields(), Some(&[]), Books::One(id))
    }

    fn fields(&self) -> Value {
        let mut doc = json!({"settings":self.settings,"connections":self.bookmarks});
        clean(&mut doc);
        doc
    }

    pub fn save_preferences(&self, path: &Path, settings: bool, books: bool) -> Result<(), String> {
        if !settings && !books {
            return Ok(());
        }
        const PREFS: &[&str] = &[
            "language",
            "fontSize",
            "fontFamily",
            "nativeRenderer",
            "scrollback",
            "shellPath",
            "logSavePath",
            "logFileNameTemplate",
            "zmodemDownloadPath",
            "ctrlCCopy",
            "copyOnSelect",
            "ctrlVPaste",
            "optionAsMeta",
            "osc52Copy",
            "middleClickPaste",
            "showInputBar",
            "restoreTabsOnStartup",
            "uiThemeMode",
            "theme",
            "autoOpenSftp",
        ];
        self.persist(
            path,
            self.fields(),
            Some(if settings { PREFS } else { &[] }),
            if books { Books::All } else { Books::None },
        )
    }

    #[cfg(feature = "workflows")]
    pub fn save_copy(&self, path: &Path) -> Result<(), String> {
        self.persist(
            path,
            self.fields(),
            Some(&["fontSize", "uiThemeMode"]),
            Books::All,
        )
    }

    #[cfg(feature = "workflows")]
    pub(crate) fn save_staged(&self, path: &Path, current: &Profile) -> Result<(), String> {
        self.persist(
            path,
            self.fields(),
            Some(&[
                "fontSize",
                "uiThemeMode",
                "logFileNameTemplate",
                "zmodemDownloadPath",
                "autoOpenSftp",
            ]),
            Books::Sync(current),
        )
    }

    #[cfg(feature = "workflows")]
    pub(crate) fn check_sync_source(&self, path: &Path) -> Result<(), String> {
        let seen = self.baseline.0.lock().map_err(|_| CHANGED)?;
        let revision = seen.as_ref().filter(|r| r.path == path);
        let disk = latest(path, revision.is_some())?;
        if disk["connections"] != json!(self.bookmarks) {
            return Err("Bookmarks changed on disk · Reopen the workspace".into());
        }
        check_display(revision.map_or(&Value::Null, |r| &r.doc), &disk, self)
    }

    pub fn save_input_bar(&self, path: &Path) -> Result<(), String> {
        self.persist(
            path,
            self.fields(),
            Some(&["quickButtons", "showInputBar", "inputBarHeight"]),
            Books::None,
        )
    }

    fn persist(
        &self,
        path: &Path,
        desired: Value,
        fields: Option<&[&str]>,
        books: Books<'_>,
    ) -> Result<(), String> {
        let _lock = write_lock(path)?;
        let mut seen = self.baseline.0.lock().map_err(|_| CHANGED)?;
        let revision = seen.as_ref().filter(|r| r.path == path);
        let mut base = revision.map_or_else(empty, |r| r.doc.clone());
        let mut disk = latest(path, revision.is_some())?;
        let wanted = desired["settings"].as_object().ok_or("Invalid settings")?;
        #[cfg(feature = "workflows")]
        if let Books::Sync(current) = books {
            // The settings may also have changed between review and commit,
            // including a display field left unchanged by the incoming copy.
            check_display(&base, &disk, current)?;
        }
        if fields.is_none() {
            // The two layout representations always describe the same panes.
            let layout = ["workspaceState", "paneLayout"];
            let differs = |a: &Value, b: &Value| {
                layout
                    .iter()
                    .any(|key| a["settings"].get(*key) != b["settings"].get(*key))
            };
            if differs(&base, &desired) && differs(&base, &disk) && differs(&desired, &disk) {
                return Err(CHANGED.into());
            }
        }
        let mut keys = wanted.keys().cloned().collect::<HashSet<_>>();
        if fields.is_none() {
            // A full save also carries intentional deletions.
            keys.extend(base["settings"].as_object().unwrap().keys().cloned());
        }
        for key in keys {
            if fields.is_some_and(|names| !names.contains(&key.as_str())) {
                continue;
            }
            let from = base["settings"].get(&key);
            let to = wanted.get(&key);
            let now = disk["settings"].get(&key);
            if from == to {
                continue;
            }
            if now != from && now != to {
                return Err(CHANGED.into());
            }
            for doc in [&mut disk, &mut base] {
                if let Some(value) = to {
                    doc["settings"][&key] = value.clone();
                } else {
                    doc["settings"].as_object_mut().unwrap().remove(&key);
                }
            }
        }
        merge_books(
            &mut base["connections"],
            &mut disk["connections"],
            &desired["connections"],
            books,
        )?;
        Self::write_snapshot(path, &disk)?;
        *seen = Some(Arc::new(Revision {
            path: path.to_owned(),
            doc: base,
        }));
        Ok(())
    }
}

#[cfg(all(test, feature = "workflows"))]
mod tests {
    use super::*;

    #[test]
    fn default_workspace_prefers_current_but_reuses_an_existing_preview() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let current = root.join("auraterm/workspace.json");
        let old = root.join("auraterm-native-preview/workspace.json");
        assert_eq!(workspace_path(root), current);
        fs::create_dir(old.parent().unwrap()).unwrap();
        let data = json!({"nativePreview":1,"settings":{"fontSize":19},"connections":[]});
        fs::write(&old, data.to_string()).unwrap();
        assert_eq!(workspace_path(root), old);
        assert_eq!(
            Profile::load(&workspace_path(root)).unwrap().font_size(),
            19.
        );
        fs::create_dir(current.parent().unwrap()).unwrap();
        fs::write(&current, empty().to_string()).unwrap();
        assert_eq!(workspace_path(root), current);
        assert_eq!(read(&old).unwrap(), data);
    }

    fn setup() -> (tempfile::TempDir, PathBuf, Profile, Profile) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profile.json");
        let first = Profile {
            bookmarks: vec![json!({"id":"a","name":"A"}), json!({"id":"b","name":"B"})],
            ..Profile::default()
        };
        first
            .save(&path, &Workspace::new(json!({"id":"p"})))
            .unwrap();
        let second = Profile::load(&path).unwrap();
        (dir, path, first, second)
    }

    #[test]
    fn stale_layout_and_preference_saves_never_resurrect_external_changes() {
        let (_dir, path, mut first, mut old) = setup();
        first.bookmarks.remove(0);
        first.save_bookmark(&path, "a").unwrap();
        first.bookmarks.push(json!({"id":"c","name":"C"}));
        first.save_bookmark(&path, "c").unwrap();
        first.settings["fontSize"] = json!(21);
        first.save_preferences(&path, true, false).unwrap();
        old.settings["shellPath"] = json!("draft");
        old.bookmarks[1]["name"] = json!("B2");
        old.save_bookmark(&path, "b").unwrap();
        assert!(Profile::load(&path).unwrap().settings["shellPath"].is_null());
        old.save_preferences(&path, true, false).unwrap();
        for id in ["new", "another"] {
            old.save(&path, &Workspace::new(json!({"id":id}))).unwrap();
            let saved = Profile::load(&path).unwrap();
            assert_eq!(saved.settings["fontSize"], 21);
            assert_eq!(saved.settings["workspaceState"]["activeTabId"], id);
            assert_eq!(
                saved.bookmarks,
                vec![json!({"id":"b","name":"B2"}), json!({"id":"c","name":"C"})]
            );
        }
        old.settings["fontSize"] = json!(20);
        assert_eq!(
            old.save_preferences(&path, true, false).unwrap_err(),
            CHANGED
        );
        old.bookmarks[0]["name"] = json!("A2");
        assert_eq!(old.save_bookmark(&path, "a").unwrap_err(), CHANGED);
    }

    #[test]
    fn stale_layout_and_input_bar_conflicts_are_atomic() {
        let (_dir, path, mut first, mut old) = setup();
        first.settings["quickButtons"] = json!(["new"]);
        first
            .save(&path, &Workspace::new(json!({"id":"other"})))
            .unwrap();
        let before = fs::read(&path).unwrap();
        old.settings["shellPath"] = json!("draft");
        assert_eq!(
            old.save(&path, &Workspace::new(json!({"id":"old"})))
                .unwrap_err(),
            CHANGED
        );
        old.settings["quickButtons"] = json!(["old"]);
        old.settings["showInputBar"] = json!(true);
        assert_eq!(old.save_input_bar(&path).unwrap_err(), CHANGED);
        assert_eq!(fs::read(&path).unwrap(), before);
    }

    #[test]
    fn concurrent_lock_deleted_file_and_changed_sync_display_fail_closed() {
        let (_dir, path, mut first, old) = setup();
        let lock = write_lock(&path).unwrap();
        assert_eq!(first.save_input_bar(&path).unwrap_err(), BUSY);
        drop(lock);
        first.settings["fontSize"] = json!(24);
        first.save_preferences(&path, true, false).unwrap();
        assert_eq!(old.check_sync_source(&path).unwrap_err(), CHANGED);
        assert_eq!(old.save_staged(&path, &old).unwrap_err(), CHANGED);
        fs::remove_file(&path).unwrap();
        assert_eq!(first.save_input_bar(&path).unwrap_err(), CHANGED);
        assert!(!path.exists());
    }

    #[test]
    fn two_writers_racing_on_one_key_cannot_both_succeed() {
        let (_dir, path, first, second) = setup();
        let gate = std::sync::Barrier::new(2);
        let results = std::thread::scope(|scope| {
            [first, second]
                .into_iter()
                .zip([17, 19])
                .map(|(mut profile, size)| {
                    let path = &path;
                    let gate = &gate;
                    scope.spawn(move || {
                        profile.settings["fontSize"] = json!(size);
                        gate.wait();
                        (size, profile.save_preferences(path, true, false))
                    })
                })
                .collect::<Vec<_>>()
                .into_iter()
                .map(|join| join.join().unwrap())
                .collect::<Vec<_>>()
        });
        let winners = results
            .iter()
            .filter(|(_, r)| r.is_ok())
            .collect::<Vec<_>>();
        assert_eq!(winners.len(), 1);
        assert_eq!(
            Profile::load(&path).unwrap().settings["fontSize"],
            winners[0].0
        );
        assert!(results.iter().any(|(_, r)| {
            r.as_ref()
                .is_err_and(|e| matches!(e.as_str(), CHANGED | BUSY))
        }));
    }
}
