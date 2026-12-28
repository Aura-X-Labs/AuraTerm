use super::*;
use gpui::{FontWeight, ScrollHandle, svg};

#[derive(Default)]
pub(super) struct TabStrip {
    scroll: ScrollHandle,
    last_view: Option<(usize, usize, Pixels)>,
}

pub(super) struct Hint(pub(super) String, pub(super) u32, pub(super) u32);
impl Render for Hint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .rounded_md()
            .shadow_md()
            .px_2()
            .py_1()
            .text_xs()
            .bg(rgb(self.1))
            .text_color(rgb(self.2))
            .child(self.0.clone())
    }
}

// GPUI 0.2.2 implements start_window_move on Linux but not on macOS.
#[cfg(target_os = "macos")]
fn drag_window(event: &MouseDownEvent, window: &mut Window, _: &mut App) {
    if event.click_count == 2 {
        window.titlebar_double_click();
    } else if let Some(main) = objc2::MainThreadMarker::new() {
        let app = objc2_app_kit::NSApplication::sharedApplication(main);
        if let (Some(native), Some(mouse)) = (app.keyWindow(), app.currentEvent()) {
            native.performWindowDragWithEvent(&mouse);
        }
    }
}

pub(super) const COMPACT: f32 = 760.;

impl Desktop {
    pub(super) fn titlebar(&mut self, window: &Window, cx: &Context<Self>) -> gpui::Div {
        let lang = Language::from_settings(&self.ui.profile.settings);
        let (bg, tab_bg, fg, muted, accent, tint, line) = if self.ui.profile.light() {
            (
                0xe9eef4, 0xffffff, 0x223242, 0x526474, 0x006957, 0xc1eade, 0xced8e2,
            )
        } else {
            (
                0x13191f, 0x28333f, 0xe2eaf2, 0xa6b6c5, 0x77dfc6, 0x20463e, 0x303c47,
            )
        };
        let compact = window.viewport_size().width < px(COMPACT);
        #[cfg(feature = "workflows")]
        let cloud = (
            self.ui.hub.indicator(accent),
            self.ui.hub.syncing,
            self.ui.hub.sharing(),
            self.ui.hub.status(),
        );
        #[cfg(not(feature = "workflows"))]
        let cloud = (None::<u32>, false, false, "");
        let button = |icon: &'static str, label: &'static str, cmd: Cmd, on: bool| {
            let color = if on { accent } else { muted };
            let hint = lang.tr(label);
            let indicator = if icon == "cloud" { cloud.0 } else { None };
            let sharing = icon == "cloud" && cloud.2;
            let image = svg().size(px(17.)).text_color(rgb(color));
            let glyph = if icon == "cloud" && cloud.1 {
                use gpui::AnimationExt as _;
                image
                    .path("sync")
                    .with_animation(
                        "cloud-sync",
                        gpui::Animation::new(Duration::from_secs(1)).repeat(),
                        |s, delta| {
                            s.with_transformation(gpui::Transformation::rotate(gpui::percentage(
                                delta,
                            )))
                        },
                    )
                    .into_any_element()
            } else {
                image.path(icon).into_any_element()
            };
            div()
                .id(icon)
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .h(px(30.))
                .min_w(px(30.))
                .rounded(px(7.))
                .cursor_pointer()
                .when(on, |b| b.bg(rgb(tint)))
                .hover(move |b| b.bg(rgb(tab_bg)))
                .relative()
                .child(glyph)
                .when_some(indicator, |b, c| {
                    b.child(
                        div()
                            .absolute()
                            .top(px(4.))
                            .right(px(3.))
                            .size(px(8.))
                            .rounded_full()
                            .bg(rgb(c))
                            .border_1()
                            .border_color(rgb(bg)),
                    )
                })
                .when(sharing, |b| {
                    b.gap_1()
                        .pr_2()
                        .pl_1()
                        .text_color(rgb(0xf06d63))
                        .child(lang.tr("Sharing"))
                })
                .tooltip(move |_, cx| {
                    let text = if icon == "cloud" {
                        format!("{hint} · {}", lang.tr(cloud.3))
                    } else if icon == "tools" {
                        format!("{}  Ctrl+Shift+M", lang.tr("Session tools"))
                    } else if icon == "add" {
                        let shortcut = if cfg!(target_os = "macos") {
                            "⌘N"
                        } else {
                            "Ctrl+Shift+N"
                        };
                        format!("{hint}  {shortcut}")
                    } else {
                        hint.to_owned()
                    };
                    cx.new(|_| Hint(text, tab_bg, fg)).into()
                })
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |d, _, w, cx| d.command(cmd, w, cx)))
        };
        let state = &mut self.ui.tab_strip;
        let view = (
            self.tabs.active,
            self.tabs.tabs.len(),
            window.viewport_size().width,
        );
        if state.last_view != Some(view) {
            state.last_view = Some(view);
            state.scroll.scroll_to_item(self.tabs.active);
        }
        let mut tabs = div()
            .id("tabs")
            .min_w_0()
            .flex()
            .items_center()
            .gap_1()
            .overflow_x_scroll()
            .track_scroll(&state.scroll);
        for (t, tab) in self.tabs.tabs.iter().enumerate() {
            let active = self.tabs.active == t;
            let focus = tab.focus;
            let name = if self.label == "Local" {
                display_title(&tab.panes[focus], lang, cx)
            } else {
                self.label.into()
            };
            let name = if self.tabs.tabs.len() > 1 {
                format!("{}  {name}", t + 1)
            } else {
                name
            };
            let count = tab.panes.len();
            let mut item = div()
                .flex()
                .items_center()
                .flex_none()
                .gap(px(7.))
                .h(px(31.))
                .pl(px(10.))
                .pr(px(8.))
                .max_w(px(if compact { 168. } else { 218. }))
                .rounded(px(8.))
                .cursor_pointer()
                .text_color(rgb(if active { fg } else { muted }))
                .when(active, |b| {
                    b.bg(rgb(tab_bg)).font_weight(FontWeight::MEDIUM)
                })
                .hover(move |b| b.bg(rgb(tab_bg)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |d, e: &MouseDownEvent, w, cx| {
                        d.begin_move(t, focus, e, w, cx)
                    }),
                )
                .child(
                    svg()
                        .path("terminal")
                        .flex_none()
                        .size(px(17.))
                        .text_color(rgb(if active { accent } else { muted })),
                )
                .child(div().min_w_0().truncate().child(name))
                .when(count > 1, |b| {
                    b.child(
                        div()
                            .text_xs()
                            .text_color(rgb(accent))
                            .child(format!("×{count}")),
                    )
                });
            if !active && count == 1 {
                // Keep adjacent tabs in place as the close button moves with focus.
                item = item.child(div().flex_none().size(px(18.)));
            } else if count == 1 {
                item = item.child(
                    div()
                        .id("close-active")
                        .flex_none()
                        .size(px(18.))
                        .rounded_sm()
                        .flex()
                        .items_center()
                        .justify_center()
                        .hover(move |b| b.bg(rgb(line)))
                        .child(svg().path("close").size(px(14.)).text_color(rgb(muted)))
                        .tooltip(move |_, cx| {
                            cx.new(|_| Hint(lang.tr("Close").to_owned(), tab_bg, fg))
                                .into()
                        })
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(
                            cx.listener(|d, _, w, cx| d.command(Cmd::Act(Action::Close), w, cx)),
                        ),
                );
            }
            tabs = tabs.child(item);
        }
        let divider = || div().flex_none().mx_1().w(px(1.)).h(px(16.)).bg(rgb(line));
        let mut bar = div()
            .flex()
            .items_center()
            .flex_none()
            .h(px(44.))
            .px_2()
            .gap(px(2.))
            .text_size(px(13.))
            .bg(rgb(bg))
            .border_b_1()
            .border_color(rgb(line));
        #[cfg(target_os = "macos")]
        if !window.is_fullscreen() {
            bar = bar
                .pl(px(86.))
                .on_mouse_down(MouseButton::Left, drag_window);
        }
        bar = bar
            .child(tabs)
            .child(button("add", "New Session", Cmd::NewSession, true))
            .child(div().h_full().flex_1().min_w(px(24.)));
        if !compact {
            bar = bar
                .child(button("right", "Split →", Cmd::Split(Edge::Right), false))
                .child(button("down", "Split ↓", Cmd::Split(Edge::Bottom), false));
            if self.label == "Local" {
                bar = bar
                    .child(divider())
                    .child(button("find", "Find", Cmd::Find, false));
            }
        }
        if self.label == "Local" {
            bar = bar.child(button(
                "bookmarks",
                "Bookmarks",
                Cmd::Bookmarks,
                self.ui.bookmarks.is_some(),
            ));
            if !compact {
                bar = bar.child(button(
                    "settings",
                    "Settings",
                    Cmd::Settings,
                    self.ui.preferences.is_some(),
                ));
            }
        }
        let menu = self.ui.menu.as_ref().and_then(menu::Dropdown::page);
        #[cfg(feature = "workflows")]
        if auraterm_native::workflows::current().is_some() {
            let active = match menu {
                Some(menu::Page::Group(i)) => Some(menu::Page::section(i)),
                Some(menu::Page::Zmodem) => Some(menu::Page::Tools),
                Some(menu::Page::Shares) => Some(menu::Page::Cloud),
                page => page,
            };
            bar = bar
                .child(button(
                    "tools",
                    "Tools",
                    Cmd::Menu(menu::Page::Tools),
                    active == Some(menu::Page::Tools),
                ))
                .child(button(
                    "cloud",
                    "Cloud",
                    Cmd::Menu(menu::Page::Cloud),
                    active == Some(menu::Page::Cloud),
                ));
        }
        bar.child(button(
            "more",
            "More",
            Cmd::Menu(menu::Page::More),
            matches!(
                menu,
                Some(menu::Page::More | menu::Page::File | menu::Page::View)
            ),
        ))
    }
}
