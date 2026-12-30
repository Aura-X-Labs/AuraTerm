//! Windows uses a non-client menu row above the session strip.
use super::*;
use menu::{Page, TitlePointer};

pub(in crate::workspace_ui) const MENU_HEIGHT: f32 = 32.;
pub(super) const TAB_HEIGHT: f32 = 36.;
const MENU_START: f32 = 36.;
const MIN_DRAG: f32 = 42.;
const MORE_WIDTH: f32 = 34.;

pub(in crate::workspace_ui) struct MenuLayout {
    pub(in crate::workspace_ui) visible: Vec<Page>,
    pub(in crate::workspace_ui) hidden: Vec<Page>,
    lang: Language,
    compact: bool,
}

impl MenuLayout {
    fn new(lang: Language, available: f32, services: bool) -> Self {
        let mut layout = Self {
            visible: vec![
                Page::File,
                Page::Edit,
                Page::View,
                Page::Session,
                Page::Bookmarks,
            ],
            hidden: Vec::new(),
            lang,
            compact: false,
        };
        #[cfg(feature = "workflows")]
        if services {
            layout.visible.extend([Page::Tools, Page::Cloud]);
        }
        #[cfg(not(feature = "workflows"))]
        let _ = services;
        layout.visible.push(Page::Help);
        if layout.total_width() > available {
            layout.compact = true;
        }
        if layout.total_width() > available {
            let mut remaining = available - MORE_WIDTH;
            let shown = layout
                .visible
                .iter()
                .take_while(|page| {
                    remaining -= layout.width(**page);
                    remaining >= 0.
                })
                .count();
            layout.hidden = layout.visible.split_off(shown);
            layout.visible.push(Page::More);
        }
        layout
    }

    fn total_width(&self) -> f32 {
        self.visible.iter().map(|p| self.width(*p)).sum()
    }

    fn width(&self, page: Page) -> f32 {
        if page == Page::More {
            return MORE_WIDTH;
        }
        // The same logical widths position the buttons and their popups.
        let text = match self.lang {
            Language::Chinese => 26.,
            Language::English => match page {
                Page::Bookmarks => 70.,
                Page::Session => 49.,
                #[cfg(feature = "workflows")]
                Page::Cloud => 40.,
                #[cfg(feature = "workflows")]
                Page::Tools => 34.,
                Page::View | Page::Help => 34.,
                _ => 26.,
            },
        };
        text + if self.compact { 16. } else { 22. }
    }

    fn button(&self, root: Page) -> Page {
        if self.hidden.contains(&root) {
            Page::More
        } else {
            root
        }
    }

    pub(in crate::workspace_ui) fn left(&self, root: Page) -> f32 {
        let button = self.button(root);
        MENU_START
            + self
                .visible
                .iter()
                .take_while(|p| **p != button)
                .map(|p| self.width(*p))
                .sum::<f32>()
    }
}

pub(in crate::workspace_ui) fn menu_layout(window: &Window, lang: Language) -> MenuLayout {
    #[cfg(feature = "workflows")]
    let services = auraterm_native::workflows::current().is_some();
    #[cfg(not(feature = "workflows"))]
    let services = false;
    let width: f32 = window.viewport_size().width.into();
    MenuLayout::new(
        lang,
        width - MENU_START - caption_width(window) - MIN_DRAG,
        services,
    )
}

fn drag(window: &Window) -> gpui::Div {
    div().h_full().pt(resize_edge(window)).child(
        div()
            .size_full()
            .window_control_area(gpui::WindowControlArea::Drag),
    )
}

impl Desktop {
    fn hover_heading(&mut self, page: Page, entered: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.ui.menu.as_mut().filter(|m| m.page().is_some()) else {
            return;
        };
        if !entered {
            // GPUI can report entering the next heading before leaving this one.
            if matches!(menu.pending_hover, Some((target, _)) if target == page) {
                menu.pending_hover = None;
            }
            return;
        }
        // A diagonal path to the first row often crosses another heading. Only
        // switch on dwell. Leaving, clicking or dismissing drops the pending task.
        if menu.page() != Some(page) {
            menu.pending_hover = Some((
                page,
                cx.spawn_in(w, async move |view, cx| {
                    Timer::after(Duration::from_millis(100)).await;
                    let _ = view.update_in(cx, |d, w, cx| d.point_at_menu(page, false, w, cx));
                }),
            ));
        }
    }

