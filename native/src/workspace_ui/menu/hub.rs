//! Contextual shortcuts. macOS and command search keep the full catalog.
use super::*;
use auraterm_native::workflows::current;
use auraterm_services as svc;

#[derive(Default)]
pub(crate) struct Hub {
    account: Option<bool>,
    last_sync: Option<i64>,
    unavailable: bool,
    failed: bool,
    pub(crate) syncing: bool,
    pub(crate) pending_copy: bool,
    assist: Option<String>,
    shares: Vec<String>,
    revision: usize,
}

impl Hub {
    pub(crate) fn sharing(&self) -> bool {
        self.assist.is_some() || !self.shares.is_empty()
    }
    pub(crate) fn indicator(&self, accent: u32) -> Option<u32> {
        if self.sharing() {
            Some(0xf06d63)
        } else if self.failed || self.unavailable || self.pending_copy {
            Some(0xe59636)
        } else if self.account == Some(true) {
            Some(accent)
        } else {
            None
        }
    }
    pub(crate) fn status(&self) -> &'static str {
        if self.sharing() {
            "Sharing"
        } else if self.syncing {
            "Syncing"
        } else if self.pending_copy {
            "Review changes"
        } else if self.failed {
            "Sync failed"
        } else if self.unavailable {
            "Unavailable"
        } else {
            match self.account {
                Some(true) => "Signed in",
                Some(false) => "Signed out",
                None => "Loading",
            }
        }
    }
    fn sync_hint(&self) -> String {
        if self.syncing {
            return "Syncing".into();
        }
        if self.pending_copy {
            return "Review changes".into();
        }
        if self.failed {
            return "Sync failed".into();
        }
        if self.unavailable {
            return "Unavailable".into();
        }
        self.last_sync
            .and_then(chrono::DateTime::from_timestamp_millis)
            .map(|t| {
                t.with_timezone(&chrono::Local)
                    .format("%m-%d %H:%M")
                    .to_string()
            })
            .unwrap_or_else(|| "Never synced".into())
    }
}
impl Page {
    pub(super) fn is_hub(self) -> bool {
        matches!(
            self,
            Self::Cloud | Self::Tools | Self::Shares | Self::Zmodem | Self::Group(_)
        )
    }
}
fn entry(
    icon: &'static str,
    label: &'static str,
    hint: impl Into<Cow<'static, str>>,
    cmd: Cmd,
) -> Item {
    Item {
        icon: Some(icon),
        label: label.into(),
        hint: hint.into(),
        cmd,
        divider: false,
    }
}

