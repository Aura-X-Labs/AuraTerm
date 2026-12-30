//! Switching focus never moves or recreates a session.
use crate::layout::{Edge, Tree};

pub const MAX_PANES_PER_TAB: usize = 16;

pub struct Tab<T> {
    pub panes: Vec<T>,
    pub focus: usize,
    pub tree: Tree,
    /// Index in the original profile, independent of tab order and pane moves.
    pub(crate) restored_group: Option<usize>,
}

pub struct Workspace<T> {
    pub tabs: Vec<Tab<T>>,
    pub active: usize,
}

impl<T> Tab<T> {
    /// Storage indices in layout order, so all pane lists use the same numbering.
    pub fn panes_in_layout_order(&self) -> impl Iterator<Item = (usize, &T)> {
        self.tree
            .geometry()
            .0
            .into_iter()
            .map(|(i, _)| (i, &self.panes[i]))
    }

    fn single(pane: T) -> Self {
        Self {
            panes: vec![pane],
            focus: 0,
            tree: Tree::Leaf(0),
            restored_group: None,
        }
    }
}

impl<T> Workspace<T> {
    pub fn new(pane: T) -> Self {
        Self {
            tabs: vec![Tab::single(pane)],
            active: 0,
        }
    }

    pub fn map<U>(&self, mut f: impl FnMut(&T) -> U) -> Workspace<U> {
        Workspace {
            active: self.active,
            tabs: self
                .tabs
                .iter()
                .map(|tab| Tab {
                    tree: tab.tree.clone(),
                    focus: tab.focus,
                    panes: tab.panes.iter().map(&mut f).collect(),
                    restored_group: tab.restored_group,
                })
                .collect(),
        }
    }

    pub fn current(&self) -> &Tab<T> {
        &self.tabs[self.active]
    }

    pub fn focused(&self) -> &T {
        &self.current().panes[self.current().focus]
    }

    pub fn locate(&self, matches: impl Fn(&T) -> bool) -> Option<(usize, usize)> {
        self.tabs
            .iter()
            .enumerate()
            .find_map(|(t, tab)| tab.panes.iter().position(&matches).map(|i| (t, i)))
    }

    pub fn add(&mut self, pane: T) {
        self.active = self.tabs.len();
        self.tabs.push(Tab::single(pane));
    }

    pub fn close_split(&mut self, index: usize) {
        let count = self.current().panes.len();
        if count > 1 && index < count {
            self.remove(self.active, index);
        }
    }

    pub fn detach_focused(&mut self) {
        if self.current().panes.len() > 1 {
            let pane = self.remove(self.active, self.current().focus);
            self.active += 1;
            self.tabs.insert(self.active, Tab::single(pane));
        }
    }

    /// Replace the current split with adjacent tabs in layout order, keeping focus.
    pub fn unsplit(&mut self) {
        if self.current().panes.len() <= 1 {
            return;
        }
        let start = self.active;
        let tab = self.tabs.remove(start);
        let mut panes: Vec<_> = tab.panes.into_iter().map(Some).collect();
        let mut tabs = Vec::with_capacity(panes.len());
        for (i, _) in tab.tree.geometry().0 {
            if i == tab.focus {
                self.active = start + tabs.len();
            }
            tabs.push(Tab::single(panes[i].take().expect("unique pane in split")));
        }
        tabs[0].restored_group = tab.restored_group;
        self.tabs.splice(start..start, tabs);
    }

    pub fn four(&mut self, mut create: impl FnMut() -> T) {
        let panes = &mut self.tabs[self.active].panes;
        while panes.len() < 4 {
            panes.push(create());
        }
        if panes.len() == 4 {
            self.tabs[self.active].tree = Tree::quad()
        }
    }

    pub fn split(&mut self, pane: T, edge: Edge) {
        let t = &mut self.tabs[self.active];
        t.tree.insert(t.focus, t.panes.len(), edge);
        t.focus = t.panes.len();
        t.panes.push(pane);
    }

    /// Move the actual pane, never re-open its PTY. Center swaps, edges split.
    pub fn relocate(&mut self, from: (usize, usize), to: (usize, usize), edge: Edge) {
        let (src, i) = from;
        let (mut dst, mut j) = to;
        if from == to
            || self.tabs.get(src).is_none_or(|t| i >= t.panes.len())
            || self.tabs.get(dst).is_none_or(|t| j >= t.panes.len())
        {
            return;
        }
        if edge == Edge::Center {
            if src == dst {
                self.tabs[src].panes.swap(i, j)
            } else {
                let [a, b] = self.tabs.get_disjoint_mut([src, dst]).unwrap();
                std::mem::swap(&mut a.panes[i], &mut b.panes[j]);
            }
            self.active = dst;
            self.tabs[dst].focus = j;
            return;
        }
        if src != dst && self.tabs[dst].panes.len() >= MAX_PANES_PER_TAB {
            return;
        }
        if src < dst && self.tabs[src].panes.len() == 1 {
            dst -= 1;
        } else if src == dst && i < j {
            j -= 1;
        }
        let p = self.remove(src, i);
        self.active = dst;
        self.tabs[dst].focus = j;
        self.split(p, edge);
    }

    fn remove(&mut self, tab_index: usize, index: usize) -> T {
        let tab = &mut self.tabs[tab_index];
        let pane = tab.panes.remove(index);
        if tab.panes.is_empty() {
            self.tabs.remove(tab_index);
            if self.active > tab_index || self.active == self.tabs.len() {
                self.active = self.active.saturating_sub(1);
            }
        } else {
            if tab.focus == index {
                tab.focus = tab.tree.sibling(index).expect("pane in a split");
            }
            tab.focus -= usize::from(tab.focus > index);
            let tree = std::mem::replace(&mut tab.tree, Tree::Leaf(0));
            tab.tree = tree.remove(index).expect("remaining panes");
        }
        pane
    }

