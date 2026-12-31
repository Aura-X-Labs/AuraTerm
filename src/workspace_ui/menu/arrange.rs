//! Keep the target focused while choosing a session, even on a background tab.
use super::*;
use gpui::EntityId;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Arrange {
    New(EntityId, Edge),
    Local(EntityId, Edge),
    ChooseSide {
        source: EntityId,
        target: EntityId,
        anchor: Point<Pixels>,
    },
    Move {
        source: EntityId,
        target: EntityId,
        edge: Edge,
    },
}

fn sides(source: EntityId, target: EntityId, full: bool) -> Vec<Item> {
    [
        ("Insert left", "←", Edge::Left),
        ("Insert right", "→", Edge::Right),
        ("Insert above", "↑", Edge::Top),
        ("Insert below", "↓", Edge::Bottom),
        ("Swap panes", "⇄", Edge::Center),
    ]
    .into_iter()
    .filter(|(_, _, edge)| !full || *edge == Edge::Center)
    .map(|(label, hint, edge)| {
        Item::new(
            label,
            hint,
            Cmd::Arrange(Arrange::Move {
                source,
                target,
                edge,
            }),
        )
    })
    .collect()
}

impl Desktop {
    pub(crate) fn check_split_target(&self, target: EntityId) -> Result<(), String> {
        if self.tabs.focused().entity_id() != target {
            return Err("Layout changed · Refresh".into());
        }
        if self.tabs.current().panes.len() >= MAX_PANES_PER_TAB {
            return Err("16 panes per tab".into());
        }
        Ok(())
    }

    // Pane storage order can differ from visual order after a move. Number by
    // screen position so even identical local shell titles remain distinguishable.
    fn pane_choices(
        &self,
        t: usize,
        lang: Language,
        cx: &App,
        action: impl Fn(EntityId) -> Arrange,
    ) -> Vec<Item> {
        let tab = &self.tabs.tabs[t];
        tab.panes_in_layout_order()
            .enumerate()
            .filter_map(|(n, (_, pane))| {
                if pane == self.tabs.focused() {
                    return None;
                }
                let protocol = pane.read(cx).record["session"]["protocol"]
                    .as_str()
                    .unwrap_or("local");
                let mut hint = format!("{} {}", lang.tr("Tab"), t + 1);
                if tab.panes.len() > 1 {
                    hint.push_str(&format!(" · {}", n + 1));
                }
                let mut item = Item::new("", "", Cmd::Arrange(action(pane.entity_id())));
                item.label = Cow::Owned(display_title(pane, lang, cx));
                item.icon = Some(crate::title_icons::protocol_icon(protocol));
                item.hint = Cow::Owned(hint);
                Some(item)
            })
            .collect()
    }

    pub(crate) fn show_split_menu(
        &mut self,
        edge: Edge,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let target = self.tabs.focused().entity_id();
        if self.label != "Local" {
            // Standalone SSH and diagnostic windows use their own broker.
            self.check_split_target(target)?;
            self.tabs
                .split(self.ui.local(&self.broker, &mut self.next, cx), edge);
            self.tabs.focused().read(cx).focus.focus(w);
            return Ok(());
        }
        let lang = Language::from_settings(&self.ui.profile.settings);
        let full = self.tabs.current().panes.len() >= MAX_PANES_PER_TAB;
        let mut items = Vec::new();
        if !full {
            let mut new = Item::new(
                "New session or bookmark",
                "…",
                Cmd::Arrange(Arrange::New(target, edge)),
            );
            new.icon = Some("add");
            items.push(new);
            if !MAC_SANDBOX {
                let mut local = Item::new(
                    "Local Shell",
                    "",
                    Cmd::Arrange(Arrange::Local(target, edge)),
                );
                local.icon = Some("terminal");
                items.push(local);
            }
        }
        for t in 0..self.tabs.tabs.len() {
            if full && t != self.tabs.active {
                continue;
            }
            let mut group = self.pane_choices(t, lang, cx, |source| Arrange::Move {
                source,
                target,
                edge,
            });
            if let Some(first) = group.first_mut() {
                first.divider = !items.is_empty();
            }
            items.extend(group);
        }
        let direction = if edge == Edge::Right {
            "Split →"
        } else {
            "Split ↓"
        };
        let heading = format!(
            "{} · {}",
            lang.tr(direction),
            if full {
                lang.tr("16 panes per tab").to_owned()
            } else {
                display_title(self.tabs.focused(), lang, cx)
            }
        );
        let anchor = gpui::point(w.viewport_size().width, px(titlebar::HEIGHT));
        self.open_menu(
            Origin::Layout {
                anchor,
                heading,
                back: None,
            },
            items,
            w,
            cx,
        );
        Ok(())
    }

    pub(crate) fn show_tab_menu(
        &mut self,
        t: usize,
        anchor: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.tabs.get(t) else {
            return;
        };
        if t == self.tabs.active {
            self.show_pane_menu(tab.focus, anchor, None, w, cx);
            return;
        }
        let target = self.tabs.focused().entity_id();
        if tab.panes.len() == 1 {
            self.show_sides(t, 0, anchor, w, cx);
            return;
        }
        let lang = Language::from_settings(&self.ui.profile.settings);
        let items = self.pane_choices(t, lang, cx, |source| Arrange::ChooseSide {
            source,
            target,
            anchor,
        });
        let heading = lang.tr("Choose a pane").to_owned();
        self.open_menu(
            Origin::Layout {
                anchor,
                heading,
                back: None,
            },
            items,
            w,
            cx,
        );
    }

