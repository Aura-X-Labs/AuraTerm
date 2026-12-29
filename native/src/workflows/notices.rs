//! High-rate notifications may shed load. A result that releases UI state
//! must survive unrelated traffic until the desktop consumes it.
use serde_json::Value;
use std::collections::VecDeque;

const CAPACITY: usize = 256;
type Notice = (String, Value);

#[derive(Default)]
pub(super) struct Notices {
    regular: VecDeque<(u64, Notice)>,
    results: VecDeque<(u64, Notice)>,
    sequence: u64,
    dropped: u64,
}

impl Notices {
    pub fn push(&mut self, name: &str, value: Value) {
        let transfer = name == "ssh-transfer-progress" || name.starts_with("zmodem:");
        if transfer && value["status"] == "progress" {
            // Progress is a snapshot, not a delta. Keep concurrent jobs independent.
            if let Some((_, (_, old))) = self.regular.iter_mut().rev().find(|(_, (n, v))| {
                n == name
                    && v["status"] == "progress"
                    && v["id"] == value["id"]
                    && v["transferId"] == value["transferId"]
                    && v["direction"] == value["direction"]
            }) {
                *old = value;
                return;
            }
        }
        if name == "ai-stream" && value["kind"] == "delta" {
            // Preserve order within a request even if other producers interleave.
            if let Some((_, (_, last))) = self
                .results
                .iter_mut()
                .rev()
                .find(|(_, (n, v))| n == name && v["requestId"] == value["requestId"])
                && last["kind"] == "delta"
                && let Some(text) = value["text"].as_str()
                && let Value::String(previous) = &mut last["text"]
            {
                previous.push_str(text);
                return;
            }
        }
        let important = matches!(
            name,
            "hub-sync"
                | "hub-account"
                | "pending-copy"
                | "panel-result"
                | "remote-directory"
                | "transfer-ended"
                | "ai-stream"
                | "control-expired"
                | "log-error"
                | "reply-error"
                | "guest-input"
        ) || (transfer
            && matches!(
                value["status"].as_str(),
                Some("completed" | "cancelled" | "failed" | "error")
            ));
        if important {
            if matches!(
                name,
                "reply-error" | "guest-input" | "log-error" | "hub-account"
            ) && self
                .results
                .iter()
                .any(|(_, (n, v))| n == name && v["id"] == value["id"] && *v == value)
            {
                return;
            }
            self.result(name, value);
            return;
        }
        if self.regular.len() == CAPACITY {
            self.regular.pop_front();
            self.dropped += 1;
        }
        self.sequence += 1;
        self.regular
            .push_back((self.sequence, (name.to_owned(), value)));
    }

    // Also used for localized command names, whose role cannot be inferred
    // by comparing English labels in the router.
    pub fn result(&mut self, name: &str, value: Value) {
        self.sequence += 1;
        self.results
            .push_back((self.sequence, (name.to_owned(), value)));
    }

    pub fn drain(&mut self) -> Vec<Notice> {
        let mut all = Vec::with_capacity(self.regular.len() + self.results.len());
        while let (Some((a, _)), Some((b, _))) = (self.regular.front(), self.results.front()) {
            let queue = if a < b {
                &mut self.regular
            } else {
                &mut self.results
            };
            if let Some((_, notice)) = queue.pop_front() {
                all.push(notice);
            }
        }
        all.extend(
            self.regular
                .drain(..)
                .chain(self.results.drain(..))
                .map(|(_, n)| n),
        );
        if self.dropped > 0 {
            all.push((
                "notifications-skipped".into(),
                Value::from(std::mem::take(&mut self.dropped)),
            ));
        }
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn noisy_rules_and_progress_never_evict_terminal_events() {
        let mut q = Notices::default();
        q.push("panel-result", json!({"error":"closed","revision":7}));
        q.push("hub-sync", json!(false));
        q.push(
            "ssh-transfer-progress",
            json!({"transferId":"a","status":"completed"}),
        );
        q.push("ai-stream", json!({"requestId":"r","kind":"cancelled"}));
        q.result("同步", json!("failed"));
        for n in 0..1000 {
            q.push("rule-match", json!(n));
            q.push(
                "ssh-transfer-progress",
                json!({"transferId":"b","status":"progress","n":n}),
            );
        }
        let events = q.drain();
        assert_eq!(events[0].1["revision"], 7);
        assert_eq!(events[1].1, false);
        assert_eq!(events[2].1["status"], "completed");
        assert_eq!(events[3].1["kind"], "cancelled");
        assert_eq!(events[4].0, "同步");
        assert_eq!(events.len(), 5 + CAPACITY + 1);
        assert_eq!(events.last().unwrap().0, "notifications-skipped");
        assert!(q.drain().is_empty());
    }

    #[test]
    fn coalescing_separates_transfers_and_preserves_unicode_and_completion_order() {
        let mut q = Notices::default();
        for n in 0..100 {
            for id in ["a", "b"] {
                q.push(
                    "ssh-transfer-progress",
                    json!({"id":"s","transferId":id,"status":"progress","n":n}),
                );
                q.push(
                    "ai-stream",
                    json!({"requestId":id,"kind":"delta","text":format!("中{id}")}),
                );
            }
        }
        q.push("ai-stream", json!({"requestId":"a","kind":"done"}));
        let events = q.drain();
        assert_eq!(events.len(), 5);
        assert_eq!(events[0].1["n"], 99);
        assert_eq!(events[1].1["text"], "中a".repeat(100));
        assert_eq!(events[2].1["transferId"], "b");
        assert_eq!(events[3].1["text"], "中b".repeat(100));
        assert_eq!(events[4].1["kind"], "done");
    }
}
