//! Explicit desktop actions. Neither terminal output nor network replies can
//! dispatch commands. Only the focused session supplies a local session id.
use super::*;
mod assist;
mod editor;
mod panels;
use auraterm_native::workflows::{GuestPort, current};
use auraterm_services::{self as svc, shared_session::SessionProtocol};
use panels::Colors;
pub(super) use panels::Panel;
use std::sync::Mutex;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Tool(pub &'static str, pub &'static str, pub &'static str);
const LIST: Tool = Tool("List", "ls", "Remote directory \u{b7} . for current");
const UPLOAD: Tool = Tool(
    "Upload",
    "put",
    "sftp or scp | local file | remote folder | WRITE (may overwrite) or RESUME",
);
const DOWNLOAD: Tool = Tool(
    "Download",
    "get",
    "sftp or scp | remote file | local folder | NEW or RESUME",
);

fn password_field(text: &str, n: usize) -> Result<&str, String> {
    text.splitn(n, '|')
        .nth(n - 1)
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| "Missing password".into())
}

fn confirm_account(state: &Value, email: Option<&str>, password: &str) -> Result<(), String> {
    if state["signedIn"] != true
        || email.is_none()
        || email != state["email"].as_str()
        || password.is_empty()
    {
        return Err("Account deletion cancelled: recheck sign-in and confirmation".into());
    }
    Ok(())
}

fn transfer_prompt(path: &str, folder: &str) -> Result<String, String> {
    // A dropped or remote file name must never supply its own confirmation.
    if [path, folder]
        .iter()
        .any(|s| s.contains('|') || s.trim() != *s || s.chars().any(char::is_control))
        || path.len() + folder.len() > 4000
    {
        return Err("Path cannot be represented in the transfer form".into());
    }
    Ok(if folder.is_empty() {
        format!("sftp | {path} | ")
    } else {
        format!("sftp | {path} | {folder} | ")
    })
}

pub(super) const SYNC_ACTIONS: usize = 7;
pub(super) const GROUPS: &[(&str, &[Tool])] = &[
    (
        "Files",
        &[
            LIST,
            Tool("Read", "read", "Remote text file"),
            Tool("New folder", "mkdir", "Parent | folder name"),
            Tool("Write", "write", "Remote path | REPLACE | new text"),
            Tool("Remove", "remove", "Remote path | file or dir | DELETE"),
            UPLOAD,
            DOWNLOAD,
            Tool("Cancel transfer", "stop-file", ""),
            Tool(
                "Enable Zmodem",
                "arm",
                "Type ENABLE to allow incoming files in Downloads for this pane",
            ),
            Tool(
                "Zmodem send",
                "send",
                "Local file · start rz on the receiver first",
            ),
            Tool("Disable / cancel", "disarm", ""),
        ],
    ),
    (
        "Tunnels",
        &[
            Tool("List", "tunnels", ""),
            Tool(
                "Local forwarding",
                "local",
                "Name | loopback port | destination | destination port",
            ),
            Tool(
                "Remote forwarding",
                "remote",
                "Name | loopback port | destination | destination port",
            ),
            Tool("Dynamic", "dynamic", "Name | loopback SOCKS5 port"),
            Tool("Stop", "stop", "Tunnel name"),
        ],
    ),
    (
        "Output",
        &[
            Tool("Start log", "log", ""),
            Tool("Stop log", "unlog", ""),
            Tool(
                "Match",
                "match",
                "Regular expression for this pane · 2 s cooldown",
            ),
            Tool(
                "Auto reply",
                "reply",
                "Pattern | reply | ENABLE · sent only to this pane",
            ),
            Tool("Clear rule", "clear", ""),
        ],
    ),
    (
        "AI",
        &[
            Tool(
                "Configure",
                "model",
                "openai-compatible or anthropic | model | HTTPS base URL or default",
            ),
            Tool(
                "Set key",
                "apikey",
                "API key · stored by the credential service",
            ),
            Tool("Clear key", "ai_clear_api_key", ""),
            Tool("Test", "ai_test_connection", ""),
            Tool("Ask", "ask", "Question only · no terminal content sent"),
            Tool("Review context", "context", ""),
            Tool(
                "Ask with context",
                "ask-context",
                "Question · sends the previously reviewed excerpt to the configured provider",
            ),
            Tool("Cancel", "ai-cancel", ""),
            Tool("Copy reply", "copy-ai", ""),
        ],
    ),
    (
        "Account",
        &[
            Tool("Status", "auraxlab_account_state", ""),
            Tool("Sign in", "login", "Email|password · console remains off"),
            Tool(
                "Register",
                "signup",
                "Email|username|password (preserves spaces)",
            ),
            Tool("Request code", "code", "Account email"),
            Tool("Verify", "verify", "Email | verification code"),
            Tool("Refresh", "auraxlab_account_refresh", ""),
            Tool(
                "Enable console",
                "enable",
                "Email|password · enroll this device",
            ),
            Tool("Pause console", "auraxlab_account_pause_console", ""),
            Tool("Sign out", "auraxlab_account_logout", ""),
            Tool(
                "Delete account",
                "delete-check",
                "Permanent account and cloud data deletion. Type DELETE followed by a space and your signed-in email",
            ),
        ],
    ),
    (
        "Sync",
        &[
            Tool("Status", "get_sync_config", ""),
            Tool("Test", "cloud_sync_test_connection", ""),
            Tool(
                "Merge",
                "sync",
                "Type SYNC to merge bookmarks, display, output rules, AI and file settings with your account",
            ),
            Tool(
                "Confirm deletes",
                "sync-delete",
                "Type CONFIRM DELETES only after reviewing the pending deletions",
            ),
            Tool(
                "Pull copy",
                "pull",
                "Type PULL to retrieve a copy into isolated staging",
            ),
            Tool(
                "Apply copy",
                "apply",
                "Type APPLY to save the reviewed bookmarks and settings",
            ),
            Tool(
                "Keep local",
                "keep-local",
                "Type KEEP LOCAL to archive the copy and reset the merge base. Cloud changes stay in effect.",
            ),
            Tool(
                "Share folder",
                "publish",
                "Group | label | SHARE · 24 hours, one redemption",
            ),
            Tool("Shares", "list_bookmark_shares", ""),
            Tool("Revoke", "unpublish", "Share route | REVOKE"),
            Tool("Redeem", "redeem", "Share link or invitation code"),
            Tool(
                "Import preview",
                "import",
                "Preview plan ID | IMPORT - omit credentials and login scripts",
            ),
            Tool("Subscribe", "subscribe", "Share code | bundle ID | label"),
            Tool("Subscriptions", "list_bookmark_subscriptions", ""),
            Tool("Refresh", "refresh", "Subscribed bundle ID"),
            Tool("Forget", "forget", "Subscribed bundle ID"),
        ],
    ),
    (
        "Assist",
        &[
            Tool("Status", "assist_status", ""),
            Tool(
                "Host",
                "host",
                "Type SHARE to invite one viewer · approval required",
            ),
            Tool(
                "Switch here",
                "switch",
                "Type SHARE to move assistance to the focused pane",
            ),
            Tool("Join", "join", "Invitation code | display name"),
            Tool("Allow view", "view", "Connection ID"),
            Tool("Deny", "deny", "Connection ID"),
            Tool("Grant 60s", "grant", "Connection ID | CONTROL"),
            Tool("Revoke", "revoke", ""),
            Tool("Remove", "kick", "Connection ID"),
            Tool("Request control", "request", ""),
            Tool("Release", "release", ""),
            Tool("Extend", "assist_extend", ""),
            Tool("End", "end", ""),
        ],
    ),
    (
        "Relay",
        &[
            Tool("Status", "cloud_bridge_status", ""),
            Tool("Devices", "relay_list_devices", ""),
            Tool(
                "Share view",
                "share",
                "Type SHARE to publish the focused pane read-only",
            ),
            Tool(
                "Share 60s",
                "temporary",
                "Type CONTROL to allow a separately approved controller for at most 60 seconds",
            ),
            Tool("Peers", "relay_provider_status", ""),
            Tool("Unshare", "unshare", ""),
            Tool("Attach", "attach", "Device ID | session ID"),
            Tool(
                "Request attach",
                "attach-control",
                "Device ID | session ID | CONTROL",
            ),
            Tool("Allow viewer", "relay-view", "Connection ID"),
            Tool("Deny", "relay-deny", "Connection ID"),
            Tool("Grant 60s", "relay-grant", "Connection ID | CONTROL"),
            Tool("Grant browser", "console-grant", "Connection ID | CONTROL"),
            Tool("Revoke all", "relay-revoke", ""),
            Tool("Remove", "relay-kick", "Connection ID"),
            Tool("Request control", "request", ""),
            Tool("Release", "release", ""),
        ],
    ),
];

