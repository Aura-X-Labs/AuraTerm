#![cfg(feature = "workflows")]
use auraterm_native::{migration, profile::Profile, workflows::Workflows};
use auraterm_services::{
    self as svc, Manager,
    encryption::{self, MasterPasswordState},
};
use serde_json::{Value, json};
use std::{fs, path::Path};

fn command(action: &str, src: &Path, dst: &Path) -> Result<(), String> {
    migration::run(&[
        action.to_owned(),
        src.to_str().unwrap().to_owned(),
        dst.to_str().unwrap().to_owned(),
    ])
}
#[test]
fn stable_to_native_edit_to_stable_and_reauthorize() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let original = root.join("original");
    fs::create_dir(&original).unwrap();
    let mut s: Value = serde_json::from_str(include_str!("fixtures/settings.json")).unwrap();
    let mut b: Value = serde_json::from_str(include_str!("fixtures/connections.json")).unwrap();
    s["workspaceState"]["paneLayout"]["second"]["first"]["futureStyle"] = json!("中文");
    s["paneLayout"] = json!({"futureSetting":true});
    s["masterPasswordHash"] = json!("FAKE-LOCK");
    s["quickButtons"] = json!([]);
    s["allowRemoteSend"] = json!(true);
    b[1]["extension"] = json!({"color":"blue"});
    b[0]["password"] = json!("NOT-EXPORTED");
    fs::write(original.join("settings.json"), s.to_string()).unwrap();
    fs::write(original.join("connections.json"), b.to_string()).unwrap();
    let source = Workflows::new(original.clone());
    let state = source.app.state::<MasterPasswordState>();
    assert!(!encryption::credentials_accessible(&source.app, &state));
    assert!(encryption::resolve_secret(&source.app, &state).is_err());
    let preview = root.join("preview");
    command("import", &original, &preview).unwrap();
    let file = preview.join("workspace.json");
    let mut profile = Profile::load(&file).unwrap();
    let mut tabs = profile.restore().unwrap().unwrap();
    tabs.tabs[0].tree.resize(&[true], 0.74);
    profile.bookmarks[1]["name"] = json!("Changed");
    profile.settings["fontSize"] = json!(19);
    profile.save(&file, &tabs).unwrap();
    let exported = root.join("export");
    command("export", &file, &exported).unwrap();
    let target = Workflows::new(exported.clone());
    let restored = svc::settings::get_settings(target.app.clone()).unwrap();
    assert_eq!(restored.font_size, 19);
    assert!(!restored.auto_share_to_cloud && !restored.allow_remote_send);
    assert!(restored.master_password_hash.is_none());
    let old = restored.workspace_state.unwrap();
    assert_eq!(old["paneLayout"]["second"]["first"]["futureStyle"], "中文");
    assert_eq!(old["focusedPaneId"], "east");
    assert_eq!(old["paneLayout"]["splitId"], "base");
    assert_eq!(old["tabs"][0]["logPath"], "logs/a");
    assert_eq!(restored.pane_layout.unwrap()["futureSetting"], true);
    let loaded = svc::bookmarks(&target.app).unwrap();
    assert_eq!(loaded[1]["name"], "Changed");
    assert_eq!(loaded[1]["id"], "b");
    let raw = fs::read_to_string(exported.join("connections.json")).unwrap();
    assert!(raw.contains("blue") && !raw.contains("NOT-EXPORTED"));
    assert_eq!(
        fs::read_to_string(original.join("connections.json")).unwrap(),
        b.to_string()
    );
    assert_eq!(
        fs::read_to_string(original.join("settings.json")).unwrap(),
        s.to_string()
    );
    let backup = root.join("backup");
    command("backup", &file, &backup).unwrap();
    fs::write(backup.join("workspace.json"), "{}").unwrap();
    let dest = root.join("failed");
    assert!(command("restore", &backup, &dest).is_err());
    assert!(!dest.exists());
}
#[test]
fn duplicate_ids_are_not_silently_discarded() {
    let dir = tempfile::tempdir().unwrap();
    let sample = dir.path().join("workspace.json");
    fs::write(
        &sample,
        json!({"nativePreview":1,"settings":{},"connections":[{"id":"x"},{"id":"x"}]}).to_string(),
    )
    .unwrap();
    assert!(command("export", &sample, &dir.path().join("out")).is_err());
}
