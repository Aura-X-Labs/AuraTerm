//! Workspace menus take focus while open and float over the terminal grid.
use super::*;
use gpui::{FocusHandle, ScrollHandle};
use std::borrow::Cow;
mod arrange;
#[cfg(windows)]
mod windows;
pub(super) use arrange::Arrange;
#[cfg(feature = "workflows")]
mod hub;
#[cfg(feature = "workflows")]
pub(super) use hub::Hub;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Page {
    More,
    File,
    #[cfg(windows)]
    Edit,
    View,
    #[cfg(windows)]
    Session,
    #[cfg(windows)]
    Bookmarks,
    #[cfg(windows)]
    Help,
    #[cfg(feature = "workflows")]
    Cloud,
    #[cfg(feature = "workflows")]
    Tools,
    #[cfg(feature = "workflows")]
    Group(usize),
    #[cfg(feature = "workflows")]
    Shares,
    #[cfg(feature = "workflows")]
    Zmodem,
}

#[derive(PartialEq)]
enum Origin {
    Title(Page),
    Quick(Point<Pixels>),
    Pane {
        anchor: Point<Pixels>,
        link: Option<String>,
    },
    Layout {
        anchor: Point<Pixels>,
        heading: String,
        back: Option<usize>,
    },
}

pub(super) struct Dropdown {
    origin: Origin,
    #[cfg(windows)]
    pub(super) pointer: TitlePointer,
    #[cfg(windows)]
    pub(super) pending_hover: Option<(Page, gpui::Task<()>)>,
    focus: FocusHandle,
    restore: Option<FocusHandle>,
    #[cfg(feature = "workflows")]
    caption: Option<(&'static str, String)>,
    scroll: ScrollHandle,
    items: Vec<Item>,
    selected: Option<usize>,
}

#[cfg(windows)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TitlePointer {
    Idle,
    // Crossing a heading previews its menu. A click there should keep it open.
    Hover,
    // A press on the heading may end on an item instead of the heading.
    Pressed,
}

struct Item {
    label: Cow<'static, str>,
    hint: Cow<'static, str>,
    icon: Option<&'static str>,
    cmd: Cmd,
    divider: bool,
}

impl Item {
    fn new(label: &'static str, hint: &'static str, cmd: Cmd) -> Self {
        Self {
            label: Cow::Borrowed(label),
            hint: hint.into(),
            icon: None,
            cmd,
            divider: false,
        }
    }

    fn separated(mut self) -> Self {
        self.divider = true;
        self
    }
}

fn pane_items(has_link: bool, split: bool) -> Vec<Item> {
    let mut items = Vec::new();
    if has_link {
        let shortcut = if cfg!(target_os = "macos") {
            "⌘ Click"
        } else {
            "Ctrl Click"
        };
        items.extend([
            Item::new("Open link", shortcut, Cmd::OpenLink),
            Item::new("Copy link address", "", Cmd::CopyLinkAddress),
        ]);
    }
    let mut copy = Item::new("Copy", "", Cmd::CopySelection);
    copy.divider = has_link;
    items.extend([
        copy,
        Item::new("Paste", "", Cmd::PasteClipboard),
        Item::new("Clear screen", "", Cmd::ClearScreen),
        Item::new("Find", "Ctrl ⇧ F", Cmd::Find),
        Item::new("Split →", "", Cmd::Split(Edge::Right)).separated(),
        Item::new("Split ↓", "", Cmd::Split(Edge::Bottom)),
        Item::new("Reconnect", "", Cmd::Reconnect),
    ]);
    if split {
        items.extend([
            Item::new("Move to New Tab", "", Cmd::Act(Action::DetachPane)).separated(),
            Item::new("Unsplit All Panes", "", Cmd::Act(Action::Unsplit)),
        ]);
    }
    items
}

