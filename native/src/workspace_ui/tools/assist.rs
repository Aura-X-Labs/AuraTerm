//! Host approvals use the local sharing state. Invitation secrets never enter
//! panel state, button callbacks, generic tool results or logs.
use super::*;
use std::time::{SystemTime, UNIX_EPOCH};
use svc::assist_host::{AssistStatusView, ControlPolicy, GuestView};

const ASSIST: &[Tool] = GROUPS[6].1;
const DENY_CONTROL: Tool = Tool("Deny control", "deny-control", "");

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn remaining(deadline: u64, now: u64) -> String {
    let seconds = deadline.saturating_sub(now);
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}

fn status() -> Result<Option<AssistStatusView>, String> {
    let flow = current().ok_or("No service runtime")?;
    svc::assist_host::assist_status(flow.app.state())
}

fn can_invite(host: &AssistStatusView, now: u64) -> bool {
    !host.locked
        && host.join_open
        && now < host.join_expires_at
        && now < host.expires_at
        && host.guests.len() < host.policy.max_guests
}

fn invitation(
    host: AssistStatusView,
    share: &str,
    owner: &str,
    link: bool,
    time: u64,
) -> Option<String> {
    if host.assist_id != share || host.local_session_id != owner || !can_invite(&host, time) {
        return None;
    }
    Some(if link { host.link } else { host.code })
}