impl Desktop {
    pub(crate) fn refresh_account(&mut self, cx: &mut Context<Self>) {
        let Some(flow) = current() else { return };
        self.ui.hub.revision += 1;
        let version = self.ui.hub.revision;
        let task = svc::runtime()
            .spawn(async move { flow.app.invoke("get_sync_config", json!({})).await });
        cx.spawn(async move |view, cx| {
            let config = task.await.ok().and_then(Result::ok);
            let _ = view.update(cx, |d, cx| {
                let hub = &mut d.ui.hub;
                if hub.revision != version {
                    return;
                }
                hub.unavailable = config.is_none();
                if let Some(v) = config {
                    hub.account = v["auraxlab"]["tokenSet"].as_bool();
                    hub.last_sync = v["lastSyncAt"].as_i64();
                    if hub.account == Some(false) {
                        hub.failed = false
                    }
                }
                d.refresh_cloud_menu(cx);
                cx.notify();
            });
        })
        .detach();
    }
    fn refresh_cloud_menu(&mut self, cx: &Context<Self>) {
        if self.ui.menu.as_ref().and_then(Dropdown::page) == Some(Page::Cloud) {
            let items = self.context_items(Page::Cloud, cx);
            let caption = self.hub_title(Page::Cloud, cx);
            if let Some(m) = &mut self.ui.menu {
                if items.len() != m.items.len() {
                    m.selected = None
                }
                m.items = items;
                m.caption = Some(caption);
            }
        }
    }
    pub(crate) fn watch_sharing(&self, cx: &mut Context<Self>) {
        let Some(flow) = current() else { return };
        cx.spawn(async move |view, cx| {
            let mut changes = svc::cloud_bridge::sharing_changes(flow.app.state());
            loop {
                // Read only the local session IDs. No network, invite data or credentials.
                let state = svc::cloud_bridge::sharing_sessions(flow.app.state());
                if view
                    .update(cx, |d, cx| {
                        let hub = &mut d.ui.hub;
                        if let Ok((assist, shares)) = state
                            && (hub.assist != assist || hub.shares != shares)
                        {
                            hub.assist = assist;
                            hub.shares = shares;
                            d.refresh_cloud_menu(cx);
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
                if changes.changed().await.is_err() {
                    break;
                }
            }
        })
        .detach();
    }
    pub(crate) fn sync_finished(&mut self, success: bool, cx: &mut Context<Self>) {
        self.ui.hub.syncing = false;
        self.ui.hub.failed = !success;
        self.refresh_account(cx);
    }
    pub(crate) fn reveal_share(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let tabs = &self.tabs.tabs;
        let (tab, index) = tabs
            .iter()
            .enumerate()
            .find_map(|(tab, t)| {
                t.panes
                    .iter()
                    .position(|p| self.ui.hub.shares.contains(&p.read(cx).session.id))
                    .map(|i| (tab, i))
            })
            .ok_or("Session changed")?;
        self.act(Action::Select(tab), w, cx);
        self.act(Action::Focus(index), w, cx);
        self.show_menu(Page::Cloud, w, cx);
        Ok(())
    }
    pub(super) fn hub_title(&self, page: Page, cx: &Context<Self>) -> (&'static str, String) {
        if page == Page::Cloud {
            let lang = Language::from_settings(&self.ui.profile.settings);
            (
                "Cloud status",
                match self.ui.hub.status() {
                    "Signed in" | "Signed out" => String::new(),
                    status => lang.tr(status).into(),
                },
            )
        } else {
            (
                "Session tools",
                display_title(
                    self.tabs.focused(),
                    Language::from_settings(&self.ui.profile.settings),
                    cx,
                ),
            )
        }
    }
    pub(super) fn context_items(&self, page: Page, cx: &Context<Self>) -> Vec<Item> {
        let pane = self.tabs.focused().read(cx);
        let id = &pane.session.id;
        let protocol = pane.record["session"]["protocol"]
            .as_str()
            .unwrap_or("local");
        let guest = matches!(protocol, "assist" | "relay");
        let ready = pane.session.screen.lock_recover().status.is_empty();
        let recording = current()
            .and_then(|f| f.stream(id).ok())
            .is_some_and(|s| s.recording());
        let group = |i| Cmd::Menu(Page::Group(i));
        let run = |g: usize, n: usize| Cmd::Run(g, tools::GROUPS[g].1[n]);
        let hub = &self.ui.hub;
        match page {
            Page::Tools => {
                let mut v = vec![];
                if ssh_available(pane) {
                    v.push(entry(
                        "folder",
                        "Remote files",
                        "SFTP",
                        Cmd::Panel(tools::Panel::Files),
                    ));
                    v.push(entry("upload", "Upload file", "SFTP / SCP", run(0, 5)));
                    v.push(entry(
                        "connect",
                        "SSH tunnels",
                        "Port forwarding",
                        Cmd::Panel(tools::Panel::Tunnels),
                    ));
                }
                if ready {
                    let mut log = entry(
                        "log",
                        "Session log",
                        if recording {
                            "Recording"
                        } else {
                            "Not recording"
                        },
                        run(2, usize::from(recording)),
                    );
                    log.divider = !v.is_empty();
                    v.push(log);
                }
                v.push(entry(
                    "ai",
                    "AI assistant",
                    "›",
                    Cmd::Panel(tools::Panel::Ai),
                ));
                if ready {
                    v.push(entry("bolt", "Rules and auto reply", "›", group(2)));
                    if !guest {
                        v.push(entry(
                            "send",
                            "Zmodem transfer",
                            "›",
                            Cmd::Menu(Page::Zmodem),
                        ))
                    }
                }
                v.push(entry("layers", "Tool results", "Ctrl ⇧ P", Cmd::Results).separated());
                v.push(entry(
                    "find",
                    "Command palette",
                    if cfg!(target_os = "macos") {
                        "⌘ ⇧ P"
                    } else {
                        "Ctrl ⇧ K"
                    },
                    Cmd::Palette,
                ));
                v
            }
            Page::Cloud => {
                let mut v = vec![
                    entry(
                        "user",
                        "Manage account",
                        match hub.account {
                            Some(true) => "Signed in",
                            Some(false) => "Signed out",
                            None => "›",
                        },
                        group(4),
                    ),
                    entry("sync", "Bookmark sync", hub.sync_hint(), group(5)).separated(),
                    entry(
                        "bookmarks",
                        "Bookmark sharing and subscriptions",
                        "›",
                        Cmd::Menu(Page::Shares),
                    ),
                    entry(
                        "screen",
                        "Remote assistance",
                        if hub.assist.is_some() {
                            "Sharing"
                        } else {
                            "Not shared"
                        },
                        Cmd::Panel(tools::Panel::Assist),
                    )
                    .separated(),
                    entry("screen", "Assistance actions", "›", group(6)),
                    entry(
                        "antenna",
                        "Device relay",
                        if hub.shares.is_empty() {
                            "Not shared"
                        } else {
                            "Sharing"
                        },
                        group(7),
                    ),
                ];
                if hub.assist.is_some() {
                    v.push(entry("close", "End assistance", "", run(6, 12)).separated())
                }
                if hub.shares.contains(id) {
                    v.push(entry("close", "Stop sharing this pane", "", run(7, 5)))
                } else if !hub.shares.is_empty() {
                    v.push(entry("screen", "View shared panes", "›", Cmd::RevealShare));
                }
                v
            }
            Page::Group(3) => {
                let mut v = page.items(true).into_iter().skip(4).collect::<Vec<_>>();
                v.push(entry("settings", "AI settings", "›", Cmd::AiSettings).separated());
                v
            }
            Page::Group(2) => page
                .items(true)
                .into_iter()
                .skip(2)
                .filter(|i| !guest || !matches!(i.cmd, Cmd::Run(_, tools::Tool(_, "reply", _))))
                .collect(),
            Page::Group(5) => page
                .items(true)
                .into_iter()
                .take(tools::SYNC_ACTIONS)
                .collect(),
            _ => page.items(self.label == "Local"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sharing_stays_visible_across_sync_failures() {
        let mut hub = Hub {
            account: Some(true),
            ..Default::default()
        };
        assert_eq!(hub.status(), "Signed in");
        hub.syncing = true;
        assert_eq!(hub.sync_hint(), "Syncing");
        hub.syncing = false;
        hub.failed = true;
        assert_eq!(hub.status(), "Sync failed");
        hub.shares.push("other-pane".into());
        assert_eq!(hub.status(), "Sharing");
        assert_eq!(hub.sync_hint(), "Sync failed");
    }
}
