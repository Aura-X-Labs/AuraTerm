//! Named, local layout copies. Neither a profile nor a source of SSH trust.
//! Read and write through the same allowlist, including for hand-edited files.
use super::*;
use sha2::{Digest, Sha256};
type Result<T> = std::result::Result<T, String>;

pub struct Entry {
    pub name: String,
    pub panes: usize,
    digest: [u8; 32],
    path: PathBuf,
}

fn directory(profile: &Path) -> PathBuf {
    profile.with_added_extension("workspaces")
}
fn filename(name: &str) -> Result<String> {
    if name.is_empty() || name.len() > 96 || name.chars().any(char::is_control) {
        return Err("Workspace name must be 1–96 bytes".into());
    }
    Ok(format!("{:x}.json", Sha256::digest(name.as_bytes())))
}

fn sanitized(record: &Value, current: Option<&Profile>) -> Result<Value> {
    let session = &record["session"];
    let mut target = if let Some(id) = session["sshConfig"]["savedConnectionId"]
        .as_str()
        .filter(|s| !s.is_empty())
    {
        // Resolve references on each use. Never fall back to an old address or
        // reuse a pin from a template when a bookmark was deleted or edited.
        let mut out = json!({"protocol":"ssh","sshConfig":{"savedConnectionId":id}});
        if let Some(p) = current {
            let mut matches = p.bookmarks.iter().filter(|b| b["id"] == id);
            if let Some(b) = matches.next()
                && matches.next().is_none()
                && let Ok(ep @ Endpoint::Ssh(_)) = Endpoint::from_session(b)
            {
                out = ep.session();
                out["sshConfig"]["savedConnectionId"] = json!(id);
                out["sshConfig"]["savedConnectionGroup"] = b["group"].as_str().into();
            }
        }
        out
    } else {
        let mut endpoint = Endpoint::from_session(session)?;
        if let Endpoint::Ssh(r) = &mut endpoint {
            r.target.host_fingerprint.clear();
            for h in &mut r.jump_hosts {
                h.host_fingerprint.clear();
            }
        }
        endpoint.session()
    };
    target["startOffline"] = json!(true);
    let title = record["title"]
        .as_str()
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control())
        .take(128)
        .collect::<String>();
    Ok(json!({"id":record["id"].as_str().ok_or("Invalid pane ID")?,"title":title,"session":target}))
}

