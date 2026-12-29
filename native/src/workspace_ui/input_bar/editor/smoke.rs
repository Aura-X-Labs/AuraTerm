//! Isolated P2 smoke checks. Use actual GPUI pane delivery counters and local
//! shells, including when a review is cancelled or its scope becomes stale.
use super::*;

impl Desktop {
    fn review_matches(&self, bytes: &[u8], targets: &[gpui::EntityId], cx: &App) -> bool {
        let Some(Mode::Review(plan)) = self.ui.input.dialog.as_ref().map(|d| &d.mode) else {
            return false;
        };
        let Ok(current) = self.command_targets(plan.button.as_ref(), cx) else {
            return false;
        };
        plan.data.as_bytes() == bytes && plan.authorize(&current).as_deref() == Some(targets)
    }

    pub(in crate::workspace_ui) fn confirm_review_smoke(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.ui.input.dialog.is_none() {
            return false;
        }
        let pane = self.tabs.focused().clone();
        let before = pane.read(cx).interaction;
        let bytes = b"echo AURA_FIRST\recho AURA_SECOND\r";
        let expected = [pane.entity_id()];
        let matches = self.review_matches(bytes, &expected, cx);
        self.change_editor(Change::Cancel, w, cx);
        if !matches
            || self.ui.input.draft(cx) != "echo AURA_FIRST\necho AURA_SECOND"
            || pane.read(cx).interaction != before
        {
            eprintln!("P2 cancelled command changed the draft, bytes or delivery count");
            w.remove_window();
            return true;
        }
        self.submit_input(w, cx);
        if !self.review_matches(bytes, &expected, cx) {
            eprintln!("P2 resubmitted command did not reproduce the review");
            w.remove_window();
            return true;
        }
        self.change_editor(Change::Save, w, cx);
        println!("AURATERM_SEND_REVIEW_SMOKE cancel=zero draft=preserved bytes=ok");
        true
    }

    pub(in crate::workspace_ui) fn scoped_review_smoke(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let panes = self.tabs.current().panes.clone();
        if panes.len() != 4
            || panes
                .iter()
                .any(|p| p.read(cx).record["session"]["protocol"] != "local")
        {
            return false;
        }
        let before = panes
            .iter()
            .map(|p| p.read(cx).interaction)
            .collect::<Vec<_>>();
        let original = panes
            .iter()
            .map(|p| p.read(cx).record.clone())
            .collect::<Vec<_>>();
        let group = |i: usize, name: &str, cx: &mut Context<Self>| {
            panes[i].update(cx, |p, _| {
                p.record["session"]["sshConfig"] = json!({"savedConnectionGroup":name});
            });
        };
        for i in 0..4 {
            group(i, if i % 2 == 0 { "dev" } else { "prod" }, cx);
        }
        for i in [1, 3] {
            self.command(Cmd::Mark(i), w, cx);
        }
        self.command(Cmd::Broadcast, w, cx);
        let button = Button {
            session_groups: vec!["dev".into()],
            ..Default::default()
        };
        let expected = [panes[0].entity_id(), panes[2].entity_id()];
        self.send_input("echo AURA_STALE".into(), Some(button.clone()), false, w, cx);
        let mut ok = self.review_matches(b"echo AURA_STALE\r", &expected, cx);
        group(2, "prod", cx);
        self.change_editor(Change::Save, w, cx);
        ok &= panes
            .iter()
            .zip(&before)
            .all(|(p, n)| p.read(cx).interaction == *n);
        group(2, "dev", cx);
        self.send_input("echo AURA_DRAFT".into(), Some(button), false, w, cx);
        self.change_editor(Change::EditFinal, w, cx);
        if let Some(field) = self.ui.input.dialog.as_ref().and_then(|d| d.fields.first()) {
            field
                .1
                .update(cx, |f, cx| f.replace("echo AURA_SCOPE".into(), cx));
        }
        self.change_editor(Change::Save, w, cx);
        ok &= self.review_matches(b"echo AURA_SCOPE\r", &expected, cx);
        if ok {
            self.change_editor(Change::Save, w, cx);
        }
        for (i, (pane, record)) in panes.iter().zip(original).enumerate() {
            ok &= pane.read(cx).interaction == before[i] + u64::from(i % 2 == 0);
            pane.update(cx, |p, _| p.record = record);
        }
        ok &= self.tabs.focused().read(cx).broadcast_error.is_none();
        for i in [1, 3] {
            self.command(Cmd::Mark(i), w, cx);
        }
        self.tabs.focused().read(cx).focus.focus(w);
        ok
    }
}