impl Page {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::More => "More",
            Self::File => "File",
            #[cfg(windows)]
            Self::Edit => "Edit",
            Self::View => "View",
            #[cfg(windows)]
            Self::Session => "Session",
            #[cfg(windows)]
            Self::Bookmarks => "Bookmarks",
            #[cfg(windows)]
            Self::Help => "Help",
            #[cfg(feature = "workflows")]
            Self::Tools => "Tools",
            #[cfg(feature = "workflows")]
            Self::Cloud => "Cloud",
            #[cfg(feature = "workflows")]
            Self::Group(i) => tools::GROUPS[i].0,
            #[cfg(feature = "workflows")]
            Self::Shares => "Bookmark sharing and subscriptions",
            #[cfg(feature = "workflows")]
            Self::Zmodem => "Zmodem",
        }
    }
    fn parent(self) -> Option<Self> {
        match self {
            #[cfg(not(windows))]
            Self::File | Self::View => Some(Self::More),
            #[cfg(feature = "workflows")]
            Self::Group(i) => Some(Self::section(i)),
            #[cfg(feature = "workflows")]
            Self::Shares => Some(Self::Cloud),
            #[cfg(feature = "workflows")]
            Self::Zmodem => Some(Self::Tools),
            _ => None,
        }
    }
    fn back(self, _w: &Window, _lang: Language) -> Option<Self> {
        #[cfg(windows)]
        if titlebar::menu_layout(_w, _lang).hidden.contains(&self) {
            return Some(Self::More);
        }
        self.parent()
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
            #[cfg(windows)]
            Self::Edit | Self::Session | Self::Bookmarks | Self::Help => self.windows_items(local),
            Self::More if !local => vec![
                item("Split →", "", Cmd::Split(Edge::Right)),
                item("Split ↓", "", Cmd::Split(Edge::Bottom)),
                item("2 × 2", "Ctrl ⇧ D", Cmd::Act(Action::Four)),
                item("Rename", "", Cmd::Title),
                item("Close", "Ctrl ⇧ W", Cmd::Act(Action::Close)),
            ],
            Self::More => vec![
                item(
                    "Command palette",
                    if cfg!(target_os = "macos") {
                        "⌘ ⇧ P"
                    } else {
                        "Ctrl ⇧ K"
                    },
                    Cmd::Palette,
                ),
                item("File", "›", Cmd::Menu(Self::File)),
                item("View", "›", Cmd::Menu(Self::View)),
                item("Settings", "", Cmd::Settings).separated(),
                item("Save", "Ctrl ⇧ S", Cmd::Save),
            ],
            Self::File => vec![
                item(
                    "New Session",
                    if cfg!(target_os = "macos") {
                        "⌘ N"
                    } else {
                        "Ctrl ⇧ N"
                    },
                    Cmd::NewSession,
                ),
                item("SSH", "", Cmd::Ssh),
                item("Disconnect", "Ctrl ⇧ X", Cmd::Disconnect).separated(),
                item("Reconnect", "Ctrl ⇧ R", Cmd::Reconnect),
                item("Rename", "", Cmd::Title),
                item("Broadcast", "Ctrl ⇧ B", Cmd::Broadcast),
                item("Add bookmark", "", Cmd::Bookmark).separated(),
                item("Save", "Ctrl ⇧ S", Cmd::Save),
                #[cfg(feature = "workflows")]
                item(
                    "Named workspaces",
                    "",
                    Cmd::Studio(studio::Op::Open(studio::Page::Layouts)),
                ),
                item(
                    "Recovery checklist",
                    "",
                    Cmd::Studio(studio::Op::Open(studio::Page::Recovery)),
                ),
                #[cfg(feature = "workflows")]
                item(
                    "Migration summary",
                    "",
                    Cmd::Studio(studio::Op::Open(studio::Page::Migration)),
                ),
                item("Settings", "", Cmd::Settings),
                item("Close", "Ctrl ⇧ W", Cmd::Act(Action::Close)).separated(),
            ],
            Self::View => vec![
                item(
                    "Command palette",
                    if cfg!(target_os = "macos") {
                        "⌘ ⇧ P"
                    } else {
                        "Ctrl ⇧ K"
                    },
                    Cmd::Palette,
                ),
                item("Bookmarks", "", Cmd::Bookmarks),
                item("Manage bookmarks", "", Cmd::ManageBookmarks),
                item("Toggle input bar", "", Cmd::ToggleInput),
                item("Quick commands", "", Cmd::QuickCommands),
                item(
                    "Serial controls & HEX",
                    "",
                    Cmd::Studio(studio::Op::Open(studio::Page::Device)),
                ),
                item(
                    "Pane events",
                    "",
                    Cmd::Studio(studio::Op::Open(studio::Page::Events)),
                ),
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
            Self::Shares => Self::Group(5)
                .items(local)
                .into_iter()
                .skip(tools::SYNC_ACTIONS)
                .collect(),
            #[cfg(feature = "workflows")]
            Self::Zmodem => Self::Group(0).items(local).into_iter().skip(8).collect(),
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
    #[cfg(windows)]
    pub(super) fn end_title_press(&mut self) {
        if let Some(menu) = &mut self.ui.menu
            && menu.pointer == TitlePointer::Pressed
        {
            menu.pointer = TitlePointer::Idle;
        }
    }

    pub(super) fn show_menu(&mut self, page: Page, w: &mut Window, cx: &mut Context<Self>) {
        if self
            .ui
            .menu
            .as_ref()
            .is_some_and(|menu| menu.origin == Origin::Title(page))
        {
            self.dismiss_menu(w, cx);
            return;
        }
        #[cfg(windows)]
        let items = self.title_items(page, w, cx);
        #[cfg(all(not(windows), feature = "workflows"))]
        let items = self.context_items(page, cx);
        #[cfg(all(not(windows), not(feature = "workflows")))]
        let items = page.items(self.label == "Local");
        if items.is_empty() {
            self.dismiss_menu(w, cx);
            return;
        }
        self.open_menu(Origin::Title(page), items, w, cx);
    }

    pub(super) fn show_pane_menu(
        &mut self,
        index: usize,
        anchor: Point<Pixels>,
        link: Option<String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.act(Action::Focus(index), w, cx);
        let items = pane_items(link.is_some(), self.tabs.current().panes.len() > 1);
        self.open_menu(Origin::Pane { anchor, link }, items, w, cx);
    }

    pub(super) fn pane_link_command(&mut self, cmd: Cmd, w: &mut Window, cx: &mut Context<Self>) {
        let Some(Origin::Pane { link, .. }) = self.ui.menu.as_mut().map(|menu| &mut menu.origin)
        else {
            return;
        };
        let link = link.take();
        self.dismiss_menu(w, cx);
        if let Some(url) = link {
            if matches!(cmd, Cmd::OpenLink) {
                self.tabs
                    .focused()
                    .update(cx, |pane, cx| pane.open_link(url, cx));
            } else {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(url));
            }
        }
    }

    pub(super) fn show_quick_menu(
        &mut self,
        anchor: Point<Pixels>,
        choices: Vec<(String, Cmd, bool)>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items = choices
            .into_iter()
            .map(|(name, cmd, active)| Item {
                label: Cow::Owned(name),
                hint: if active { "✓" } else { "" }.into(),
                icon: None,
                cmd,
                divider: false,
            })
            .collect();
        self.open_menu(Origin::Quick(anchor), items, w, cx);
    }

    fn open_menu(
        &mut self,
        origin: Origin,
        items: Vec<Item>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let restore = self
            .ui
            .menu
            .as_ref()
            .and_then(|m| m.restore.clone())
            .or_else(|| w.focused(cx));
        let focus = cx.focus_handle();
        focus.focus(w);
        self.ui.menu = Some(Dropdown {
            #[cfg(windows)]
            pointer: TitlePointer::Idle,
            #[cfg(windows)]
            pending_hover: None,
            #[cfg(feature = "workflows")]
            caption: match origin {
                Origin::Title(p) if p.is_hub() => Some(self.hub_title(p, cx)),
                _ => None,
            },
            origin,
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
        #[cfg(windows)]
        {
            if let Some(menu) = &mut self.ui.menu {
                menu.pending_hover = None;
            }
            if self.navigate_menubar(e, w, cx) {
                return;
            }
        }
        let Some(menu) = &mut self.ui.menu else {
            return;
        };
        let key = e.keystroke.key.as_str();
        match key {
            "escape" => self.dismiss_menu(w, cx),
            "left" => {
                if let Some(parent) = menu
                    .page()
                    .and_then(|p| p.back(w, Language::from_settings(&self.ui.profile.settings)))
                {
                    self.show_menu(parent, w, cx);
                } else if let Origin::Layout {
                    anchor,
                    back: Some(t),
                    ..
                } = menu.origin
                {
                    self.show_tab_menu(t, anchor, w, cx);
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
                    if key != "right"
                        || matches!(
                            cmd,
                            Cmd::Menu(_) | Cmd::Split(_) | Cmd::Arrange(Arrange::ChooseSide { .. })
                        )
                    {
                        self.command(cmd, w, cx);
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dropdown {
    pub(super) fn page(&self) -> Option<Page> {
        match self.origin {
            Origin::Title(page) => Some(page),
            Origin::Quick(_) | Origin::Pane { .. } | Origin::Layout { .. } => None,
        }
    }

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
        let width = if matches!(self.origin, Origin::Layout { .. }) {
            316.
        } else {
            236.
        };
        #[cfg(all(windows, feature = "workflows"))]
        let width = if self.page().is_some_and(Page::is_hub) {
            306.
        } else {
            width
        };
        let popup = div()
            .id("title-menu")
            .absolute()
            .occlude()
            .w(px(width))
            .p(px(5.))
            .rounded(px(10.))
            .shadow_lg()
            .bg(rgb(bg))
            .border_1()
            .border_color(rgb(line))
            .text_color(rgb(fg))
            .text_size(px(13.));
        let viewport = w.viewport_size();
        let (popup, available) = match self.origin {
            #[cfg(windows)]
            Origin::Title(page) => {
                let x = titlebar::menu_layout(w, lang).left(page.root());
                let left = px(x).min(viewport.width - px(width + 8.)).max(px(8.));
                (
                    popup.top(px(titlebar::MENU_HEIGHT)).left(left),
                    viewport.height - px(titlebar::MENU_HEIGHT + 22.),
                )
            }
            #[cfg(not(windows))]
            Origin::Title(_) => (
                popup
                    .top(px(titlebar::HEIGHT))
                    .right(px(8. + titlebar::caption_width(w))),
                viewport.height - px(titlebar::HEIGHT + 22.),
            ),
            Origin::Quick(anchor) | Origin::Pane { anchor, .. } | Origin::Layout { anchor, .. } => {
                let x = anchor
                    .x
                    .clamp(px(8.), (viewport.width - px(width + 8.)).max(px(8.)));
                let y = anchor.y.min(viewport.height - px(8.));
                if y >= viewport.height / 2. {
                    (popup.left(x).bottom(viewport.height - y), y - px(22.))
                } else {
                    let top = if matches!(self.origin, Origin::Quick(_)) {
                        y + px(36.)
                    } else {
                        y
                    };
                    (popup.left(x).top(top), viewport.height - top - px(22.))
                }
            }
        };
        #[cfg(feature = "workflows")]
        let (popup, available) = if let Some(page) = self.page().filter(|p| p.is_hub()) {
            let (title, subtitle) = self.caption.clone().unwrap_or(("", "".into()));
            #[cfg(not(windows))]
            let popup = {
                let offset =
                    titlebar::caption_width(w) + if page == Page::Tools { 72. } else { 40. };
                let width = (viewport.width - px(16.)).min(px(306.));
                popup.w(width).right(
                    (viewport.width - width - px(8.))
                        .min(px(offset))
                        .max(px(8.)),
                )
            };
            let popup = popup.when(page.parent().is_none(), |p| {
                p.child(
                    div()
                        .h(px(36.))
                        .px_2()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(lang.tr(title).to_owned()),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .max_w(px(164.))
                                .text_xs()
                                .truncate()
                                .text_color(rgb(muted))
                                .child(subtitle),
                        ),
                )
            });
            (
                popup,
                available
                    - if page.parent().is_none() {
                        px(36.)
                    } else {
                        px(0.)
                    },
            )
        } else {
            (popup, available)
        };
        let (popup, available) = if let Origin::Title(page) = self.origin
            && let Some(parent) = page.back(w, lang)
        {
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
                    .child(lang.tr(page.title()))
                    .on_click(cx.listener(move |d, _, w, cx| d.show_menu(parent, w, cx))),
            );
            (popup, available - px(36.))
        } else {
            (popup, available)
        };
        let (popup, available) = if let Origin::Layout {
            anchor,
            ref heading,
            back,
        } = self.origin
        {
            let header = div()
                .id("layout-back")
                .flex()
                .items_center()
                .gap_2()
                .h(px(32.))
                .px_2()
                .text_color(rgb(muted))
                .when_some(back, |h, t| {
                    h.rounded_md()
                        .cursor_pointer()
                        .hover(move |s| s.bg(rgb(hover)))
                        .child(
                            gpui::svg()
                                .path("back")
                                .size(px(14.))
                                .text_color(rgb(muted)),
                        )
                        .on_click(cx.listener(move |d, _, w, cx| d.show_tab_menu(t, anchor, w, cx)))
                })
                .child(div().min_w_0().truncate().child(heading.clone()));
            (popup.child(header), available - px(32.))
        } else {
            (popup, available)
        };
        let mut list = div()
            .id("menu-items")
            .max_h(available)
            .overflow_y_scroll()
            .track_scroll(&self.scroll);
        #[cfg(windows)]
        if self.page().is_some() {
            // Only a drag starting on a heading may select an item on release.
            // Normal clicks must still start and finish on the same row.
            list = list
                .capture_any_mouse_down(cx.listener(|d, _, _, _| d.end_title_press()))
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|d, _, _, _| d.end_title_press()),
                );
        }
        for (i, item) in self.items.iter().enumerate() {
            let cmd = item.cmd;
            let row = div()
                .id(("menu-command", i))
                .flex()
                .items_center()
                .h(px(if item.icon.is_some() { 36. } else { 30. }))
                .when_some(item.icon, |r, icon| {
                    r.child(gpui::svg().path(icon).size(px(16.)).text_color(rgb(muted)))
                })
                .px(px(10.))
                .when(
                    matches!(cmd, Cmd::QuickFilter(input_bar::Filter::Group(_))),
                    |r| r.pl(px(24.)),
                )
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
                        .child(match &item.label {
                            Cow::Borrowed(key) => lang.tr(key).to_owned(),
                            Cow::Owned(name) => name.clone(),
                        }),
                )
                .child(
                    div()
                        .text_color(rgb(muted))
                        .text_size(px(if item.hint == "›" { 18. } else { 11. }))
                        .max_w(px(132.))
                        .truncate()
                        .child(lang.tr(&item.hint).to_owned()),
                )
                .on_click(cx.listener(move |d, _, w, cx| d.command(cmd, w, cx)));
            #[cfg(windows)]
            let row = row.when_some(self.page(), |row, page| {
                row.on_mouse_up(
                    MouseButton::Left,
                    cx.listener(move |d, _, w, cx| {
                        if d.ui.menu.as_ref().is_some_and(|m| {
                            m.page() == Some(page) && m.pointer == TitlePointer::Pressed
                        }) {
                            cx.stop_propagation();
                            d.command(cmd, w, cx);
                        }
                    }),
                )
            });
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
                    .top(titlebar::inset(w))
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
            // Keep one AI preferences entry while preserving action indices.
            if let Cmd::Run(_, tools::Tool(_, key, _)) = entry.cmd {
                if matches!(key, "apikey" | "ai_clear_api_key" | "ai_test_connection") {
                    continue;
                }
                if key == "model" {
                    items.push(MenuItem::action(
                        lang.tr("AI settings").to_owned(),
                        SystemCommand(page, index),
                    ));
                    continue;
                }
            }
            if entry.divider {
                items.push(MenuItem::separator());
            }
            if let Cmd::Menu(child) = entry.cmd {
                items.push(MenuItem::submenu(system_menu(child, lang)));
            } else {
                let suffix = if entry.hint == "…" { "…" } else { "" };
                items.push(MenuItem::action(
                    format!("{}{suffix}", lang.tr(&entry.label)),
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

// Preserve shortcut labels and command identity in the global picker.
pub(super) fn workspace_commands() -> impl Iterator<Item = (&'static str, &'static str, String, Cmd)>
{
    [Page::File, Page::View].into_iter().flat_map(|p| {
        p.items(true).into_iter().filter_map(move |i| {
            let Cow::Borrowed(name) = i.label else {
                return None;
            };
            (!matches!(i.cmd, Cmd::Palette)).then(|| (p.title(), name, i.hint.into_owned(), i.cmd))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pane_link_actions_only_precede_the_usual_commands_on_links() {
        for split in [false, true] {
            let plain = pane_items(false, split);
            let linked = pane_items(true, split);
            assert!(matches!(plain[0].cmd, Cmd::CopySelection));
            assert!(!plain[0].divider);
            assert!(matches!(linked[0].cmd, Cmd::OpenLink));
            assert!(matches!(linked[1].cmd, Cmd::CopyLinkAddress));
            assert!(linked[2].divider);
            assert!(
                linked[2..]
                    .iter()
                    .map(|i| &i.label)
                    .eq(plain.iter().map(|i| &i.label))
            );
        }
    }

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
            cloud.iter().map(|i| i.label.as_ref()).collect::<Vec<_>>(),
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
