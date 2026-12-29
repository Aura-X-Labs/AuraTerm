//! Capture the final byte stream and the actual pane instances, never a
//! mutable tab index. A review cannot authorize a later login or a new pane.
use super::*;
use gpui::EntityId;

pub(super) const CHANGED: &str = "Targets changed or unavailable · Review again";

#[derive(PartialEq)]
pub(super) struct Target {
    id: EntityId,
    epoch: u64,
    label: String,
    pub included: bool,
}

pub(super) struct Plan {
    pub text: String,
    pub data: String,
    pub button: Option<Button>,
    pub targets: Vec<Target>,
}

impl Plan {
    pub fn needs_review(&self) -> bool {
        self.targets.len() > 1 || self.text.chars().any(char::is_control)
    }

    pub fn authorize(&self, current: &[Target]) -> Option<Vec<EntityId>> {
        if current != self.targets || !current.first()?.included {
            return None;
        }
        Some(
            current
                .iter()
                .filter(|t| t.included)
                .map(|t| t.id)
                .collect(),
        )
    }

    pub fn render(&self, lang: Language, surface: u32, accent: u32, muted: u32) -> gpui::Div {
        let mut view = div().flex().flex_col().gap_2();
        for included in [true, false] {
            let targets = self
                .targets
                .iter()
                .filter(|target| target.included == included)
                .map(|target| target.label.as_str())
                .collect::<Vec<_>>();
            if !targets.is_empty() {
                view = view
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(if included { accent } else { muted }))
                            .child(lang.tr(if included {
                                "Send to"
                            } else {
                                "Excluded by command scope"
                            })),
                    )
                    .child(div().child(targets.join("\n")));
            }
        }
        view.child(div().text_xs().text_color(rgb(muted)).child(format!(
            "{} {} · {}",
            self.data.len(),
            lang.tr("UTF-8 bytes"),
            lang.tr("Control characters are escaped · Ctrl/Cmd + Enter to send")
        )))
        .child(
            div()
                .id("review-bytes")
                .overflow_x_scroll()
                .whitespace_nowrap()
                .bg(rgb(surface))
                .p_2()
                .rounded_md()
                .font_family(crate::pane::FONT)
                .child(escaped(&self.data)),
        )
    }
}

fn escaped(text: &str) -> String {
    let mut visible = String::new();
    for c in text.chars() {
        match c {
            '\r' => visible.push_str("\\r\n"),
            '\n' => visible.push_str("\\n\n"),
            '"' | '\'' => visible.push(c),
            _ => visible.extend(c.escape_debug()),
        }
    }
    visible
}

impl Desktop {
    pub(super) fn command_targets(
        &self,
        button: Option<&Button>,
        cx: &App,
    ) -> Result<Vec<Target>, &'static str> {
        let source = self.tabs.focused();
        let pane = source.read(cx);
        if self.ui.form.is_some()
            || self.ui.ssh_dialog_open()
            || self.ui.picker.is_some()
            || self.ui.preferences.is_some()
            || self.ui.live == pane.recipients.is_empty()
        {
            return Err(CHANGED);
        }
        if pane.broadcast_error.is_some() {
            return Err("Broadcast paused · Check targets");
        }
        let target = |entity: &Entity<Pane>| {
            let p = entity.read(cx);
            let session = &p.record["session"];
            let ssh = &session["sshConfig"];
            let host = ssh["host"].as_str().unwrap_or_default();
            let group = ssh["savedConnectionGroup"].as_str().unwrap_or_default();
            let included = button.is_none_or(|b| b.applies(host, group));
            let endpoint = Endpoint::from_session(session)
                .map(|ep| ep.title())
                .unwrap_or_default();
            let title = title(entity, cx);
            let mut parts = vec![p.session.id.as_str(), &title];
            if !endpoint.is_empty() && title != endpoint {
                parts.push(&endpoint);
            }
            if !group.is_empty() {
                parts.push(group);
            }
            let screen = p.session.screen.lock_recover();
            if included && !screen.status.is_empty() {
                return Err(CHANGED);
            }
            Ok(Target {
                id: entity.entity_id(),
                epoch: screen.connection_epoch,
                label: escaped(&parts.join(" · ")),
                included,
            })
        };
        let mut targets = vec![target(source)?];
        if !targets[0].included {
            return Err(CHANGED);
        }
        for recipient in &pane.recipients {
            targets.push(target(&recipient.upgrade().ok_or(CHANGED)?)?);
        }
        Ok(targets)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(text: &str) -> Plan {
        Plan {
            text: text.into(),
            data: payload(text, false).unwrap(),
            button: None,
            targets: vec![Target {
                id: 1.into(),
                epoch: 1,
                label: "dev".into(),
                included: true,
            }],
        }
    }

    #[test]
    fn preview_is_built_from_wire_bytes_and_shows_control_characters() {
        assert!(!sample("echo one").needs_review());
        let multi = sample("echo 一\necho \\n");
        assert!(multi.needs_review());
        assert_eq!(multi.data.as_bytes(), "echo 一\recho \\n\r".as_bytes());
        assert_eq!(escaped(&multi.data), "echo 一\\r\necho \\\\n\\r\n");
        assert!(sample("echo \x1b").needs_review());
    }

    #[test]
    fn approved_targets_exclude_out_of_scope_and_reject_stale_reviews() {
        let mut plan = sample("echo one");
        let button = Button {
            session_groups: vec!["dev".into()],
            ..Default::default()
        };
        let others = |epoch| {
            vec![
                Target {
                    id: 1.into(),
                    epoch,
                    label: "dev".into(),
                    included: button.applies("", "dev"),
                },
                Target {
                    id: 2.into(),
                    epoch: 1,
                    label: "prod".into(),
                    included: button.applies("", "prod"),
                },
                Target {
                    id: 3.into(),
                    epoch: 1,
                    label: "dev".into(),
                    included: button.applies("", "dev"),
                },
            ]
        };
        plan.targets = others(1);
        assert!(plan.needs_review());
        assert_eq!(plan.authorize(&others(1)), Some(vec![1.into(), 3.into()]));
        assert!(plan.authorize(&others(2)).is_none());
        assert!(plan.authorize(&others(1)[..2]).is_none());
        let mut replaced = others(1);
        replaced[2].id = 4.into();
        assert!(plan.authorize(&replaced).is_none());
    }
}
