//! Switching focus never moves or recreates a session.
pub struct Tab<T> {
    pub panes: Vec<T>,
    pub focus: usize,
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
            }],
            active: 0,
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
        });
    }

    pub fn four(&mut self, mut create: impl FnMut() -> T) {
        let panes = &mut self.tabs[self.active].panes;
        while panes.len() < 4 {
            panes.push(create());
        }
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
