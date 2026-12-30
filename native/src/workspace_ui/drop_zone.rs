use super::*;
use auraterm_native::layout::Tree;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum DropZone {
    Pane(usize, Edge),
    Full,
}

impl DropZone {
    /// Hit-test the same way for the preview and the final mouse release.
    pub(super) fn at<T>(tabs: &Workspace<T>, from: (usize, usize), x: f32, y: f32) -> Option<Self> {
        let tab = tabs.current();
        let (i, edge) = tab.tree.geometry().0.into_iter().find_map(|(i, rect)| {
            if from == (tabs.active, i) {
                return None;
            }
            Some((i, rect.edge(x, y)?))
        })?;
        if from.0 != tabs.active && edge != Edge::Center && tab.panes.len() >= MAX_PANES_PER_TAB {
            Some(Self::Full)
        } else {
            Some(Self::Pane(i, edge))
        }
    }

    pub(super) fn preview(
        self,
        tree: &Tree,
        lang: Language,
        accent: u32,
        base: u32,
    ) -> Option<gpui::Div> {
        let (area, label, bg, fg) = match self {
            Self::Full => (div().size_full(), "16 panes per tab", 0x9a3412, 0xffffff),
            Self::Pane(i, edge) => {
                let (_, mut r) = tree.geometry().0.into_iter().find(|(j, _)| *j == i)?;
                let label = match edge {
                    Edge::Left => {
                        r.w *= 0.5;
                        "Insert left"
                    }
                    Edge::Right => {
                        r.w *= 0.5;
                        r.x += r.w;
                        "Insert right"
                    }
                    Edge::Top => {
                        r.h *= 0.5;
                        "Insert above"
                    }
                    Edge::Bottom => {
                        r.h *= 0.5;
                        r.y += r.h;
                        "Insert below"
                    }
                    Edge::Center => "Swap panes",
                };
                let area = div()
                    .left(relative(r.x))
                    .top(relative(r.y))
                    .w(relative(r.w))
                    .h(relative(r.h))
                    .border_2()
                    .border_color(rgb(accent))
                    .bg(gpui::rgba(0x57c3b044));
                (area, label, accent, base)
            }
        };
        Some(
            area.absolute()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .flex_none()
                        .rounded_md()
                        .shadow_md()
                        .px_2()
                        .py_1()
                        .text_xs()
                        .bg(rgb(bg))
                        .text_color(rgb(fg))
                        .child(lang.tr(label).to_owned()),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_other_panes_are_targets_and_centers_swap() {
        let mut tabs = Workspace::new(0);
        tabs.add(1);
        for (x, y, edge) in [
            (0.1, 0.5, Edge::Left),
            (0.9, 0.5, Edge::Right),
            (0.5, 0.1, Edge::Top),
            (0.5, 0.9, Edge::Bottom),
            (0.5, 0.5, Edge::Center),
        ] {
            assert_eq!(
                DropZone::at(&tabs, (0, 0), x, y),
                Some(DropZone::Pane(0, edge))
            );
            assert_eq!(DropZone::at(&tabs, (1, 0), x, y), None);
        }
        assert_eq!(DropZone::at(&tabs, (0, 0), 0.5, -0.1), None);
    }

    #[test]
    fn full_tab_still_accepts_swaps_and_internal_rearrangement() {
        let mut tabs = Workspace::new(0);
        tabs.add(1);
        for n in 2..=MAX_PANES_PER_TAB {
            tabs.split(n, Edge::Right);
        }
        assert_eq!(DropZone::at(&tabs, (0, 0), 0.1, 0.5), Some(DropZone::Full));
        assert_eq!(
            DropZone::at(&tabs, (0, 0), 0.25, 0.5),
            Some(DropZone::Pane(0, Edge::Center))
        );
        assert_eq!(
            DropZone::at(&tabs, (1, 1), 0.1, 0.5),
            Some(DropZone::Pane(0, Edge::Left))
        );
    }
}
