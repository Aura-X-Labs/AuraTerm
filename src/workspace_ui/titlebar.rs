use super::*;
use auraterm_native::layout::Tree;
use gpui::{FontWeight, ScrollHandle, svg};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(super) use windows::{MENU_HEIGHT, menu_layout};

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

fn split_icon(tree: &Tree) -> Option<&'static str> {
    match tree {
        Tree::Leaf(_) => None,
        Tree::Split { vertical, .. } => Some(if *vertical { "right" } else { "down" }),
    }
}

// GPUI retains the tooltip while it's open. Read the live tab on demand
// without keeping any terminal session alive or building lists for idle tabs.
struct SplitHint {
    desktop: gpui::WeakEntity<Desktop>,
    tab: usize,
    bg: u32,
    fg: u32,
    muted: u32,
    accent: u32,
}

impl Render for SplitHint {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(view) = self.desktop.upgrade() else {
            return div();
        };
        let desktop = view.read(cx);
        let Some(tab) = desktop.tabs.tabs.get(self.tab) else {
            return div();
        };
        let lang = Language::from_settings(&desktop.ui.profile.settings);
        let mut rows = div()
            .id("split-hint-rows")
            .max_h(window.viewport_size().height - px(HEIGHT + 56.))
            .overflow_y_scroll();
        for (n, (i, pane)) in tab.panes_in_layout_order().enumerate() {
            let focused = i == tab.focus;
            let color = rgb(if focused { self.accent } else { self.muted });
            let protocol = pane.read(cx).record["session"]["protocol"]
                .as_str()
                .unwrap_or("local");
            rows = rows.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .py_1()
                    .when(focused, |r| {
                        r.font_weight(FontWeight::MEDIUM).text_color(color)
                    })
                    .child(
                        div()
                            .flex_none()
                            .w(px(17.))
                            .text_center()
                            .text_color(color)
                            .child((n + 1).to_string()),
                    )
                    .child(
                        svg()
                            .path(crate::title_icons::protocol_icon(protocol))
                            .size(px(15.))
                            .flex_none()
                            .text_color(color),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .whitespace_normal()
                            .child(display_title(pane, lang, cx)),
                    )
                    .when(focused, |r| {
                        r.child(div().flex_none().child(lang.tr("Focused")))
                    }),
            );
        }
        div()
            .w(px(310.))
            .rounded_md()
            .shadow_md()
            .px_2()
            .py_1()
            .text_xs()
            .bg(rgb(self.bg))
            .text_color(rgb(self.fg))
            .child(
                div()
                    .px_1()
                    .py_1()
                    .text_color(rgb(self.muted))
                    .child(format!("{} {}", tab.panes.len(), lang.tr("panes"))),
            )
            .child(rows)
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

#[cfg(not(windows))]
const COMPACT: f32 = 760.;
#[cfg(not(windows))]
const NARROW: f32 = 560.;
#[cfg(not(windows))]
pub(super) const HEIGHT: f32 = 44.;
#[cfg(windows)]
pub(super) const HEIGHT: f32 = MENU_HEIGHT + windows::TAB_HEIGHT;

pub(super) fn caption_width(window: &Window) -> f32 {
    if !cfg!(windows) || window.is_fullscreen() {
        0.
    } else {
        3. * 46.
    }
}

pub(super) fn inset(_window: &Window) -> Pixels {
    #[cfg(windows)]
    {
        px(MENU_HEIGHT)
    }
    #[cfg(not(windows))]
    {
        px(0.)
    }
}

// GPUI asks our hitboxes first, before checking the native top resize edge.
fn resize_edge(window: &Window) -> Pixels {
    px(
        if cfg!(windows) && !window.is_maximized() && !window.is_fullscreen() {
            4.
        } else {
            0.
        },
    )
}

// Dialog backdrops normally cover the whole client area. On Windows the
// caption is part of that area, so keep its buttons and drag surface usable.
pub(super) fn modal(window: &Window, dialog: gpui::Div) -> gpui::Div {
    let top = inset(window);
    if top == px(0.) {
        return dialog;
    }
    div()
        .absolute()
        .inset_0()
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(top)
                .bg(gpui::rgba(0x00000028)),
        )
        .child(
            div()
                .absolute()
                .top(resize_edge(window))
                .left_0()
                .right(px(caption_width(window)))
                .h(top - resize_edge(window))
                .occlude()
                .window_control_area(gpui::WindowControlArea::Drag),
        )
        .child(dialog.top(top))
}

