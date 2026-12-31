//! A pending native sync owns its settings until the user accepts the copy.
//! The marker is private, durable and replaced atomically, so a failed upload
//! or restart cannot turn a partial merge into live automation.
use super::*;
use crate::settings::{AiConfig, OutputRule, Settings, UiThemeMode};

/// Only include settings with a native source, review UI and commit path.
/// Other clients' keys pass through carry_over unchanged.
#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct NativeSettings {
    pub font_size: u8,
    pub ui_theme_mode: UiThemeMode,
    pub output_rules: Vec<OutputRule>,
    pub ai_config: AiConfig,
    pub auto_open_sftp: bool,
    pub log_file_name_template: String,
    pub zmodem_download_path: String,
}

impl From<&Settings> for NativeSettings {
    fn from(s: &Settings) -> Self {
        Self {
            font_size: s.font_size,
            ui_theme_mode: s.ui_theme_mode,
            output_rules: s.output_rules.clone(),
            ai_config: s.ai_config.clone(),
            auto_open_sftp: s.auto_open_sftp,
            log_file_name_template: s.log_file_name_template.clone(),
            zmodem_download_path: s.zmodem_download_path.clone(),
        }
    }
}

#[derive(Serialize, Deserialize)]
pub struct SettingsDraft {
    pub workspace: String,
    pub original: NativeSettings,
    pub proposed: NativeSettings,
}

impl SettingsDraft {
    pub fn new(workspace: String, original: NativeSettings) -> Self {
        Self {
            workspace,
            proposed: original.clone(),
            original,
        }
    }

    pub(super) fn load(app: &ServiceContext) -> Result<Self, String> {
        let bytes = fs::read(app.config_dir().join("pending-copy")).map_err(|e| e.to_string())?;
        serde_json::from_slice(&bytes).map_err(|e| e.to_string())
    }

    /// Run under the desktop staging lock. Keep the input to a retry in
    /// the draft, including a merge that precedes an upload conflict.
    pub fn merge_into_copy(app: &ServiceContext, patch: &Value) -> Result<bool, String> {
        let mut draft = Self::load(app)?;
        let mut merged = json!(draft.proposed);
        for (key, value) in merged.as_object_mut().unwrap() {
            if let Some(incoming) = patch.get(key) {
                *value = incoming.clone();
            }
        }
        let proposed: NativeSettings = serde_json::from_value(merged).map_err(|e| e.to_string())?;
        if proposed == draft.proposed {
            return Ok(false);
        }
        draft.proposed = proposed;
        crate::util::write_private_atomic(
            &app.config_dir().join("pending-copy"),
            &serde_json::to_vec(&draft).map_err(|e| e.to_string())?,
        )?;
        Ok(true)
    }

    /// Keep unrelated local edits. If a reviewed setting also changed here,
    /// require an explicit replacement. Display values live in the workspace.
    pub fn service_changes(&self, current: &Settings) -> (Settings, bool) {
        let mut next = current.clone();
        let mut conflict = false;
        macro_rules! merge {
            ($($field:ident),+) => {$(
                if self.original.$field != self.proposed.$field && current.$field != self.proposed.$field {
                    conflict |= self.original.$field != current.$field;
                    next.$field = self.proposed.$field.clone();
                }
            )+};
        }
        merge!(
            output_rules,
            ai_config,
            log_file_name_template,
            auto_open_sftp,
            zmodem_download_path
        );
        (next, conflict)
    }

    /// The workspace has its own writer lock and conflict checks. As in the
    /// preferences dialog, undo the settings write if those checks fail.
    pub fn commit(
        &self,
        app: &ServiceContext,
        replace: bool,
        persist: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        let current = settings::get_settings(app.clone())?;
        let (next, conflict) = self.service_changes(&current);
        if conflict && !replace {
            return Err(
                "Workspace changed since staging · Review before typing APPLY REPLACE".into(),
            );
        }
        if NativeSettings::from(&next) == NativeSettings::from(&current) {
            return persist();
        }
        if next.ai_config != current.ai_config {
            crate::ai::bind_legacy_api_key(app, &current.ai_config);
        }
        settings::save_settings(app.clone(), next)?;
        if let Err(error) = persist() {
            settings::save_settings(app.clone(), current)
                .map_err(|rollback| format!("{error} · Could not restore settings · {rollback}"))?;
            return Err(error);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_store_merges_into_the_draft_and_carries_unmanaged_keys_through() {
        let fixture = crate::testsupport::Fixture::new();
        let app = &fixture.context;
        let master = app.state::<MasterPasswordState>();
        let store = AppStore::staged(app, &master);
        let live = settings::get_settings(app.clone()).unwrap();
        let draft = SettingsDraft::new("source".into(), NativeSettings::from(&live));
        let file = app.config_dir().join("pending-copy");
        let patch = json!({"outputRules":[{"id":"a","name":"Alert","pattern":"hello"}],
                "allowRemoteSend":false,"shellPath":"foreign","fontFamily":"other"});
        assert!(store.apply_settings_subset(&patch).is_err());
        fs::write(&file, serde_json::to_vec(&draft).unwrap()).unwrap();
        let merged = store
            .merge_incoming_settings(Some(&json!({"fontFamily":"previous"})), &patch)
            .unwrap();
        assert!(merged.conflicts.is_empty());
        assert!(!merged.apply.contains_key("fontFamily"));
        assert!(store
            .apply_settings_subset(&Value::Object(merged.apply))
            .unwrap());
        assert!(!store.apply_settings_subset(&patch).unwrap());
        assert!(store
            .apply_settings_subset(&json!({"outputRules":1}))
            .is_err());
        let copy = store.settings_subset().unwrap();
        assert_eq!(copy["outputRules"][0]["name"], "Alert");
        assert!(copy.get("shellPath").is_none() && copy.get("allowRemoteSend").is_none());
        assert_eq!(
            json!(settings::get_settings(app.clone()).unwrap()),
            json!(live)
        );
        let mut outgoing = SyncPayload {
            settings: Some(copy),
            ..Default::default()
        };
        let remote = SyncPayload {
            settings: Some(json!({"fontFamily":"other","quickButtons":[{"id":"legacy"}]})),
            ..Default::default()
        };
        carry_over(&mut outgoing, &remote, &SyncConfig::default());
        let sent = outgoing.settings.unwrap();
        assert_eq!(sent["fontFamily"], "other");
        assert_eq!(sent["quickButtons"][0]["id"], "legacy");
    }
}
