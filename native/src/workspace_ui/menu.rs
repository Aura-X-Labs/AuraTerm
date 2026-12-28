//! Title-bar menus take focus while open and float over the terminal grid.
use super::*;
use gpui::{FocusHandle, ScrollHandle};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Page {
    More,
    File,
    View,
    #[cfg(feature = "workflows")]
    Cloud,
    #[cfg(feature = "workflows")]
    Tools,
    #[cfg(feature = "workflows")]
    Group(usize),
}

pub(super) struct Dropdown {
    pub page: Page,
    focus: FocusHandle,
    restore: Option<FocusHandle>,
    scroll: ScrollHandle,
    items: Vec<Item>,
    selected: Option<usize>,
}

struct Item {
    label: &'static str,
    hint: &'static str,
    cmd: Cmd,
    divider: bool,
}

impl Item {
    fn new(label: &'static str, hint: &'static str, cmd: Cmd) -> Self {
        Self {
            label,
            hint,
            cmd,
            divider: false,
        }
    }

    fn separated(mut self) -> Self {
        self.divider = true;
        self
    }
}

impl Page {
    fn title(self) -> &'static str {
        match self {
            Self::More => "More",
            Self::File => "File",
            Self::View => "View",
            #[cfg(feature = "workflows")]
            Self::Tools => "Tools",
            #[cfg(feature = "workflows")]
            Self::Cloud => "Cloud",
            #[cfg(feature = "workflows")]
            Self::Group(i) => tools::GROUPS[i].0,
        }
    }
    fn parent(self) -> Option<Self> {
        match self {
            Self::File | Self::View => Some(Self::More),
            #[cfg(feature = "workflows")]
            Self::Group(i) => Some(Self::section(i)),
            _ => None,
        }
    }
    #[cfg(feature = "workflows")]
    pub(super) fn section(i: usize) -> Self {
        match tools::GROUPS[i].0 {
            "Account" | "Sync" | "Assist" | "Relay" => Self::Cloud,
            _ => Self::Tools,
        }
    }
    fn items(self, local: bool) -> Vec<Item> {
        let item = Item::new;
        match self {
            Self::More if !local => vec![
                item("Split →", "", Cmd::Split(Edge::Right)),
                item("Split ↓", "", Cmd::Split(Edge::Bottom)),
                item("2 × 2", "Ctrl ⇧ D", Cmd::Act(Action::Four)),
                item("Rename", "", Cmd::Title),
                item("Close", "Ctrl ⇧ W", Cmd::Act(Action::Close)),
            ],
            Self::More => vec![
                item("File", "›", Cmd::Menu(Self::File)),
                item("View", "›", Cmd::Menu(Self::View)),
                item("Settings", "", Cmd::Settings).separated(),
                item("Save", "Ctrl ⇧ S", Cmd::Save),
            ],
            Self::File => vec![
                item("New Session", "", Cmd::NewSession),
                item("SSH", "", Cmd::Ssh),
                item("Connect", "Ctrl ⇧ N", Cmd::Connect),
                item("Disconnect", "Ctrl ⇧ X", Cmd::Disconnect).separated(),
                item("Reconnect", "Ctrl ⇧ R", Cmd::Reconnect),
                item("Rename", "", Cmd::Title),
                item("Broadcast", "Ctrl ⇧ B", Cmd::Broadcast),
                item("Add bookmark", "", Cmd::Bookmark).separated(),
                item("Save", "Ctrl ⇧ S", Cmd::Save),
                item("Settings", "", Cmd::Settings),
                item("Close", "Ctrl ⇧ W", Cmd::Act(Action::Close)).separated(),
            ],
            Self::View => vec![
                item("Bookmarks", "", Cmd::Bookmarks),
                item("Manage bookmarks", "", Cmd::ManageBookmarks),
                item("Toggle input bar", "", Cmd::ToggleInput),
                item("Quick commands", "", Cmd::QuickCommands),
                item("Find", "Ctrl ⇧ F", Cmd::Find).separated(),
                item("Previous match", "⇧ F3", Cmd::Repeat(true)),
                item("Next match", "F3", Cmd::Repeat(false)),
                item("Split →", "Ctrl ⇧ E", Cmd::Split(Edge::Right)).separated(),
                item("Split ↓", "Ctrl ⇧ O", Cmd::Split(Edge::Bottom)),
                item("2 × 2", "Ctrl ⇧ D", Cmd::Act(Action::Four)),
                item("Larger text", "", Cmd::Font(1)).separated(),
                item("Smaller text", "", Cmd::Font(-1)),
                item("Switch theme", "", Cmd::Theme),
            ],
            #[cfg(feature = "workflows")]
            Self::Tools | Self::Cloud => {
                let mut items = tools::GROUPS
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| Self::section(*i) == self)
                    .map(|(i, (name, _))| item(name, "›", Cmd::Menu(Page::Group(i))))
                    .collect::<Vec<_>>();
                if self == Self::Tools {
                    items.push(item("Tool results", "Ctrl ⇧ P", Cmd::Results).separated());
                }
                items
            }
            #[cfg(feature = "workflows")]
            Self::Group(i) => tools::GROUPS[i]
                .1
                .iter()
                .map(|t| item(t.0, if t.2.is_empty() { "" } else { "…" }, Cmd::Run(i, *t)))
                .collect(),
        }
    }
}