// Let GPUI forward non-client mouse events to Windows, including snap layouts
// and the normal WM_CLOSE path. A second click handler would fire twice.
#[cfg(windows)]
fn caption_buttons(window: &Window, fg: u32, hover: u32) -> gpui::Div {
    use gpui::WindowControlArea::{Close, Max, Min};
    let width = px(caption_width(window) / 3.);
    let maximize = if window.is_maximized() {
        "\u{e923}"
    } else {
        "\u{e922}"
    };
    let edge = resize_edge(window);
    let mut controls = div().flex().flex_none().h_full().pt(edge);
    for (area, icon) in [(Min, "\u{e921}"), (Max, maximize), (Close, "\u{e8bb}")] {
        let close = area == Close;
        controls = controls.child(
            div()
                .group(icon)
                .relative()
                .window_control_area(area)
                .w(width)
                .h_full()
                .pb(edge)
                .flex()
                .items_center()
                .justify_center()
                // Paint to the top without claiming the native resize strip.
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .top(-edge)
                        .group_hover(icon, move |b| {
                            b.bg(rgb(if close { 0xc42b1c } else { hover }))
                        }),
                )
                .child(
                    div()
                        .font_family("Segoe MDL2 Assets")
                        .text_size(px(10.))
                        .line_height(px(12.))
                        .child(icon)
                        .text_color(rgb(fg))
                        .when(close, |s| {
                            s.group_hover(icon, |s| s.text_color(rgb(0xffffff)))
                        }),
                ),
        );
    }
    controls
}

