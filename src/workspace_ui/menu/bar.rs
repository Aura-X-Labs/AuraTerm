//! Redistribute the compact File/View catalog for persistent menu bars.
use super::*;

impl Page {
    fn category(self, cmd: Cmd) -> Self {
        match cmd {
            Cmd::Disconnect
            | Cmd::Reconnect
            | Cmd::Title
            | Cmd::Broadcast
            | Cmd::Split(_)
            | Cmd::Act(Action::Four | Action::Close) => Self::Session,
            Cmd::Find | Cmd::Repeat(_) => Self::Edit,
            Cmd::Bookmark | Cmd::ManageBookmarks => Self::Bookmarks,
            _ => self,
        }
    }

    pub(super) fn bar_items(self, local: bool) -> Vec<Item> {
        let item = Item::new;
        if self == Self::Help {
            return Self::help_items();
        }
        // Standalone SSH windows and tests own a single broker. Never present
        // commands that would treat that broker as the user's local shell.
        if !local && self == Self::Session {
            return Self::More.items(false);
        }
        let mut items = match self {
            Self::Edit => vec![
                item("Copy", "Ctrl ⇧ C", Cmd::CopySelection),
                item("Paste", "Ctrl ⇧ V", Cmd::PasteClipboard),
                item("Clear screen", "", Cmd::ClearScreen),
            ],
            Self::Bookmarks => vec![item("Search bookmarks", "", Cmd::SearchBookmarks)],
            _ => Vec::new(),
        };
        for source in [Self::File, Self::View] {
            for mut entry in source.items(local) {
                if source.category(entry.cmd) != self {
                    continue;
                }
                if !local && !matches!(entry.cmd, Cmd::Font(_) | Cmd::Theme | Cmd::Bookmarks) {
                    continue;
                }
                // Settings lives in the application menu on macOS.
                if cfg!(target_os = "macos") && matches!(entry.cmd, Cmd::Settings) {
                    continue;
                }
                if matches!(entry.cmd, Cmd::Save) {
                    entry.label = "Save workspace".into();
                    entry.divider = true;
                }
                entry.divider &= !items.is_empty();
                let new_session = matches!(entry.cmd, Cmd::NewSession);
                items.push(entry);
                if new_session && !MAC_SANDBOX {
                    items.push(item("Local Shell", "Ctrl ⇧ T", Cmd::Act(Action::Add)));
                }
            }
        }
        if self == Self::Session {
            // Group connection, split and session actions, with close last.
            items.sort_by_key(|entry| match entry.cmd {
                Cmd::Reconnect => 0,
                Cmd::Disconnect => 1,
                Cmd::Title => 2,
                Cmd::Broadcast => 4,
                Cmd::Act(Action::Close) => 5,
                _ => 3,
            });
            for entry in &mut items {
                entry.divider = matches!(entry.cmd, Cmd::Split(Edge::Right) | Cmd::Broadcast);
            }
        }
        #[cfg(windows)]
        if self == Self::File {
            items.push(item("Quit AuraTerm", "Alt F4", Cmd::Quit).separated());
        }
        items
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_commands_have_a_stable_home() {
        for (page, name) in [
            (Page::File, "Save workspace"),
            #[cfg(windows)]
            (Page::File, "Settings"),
            (Page::Edit, "Find"),
            (Page::Session, "Split →"),
            (Page::Session, "Split ↓"),
            (Page::Bookmarks, "Manage bookmarks"),
            (Page::View, "Toggle input bar"),
            (Page::Help, "Shortcuts"),
        ] {
            assert!(page.bar_items(true).iter().any(|i| i.label == name));
        }
        assert!(
            !Page::File
                .bar_items(false)
                .iter()
                .any(|i| matches!(i.cmd, Cmd::NewSession | Cmd::Act(Action::Add) | Cmd::Save))
        );
    }
}
