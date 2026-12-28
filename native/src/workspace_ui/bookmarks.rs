//! The sidebar is independent of the active tab and its pane geometry.
use super::*;
use gpui::{FontWeight, ScrollHandle, Subscription, svg};

pub(super) struct Sidebar {
    pub filter: Entity<Field>,
    pub scroll: ScrollHandle,
    pub removing: Option<usize>,
    _observe: Subscription,
}

pub(super) fn width(viewport: Pixels) -> Pixels {
    (viewport * 0.32).clamp(px(184.), px(260.))
}

pub(super) struct Entry<'a> {
    pub(super) index: usize,
    pub(super) group: &'a str,
    pub(super) name: &'a str,
    pub(super) icon: &'static str,
    pub(super) detail: String,
}

pub(super) fn entries<'a>(bookmarks: &'a [Value], query: &str, lang: Language) -> Vec<Entry<'a>> {
    let query = query.trim().to_lowercase();
    let mut rows = Vec::new();
    for (index, bookmark) in bookmarks.iter().enumerate() {
        let protocol = bookmark["protocol"].as_str().unwrap_or("ssh");
        let name = bookmark["name"].as_str().unwrap_or_default().trim();
        let group = bookmark["group"].as_str().unwrap_or_default().trim();
        let icon = match protocol {
            "local" => "terminal",
            "serial" => "plug",
            "rfc2217" => "antenna",
            "telnet" => "globe",
            "tcp" | "raw-tcp" => "bolt",
            _ => "connect",
        };
        let detail = Endpoint::from_session(bookmark)
            .map(|ep| match ep {
                Endpoint::Local => lang.tr("Local").to_owned(),
                _ => ep.title(),
            })
            .unwrap_or_else(|_| bookmark["host"].as_str().unwrap_or(protocol).to_owned());
        if query.is_empty()
            || [name, group, protocol, &detail]
                .iter()
                .any(|v| v.to_lowercase().contains(&query))
        {
            rows.push(Entry {
                index,
                group,
                name,
                icon,
                detail,
            });
        }
    }
    // Keep the user's order within each group, and retain the original command indices.
    rows.sort_by_key(|row| {
        (
            row.group.is_empty(),
            row.group,
            bookmarks[row.index]["pinned"] != true,
        )
    });
    rows
}

impl Desktop {
    pub(super) fn toggle_bookmarks(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(sidebar) = self.ui.bookmarks.take() {
            if sidebar.filter.read(cx).focus.is_focused(w) {
                self.tabs.focused().read(cx).focus.focus(w);
            }
        } else {
            self.ui.bookmarks = Some(Sidebar::new(cx));
        }
    }

    pub(super) fn first_matching_bookmark(&self, cx: &App) -> Option<usize> {
        let filter = self.ui.bookmarks.as_ref()?.filter.read(cx);
        if filter.text.trim().is_empty() || filter.composing() {
            return None;
        }
        entries(
            &self.ui.profile.bookmarks,
            &filter.text,
            Language::from_settings(&self.ui.profile.settings),
        )
        .first()
        .map(|entry| entry.index)
    }
}

impl Sidebar {
    pub fn new(cx: &mut Context<Desktop>) -> Self {
        let filter = cx.new(|cx| {
            let mut field = Field::new(String::new(), cx);
            field.placeholder = Some(String::new());
            field
        });
        let scroll = ScrollHandle::new();
        let _observe = cx.observe(&filter, |d, _, cx| {
            if let Some(sidebar) = &mut d.ui.bookmarks {
                sidebar.scroll.scroll_to_item(0);
                sidebar.removing = None;
                cx.notify();
            }
        });
        Self {
            filter,
            scroll,
            removing: None,
            _observe,
        }
    }

