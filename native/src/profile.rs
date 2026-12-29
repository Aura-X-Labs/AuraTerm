//! Isolated preview snapshots. Only the startup migration module discovers legacy profiles.
use crate::{
    layout::Tree,
    transport::Endpoint,
    workspace::{Tab, Workspace},
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Clone)]
pub struct Profile {
    pub settings: Value,
    pub bookmarks: Vec<Value>,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            settings: json!({"fontSize":15,"uiThemeMode":"dark","restoreTabsOnStartup":true}),
            bookmarks: vec![],
        }
    }
}

pub fn default_path() -> Option<PathBuf> {
    let dir = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
    };
    dir.map(|d| d.join("auraterm-native-preview").join("workspace.json"))
}

fn transient(v: &Value) -> bool {
    matches!(v["protocol"].as_str(), Some("assist" | "relay"))
}
fn clean(v: &mut Value) {
    match v {
        Value::Object(fields) => {
            fields.retain(|k, _| {
                let k = k.to_ascii_lowercase().replace(['-', '_'], "");
                k == "maxtokens"
                    || ![
                        "password",
                        "passphrase",
                        "privatekey",
                        "secret",
                        "token",
                        "credential",
                        "apikey",
                        "response",
                        "postconnectcommands",
                        "autologinrules",
                        "assistcode",
                        "assistconfig",
                        "relayconfig",
                        "encryptionkey",
                        "accesskey",
                        "signingkey",
                        "bearer",
                        "invitecode",
                        "authorization",
                        "sessioncookie",
                        "localkey",
                    ]
                    .iter()
                    .any(|frag| k.contains(frag))
            });
            for child in fields.values_mut() {
                clean(child)
            }
        }
        Value::Array(items) => items.iter_mut().for_each(clean),
        _ => {}
    }
}
pub fn read(path: &Path) -> Result<Value, String> {
    if fs::metadata(path).map_err(|e| e.to_string())?.len() > 8 * 1024 * 1024 {
        return Err("Snapshot exceeds 8 MiB".into());
    }
    serde_json::from_slice(&fs::read(path).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
}

impl Profile {
    pub fn import(mut settings: Value, mut bookmarks: Value) -> Result<Self, String> {
        if !settings.is_object() {
            return Err("Expected a settings object".into());
        }
        clean(&mut settings);
        clean(&mut bookmarks);
        let bookmarks = bookmarks
            .as_array()
            .ok_or("Expected connections.json array")?
            .iter()
            .filter(|b| b.is_object() && !transient(b))
            .cloned()
            .collect();
        Ok(Self {
            settings,
            bookmarks,
        })
    }
    pub fn load(path: &Path) -> Result<Self, String> {
        let v = read(path)?;
        if v["nativePreview"] != 1 {
            return Err("Not an AuraTerm preview snapshot".into());
        }
        Self::import(v["settings"].clone(), v["connections"].clone())
    }
    pub fn font_size(&self) -> f32 {
        self.settings["fontSize"]
            .as_f64()
            .unwrap_or(15.)
            .clamp(8., 72.) as f32
    }
    pub fn light(&self) -> bool {
        match self.settings["uiThemeMode"].as_str() {
            Some("light") => true,
            Some("dark") => false,
            _ => self.settings["theme"]["background"]
                .as_str()
                .and_then(|s| u32::from_str_radix(s.trim_start_matches('#'), 16).ok())
                .is_some_and(|rgb| {
                    (rgb >> 16) * 299 + ((rgb >> 8) & 255) * 587 + (rgb & 255) * 114 > 128000
                }),
        }
    }
    fn groups(&self) -> &[Value] {
        let state = &self.settings["workspaceState"];
        state["nativeGroups"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_else(|| std::slice::from_ref(state))
    }
    fn layout_root<'a>(&'a self, group: &'a Value) -> &'a Value {
        if group["paneLayout"].is_null() {
            &self.settings["paneLayout"]["root"]
        } else {
            &group["paneLayout"]
        }
    }
    pub fn restore(&self) -> Result<Option<Workspace<Value>>, String> {
        let state = &self.settings["workspaceState"];
        if state.is_null() || self.settings["restoreTabsOnStartup"] == false {
            return Ok(None);
        }
        if state["version"] != 1 {
            return Err("Unsupported workspace version".into());
        }
        let mut records = state["tabs"]
            .as_array()
            .ok_or("Missing workspace tabs")?
            .clone();
        if records.len() > 100 {
            return Err("At most 100 sessions".into());
        }
        let mut ids = HashSet::new();
        records.retain(|r| {
            !transient(&r["session"])
                && r["id"]
                    .as_str()
                    .is_some_and(|id| !id.is_empty() && ids.insert(id.to_owned()))
        });
        let mut tabs = vec![];
        for (index, group) in self.groups().iter().enumerate() {
            let mut panes = vec![];
            let mut focus = 0;
            let tree = decode(
                self.layout_root(group),
                group["focusedPaneId"]
                    .as_str()
                    .or_else(|| self.settings["paneLayout"]["focusedPaneId"].as_str()),
                &mut records,
                &mut panes,
                &mut focus,
                0,
            )?;
            if let Some(tree) = tree {
                tabs.push(Tab {
                    panes,
                    tree,
                    focus,
                    restored_group: Some(index),
                });
            }
        }
        for r in records {
            tabs.push(Tab {
                panes: vec![r],
                focus: 0,
                tree: Tree::Leaf(0),
                restored_group: None,
            })
        }
        if tabs.is_empty() {
            return Ok(None);
        }
        let mut active = 0;
        for (i, t) in tabs.iter_mut().enumerate() {
            if let Some(k) = t.panes.iter().position(|r| r["id"] == state["activeTabId"]) {
                active = i;
                t.focus = k
            }
        }
        Ok(Some(Workspace { tabs, active }))
    }

    pub fn snapshot(&self, tabs: &Workspace<Value>) -> Result<Value, String> {
        let mut settings = self.settings.clone();
        let mut all = vec![];
        let mut groups = vec![];
        let mut seen = HashSet::new();
        let original = self.groups();
        let mut leaves = HashMap::new();
        for group in original {
            index_leaves(self.layout_root(group), &mut leaves);
        }
        for t in &tabs.tabs {
            let mut ids = vec![];
            for r in &t.panes {
                let id = r["id"].as_str().ok_or("Missing session id")?.to_string();
                if !seen.insert(id.clone()) || transient(&r["session"]) {
                    return Err("Invalid or duplicate session".into());
                }
                ids.push(id);
                all.push(r.clone());
            }
            let mut tree = t.tree.encode(&ids, "root");
            let prior = t.restored_group.and_then(|i| original.get(i));
            let old = prior.map(|g| self.layout_root(g)).unwrap_or(&Value::Null);
            preserve_layout(&mut tree, old, &leaves, &mut HashSet::new());
            let focused =
                find_leaf(&tree, &ids[t.focus]).ok_or("Missing focused pane")?["paneId"].clone();
            // A legacy profile uses the entire workspace state as its layout source.
            let mut group = prior
                .filter(|g| {
                    g.is_object() && self.settings["workspaceState"]["nativeGroups"].is_array()
                })
                .cloned()
                .unwrap_or_else(|| json!({}));
            group["paneLayout"] = tree;
            group["focusedPaneId"] = focused;
            groups.push(group)
        }
        if all.len() > 100 {
            return Err("At most 100 sessions".into());
        }
        let current = &groups[tabs.active];
        let mut state = settings["workspaceState"].clone();
        if !state.is_object() {
            state = json!({})
        }
        state["version"] = json!(1);
        state["tabs"] = Value::Array(all);
        state["activeTabId"] = tabs.focused()["id"].clone();
        state["paneLayout"] = current["paneLayout"].clone();
        state["focusedPaneId"] = current["focusedPaneId"].clone();
        if !settings["paneLayout"].is_object() {
            settings["paneLayout"] = json!({});
        }
        settings["paneLayout"]["root"] = state["paneLayout"].clone();
        settings["paneLayout"]["focusedPaneId"] = state["focusedPaneId"].clone();
        state["nativeGroups"] = Value::Array(groups);
        settings["workspaceState"] = state;
        let mut doc = json!({"nativePreview":1,"settings":settings,"connections":self.bookmarks});
        clean(&mut doc);
        Ok(doc)
    }

    pub fn save(&self, path: &Path, tabs: &Workspace<Value>) -> Result<(), String> {
        Self::write_snapshot(path, &self.snapshot(tabs)?)
    }

    /// Save only the explicitly edited bookmark, keeping unrelated workspace changes in memory.
    pub fn save_bookmark(&self, path: &Path, id: &str) -> Result<(), String> {
        let mut doc = if path.try_exists().map_err(|e| e.to_string())? {
            read(path)?
        } else {
            json!({"nativePreview":1,"settings":{}, "connections":[]})
        };
        if doc["nativePreview"] != 1 || id.is_empty() {
            return Err("Not an AuraTerm preview snapshot".into());
        }
        let items = doc["connections"]
            .as_array_mut()
            .ok_or("Invalid bookmarks")?;
        if let Some(value) = self.bookmarks.iter().find(|v| v["id"] == id) {
            let mut value = value.clone();
            clean(&mut value);
            if let Some(slot) = items.iter_mut().find(|v| v["id"] == id) {
                *slot = value;
            } else {
                items.push(value);
            }
        } else {
            items.retain(|v| v["id"] != id);
        }
        Self::write_snapshot(path, &doc)
    }

    /// Preserve on-disk tabs and unrelated unsaved changes.
    pub fn save_preferences(&self, path: &Path, settings: bool, books: bool) -> Result<(), String> {
        self.persist_fields(path, settings, books, false)
    }

    /// Apply a service copy without implicitly saving open tabs or local drafts.
    #[cfg(feature = "workflows")]
    pub fn save_copy(&self, path: &Path) -> Result<(), String> {
        self.persist_fields(path, false, true, true)
    }

    fn persist_fields(
        &self,
        path: &Path,
        settings: bool,
        books: bool,
        display: bool,
    ) -> Result<(), String> {
        if !settings && !books {
            return Ok(());
        }
        let mut doc = if path.try_exists().map_err(|e| e.to_string())? {
            read(path)?
        } else {
            json!({"nativePreview":1,"settings":{},"connections":[]})
        };
        if doc["nativePreview"] != 1 || !doc["settings"].is_object() {
            return Err("Not an AuraTerm preview snapshot".into());
        }
        if settings || display {
            for k in [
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
            ] {
                if (settings || matches!(k, "fontSize" | "uiThemeMode"))
                    && let Some(v) = self.settings.get(k)
                {
                    doc["settings"][k] = v.clone();
                }
            }
        }
        if books {
            doc["connections"] = json!(self.bookmarks);
            clean(&mut doc["connections"]);
        }
        Self::write_snapshot(path, &doc)
    }

    /// Persist explicit bar edits without saving unrelated open connections or layout changes.
    pub fn save_input_bar(&self, path: &Path) -> Result<(), String> {
        let mut doc = if path.try_exists().map_err(|e| e.to_string())? {
            read(path)?
        } else {
            json!({"nativePreview":1, "settings":{}, "connections":[]})
        };
        if doc["nativePreview"] != 1 || !doc["settings"].is_object() {
            return Err("Not an AuraTerm preview snapshot".into());
        }
        for key in ["quickButtons", "showInputBar", "inputBarHeight"] {
            if let Some(value) = self.settings.get(key) {
                doc["settings"][key] = value.clone();
            }
        }
        Self::write_snapshot(path, &doc)
    }

    /// A separate, local-only file. Never auto-save a draft workspace.
    pub fn save_recents(path: &Path, recent: Vec<Value>) -> Result<(), String> {
        if path.exists() && !read(path)?["recent"].is_array() {
            return Err("Refusing to overwrite a non-history file".into());
        }
        Self::write_snapshot(path, &json!({"nativePreview":1,"recent":recent}))
    }

    fn write_snapshot(path: &Path, doc: &Value) -> Result<(), String> {
        let json = serde_json::to_vec_pretty(doc).map_err(|e| e.to_string())?;
        if json.len() > 8 * 1024 * 1024 {
            return Err("Snapshot exceeds 8 MiB".into());
        }
        if path.exists() && read(path)?["nativePreview"] != 1 {
            return Err("Refusing to overwrite a non-preview file".into());
        }
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|e| e.to_string())?
        }
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp).map_err(|e| e.to_string())?;
        let result = file.write_all(&json).and_then(|_| file.sync_all());
        drop(file);
        result.and_then(|_| fs::rename(&tmp, path)).map_err(|e| {
            let _ = fs::remove_file(tmp);
            e.to_string()
        })
    }
    pub fn bookmark(&mut self, name: &str, target: &Endpoint) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Enter a bookmark name".into());
        }
        let session = target.session();
        if !session.is_object() {
            return Err("Invalid connection".into());
        }
        let mut v = ["serialConfig", "telnetConfig", "sshConfig"]
            .iter()
            .find_map(|k| session.get(*k))
            .cloned()
            .unwrap_or(json!({}));
        let config = v.as_object_mut().ok_or("Invalid connection")?;
        if let Some(port) = config.remove("netPort") {
            config.insert("port".into(), port);
        }
        for (key, default) in [
            ("host", json!("")),
            ("port", json!(0)),
            ("user", json!("")),
            ("authType", json!("none")),
        ] {
            if v[key].is_null() {
                v[key] = default
            }
        }
        v["protocol"] = session["protocol"].clone();
        v["name"] = json!(name);
        v["id"] = json!(unique_id());
        v["createdAt"] = json!(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs()
        );
        self.bookmarks.push(v);
        Ok(())
    }
}

