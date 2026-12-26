//! Switching focus never moves or recreates a session.
use crate::layout::{Edge, Tree};
pub struct Tab<T> {
    pub panes: Vec<T>,
    pub focus: usize,
    pub tree: Tree,
}

pub struct Workspace<T> {
    pub tabs: Vec<Tab<T>>,
    pub active: usize,
}

impl<T> Workspace<T> {
    pub fn new(pane: T) -> Self {
        Self {
            tabs: vec![Tab {
                panes: vec![pane],
                focus: 0,
                tree: Tree::Leaf(0),
            }],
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

    pub fn add(&mut self, pane: T) {
        self.active = self.tabs.len();
        self.tabs.push(Tab {
            panes: vec![pane],
            focus: 0,
            tree: Tree::Leaf(0),
        });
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
        if src != dst && self.tabs[dst].panes.len() >= 16 {
            return;
        }
        let t = &mut self.tabs[src];
        let p = t.panes.remove(i);
        if t.panes.is_empty() {
            self.tabs.remove(src);
            if src < dst {
                dst -= 1
            }
        } else {
            t.tree = t.tree.clone().remove(i).unwrap();
            t.focus = t
                .focus
                .saturating_sub(usize::from(t.focus > i))
                .min(t.panes.len() - 1);
            if src == dst && i < j {
                j -= 1
            }
        }
        self.active = dst;
        self.tabs[dst].focus = j;
        self.split(p, edge);
    }

    /// Focus the next sibling if possible, otherwise the previous one.
    /// False means the workspace is empty and its window must close.
    pub fn close(&mut self) -> bool {
        let tab = &mut self.tabs[self.active];
        tab.panes.remove(tab.focus);
        if tab.panes.is_empty() {
            self.tabs.remove(self.active);
            self.active = self.active.min(self.tabs.len().saturating_sub(1));
        } else {
            tab.tree = tab.tree.clone().remove(tab.focus).unwrap();
            tab.focus = tab.focus.min(tab.panes.len() - 1);
        }
        !self.tabs.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
