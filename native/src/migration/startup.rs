//! First launch of the default workspace. Read the matching distribution only.
//! Explicit profiles and CLI imports must remain independent of live data.
use super::*;
use crate::transport::{MAC_SANDBOX, route::valid_pin};
use std::{env, path::PathBuf};

pub(crate) fn legacy_dir() -> Option<PathBuf> {
    let base = if cfg!(target_os = "macos") {
        PathBuf::from(env::var_os("HOME")?).join("Library/Application Support")
    } else if cfg!(windows) {
        PathBuf::from(env::var_os("APPDATA")?)
    } else {
        env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| env::var_os("HOME").map(|p| PathBuf::from(p).join(".config")))?
    };
    Some(base.join(if MAC_SANDBOX {
        "com.auraxlabs.auraterm"
    } else {
        "com.auraxlab.auraterm"
    }))
}

/// Only an explicit import in the command editor reads legacy snippets.
pub fn legacy_buttons() -> Result<Vec<Value>> {
    let dir = legacy_dir().ok_or("No legacy settings")?;
    let settings = optional(&dir.join(SETTINGS))?.ok_or("No legacy settings")?;
    Ok(settings["quickButtons"]
        .as_array()
        .cloned()
        .unwrap_or_default())
}

pub fn migrate_default(dest: &Path) -> Result<bool> {
    if let Some(dir) = legacy_dir() {
        migrate(&dir, dest)
    } else {
        Ok(false)
    }
}

fn optional(path: &Path) -> Result<Option<Value>> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(err(e)),
        Ok(_) => {
            regular(path)?;
            read(path).map(Some)
        }
    }
}

fn restore_pin(host: &mut Value, known: &Value) {
    if let Some(map) = host.as_object_mut() {
        map.remove("hostFingerprint");
    }
    let Some(name) = host["host"].as_str() else {
        return;
    };
    let port = host["port"].as_u64().unwrap_or(22);
    let scope = format!("{name}:{port}");
    // Only the local trust database is authoritative during migration.
    if let Some(fp) = known["hosts"][&scope].as_str().filter(|p| valid_pin(p)) {
        host["hostFingerprint"] = json!(fp);
    }
}

pub(crate) fn restore_route(config: &mut Value, known: &Value) {
    restore_pin(config, known);
    if let Some(jumps) = config.get_mut("jumpHosts").and_then(Value::as_array_mut) {
        for host in jumps {
            restore_pin(host, known)
        }
    }
}

