//! Isolated preview snapshots. Never discover or modify a legacy profile.
use crate::{
    layout::Tree,
    transport::Endpoint,
    workspace::{Tab, Workspace},
};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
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
            .clamp(9., 32.) as f32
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
        let groups = state["nativeGroups"]
            .as_array()
            .map(|v| v.iter().collect::<Vec<_>>())
            .unwrap_or_else(|| vec![state]);
        for group in groups {
            let mut panes = vec![];
            let mut focus = 0;
            let root = if group["paneLayout"].is_null() {
                &self.settings["paneLayout"]["root"]
            } else {
                &group["paneLayout"]
            };
            let tree = decode(
                root,
                group["focusedPaneId"]
                    .as_str()
                    .or_else(|| self.settings["paneLayout"]["focusedPaneId"].as_str()),
                &mut records,
                &mut panes,
                &mut focus,
                0,
            )?;
            if let Some(tree) = tree {
                tabs.push(Tab { panes, tree, focus });
            }
        }
        for r in records {
            tabs.push(Tab {
                panes: vec![r],
                focus: 0,
                tree: Tree::Leaf(0),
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
            let state = &self.settings["workspaceState"];
            let prior = state["nativeGroups"].as_array().and_then(|groups| {
                groups
                    .iter()
                    .find(|g| find_leaf(&g["paneLayout"], &ids[t.focus]).is_some())
            });
            let old = prior.map(|g| &g["paneLayout"]).unwrap_or_else(|| {
                if state["paneLayout"].is_object() {
                    &state["paneLayout"]
                } else {
                    &self.settings["paneLayout"]["root"]
                }
            });
            preserve_layout(&mut tree, old, old);
            let focused =
                find_leaf(&tree, &ids[t.focus]).ok_or("Missing focused pane")?["paneId"].clone();
            let mut group = prior.cloned().unwrap_or(json!({}));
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
        let json = serde_json::to_vec_pretty(&self.snapshot(tabs)?).map_err(|e| e.to_string())?;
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
        if v.get("netPort").is_some() {
            v["port"] = v["netPort"].take()
        }
        v.as_object_mut().unwrap().remove("netPort");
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

// Stable layout extensions belong to the pane, even when it is moved.
// Split metadata follows the same structural path on edits.
fn preserve_layout(tree: &mut Value, prior: &Value, root: &Value) {
    let old = if tree["kind"] == "leaf" {
        find_leaf(root, tree["tabId"].as_str().unwrap_or_default())
    } else {
        preserve_layout(&mut tree["first"], &prior["first"], root);
        preserve_layout(&mut tree["second"], &prior["second"], root);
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