    fn point_at_menu(
        &mut self,
        page: Page,
        press: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Several mouse events can share a rendered frame. Read the live menu,
        // not the highlight captured when we last painted the heading.
        let active = self.ui.menu.as_ref().and_then(menu::Dropdown::page);
        if !press {
            let Some(current) = active else { return };
            let lang = Language::from_settings(&self.ui.profile.settings);
            if menu_layout(window, lang).button(current.root()) == page {
                return;
            }
        }
        let pointer = self.ui.menu.as_ref().map(|m| m.pointer);
        if active != Some(page) || pointer != Some(TitlePointer::Hover) {
            self.command(Cmd::Menu(page), window, cx);
        }
        if let Some(menu) = &mut self.ui.menu {
            menu.pointer = if press || pointer == Some(TitlePointer::Pressed) {
                TitlePointer::Pressed
            } else {
                TitlePointer::Hover
            };
        }
    }

    pub(super) fn menu_row(
        &self,
        window: &Window,
        lang: Language,
        cx: &Context<Self>,
    ) -> gpui::Div {
        let layout = menu_layout(window, lang);
        let active = self
            .ui
            .menu
            .as_ref()
            .and_then(menu::Dropdown::page)
            .map(|p| layout.button(p.root()));
        let (bg, fg, muted, hover, accent) = if self.ui.profile.light() {
            (0xf2f5f9, 0x253343, 0x657584, 0xe1e8ed, 0x007861)
        } else {
            (0x11171e, 0xdbe3eb, 0x92a0af, 0x25313c, 0x72e1c3)
        };
        let color = if window.is_window_active() { fg } else { muted };
        let mut row = div()
            .flex()
            .flex_none()
            .h(px(MENU_HEIGHT))
            .items_center()
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|d, _, _, _| d.end_title_press()),
            )
            .text_size(px(13.))
            .bg(rgb(bg))
            .text_color(rgb(color))
            .child(
                div()
                    .relative()
                    .flex_none()
                    .w(px(MENU_START))
                    .h_full()
                    .child(drag(window))
                    .child(
                        gpui::img("icons/icon.png")
                            .absolute()
                            .left(px(12.))
                            .top(px(7.))
                            .size(px(18.)),
                    ),
            );
        for &page in &layout.visible {
            let selected = active == Some(page);
            let mut item = div()
                .id("menu-label")
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .w_full()
                .h(px(25.))
                .rounded(px(4.))
                .when(selected, |b| b.bg(rgb(hover)))
                .group_hover(page.title(), move |b| b.bg(rgb(hover)).text_color(rgb(fg)));
            item = if page == Page::More {
                item.child(svg().path("more").size(px(18.)).text_color(rgb(color)))
            } else {
                item.child(lang.tr(page.title()))
            };
            #[cfg(feature = "workflows")]
            if layout.button(Page::Cloud) == page {
                let status = lang.tr(self.ui.hub.status());
                let indicator = self.ui.hub.indicator(accent).or(self
                    .ui
                    .hub
                    .syncing
                    .then_some(accent));
                item = item
                    .relative()
                    .when_some(indicator, |b, c| {
                        b.child(
                            div()
                                .absolute()
                                .right(px(1.))
                                .top(px(2.))
                                .size(px(6.))
                                .rounded_full()
                                .bg(rgb(c)),
                        )
                    })
                    .when(active.is_none() && indicator.is_some(), |b| {
                        b.tooltip(move |_, cx| cx.new(|_| Hint(status.to_owned(), bg, fg)).into())
                    });
            }
            row = row.child(
                div()
                    .id(page.title())
                    .group(page.title())
                    .flex()
                    .flex_none()
                    .items_center()
                    .w(px(layout.width(page)))
                    .h_full()
                    .child(item)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |d, _, w, cx| {
                            cx.stop_propagation();
                            d.point_at_menu(page, true, w, cx);
                        }),
                    )
                    .on_hover(cx.listener(move |d, entered, w, cx| {
                        d.hover_heading(page, *entered, w, cx);
                    })),
            );
        }
        #[cfg(not(feature = "workflows"))]
        let _ = accent;
        row = row.child(drag(window).flex_1().min_w(px(MIN_DRAG)));
        #[cfg(feature = "workflows")]
        if self.ui.hub.sharing() && window.viewport_size().width >= px(760.) {
            row = row.child(
                div()
                    .id("sharing-status")
                    .px_2()
                    .text_xs()
                    .text_color(rgb(0xf06d63))
                    .child(lang.tr("Sharing"))
                    .cursor_pointer()
                    .on_click(cx.listener(|d, _, w, cx| d.command(Cmd::Menu(Page::Cloud), w, cx))),
            );
        }
        if !window.is_fullscreen() {
            row = row.child(caption_buttons(window, color, hover));
        }
        row
    }

    #[cfg(feature = "workflows")]
    pub(in crate::workspace_ui) fn menu_pointer_smoke(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Repeat a hover before repaint, then click the previewed menu.
        self.point_at_menu(Page::File, true, w, cx);
        self.end_title_press();
        self.hover_heading(Page::Edit, true, w, cx);
        self.hover_heading(Page::Edit, false, w, cx);
        assert!(self.ui.menu.as_ref().unwrap().pending_hover.is_none());
        for _ in 0..2 {
            self.point_at_menu(Page::Edit, false, w, cx);
            assert!(self.ui.menu.as_ref().and_then(menu::Dropdown::page) == Some(Page::Edit));
        }
        self.point_at_menu(Page::Edit, true, w, cx);
        self.end_title_press();
        assert!(self.ui.menu.as_ref().and_then(menu::Dropdown::page) == Some(Page::Edit));
        self.point_at_menu(Page::Edit, true, w, cx);
        assert!(self.ui.menu.is_none());
        self.point_at_menu(Page::Edit, true, w, cx);
        self.command(Cmd::Repeat(true), w, cx);
        let Some((Form::Find, field)) = &self.ui.form else {
            panic!("Edit > Previous match did not open Find");
        };
        let focus = field.read(cx).focus.clone();
        self.point_at_menu(Page::Edit, true, w, cx);
        self.command(Cmd::CopySelection, w, cx);
        assert!(focus.is_focused(w));
        assert_eq!(self.ui.message, "Select text to copy");
        self.command(Cmd::Cancel, w, cx);
        println!("AURATERM_WINDOWS_MENU_SMOKE hover=ok click=ok field=ok");
    }
}