pub fn unique_id() -> String {
    static ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    format!(
        "n{}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
        ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

fn find_leaf<'a>(tree: &'a Value, id: &str) -> Option<&'a Value> {
    match tree["kind"].as_str() {
        Some("leaf") if tree["tabId"] == id => Some(tree),
        Some("split") => find_leaf(&tree["first"], id).or_else(|| find_leaf(&tree["second"], id)),
        _ => None,
    }
}

fn index_leaves<'a>(tree: &'a Value, leaves: &mut HashMap<&'a str, &'a Value>) {
    match tree["kind"].as_str() {
        Some("leaf") => {
            if let Some(id) = tree["tabId"].as_str() {
                leaves.entry(id).or_insert(tree);
            }
        }
        Some("split") => {
            index_leaves(&tree["first"], leaves);
            index_leaves(&tree["second"], leaves);
        }
        _ => {}
    }
}

// Stable layout extensions belong to the pane, even when it is moved.
// Split metadata follows the same structural path on edits.
fn preserve_layout(
    tree: &mut Value,
    prior: &Value,
    leaves: &HashMap<&str, &Value>,
    pane_ids: &mut HashSet<String>,
) {
    let old = if tree["kind"] == "leaf" {
        leaves
            .get(tree["tabId"].as_str().unwrap_or_default())
            .copied()
    } else {
        preserve_layout(&mut tree["first"], &prior["first"], leaves, pane_ids);
        preserve_layout(&mut tree["second"], &prior["second"], leaves, pane_ids);
        (prior["kind"] == "split").then_some(prior)
    };
    if let Some(fields) = old.and_then(Value::as_object) {
        for (k, v) in fields {
            if tree.get(k).is_none()
                || (matches!(k.as_str(), "paneId" | "splitId") && v.is_string())
            {
                tree[k] = v.clone();
            }
        }
    }
    // Different groups may use the same paneId. After a merge, focusedPaneId
    // must still identify exactly one leaf within this group.
    if tree["kind"] == "leaf" {
        let id = tree["paneId"].as_str().unwrap_or_default();
        if id.is_empty() || !pane_ids.insert(id.to_owned()) {
            let mut fallback = format!("pane-{}", tree["tabId"].as_str().unwrap_or_default());
            while !pane_ids.insert(fallback.clone()) {
                fallback.push('-');
            }
            tree["paneId"] = Value::String(fallback);
        }
    }
}

fn decode(
    v: &Value,
    focused: Option<&str>,
    pool: &mut Vec<Value>,
    panes: &mut Vec<Value>,
    focus: &mut usize,
    depth: usize,
) -> Result<Option<Tree>, String> {
    if depth > 24 || panes.len() >= 16 {
        return Err("Layout too large".into());
    }
    match v["kind"].as_str() {
        Some("leaf") => {
            let Some(i) = pool.iter().position(|r| r["id"] == v["tabId"]) else {
                return Ok(None);
            };
            if v["paneId"].as_str() == focused {
                *focus = panes.len()
            }
            panes.push(pool.remove(i));
            Ok(Some(Tree::Leaf(panes.len() - 1)))
        }
        Some("split") => {
            let a = decode(&v["first"], focused, pool, panes, focus, depth + 1)?;
            let b = decode(&v["second"], focused, pool, panes, focus, depth + 1)?;
            Ok(match (a, b) {
                (Some(a), Some(b)) => Some(Tree::pair(
                    a,
                    b,
                    v["axis"] == "vertical",
                    v["ratio"].as_f64().unwrap_or(0.5) as f32,
                )),
                (a, b) => a.or(b),
            })
        }
        _ => Ok(None),
    }
}