    pub fn render(
        &self,
        bookmarks: &[Value],
        w: &Window,
        lang: Language,
        light: bool,
        cx: &Context<Desktop>,
    ) -> gpui::Div {
        let (bg, surface, line, fg, muted, accent, hover, danger) = if light {
            (
                0xf3f6fa, 0xffffff, 0xd9e1e9, 0x223242, 0x526474, 0x006957, 0xe2ebf2, 0xad3826,
            )
        } else {
            (
                0x151c23, 0x10161c, 0x303c47, 0xe2eaf2, 0x9bacbb, 0x77dfc6, 0x25313c, 0xff9884,
            )
        };
        let icon = |path: &'static str, color| {
            svg()
                .path(path)
                .flex_none()
                .size(px(15.))
                .text_color(rgb(color))
        };
        let action = |path: &'static str, index: usize, label: &'static str, cmd: Cmd| {
            let hint = lang.tr(label);
            div()
                .id((path, index))
                .flex_none()
                .size(px(24.))
                .rounded_md()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |r| r.bg(rgb(line)))
                .child(icon(path, muted))
                .tooltip(move |_, cx| cx.new(|_| titlebar::Hint(hint.into(), surface, fg)).into())
                .on_click(cx.listener(move |d, _, w, cx| d.command(cmd, w, cx)))
        };
        let filter = self.filter.read(cx);
        let rows = entries(bookmarks, &filter.text, lang);
        let header = div()
            .flex_none()
            .flex()
            .items_center()
            .h(px(40.))
            .pl_3()
            .pr_2()
            .gap_1()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(lang.tr("Bookmarks")),
            )
            .child(
                div()
                    .flex_1()
                    .text_xs()
                    .text_color(rgb(muted))
                    .child(rows.len().to_string()),
            )
            .child(action(
                "settings",
                0,
                "Manage bookmarks",
                Cmd::ManageBookmarks,
            ))
            .child(action("add", 0, "Add bookmark", Cmd::Bookmark))
            .child(action("close", 0, "Close", Cmd::Bookmarks));
        let search = div()
            .flex_none()
            .flex()
            .items_center()
            .h(px(29.))
            .mx_2()
            .mb_2()
            .px_2()
            .gap_2()
            .rounded_md()
            .border_1()
            .border_color(rgb(if filter.focus.is_focused(w) {
                accent
            } else {
                line
            }))
            .bg(rgb(surface))
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|d, _, w, cx| {
                    if let Some(sidebar) = &d.ui.bookmarks {
                        sidebar.filter.read(cx).focus.focus(w);
                        cx.notify();
                    }
                }),
            )
            .child(icon("find", muted))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .when(
                        filter.text.is_empty()
                            && !filter.composing()
                            && !filter.focus.is_focused(w),
                        |r| {
                            r.child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .text_color(rgb(muted))
                                    .child(lang.tr("Search bookmarks")),
                            )
                        },
                    )
                    .child(self.filter.clone()),
            );
        let mut list = div()
            .id("bookmark-list")
            .flex_1()
            .min_h_0()
            .px_1()
            .overflow_y_scroll()
            .track_scroll(&self.scroll);
        if rows.is_empty() {
            let empty = bookmarks.is_empty();
            list = list.child(
                div()
                    .mt_4()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .text_color(rgb(muted))
                    .child(lang.tr(if empty {
                        "No bookmarks yet"
                    } else {
                        "No matching bookmarks"
                    }))
                    .when(empty, |r| {
                        r.child(
                            div()
                                .id("bookmark-current")
                                .text_color(rgb(accent))
                                .cursor_pointer()
                                .child(lang.tr("Add bookmark"))
                                .on_click(
                                    cx.listener(|d, _, w, cx| d.command(Cmd::Bookmark, w, cx)),
                                ),
                        )
                    }),
            );
        }
        let grouped = rows.iter().any(|r| !r.group.is_empty());
        let mut previous = None;
        for row in rows {
            if grouped && previous != Some(row.group) {
                let name = if row.group.is_empty() {
                    lang.tr("Ungrouped")
                } else {
                    row.group
                };
                list = list.child(
                    div()
                        .px_2()
                        .mt_2()
                        .mb_1()
                        .truncate()
                        .text_xs()
                        .text_color(rgb(muted))
                        .child(name.to_owned()),
                );
                previous = Some(row.group);
            }
            let i = row.index;
            let title = if row.name.is_empty() {
                row.detail.clone()
            } else {
                row.name.to_owned()
            };
            let hint = format!("{title} · {}", row.detail);
            let open = div()
                .id(("bookmark-open", i))
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap_2()
                .h(px(46.))
                .cursor_pointer()
                .child(icon(row.icon, accent))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .child(title),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_xs()
                                .text_color(rgb(muted))
                                .child(row.detail),
                        ),
                )
                .tooltip(move |_, cx| cx.new(|_| titlebar::Hint(hint.clone(), surface, fg)).into())
                .on_click(cx.listener(move |d, event: &gpui::ClickEvent, w, cx| {
                    // The first click already opened the connection.
                    if event.click_count() <= 1 {
                        d.command(Cmd::Open(i), w, cx);
                    }
                }));
            let mut item = div().rounded_md().hover(move |r| r.bg(rgb(hover))).child(
                div()
                    .flex()
                    .items_center()
                    .pl_2()
                    .pr_1()
                    .group("bookmark-row")
                    .child(open)
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .opacity(0.55)
                            .group_hover("bookmark-row", |r| r.opacity(1.))
                            .child(action(
                                "edit-bookmark",
                                i,
                                "Rename bookmark",
                                Cmd::Rename(i),
                            ))
                            .child(action(
                                "remove-bookmark",
                                i,
                                "Remove",
                                Cmd::ConfirmDelete(i),
                            )),
                    ),
            );
            if self.removing == Some(i) {
                item = item.bg(rgb(hover)).child(
                    div()
                        .px_2()
                        .pb_2()
                        .text_xs()
                        .child(lang.tr("Remove bookmark?"))
                        .child(
                            div()
                                .flex()
                                .gap_3()
                                .mt_1()
                                .child(
                                    div()
                                        .id("remove-yes")
                                        .cursor_pointer()
                                        .text_color(rgb(danger))
                                        .child(lang.tr("Remove"))
                                        .on_click(cx.listener(move |d, _, w, cx| {
                                            d.command(Cmd::Delete(i), w, cx)
                                        })),
                                )
                                .child(
                                    div()
                                        .id("remove-no")
                                        .cursor_pointer()
                                        .child(lang.tr("Cancel"))
                                        .on_click(cx.listener(|d, _, _, cx| {
                                            if let Some(sidebar) = &mut d.ui.bookmarks {
                                                sidebar.removing = None;
                                            }
                                            cx.notify();
                                        })),
                                ),
                        ),
                );
            }
            list = list.child(item);
        }
        div()
            .flex()
            .flex_col()
            .flex_none()
            .h_full()
            .w(width(w.viewport_size().width))
            .border_r_1()
            .border_color(rgb(line))
            .bg(rgb(bg))
            .text_color(rgb(fg))
            .text_size(px(13.))
            .overflow_hidden()
            .child(header)
            .child(search)
            .child(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grouped_and_filtered_rows_keep_original_indices() {
        let bookmarks = vec![
            json!({"name":"Shell","group":"Work","protocol":"local"}),
            json!({"name":"开发","protocol":"telnet","host":"Main.EXAMPLE","port":23,"group":"Lab"}),
            json!({"name":"Main","protocol":"local","group":"Work"}),
        ];
        let find = |q: &str| {
            entries(&bookmarks, q, Language::Chinese)
                .into_iter()
                .map(|e| e.index)
                .collect::<Vec<_>>()
        };
        assert_eq!(find(""), [1, 0, 2]);
        assert_eq!(find("work"), [0, 2]);
        assert_eq!(find(" MAIN "), [1, 2]);
        assert_eq!(find("开发"), [1]);
        assert!(find("missing").is_empty());
    }

    #[test]
    fn sidebar_leaves_room_for_a_terminal_at_minimum_width() {
        assert_eq!(width(px(1100.)), px(260.));
        assert!(width(px(420.)) < px(210.));
    }
}
