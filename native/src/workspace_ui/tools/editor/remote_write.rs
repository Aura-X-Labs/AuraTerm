//! Bind the preview to the path, session and exact bytes about to be written.
use super::*;
use crate::field::validate_literal;

#[derive(Default)]
pub(super) struct WriteForm {
    review: Option<Review>,
    busy: bool,
    pub(super) saving: bool,
    _observers: Vec<gpui::Subscription>,
}

struct Review {
    path: String,
    original: Option<String>,
    draft: String,
}

impl Review {
    fn matches(&self, path: &str, content: &str) -> bool {
        self.path == path
            && self.draft == content
            && !content.is_empty()
            && self.original.as_deref() != Some(content)
    }

    fn summary(&self, lang: Language) -> String {
        let old = self.original.as_deref().unwrap_or("");
        let offset = old
            .chars()
            .zip(self.draft.chars())
            .take_while(|(a, b)| a == b)
            .map(|(c, _)| c.len_utf8())
            .sum::<usize>();
        let snippet = |text: &str| {
            let mut chars = text[offset..].chars();
            let mut sample: String = chars
                .by_ref()
                .take(80)
                .flat_map(char::escape_debug)
                .collect();
            if chars.next().is_some() {
                sample.push('…');
            }
            sample
        };
        let change = if self.original.is_none() {
            lang.tr("New file")
        } else {
            lang.tr("First change")
        };
        format!(
            "{change} · {} → {} {} · L{}\n− {}\n+ {}",
            old.len(),
            self.draft.len(),
            lang.tr("UTF-8 bytes"),
            old[..offset].matches('\n').count() + 1,
            snippet(old),
            snippet(&self.draft)
        )
    }
}

impl WriteForm {
    pub(super) fn new(fields: &[Entity<Field>], cx: &mut Context<Desktop>) -> Self {
        let observers = fields
            .iter()
            .map(|field| cx.observe(field, |_, _, cx| cx.notify()))
            .collect();
        Self {
            _observers: observers,
            ..Self::default()
        }
    }
}

impl Editor {
    fn current_review(&self, cx: &App) -> Option<&Review> {
        self.write
            .review
            .as_ref()
            .filter(|r| r.matches(&self.fields[0].read(cx).text, &self.fields[2].read(cx).text))
    }

    pub(super) fn submit_label(&self, cx: &App) -> &'static str {
        if self.tool.1 != "write" {
            "Confirm"
        } else if self.write.busy {
            "Please wait…"
        } else if self.current_review(cx).is_some() {
            "Save"
        } else if self.fields[2].read(cx).text.is_empty() {
            "Load file"
        } else {
            "Review changes"
        }
    }

    pub(super) fn summary(&self, lang: Language, cx: &App) -> Option<String> {
        self.current_review(cx).map(|r| r.summary(lang))
    }

    pub(super) fn input_error(&self, cx: &App) -> Option<&'static str> {
        self.fields.iter().find_map(|f| f.read(cx).input_error)
    }

    pub(super) fn submit_write(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> Result<(), String> {
        if self.write.busy {
            return Ok(());
        }
        if let Some(err) = self.input_error(cx) {
            return Err(err.into());
        }
        let path = self.fields[0].read(cx).text.clone();
        if path.trim().is_empty() {
            return Err("Complete all fields".into());
        }
        let draft = self.fields[2].read(cx).text.clone();
        validate_literal(&path, false, 0)?;
        validate_literal(&draft, true, 0)?;
        self.error.clear();
        let (api, data, saving) = if let Some(review) = self
            .write
            .review
            .as_mut()
            .filter(|r| !draft.is_empty() && r.path == path)
        {
            if review.original.as_ref() == Some(&draft) {
                return Err("Enter new content to review changes".into());
            }
            if review.draft != draft {
                review.draft = draft;
                return Ok(());
            }
            if self.fields[1].read(cx).text != "REPLACE" {
                return Err("Type REPLACE to confirm".into());
            }
            (
                "ssh_write_remote_text_file",
                json!({
                    "id": self.owner, "path":path, "content":draft,
                    "expected":review.original, "expect_missing":review.original.is_none()
                }),
                true,
            )
        } else {
            (
                "ssh_read_remote_text_file",
                json!({"id":self.owner, "path":path,"review":true}),
                false,
            )
        };
        let app = current().ok_or("No service runtime")?.app.clone();
        let request = self.fields[0].downgrade();
        self.write.busy = true;
        self.write.saving = saving;
        let task = svc::runtime().spawn(async move { app.invoke(api, data).await });
        cx.spawn_in(w, async move |view, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            let _ = view.update_in(cx, |d, w, cx| {
                let Some(e) =
                    d.ui.tools
                        .editor
                        .as_mut()
                        .filter(|e| e.fields[0].downgrade() == request)
                else {
                    return;
                };
                e.write.busy = false;
                e.write.saving = false;
                e.write.review = None;
                cx.notify();
                let value = match result {
                    Err(err) => {
                        e.error = err;
                        return;
                    }
                    Ok(v) => v,
                };
                if e.owner != d.tabs.focused().read(cx).session.id
                    || e.fields[0].read(cx).text != path
                    || e.fields[2].read(cx).text != draft
                {
                    e.error = if saving {
                        "Saved the reviewed version. New edits remain unsaved."
                    } else {
                        "Review changes"
                    }
                    .into();
                    return;
                }
                if saving {
                    d.ui.tools.editor = None;
                    d.tabs.focused().read(cx).focus.focus(w);
                    let lang = Language::from_settings(&d.ui.profile.settings);
                    d.ui.tools.append(lang.tr("Remote file saved"));
                    d.ui.tools.append("\n");
                    return;
                }
                let original = match value {
                    Value::Null => None,
                    Value::String(s) => Some(s),
                    _ => {
                        e.error = "Invalid fields".into();
                        return;
                    }
                };
                if let Some(text) = &original
                    && let Err(err) = validate_literal(text, true, 0)
                {
                    e.error = err.into();
                    return;
                }
                if draft.is_empty() {
                    if let Some(text) = &original {
                        e.fields[2].update(cx, |f, cx| f.replace(text.clone(), cx));
                    } else {
                        e.error = "New file".into();
                    }
                    e.fields[2].read(cx).focus.focus(w);
                } else if original.as_ref() == Some(&draft) {
                    e.error = "Enter new content to review changes".into();
                }
                e.write.review = Some(Review {
                    path,
                    original,
                    draft,
                });
            });
        })
        .detach();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn review_matches_only_the_exact_path_and_multiline_bytes() {
        let original = "中\r\n\tA| B \r\n";
        let draft = "中\r\n\tA| C \r\n";
        let review = Review {
            path: "a|b".into(),
            original: Some(original.into()),
            draft: draft.into(),
        };
        assert!(review.matches("a|b", draft));
        assert!(!review.matches("a", draft));
        assert!(!review.matches("a|b", draft.trim_end()));
        assert!(!review.matches("a|b", &draft.replace("\r\n", "\n")));
        assert!(!review.matches("a|b", &draft.replace('\t', " ")));
        let summary = review.summary(Language::English);
        assert!(summary.contains("L2\n− B \\r\\n\n+ C \\r\\n"));
    }
}