impl Desktop {
    pub(super) fn titlebar(&mut self, window: &Window, cx: &Context<Self>) -> gpui::Div {
        let lang = Language::from_settings(&self.ui.profile.settings);
        let light = self.ui.profile.light();
        let (fg, muted, accent, tint, line, hover) = if light {
            (0x172b39, 0x556779, 0x007861, 0xd6eee8, 0xd3dde6, 0xe2e9ef)
        } else {
            (0xe7eef5, 0x9cabbc, 0x72e1c3, 0x20463e, 0x303b47, 0x212b35)
        };
        #[cfg(not(windows))]
        let (bg, tab_bg) = if light {
            (0xeff3f7, 0xffffff)
        } else {
            (0x141a21, 0x273440)
        };
        #[cfg(windows)]
        let layout =
            windows::TabLayout::new(window.viewport_size().width.into(), self.tabs.tabs.len());
        #[cfg(windows)]
        let (bg, tab_bg) = if light {
            (0xe5ebf1, 0xf5f7fa)
        } else {
            (0x161c23, 0x000000)
        };
        #[cfg(not(windows))]
        let compact = window.viewport_size().width < px(COMPACT);
        #[cfg(not(windows))]
        let narrow = window.viewport_size().width < px(NARROW);
        #[cfg(windows)]
        let narrow = layout.slot < 119.;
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
            let color = if on || (!cfg!(windows) && icon == "add") {
                accent
            } else {
                muted
            };
            let hint = lang.tr(label);
            let indicator = if icon == "cloud" { cloud.0 } else { None };
            let sharing = icon == "cloud" && cloud.2;
            let image = svg()
                .size(px(if icon == "add" { 20. } else { 17. }))
                .text_color(rgb(color))
                .group_hover(icon, move |s| {
                    s.text_color(rgb(if on { accent } else { fg }))
                });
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
                .group(icon)
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .h(px(30.))
                .min_w(px(if cfg!(windows) {
                    32.
                } else if narrow {
                    27.
                } else {
                    30.
                }))
                .rounded(px(6.))
                .cursor_pointer()
                .when(on, |b| b.bg(rgb(tint)))
                .hover(move |b| b.bg(rgb(if on { tint } else { hover })))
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
                .when(sharing && !narrow, |b| {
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
            #[cfg(not(windows))]
            state.scroll.scroll_to_item(self.tabs.active);
            #[cfg(windows)]
            layout.scroll_to_active(&state.scroll, self.tabs.active, self.tabs.tabs.len());
        }
        let tabs = div()
            .id("tabs")
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(3.))
            .overflow_x_scroll()
            .track_scroll(&state.scroll);
        #[cfg(windows)]
        let tabs = tabs
            .flex_none()
            .h_full()
            .items_end()
            .gap(px(2.))
            .w(px(layout.shown as f32 * layout.slot - 2.));
        let mut tabs = tabs;
        let titles: Vec<gpui::SharedString> = self
            .tabs
            .tabs
            .iter()
            .map(|tab| {
                if self.label == "Local" {
                    display_title(&tab.panes[tab.focus], lang, cx).into()
                } else {
                    self.label.into()
                }
            })
            .collect();
        let mut counts = std::collections::HashMap::new();
        if titles.len() > 1 {
            for name in &titles {
                *counts.entry(name).or_insert(0) += 1;
            }
        }
        for (t, tab) in self.tabs.tabs.iter().enumerate() {
            let active = self.tabs.active == t;
            let focus = tab.focus;
            let name = &titles[t];
            let icon = match tab.panes[focus].read(cx).record["session"]["protocol"].as_str() {
                Some("local") | None => "prompt",
                Some(protocol) => crate::title_icons::protocol_icon(protocol),
            };
            let count = tab.panes.len();
            let split = split_icon(&tab.tree);
            let mark_color = rgb(if active { accent } else { muted });
            let mark = if titles.len() > 1 && counts[name] > 1 {
                div()
                    .w(px(17.))
                    .text_center()
                    .text_xs()
                    .text_color(mark_color)
                    .child((t + 1).to_string())
                    .into_any_element()
            } else {
                svg()
                    .path(icon)
                    .size(px(17.))
                    .text_color(mark_color)
                    .into_any_element()
            };
            let desktop = cx.weak_entity();
            let item = div()
                .id(("session-tab", t))
                .when_else(
                    split.is_some(),
                    |b| {
                        b.hoverable_tooltip(move |_, cx| {
                            cx.new(|_| SplitHint {
                                desktop: desktop.clone(),
                                tab: t,
                                bg: tab_bg,
                                fg,
                                muted,
                                accent,
                            })
                            .into()
                        })
                    },
                    |b| {
                        let hint = name.clone();
                        b.tooltip(move |_, cx| {
                            cx.new(|_| Hint(hint.to_string(), tab_bg, fg)).into()
                        })
                    },
                )
                .flex()
                .items_center()
                .flex_none()
                .pl(px(if narrow { 6. } else { 10. }))
                .pr(px(6.));
            #[cfg(not(windows))]
            let item = item
                .gap(px(if narrow { 4. } else { 8. }))
                .h(px(30.))
                .min_w(px(if narrow { 90. } else { 124. }))
                .max_w(px(if narrow {
                    110.
                } else if compact {
                    168.
                } else if split.is_some() {
                    236.
                } else {
                    218.
                }))
                .rounded(px(6.));
            #[cfg(windows)]
            let item = item
                .h(px(32.))
                .pb(px(4.))
                .rounded_t(px(6.))
                .gap(px(if narrow { 4. } else { 6. }))
                .w(px(layout.slot - 2.));
            let mut item = item
                .cursor_pointer()
                .text_color(rgb(if active { fg } else { muted }))
                .when(active, |b| {
                    b.bg(rgb(tab_bg)).font_weight(FontWeight::MEDIUM)
                })
                .hover(move |b| b.bg(rgb(if active { tab_bg } else { hover })))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |d, e: &MouseDownEvent, w, cx| {
                        d.begin_move(t, focus, e, w, cx)
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |d, e: &MouseDownEvent, w, cx| {
                        cx.stop_propagation();
                        d.show_tab_menu(t, e.position, w, cx);
                    }),
                )
                .child(div().flex_none().flex().items_center().child(mark))
                .child(div().min_w_0().flex_auto().truncate().child(name.clone()))
                .when_some(split, |b, icon| {
                    b.child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .h(px(18.))
                            .px(px(4.))
                            .gap(px(2.))
                            .rounded(px(4.))
                            .when(active, |b| b.bg(rgb(tint)))
                            .text_color(mark_color)
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .child(svg().path(icon).size(px(15.)).text_color(mark_color))
                            .child(count.to_string()),
                    )
                });
            if !cfg!(windows) && !active && count == 1 {
                // Keep adjacent tabs in place as the close button moves with focus.
                item = item.child(div().flex_none().size(px(18.)));
            } else if active && count == 1 {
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
        #[cfg(windows)]
        {
            let mut bar = div()
                .flex()
                .flex_none()
                .items_center()
                .h(px(windows::TAB_HEIGHT))
                .px(px(8.))
                .text_size(px(13.))
                .bg(rgb(bg))
                .child(tabs)
                .child(button("add", "New Session", Cmd::NewSession, false));
            if layout.shown < titles.len() {
                bar = bar.child(
                    div()
                        .id("all-sessions")
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .w(px(32.))
                        .h(px(30.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .hover(move |b| b.bg(rgb(hover)))
                        .child(
                            svg()
                                .path("chevron-down")
                                .size(px(17.))
                                .text_color(rgb(muted)),
                        )
                        .tooltip(move |_, cx| {
                            cx.new(|_| Hint(lang.tr("All sessions").to_owned(), tab_bg, fg))
                                .into()
                        })
                        .on_click(cx.listener(move |d, e: &gpui::ClickEvent, w, cx| {
                            let choices = d
                                .tabs
                                .tabs
                                .iter()
                                .enumerate()
                                .map(|(i, tab)| {
                                    let name = display_title(&tab.panes[tab.focus], lang, cx);
                                    (
                                        format!("{}  {name}", i + 1),
                                        Cmd::Act(Action::Select(i)),
                                        d.tabs.active == i,
                                    )
                                })
                                .collect();
                            d.show_quick_menu(
                                gpui::point(e.position().x, px(MENU_HEIGHT)),
                                choices,
                                w,
                                cx,
                            );
                        })),
                );
            }
            bar = bar.child(
                div()
                    .flex_1()
                    .min_w(px(12.))
                    .h_full()
                    .window_control_area(gpui::WindowControlArea::Drag),
            );
            if layout.actions {
                bar = bar
                    .child(button("right", "Split →", Cmd::Split(Edge::Right), false))
                    .child(button("down", "Split ↓", Cmd::Split(Edge::Bottom), false))
                    .child(button("find", "Find", Cmd::Find, false));
            }
            div()
                .flex()
                .flex_col()
                .flex_none()
                .child(self.menu_row(window, lang, cx))
                .child(bar)
        }
        #[cfg(not(windows))]
        {
            let divider = || div().flex_none().mx_1().w(px(1.)).h(px(16.)).bg(rgb(line));
            let space = div()
                .flex_1()
                .min_w(px(if narrow { 32. } else { 56. }))
                .h_full();
            let mut bar = div()
                .flex()
                .items_center()
                .flex_none()
                .h(px(HEIGHT))
                .pl(px(8.))
                .when(caption_width(window) == 0., |b| b.pr(px(8.)))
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
                .child(button("add", "New Session", Cmd::NewSession, false))
                .child(space);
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
            bar = bar.child(button(
                "more",
                "More",
                Cmd::Menu(menu::Page::More),
                matches!(
                    menu,
                    Some(menu::Page::More | menu::Page::File | menu::Page::View | menu::Page::Help)
                ),
            ));
            bar
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn badge_follows_the_outer_split_and_disappears_after_unsplitting() {
        let mut tabs = Workspace::new('A');
        assert_eq!(split_icon(&tabs.current().tree), None);
        tabs.split('B', Edge::Right);
        assert_eq!(split_icon(&tabs.current().tree), Some("right"));
        tabs.split('C', Edge::Bottom);
        assert_eq!(split_icon(&tabs.current().tree), Some("right"));
        tabs.close_split(0);
        assert_eq!(split_icon(&tabs.current().tree), Some("down"));
        tabs.unsplit();
        assert!(tabs.tabs.iter().all(|tab| split_icon(&tab.tree).is_none()));
    }
}
