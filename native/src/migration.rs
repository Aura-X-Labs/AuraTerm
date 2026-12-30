//! Non-destructive profile migration. CLI operations are isolated from automatic startup migration.
pub(crate) mod startup;
use crate::{
    profile::{Profile, read},
    workflows::Workflows,
};
use auraterm_services as services;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
pub use startup::{legacy_buttons, migrate_default};
use std::{collections::HashSet, fs, io::Write, path::Path};

const SETTINGS: &str = "settings.json";
const CONNECTIONS: &str = "connections.json";
const WORKSPACE: &str = "workspace.json";
const INVENTORY: &str = "recovery.json";
const LIMIT: usize = 8 * 1024 * 1024;
const HELP: &str = "--data plan LEGACY_DIR | import LEGACY_DIR NEW_DIR | export WORKSPACE_JSON NEW_DIR | backup WORKSPACE_JSON NEW_DIR | restore BACKUP_DIR NEW_DIR | verify BACKUP_DIR";
type Result<T> = std::result::Result<T, String>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn regular(path: &Path) -> Result<()> {
    let m = fs::symlink_metadata(path).map_err(err)?;
    if !m.is_file() || m.len() > LIMIT as u64 {
        return Err("Expected a regular file up to 8 MiB".into());
    }
    Ok(())
}
fn directory(path: &Path) -> Result<()> {
    if !fs::symlink_metadata(path).map_err(err)?.is_dir() {
        return Err("Expected a directory, not a link".into());
    }
    Ok(())
}
fn digest(path: &Path) -> Result<String> {
    regular(path)?;
    Ok(format!(
        "{:x}",
        Sha256::digest(fs::read(path).map_err(err)?)
    ))
}
fn write(path: &Path, value: &Value) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(value).map_err(err)?;
    if bytes.len() > LIMIT {
        return Err("Migration file exceeds 8 MiB".into());
    }
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path).map_err(err)?;
    file.write_all(&bytes)
        .and_then(|_| file.sync_all())
        .map_err(err)
}
fn validate_ids(items: &[Value]) -> Result<()> {
    let mut ids = HashSet::new();
    for item in items {
        if !item["id"]
            .as_str()
            .is_some_and(|id| !id.trim().is_empty() && ids.insert(id))
        {
            return Err("Missing or duplicate ID in transfer copy".into());
        }
    }
    Ok(())
}
fn checked(settings: Value, bookmarks: Value) -> Result<Profile> {
    let entries = bookmarks.as_array().ok_or("Expected connections array")?;
    validate_ids(entries)?;
    let mut p = Profile::import(settings, bookmarks)?;
    let s = &mut p.settings;
    // A data copy never implies consent to share, execute commands or sync.
    let map = s.as_object_mut().unwrap();
    for key in [
        "inputHistory",
        "quickButtons",
        "outputRules",
        "shellPath",
        "liveRelay",
        "aiConfig",
        "autoSync",
        "cloudSync",
        "syncConfig",
    ] {
        map.remove(key);
    }
    s["autoShareToCloud"] = json!(false);
    s["allowRemoteSend"] = json!(false);
    if !s["workspaceState"].is_null() {
        let state = &s["workspaceState"];
        let tabs = state["tabs"].as_array().ok_or("Missing tabs")?;
        validate_ids(tabs)?;
        if tabs
            .iter()
            .any(|v| matches!(v["session"]["protocol"].as_str(), Some("assist" | "relay")))
        {
            return Err("Close transient guest tabs before migration".into());
        }
        let mut check = p.clone();
        check.settings["restoreTabsOnStartup"] = json!(true);
        check.restore()?;
    }
    Ok(p)
}
fn legacy(dir: &Path) -> Result<Profile> {
    directory(dir)?;
    for name in [SETTINGS, CONNECTIONS] {
        regular(&dir.join(name))?;
    }
    let p = checked(read(&dir.join(SETTINGS))?, read(&dir.join(CONNECTIONS))?)?;
    // Exercise the actual stable settings/default merge and bookmark readers.
    let flow = Workflows::new(dir.to_path_buf());
    services::settings::get_settings(flow.app.clone())?;
    services::bookmarks(&flow.app)?;
    Ok(p)
}
fn workspace_profile(file: &Path) -> Result<Profile> {
    regular(file)?;
    let v = read(file)?;
    if v["nativePreview"] != 1 {
        return Err("Unknown workspace version".into());
    }
    checked(v["settings"].clone(), v["connections"].clone())
}
fn save_copy(dir: &Path, p: &Profile, native: bool) -> Result<()> {
    let mut hashes = json!({});
    if native {
        let path = dir.join(WORKSPACE);
        write(
            &path,
            &json!({"nativePreview":1,"settings":p.settings,"connections":p.bookmarks}),
        )?;
        hashes[WORKSPACE] = json!(digest(&path)?);
    } else {
        write(&dir.join(SETTINGS), &p.settings)?;
        write(&dir.join(CONNECTIONS), &json!(p.bookmarks))?;
        for name in [SETTINGS, CONNECTIONS] {
            hashes[name] = json!(digest(&dir.join(name))?);
        }
    }
    write(
        &dir.join(INVENTORY),
        &json!({"format":1,"native":native,"sha256":hashes,"reauthorize":true}),
    )?;
    let (copy, _) = verified(dir)?;
    if copy.settings != p.settings || copy.bookmarks != p.bookmarks {
        return Err("Reload mismatch".into());
    }
    Ok(())
}
fn verified(dir: &Path) -> Result<(Profile, bool)> {
    directory(dir)?;
    regular(&dir.join(INVENTORY))?;
    let inventory = read(&dir.join(INVENTORY))?;
    if inventory["format"] != 1 {
        return Err("Unsupported backup format".into());
    }
    let native = inventory["native"].as_bool().ok_or("Missing backup type")?;
    let names: &[&str] = if native {
        &[WORKSPACE]
    } else {
        &[SETTINGS, CONNECTIONS]
    };
    for &name in names {
        if inventory["sha256"][name] != digest(&dir.join(name))? {
            return Err(format!("Backup mismatch for {name}"));
        }
    }
    Ok((
        if native {
            workspace_profile(&dir.join(WORKSPACE))?
        } else {
            legacy(dir)?
        },
        native,
    ))
}
fn publish(dest: &Path, stage: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    directory(parent)?;
    if fs::symlink_metadata(dest).is_ok() {
        return Err("Destination must be new".into());
    }
    let temp = tempfile::Builder::new()
        .prefix(".aura-pending-")
        .tempdir_in(parent)
        .map_err(err)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700)).map_err(err)?;
    }
    stage(temp.path())?;
    if fs::symlink_metadata(dest).is_ok() {
        return Err("Destination appeared during migration".into());
    }
    fs::rename(temp.path(), dest).map_err(err)?;
    #[cfg(unix)]
    fs::File::open(parent)
        .and_then(|d| d.sync_all())
        .map_err(err)?;
    Ok(())
}
pub fn run(args: &[String]) -> Result<()> {
    let [action, source, tail @ ..] = args else {
        return Err(HELP.into());
    };
    let path = Path::new(source);
    let (p, native) = match action.as_str() {
        "plan" | "import" => (legacy(path)?, true),
        "verify" | "restore" => verified(path)?,
        "export" | "backup" => (workspace_profile(path)?, action == "backup"),
        _ => return Err(HELP.into()),
    };
    if matches!(action.as_str(), "plan" | "verify") {
        if !tail.is_empty() {
            return Err(HELP.into());
        }
    } else {
        let [new] = tail else { return Err(HELP.into()) };
        let dest = Path::new(new);
        let parent = dest
            .parent()
            .filter(|v| !v.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        if path.is_dir()
            && parent
                .canonicalize()
                .map_err(err)?
                .starts_with(path.canonicalize().map_err(err)?)
        {
            return Err("Keep migration output outside its source directory".into());
        }
        publish(dest, |dir| {
            if action == "import" {
                let before = dir.join("before");
                fs::create_dir(&before).map_err(err)?;
                save_copy(&before, &p, false)?;
            }
            save_copy(dir, &p, native)
        })?;
    }
    println!(
        "{} OK, {} bookmarks. Reauthorize credentials and reconnect sessions. Sync remains off. Review changes since backup.",
        action,
        p.bookmarks.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancelled_or_failed_write_never_publishes() {
        let temp = tempfile::tempdir().unwrap();
        let dest = temp.path().join("copy");
        for msg in ["cancelled", "disk full"] {
            assert!(
                publish(&dest, |stage| {
                    write(&stage.join(SETTINGS), &json!({}))?;
                    Err(msg.into())
                })
                .is_err()
            );
            assert!(!dest.exists());
            assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
        }
    }
    #[test]
    fn interrupted_copy_and_link_are_not_restored() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        write(&dir.join(SETTINGS), &json!({})).unwrap();
        assert!(verified(dir).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.join(SETTINGS), dir.join(CONNECTIONS)).unwrap();
            assert!(legacy(dir).is_err());
        }
    }
}
