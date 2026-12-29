//! Forwarding specs are kept in this window only. A new SSH generation
//! invalidates the former listeners, even if the session ID stayed the same.
use super::*;
pub(super) struct Forward {
    record: String,
    session: String,
    epoch: u64,
    kind: String,
    args: Vec<String>,
}
impl Forward {
    pub(super) fn pending(&self, pane: &Pane, epoch: u64) -> bool {
        pane.record["id"] == self.record
            && (pane.session.id != self.session || epoch != self.epoch || pane.session.is_closed())
    }
    pub(super) fn label(&self) -> String {
        format!("{} · {}", self.kind, self.args.join(" → "))
    }
}
impl Studio {
    pub(in crate::workspace_ui) fn remember_forward(&mut self, value: Value) {
        let (Some(record), Some(session), Some(epoch), Some(kind), Some(text)) = (
            value["record"].as_str(),
            value["session"].as_str(),
            value["epoch"].as_u64(),
            value["kind"].as_str(),
            value["text"].as_str(),
        ) else {
            return;
        };
        let args: Vec<_> = text.split('|').map(|v| v.trim().to_owned()).collect();
        self.tunnels
            .retain(|e| e.record != record || e.args[0] != args[0]);
        if kind != "stop" && matches!(kind, "local" | "remote" | "dynamic") {
            if self.tunnels.len() >= 128 {
                self.tunnels.remove(0);
            }
            self.tunnels.push(Forward {
                record: record.into(),
                session: session.into(),
                epoch,
                kind: kind.into(),
                args,
            });
        }
    }
}
impl Desktop {
    pub(super) fn review_forward(
        &mut self,
        owner: Owner,
        index: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let pane = self.tabs.focused().read(cx);
        let f = self.ui.studio.tunnels.get(index).ok_or("Refresh list")?;
        if owner != Owner::of(self.tabs.focused(), cx)
            || !f.pending(pane, owner.1)
            || !ssh_available(pane)
        {
            return Err("Select the reconnected SSH pane first".into());
        }
        let tool = tools::GROUPS[1]
            .1
            .iter()
            .find(|t| t.1 == f.kind)
            .ok_or("Unsupported tunnel")?;
        let args = f.args.clone();
        self.close_studio(cx);
        self.edit_tool(
            *tool,
            &args.iter().map(String::as_str).collect::<Vec<_>>(),
            w,
            cx,
        );
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stop_for_one_record_does_not_revive_or_clear_another_forward() {
        let mut studio = Studio::default();
        for id in ["a", "b", "a"] {
            studio.remember_forward(json!({"session":"pane-2","epoch":1,"record":id,"kind":"local","text":"web | 8080 | loopback | 80"}));
        }
        assert_eq!(studio.tunnels.len(), 2);
        studio.remember_forward(
            json!({"session":"pane-2","epoch":1,"record":"a","kind":"stop","text":"web"}),
        );
        assert_eq!(studio.tunnels.len(), 1);
        assert_eq!(studio.tunnels[0].record, "b");
    }
}
