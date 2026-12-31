//! Typed fields for compound commands. Only the final adapter serializes the
//! existing tool grammar. Paths and pasted values cannot inject confirmations.
mod remote_write;
use super::*;
use zeroize::Zeroizing;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Text,
    Document,
    Secret,
    File,
    Directory,
    Choices(&'static [&'static str]),
}
use Kind::*;
type Spec = (&'static str, Kind);
const MODE: Spec = ("Transfer protocol", Choices(&["sftp", "scp"]));
const PASSWORD: Spec = ("Password", Secret);
const NAME: Spec = ("Name", Text);
const CONTROL: Spec = ("Type CONTROL to confirm", Text);
const LOCAL: &[Spec] = &[
    NAME,
    ("Loopback port", Text),
    ("Destination host", Text),
    ("Destination port", Text),
];

fn schema(cmd: &str) -> &'static [Spec] {
    match cmd {
        "put" => &[
            MODE,
            ("Local file", File),
            ("Remote directory", Text),
            ("Existing file", Choices(&["WRITE", "RESUME"])),
        ],
        "get" => &[
            MODE,
            ("Remote file", Text),
            ("Local directory", Directory),
            ("Download mode", Choices(&["NEW", "RESUME"])),
        ],
        "local" | "remote" => LOCAL,
        "dynamic" => &[NAME, ("Loopback SOCKS5 port", Text)],
        "mkdir" => &[("Parent directory", Text), ("Folder name", Text)],
        "write" => &[
            ("Remote path", Text),
            ("Type REPLACE to confirm", Text),
            ("New text", Document),
        ],
        "remove" => &[
            ("Remote path", Text),
            ("Entry type", Choices(&["file", "dir"])),
            ("Type DELETE to confirm", Text),
        ],
        "reply" => &[
            ("Regular expression", Text),
            ("Reply", Text),
            ("Type ENABLE to confirm", Text),
        ],
        "login" | "enable" => &[("Email", Text), PASSWORD],
        "signup" => &[("Email", Text), ("Username", Text), PASSWORD],
        "verify" => &[("Email", Text), ("Verification code", Secret)],
        "publish" => &[
            ("Group", Text),
            ("Label", Text),
            ("Type SHARE to confirm", Text),
        ],
        "unpublish" => &[("Share route", Text), ("Type REVOKE to confirm", Text)],
        "import" => &[("Preview plan ID", Text), ("Type IMPORT to confirm", Text)],
        "subscribe" => &[("Share code", Secret), ("Bundle ID", Text), ("Label", Text)],
        "join" => &[("Invitation code", Secret), ("Display name", Text)],
        "grant" | "relay-grant" | "console-grant" => &[("Connection ID", Text), CONTROL],
        "attach" => &[("Device ID", Text), ("Session ID", Text)],
        "attach-control" => &[("Device ID", Text), ("Session ID", Text), CONTROL],
        "ask" | "ask-context" => &[("Question", Text)],
        "send" => &[("Local file", File)],
        "ls" => &[("Remote directory", Text)],
        "read" => &[("Remote file", Text)],
        "stop" => &[("Tunnel name", Text)],
        _ => &[],
    }
}

fn serialize(cmd: &str, values: &[&str]) -> Result<Zeroizing<String>, &'static str> {
    if values.len() != schema(cmd).len() || values.is_empty() {
        return Err("Invalid fields");
    }
    let mut out = Zeroizing::new(String::new());
    for (i, (&v, (_, kind))) in values.iter().zip(schema(cmd)).enumerate() {
        if v.trim().is_empty() {
            return Err("Complete all fields");
        }
        if let Choices(options) = kind
            && !options.contains(&v)
        {
            return Err("Choose an option");
        }
        let raw_tail = i + 1 == values.len()
            && matches!(
                cmd,
                "login"
                    | "enable"
                    | "signup"
                    | "ask"
                    | "ask-context"
                    | "send"
                    | "ls"
                    | "read"
                    | "stop"
            );
        if !raw_tail && (v.contains('|') || v.trim() != v) {
            return Err("Remove the separator or surrounding spaces");
        }
        if i > 0 {
            out.push('|')
        }
        out.push_str(v);
    }
    if matches!(cmd, "put" | "get") && values[0] == "scp" && values[3] == "RESUME" {
        return Err("Resume requires SFTP");
    }
    Ok(out)
}

pub(in crate::workspace_ui) struct Editor {
    tool: Tool,
    owner: String,
    write: remote_write::WriteForm,
    pub(super) approval: Option<assist::Approval>,
    fields: Vec<Entity<Field>>,
    error: String,
    scroll: gpui::ScrollHandle,
}

