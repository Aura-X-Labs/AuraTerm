//! Windows exposes the existing workspace commands through a persistent menu bar.
use super::*;

impl Page {
    pub(in crate::workspace_ui) fn root(self) -> Self {
        self.parent().unwrap_or(self)
    }
}

fn overflow_items(hidden: &[Page]) -> Vec<Item> {
    hidden
        .iter()
        .map(|&page| Item::new(page.title(), "›", Cmd::Menu(page)))
        .collect()
}

fn adjacent(pages: &[Page], current: Page, right: bool) -> Option<Page> {
    let index = pages.iter().position(|&page| page == current)?;
    let step = if right { 1 } else { pages.len() - 1 };
    Some(pages[(index + step) % pages.len()])
}

impl Desktop {
    pub(in crate::workspace_ui) fn edit_field(
        &mut self,
        cmd: Cmd,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !matches!(cmd, Cmd::CopySelection | Cmd::PasteClipboard) {
            return false;
        }
        let Some(menu) = self
            .ui
            .menu
            .as_ref()
            .filter(|m| m.page() == Some(Page::Edit))
        else {
            return false;
        };
        // Only an explicit terminal focus may pass a title-menu paste through to the PTY.
        // In particular, never fall back to the terminal if a prompt has disappeared.
        if menu.restore.as_ref() == Some(&self.tabs.focused().read(cx).focus) {
            return false;
        }
        self.dismiss_menu(w, cx);
        let field = [
            self.ui.form.as_ref().map(|(_, field)| field),
            self.ui.bookmarks.as_ref().map(|bar| &bar.filter),
        ]
        .into_iter()
        .flatten()
        .find(|field| field.read(cx).focus.is_focused(w))
        .or_else(|| self.ui.input.focused_field(w, cx));
        let result = match field {
            Some(field) => field.update(cx, |field, cx| {
                if field.composing() {
                    Err("Finish composing text first")
                } else if matches!(cmd, Cmd::CopySelection) {
                    field.copy(cx)
                } else {
                    field.paste(cx)
                }
            }),
            None => Err("Focus a terminal or text field first"),
        };
        self.ui.message = result.err().unwrap_or_default().into();
        true
    }

    pub(super) fn title_items(&self, page: Page, w: &Window, cx: &Context<Self>) -> Vec<Item> {
        if page == Page::More {
            let lang = Language::from_settings(&self.ui.profile.settings);
            return overflow_items(&titlebar::menu_layout(w, lang).hidden);
        }
        #[cfg(feature = "workflows")]
        if page.is_hub() {
            return self.context_items(page, cx);
        }
        #[cfg(not(feature = "workflows"))]
        let _ = cx;
        page.bar_items(self.label == "Local")
    }

    pub(in crate::workspace_ui) fn refresh_overflow(
        &mut self,
        w: &mut Window,
        lang: Language,
        cx: &mut Context<Self>,
    ) {
        let Some(menu) = self
            .ui
            .menu
            .as_mut()
            .filter(|m| m.page() == Some(Page::More))
        else {
            return;
        };
        let hidden = titlebar::menu_layout(w, lang).hidden;
        if hidden.is_empty() {
            self.dismiss_menu(w, cx);
        } else if !menu
            .items
            .iter()
            .map(|i| i.label.as_ref())
            .eq(hidden.iter().map(|p| p.title()))
        {
            menu.items = overflow_items(&hidden);
            menu.selected = None;
            menu.scroll = ScrollHandle::new();
        }
    }

    pub(super) fn navigate_menubar(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(menu) = self.ui.menu.as_ref() else {
            return false;
        };
        let Some(page) = menu.page() else {
            return false;
        };
        let right = match e.keystroke.key.as_str() {
            "left" => false,
            "right" => true,
            _ => return false,
        };
        let lang = Language::from_settings(&self.ui.profile.settings);
        // Preserve the existing left-to-return and right-to-open submenu behavior.
        if (!right && page.back(w, lang).is_some())
            || (right
                && menu
                    .selected
                    .is_some_and(|i| matches!(menu.items[i].cmd, Cmd::Menu(_) | Cmd::Split(_))))
        {
            return false;
        }
        let layout = titlebar::menu_layout(w, lang);
        let current = if layout.hidden.contains(&page.root()) {
            Page::More
        } else {
            page.root()
        };
        if let Some(next) = adjacent(&layout.visible, current, right)
            && next != current
            && !e.is_held
        {
            self.show_menu(next, w, cx);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_overflow_is_ordered_and_arrows_wrap_at_the_edge() {
        let visible = [Page::File, Page::Edit, Page::More];
        assert!(adjacent(&visible, Page::File, false) == Some(Page::More));
        assert!(adjacent(&visible, Page::More, true) == Some(Page::File));
        assert!(adjacent(&visible, Page::Edit, true) == Some(Page::More));
        assert!(adjacent(&[], Page::File, false).is_none());
        let hidden = [Page::Bookmarks, Page::Help];
        let items = overflow_items(&hidden);
        assert!(
            items
                .iter()
                .zip(hidden)
                .all(|(i, p)| matches!(i.cmd, Cmd::Menu(q) if q == p))
        );
        assert!(overflow_items(&[]).is_empty());
    }
}
