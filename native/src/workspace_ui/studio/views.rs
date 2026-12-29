use super::*;
use Op::*;

enum Row {
    Text(String),
    Button(String, Cmd),
}
#[derive(Default)]
struct Rows(Vec<Row>);
impl Rows {
    fn line(&mut self, s: impl Into<String>) {
        self.0.push(Row::Text(s.into()));
    }
    fn button(&mut self, label: impl Into<String>, op: Op) {
        self.0.push(Row::Button(label.into(), Cmd::Studio(op)))
    }
    fn link(&mut self, label: &'static str, cmd: Cmd) {
        self.0.push(Row::Button(label.into(), cmd))
    }
}
fn tr(lang: Language) -> impl Fn(&'static str, &'static str) -> &'static str {
    move |en, zh| if lang == Language::Chinese { zh } else { en }
}
fn delta(at: Instant, anchor: Instant) -> String {
    if at >= anchor {
        format!("+{} ms", (at - anchor).as_millis())
    } else {
        format!("−{} ms", (anchor - at).as_millis())
    }
}
fn excerpt(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .chars()
        .filter(|c| !c.is_control())
        .take(160)
        .collect()
}
impl Desktop {
    pub(in crate::workspace_ui) fn studio_panel(
        &self,
        w: &Window,
        lang: Language,
        cx: &Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let s = &self.ui.studio;
        let page = s.page?;
        #[cfg(feature = "workflows")]
        let t = tr(lang);
        let mut r = Rows::default();
        match page {
            Page::Device => self.device_rows(&mut r, lang, cx),
            Page::Events => self.event_rows(&mut r, lang, cx),
            Page::Recovery => self.recovery_rows(&mut r, lang, cx),
            #[cfg(feature = "workflows")]
            Page::Layouts => {
                r.line(t("Save all tabs except guests. Open appends offline panes and keeps live connections.","保存全部标签页，跳过访客。打开时追加离线窗格，保留当前连接。"));
                r.button(t("Save as…", "另存为…"), Edit(Input::Name));
                r.button("Refresh", Open(page));
                for (i, e) in s.layouts.iter().enumerate() {
                    r.line(format!("{} · {} {}", e.name, e.panes, t("panes", "个窗格")));
                    r.button(t("Open offline", "离线打开"), Load(i));
                    let confirm = s.deleting == Some(i);
                    r.button(
                        if confirm {
                            t("Confirm deletion", "确认删除")
                        } else {
                            t("Delete…", "删除…")
                        },
                        Remove(i, confirm),
                    );
                    if confirm {
                        r.button("Cancel", Open(page))
                    }
                }
            }
            #[cfg(feature = "workflows")]
            Page::Migration => {
                let report = &self.ui.profile.settings["nativeMigration"];
                if report.is_object() {
                    if let Some(keys) = report["copied"].as_array() {
                        let categories = keys
                            .iter()
                            .filter_map(|key| match key.as_str()? {
                                "language" => Some(lang.tr("Language")),
                                "display" => Some(lang.tr("Display")),
                                "keyboard" => Some(lang.tr("Keyboard")),
                                "input" => Some(t("Input bar", "输入栏")),
                                "files" => Some(t("Files and logs", "文件与日志")),
                                _ => None,
                            })
                            .collect::<Vec<_>>();
                        if !categories.is_empty() {
                            r.line(format!(
                                "{} · {}",
                                t("Settings copied", "已复制的设置"),
                                categories.join(" / ")
                            ));
                        }
                    }
                    for (key, label) in [
                        ("bookmarks", t("Bookmarks imported", "已导入书签")),
                        (
                            "checkHost",
                            t(
                                "SSH bookmarks needing fingerprint checks",
                                "需核对指纹的 SSH 书签",
                            ),
                        ),
                        ("offline", t("Offline sessions copied", "已复制的离线会话")),
                        ("skipped", t("Skipped guest sessions", "跳过的临时访客会话")),
                        (
                            "commands",
                            t(
                                "Quick commands available for manual import",
                                "待手动导入的快捷命令",
                            ),
                        ),
                        ("rules", t("Output rules not imported", "未导入的输出规则")),
                    ] {
                        r.line(format!(
                            "{} · {}",
                            label,
                            report[key].as_u64().unwrap_or_default()
                        ));
                    }
                    if report["restore"] == false {
                        r.line(t("Startup restore is turned off.", "已关闭启动时恢复。"))
                    }
                    r.line(t("Local shells, automatic sync and sharing did not start. Credentials were not copied. Check each host before login.","本地终端、自动同步和共享均未启动。未复制凭据，请在登录前核对主机。"));
                    r.link("Quick commands", Cmd::QuickCommands);
                    r.link("Manage bookmarks", Cmd::ManageBookmarks);
                    r.link("Settings", Cmd::Settings);
                    r.button(Page::Recovery.name(), Open(Page::Recovery));
                } else {
                    r.line(t(
                        "No first-launch report in this profile.",
                        "此配置暂无首次迁移记录。",
                    ))
                }
            }
        }
        let (bg, fg, line, accent, tint) = if self.ui.profile.light() {
            (0xf6f9fc, 0x223242, 0xd6dfe6, 0x006957, 0xd9f2eb)
        } else {
            (0x181f27, 0xe2eaf2, 0x33404c, 0x77dfc6, 0x20463e)
        };
        let mut side = div()
            .id(("studio", page as usize))
            .w((w.viewport_size().width * 0.32)
                .clamp(px(248.), px(368.))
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
                div()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(lang.tr(page.name())),
                    )
                    .child(
                        div()
                            .id("close-studio")
                            .cursor_pointer()
                            .py_1()
                            .px_2()
                            .child("×")
                            .on_click(
                                cx.listener(|d, _, w, cx| d.command(Cmd::Studio(Close), w, cx)),
                            ),
                    ),
            );
        for (i, row) in r.0.into_iter().enumerate() {
            side = match row {
                Row::Text(text) => side.child(div().py_1().child(text)),
                Row::Button(label, cmd) => side.child(
                    div()
                        .id(("studio-action", i))
                        .cursor_pointer()
                        .px_2()
                        .py_1()
                        .my_1()
                        .rounded_md()
                        .text_color(rgb(accent))
                        .bg(rgb(tint))
                        .hover(move |style| style.bg(rgb(line)))
                        .child(lang.tr(&label).to_owned())
                        .on_click(cx.listener(move |d, _, w, cx| d.command(cmd, w, cx))),
                ),
            };
        }
        Some(side)
    }
    fn recovery_rows(&self, r: &mut Rows, lang: Language, cx: &App) {
        let t = tr(lang);
        r.line(t("Layout and titles are separate from connections. Reconnecting opens a new session. Commands and transfers are never replayed.","布局和标题可单独恢复。重连会建立新会话，不重放命令或续传文件。"));
        for (n, tab) in self.tabs.tabs.iter().enumerate() {
            for (i, p) in tab.panes.iter().enumerate() {
                let pane = p.read(cx);
                let session = &pane.record["session"];
                let ep = Endpoint::from_session(session);
                let (status, epoch) = {
                    let state = pane.session.screen.lock_recover();
                    (state.status.clone(), state.connection_epoch)
                };
                let closed = pane.session.is_closed();
                let id = p.entity_id();
                r.button(
                    format!("{}.{} · {}", n + 1, i + 1, display_title(p, lang, cx)),
                    Focus(id),
                );
                if let Ok(target) = &ep {
                    r.line(target.title());
                    if let Endpoint::Ssh(route) = target
                        && route.hosts().any(|h| h.host_fingerprint.is_empty())
                    {
                        r.line(t(
                            "Verify host and jump fingerprints",
                            "需核对主机或跳板机指纹",
                        ));
                    }
                } else {
                    r.line(t(
                        "Check the bookmark or rejoin the invitation",
                        "请检查书签或通过邀请重新加入",
                    ));
                    continue;
                }
                #[cfg(feature = "workflows")]
                let waiting = session["protocol"] == "ssh" && !ssh_available(pane);
                #[cfg(not(feature = "workflows"))]
                let waiting = false;
                if closed {
                    r.line(lang.status(&status));
                    r.button("Reconnect", Reconnect(id));
                } else if !status.is_empty() {
                    r.line(lang.status(&status))
                } else if waiting {
                    r.line(t("Waiting for SSH login", "等待 SSH 登录"));
                } else if session["protocol"] == "ssh" && epoch > 0 {
                    r.line(t(
                        "Reconnected · New shell · Check working directory and file transfers",
                        "已重连 · 新终端 · 请核对工作目录和文件传输",
                    ));
                } else {
                    r.line(t("Connected", "已连接"))
                }
                #[cfg(feature = "workflows")]
                if session["protocol"] == "ssh" {
                    for (k, f) in self
                        .ui
                        .studio
                        .tunnels
                        .iter()
                        .enumerate()
                        .filter(|(_, f)| f.pending(pane, epoch))
                    {
                        r.line(format!(
                            "{} · {}",
                            t("Tunnel needs review", "待确认的隧道"),
                            f.label()
                        ));
                        if p == self.tabs.focused() && ssh_available(pane) {
                            r.button(
                                t("Review forwarding…", "核对转发参数…"),
                                Review(Owner(id, epoch), k),
                            );
                        }
                    }
                    if p == self.tabs.focused() && ssh_available(pane) {
                        r.link("SSH tunnels", Cmd::Panel(tools::Panel::Tunnels));
                        r.link("Remote files", Cmd::Panel(tools::Panel::Files));
                    }
                }
            }
        }
    }
    fn device_rows(&self, r: &mut Rows, lang: Language, cx: &App) {
        let t = tr(lang);
        let p = self.tabs.focused();
        let owner = Owner::of(p, cx);
        let pane = p.read(cx);
        r.line(format!(
            "{} · {}",
            pane.session.id,
            display_title(p, lang, cx)
        ));
        let Some(device) = &pane.device else {
            r.line(t(
                "Connect a serial port, RFC 2217 or raw TCP session.",
                "请连接串口、RFC 2217 或裸 TCP 会话。",
            ));
            r.link("New Session", Cmd::NewSession);
            r.button(Page::Recovery.name(), Open(Page::Recovery));
            return;
        };
        if let Ok(target) = Endpoint::from_session(&pane.record["session"]) {
            r.line(format!(
                "{} · {}",
                t("Connection profile", "连接配置"),
                target.title()
            ));
        }
        if pane.session.is_closed() {
            r.button(Page::Recovery.name(), Open(Page::Recovery));
        } else if let Some(status) = device.status() {
            let may_control = status.controllable && !device.read_only;
            if !matches!(
                status.transport,
                auraterm_native::serial_params::SerialTransport::RawTcp
            ) {
                if may_control {
                    r.line(format!(
                        "{} · {}",
                        t("Requested", "请求参数"),
                        params_text(status.requested)
                    ));
                }
                let c = status.confirmed;
                let confirmed =
                    c.baud_rate && c.data_bits && c.stop_bits && c.parity && c.flow_control;
                r.line(format!(
                    "{} · {}",
                    if confirmed {
                        t("Confirmed", "已确认")
                    } else {
                        t("Awaiting confirmation", "尚未完全确认")
                    },
                    params_text(status.effective)
                ));
                if c.baud_rate
                    && may_control
                    && status.requested.baud_rate != status.effective.baud_rate
                {
                    r.line(t(
                        "Device reported a different baud rate",
                        "设备确认的波特率与请求不同",
                    ));
                }
                let errors = status.line_errors;
                for (on, label) in [
                    (errors.break_detected, "BREAK"),
                    (errors.framing, t("Frame error", "帧错误")),
                    (errors.parity, t("Parity error", "校验错误")),
                    (errors.overrun, t("Overrun", "接收溢出")),
                ] {
                    if on {
                        r.line(label);
                    }
                }
                let m = status.modem;
                let b = u8::from;
                r.line(format!(
                    "CTS {}   DSR {}   CD {}   RI {}",
                    b(m.cts),
                    b(m.dsr),
                    b(m.cd),
                    b(m.ri)
                ));
            }
            if may_control {
                r.button(
                    t("Change line settings…", "调整串口参数…"),
                    Edit(Input::Line(owner)),
                );
                let s = status.signals;
                r.button(
                    if s.dtr { "DTR 1 → 0" } else { "DTR 0 → 1" },
                    Control(owner, super::Control::Dtr(!s.dtr)),
                );
                r.button(
                    if s.rts { "RTS 1 → 0" } else { "RTS 0 → 1" },
                    Control(owner, super::Control::Rts(!s.rts)),
                );
                r.button("BREAK · 250 ms", Control(owner, super::Control::Break));
                if let Some(result) = device.feedback() {
                    r.line(match result {
                        Ok(()) => t("Control sent", "控制请求已发送").into(),
                        Err(e) => e,
                    });
                }
            } else {
                r.line(t("Line controls unavailable", "当前连接不允许线路控制"))
            }
            r.button(t("Compose HEX…", "编辑 HEX…"), Edit(Input::Hex(owner)));
            if let Some((target, data)) = &self.ui.studio.hex {
                if owner == *target {
                    r.line(format!(
                        "{} B · {}",
                        data.len(),
                        t("Single pane · No suffix", "仅当前窗格 · 不追加换行")
                    ));
                    for chunk in data.chunks(10) {
                        r.line(hex(chunk));
                    }
                    r.button(t("Send these bytes", "发送以上字节"), Send(owner));
                } else {
                    r.line(t(
                        "Device changed · Preview inactive",
                        "设备已切换，无法发送原预览",
                    ))
                }
                r.button("Cancel", Discard);
            }
        } else {
            r.line(t("Waiting for the device", "等待设备就绪"))
        }
        r.button(Page::Events.name(), Open(Page::Events));
        if pane.session.trace.enabled() {
            r.button(
                t("Stop and clear all captures", "停止并清除全部记录"),
                Capture(false),
            );
            if pane.session.trace.clipped() {
                r.line(t("Older records discarded", "较早的记录已被淘汰"))
            }
            let events = pane.session.trace.recent("", 10);
            for event in &events {
                r.line(format!(
                    "{} · {} B · {}",
                    if event.tx {
                        t("TX queued", "TX 已入队")
                    } else {
                        "RX"
                    },
                    event.bytes.len(),
                    delta(event.at, events[0].at)
                ));
                for bytes in event.bytes.chunks(10) {
                    r.line(hex(bytes))
                }
            }
        } else {
            r.button(
                t(
                    "Capture RX and HEX sends in memory",
                    "在内存中记录接收字节及 HEX 发送",
                ),
                Capture(true),
            )
        }
    }
    fn event_rows(&self, r: &mut Rows, lang: Language, cx: &App) {
        let t = tr(lang);
        let s = &self.ui.studio;
        let mut events = Vec::new();
        let mut selected = 0;
        r.line(t("Local RX and HEX enqueue times. Up to 256 records per pane, 256 bytes each. Closing clears all captures.","按本机接收及 HEX 入队时间排序。每屏最多 256 条，每条 256 字节。关闭即清空。"));
        r.button(
            t("Capture this tab except guests", "记录本标签页，跳过访客"),
            Capture(true),
        );
        r.button(
            t("Stop and clear all captures", "停止并清除全部记录"),
            Capture(false),
        );
        r.button(t("Filter text…", "筛选文本…"), Edit(Input::Filter));
        if !s.filter.is_empty() {
            r.line(s.filter.clone());
            r.button(t("Clear filter", "清除筛选"), ClearFilter);
        }
        r.button(Page::Device.name(), Open(Page::Device));
        if s.anchor.is_some() {
            r.button(t("Back to latest", "回到最新"), Resume);
        }
        for (n, p) in self.tabs.current().panes.iter().enumerate() {
            let trace = &p.read(cx).session.trace;
            if !trace.enabled() {
                continue;
            }
            selected += 1;
            let label = format!("{} · {}", n + 1, display_title(p, lang, cx));
            let hits = trace.recent(&s.filter, 256);
            r.line(format!("{}  ({})", label, hits.len()));
            if trace.clipped() {
                r.line(t("Older records discarded", "较早的记录已被淘汰"))
            }
            if let Some((at, context)) = &s.anchor {
                if let Some((_, e)) = context.iter().find(|(id, _)| *id == p.entity_id()) {
                    r.line(format!(
                        "{} {}  {}",
                        if e.tx { "TX" } else { "RX" },
                        delta(e.at, *at),
                        excerpt(&e.bytes)
                    ));
                    r.line(hex(&e.bytes[..e.bytes.len().min(10)]));
                    r.button(t("Focus pane", "定位窗格"), Focus(p.entity_id()));
                }
            } else {
                for e in hits.into_iter().take(12) {
                    events.push((e, p.entity_id(), n));
                }
            }
        }
        if selected == 0 {
            r.line(t("No capture in this tab", "本标签页尚未记录"));
            return;
        }
        events.sort_by_key(|(e, ..)| std::cmp::Reverse(e.at));
        if let Some((first, ..)) = events.first() {
            let anchor = first.at;
            for (e, id, n) in events.iter().take(48) {
                r.button(
                    format!(
                        "#{} {}  {}  · {} B",
                        n + 1,
                        if e.tx { "TX" } else { "RX" },
                        delta(e.at, anchor),
                        e.bytes.len()
                    ),
                    Jump(*id, e.sequence),
                );
                r.line(excerpt(&e.bytes));
            }
        }
    }
}
