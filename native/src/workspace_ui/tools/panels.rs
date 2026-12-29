use super::*;

#[derive(Copy, Clone, PartialEq, Eq)]
pub(crate) enum Panel {
    Files,
    Tunnels,
    Ai,
    Assist,
}

pub(super) struct Colors {
    pub bg: u32,
    pub fg: u32,
    pub line: u32,
    pub muted: u32,
    pub accent: u32,
    pub tint: u32,
    pub input: u32,
}
impl Colors {
    pub fn new(light: bool) -> Self {
        let (bg, fg, line, muted, accent, tint, input) = if light {
            (
                0xf6f9fc, 0x223242, 0xd6dfe6, 0x526474, 0x006957, 0xd9f2eb, 0xffffff,
            )
        } else {
            (
                0x181f27, 0xe2eaf2, 0x33404c, 0xa6b6c5, 0x77dfc6, 0x20463e, 0x10161c,
            )
        };
        Self {
            bg,
            fg,
            line,
            muted,
            accent,
            tint,
            input,
        }
    }
}

impl Tools {
    pub(super) fn begin_panel(&mut self, owner: &str, panel: Panel) {
        if self.owner != owner {
            self.listing = None;
            self.tunnels.clear();
            self.answer.clear();
            self.request.clear();
            self.asking = false;
            self.excerpt = None;
            self.question.clear();
            self.owner = owner.into();
        }
        self.panel = Some(panel);
        self.panel_error.clear();
        self.revision += 1;
        self.pending = matches!(panel, Panel::Files | Panel::Tunnels);
        self.visible = false;
    }
    pub(super) fn receive_panel(&mut self, v: Value) {
        if v["id"] != self.owner || v["revision"] != self.revision {
            return;
        }
        self.pending = false;
        if let Some(error) = v["error"].as_str() {
            self.panel_error = error.to_owned();
            return;
        }
        if v["kind"] == "ls" {
            self.page = 0;
            self.listing = Some((self.owner.clone(), v["data"].clone()));
        } else if v["kind"] == "tunnels" {
            self.tunnels = v["data"].as_array().cloned().unwrap_or_default();
        }
    }
}
const PAGE: usize = 40;
impl Desktop {
    pub(crate) fn open_tool_panel(
        &mut self,
        kind: Panel,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let pane = self.tabs.focused().read(cx);
        let id = pane.session.id.clone();
        if matches!(kind, Panel::Files | Panel::Tunnels) && !ssh_available(pane) {
            return Err("SSH is not connected".into());
        }
        match kind {
            Panel::Assist => self.open_assist_panel(w, cx)?,
            Panel::Ai => self.ui.tools.begin_panel(&id, kind),
            Panel::Files => {
                let path = self
                    .ui
                    .tools
                    .folder(&id)
                    .and_then(|d| d["path"].as_str())
                    .unwrap_or(".")
                    .to_owned();
                self.tool(LIST, &path, w, cx)?;
            }
            Panel::Tunnels => self.tool(GROUPS[1].1[0], "", w, cx)?,
        }
        Ok(())
    }
    pub(crate) fn tool_panel(
        &self,
        w: &Window,
        lang: Language,
        cx: &Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let t = &self.ui.tools;
        let panel = t.panel?;
        let pane = self.tabs.focused().read(cx);
        if t.owner != pane.session.id {
            return None;
        }
        let Colors {
            bg,
            fg,
            line,
            muted,
            accent,
            tint,
            input,
        } = Colors::new(self.ui.profile.light());
        let action = |name: &'static str, cmd: Cmd| {
            div()
                .id(name)
                .cursor_pointer()
                .px_2()
                .py_1()
                .rounded_md()
                .text_color(rgb(accent))
                .bg(rgb(tint))
                .hover(move |s| s.bg(rgb(line)))
                .child(lang.tr(name))
                .on_click(cx.listener(move |d, _, w, cx| d.command(cmd, w, cx)))
        };
        let run = |g: usize, i: usize| Cmd::Run(g, GROUPS[g].1[i]);
        let row = || div().flex().flex_none().items_center().flex_wrap().gap_1();
        let label = |s: String| div().py_1().text_xs().text_color(rgb(muted)).child(s);
        let title = match panel {
            Panel::Files => "Remote files",
            Panel::Tunnels => "SSH tunnels",
            Panel::Ai => "AI assistant",
            Panel::Assist => "Remote assistance",
        };
        let mut side = div()
            .id("session-panel")
            .w((w.viewport_size().width * 0.32)
                .clamp(px(248.), px(344.))
                .min(w.viewport_size().width - px(64.)))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .bg(rgb(bg))
            .border_l_1()
            .border_color(rgb(line))
            .text_color(rgb(fg))
            .text_size(px(13.))
            .px_3()
            .py_2()
            .child(
                row()
                    .child(
                        div()
                            .flex_1()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(lang.tr(title)),
                    )
                    .when(panel != Panel::Ai, |r| {
                        r.child(action("Refresh", Cmd::Panel(panel)))
                    })
                    .child(action("×", Cmd::ClosePanel)),
            )
            .child(label(display_title(self.tabs.focused(), lang, cx)));
        if matches!(panel, Panel::Files | Panel::Tunnels) && !ssh_available(pane) {
            return Some(side.child(label(lang.tr("SSH is not connected").into())));
        }
        if t.pending {
            side = side.child(label(lang.tr("Loading").into()))
        }
        if !t.panel_error.is_empty() {
            side = side.child(
                div()
                    .text_color(rgb(0xe27a51))
                    .child(lang.tr(&t.panel_error).to_owned()),
            )
        }
        match panel {
            Panel::Assist => side = side.child(self.assist_panel(lang, cx)),
            Panel::Files => {
                side = side.child(
                    row()
                        .my_2()
                        .child(action("Upload", run(0, 5)))
                        .child(action("Download", run(0, 6)))
                        .child(action("New folder", run(0, 2)))
                        .child(action("More", Cmd::Menu(menu::Page::Group(0))))
                        .when(t.transfers.contains_key(&t.owner), |r| {
                            r.child(action("Cancel transfer", run(0, 7)))
                        }),
                );
                let path = t
                    .folder(&t.owner)
                    .and_then(|f| f["path"].as_str())
                    .unwrap_or(".");
                side = side.child(
                    div()
                        .id("open-path")
                        .cursor_pointer()
                        .p_2()
                        .rounded_md()
                        .bg(rgb(input))
                        .truncate()
                        .child(path.to_owned())
                        .on_click(cx.listener(|d, _, w, cx| d.edit_tool(LIST, &[], w, cx))),
                );
                if let Some(dir) = t.folder(&t.owner)
                    && let Some(files) = dir["entries"].as_array()
                {
                    side = side.child(
                        row()
                            .my_2()
                            .when(dir["parent"].is_string(), |r| {
                                r.child(action("..", Cmd::Browse(None)))
                            })
                            .child(label(format!("{} {}", files.len(), lang.tr("entries"))))
                            .when(t.page > 0, |r| {
                                r.child(action("‹", Cmd::FilePage(t.page - 1)))
                            })
                            .when((t.page + 1) * PAGE < files.len(), |r| {
                                r.child(action("›", Cmd::FilePage(t.page + 1)))
                            }),
                    );
                    for (n, f) in files.iter().enumerate().skip(t.page * PAGE).take(PAGE) {
                        let folder = f["isDir"] == true;
                        let name = f["name"].as_str().unwrap_or("?").to_owned();
                        side = side.child(
                            div()
                                .id(("remote-entry", n))
                                .flex()
                                .items_center()
                                .gap_2()
                                .px_1()
                                .h(px(31.))
                                .cursor_pointer()
                                .rounded_md()
                                .hover(move |s| s.bg(rgb(line)))
                                .child(
                                    gpui::svg()
                                        .path(if folder { "folder" } else { "log" })
                                        .size(px(15.))
                                        .text_color(rgb(if folder { accent } else { muted })),
                                )
                                .child(div().flex_1().truncate().child(name))
                                .child(label(if folder {
                                    "›".into()
                                } else {
                                    format!("{} B", f["size"])
                                }))
                                .on_click(cx.listener(move |d, _, w, cx| {
                                    d.command(Cmd::Browse(Some(n)), w, cx)
                                })),
                        );
                    }
                }
            }
            Panel::Tunnels => {
                side = side
                    .child(label(lang.tr("Create tunnel").into()))
                    .child(
                        row()
                            .child(action("Local forwarding", run(1, 1)))
                            .child(action("Remote forwarding", run(1, 2)))
                            .child(action("Dynamic", run(1, 3))),
                    )
                    .child(
                        div()
                            .mt_3()
                            .border_t_1()
                            .border_color(rgb(line))
                            .child(label(lang.tr("Active tunnels").into())),
                    );
                if !t.pending && t.tunnels.is_empty() {
                    side = side.child(label(lang.tr("No active tunnels").into()))
                }
                for (n, tunnel) in t.tunnels.iter().enumerate() {
                    let Some(name) = tunnel["tunnelId"].as_str().map(str::to_owned) else {
                        continue;
                    };
                    let status = tunnel["status"].as_str().unwrap_or("");
                    side = side.child(
                        row()
                            .mb_1()
                            .child(div().flex_1().truncate().child(name.clone()))
                            .child(label(lang.tr(status).to_owned()))
                            .child(
                                div()
                                    .id(("stop-tunnel", n))
                                    .py_1()
                                    .px_2()
                                    .cursor_pointer()
                                    .text_color(rgb(accent))
                                    .child(lang.tr("Stop"))
                                    .on_click(cx.listener(move |d, _, w, cx| {
                                        d.edit_tool(GROUPS[1].1[4], &[&name], w, cx)
                                    })),
                            ),
                    );
                }
            }
            Panel::Ai => {
                side = side.child(
                    row()
                        .my_2()
                        .child(action("Ask", run(3, 4)))
                        .child(action("Review context", run(3, 5)))
                        .child(action("AI settings", Cmd::AiSettings)),
                );
                if let Some((id, excerpt)) = &t.excerpt
                    && id == &t.owner
                {
                    side = side
                        .child(label(lang.tr("Review before sending").into()))
                        .child(
                            div()
                                .id("excerpt")
                                .p_2()
                                .bg(rgb(input))
                                .max_h(px(150.))
                                .overflow_y_scroll()
                                .child(excerpt.clone()),
                        )
                        .child(
                            row()
                                .my_2()
                                .child(action("Ask with context", run(3, 6)))
                                .child(action("Discard", Cmd::DiscardContext)),
                        );
                }
                if !t.question.is_empty() {
                    side = side
                        .child(
                            div()
                                .p_2()
                                .rounded_md()
                                .bg(rgb(tint))
                                .child(t.question.clone()),
                        )
                        .child(div().py_2().child(t.answer.clone()))
                        .child(
                            row()
                                .when(t.asking, |r| r.child(action("Cancel", run(3, 7))))
                                .when(!t.answer.is_empty(), |r| {
                                    r.child(action("Copy reply", run(3, 8)))
                                }),
                        );
                } else {
                    side = side.child(label(
                        lang.tr("Question only · no terminal content sent").into(),
                    ))
                }
            }
        }
        Some(side)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn late_directory_events_cannot_replace_a_newer_pane_or_request() {
        let mut t = Tools::default();
        t.begin_panel("a", Panel::Files);
        t.begin_panel("b", Panel::Files);
        for (id, revision) in [("a", 1), ("b", 1)] {
            t.receive_panel(
                json!({"id":id,"revision":revision,"kind":"ls","data":{"path":"stale"}}),
            );
            assert!(t.listing.is_none() && t.pending);
        }
        t.receive_panel(json!({"id":"b","revision":2,"kind":"ls","data":{"path":"fresh"}}));
        assert_eq!(t.folder("b").unwrap()["path"], "fresh");
        assert!(!t.pending);
    }
}
