use super::*;
use auraterm_native::{
    ssh::{BookmarkLogin, Vault},
    workflows::current,
};
use auraterm_services::{
    self as svc,
    settings::{self, AiConfig, LiveRelaySettings, OutputRule},
};
use zeroize::Zeroizing;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Action {
    SaveKey,
    ClearKey,
    TestAi,
    AutoUnlock,
    NativeUnlock,
    MigratePasswords,
    Change,
    Remove,
    Lock,
    Backup,
    Restore,
}
use self::Action::*;

// Only compare fields managed by this dialog. Sync owns the display copy,
// and master-password changes are protected separately by the service.
fn service_preferences(s: &settings::Settings) -> Value {
    json!([
        s.ai_config,
        s.output_rules,
        s.allow_remote_send,
        s.auto_share_to_cloud,
        s.live_relay,
        s.log_save_path,
        s.log_file_name_template,
        s.zmodem_download_path,
        s.auto_open_sftp
    ])
}

fn paths_and_sftp(data: &Value) -> Value {
    json!({"logSavePath": data["logSavePath"], "logFileNameTemplate": data["logFileNameTemplate"],
           "zmodemDownloadPath": data["zmodemDownloadPath"], "autoOpenSftp": data["autoOpenSftp"]})
}

impl Dialog {
    pub(super) fn load_services(&mut self, ui: &Ui) {
        self.data["canMigrate"] =
            json!(ui.legacy_login && !ui.imported && BookmarkLogin::has_legacy_passwords());
        self.data["canUnlock"] = json!(ui.master.enabled().is_some());
        self.data["nativeUnlock"] = json!(ui.native_master.enabled().is_some());
        self.data["nativeEnabled"] = json!(ui.native_master.enabled() == Some(true));
        if let Some(path) = &ui.path {
            self.data["protected"] = json!(Vault::new(path, ui.native_master.clone()).protected());
        }
        if let Some(flow) = current() {
            match settings::get_settings(flow.app.clone()) {
                Ok(settings) => {
                    self.data["savedServicePreferences"] = service_preferences(&settings);
                    self.data["savedPathsAndSftp"] = paths_and_sftp(&self.data);
                    self.data["hasKey"] =
                        json!(svc::ai::ai_has_api_key(flow.app.clone(), None, None));
                    self.data["aiConfig"] = json!(settings.ai_config);
                    self.data["outputRules"] = json!(settings.output_rules);
                    self.data["allowRemoteSend"] = json!(settings.allow_remote_send);
                    self.data["autoShareToCloud"] = json!(settings.auto_share_to_cloud);
                    self.data["liveRelay"] = json!(settings.live_relay);
                }
                Err(e) => self.message = e,
            }
        }
    }
    fn ai_config(&self) -> Result<AiConfig, String> {
        let mut ai: AiConfig =
            serde_json::from_value(self.data["aiConfig"].clone()).map_err(|e| e.to_string())?;
        ai.base_url = ai
            .base_url
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        if ai.enabled && (ai.model.trim().is_empty() || ai.max_tokens == Some(0)) {
            return Err("Check model and token limit".into());
        }
        if ai.enabled
            && !ai
                .base_url
                .as_deref()
                .map_or(ai.provider == "anthropic", |s| {
                    s.starts_with("https://") || s.starts_with("http://127.0.0.1:")
                })
        {
            return Err("Use HTTPS or a local loopback endpoint".into());
        }
        Ok(ai)
    }
    pub(super) fn validate_services(&self) -> Result<(), String> {
        self.ai_config()?;
        let _: LiveRelaySettings =
            serde_json::from_value(self.data["liveRelay"].clone()).map_err(|e| e.to_string())?;
        let rules: Vec<OutputRule> =
            serde_json::from_value(self.data["outputRules"].clone()).map_err(|e| e.to_string())?;
        for rule in rules {
            if rule.pattern.is_empty() {
                return Err("Enter a pattern".into());
            }
            if rule.is_regex {
                regex::RegexBuilder::new(&rule.pattern)
                    .size_limit(512 * 1024)
                    .build()
                    .map_err(|e| e.to_string())?;
            }
            for v in [rule.foreground, rule.background].into_iter().flatten() {
                if !v.is_empty() && color(&v).is_none() {
                    return Err("Use #RRGGBB".into());
                }
            }
        }
        Ok(())
    }
    pub(super) fn save_services(
        &self,
        persist: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        let Some(flow) = current() else {
            return persist();
        };
        let _lock = flow.staging()?;
        let app = flow.app.clone();
        let previous = settings::get_settings(app.clone())?;
        if self.data["savedServicePreferences"] != service_preferences(&previous) {
            return Err("Workspace changed on disk · Reopen before saving".into());
        }
        let mut s = previous.clone();
        s.ai_config = self.ai_config()?;
        s.output_rules =
            serde_json::from_value(self.data["outputRules"].clone()).map_err(|e| e.to_string())?;
        let before = &self.data["savedPathsAndSftp"];
        if before["logSavePath"] != self.data["logSavePath"] {
            s.log_save_path = strval(&self.data["logSavePath"]);
        }
        if before["logFileNameTemplate"] != self.data["logFileNameTemplate"] {
            s.log_file_name_template = strval(&self.data["logFileNameTemplate"]);
        }
        if before["zmodemDownloadPath"] != self.data["zmodemDownloadPath"] {
            s.zmodem_download_path = strval(&self.data["zmodemDownloadPath"]);
        }
        if before["autoOpenSftp"] != self.data["autoOpenSftp"] {
            s.auto_open_sftp = self.data["autoOpenSftp"] == true;
        }
        s.allow_remote_send = self.data["allowRemoteSend"] == true;
        s.auto_share_to_cloud = self.data["autoShareToCloud"] == true;
        s.live_relay =
            serde_json::from_value(self.data["liveRelay"].clone()).map_err(|e| e.to_string())?;
        if MAC_SANDBOX {
            s.live_relay.allow_open_shell = false;
        }
        s.live_relay.allow_remote_input = s.allow_remote_send;
        settings::save_settings(app.clone(), s.clone())?;
        // Do not activate new rules or permissions if the profile failed to save.
        if let Err(error) = persist() {
            settings::save_settings(app, previous)
                .map_err(|rollback| format!("{error} · Could not restore settings · {rollback}"))?;
            return Err(error);
        }
        if !s.allow_remote_send {
            flow.revoke();
        }
        svc::cloud_bridge::cloud_bridge_set_relay_policy(app.state(), s.live_relay)?;
        Ok(())
    }
    pub(super) fn service(
        &mut self,
        a: Action,
        ui: &Ui,
        cx: &mut Context<Desktop>,
    ) -> Result<(), String> {
        let flow = current().ok_or("No preview profile in this mode")?;
        let app = flow.app.clone();
        let native = ui.native_master.clone();
        let vault = Vault::new(
            ui.path.as_ref().ok_or("No preview profile in this mode")?,
            native.clone(),
        );
        let take = |d: &Self, k: &str, cx: &mut App| -> Zeroizing<String> {
            Zeroizing::new(
                d.fields
                    .iter()
                    .find(|(path, _)| path == k)
                    .map(|(_, f)| {
                        f.update(cx, |f, cx| {
                            cx.notify();
                            f.take_text()
                        })
                    })
                    .unwrap_or_default(),
            )
        };
        let mut ai = None;
        if matches!(a, SaveKey | ClearKey | TestAi) {
            ai = Some(self.ai_config()?);
        }
        if a == Lock {
            ui.master.lock();
            native.lock();
            self.message = "Credentials locked".into();
            return Ok(());
        }
        if a == MigratePasswords
            && (!ui.legacy_login || ui.imported || ui.path != profile::default_path())
        {
            return Err("No legacy settings".into());
        }
        let legacy = take(self, "/legacyMaster", cx);
        let destination = take(self, "/nativeMaster", cx);
        let lang = Language::from_settings(&ui.profile.settings);
        let key = take(self, "/apiKey", cx);
        let current = take(self, "/current", cx);
        let next = take(self, "/new", cx);
        let confirm = take(self, "/confirm", cx);
        let backup = take(self, "/backup", cx);
        let verify = take(self, "/backupConfirm", cx);
        if a == Change && next != confirm || a == Backup && backup != verify {
            return Err("Passwords do not match".into());
        }
        let dest = (a == Backup)
            .then(|| cx.prompt_for_new_path(std::path::Path::new("."), Some("AuraTerm.enc")));
        let source = (a == Restore).then(|| {
            cx.prompt_for_paths(gpui::PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: None,
            })
        });
        self.busy = true;
        cx.spawn(async move |view, cx| {
            let path = if let Some(req) = dest {
                req.await.ok().and_then(Result::ok).flatten()
            } else if let Some(req) = source {
                req.await
                    .ok()
                    .and_then(Result::ok)
                    .flatten()
                    .and_then(|mut v| v.pop())
            } else {
                None
            };
            let result = cx
                .background_executor()
                .spawn(async move {
                    let result = (|| -> Result<String, String> {
                        match a {
                            SaveKey => {
                                let ai = ai.unwrap();
                                svc::ai::ai_set_api_key(
                                    app.clone(),
                                    key.to_string(),
                                    Some(ai.provider),
                                    ai.base_url,
                                )?;
                            }
                            ClearKey => svc::ai::ai_clear_api_key(app.clone())?,
                            TestAi => {
                                let ai = ai.unwrap();
                                if !ai.enabled {
                                    return Err("Enable AI first".into());
                                }
                                svc::runtime().block_on(svc::ai::test_config(app.clone(), ai))?;
                            }
                            MigratePasswords => {
                                let report =
                                    BookmarkLogin::migrate_passwords(&legacy, &destination)?;
                                return Ok(format!(
                                    "{} {} · {} {} · {} {}",
                                    lang.tr("Migrated"),
                                    report.migrated,
                                    lang.tr("Unchanged"),
                                    report.unchanged,
                                    lang.tr("Failed"),
                                    report.failed
                                ));
                            }
                            Change => vault.change(&current, Some(&next))?,
                            Remove => vault.change(&current, None)?,
                            Backup | Restore => vault.backup(
                                &path.ok_or("Cancelled")?,
                                &current,
                                &backup,
                                a == Restore,
                            )?,
                            NativeUnlock => native.set_enabled(native.enabled() != Some(true))?,
                            _ => unreachable!(),
                        }
                        Ok("Done".into())
                    })();
                    (result, vault.protected(), native.enabled() == Some(true))
                })
                .await;
            let _ = view.update(cx, |d, cx| {
                if let Some(dialog) = &mut d.ui.preferences {
                    dialog.busy = false;
                    dialog.data["protected"] = json!(result.1);
                    dialog.data["nativeEnabled"] = json!(result.2);
                    if result.0.is_ok() && matches!(a, SaveKey | ClearKey) {
                        dialog.data["hasKey"] = json!(a == SaveKey);
                    }
                    dialog.message = result.0.unwrap_or_else(|error| error);
                    cx.notify()
                }
            });
        })
        .detach();
        Ok(())
    }
}