fn migrate(dir: &Path, dest: &Path) -> Result<bool> {
    if dest.try_exists().map_err(err)? || !dir.try_exists().map_err(err)? {
        return Ok(false);
    }
    directory(dir)?;
    let settings = optional(&dir.join(SETTINGS))?;
    let bookmarks = optional(&dir.join(CONNECTIONS))?;
    if settings.is_none() && bookmarks.is_none() {
        return Ok(false);
    }
    let mut settings = settings.unwrap_or_else(|| json!({}));
    let mut bookmarks = bookmarks.unwrap_or_else(|| json!([]));
    let known = optional(&dir.join("ssh_known_hosts.json"))?.unwrap_or(Value::Null);
    for b in bookmarks
        .as_array_mut()
        .ok_or("Expected connections array")?
    {
        if b["protocol"].is_null() && b.is_object() {
            b["protocol"] = json!("ssh")
        }
        if b["protocol"] == "ssh" {
            restore_route(b, &known)
        }
    }
    let mut skipped = 0;
    if let Some(tabs) = settings
        .get_mut("workspaceState")
        .and_then(|s| s.get_mut("tabs"))
        .and_then(Value::as_array_mut)
    {
        let before = tabs.len();
        tabs.retain(|t| !matches!(t["session"]["protocol"].as_str(), Some("assist" | "relay")));
        skipped = before - tabs.len();
        for tab in tabs {
            let session = tab
                .get_mut("session")
                .filter(|s| s.is_object())
                .ok_or("Invalid workspace session")?;
            if session["protocol"] == "ssh" && session["sshConfig"].is_object() {
                restore_route(&mut session["sshConfig"], &known)
            }
            if session["protocol"] == "local" {
                // A legacy directory must not implicitly start a shell on upgrade.
                *session = json!({"protocol":"local","startOffline":true});
            }
        }
    }
    let count = |v: &Value| v.as_array().map_or(0, Vec::len);
    let unverified = bookmarks
        .as_array()
        .unwrap()
        .iter()
        .filter(|b| {
            b["protocol"] == "ssh"
                && (b["hostFingerprint"].is_null()
                    || b["jumpHosts"]
                        .as_array()
                        .is_some_and(|h| h.iter().any(|j| j["hostFingerprint"].is_null())))
        })
        .count();
    let mut report = json!({"checkHost":unverified,
        "offline":count(&settings["workspaceState"]["tabs"]),"skipped":skipped,
        "commands":count(&settings["quickButtons"]),"rules":count(&settings["outputRules"]),
        "restore":settings["restoreTabsOnStartup"]!=false});
    let mut profile = checked(settings, bookmarks)?;
    // Keep the report stable after later edits. Record allowlisted category
    // names only, never paths, values, connection details or key material.
    let copied = [
        ("language", &["language"][..]),
        (
            "display",
            &[
                "fontSize",
                "fontFamily",
                "scrollback",
                "uiThemeMode",
                "theme",
            ],
        ),
        (
            "keyboard",
            &[
                "ctrlCCopy",
                "copyOnSelect",
                "ctrlVPaste",
                "optionAsMeta",
                "osc52Copy",
                "middleClickPaste",
            ],
        ),
        ("input", &["showInputBar", "inputBarHeight"]),
        (
            "files",
            &[
                "autoOpenSftp",
                "logSavePath",
                "logFileNameTemplate",
                "zmodemDownloadPath",
            ],
        ),
    ]
    .into_iter()
    .filter_map(|(category, keys)| {
        keys.iter()
            .any(|key| !profile.settings[*key].is_null())
            .then_some(category)
    })
    .collect::<Vec<_>>();
    report["copied"] = json!(copied);
    report["bookmarks"] = json!(profile.bookmarks.len());
    profile.settings["nativeMigration"] = report;
    let doc =
        json!({"nativePreview":1,"settings":profile.settings,"connections":profile.bookmarks});
    let bytes = serde_json::to_vec_pretty(&doc).map_err(err)?;
    if bytes.len() > LIMIT {
        return Err("Migrated workspace exceeds 8 MiB".into());
    }
    let parent = dest.parent().ok_or("Missing workspace directory")?;
    fs::create_dir_all(parent).map_err(err)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent).map_err(err)?;
    tmp.write_all(&bytes).map_err(err)?;
    tmp.as_file().sync_all().map_err(err)?;
    Profile::load(tmp.path())?.restore()?;
    let _lock = crate::profile::write_lock(dest)?;
    match tmp.persist_noclobber(dest) {
        Ok(_) => Ok(true),
        Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(err(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn first_start_is_non_destructive_and_discards_secrets() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let out = dir.join("new/workspace.json");
        let settings = json!({"fontSize":18,"language":"zh-CN","inputHistory":["SENSITIVE"],"autoSync":true,"autoShareToCloud":true,"workspaceState":{"version":1,"tabs":[{"id":"a","session":{"protocol":"local","cwd":"SENSITIVE"}},{"id":"b","session":{"protocol":"relay"}}]}});
        let b = json!([{"id":"ssh1","host":"host","user":"demo","port":22,"password":"SENSITIVE","jumpHosts":[{"host":"jump","port":22,"user":"test","privateKey":"SENSITIVE"}]}, {"id":"transient","protocol":"assist"}]);
        let pin = format!("SHA256:{}", "B".repeat(43));
        write(&dir.join(SETTINGS), &settings).unwrap();
        write(&dir.join(CONNECTIONS), &b).unwrap();
        write(
            &dir.join("ssh_known_hosts.json"),
            &json!({"hosts":{"host:22":pin,"jump:22":pin}}),
        )
        .unwrap();
        assert!(migrate(dir, &out).unwrap());
        let p = Profile::load(&out).unwrap();
        assert_eq!(p.settings["language"], "zh-CN");
        assert_eq!(p.font_size(), 18.);
        assert_eq!(
            p.settings["nativeMigration"],
            json!({"copied":["language","display"],"bookmarks":1,"checkHost":0,"offline":1,"skipped":1,"commands":0,"rules":0,"restore":true})
        );
        assert_eq!(p.bookmarks.len(), 1);
        assert_eq!(p.bookmarks[0]["hostFingerprint"], pin);
        assert_eq!(p.bookmarks[0]["jumpHosts"][0]["hostFingerprint"], pin);
        let crate::transport::Endpoint::Ssh(route) =
            crate::transport::Endpoint::from_session(&p.bookmarks[0]).unwrap()
        else {
            panic!("missing SSH route")
        };
        assert_eq!(
            route.hosts().map(|h| h.host.as_str()).collect::<Vec<_>>(),
            ["jump", "host"]
        );
        assert_eq!(p.settings["autoShareToCloud"], false);
        assert_eq!(
            p.settings["workspaceState"]["tabs"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert!(!fs::read_to_string(&out).unwrap().contains("SENSITIVE"));
        assert_eq!(read(&dir.join(CONNECTIONS)).unwrap(), b);
        assert_eq!(read(&dir.join(SETTINGS)).unwrap(), settings);
        fs::write(&out, "existing").unwrap();
        assert!(!migrate(dir, &out).unwrap());
        assert_eq!(fs::read_to_string(&out).unwrap(), "existing");
    }
    #[test]
    fn corrupt_sources_are_retryable_and_one_file_is_enough() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let out = dir.join("new/workspace.json");
        assert!(!migrate(dir, &out).unwrap());
        fs::write(dir.join(SETTINGS), "{").unwrap();
        assert!(migrate(dir, &out).is_err());
        assert!(!out.exists());
        fs::write(
            dir.join(SETTINGS),
            r#"{"workspaceState":{"version":1,"tabs":[1]}}"#,
        )
        .unwrap();
        assert!(migrate(dir, &out).is_err());
        assert!(!out.exists());
        fs::write(dir.join(SETTINGS), r#"{"fontSize":19}"#).unwrap();
        assert!(migrate(dir, &out).unwrap());
        assert_eq!(Profile::load(&out).unwrap().font_size(), 19.);
    }
}
