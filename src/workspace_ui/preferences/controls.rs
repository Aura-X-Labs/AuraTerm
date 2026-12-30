use super::*;
pub(super) struct Row {
    pub label: String,
    pub control: Control,
}
pub(super) enum Control {
    Heading,
    Note,
    Input(String, bool),
    Toggle(String),
    Buttons(Vec<(String, Edit, bool)>),
    Preview,
    #[cfg(feature = "workflows")]
    Password,
}
fn row(label: &str, control: Control) -> Row {
    Row {
        label: label.into(),
        control,
    }
}
pub(super) fn header(label: &str) -> Row {
    row(label, Control::Heading)
}
pub(super) fn note(label: &str) -> Row {
    row(label, Control::Note)
}
pub(super) fn input(label: &str, path: &str) -> Row {
    row(label, Control::Input(path.into(), false))
}
#[cfg(feature = "workflows")]
fn secret(label: &str, key: &str) -> Row {
    row(label, Control::Input(key.into(), true))
}
pub(super) fn toggle(label: &str, path: &str) -> Row {
    row(label, Control::Toggle(path.into()))
}
pub(super) fn actions(items: Vec<(&str, Edit, bool)>) -> Row {
    row(
        "",
        Control::Buttons(
            items
                .into_iter()
                .map(|(s, a, on)| (s.into(), a, on))
                .collect(),
        ),
    )
}
fn choices(d: &Dialog, label: &str, path: &str, options: &[(&str, &str)]) -> Row {
    row(
        label,
        Control::Buttons(
            options
                .iter()
                .map(|(label, v)| {
                    (
                        label.to_string(),
                        Edit::Set(path.into(), v.to_string()),
                        d.data.pointer(path).is_some_and(|s| s == v),
                    )
                })
                .collect(),
        ),
    )
}