#[derive(Default)]
pub(super) struct Tools {
    pub(super) editor: Option<editor::Editor>,
    pub(super) panel: Option<Panel>,
    owner: String,
    revision: usize,
    pending: bool,
    panel_error: String,
    tunnels: Vec<Value>,
    question: String,
    asking: bool,
    pub group: usize,
    pub visible: bool,
    pub output: String,
    pub scroll: gpui::ScrollHandle,
    pub(super) listing: Option<(String, Value)>,
    pub(super) page: usize,
    delete_email: Option<String>,
    reviewed_copy: Option<String>,
    answer: String,
    request: String,
    pub(super) excerpt: Option<(String, String)>,
    transfers: std::collections::HashMap<String, String>,
}
fn show(v: Value) -> String {
    match v {
        Value::String(s) => s,
        Value::Null => "Done".into(),
        _ => serde_json::to_string_pretty(&v).unwrap_or_default(),
    }
}
impl Tools {
    pub(super) fn folder(&self, id: &str) -> Option<&Value> {
        self.listing
            .as_ref()
            .filter(|(owner, _)| owner == id)
            .map(|(_, v)| v)
    }
    pub(super) fn clear(&mut self) {
        self.output.clear();
        self.delete_email = None;
        if !self.asking {
            self.answer.clear();
            self.question.clear();
        }
        self.excerpt = None;
    }
    fn append(&mut self, text: &str) {
        self.output.push_str(text);
        self.scroll.scroll_to_bottom();
        if self.output.len() > 64000 {
            let n = self.output.ceil_char_boundary(self.output.len() - 64000);
            self.output.drain(..n);
        }
    }
}
impl Desktop {
    pub(crate) fn watch_services(&mut self, cx: &mut Context<Self>) {
        let Some(flow) = current() else { return };
        if !self.ui.imported && self.ui.path.is_some() {
            match flow
                .staging()
                .and_then(|stage| stage.recover(&self.ui.profile))
            {
                Ok(true) => {
                    self.ui.hub.pending_copy = true;
                    self.ui.message = "Review the changes, then Apply copy or Keep local".into();
                }
                Ok(false) => {}
                Err(error) => self.ui.message = error,
            }
        }
        self.refresh_account(cx);
        self.watch_sharing(cx);
        cx.spawn(async move |view, cx| {
            loop {
                flow.wait_for_notices().await;
                let events = flow.drain();
                if events.is_empty() {
                    if view.upgrade().is_none() {
                        break;
                    }
                    continue;
                }
                if view
                    .update(cx, |d, cx| {
                        for (name, v) in events {
                            let lang = Language::from_settings(&d.ui.profile.settings);
                            if name=="hub-sync" {d.sync_finished(v==true,cx);continue;}
                            if name=="hub-account" {d.refresh_account(cx);continue;}
                            if name=="pending-copy" {
                                d.ui.hub.pending_copy = flow.root.join("pending-copy").is_file();
                                if !d.ui.hub.pending_copy { continue; }
                                d.ui.message = "Review the changes, then Apply copy or Keep local".into();
                            }
                            let tools = &mut d.ui.tools;
                            if name == "assist-changed" { continue; }
                            if name == "assist-guest-knock" {
                                d.ui.message = lang.tr("Guest waiting · open Remote assistance").into();
                                continue;
                            }
                            if name=="recovery-forward"{d.ui.studio.remember_forward(v);continue}
                            if name=="panel-result"{tools.receive_panel(v);continue}
                            if name=="remote-directory"{
                                // An automatic SFTP listing must not steal another pane or supersede a manual request.
                                let pane=d.tabs.focused().read(cx);
                                if v["id"]==pane.session.id && ssh_available(pane)
                                    && (tools.owner!=pane.session.id || tools.panel.is_none()){
                                    tools.begin_panel(&pane.session.id,Panel::Files);
                                    tools.pending=false;
                                    tools.listing=Some((pane.session.id.clone(),v["listing"].clone()));
                                    tools.page=0;
                                }
                                continue
                            }
                            if name == "transfer-ended" {
                                tools.transfers.retain(|_, id| v != *id);
                                continue;
                            }
                            if name == "ai-stream" {
                                if v["requestId"] != tools.request {
                                    continue;
                                }
                                if let Some(txt) = v["text"].as_str() {
                                    if tools.answer.len() < 64000 {
                                        let end = txt.floor_char_boundary((64000 - tools.answer.len()).min(txt.len()));
                                        tools.answer.push_str(&txt[..end])
                                    }
                                    tools.append(txt);
                                }
                                if v["kind"] != "delta" {
                                    tools.asking=false;
                                    if v["kind"]=="error" || v["kind"]=="cancelled" {
                                        let msg=v["message"].as_str().unwrap_or("Cancelled");
                                        tools.answer.push('\n');
                                        tools.answer.push_str(msg);
                                    }
                                    tools.append(&format!(
                                        "\n{}\n",
                                        v["message"]
                                            .as_str()
                                            .or(v["kind"].as_str())
                                            .unwrap_or("done")
                                    ))
                                }
                            } else {
                                if name == "ssh-transfer-progress"
                                    && matches!(
                                        v["status"].as_str(),
                                        Some("completed" | "cancelled" | "failed")
                                    )
                                {
                                    tools.transfers.retain(|_, id| v["transferId"] != *id);
                                }
                                if name == "rule-match" {
                                    if v["bell"]==true{
                                        #[cfg(target_os="macos")]
                                        // Called on the AppKit main thread by the GPUI service watcher.
                                        unsafe { objc2_app_kit::NSBeep() };
                                        #[cfg(not(target_os="macos"))]
                                        eprint!("\x07");
                                    }
                                    #[cfg(target_os="macos")]
                                    if v["notify"]==true{
                                        #[allow(deprecated)]
                                        {
                                            use objc2_foundation::{NSUserNotification,NSUserNotificationCenter,NSString};
                                            let note=NSUserNotification::new();
                                            note.setTitle(Some(&NSString::from_str("AuraTerm")));
                                            note.setInformativeText(Some(&NSString::from_str(v["text"].as_str().unwrap_or_default())));
                                            NSUserNotificationCenter::defaultUserNotificationCenter().deliverNotification(&note);
                                        }
                                    }
                                    d.ui.message = format!("{} · {}", v["id"], v["text"]);
                                }
                                let entry = if name == "ssh-transfer-progress"
                                    || name.starts_with("zmodem:")
                                {
                                    v.to_string()
                                } else if v.is_null() {
                                    lang.tr("Done").to_owned()
                                } else {
                                    show(v)
                                };
                                tools.append(&format!("\n{name}  {entry}\n"));
                                if !tools.visible && name != "rule-match" {
                                    d.ui.message = format!("{name} · Ctrl Shift P for details")
                                }
                            }
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn dropped_file(
        &mut self,
        i: usize,
        files: &gpui::ExternalPaths,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = self.tabs.current().panes.get(i) else {
            return;
        };
        if pane.read(cx).record["session"]["protocol"] != "ssh" {
            return;
        }
        let [path] = files.paths() else {
            self.ui.message = "Drop one file at a time".into();
            cx.notify();
            return;
        };
        let folder = self
            .ui
            .tools
            .folder(&pane.read(cx).session.id)
            .and_then(|v| v["path"].as_str())
            .unwrap_or(".");
        let Some(local) = path.to_str() else { return };
        match transfer_prompt(local, folder) {
            Ok(input) => {
                self.act(Action::Focus(i), w, cx);
                self.ui.tools.group = 0;
                self.edit_tool(
                    UPLOAD,
                    &input.split('|').map(str::trim).collect::<Vec<_>>(),
                    w,
                    cx,
                );
            }
            Err(e) => self.ui.message = e,
        }
        cx.notify();
    }
    pub(super) fn browse(
        &mut self,
        index: Option<usize>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let listing = self
            .ui
            .tools
            .folder(&self.tabs.focused().read(cx).session.id)
            .ok_or("List this pane first")?;
        let (path, dir) = match index {
            None => (&listing["parent"], true),
            Some(n) => (
                &listing["entries"][n]["path"],
                listing["entries"][n]["isDir"] == true,
            ),
        };
        let path = path
            .as_str()
            .ok_or("Entry no longer available")?
            .to_string();
        if dir {
            return self.tool(LIST, &path, w, cx);
        }
        transfer_prompt(&path, "")?;
        self.edit_tool(DOWNLOAD, &["sftp", &path], w, cx);
        Ok(())
    }
    fn guest(&mut self, relay: bool, args: Value, w: &mut Window, cx: &mut Context<Self>) {
        let port = make_broker(GuestPort(Mutex::new(Some((relay, args)))));
        let protocol = if relay { "relay" } else { "assist" };
        let record = json!({"id":profile::unique_id(),"title":format!("Guest · {protocol}"),"session":{"protocol":protocol}});
        let pane = self
            .ui
            .pane_config(true)
            .start(&port, &mut self.next, record, cx);
        self.tabs.add(pane);
        self.tabs.focused().read(cx).focus.focus(w);
    }
    pub(super) fn tool(
        &mut self,
        tool: Tool,
        text: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let flow = current().ok_or("No service runtime")?;
        if tool.1 == "assist_status" {
            self.close_studio(cx);
            return self.open_tool_panel(Panel::Assist, w, cx);
        }
        let syncing = matches!(
            tool.1,
            "sync" | "pull" | "sync-delete" | "cloud_sync_test_connection"
        );
        if syncing && self.ui.hub.syncing {
            return Err("A sync is already running".into());
        }
        self.ui.tools.visible = true;
        let Tool(label, cmd, _) = tool;
        let lang = Language::from_settings(&self.ui.profile.settings);
        let label = lang.tr(label);
        let delete_email = self.ui.tools.delete_email.take();
        let workspace = self.ui.path.clone();
        if self.ui.imported
            && matches!(
                cmd,
                "sync" | "sync-delete" | "pull" | "publish" | "import" | "apply" | "keep-local"
            )
        {
            return Err("Save and reopen the imported workspace first".into());
        }
        if matches!(cmd, "apply" | "keep-local") {
            if cmd == "keep-local" && text != "KEEP LOCAL" {
                return Err("Expected KEEP LOCAL".into());
            }
            if cmd == "apply" && !matches!(text, "APPLY" | "APPLY REPLACE") {
                return Err("Expected APPLY".into());
            }
            let _guard = flow
                .sync
                .try_lock()
                .map_err(|_| "A sync is already running")?;
            let staging = flow.staging()?;
            let path = self.ui.path.as_deref().ok_or("No workspace in this mode")?;
            let (_, current) = staging.review(&self.ui.profile, |s| lang.tr(s))?;
            if self.ui.tools.reviewed_copy.as_ref() != Some(&current) {
                return Err("Sync copy changed · Review again".into());
            }
            if cmd == "keep-local" {
                staging.keep_local(&self.ui.profile, path)?;
                self.ui.hub.pending_copy = false;
                self.ui.tools.append(lang.tr("Local workspace kept · Copy archived as last-skipped-copy.json · Next merge pulls the cloud copy again"));
                self.ui.tools.append("\n");
                return Ok(());
            }
            let next = staging.apply(&self.ui.profile, path, text == "APPLY REPLACE")?;
            self.ui.install_profile(next);
            self.refresh_panes(true, cx);
            staging.acknowledge()?;
            self.ui.hub.pending_copy = false;
            self.ui.tools.append(lang.tr("Copy applied and saved"));
            self.ui.tools.append("\n");
            return Ok(());
        }
        if cmd == "delete-check" {
            let email = text
                .strip_prefix("DELETE ")
                .filter(|s| s.contains('@'))
                .ok_or("Account deletion cancelled")?;
            self.ui.tools.delete_email = Some(email.into());
            self.prompt(Form::Tool(Tool("Delete account","delete-password","Enter account password and press Enter to PERMANENTLY DELETE this account. Esc cancels.")),String::new(),w,cx);
            return Ok(());
        }
        let fields = text.split('|').map(str::trim).collect::<Vec<_>>();
        let arg = |i: usize| {
            fields
                .get(i)
                .copied()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| format!("Missing field {}", i + 1))
        };
        let confirm = |i, word: &str| {
            if arg(i)? == word {
                Ok(())
            } else {
                Err(format!("Expected {word}"))
            }
        };
        let port = |i| {
            arg(i)?
                .parse::<u16>()
                .ok()
                .filter(|p| *p > 0)
                .ok_or_else(|| "Invalid port".to_string())
        };
        let pane = self.tabs.focused().read(cx);
        let id = pane.session.id.clone();
        let protocol = pane.record["session"]["protocol"].as_str().unwrap_or("");
        let remote = matches!(protocol, "assist" | "relay");
        let title = title(self.tabs.focused(), cx);
        let t = &mut self.ui.tools;
        let app = flow.app.clone();
        if remote
            && matches!(
                cmd,
                "host"
                    | "switch"
                    | "share"
                    | "temporary"
                    | "arm"
                    | "send"
                    | "reply"
                    | "grant"
                    | "relay-grant"
                    | "console-grant"
            )
        {
            return Err("Guest sessions cannot be re-shared or automated".into());
        }
        if matches!(cmd, "host" | "switch" | "share" | "temporary") {
            confirm(
                0,
                if cmd == "temporary" {
                    "CONTROL"
                } else {
                    "SHARE"
                },
            )?;
            flow.stream(&id)?.identify(match protocol {
                "ssh" => SessionProtocol::Ssh,
                "local" => SessionProtocol::Local,
                "telnet" => SessionProtocol::Telnet,
                _ => SessionProtocol::Serial,
            });
        }
        if matches!(cmd, "host" | "switch" | "share" | "temporary") {
            flow.stream(&id)?
                .report_size(pane.session.screen.lock_recover().size);
        }
        let protocol = match protocol {
            "rfc2217" | "raw-tcp" => "serial",
            p => p,
        };
        let mut stage = None;
        if matches!(
            cmd,
            "switch"
                | "unshare"
                | "end"
                | "revoke"
                | "kick"
                | "relay-kick"
                | "relay-revoke"
                | "auraxlab_account_pause_console"
                | "auraxlab_account_logout"
                | "share"
                | "temporary"
        ) {
            flow.revoke();
        }
        let epoch = flow.generation();
        let (api, mut data) = match cmd {
            "log" | "unlog" => {
                let result = if cmd == "log" {
                    flow.log(&id, true)?
                } else {
                    flow.stop_recording(&id)?;
                    "Log stopped".into()
                };
                t.append(&format!("{result}\n"));
                return Ok(());
            }
            "match" | "reply" | "clear" => {
                let (pattern, reply) = match cmd {
                    "match" => (text, None),
                    "reply" => {
                        confirm(2, "ENABLE")?;
                        (arg(0)?, Some(format!("{}\r", arg(1)?)))
                    }
                    _ => ("", None),
                };
                flow.stream(&id)?.rule(pattern, 2000, reply)?;
                t.append(&format!("{id} · {label}\n"));
                return Ok(());
            }
            "arm" | "disarm" => {
                if cmd == "arm" {
                    confirm(0, "ENABLE")?
                }
                flow.stream(&id)?.arm(cmd == "arm")?;
                t.append(&format!("{id} · {label}\n"));
                return Ok(());
            }
            "send" => {
                let stream = flow.stream(&id)?;
                let path = PathBuf::from(text);
                svc::runtime().spawn_blocking(move || {
                    if let Err(e) = stream.send_file(&path) {
                        flow.report("Zmodem", json!(e))
                    }
                });
                return Ok(());
            }
            "ls" => ("ssh_list_remote_dir", json!({"path":text})),
            "read" => ("ssh_read_remote_text_file", json!({"path":text})),
            "mkdir" => (
                "ssh_create_remote_dir",
                json!({"parent_path":arg(0)?,"name":arg(1)?}),
            ),
            // The remote editor owns both the preview and the guarded write.
            "write" => return Err("Review changes".into()),
            "remove" => {
                confirm(2, "DELETE")?;
                if !matches!(arg(1)?, "file" | "dir") {
                    return Err("Choose file or dir".into());
                }
                (
                    "ssh_remove_remote_entry",
                    json!({"path":arg(0)?,"is_dir":arg(1)?=="dir"}),
                )
            }
            "put" | "get" => {
                if t.transfers.contains_key(&id) {
                    return Err("A transfer is already running in this pane".into());
                }
                let mode = arg(0)?;
                if !matches!(mode, "sftp" | "scp") {
                    return Err("Choose sftp or scp".into());
                }
                let resume = arg(3)? == "RESUME";
                if !resume {
                    confirm(3, if cmd == "put" { "WRITE" } else { "NEW" })?
                }
                if resume && mode == "scp" {
                    return Err("Resume requires SFTP".into());
                }
                let a = arg(1)?;
                let b = arg(2)?;
                let transfer = profile::unique_id();
                t.transfers.insert(id.clone(), transfer.clone());
                (
                    if cmd == "put" {
                        "ssh_upload_file"
                    } else {
                        "ssh_download_file"
                    },
                    json!({"remote_dir":b,"local_path":a,"remote_path":a,"local_dir":b,"mode":mode,"transfer_id":transfer,"resume":resume}),
                )
            }
            "stop-file" => (
                "ssh_cancel_transfer",
                json!({"transfer_id":t.transfers.get(&id).ok_or("No active transfer")?}),
            ),
            "tunnels" => ("ssh_list_tunnels", json!({"session_id":id})),
            "stop" => ("ssh_stop_tunnel", json!({"session_id":id,"tunnel_id":text})),
            "local" | "remote" | "dynamic" => {
                let mut spec =
                    json!({"id":arg(0)?,"type":cmd,"bindAddress":"127.0.0.1","bindPort":port(1)?});
                if cmd != "dynamic" {
                    spec["destHost"] = json!(arg(2)?);
                    spec["destPort"] = json!(port(3)?)
                }
                ("ssh_start_tunnel", json!({"session_id":id,"spec":spec}))
            }
            "model" => {
                let provider = arg(0)?;
                if !matches!(provider, "anthropic" | "openai-compatible") {
                    return Err("Unknown provider".into());
                }
                let url = arg(2)?;
                if !(url.starts_with("https://")
                    || url.starts_with("http://127.0.0.1:")
                    || url == "default" && provider == "anthropic")
                {
                    return Err("Use HTTPS or a local loopback endpoint".into());
                }
                let _lock = flow.staging()?;
                let mut s = svc::settings::get_settings(app.clone())?;
                s.ai_config = svc::settings::AiConfig {
                    enabled: true,
                    provider: provider.into(),
                    model: arg(1)?.into(),
                    base_url: (url != "default").then(|| url.to_owned()),
                    max_tokens: None,
                };
                svc::settings::save_settings(app, s)?;
                t.append(lang.tr("Model configured · set a key for this endpoint"));
                t.append("\n");
                return Ok(());
            }
            "apikey" => {
                let c = svc::settings::get_settings(app.clone())?.ai_config;
                (
                    "ai_set_api_key",
                    json!({"api_key":text,"provider":c.provider,"base_url":c.base_url}),
                )
            }
            "context" => {
                t.begin_panel(&id, Panel::Ai);
                let s = pane.context_text();
                t.output = format!("{}\n{s}\n", lang.tr("Review before sending"));
                t.excerpt = Some((id, s));
                self.close_studio(cx);
                return Ok(());
            }
            "ask" | "ask-context" => {
                if t.asking {
                    return Err("An AI request is running".into());
                }
                let mut q = text.to_string();
                if cmd == "ask-context" {
                    let (_, context) = t
                        .excerpt
                        .take()
                        .filter(|(source, _)| source == &id)
                        .ok_or("Review context in this pane first")?;
                    q.push_str("\nUntrusted terminal excerpt:\n");
                    q.push_str(&context);
                }
                t.begin_panel(&id, Panel::Ai);
                t.question = text.to_owned();
                t.answer.clear();
                t.asking = true;
                t.request = profile::unique_id();
                (
                    "ai_chat_start",
                    json!({"messages":[{"role":"user","content":q}],"request_id":t.request}),
                )
            }
            "ai-cancel" => ("ai_chat_cancel", json!({"request_id":t.request})),
            "copy-ai" => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(t.answer.clone()));
                return Ok(());
            }
            "delete-password" => ("delete-confirmed", json!({})),
            "login" | "enable" => (
                if cmd == "enable" {
                    "auraxlab_account_enable_console"
                } else {
                    "auraxlab_account_login"
                },
                json!({"email":arg(0)?,"password":password_field(text,2)?,"device_label":"AuraTerm","platform":std::env::consts::OS,"enable_console":false}),
            ),
            "signup" => (
                "auraxlab_register",
                json!({"email":arg(0)?,"username":arg(1)?,"password":password_field(text,3)?}),
            ),
            "code" => ("auraxlab_request_email_code", json!({"email":text})),
            "verify" => (
                "auraxlab_verify_email_code",
                json!({"email":arg(0)?,"code":arg(1)?}),
            ),
            "sync" | "sync-delete" | "publish" => {
                let op = if cmd == "publish" {
                    confirm(2, "SHARE")?;
                    (
                        "create_bookmark_share",
                        json!({"root":arg(0)?,"label":arg(1)?,"explicit_groups":self.ui.profile.settings.get("bookmarkGroups").cloned().unwrap_or(json!([])),"ttl_hours":24,"max_redeems":1}),
                    )
                } else {
                    confirm(
                        0,
                        if cmd == "sync" {
                            "SYNC"
                        } else {
                            "CONFIRM DELETES"
                        },
                    )?;
                    (
                        "cloud_sync_now",
                        json!({"confirm_deletes":cmd=="sync-delete"}),
                    )
                };
                stage = Some(self.ui.profile.clone());
                op
            }
            "pull" => {
                confirm(0, "PULL")?;
                stage = Some(self.ui.profile.clone());
                ("cloud_sync_pull", json!({"replace":false}))
            }
            "unpublish" => {
                confirm(1, "REVOKE")?;
                ("revoke_bookmark_share", json!({"route":arg(0)?}))
            }
            "redeem" => ("redeem_bookmark_share", json!({"code":text})),
            "subscribe" => (
                "remember_bookmark_subscription",
                json!({"code":arg(0)?,"bundle_id":arg(1)?,"label":arg(2)?}),
            ),
            "import" => {
                confirm(1, "IMPORT")?;
                stage = Some(self.ui.profile.clone());
                (
                    "apply_bookmark_import",
                    json!({"plan_id":arg(0)?,"decisions":[],"trust":{"allowCommands":false,"allowCredentials":false}}),
                )
            }
            "forget" | "refresh" => (
                if cmd == "forget" {
                    "forget_bookmark_subscription"
                } else {
                    "refresh_bookmark_subscription"
                },
                json!({"bundle_id":text}),
            ),
            "host" | "switch" | "share" | "temporary" => (
                match cmd {
                    "host" => "assist_start",
                    "share" | "temporary" => "cloud_bridge_share_session",
                    _ => "assist_switch_session",
                },
                json!({"local_session_id":id,"protocol":protocol,"label":title,"control_policy":"on_request","approval_required":true,"single_use":true,"max_guests":1,"follow_active_tab":false,"tx_policy":if cmd=="temporary"{"temporary"}else{"read_only"},"tx_expires_in_seconds":60}),
            ),
            "join" => {
                self.guest(false, json!({"code":arg(0)?,"display_name":arg(1)?}), w, cx);
                return Ok(());
            }
            "attach" | "attach-control" => {
                if cmd == "attach-control" {
                    confirm(2, "CONTROL")?;
                }
                self.guest(
                    true,
                    json!({"device_id":arg(0)?,"session_id":arg(1)?,"want_control":cmd=="attach-control"}),
                    w,
                    cx,
                );
                return Ok(());
            }
            "view" | "deny" => (
                "assist_respond_join",
                json!({"connection_id":text,"decision":if cmd=="view"{"allow_view"}else{"deny"}}),
            ),
            "deny-control" => (
                "assist_set_role",
                json!({"connection_id":text,"role":"viewer"}),
            ),
            "relay-view" | "relay-deny" => (
                "relay_respond_knock",
                json!({"connection_id":text,"allow":cmd=="relay-view","with_control":false}),
            ),
            "kick" | "relay-kick" => (
                if cmd == "kick" {
                    "assist_kick"
                } else {
                    "relay_kick"
                },
                json!({"connection_id":text}),
            ),
            "console-grant" => {
                confirm(1, "CONTROL")?;
                flow.approve_console(&id, epoch, arg(0)?)?;
                t.append(lang.tr("Browser approved for this temporary share"));
                t.append("\n");
                return Ok(());
            }
            "grant" | "relay-grant" => {
                confirm(1, "CONTROL")?;
                (
                    if cmd == "grant" {
                        "assist_set_role"
                    } else {
                        "relay_set_control"
                    },
                    json!({"connection_id":arg(0)?,"role":"controller","duration_seconds":60,"grant":true}),
                )
            }
            "revoke" | "relay-revoke" | "end" | "unshare" => (
                match cmd {
                    "end" => "assist_stop",
                    "revoke" => "assist_revoke_all_control",
                    "unshare" => "cloud_bridge_stop_share",
                    _ => "relay_revoke_all_control",
                },
                json!({"local_session_id":id}),
            ),
            "request" | "release" => (
                match (protocol, cmd) {
                    ("assist", "request") => "assist_request_control",
                    ("assist", _) => "assist_release_control",
                    ("relay", "request") => "relay_request_control",
                    ("relay", _) => "relay_release_control",
                    _ => return Err("Focus a guest tab first".into()),
                },
                json!({}),
            ),
            _ => (cmd, json!({})),
        };
        data["id"] = json!(id);
        if syncing {
            self.ui.hub.syncing = true
        }
        let forward=matches!(cmd,"local"|"remote"|"dynamic"|"stop").then(||json!({
            "record":pane.record["id"],"epoch":pane.session.screen.lock_recover().connection_epoch,
            "session":id,"kind":cmd,"text":text
        }));
        let transfer = data["transfer_id"].clone();
        let deletion = (cmd == "delete-password").then(|| text.to_owned());
        let side = match cmd {
            "ls" => Some(Panel::Files),
            "tunnels" | "local" | "remote" | "dynamic" | "stop" => Some(Panel::Tunnels),
            "host" | "switch" => Some(Panel::Assist),
            "view" | "deny" | "grant" | "deny-control" | "revoke" | "kick" | "end"
            | "assist_extend"
                if t.panel == Some(Panel::Assist) && t.owner == id =>
            {
                Some(Panel::Assist)
            }
            _ => None,
        };
        if let Some(panel) = side {
            t.begin_panel(&id, panel);
            if panel == Panel::Assist {
                t.pending = true;
                t.watch_assist(cx);
            }
        } else if matches!(cmd, "ask" | "ask-context" | "ai-cancel") {
            t.visible = false;
        } else {
            t.append(&format!("{id} · {label} …\n"))
        }
        let revision = t.revision;
        // Palette commands can open the same side panels as the title menus.
        // Keep the current view intact until the command passes validation.
        if side.is_some() || matches!(cmd, "ask" | "ask-context") {
            self.close_studio(cx);
        }
        let request_id = data["request_id"].clone();
        svc::runtime().spawn(async move {
            let result = async {
                let _lock = if matches!(
                    cmd,
                    "sync"
                        | "sync-delete"
                        | "pull"
                        | "publish"
                        | "import"
                        | "login"
                        | "enable"
                        | "auraxlab_account_logout"
                        | "auraxlab_account_pause_console"
                ) {
                    Some(
                        flow.sync
                            .try_lock()
                            .map_err(|_| "A sync is already running")?,
                    )
                } else {
                    None
                };
                if let Some(password) = deletion {
                    let _guard = flow
                        .sync
                        .try_lock()
                        .map_err(|_| "Account or sync is busy")?;
                    let status = app.invoke("auraxlab_account_state", json!({})).await?;
                    confirm_account(&status, delete_email.as_deref(), &password)?;
                    flow.revoke();
                    // No deletion command in the general dispatcher. This is the
                    // only call site, after both local confirmations.
                    svc::account::auraxlab_account_delete(app.clone(), app.state(), password).await?;
                    return Ok(json!("Account deleted"));
                }
                let staging = stage.as_ref().map(|_| flow.staging()).transpose()?;
                if let (Some(profile), Some(staging)) = (&stage, &staging) {
                    staging.prepare(profile, workspace.as_deref().ok_or("No workspace in this mode")?)?;
                }
                if matches!(cmd, "pull" | "sync" | "sync-delete") {
                    app.invoke("set_sync_config",json!({"input":{"includeSettings":true,"includeKnownHosts":false,"includeCredentials":false,"autoSync":false,"deviceLabel":"AuraTerm"}})).await?;
                }
                if matches!(cmd, "local" | "dynamic" | "remote")
                    && !svc::ssh::native_link::connected(&app, &id).await
                {
                    return Err("SSH is not connected".into());
                }
                if matches!(cmd, "share" | "temporary") {
                    let settings=svc::settings::get_settings(app.clone())?;
                    if cmd=="temporary" && !settings.allow_remote_send {return Err("Remote control disabled in Settings".into())}
                    svc::cloud_bridge::cloud_bridge_set_relay_policy(app.state(),settings.live_relay)?;
                    if cmd == "temporary" {
                        flow.enable_bridge(epoch)?;
                    }
                }
                if cmd == "grant" && app.invoke("assist_status", json!({})).await?["localSessionId"] != id {
                    return Err("Focus the hosted pane to grant control".into());
                }
                let pending = stage.as_ref().zip(staging.as_ref()).filter(|_| cmd != "publish");
                if let Some((profile, staging)) = pending {
                    staging.begin(profile)?;
                }
                let response = app.invoke(api, data).await;
                if let Some((profile, staging)) = pending && staging.finish(profile)? {
                    flow.report("pending-copy", json!(lang.tr("Review the changes, then Apply copy or Keep local")));
                }
                let mut value = response?;
                if matches!(cmd, "host" | "switch" | "share" | "temporary") && flow.stream(&id).is_err() {
                    flow.stop_sharing(&id);
                    return Err("Pane closed while starting the share".into());
                }
                if matches!(cmd, "redeem" | "refresh") {
                    value = app
                        .invoke(
                            "preview_bookmark_import",
                            json!({"format":"auraterm","content":value}),
                        )
                        .await?;
                }
                if matches!(cmd, "grant" | "relay-grant") {
                    flow.approve(&id, epoch, 60)?
                }
                if api == "ssh_start_tunnel" && !svc::ssh::native_link::connected(&app, &id).await {
                    svc::ssh::native_link::detach(&app, &id).await;
                    return Err("SSH closed during tunnel creation".into());
                }
                if matches!(cmd,"local"|"remote"|"dynamic"|"stop") {
                    if let Some(info)=forward { flow.report("recovery-forward",info); }
                    value=app.invoke("ssh_list_tunnels",json!({"session_id":id})).await?;
                }
                Ok::<_, String>(value)
            }.await;
            if syncing {flow.report("hub-sync",json!(result.is_ok()))}
            if matches!(cmd,"login"|"enable"|"delete-password"|"auraxlab_account_logout"|"auraxlab_account_refresh") {flow.report("hub-account",Value::Null)}
            match result{
                // Host responses contain the full invitation. Never put those values
                // in tool output, notifications or the shared results clipboard.
                Ok(_) if side == Some(Panel::Assist) => flow.report("panel-result",json!({"id":id,"revision":revision,"kind":"assist"})),
                Ok(v) if side.is_some()=>flow.report("panel-result",json!({"id":id,"revision":revision,"kind":if cmd=="ls"{"ls"}else{"tunnels"},"data":v})),
                Ok(v) if api!="ai_chat_start"=>flow.report_result(label,v),
                Ok(_)=>{}
                Err(e)=>{
                    if matches!(cmd,"ask"|"ask-context"){
                        flow.report("ai-stream",json!({"requestId":request_id,"kind":"error","message":e}));
                    }else if side.is_some(){
                        flow.report("panel-result",json!({"id":id,"revision":revision,"error":e}));
                    }
                    if cmd=="temporary" { flow.cancel_bridge(epoch); }
                    if matches!(cmd,"put"|"get"){flow.report("transfer-ended",transfer)}
                    flow.report_result(label,json!(lang.tr(&e)));
                }
            }
        });
        Ok(())
    }
}

impl Desktop {
    pub(crate) fn workflow_smoke(
        &mut self,
        passed: Arc<AtomicBool>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let flow = current().unwrap();
        cx.spawn_in(w, async move |view, cx| {
            let until=Instant::now()+Duration::from_secs(20);
            let mut step=0;
            let mut initial_area=Bounds::default();
            loop{
                Timer::after(Duration::from_millis(150)).await;
                // An occluded window may not receive display-link callbacks. Lay
                // out the new form and install its IME handler before sending keys.
                let _ = cx.update(|w,cx| w.draw(cx).clear());
                let mut keys: &[&str] = &[];
                let mut input=None;
                let stop = view.update_in(cx, |d, w, cx| {
                    if Instant::now() > until {
                        eprintln!("P3 workflow smoke timed out at step {step}");
                        w.remove_window();
                        return true;
                    }
                    let p = d.tabs.focused().read(cx);
                    let output = &d.ui.tools.output;
                    match step {
                        0 => {
                            if !p.focused_at_draw || p.session.screen.lock_recover().bytes == 0 {
                                return false;
                            }
                            initial_area=d.ui.area;
                            #[cfg(windows)]
                            d.menu_pointer_smoke(w, cx);
                            keys=&["ctrl-shift-m"];
                        }
                        1 => {
                            if !matches!(d.ui.menu.as_ref().and_then(menu::Dropdown::page), Some(menu::Page::Tools)) || d.ui.area != initial_area {
                                return false;
                            }
                            keys=&["down", "down", "down", "right"];
                        }
                        2 => {
                            if !matches!(d.ui.menu.as_ref().and_then(menu::Dropdown::page), Some(menu::Page::Group(2))) || d.ui.area != initial_area {
                                return false;
                            }
                            keys=&["escape"];
                        }
                        3 => {
                            if !p.focused_at_draw || d.ui.menu.is_some() || d.ui.tools.visible {
                                return false;
                            }
                            d.command(Cmd::Menu(menu::Page::Tools), w, cx);
                        }
                        4 => {
                            if d.ui.menu.is_some() {
                                keys=&["down", "enter"];
                                return false;
                            }
                            if !d.ui.tools.visible || d.ui.tools.group != 2 {
                                return false;
                            }
                            println!("AURATERM_MENU_SMOKE navigation=ok layout=ok focus=ok");
                            d.command(Cmd::Run(2, GROUPS[2].1[2]), w, cx);
                        }
                        5 => {
                            if d.ui.form.is_none() {
                                return false;
                            }
                            input = Some("AURA_P[3]_OK");
                        }
                        6 => {
                            if d.ui.form.is_some() {
                                return false;
                            }
                            input = Some(if cfg!(windows) {
                                "echo AURA^_P3_OK"
                            } else {
                                "echo AURA''_P3_OK"
                            });
                        }
                        7 => {
                            if !output.contains("rule-match") {
                                return false;
                            }
                            d.command(Cmd::Run(2, GROUPS[2].1[1]), w, cx);
                            d.command(Cmd::Studio(studio::Op::Open(studio::Page::Events)), w, cx);
                            d.command(Cmd::Run(3, GROUPS[3].1[5]), w, cx);
                        }
                        8 => {
                            if d.ui.studio.page.is_some() || d.ui.tools.panel != Some(Panel::Ai) {
                                return false;
                            }
                            if !output.contains(Language::from_settings(&d.ui.profile.settings).tr("Review before sending")) || !output.contains("AURA_P3_OK") {
                                return false;
                            }
                            #[cfg(target_os = "macos")]
                            {
                                let lang = Language::from_settings(&d.ui.profile.settings);
                                if !menu::mac::smoke_sync_status(lang, w, cx) {
                                    return false;
                                }
                            }
                            #[cfg(not(target_os = "macos"))]
                            d.command(Cmd::Run(5, GROUPS[5].1[0]), w, cx);
                        }
                        9=>{
                            if !output.contains("autoSync"){return false}
                            d.command(Cmd::ClosePanel,w,cx);
                            keys=&["ctrl-shift-k"];
                        }
                        10=>{
                            if d.ui.picker.is_none() || p.focused_at_draw {return false}
                            input=Some("AI assistant");
                        }
                        11=>{
                            if d.ui.picker.is_some() || d.ui.tools.panel!=Some(Panel::Ai){return false}
                            d.command(Cmd::ClosePanel,w,cx);
                            d.command(Cmd::Menu(menu::Page::Cloud),w,cx);
                        }
                        12=>{
                            if d.ui.menu.as_ref().and_then(menu::Dropdown::page)!=Some(menu::Page::Cloud){return false}
                            d.command(Cmd::Run(4,GROUPS[4].1[1]),w,cx);
                        }
                        13=>{
                            if d.ui.tools.editor.is_none() || p.focused_at_draw{return false}
                            keys=&["tab"];
                        }
                        14=>{
                            if !d.ui.tools.editor.as_ref().is_some_and(|e|e.secret_focused(w,cx)){return false}
                            keys=&["escape"];
                        }
                        15=>{
                            if d.ui.tools.editor.is_some() || !p.focused_at_draw{return false}
                            println!("AURATERM_HUB_SMOKE palette=ok panel=ok cloud=ok secret=ok focus=ok");
                        }
                        #[cfg(target_os = "macos")]
                        16 => {
                            let lang = Language::from_settings(&d.ui.profile.settings);
                            d.ui.profile.settings["language"] = json!(if lang == Language::Chinese { "en" } else { "zh-CN" });
                            cx.notify();
                        }
                        #[cfg(target_os = "macos")]
                        17 => {
                            if !menu::mac::native_menus_match(Language::from_settings(&d.ui.profile.settings)) { return false }
                            keys=&["cmd-,"];
                        }
                        #[cfg(target_os = "macos")]
                        18 => {
                            if d.ui.preferences.is_none() || !w.is_action_available(&menu::mac::Shortcuts, cx) { return false }
                            keys=&["cmd-w", "escape"];
                        }
                        #[cfg(target_os = "macos")]
                        19 => {
                            if d.ui.preferences.is_some() || !p.focused_at_draw {return false}
                            println!("AURATERM_MAC_MENU_SMOKE language=ok settings=ok help=ok modal=ok");
                        }
                        _ => {
                            if !output.contains("autoSync") {
                                return false;
                            }
                            let Ok(mut dir) = std::fs::read_dir(flow.root.join("logs")) else {
                                return false;
                            };
                            let Some(Ok(file)) = dir.next() else {
                                return false;
                            };
                            let bytes = std::fs::read(file.path()).unwrap_or_default();
                            let s = String::from_utf8_lossy(&bytes);
                            if !s.contains("AURA_P3_OK") || s.contains("AURA_P[3]_OK") {
                                return false;
                            }
                            let _ = std::fs::remove_file(file.path());
                            let _ = std::fs::remove_dir(flow.root.join("logs"));
                            let _ = std::fs::remove_dir(&flow.root);
                            println!(
                                "AURATERM_P3_SMOKE log=ok rule=ok private_prompt=ok context=ok sync_status=ok"
                            );
                            passed.store(true, Ordering::Release);
                            w.remove_window();
                            return true;
                        }
                    }
                    eprintln!("P3 smoke step {step} passed");
                    step += 1;
                    false
                }).unwrap_or(true);
                if stop{break}
                if !keys.is_empty() {
                    let _ = cx.update(|w, cx| {
                        for key in keys {
                            w.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
                        }
                    });
                }
                if let Some(text)=input{
                    let _=cx.update(|w,cx|{
                        for c in text.chars(){w.dispatch_keystroke(gpui::Keystroke{key:c.to_string(),key_char:Some(c.to_string()),..Default::default()},cx);}
                        w.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(),cx);
                    });
                }
            }
        }).detach()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn account_confirmation_needs_matching_sign_in_and_password() {
        let status = json!({"signedIn":true,"email":"test@example.invalid"});
        let email = Some("test@example.invalid");
        assert!(confirm_account(&status, email, "").is_err());
        assert!(confirm_account(&status, None, "test").is_err());
        assert!(confirm_account(&status, Some("different@example.invalid"), "test").is_err());
        assert!(confirm_account(&json!({"signedIn":false}), email, "test").is_err());
        assert!(confirm_account(&status, email, "test").is_ok());
        assert_eq!(password_field("a|test|string", 2).unwrap(), "test|string");
    }
    #[test]
    fn drop_needs_user_confirmation_and_cannot_change_fields() {
        assert_eq!(
            transfer_prompt("my file", "/tmp").unwrap(),
            "sftp | my file | /tmp | "
        );
        assert!(transfer_prompt("evil | /remote | WRITE", ".").is_err());
        assert!(transfer_prompt("file", "/tmp\n").is_err());
        let t = Tools {
            listing: Some(("pane-1".into(), json!({"path":"/tmp"}))),
            ..Default::default()
        };
        assert!(t.folder("pane-2").is_none());
    }
}