    fn show_sides(
        &mut self,
        t: usize,
        i: usize,
        anchor: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = &self.tabs.tabs[t];
        let source = &tab.panes[i];
        let target = self.tabs.focused();
        let lang = Language::from_settings(&self.ui.profile.settings);
        let full = self.tabs.current().panes.len() >= MAX_PANES_PER_TAB;
        let heading = if full {
            lang.tr("16 panes per tab").to_owned()
        } else {
            format!(
                "{} → {}",
                display_title(source, lang, cx),
                display_title(target, lang, cx)
            )
        };
        let items = sides(source.entity_id(), target.entity_id(), full);
        let back = (tab.panes.len() > 1).then_some(t);
        self.open_menu(
            Origin::Layout {
                anchor,
                heading,
                back,
            },
            items,
            w,
            cx,
        );
    }

    fn move_source(&self, source: EntityId, target: EntityId) -> Result<(usize, usize), String> {
        if self.tabs.focused().entity_id() != target || source == target {
            return Err("Layout changed · Refresh".into());
        }
        self.tabs
            .locate(|p| p.entity_id() == source)
            .ok_or_else(|| "Layout changed · Refresh".into())
    }

    pub(crate) fn arrange(
        &mut self,
        action: Arrange,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        match action {
            Arrange::New(target, edge) => {
                self.check_split_target(target)?;
                self.open_split_picker(edge, w, cx);
            }
            Arrange::Local(target, edge) => {
                self.connect(Endpoint::Local, Placement::Split(target, edge), w, cx)?;
            }
            Arrange::ChooseSide {
                source,
                target,
                anchor,
            } => {
                let (t, i) = self.move_source(source, target)?;
                self.show_sides(t, i, anchor, w, cx);
            }
            Arrange::Move {
                source,
                target,
                edge,
            } => {
                let from = self.move_source(source, target)?;
                if from.0 != self.tabs.active && edge != Edge::Center {
                    self.check_split_target(target)?;
                }
                let to = (self.tabs.active, self.tabs.current().focus);
                self.reset_input(w, cx);
                self.tabs.relocate(from, to, edge);
                self.tabs.focused().read(cx).focus.focus(w);
            }
        }
        Ok(())
    }
}

// Called at the end of --p2-smoke, with four existing test panes.
impl Desktop {
    pub(crate) fn split_menu_smoke(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let opened = self.next;
        self.act(Action::Unsplit, w, cx);
        let ids = |d: &Desktop| {
            d.tabs
                .current()
                .panes
                .iter()
                .map(|p| p.entity_id())
                .collect::<Vec<_>>()
        };
        let [a, b, c, d] = std::array::from_fn(|i| self.tabs.tabs[i].panes[0].entity_id());
        self.act(Action::Select(3), w, cx);
        self.command(Cmd::Split(Edge::Right), w, cx);
        let pick = self
            .ui
            .menu
            .as_ref()
            .unwrap()
            .items
            .iter()
            .find_map(|item| match item.cmd {
                Cmd::Arrange(Arrange::Move { source, .. }) if source == b => Some(item.cmd),
                _ => None,
            })
            .expect("earlier tab in split menu");
        self.command(pick, w, cx);
        assert_eq!(ids(self), [d, b]);
        assert_eq!(self.tabs.active, 2);
        assert_eq!(self.tabs.focused().entity_id(), b);
        assert!(self.tabs.current().tree.geometry().1[0].vertical);

        // Right-click the group and choose its non-focused pane D.
        self.act(Action::Select(1), w, cx);
        assert!(
            self.run_cmd(pick, w, cx).is_err(),
            "stale target was accepted"
        );
        self.show_tab_menu(2, Point::default(), w, cx);
        let choose = self.ui.menu.as_ref().unwrap().items[0].cmd;
        self.command(choose, w, cx);
        assert_eq!(self.tabs.focused().entity_id(), c);
        let bottom = self
            .ui
            .menu
            .as_ref()
            .unwrap()
            .items
            .iter()
            .find(|item| item.label == "Insert below")
            .unwrap()
            .cmd;
        self.command(bottom, w, cx);
        assert_eq!(ids(self), [c, d]);
        assert!(!self.tabs.current().tree.geometry().1[0].vertical);
        assert_eq!(self.tabs.tabs[0].panes[0].entity_id(), a);
        assert_eq!(self.tabs.tabs[2].panes[0].entity_id(), b);
        assert_eq!(self.tabs.focused().entity_id(), d);
        assert!(self.tabs.focused().read(cx).focus.is_focused(w));
        assert_eq!(self.next, opened);
        println!("AURATERM_SPLIT_SMOKE menu=ok tab=ok identity=ok focus=ok stale=blocked");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_menu_keeps_the_chosen_source_and_only_allows_swaps_at_capacity() {
        let source = EntityId::from(1);
        let target = EntityId::from(2);
        let edges = |full| {
            sides(source, target, full)
                .into_iter()
                .map(|item| {
                    let Cmd::Arrange(Arrange::Move {
                        source: from,
                        target: to,
                        edge,
                    }) = item.cmd
                    else {
                        panic!("missing pane move");
                    };
                    assert_eq!((from, to), (source, target));
                    edge
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            edges(false),
            [
                Edge::Left,
                Edge::Right,
                Edge::Top,
                Edge::Bottom,
                Edge::Center
            ]
        );
        assert_eq!(edges(true), [Edge::Center]);
    }
}