impl Dialog {
    pub(super) fn rows(&self) -> Vec<Row> {
        match self.page {
            Books => self.book_rows(),
            Terminal => {
                let mut rows = vec![
                    header("Display"),
                    choices(
                        self,
                        "Language",
                        "/language",
                        &[
                            ("System", "system"),
                            ("简体中文", "zh-CN"),
                            ("English", "en"),
                        ],
                    ),
                    input("Font size", "/fontSize"),
                    input("Font family", "/fontFamily"),
                    input("Scrollback lines", "/scrollback"),
                    choices(
                        self,
                        "GPUI renderer",
                        "/nativeRenderer",
                        &[
                            ("Automatic", "auto"),
                            ("Batch text", "batch"),
                            ("Cell by cell", "cell"),
                        ],
                    ),
                    toggle("Show input bar", "/showInputBar"),
                    toggle("Restore on startup", "/restoreTabsOnStartup"),
                ];
                if !MAC_SANDBOX {
                    rows.extend([
                        header("Local shell"),
                        #[cfg(windows)]
                        choices(
                            self,
                            "Shell",
                            "/shellPath",
                            &[
                                ("System", ""),
                                ("PowerShell", "powershell.exe"),
                                ("CMD", "cmd.exe"),
                                ("Git Bash", r"C:\Program Files\Git\bin\bash.exe"),
                            ],
                        ),
                        #[cfg(not(windows))]
                        choices(
                            self,
                            "Shell",
                            "/shellPath",
                            &[
                                ("System", ""),
                                ("Zsh", "/bin/zsh"),
                                ("Bash", "/bin/bash"),
                                ("sh", "/bin/sh"),
                            ],
                        ),
                        input("Executable path", "/shellPath"),
                        note("Leave blank for the system shell"),
                    ]);
                }
                #[cfg(feature = "workflows")]
                rows.extend([
                    header("Logs and files"),
                    input("Log directory", "/logSavePath"),
                    input("Log filename", "/logFileNameTemplate"),
                    note("{session}   {host}   {user}   {protocol}   {timestamp}"),
                    input("Zmodem downloads", "/zmodemDownloadPath"),
                    toggle("Open SFTP after SSH login", "/autoOpenSftp"),
                    header("Cloud and Live Relay"),
                    toggle("Auto-share new sessions read-only", "/autoShareToCloud"),
                    toggle("Allow temporary remote control", "/allowRemoteSend"),
                    toggle("Enable Live Relay", "/liveRelay/enabled"),
                    toggle("Require approval", "/liveRelay/requireApproval"),
                    toggle("Allow opening serial ports", "/liveRelay/allowOpenSerial"),
                    toggle("Allow opening bookmarks", "/liveRelay/allowOpenBookmark"),
                    input("Idle timeout (minutes)", "/liveRelay/idleTimeoutMinutes"),
                ]);
                #[cfg(feature = "workflows")]
                if !MAC_SANDBOX {
                    rows.push(toggle("Allow opening shells", "/liveRelay/allowOpenShell"));
                }
                rows
            }
            Keyboard => {
                let mut rows = vec![
                    header("Clipboard"),
                    toggle("Copy selected text automatically", "/copyOnSelect"),
                    toggle("Copy selection with Ctrl+C", "/ctrlCCopy"),
                    note("Without a selection, Ctrl+C interrupts the running command."),
                    toggle("Paste with Ctrl+V", "/ctrlVPaste"),
                    toggle("Paste with middle click", "/middleClickPaste"),
                    toggle("Allow terminal clipboard writes (OSC 52)", "/osc52Copy"),
                    #[cfg(target_os = "macos")]
                    choices(
                        self,
                        "Option as Meta",
                        "/optionAsMeta",
                        &[
                            ("Off", "none"),
                            ("Left", "left"),
                            ("Right", "right"),
                            ("Both", "both"),
                        ],
                    ),
                    header("Shortcuts"),
                    note(if cfg!(target_os = "macos") {
                        "⌘N / Ctrl+Shift+N   ·   New session"
                    } else {
                        "Ctrl+Shift+N   ·   New session"
                    }),
                ];
                if !MAC_SANDBOX {
                    rows.push(note(if cfg!(target_os = "macos") {
                        "⌘T / Ctrl+Shift+T   ·   New local tab"
                    } else {
                        "Ctrl+Shift+T   ·   New local tab"
                    }));
                }
                rows.push(note(if cfg!(target_os = "macos") {
                    "⌘⇧P / Ctrl+Shift+K   ·   Command palette"
                } else {
                    "Ctrl+Shift+K   ·   Command palette"
                }));
                rows.push(note("Ctrl+Shift+F   ·   Find"));
                rows.push(note("Ctrl+Shift+S   ·   Save workspace"));
                rows
            }
            Theme => {
                let mut rows = vec![
                    header("Appearance"),
                    choices(
                        self,
                        "Interface",
                        "/uiThemeMode",
                        &[
                            ("Follow terminal", "follow-terminal"),
                            ("Light", "light"),
                            ("Dark", "dark"),
                        ],
                    ),
                    row(
                        "Terminal palette",
                        Control::Buttons(
                            THEMES
                                .as_object()
                                .unwrap()
                                .iter()
                                .map(|(name, theme)| {
                                    (
                                        name.clone(),
                                        Edit::Theme(name.clone()),
                                        *theme == self.data["theme"],
                                    )
                                })
                                .collect(),
                        ),
                    ),
                    row("", Control::Preview),
                    actions(vec![("Reset", Edit::Theme("Aura Dark".into()), false)]),
                ];
                for (title, keys) in [
                    (
                        "Core colors",
                        &["background", "foreground", "cursor", "selectionBackground"][..],
                    ),
                    (
                        "ANSI",
                        &[
                            "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
                        ],
                    ),
                    (
                        "Bright ANSI",
                        &[
                            "brightBlack",
                            "brightRed",
                            "brightGreen",
                            "brightYellow",
                            "brightBlue",
                            "brightMagenta",
                            "brightCyan",
                            "brightWhite",
                        ],
                    ),
                ] {
                    rows.push(header(title));
                    for key in keys {
                        rows.push(input(key, &format!("/theme/{key}")));
                    }
                }
                rows
            }
            Automation => {
                let mut rows = vec![
                    header("Output rules"),
                    note(
                        "Rules apply to matching sessions. Automatic replies send text to the terminal.",
                    ),
                    actions(vec![("Add rule", Edit::AddRule, true)]),
                ];
                for (i, _) in self.data["outputRules"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .enumerate()
                {
                    let path = |k: &str| format!("/outputRules/{i}/{k}");
                    rows.extend([
                        header(&format!("# {}", i + 1)),
                        toggle("Enabled", &path("enabled")),
                        input("Name", &path("name")),
                        input("Pattern", &path("pattern")),
                        toggle("Regular expression", &path("isRegex")),
                        toggle("Case sensitive", &path("caseSensitive")),
                        choices(
                            self,
                            "Scope",
                            &path("scope"),
                            &[("All", "global"), ("Hosts", "hosts")],
                        ),
                        input("Hosts (comma separated)", &path("hosts")),
                        input("Text color", &path("foreground")),
                        input("Background color", &path("background")),
                        toggle("Bell", &path("bell")),
                        toggle("Notification", &path("notify")),
                        input("Automatic reply", &path("autoResponse")),
                        input("Cooldown (ms)", &path("cooldownMs")),
                        actions(vec![("Remove rule", Edit::RemoveRule(i), false)]),
                    ]);
                }
                rows
            }
            #[cfg(feature = "workflows")]
            Ai => {
                use services::Action::*;
                let mut rows = vec![
                    header("AI assistant"),
                    toggle("Enabled", "/aiConfig/enabled"),
                    choices(
                        self,
                        "Provider",
                        "/aiConfig/provider",
                        &[
                            ("Anthropic", "anthropic"),
                            ("OpenAI compatible", "openai-compatible"),
                        ],
                    ),
                    input("Base URL", "/aiConfig/baseUrl"),
                    input("Model", "/aiConfig/model"),
                    input("Max tokens", "/aiConfig/maxTokens"),
                    header("API key"),
                    note(if self.data["hasKey"] == true {
                        "Key configured"
                    } else {
                        "No key configured"
                    }),
                    secret("New API key", "/apiKey"),
                    note(
                        "Key changes take effect immediately. Test sends a ping to this endpoint.",
                    ),
                ];
                rows.push(actions(vec![
                    ("Save key", Edit::Service(SaveKey), true),
                    ("Clear key", Edit::Service(ClearKey), false),
                    ("Test connection", Edit::Service(TestAi), false),
                ]));
                rows
            }
            #[cfg(feature = "workflows")]
            Security => {
                use services::Action::*;
                let mut rows = vec![
                    header("Master password"),
                    note("Security actions take effect immediately."),
                    note(if self.data["protected"] == true {
                        "Native passwords protected"
                    } else {
                        "Native passwords use a device key"
                    }),
                ];
                if self.data["canUnlock"] == true {
                    rows.push(actions(vec![(
                        "Auto-unlock credentials",
                        Edit::Service(AutoUnlock),
                        false,
                    )]));
                    rows.push(note(
                        "Remember the master password in this device’s credential manager",
                    ));
                }
                if self.data["nativeUnlock"] == true {
                    rows.push(actions(vec![(
                        "Auto-unlock native passwords",
                        Edit::Service(NativeUnlock),
                        self.data["nativeEnabled"] == true,
                    )]));
                }
                rows.extend([
                    secret("Current password", "/current"),
                    secret("New password", "/new"),
                    secret("Confirm password", "/confirm"),
                    actions(vec![
                        (
                            if self.data["protected"] == true {
                                "Change password"
                            } else {
                                "Set password"
                            },
                            Edit::Service(Change),
                            true,
                        ),
                        ("Remove password", Edit::Service(Remove), false),
                        ("Lock now", Edit::Service(Lock), false),
                    ]),
                ]);
                if self.data["canMigrate"] == true {
                    rows.extend([
                        header("Migrate legacy SSH passwords"),
                        note("Fill missing passwords for matching bookmarks and jump hosts. Leave unused master passwords blank."),
                        note("A new vault inherits the legacy master password. Existing passwords stay unchanged."),
                        secret("Legacy master password", "/legacyMaster"),
                        secret("Native master password", "/nativeMaster"),
                        actions(vec![("Migrate SSH passwords", Edit::Service(MigratePasswords), true)]),
                    ]);
                }
                rows.extend([
                    header("Trusted SSH hosts"),
                    note("Removing a fingerprint requires verification on the next connection."),
                ]);
                for (scope, pin) in self.pins() {
                    rows.push(row(
                        &scope,
                        Control::Buttons(vec![(
                            format!("×  {pin}"),
                            Edit::ResetPin(scope.clone()),
                            false,
                        )]),
                    ));
                }
                rows.push(actions(vec![(
                    if self.confirm {
                        "Confirm reset"
                    } else {
                        "Reset all"
                    },
                    Edit::ResetAll,
                    false,
                )]));
                rows.extend([
                    header("Encrypted password backup"),
                    note("Native bookmarks only. Restore requires the same bookmark IDs and host fingerprints."),
                    secret("Backup password", "/backup"),
                    secret("Confirm backup password", "/backupConfirm"),
                    actions(vec![
                        ("Export backup", Edit::Service(Backup), false),
                        ("Import backup", Edit::Service(Restore), false),
                    ]),
                ]);
                rows
            }
            #[cfg(not(feature = "workflows"))]
            Ai | Security => vec![note("Build with --features workflows")],
        }
    }
}

impl Dialog {
    pub(in crate::workspace_ui) fn render(
        &self,
        w: &Window,
        lang: Language,
        light: bool,
        _ui: &Ui,
        cx: &Context<Desktop>,
    ) -> gpui::Div {
        let (bg, surface, line, fg, muted, tint, accent, primary) = if light {
            (
                0xf4f6f9, 0xffffff, 0xdbe2ea, 0x192b3b, 0x516376, 0xdaf1ea, 0x006956, 0xffffff,
            )
        } else {
            (
                0x141b23, 0x1c2630, 0x33404e, 0xe4ecf3, 0xa4b4c5, 0x20463e, 0x7cdec3, 0x10241e,
            )
        };
        let books = self.page == Books;
        let narrow = w.viewport_size().width < px(700.);
        let width = (w.viewport_size().width - px(28.)).min(px(if books { 980. } else { 840. }));
        let height = (w.viewport_size().height - titlebar::inset(w) - px(36.)).min(px(686.));
        let label = |s: &str| lang.tr(s).to_owned();
        let button = |title: &str, action: Edit, on: bool| {
            let text = label(title);
            div()
                .flex_none()
                .cursor_pointer()
                .rounded_md()
                .px_3()
                .py_1()
                .text_size(px(13.))
                .whitespace_nowrap()
                .bg(rgb(if on { tint } else { surface }))
                .text_color(rgb(if on { accent } else { fg }))
                .hover(move |s| s.bg(rgb(line)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |d, _, w, cx| {
                        cx.stop_propagation();
                        d.edit_preferences(action.clone(), w, cx)
                    }),
                )
                .child(text)
        };
        let hrow = || div().flex().items_center().gap_2().flex_none();
        let editor = |f: &Entity<Field>| {
            let target = f.clone();
            div()
                .h(px(32.))
                .flex()
                .items_center()
                .flex_1()
                .min_w_0()
                .px_2()
                .rounded_md()
                .cursor_text()
                .border_1()
                .border_color(rgb(if f.read(cx).focus.is_focused(w) {
                    accent
                } else {
                    line
                }))
                .bg(rgb(bg))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |_, _, w, cx| {
                        target.read(cx).focus.focus(w);
                        cx.notify()
                    }),
                )
                .child(f.clone())
        };
        let title = if books {
            "Manage bookmarks"
        } else {
            "Settings"
        };
        let mut top = hrow()
            .h(px(56.))
            .px_4()
            .border_b_1()
            .border_color(rgb(line))
            .child(
                div()
                    .text_size(px(17.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label(title)),
            );
        if books {
            top = top
                .child(
                    div()
                        .text_color(rgb(muted))
                        .child(self.books().len().to_string()),
                )
                .child(editor(&self.search));
            if !narrow {
                top = top
                    .child(button("Import", Edit::Import, false))
                    .child(button("Export", Edit::Export, false));
            }
        } else {
            top = top.child(div().flex_1());
        }
        top = top.child(button("×", Edit::Close, false).text_size(px(19.)));
        let mut side = div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(if narrow {
                112.
            } else if books {
                264.
            } else {
                158.
            }))
            .gap_1()
            .p_2()
            .border_r_1()
            .border_color(rgb(line))
            .overflow_hidden();
        if books {
            side = side.child(button(
                if self.checked.is_empty() {
                    "Select visible"
                } else {
                    "Clear selection"
                },
                Edit::CheckVisible,
                false,
            ));
            let mut list = div()
                .id("manage-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.list);
            for i in self.matches(cx) {
                let b = &self.books()[i];
                let checked = self.checked.contains(&i);
                let selected = self.checked.is_empty() && i == self.selected;
                let name = strval(&b["name"]);
                let detail = [
                    strval(&b["group"]),
                    strval(&b["host"]),
                    strval(&b["portName"]),
                ]
                .into_iter()
                .filter(|s| !s.is_empty() && s != &name)
                .collect::<Vec<_>>()
                .join(" · ");
                let hint = if detail.is_empty() {
                    name.clone()
                } else {
                    format!("{name} · {detail}")
                };
                list = list.child(
                    hrow()
                        .h(px(30.))
                        .gap(px(2.))
                        .rounded_md()
                        .bg(rgb(if selected || checked { tint } else { bg }))
                        .hover(move |s| s.bg(rgb(line)))
                        .child(
                            button(if checked { "✓" } else { "□" }, Edit::Check(i), checked)
                                .size(px(24.))
                                .p_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(rgba(0x00000000)),
                        )
                        .child(
                            div()
                                .id(("manage-bookmark", i))
                                .flex()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .items_center()
                                .gap_1()
                                .pr_1()
                                .cursor_pointer()
                                .when(b["pinned"] == true, |s| {
                                    s.child(div().text_color(rgb(accent)).child("★"))
                                })
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(rgb(if selected { accent } else { fg }))
                                        .child(name),
                                )
                                .when(!narrow && !detail.is_empty(), |s| {
                                    s.child(
                                        div()
                                            .max_w(px(100.))
                                            .truncate()
                                            .text_xs()
                                            .text_color(rgb(muted))
                                            .child(detail),
                                    )
                                })
                                .tooltip(move |_, cx| {
                                    cx.new(|_| titlebar::Hint(hint.clone(), surface, fg)).into()
                                })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |d, _, w, cx| {
                                        cx.stop_propagation();
                                        d.edit_preferences(Edit::Select(i), w, cx);
                                    }),
                                ),
                        ),
                );
            }
            let mut add = hrow().gap_1().flex_wrap();
            add = add
                .child(
                    button("＋ Current session", Edit::Current, true)
                        .px_1()
                        .text_xs(),
                )
                .child(button("Save and new", Edit::New, false).px_1().text_xs());
            side = side.child(list).child(add);
        } else {
            for (page, name) in PAGES {
                if !cfg!(feature = "workflows") && matches!(page, Ai | Security | Automation) {
                    continue;
                }
                side = side.child(button(name, Edit::Page(page), self.page == page).py_2());
            }
        }
        let mut body = div()
            .id("preference-body")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .bg(rgb(surface))
            .px_4()
            .py_2();
        for item in self.rows() {
            let mut r = hrow().flex_wrap().py(px(6.)).min_h(px(34.));
            let title = label(&item.label);
            if !title.is_empty() && !matches!(item.control, Control::Heading | Control::Note) {
                r = r.child(
                    div()
                        .w(px(if narrow { 106. } else { 178. }))
                        .child(title.clone()),
                );
            }
            match item.control {
                Control::Heading => {
                    r = r
                        .mt_2()
                        .border_b_1()
                        .border_color(rgb(line))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(accent))
                        .child(title)
                }
                Control::Note => r = r.text_xs().text_color(rgb(muted)).child(title),
                Control::Input(key, _) => {
                    let Some((_, f)) = self.fields.iter().find(|(path, _)| path == &key) else {
                        continue;
                    };
                    if (key.starts_with("/theme/")
                        || key.ends_with("/foreground")
                        || key.ends_with("/background"))
                        && let Some(v) = color(&f.read(cx).text)
                    {
                        r = r.child(
                            div()
                                .size(px(20.))
                                .rounded_md()
                                .bg(rgb(v))
                                .border_1()
                                .border_color(rgb(line)),
                        );
                    }
                    r = r.child(editor(f));
                }
                Control::Toggle(key) => {
                    let on = self.data.pointer(&key) == Some(&Value::Bool(true));
                    r = r.child(div().flex_1()).child(
                        button(if on { "✓ On" } else { "Off" }, Edit::Toggle(key), on)
                            .bg(rgb(if on { tint } else { bg })),
                    );
                }
                Control::Buttons(items) => {
                    for (name, action, on) in items {
                        #[cfg(feature = "workflows")]
                        let on = if matches!(action, Edit::Service(services::Action::AutoUnlock)) {
                            _ui.master.enabled() == Some(true)
                        } else {
                            on
                        };
                        let mut button =
                            button(&name, action, on).bg(rgb(if on { tint } else { bg }));
                        if on {
                            button = button.font_weight(FontWeight::SEMIBOLD);
                        }
                        r = r.child(button);
                    }
                }
                #[cfg(feature = "workflows")]
                Control::Password => {
                    r = match &self.password {
                        Password::Hidden => {
                            r.child(button("View saved password", Edit::ViewPassword, true))
                        }
                        Password::Checking { .. } | Password::WaitingForFocus { .. } => {
                            let status =
                                if matches!(self.password, Password::WaitingForFocus { .. }) {
                                    "Verified. Return to this window to view."
                                } else {
                                    "Verifying…"
                                };
                            r.child(label(status)).child(button(
                                "Cancel",
                                Edit::HidePassword,
                                false,
                            ))
                        }
                        Password::Master(source, f) => {
                            let title = match source {
                                auraterm_native::ssh::PasswordSource::Native => "Master password",
                                auraterm_native::ssh::PasswordSource::Legacy => {
                                    "Legacy master password"
                                }
                            };
                            r.child(label(title))
                                .child(editor(f).min_w(px(110.)))
                                .child(button("Verify", Edit::ViewPassword, true))
                                .child(button("Cancel", Edit::HidePassword, false))
                        }
                        Password::Visible { value, .. } => r
                            .child(
                                div()
                                    .id("revealed-password")
                                    .flex_1()
                                    .min_w(px(110.))
                                    .overflow_x_scroll()
                                    .whitespace_nowrap()
                                    .font_family(crate::pane::FONT)
                                    .text_color(rgb(accent))
                                    .child(value.to_string()),
                            )
                            .child(button("Hide", Edit::HidePassword, true))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(muted))
                                    .child(label("Hides after 15 seconds")),
                            ),
                    };
                }
                Control::Preview => {
                    let col = |k: &str| {
                        rgb(color(&self.text(&format!("/theme/{k}"), cx)).unwrap_or(0xaaaaaa))
                    };
                    r = r
                        .w_full()
                        .bg(col("background"))
                        .p_3()
                        .rounded_md()
                        .font_family(crate::pane::FONT)
                        .child(div().text_color(col("green")).child("user@auraterm"))
                        .child(div().text_color(col("blue")).child("~/workspace"))
                        .child(div().text_color(col("foreground")).child("$ git status"))
                        .child(div().text_color(col("yellow")).child("modified:"))
                        .child(div().text_color(col("cyan")).child("src/main.rs"));
                }
            }
            body = body.child(r);
        }
        let mut footer = hrow()
            .px_4()
            .h(px(56.))
            .border_t_1()
            .border_color(rgb(line));
        if books && narrow {
            footer = footer
                .child(button("Import", Edit::Import, false))
                .child(button("Export", Edit::Export, false));
        }
        footer = footer
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(rgb(muted))
                    .child(if self.busy {
                        label("Updating…")
                    } else {
                        lang.status(&self.message)
                    }),
            )
            .child(button("Cancel", Edit::Close, false))
            .child(
                button("Save", Edit::Save, true)
                    .bg(rgb(accent))
                    .text_color(rgb(primary))
                    .px_5(),
            );
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000088))
            .child(
                div()
                    .id("preferences-dialog")
                    .occlude()
                    .track_focus(&self.focus)
                    .w(width)
                    .h(height)
                    .flex()
                    .flex_col()
                    .rounded(px(14.))
                    .shadow_lg()
                    .overflow_hidden()
                    .border_1()
                    .border_color(rgb(line))
                    .bg(rgb(bg))
                    .text_color(rgb(fg))
                    .text_size(px(13.))
                    .child(top)
                    .child(div().flex().flex_1().min_h_0().child(side).child(body))
                    .child(footer),
            )
    }
}