    /// Filter a snapshot without stealing focus from panes that survive.
    /// False means no panes remain.
    pub fn retain(&mut self, mut keep: impl FnMut(&T) -> bool) -> bool {
        for t in (0..self.tabs.len()).rev() {
            for i in (0..self.tabs[t].panes.len()).rev() {
                if !keep(&self.tabs[t].panes[i]) {
                    self.remove(t, i);
                }
            }
        }
        !self.tabs.is_empty()
    }

    /// Focus the next sibling if possible, otherwise the previous one.
    /// False means the workspace is empty and its window must close.
    pub fn close(&mut self) -> bool {
        self.remove(self.active, self.current().focus);
        !self.tabs.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nested() -> Workspace<char> {
        // A over C on the left, B on the right. Storage order is A, B, C.
        let mut tabs = Workspace::new('A');
        tabs.split('B', Edge::Right);
        tabs.tabs[0].focus = 0;
        tabs.split('C', Edge::Bottom);
        tabs
    }

    #[test]
    fn pane_lists_follow_the_layout_and_retain_the_focus_index() {
        let tabs = nested();
        let tab = tabs.current();
        let rows: Vec<_> = tab
            .panes_in_layout_order()
            .map(|(i, name)| (*name, i == tab.focus))
            .collect();
        assert_eq!(rows, [('A', false), ('C', true), ('B', false)]);
    }

    #[test]
    fn close_stays_within_the_collapsed_split() {
        let mut tabs = nested();
        tabs.tabs[0].focus = 0;
        assert!(tabs.close());
        assert_eq!(*tabs.focused(), 'C');
    }

    #[test]
    fn close_split_preserves_another_panes_focus_and_never_closes_the_tab() {
        let mut tabs = nested();
        tabs.close_split(0);
        assert_eq!(*tabs.focused(), 'C');
        assert_eq!(tabs.current().panes, ['B', 'C']);
        tabs.close_split(1);
        tabs.close_split(0);
        assert_eq!(*tabs.focused(), 'B');
        assert_eq!(tabs.current().tree, Tree::Leaf(0));
    }

    #[test]
    fn detach_inserts_next_to_source_and_promotes_sibling() {
        let mut tabs = nested();
        tabs.add('D');
        tabs.active = 0;
        tabs.detach_focused();
        assert_eq!(tabs.active, 1);
        assert_eq!(*tabs.focused(), 'C');
        assert_eq!(tabs.tabs[0].panes, ['A', 'B']);
        assert_eq!(tabs.tabs[0].focus, 0);
        assert_eq!(tabs.tabs[1].tree, Tree::Leaf(0));
        assert_eq!(tabs.tabs[2].panes, ['D']);
        tabs.detach_focused();
        assert_eq!(tabs.tabs.len(), 3);
    }

    #[test]
    fn unsplit_keeps_visual_order_focus_and_unrelated_tabs() {
        let mut tabs = nested();
        tabs.add('D');
        tabs.split('E', Edge::Bottom);
        tabs.active = 0;
        tabs.unsplit();
        assert_eq!(tabs.active, 1);
        assert_eq!(*tabs.focused(), 'C');
        assert_eq!(tabs.tabs.len(), 4);
        for (tab, pane) in tabs.tabs.iter().zip(['A', 'C', 'B']) {
            assert_eq!(tab.panes, [pane]);
            assert_eq!(tab.focus, 0);
            assert_eq!(tab.tree, Tree::Leaf(0));
        }
        assert_eq!(tabs.tabs[3].panes, ['D', 'E']);
        tabs.unsplit();
        assert_eq!(tabs.tabs.len(), 4);
    }

    #[test]
    fn moving_focus_promotes_its_sibling_in_the_background_tab() {
        let mut tabs = nested();
        tabs.add('D');
        tabs.relocate((0, 2), (1, 0), Edge::Left);
        assert_eq!(*tabs.focused(), 'C');
        tabs.active = 0;
        assert_eq!(*tabs.focused(), 'A');
    }

    #[test]
    fn filtering_keeps_each_tabs_focus_across_index_changes() {
        let mut tabs = nested();
        tabs.add('X');
        tabs.add('D');
        tabs.split('E', Edge::Right);
        tabs.split('F', Edge::Bottom);
        tabs.tabs[2].focus = 0;
        assert!(tabs.retain(|p| !matches!(p, 'A' | 'X' | 'F')));
        assert_eq!(tabs.active, 1);
        assert_eq!(*tabs.focused(), 'D');
        tabs.active = 0;
        assert_eq!(*tabs.focused(), 'C');
        assert!(!tabs.retain(|_| false));
        assert!(tabs.tabs.is_empty());
    }

    #[test]
    fn tab_switch_preserves_panes_and_focus_and_close_selects_nearest_sibling() {
        let mut tabs = Workspace::new(0);
        let mut ids = 1..;
        tabs.four(|| ids.next().unwrap());
        tabs.tabs[0].focus = 2;
        tabs.add(9);
        tabs.active = 0;
        assert_eq!(*tabs.focused(), 2);
        assert!(tabs.close());
        assert_eq!(*tabs.focused(), 3);
        assert!(tabs.close());
        assert_eq!(*tabs.focused(), 1);
        assert!(tabs.close());
        assert!(tabs.close());
        assert_eq!(*tabs.focused(), 9);
        assert!(!tabs.close());
    }
}