pub fn save(path: &Path, name: &str, mut tabs: Workspace<Value>) -> Result<()> {
    let name = name.trim();
    let dir = directory(path);
    let out = dir.join(filename(name)?);
    if !tabs.retain(|r| !transient(&r["session"])) {
        return Err("No reusable sessions".into());
    }
    for t in &mut tabs.tabs {
        for r in &mut t.panes {
            *r = sanitized(r, None)?;
        }
    }
    let doc = Profile::default().snapshot(&tabs)?;
    let bytes =
        serde_json::to_vec(&json!({"name":name,"layout":doc["settings"]["workspaceState"]}))
            .map_err(err)?;
    if bytes.len() > 1024 * 1024 {
        return Err("Layout exceeds 1 MiB".into());
    }
    fs::create_dir_all(&dir).map_err(err)?;
    let mut file = tempfile::NamedTempFile::new_in(&dir).map_err(err)?;
    file.write_all(&bytes).map_err(err)?;
    file.as_file().sync_all().map_err(err)?;
    file.persist_noclobber(out).map_err(|e| {
        if e.error.kind() == std::io::ErrorKind::AlreadyExists {
            "Workspace already exists".into()
        } else {
            err(e)
        }
    })?;
    Ok(())
}
fn err(e: impl ToString) -> String {
    e.to_string()
}
fn document(path: &Path) -> Result<(Value, [u8; 32])> {
    let m = fs::symlink_metadata(path).map_err(err)?;
    if !m.is_file() || m.len() > 1024 * 1024 {
        return Err("Invalid layout file".into());
    }
    let bytes = fs::read(path).map_err(err)?;
    Ok((
        serde_json::from_slice(&bytes).map_err(err)?,
        Sha256::digest(bytes).into(),
    ))
}
pub fn list(path: &Path) -> Result<Vec<Entry>> {
    let dir = directory(path);
    if !dir.try_exists().map_err(err)? {
        return Ok(vec![]);
    }
    let mut out = vec![];
    for item in fs::read_dir(dir).map_err(err)? {
        let path = item.map_err(err)?.path();
        if path.extension().is_none_or(|s| s != "json") {
            continue;
        }
        let Ok((doc, digest)) = document(&path) else {
            continue;
        };
        let Some(name) = doc["name"].as_str() else {
            continue;
        };
        if filename(name).ok().as_deref() != path.file_name().and_then(|s| s.to_str()) {
            continue;
        }
        let Some(records) = doc["layout"]["tabs"].as_array() else {
            continue;
        };
        out.push(Entry {
            name: name.into(),
            panes: records.len(),
            digest,
            path,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}
impl Entry {
    fn checked(&self) -> Result<Value> {
        let (doc, digest) = document(&self.path)?;
        if digest != self.digest {
            return Err("Layout changed · Refresh".into());
        }
        Ok(doc)
    }
    pub fn remove(&self) -> Result<()> {
        self.checked()?;
        fs::remove_file(&self.path).map_err(err)
    }
    pub fn open(&self, current: &Profile) -> Result<Workspace<Value>> {
        let doc = self.checked()?;
        let copy = Profile::import(json!({"workspaceState":doc["layout"]}), json!([]))?;
        let mut tabs = copy.restore()?.ok_or("Empty layout")?;
        for t in &mut tabs.tabs {
            t.restored_group = None;
            for r in &mut t.panes {
                *r = sanitized(r, Some(current))?;
                r["id"] = json!(unique_id());
            }
        }
        Ok(tabs)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quad_reopens_offline_with_fresh_ids_and_current_bookmarks() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("workspace.json");
        let mut tabs = Workspace::new(
            json!({"id":"a","session":{"protocol":"ssh","sshConfig":{"savedConnectionId":"demo","host":"old.invalid","password":"PRIVATE"}}}),
        );
        tabs.four(||json!({"id":unique_id(),"session":{"protocol":"local","cwd":"PRIVATE","shellPath":"PRIVATE"}}));
        tabs.tabs[0].focus = 2;
        save(&path, "../../设计", tabs).unwrap();
        let mut p = Profile::default();
        let items = list(&path).unwrap();
        let item = &items[0];
        assert_eq!(item.panes, 4);
        let raw = fs::read_to_string(&item.path).unwrap();
        assert!(!raw.contains("PRIVATE") && !raw.contains("old.invalid"));
        let first = item.open(&p).unwrap();
        assert_eq!(first.current().focus, 2);
        assert!(
            first
                .current()
                .panes
                .iter()
                .all(|r| r["session"]["startOffline"] == true)
        );
        assert!(Endpoint::from_session(&first.current().panes[0]["session"]).is_err());
        p.bookmarks.push(
            json!({"id":"demo","protocol":"ssh","host":"new.invalid","user":"test","port":22}),
        );
        let second = item.open(&p).unwrap();
        assert_eq!(
            second.current().panes[0]["session"]["sshConfig"]["host"],
            "new.invalid"
        );
        assert_ne!(first.focused()["id"], second.focused()["id"]);
        assert!(save(&path, &item.name, first).is_err());
        assert!(!path.exists());
        item.remove().unwrap();
        assert!(list(&path).unwrap().is_empty());
    }
    #[test]
    fn guest_only_and_modified_copies_are_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("test.json");
        let make =
            |protocol: &str| Workspace::new(json!({"id":"test","session":{"protocol":protocol}}));
        assert!(save(&path, "guest", make("assist")).is_err());
        save(&path, "test", make("local")).unwrap();
        let item = list(&path).unwrap().pop().unwrap();
        fs::write(&item.path, "{}").unwrap();
        assert!(item.open(&Profile::default()).is_err());
        assert!(item.remove().is_err());
    }
}