pub(super) struct TabLayout {
    pub(super) shown: usize,
    pub(super) slot: f32,
    pub(super) actions: bool,
}

impl TabLayout {
    pub(super) fn new(width: f32, count: usize) -> Self {
        const MIN: f32 = 112.;
        // Margins, a drag gap and the new-session button stay visible at all widths.
        let available = width - 16. - 12. - 32.;
        let capacity = |space: f32| {
            if space >= count as f32 * MIN {
                count
            } else {
                ((space - 32.) / MIN).floor().max(1.) as usize
            }
        };
        // Fit up to five whole tabs before adding the optional split/find buttons.
        let actions = width >= 620. && capacity(available - 96.) >= count.min(5);
        let space = available - if actions { 96. } else { 0. };
        let shown = if actions {
            capacity(space)
        } else {
            capacity(space).min(5)
        };
        let room = space - if shown < count { 32. } else { 0. };
        Self {
            shown,
            slot: (room / shown as f32).floor().min(152.),
            actions,
        }
    }

    pub(super) fn scroll_to_active(&self, scroll: &ScrollHandle, active: usize, count: usize) {
        let offset: f32 = scroll.offset().x.into();
        let start = (-offset / self.slot).round() as usize;
        let first = start
            .min(active)
            .min(count - self.shown)
            .max((active + 1).saturating_sub(self.shown));
        scroll.set_offset(gpui::point(px(-(first as f32) * self.slot), px(0.)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_and_overflow_share_the_same_anchors() {
        for lang in [Language::Chinese, Language::English] {
            for services in [false, true] {
                let full = MenuLayout::new(lang, 900., services);
                assert!(full.hidden.is_empty());
                for width in 420..=1100 {
                    let available = width as f32 - MENU_START - MIN_DRAG - 138.;
                    let layout = MenuLayout::new(lang, available, services);
                    assert!(layout.total_width() <= available);
                    assert_eq!(layout.left(Page::File), MENU_START);
                    assert!(
                        layout
                            .visible
                            .iter()
                            .filter(|p| **p != Page::More)
                            .chain(&layout.hidden)
                            .eq(&full.visible)
                    );
                    for &page in &layout.hidden {
                        assert_eq!(layout.left(page), layout.left(Page::More));
                    }
                }
            }
        }
    }

    #[test]
    fn wider_windows_never_lose_whole_tabs_to_the_toolbar() {
        for count in [1, 2, 3, 4, 5, 6, 12, 100] {
            let mut last = 0;
            for width in 420..=2400 {
                let layout = TabLayout::new(width as f32, count);
                assert!(layout.shown >= last && layout.shown <= count);
                assert!(layout.slot >= 112.);
                let occupied = 60.
                    + layout.slot * layout.shown as f32
                    + if layout.actions { 96. } else { 0. }
                    + if layout.shown < count { 32. } else { 0. };
                assert!(occupied <= width as f32);
                last = layout.shown;
            }
        }
        for (width, shown) in [(420., 2), (560., 4), (759., 5), (760., 5), (1100., 5)] {
            assert_eq!(TabLayout::new(width, 5).shown, shown);
        }
    }

    #[test]
    fn selecting_an_overflow_tab_scrolls_to_a_whole_slot() {
        let scroll = ScrollHandle::new();
        let narrow = TabLayout::new(420., 5);
        narrow.scroll_to_active(&scroll, 4, 5);
        assert_eq!(scroll.offset().x, px(-3. * narrow.slot));
        let wide = TabLayout::new(760., 5);
        wide.scroll_to_active(&scroll, 4, 5);
        assert_eq!(scroll.offset().x, px(0.));
    }
}
