//! Only bookmark IDs and public transport metadata belong in recent sessions.
use super::*;
use std::path::Path;

const LIMIT: usize = 6;

#[derive(Clone, PartialEq)]
pub(super) enum Recent {
    Bookmark(String),
    Direct(Endpoint),
}

impl Recent {
    fn decode(value: &Value) -> Option<Self> {
        if let Some(id) = value["bookmark"].as_str() {
            return (!id.is_empty()).then(|| Self::Bookmark(id.to_owned()));
        }
        Endpoint::from_session(value).ok().map(Self::Direct)
    }

    fn encode(&self) -> Value {
        match self {
            Self::Bookmark(id) => json!({"bookmark":id}),
            Self::Direct(ep) => ep.session(),
        }
    }
}

#[derive(Default)]
pub(crate) struct History {
    pub(super) items: Vec<Recent>,
    path: Option<PathBuf>,
}

impl History {
    pub(crate) fn load(profile: Option<&Path>) -> Self {
        let path = profile.map(|p| p.with_added_extension("recent.json"));
        let items = path
            .as_deref()
            .and_then(|p| profile::read(p).ok())
            .filter(|doc| doc["nativePreview"] == 1)
            .and_then(|doc| {
                Some(
                    doc["recent"]
                        .as_array()?
                        .iter()
                        .filter_map(Recent::decode)
                        .take(LIMIT)
                        .collect(),
                )
            })
            .unwrap_or_default();
        Self { items, path }
    }

    fn push(&mut self, item: Recent) {
        self.items.retain(|r| r != &item);
        self.items.insert(0, item);
        self.items.truncate(LIMIT);
    }

    pub(super) fn save(&self) -> Result<(), String> {
        if let Some(path) = &self.path {
            Profile::save_recents(path, self.items.iter().map(Recent::encode).collect())?;
        }
        Ok(())
    }
}

impl Desktop {
    pub(crate) fn track_recent(
        &self,
        pane: &Entity<Pane>,
        target: Endpoint,
        bookmark: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let activity = pane.read(cx).session.first_activity();
        // A pending password prompt, cancelled connection or refused socket
        // should never evict a usable destination from the recent list.
        cx.spawn(async move |view, cx| {
            if activity.recv().await.is_err() {
                return;
            }
            let _ = view.update(cx, |d, cx| {
                let item = match bookmark.filter(|id| !id.is_empty()) {
                    Some(id) => Recent::Bookmark(id),
                    None => Recent::Direct(target),
                };
                d.ui.recent.push(item);
                if let Err(e) = d.ui.recent.save() {
                    d.ui.message = e;
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_recents_round_trip_without_credentials_or_profile_writes() {
        let dir = std::env::temp_dir().join(profile::unique_id());
        let path = dir.join("workspace.json");
        let mut h = History::load(Some(&path));
        for i in 1..=8 {
            h.push(Recent::Direct(Endpoint::Tcp("demo".into(), i)));
        }
        let bookmark = Recent::Bookmark("safe-id".into());
        h.push(bookmark.clone());
        h.push(Recent::decode(&json!({"protocol":"ssh","host":"demo","user":"alice","password":"SECRET","privateKey":"SECRET"})).unwrap());
        h.push(bookmark.clone());
        h.save().unwrap();
        assert!(!path.exists());
        let saved = path.with_added_extension("recent.json");
        assert!(
            !profile::read(&saved)
                .unwrap()
                .to_string()
                .contains("SECRET")
        );
        let mut fresh = History::load(Some(&path));
        assert_eq!(fresh.items.len(), LIMIT);
        assert!(fresh.items[0] == bookmark);
        assert!(fresh.items == h.items);
        fresh.items.clear();
        fresh.save().unwrap();
        assert!(History::load(Some(&path)).items.is_empty());
        std::fs::remove_file(saved).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
