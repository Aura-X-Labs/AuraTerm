use super::*;
use gpui::{FocusHandle, FontWeight, ScrollHandle, rgba, svg};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Protocol {
    Telnet,
    Serial,
    NetworkSerial,
    RawTcp,
}

impl Protocol {
    pub(super) fn hint(self) -> &'static str {
        match self {
            Self::Telnet => "Telnet · HOST PORT",
            Self::Serial => "Serial · DEVICE [BAUD]",
            Self::NetworkSerial => "Network Serial · HOST PORT [BAUD|adopt]",
            Self::RawTcp => "Raw TCP · HOST PORT",
        }
    }

    pub(super) fn parse(self, text: &str) -> Result<Endpoint, String> {
        let prefix = match self {
            Self::Telnet => "telnet",
            Self::Serial => "serial",
            Self::NetworkSerial => "rfc2217",
            Self::RawTcp => "raw-tcp",
        };
        Endpoint::parse(&format!("{prefix} {text}"))
    }
}

struct Choice {
    icon: &'static str,
    label: &'static str,
    description: &'static str,
    command: Cmd,
}

fn choices(sandbox: bool) -> &'static [Choice] {
    const ALL: &[Choice] = &[
        Choice {
            icon: "terminal",
            label: "Local Shell",
            description: "Open a local terminal session",
            command: Cmd::Act(Action::Add),
        },
        Choice {
            icon: "connect",
            label: "SSH",
            description: "Connect to a remote shell over SSH",
            command: Cmd::Ssh,
        },
        Choice {
            icon: "globe",
            label: "Telnet",
            description: "Open a TCP terminal session",
            command: Cmd::Target(Protocol::Telnet),
        },
        Choice {
            icon: "plug",
            label: "Serial",
            description: "Enumerate and connect to a serial device",
            command: Cmd::Target(Protocol::Serial),
        },
        Choice {
            icon: "antenna",
            label: "Network Serial",
            description: "Reach a serial port on a device server (RFC 2217)",
            command: Cmd::Target(Protocol::NetworkSerial),
        },
        Choice {
            icon: "bolt",
            label: "Raw TCP",
            description: "Open a bare byte pipe to a host and port",
            command: Cmd::Target(Protocol::RawTcp),
        },
    ];
    if sandbox { &ALL[1..] } else { ALL }
}

pub(super) struct Picker {
    focus: FocusHandle,
    selected: Option<usize>,
    scroll: ScrollHandle,
}

impl Desktop {
    pub(super) fn open_picker(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let focus = cx.focus_handle();
        focus.focus(w);
        self.ui.picker = Some(Picker {
            focus,
            selected: None,
            scroll: ScrollHandle::new(),
        });
        cx.notify();
    }

    fn dismiss_picker(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.ui.picker = None;
        if let Some((_, field)) = &self.ui.form {
            field.read(cx).focus.focus(w);
        } else {
            self.tabs.focused().read(cx).focus.focus(w);
        }
        cx.notify();
    }

    fn choose_session(&mut self, command: Cmd, w: &mut Window, cx: &mut Context<Self>) {
        self.ui.picker = None;
        self.command(command, w, cx);
    }