impl Desktop {
    pub(super) fn show_menu(&mut self, page: Page, w: &mut Window, cx: &mut Context<Self>) {
        if self.ui.menu.as_ref().is_some_and(|menu| menu.page == page) {
            self.dismiss_menu(w, cx);
            return;
        }
        let restore = self
            .ui
            .menu
            .as_ref()
            .and_then(|m| m.restore.clone())
            .or_else(|| w.focused(cx));
        let focus = cx.focus_handle();
        focus.focus(w);
        let items = page.items(self.label == "Local");
        self.ui.menu = Some(Dropdown {
            page,
            focus,
            restore,
            items,
            selected: None,
            scroll: ScrollHandle::new(),
        });
        cx.notify();
    }

    pub(super) fn dismiss_menu(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(prev) = self.ui.menu.take().and_then(|menu| menu.restore) {
            prev.focus(w);
        } else {
            self.tabs.focused().read(cx).focus.focus(w);
        }
        cx.notify();
    }

    pub(super) fn menu_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = &mut self.ui.menu else {
            return;
        };
        let key = e.keystroke.key.as_str();
        match key {
            "escape" => self.dismiss_menu(w, cx),
            "left" => {
                if let Some(parent) = menu.page.parent() {
                    self.show_menu(parent, w, cx);
                }
            }
            "up" | "down" | "tab" => {
                let n = menu.items.len();
                let i = if key == "up" || (key == "tab" && e.keystroke.modifiers.shift) {
                    (menu.selected.unwrap_or(0) + n - 1) % n
                } else {
                    menu.selected.map_or(0, |i| (i + 1) % n)
                };
                menu.selected = Some(i);
                menu.scroll.scroll_to_item(i);
                cx.notify();
            }
            "right" | "enter" | "space" if !e.is_held => {
                if let Some(i) = menu.selected {
                    let cmd = menu.items[i].cmd;
                    if key != "right" || matches!(cmd, Cmd::Menu(_)) {
                        self.command(cmd, w, cx);
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dropdown {
    pub(super) fn render(
        &self,
        w: &Window,
        lang: Language,
        light: bool,
        cx: &Context<Desktop>,
    ) -> gpui::Div {
        let (bg, fg, muted, line, hover) = if light {
            (0xffffff, 0x223242, 0x526474, 0xdce4ec, 0xe4f4f0)
        } else {
            (0x202933, 0xe2eaf2, 0xa6b6c5, 0x36434f, 0x30434b)
        };
        let popup = div()
            .id("title-menu")
            .absolute()
            .top(px(42.))
            .right(px(8.))
            .occlude()
            .w(px(236.))
            .p(px(5.))
            .rounded(px(10.))
            .shadow_lg()
            .bg(rgb(bg))
            .border_1()
            .border_color(rgb(line))
            .text_color(rgb(fg))
            .text_size(px(13.));
        let available = w.viewport_size().height - px(64.);
        let (popup, available) = if let Some(parent) = self.page.parent() {
            let popup = popup.child(
                div()
                    .id("menu-back")
                    .flex()
                    .items_center()
                    .h(px(32.))
                    .mb_1()
                    .rounded_md()
                    .gap_2()
                    .px_2()
                    .cursor_pointer()
                    .text_color(rgb(muted))
                    .hover(move |s| s.bg(rgb(hover)))
                    .child(
                        gpui::svg()
                            .path("back")
                            .size(px(14.))
                            .text_color(rgb(muted)),
                    )
                    .child(lang.tr(self.page.title()))
                    .on_click(cx.listener(move |d, _, w, cx| d.show_menu(parent, w, cx))),
            );
            (popup, available - px(36.))
        } else {
            (popup, available)
        };
        let mut list = div()
            .id("menu-items")
            .max_h(available)
            .overflow_y_scroll()
            .track_scroll(&self.scroll);
        for (i, item) in self.items.iter().enumerate() {
            let cmd = item.cmd;
            let row = div()
                .id(("menu-command", i))
                .flex()
                .items_center()
                .h(px(30.))
                .px(px(10.))
                .gap_2()
                .rounded(px(6.))
                .cursor_pointer()
                .when(self.selected == Some(i), |r| r.bg(rgb(hover)))
                .hover(move |s| s.bg(rgb(hover)))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .child(lang.tr(item.label)),
                )
                .child(
                    div()
                        .text_color(rgb(muted))
                        .text_size(px(if item.hint == "›" { 18. } else { 11. }))
                        .child(item.hint),
                )
                .on_click(cx.listener(move |d, _, w, cx| d.command(cmd, w, cx)));
            list = list.child(
                div()
                    .when(item.divider, |r| {
                        r.child(div().mx_2().my_1().h(px(1.)).bg(rgb(line)))
                    })
                    .child(row),
            );
        }
        div()
            .absolute()
            .inset_0()
            .track_focus(&self.focus)
            .child(
                div()
                    .id("menu-backdrop")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|d, _, w, cx| {
                            cx.stop_propagation();
                            d.dismiss_menu(w, cx)
                        }),
                    ),
            )
            .child(popup.child(list))
    }
}

#[cfg(all(feature = "workflows", target_os = "macos"))]
mod mac {
    use super::*;
    use gpui::{Menu, MenuItem};

    gpui::actions!(auraterm, [Quit]);

    #[derive(Clone, PartialEq, gpui::Action)]
    #[action(no_json)]
    pub(crate) struct SystemCommand(Page, usize);

    // Use the same command lists in the title bar and the macOS menu bar.
    fn system_menu(page: Page, lang: Language) -> Menu {
        let mut items = Vec::new();
        for (index, entry) in page.items(true).iter().enumerate() {
            if entry.divider {
                items.push(MenuItem::separator());
            }
            if let Cmd::Menu(child) = entry.cmd {
                items.push(MenuItem::submenu(system_menu(child, lang)));
            } else {
                let suffix = if entry.hint == "…" { "…" } else { "" };
                items.push(MenuItem::action(
                    format!("{}{suffix}", lang.tr(entry.label)),
                    SystemCommand(page, index),
                ));
            }
        }
        Menu {
            name: lang.tr(page.title()).into(),
            items,
        }
    }

    pub(crate) fn install_system_menu(lang: Language, cx: &App) {
        cx.set_menus(vec![
            Menu {
                name: "AuraTerm".into(),
                items: vec![MenuItem::action(lang.tr("Quit AuraTerm"), Quit)],
            },
            system_menu(Page::File, lang),
            system_menu(Page::View, lang),
            system_menu(Page::Tools, lang),
            system_menu(Page::Cloud, lang),
        ]);
    }

    impl Desktop {
        pub(crate) fn system_command(
            &mut self,
            action: &SystemCommand,
            w: &mut Window,
            cx: &mut Context<Self>,
        ) {
            self.command(action.0.items(true)[action.1].cmd, w, cx);
        }
    }
}
#[cfg(all(feature = "workflows", target_os = "macos"))]
pub(crate) use mac::{Quit, install_system_menu};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_menu_keeps_hidden_commands_accessible() {
        let items = Page::More
            .items(true)
            .into_iter()
            .flat_map(|item| match item.cmd {
                Cmd::Menu(page) => page.items(true),
                _ => vec![item],
            })
            .collect::<Vec<_>>();
        for label in [
            "SSH",
            "Find",
            "Bookmarks",
            "Settings",
            "Split →",
            "Split ↓",
            "Toggle input bar",
            "Quick commands",
        ] {
            assert!(items.iter().any(|item| item.label == label));
        }
    }

    #[cfg(feature = "workflows")]
    #[test]
    fn tools_and_cloud_reach_every_registered_action_once() {
        let tools = Page::Tools.items(true);
        let cloud = Page::Cloud.items(true);
        assert_eq!(
            cloud.iter().map(|i| i.label).collect::<Vec<_>>(),
            ["Account", "Sync", "Assist", "Relay"]
        );
        assert_eq!(tools.len() + cloud.len(), tools::GROUPS.len() + 1);
        for (i, (label, group)) in tools::GROUPS.iter().enumerate() {
            let entry = tools
                .iter()
                .chain(&cloud)
                .find(|item| item.label == *label)
                .unwrap();
            let Cmd::Menu(page) = entry.cmd else {
                panic!("missing submenu")
            };
            let actions = page.items(true);
            assert_eq!(actions.len(), group.len());
            for (item, tool) in actions.iter().zip(*group) {
                assert!(matches!(item.cmd, Cmd::Run(index, t) if index == i && t.1 == tool.1));
            }
        }
    }
}