fn guest_actions(host: &AssistStatusView, guest: &GuestView, time: u64) -> &'static [Tool] {
    const JOIN: &[Tool] = &[ASSIST[4], ASSIST[5]];
    const CONTROL: &[Tool] = &[ASSIST[6], DENY_CONTROL, ASSIST[8]];
    const REMOVE: &[Tool] = &[ASSIST[8]];
    const REVOKE: &[Tool] = &[ASSIST[7], ASSIST[8]];
    match guest.role.as_str() {
        "controller" => REVOKE,
        _ if time >= host.expires_at => &[],
        "pending" => JOIN,
        "viewer" if guest.control_requested && host.policy.control != ControlPolicy::ViewOnly => {
            CONTROL
        }
        _ => REMOVE,
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Approval {
    share: String,
    connection: String,
    fingerprint: String,
    name: String,
    client: String,
    role: String,
    requested: bool,
}

impl Approval {
    fn new(host: &AssistStatusView, guest: &GuestView) -> Self {
        Self {
            share: host.assist_id.clone(),
            connection: guest.connection_id.clone(),
            fingerprint: guest.fingerprint.clone(),
            name: guest.display_name.clone(),
            client: guest.client.clone(),
            role: guest.role.clone(),
            requested: guest.control_requested,
        }
    }

    pub(super) fn identity(&self) -> String {
        format!("{} · {} · {}", self.name, self.client, self.fingerprint)
    }

    fn matches(&self, host: &AssistStatusView, owner: &str, id: &str, now: u64) -> bool {
        host.local_session_id == owner
            && now < host.expires_at
            && self.connection == id
            && host.guests.iter().any(|g| *self == Self::new(host, g))
    }

    pub(super) fn validate(&self, owner: &str, id: &str) -> Result<(), String> {
        if status()?.is_some_and(|host| self.matches(&host, owner, id, now())) {
            Ok(())
        } else {
            Err("Guest changed · review the request again".into())
        }
    }
}

impl Tools {
    // Redraw the countdown only while this panel is still open. Each new
    // panel request invalidates the previous revision, including refreshes.
    pub(super) fn watch_assist(&self, cx: &mut Context<Desktop>) {
        let revision = self.revision;
        cx.spawn(async move |view, cx| {
            loop {
                Timer::after(Duration::from_secs(1)).await;
                let visible = view.update(cx, |d, cx| {
                    let t = &d.ui.tools;
                    if t.panel != Some(Panel::Assist) || t.revision != revision {
                        return false;
                    }
                    if t.owner == d.tabs.focused().read(cx).session.id {
                        cx.notify();
                    }
                    true
                });
                if !matches!(visible, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }
}

impl Desktop {
    pub(super) fn open_assist_panel(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if let Some(host) = status()?
            && host.local_session_id != self.tabs.focused().read(cx).session.id
        {
            let (tab, pane) = self
                .tabs
                .tabs
                .iter()
                .enumerate()
                .find_map(|(tab, t)| {
                    t.panes
                        .iter()
                        .position(|p| p.read(cx).session.id == host.local_session_id)
                        .map(|n| (tab, n))
                })
                .ok_or("Session changed")?;
            self.act(Action::Select(tab), w, cx);
            self.act(Action::Focus(pane), w, cx);
        }
        self.ui
            .tools
            .begin_panel(&self.tabs.focused().read(cx).session.id, Panel::Assist);
        self.ui.tools.watch_assist(cx);
        Ok(())
    }

    fn assist_action(
        &mut self,
        tool: Tool,
        guest: Option<&Approval>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.disarm(cx);
        if let Some(guest) = guest {
            let id = &guest.connection;
            guest.validate(&self.tabs.focused().read(cx).session.id, id)?;
            if tool.1 == "grant" {
                // Keep the explicit CONTROL confirmation and bind it to the
                // identity shown when the approval form was opened.
                self.edit_tool(tool, &[id], w, cx);
                if let Some(editor) = &mut self.ui.tools.editor {
                    editor.approval = Some(guest.clone());
                }
            } else {
                self.tool(tool, id, w, cx)?;
            }
        } else {
            self.command(Cmd::Run(6, tool), w, cx);
        }
        Ok(())
    }

    pub(super) fn assist_panel(&self, lang: Language, cx: &Context<Self>) -> gpui::Div {
        let Colors {
            muted,
            accent,
            tint,
            line,
            input,
            ..
        } = Colors::new(self.ui.profile.light());
        let row = || div().flex().flex_wrap().items_center().gap_1().py_1();
        let label = |text: String| div().py_1().text_xs().text_color(rgb(muted)).child(text);
        let button = |name: &'static str, n: usize| {
            div()
                .id((name, n))
                .cursor_pointer()
                .px_2()
                .py_1()
                .rounded_md()
                .text_color(rgb(accent))
                .bg(rgb(tint))
                .hover(move |s| s.bg(rgb(line)))
                .child(lang.tr(name))
        };
        let action = |tool: Tool, n: usize, approval: Option<Approval>| {
            button(tool.0, n).on_click(cx.listener(move |d, _, w, cx| {
                if let Err(error) = d.assist_action(tool, approval.as_ref(), w, cx) {
                    d.ui.tools.panel_error = error;
                }
                cx.notify();
            }))
        };
        let run = |index| action(ASSIST[index], 0, None);
        let mut content = div().flex().flex_col().gap_1();
        let host = match status() {
            Ok(Some(host)) if host.local_session_id == self.ui.tools.owner => host,
            Ok(Some(_)) => return content.child(label(lang.tr("Session changed").into())),
            Err(error) => return content.child(label(lang.tr(&error).into())),
            Ok(None) => {
                let guest = self.tabs.focused().read(cx).record["session"]["protocol"] == "assist";
                if guest {
                    return content.child(row().child(run(9)).child(run(10)));
                }
                if !self.ui.tools.pending {
                    content = content
                        .child(label(
                            lang.tr("Invite one viewer · approval required").into(),
                        ))
                        .child(row().child(run(1)).child(run(3)));
                }
                return content;
            }
        };
        let time = now();
        let copy = |name: &'static str, link: bool| {
            let share = host.assist_id.clone();
            button(name, 0).on_click(cx.listener(move |d, _, _, cx| {
                let owner = &d.tabs.focused().read(cx).session.id;
                if let Ok(Some(host)) = status()
                    && let Some(value) = invitation(host, &share, owner, link, now())
                {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(value));
                    d.ui.message = lang.tr("Copied").into();
                } else {
                    d.ui.message = lang.tr("Invitation closed").into();
                }
                cx.notify();
            }))
        };
        content = content
            .child(label(format!(
                "{} · {}",
                lang.tr("Sharing"),
                remaining(host.expires_at, time)
            )))
            .child(row().child(run(11)).child(run(12)));
        if can_invite(&host, time) {
            content = content
                .child(label(format!(
                    "{} · {}",
                    lang.tr("Invitation"),
                    remaining(host.join_expires_at.min(host.expires_at), time)
                )))
                .child(
                    row()
                        .child(copy("Copy code", false))
                        .child(copy("Copy link", true)),
                );
        } else {
            content = content.child(label(
                lang.tr(if host.locked {
                    "Invitation locked"
                } else {
                    "Invitation closed"
                })
                .into(),
            ));
        }
        if host.guests.is_empty() {
            return content.child(label(lang.tr("No guests").into()));
        }
        content = content.child(label(
            lang.tr("Verify each guest fingerprint before approval")
                .into(),
        ));
        for (n, guest) in host.guests.iter().enumerate() {
            let role = match guest.role.as_str() {
                "pending" => lang.tr("Waiting for approval").to_owned(),
                "controller"
                    if guest
                        .control_expires_at
                        .is_none_or(|expires| expires <= time) =>
                {
                    lang.tr("Control expired").to_owned()
                }
                "controller" => format!(
                    "{} · {}",
                    lang.tr("Control"),
                    remaining(guest.control_expires_at.unwrap_or_default(), time)
                ),
                _ if guest.control_requested => lang.tr("Control requested").into(),
                _ => lang.tr("Viewer").into(),
            };
            let name = if guest.display_name.is_empty() {
                lang.tr("Guest")
            } else {
                &guest.display_name
            };
            let item = div()
                .p_2()
                .bg(rgb(input))
                .rounded_md()
                .child(div().truncate().child(format!("{name} · {}", guest.client)))
                .child(label(guest.fingerprint.clone()))
                .child(div().text_color(rgb(accent)).child(role));
            let mut actions = row();
            for &tool in guest_actions(&host, guest, time) {
                // Revoke is immediate and applies to every active controller.
                let approval = (tool.1 != "revoke").then(|| Approval::new(&host, guest));
                actions = actions.child(action(tool, n, approval));
            }
            content = content.child(item.child(actions));
        }
        content
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use svc::assist_host::AssistPolicy;

    fn host() -> AssistStatusView {
        AssistStatusView {
            assist_id: "share".into(),
            code: "sample code".into(),
            link: "https://example.invalid/".into(),
            local_session_id: "local".into(),
            protocol: SessionProtocol::Local,
            label: "Shell".into(),
            policy: AssistPolicy {
                control: ControlPolicy::OnRequest,
                approval_required: true,
                single_use: true,
                max_guests: 1,
            },
            follow_active_tab: false,
            join_expires_at: 60,
            join_open: true,
            created_at: 1,
            expires_at: 120,
            failed_attempts: 0,
            fence: 0,
            locked: false,
            guests: vec![],
        }
    }

    fn viewer() -> GuestView {
        GuestView {
            connection_id: "guest-id".into(),
            role: "viewer".into(),
            client: "web".into(),
            display_name: "Test".into(),
            fingerprint: "1234-1234".into(),
            joined_at: Some(9),
            control_expires_at: None,
            control_requested: true,
        }
    }

    #[test]
    fn invitation_copy_contains_only_the_requested_value_for_the_active_owner() {
        let share = host();
        let copy = |id, owner, link, time| invitation(share.clone(), id, owner, link, time);
        assert_eq!(
            copy("share", "local", false, 59).as_deref(),
            Some(share.code.as_str())
        );
        assert_eq!(
            copy("share", "local", true, 59).as_deref(),
            Some(share.link.as_str())
        );
        assert!(copy("other", "local", false, 59).is_none());
        assert!(copy("share", "another", true, 59).is_none());
        assert!(copy("share", "local", true, 60).is_none());
    }

    #[test]
    fn guest_approval_and_control_are_separate_actions() {
        let tools = |host: &AssistStatusView, guest: &GuestView, time| {
            guest_actions(host, guest, time)
                .iter()
                .map(|t| t.1)
                .collect::<Vec<_>>()
        };
        let mut host = host();
        let mut guest = viewer();
        guest.role = "pending".into();
        assert_eq!(tools(&host, &guest, 20), ["view", "deny"]);
        guest.role = "viewer".into();
        assert_eq!(tools(&host, &guest, 20), ["grant", "deny-control", "kick"]);
        assert!(tools(&host, &guest, 120).is_empty());
        host.policy.control = ControlPolicy::ViewOnly;
        assert_eq!(tools(&host, &guest, 20), ["kick"]);
        host.policy.control = ControlPolicy::OnRequest;
        guest.control_requested = false;
        assert_eq!(tools(&host, &guest, 20), ["kick"]);
        guest.role = "controller".into();
        assert_eq!(tools(&host, &guest, 20), ["revoke", "kick"]);
    }

    #[test]
    fn invitation_is_unavailable_after_use_lock_or_expiry() {
        let mut share = host();
        assert_eq!(remaining(120, 60), "01:00");
        assert_eq!(remaining(120, 121), "00:00");
        assert!(can_invite(&share, 59));
        assert!(!can_invite(&share, 60));
        share.locked = true;
        assert!(!can_invite(&share, 59));
        share.locked = false;
        share.guests.push(viewer());
        assert!(!can_invite(&share, 59));
        share.guests.clear();
        share.join_open = false;
        assert!(!can_invite(&share, 59));
    }

    #[test]
    fn approval_cannot_move_to_another_guest_share_or_pane() {
        let mut share = host();
        share.guests.push(viewer());
        let approval = Approval::new(&share, &share.guests[0]);
        assert!(approval.matches(&share, "local", "guest-id", 11));
        assert!(!approval.matches(&share, "local", "another", 11));
        assert!(!approval.matches(&share, "another", "guest-id", 11));
        assert!(!approval.matches(&share, "local", "guest-id", 120));
        share.guests[0].control_requested = false;
        assert!(!approval.matches(&share, "local", "guest-id", 11));
        share.guests[0].control_requested = true;
        share.guests[0].fingerprint = "9876-9876".into();
        assert!(!approval.matches(&share, "local", "guest-id", 11));
        share.guests[0] = viewer();
        share.assist_id = "other-share".into();
        assert!(!approval.matches(&share, "local", "guest-id", 11));
        share.guests.clear();
        assert!(!approval.matches(&share, "local", "guest-id", 11));
    }
}