    pub(super) fn picker_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = &mut self.ui.picker else {
            return;
        };
        let options = choices(MAC_SANDBOX);
        let key = e.keystroke.key.as_str();
        match key {
            "escape" => self.dismiss_picker(w, cx),
            "enter" | "space" if !e.is_held => {
                if let Some(i) = picker.selected {
                    let command = options[i].command;
                    self.choose_session(command, w, cx);
                }
            }
            "up" | "down" | "tab" => {
                let backwards = key == "up" || (key == "tab" && e.keystroke.modifiers.shift);
                let n = options.len();
                let i = if backwards {
                    (picker.selected.unwrap_or(0) + n - 1) % n
                } else {
                    picker.selected.map_or(0, |i| (i + 1) % n)
                };
                picker.selected = Some(i);
                picker.scroll.scroll_to_item(i);
                cx.notify();
            }
            _ => {}
        }
    }

    pub(super) fn session_dialog(
        &self,
        picker: &Picker,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::Div {
        let lang = Language::from_settings(&self.ui.profile.settings);
        let (bg, card, fg, muted, accent, line) = if self.ui.profile.light() {
            (0xfafcff, 0xffffff, 0x223242, 0x526474, 0x006957, 0xdce4ec)
        } else {
            (0x181f27, 0x202933, 0xe2eaf2, 0xa6b6c5, 0x77dfc6, 0x303c47)
        };
        let mut list = div()
            .id("session-options")
            .flex()
            .flex_col()
            .gap(px(8.))
            // Leave room for the dialog header, padding and outer margins.
            .max_h((window.viewport_size().height - px(120.)).min(px(520.)))
            .overflow_y_scroll()
            .track_scroll(&picker.scroll);
        for (i, choice) in choices(MAC_SANDBOX).iter().enumerate() {
            list = list.child(
                div()
                    .id(choice.icon)
                    .flex()
                    .items_center()
                    .flex_none()
                    .gap_3()
                    .p_3()
                    .rounded(px(8.))
                    .cursor_pointer()
                    .border_1()
                    .bg(rgb(card))
                    .border_color(rgb(if picker.selected == Some(i) {
                        accent
                    } else {
                        line
                    }))
                    .hover(move |s| s.border_color(rgb(accent)))
                    .child(
                        svg()
                            .path(choice.icon)
                            .flex_none()
                            .size(px(24.))
                            .text_color(rgb(accent)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(lang.tr(choice.label)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(muted))
                                    .child(lang.tr(choice.description)),
                            ),
                    )
                    .on_click(
                        cx.listener(move |d, _, w, cx| d.choose_session(choice.command, w, cx)),
                    ),
            );
        }
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .track_focus(&picker.focus)
            .child(
                div()
                    .id("session-backdrop")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .bg(rgba(0x00000070))
                    .on_click(cx.listener(|d, _, w, cx| d.dismiss_picker(w, cx))),
            )
            .child(
                div()
                    .id("new-session")
                    .occlude()
                    .flex()
                    .flex_col()
                    .w(px(380.))
                    .p(px(18.))
                    .gap(px(14.))
                    .bg(rgb(bg))
                    .border_1()
                    .border_color(rgb(line))
                    .rounded(px(12.))
                    .shadow_lg()
                    .text_color(rgb(fg))
                    .child(
                        div()
                            .flex()
                            .justify_center()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(15.))
                            .child(lang.tr("New Session")),
                    )
                    .child(list),
            )
    }

    pub(super) fn prompt_target(
        &mut self,
        protocol: Protocol,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prompt(Form::Target(protocol, Vec::new()), String::new(), w, cx);
        if protocol != Protocol::Serial {
            return;
        }
        let Some((_, field)) = &self.ui.form else {
            return;
        };
        let request = field.downgrade();
        cx.spawn(async move |view, cx| {
            let ports = cx
                .background_executor()
                .spawn(async {
                    serialport::available_ports()
                        .unwrap_or_default()
                        .into_iter()
                        .map(|p| p.port_name)
                        .collect()
                })
                .await;
            let _ = view.update(cx, |d, cx| {
                if let Some((Form::Target(Protocol::Serial, names), field)) = &mut d.ui.form
                    && field.downgrade() == request
                {
                    *names = ports;
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn picker_matches_legacy_order_and_shell_availability() {
        let labels = |sandbox| choices(sandbox).iter().map(|c| c.label).collect::<Vec<_>>();
        let expected = [
            "Local Shell",
            "SSH",
            "Telnet",
            "Serial",
            "Network Serial",
            "Raw TCP",
        ];
        assert_eq!(labels(false), expected);
        assert_eq!(labels(true), expected[1..]);
        assert!(matches!(choices(false)[0].command, Cmd::Act(Action::Add)));
        assert!(matches!(choices(true)[0].command, Cmd::Ssh));
    }

    #[test]
    fn selected_protocol_is_applied_only_on_submit() {
        for (choice, input, protocol) in [
            (2, "example.org 23", "telnet"),
            (3, "COM1 115200", "serial"),
            (4, "example.org 2217 adopt", "rfc2217"),
            (5, "example.org 1234", "raw-tcp"),
        ] {
            let Cmd::Target(kind) = choices(false)[choice].command else {
                panic!("wrong action")
            };
            assert_eq!(kind.parse(input).unwrap().session()["protocol"], protocol);
        }
    }
}