impl Editor {
    pub(super) fn secret_focused(&self, w: &Window, cx: &App) -> bool {
        self.fields
            .iter()
            .any(|field| field.read(cx).secret && field.read(cx).focus.is_focused(w))
    }
}

impl Desktop {
    pub(in crate::workspace_ui) fn launch_tool(
        &mut self,
        group: usize,
        t: Tool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if group <= 1
            && !matches!(t.1, "arm" | "disarm" | "send")
            && !ssh_available(self.tabs.focused().read(cx))
        {
            return Err("Connect an SSH session first".into());
        }
        self.ui.tools.group = group;
        if matches!(t.1, "apply" | "keep-local") {
            let flow = current().ok_or("No service runtime")?;
            let lang = Language::from_settings(&self.ui.profile.settings);
            let (summary, token) = flow.staging()?.review(&self.ui.profile, |s| lang.tr(s))?;
            self.ui.tools.reviewed_copy = Some(token);
            self.ui.tools.visible = true;
            self.ui.tools.append(&format!("\n{summary}\n"));
        }
        match t.1 {
            "model" | "apikey" | "ai_clear_api_key" | "ai_test_connection" => {
                self.open_ai_settings(w, cx)
            }
            "ls" => self.tool(t, ".", w, cx)?,
            _ if t.2.is_empty() => self.tool(t, "", w, cx)?,
            _ if !schema(t.1).is_empty() => self.edit_tool(t, &[], w, cx),
            _ => self.prompt(Form::Tool(t), String::new(), w, cx),
        }
        Ok(())
    }
    pub(in crate::workspace_ui) fn edit_tool(
        &mut self,
        tool: Tool,
        initial: &[&str],
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reset_input(w, cx);
        let owner = self.tabs.focused().read(cx).session.id.clone();
        let lang = Language::from_settings(&self.ui.profile.settings);
        let folder = self
            .ui
            .tools
            .folder(&owner)
            .and_then(|v| v["path"].as_str())
            .unwrap_or(".");
        let fields = schema(tool.1)
            .iter()
            .enumerate()
            .map(|(i, (label, kind))| {
                let default = match (tool.1, i) {
                    ("put" | "get", 0) => "sftp",
                    ("put", 2) | ("mkdir" | "ls", 0) => folder,
                    _ => "",
                };
                cx.new(|cx| {
                    let value = initial.get(i).copied().unwrap_or(default).into();
                    let mut f = if *kind == Document {
                        Field::multiline(value, cx)
                    } else {
                        Field::new(value, cx)
                    };
                    f.literal = tool.1 == "write";
                    f.secret = *kind == Secret;
                    f.placeholder = Some(lang.tr(label).into());
                    f
                })
            })
            .collect::<Vec<_>>();
        let focus = fields
            .iter()
            .position(|f| f.read(cx).text.is_empty())
            .unwrap_or(0);
        fields[focus].read(cx).focus.focus(w);
        self.ui.tools.editor = Some(Editor {
            tool,
            owner,
            approval: None,
            write: if tool.1 == "write" {
                remote_write::WriteForm::new(&fields, cx)
            } else {
                Default::default()
            },
            fields,
            error: String::new(),
            scroll: Default::default(),
        });
        cx.notify();
    }
    fn submit_editor(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self
            .ui
            .tools
            .editor
            .as_mut()
            .filter(|e| e.tool.1 == "write")
        {
            if editor.owner != self.tabs.focused().read(cx).session.id {
                editor.error = "Session changed".into();
            } else if let Err(error) = editor.submit_write(w, cx) {
                editor.error = error;
            }
            cx.notify();
            return;
        }
        let Some(editor) = self.ui.tools.editor.take() else {
            return;
        };
        let tool = editor.tool;
        let result = (|| {
            if editor.owner != self.tabs.focused().read(cx).session.id {
                return Err("Session changed".to_string());
            }
            if let Some(approval) = &editor.approval {
                approval.validate(&editor.owner, &editor.fields[0].read(cx).text)?;
            }
            let input = serialize(
                tool.1,
                &editor
                    .fields
                    .iter()
                    .map(|f| f.read(cx).text.as_str())
                    .collect::<Vec<_>>(),
            )?;
            self.tool(tool, &input, w, cx)
        })();
        match result {
            Ok(()) => self.tabs.focused().read(cx).focus.focus(w),
            Err(error) => self.ui.tools.editor = Some(Editor { error, ..editor }),
        }
        cx.notify();
    }
    fn pick_tool_path(&mut self, i: usize, dir: bool, cx: &mut Context<Self>) {
        let Some(e) = &self.ui.tools.editor else {
            return;
        };
        let request = e.fields[i].downgrade();
        let files = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: !dir,
            directories: dir,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |view, cx| {
            if let Ok(Ok(Some(paths))) = files.await
                && let Some(path) = paths.first().and_then(|p| p.to_str())
            {
                let _ = view.update(cx, |d, cx| {
                    if let Some(e) = &d.ui.tools.editor
                        && let Some(f) = e.fields.get(i)
                        && f.downgrade() == request
                    {
                        f.update(cx, |f, cx| f.replace(path.into(), cx));
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }
    pub(crate) fn editor_tool_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(editor) = &self.ui.tools.editor else {
            return false;
        };
        if editor.write.saving && e.keystroke.key == "escape" {
            return true;
        }
        let Some(index) = editor
            .fields
            .iter()
            .position(|f| f.read(cx).focus.is_focused(w))
        else {
            if e.keystroke.key == "escape" {
                self.reset_input(w, cx);
                cx.notify()
            }
            return true;
        };
        if editor.fields[index].read(cx).composing() {
            return false;
        }
        match e.keystroke.key.as_str() {
            "escape" => self.reset_input(w, cx),
            "left" | "right" | "space" if matches!(schema(editor.tool.1)[index].1, Choices(_)) => {
                if let Choices(opts) = schema(editor.tool.1)[index].1 {
                    let field = &editor.fields[index];
                    let next = opts
                        .iter()
                        .position(|v| *v == field.read(cx).text)
                        .map_or(0, |i| {
                            (i + if e.keystroke.key == "left" {
                                opts.len() - 1
                            } else {
                                1
                            }) % opts.len()
                        });
                    field.update(cx, |f, cx| f.replace(opts[next].into(), cx));
                    if opts[next] == "scp" && editor.fields[3].read(cx).text == "RESUME" {
                        editor.fields[3].update(cx, |f, cx| f.replace(String::new(), cx))
                    }
                }
            }
            "tab" => {
                let n = editor.fields.len();
                let next = (index
                    + if e.keystroke.modifiers.shift {
                        n - 1
                    } else {
                        1
                    })
                    % n;
                editor.fields[next].read(cx).focus.focus(w);
                editor.scroll.scroll_to_item(next);
            }
            "enter"
                if schema(editor.tool.1)[index].1 == Document
                    && !(e.keystroke.modifiers.control || e.keystroke.modifiers.platform) =>
            {
                return false;
            }
            "enter" if !e.is_held => self.submit_editor(w, cx),
            _ => return e.keystroke.modifiers.control || e.keystroke.modifiers.platform,
        }
        cx.notify();
        true
    }
    pub(crate) fn tool_editor(
        &self,
        w: &Window,
        lang: Language,
        cx: &Context<Self>,
    ) -> Option<gpui::Div> {
        let e = self.ui.tools.editor.as_ref()?;
        let colors = super::Colors::new(self.ui.profile.light());
        let super::Colors {
            bg,
            fg,
            line,
            muted,
            accent,
            tint,
            input,
        } = colors;
        let row = || div().flex().flex_none().items_center().gap_2();
        let mut body = div()
            .id("tool-fields")
            .max_h((w.viewport_size().height - titlebar::inset(w) - px(210.)).max(px(72.)))
            .overflow_y_scroll()
            .track_scroll(&e.scroll);
        if let Some(approval) = &e.approval {
            body = body.child(
                div()
                    .pb_2()
                    .text_color(rgb(accent))
                    .child(approval.identity()),
            );
        }
        for (i, (label, kind)) in schema(e.tool.1).iter().enumerate() {
            let f = e.fields[i].clone();
            let focused = f.read(cx).focus.is_focused(w);
            let mut value = row();
            if let Choices(opts) = kind {
                for (j, &opt) in opts.iter().enumerate() {
                    let on = f.read(cx).text == opt;
                    let field = f.clone();
                    let text = match opt {
                        "sftp" => "SFTP",
                        "scp" => "SCP",
                        "WRITE" => "Overwrite",
                        "NEW" => "New file",
                        "RESUME" => "Resume",
                        "file" => "File",
                        "dir" => "Directory",
                        _ => opt,
                    };
                    value = value.child(
                        div()
                            .id(("tool-choice", i * 10 + j))
                            .cursor_pointer()
                            .px_3()
                            .py_2()
                            .rounded_md()
                            .bg(rgb(if on { tint } else { input }))
                            .text_color(rgb(if on { accent } else { fg }))
                            .hover(move |s| s.bg(rgb(tint)))
                            .child(lang.tr(text))
                            .on_click(cx.listener(move |d, _, w, cx| {
                                field.update(cx, |f, cx| f.replace(opt.into(), cx));
                                if let Some(e) = &d.ui.tools.editor {
                                    if opt == "scp" && e.fields[3].read(cx).text == "RESUME" {
                                        e.fields[3].update(cx, |f, cx| f.replace(String::new(), cx))
                                    }
                                    e.fields[(i + 1).min(e.fields.len() - 1)]
                                        .read(cx)
                                        .focus
                                        .focus(w);
                                }
                                cx.notify();
                            })),
                    );
                }
                value = value
                    .track_focus(&f.read(cx).focus)
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(if focused { accent } else { bg }));
            } else {
                value = value.child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .when(*kind == Document, |s| s.h(px(170.)))
                        .px_2()
                        .py_2()
                        .bg(rgb(input))
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(if focused { accent } else { line }))
                        .child(f),
                );
                if matches!(kind, File | Directory) {
                    let dir = *kind == Directory;
                    value = value.child(
                        div()
                            .id(("pick-path", i))
                            .px_2()
                            .py_2()
                            .rounded_md()
                            .bg(rgb(tint))
                            .text_color(rgb(accent))
                            .cursor_pointer()
                            .child(lang.tr("Browse…"))
                            .on_click(cx.listener(move |d, _, _, cx| d.pick_tool_path(i, dir, cx))),
                    );
                }
            }
            body = body.child(
                div()
                    .pb_3()
                    .child(
                        div()
                            .text_xs()
                            .mb_1()
                            .text_color(rgb(muted))
                            .child(lang.tr(label)),
                    )
                    .child(value),
            );
        }
        if let Some(summary) = e.summary(lang, cx) {
            body = body.child(div().text_xs().pb_2().child(summary));
        }
        let error = e.input_error(cx).unwrap_or(&e.error);
        let hint = match e.tool.1 {
            "write" => "Leave text empty to load. Enter inserts a line. Review before saving.",
            "put" => "Overwrite may replace a remote file. Resume requires SFTP.",
            "get" => "Resume requires SFTP",
            "ask" | "ask-context" => e.tool.2,
            "publish" => "One redemption within 24 hours",
            "import" => "Credentials and commands will be excluded",
            "enable" => "Enroll this device in the console",
            "grant" | "relay-grant" => "Grant 60s",
            "console-grant" => "Enter the browser connection ID for this temporary share",
            _ => "",
        };
        let dialog = div()
            .id("tool-dialog")
            .occlude()
            .w((w.viewport_size().width - px(20.)).min(px(492.)))
            .p_4()
            .rounded_xl()
            .border_1()
            .border_color(rgb(line))
            .bg(rgb(bg))
            .shadow_lg()
            .text_color(rgb(fg))
            .text_size(px(13.))
            .child(
                row()
                    .mb_3()
                    .child(
                        div()
                            .text_base()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(lang.tr(e.tool.0)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_color(rgb(muted))
                            .child(display_title(self.tabs.focused(), lang, cx)),
                    ),
            )
            .child(body)
            .when(!hint.is_empty(), |r| {
                r.child(div().text_xs().text_color(rgb(muted)).child(lang.tr(hint)))
            })
            .when(!error.is_empty(), |r| {
                r.child(
                    div()
                        .text_xs()
                        .text_color(rgb(0xe17954))
                        .child(lang.tr(error).to_owned()),
                )
            })
            .child(
                row()
                    .mt_3()
                    .justify_end()
                    .when(!e.write.saving, |r| {
                        r.child(
                            div()
                                .id("cancel-editor")
                                .cursor_pointer()
                                .px_3()
                                .py_2()
                                .child(lang.tr("Cancel"))
                                .on_click(cx.listener(|d, _, w, cx| {
                                    d.reset_input(w, cx);
                                    cx.notify()
                                })),
                        )
                    })
                    .child(
                        div()
                            .id("submit-editor")
                            .cursor_pointer()
                            .px_3()
                            .py_2()
                            .rounded_md()
                            .bg(rgb(tint))
                            .text_color(rgb(accent))
                            .child(lang.tr(e.submit_label(cx)))
                            .on_click(cx.listener(|d, _, w, cx| d.submit_editor(w, cx))),
                    ),
            );
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .id("editor-backdrop")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .bg(gpui::rgba(0x00000072)),
                )
                .child(dialog),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn structured_values_cannot_inject_transfer_flags() {
        assert!(serialize("put", &["sftp", "a|b", ".", "WRITE"]).is_err());
        assert!(serialize("put", &["sftp", "a", ".", ""]).is_err());
        assert!(serialize("get", &["scp", "a", ".", "RESUME"]).is_err());
        assert_eq!(
            *serialize("put", &["sftp", "a b", ".", "WRITE"]).unwrap(),
            "sftp|a b|.|WRITE"
        );
        assert_eq!(
            *serialize("login", &["a@test", " a|b "]).unwrap(),
            "a@test| a|b "
        );
    }
}
