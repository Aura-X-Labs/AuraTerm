//! Native AppKit menu bar. Actions carry the command they display, so filtering
//! a menu for a build or a window cannot redirect clicks to a different row.
use super::*;
use gpui::{KeyBinding, Menu, MenuItem, OsAction, SystemMenuType};
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSEventType};
use objc2_foundation::NSString;

gpui::actions!(
    auraterm,
    [
        Quit, Hide, HideOthers, ShowAll, Minimize, Zoom, FullScreen, Manual, Shortcuts, About
    ]
);

#[derive(Clone, PartialEq, gpui::Action)]
#[action(no_json)]
pub(crate) enum Clipboard {
    Copy,
    Paste,
}

#[derive(Clone, PartialEq, gpui::Action)]
#[action(no_json)]
struct SystemCommand(Cmd);

// Keep the command palette, compact menus, help and native equivalents in sync.
const COMMAND_KEYS: &[(Cmd, &str, &str)] = &[
    (Cmd::Settings, "cmd-,", "⌘ ,"),
    (Cmd::NewSession, "cmd-n", "⌘ N"),
    (Cmd::Find, "cmd-f", "⌘ F"),
    (Cmd::Palette, "cmd-shift-p", "⌘ ⇧ P"),
    (Cmd::Act(Action::Add), "cmd-t", "⌘ T"),
    (Cmd::Act(Action::Close), "cmd-w", "⌘ W"),
];

pub(super) fn shortcut_hint(cmd: Cmd) -> Option<&'static str> {
    match cmd {
        Cmd::CopySelection => Some("⌘ C"),
        Cmd::PasteClipboard => Some("⌘ V"),
        _ => COMMAND_KEYS.iter().find(|k| k.0 == cmd).map(|k| k.2),
    }
}

pub(crate) fn bind_actions(cx: &mut App, local: bool) {
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &Manual, cx| cx.open_url(USER_MANUAL_URL));
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("cmd-alt-h", HideOthers, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("ctrl-cmd-f", FullScreen, None),
        KeyBinding::new("cmd-c", Clipboard::Copy, None),
        KeyBinding::new("cmd-v", Clipboard::Paste, None),
    ]);
    for &(cmd, keys, _) in COMMAND_KEYS {
        if (!local && cmd != Cmd::Act(Action::Close))
            || (MAC_SANDBOX && cmd == Cmd::Act(Action::Add))
        {
            continue;
        }
        cx.bind_keys([KeyBinding::new(keys, SystemCommand(cmd), None)]);
    }
    // Only match terminal shortcuts in the terminal. Fields own their Ctrl keys
    // and F3 must still reach terminal programs outside an active search.
    if local {
        let terminal_keys = [
            (Cmd::Save, "ctrl-shift-s"),
            (Cmd::Reconnect, "ctrl-shift-r"),
            (Cmd::Disconnect, "ctrl-shift-x"),
            (Cmd::Broadcast, "ctrl-shift-b"),
            (Cmd::Split(Edge::Right), "ctrl-shift-e"),
            (Cmd::Split(Edge::Bottom), "ctrl-shift-o"),
            (Cmd::Act(Action::Four), "ctrl-shift-d"),
        ];
        cx.bind_keys(
            terminal_keys
                .map(|(cmd, keys)| KeyBinding::new(keys, SystemCommand(cmd), Some("Terminal"))),
        );
    }
}

fn system_menu(page: Page, lang: Language, local: bool) -> Menu {
    let mut items = Vec::new();
    #[cfg(feature = "workflows")]
    let entries = if page.is_hub() {
        page.items(local)
    } else {
        page.bar_items(local)
    };
    #[cfg(not(feature = "workflows"))]
    let entries = page.bar_items(local);
    for entry in entries {
        let label = lang.tr(&entry.label);
        let item = match entry.cmd {
            Cmd::Menu(child) => MenuItem::submenu(system_menu(child, lang, local)),
            Cmd::CopySelection => {
                MenuItem::os_action(label.to_owned(), Clipboard::Copy, OsAction::Copy)
            }
            Cmd::PasteClipboard => {
                MenuItem::os_action(label.to_owned(), Clipboard::Paste, OsAction::Paste)
            }
            Cmd::About => continue, // Already in the application menu.
            Cmd::Manual => MenuItem::action(label.to_owned(), Manual),
            Cmd::Shortcuts => MenuItem::action(label.to_owned(), Shortcuts),
            #[cfg(feature = "workflows")]
            Cmd::Run(
                _,
                tools::Tool(_, "apikey" | "ai_clear_api_key" | "ai_test_connection", _),
            ) => continue,
            #[cfg(feature = "workflows")]
            Cmd::Run(_, tools::Tool(_, "model", _)) => MenuItem::action(
                format!("{}…", lang.tr("AI settings")),
                SystemCommand(Cmd::AiSettings),
            ),
            cmd => {
                let dialog = entry.hint == "…"
                    || matches!(
                        cmd,
                        Cmd::NewSession
                            | Cmd::Ssh
                            | Cmd::Find
                            | Cmd::ManageBookmarks
                            | Cmd::Title
                            | Cmd::Bookmark
                            | Cmd::Palette
                    );
                MenuItem::action(
                    format!("{label}{}", if dialog { "…" } else { "" }),
                    SystemCommand(cmd),
                )
            }
        };
        if entry.divider && !items.is_empty() {
            items.push(MenuItem::separator());
        }
        items.push(item);
    }
    Menu {
        name: lang.tr(page.title()).into(),
        items,
    }
}

fn menus(lang: Language, local: bool, services: bool) -> Vec<Menu> {
    let mut app = vec![MenuItem::action(lang.tr("About AuraTerm"), About)];
    if local {
        app.push(MenuItem::separator());
        app.push(MenuItem::action(
            format!("{}…", lang.tr("Settings")),
            SystemCommand(Cmd::Settings),
        ));
    }
    app.extend([
        MenuItem::separator(),
        MenuItem::os_submenu(lang.tr("Services"), SystemMenuType::Services),
        MenuItem::separator(),
        MenuItem::action(lang.tr("Hide AuraTerm"), Hide),
        MenuItem::action(lang.tr("Hide Others"), HideOthers),
        MenuItem::action(lang.tr("Show All"), ShowAll),
        MenuItem::separator(),
        MenuItem::action(lang.tr("Quit AuraTerm"), Quit),
    ]);
    let mut menus = vec![Menu {
        name: "AuraTerm".into(),
        items: app,
    }];
    for page in [
        Page::File,
        Page::Edit,
        Page::View,
        Page::Session,
        Page::Bookmarks,
    ] {
        let menu = system_menu(page, lang, local);
        if !menu.items.is_empty() {
            menus.push(menu);
        }
    }
    #[cfg(feature = "workflows")]
    if services && local {
        menus.push(system_menu(Page::Tools, lang, local));
        menus.push(system_menu(Page::Cloud, lang, local));
    }
    #[cfg(not(feature = "workflows"))]
    let _ = services;
    menus.push(Menu {
        name: lang.tr("Window").into(),
        items: vec![
            MenuItem::action(lang.tr("Minimize"), Minimize),
            MenuItem::action(lang.tr("Zoom"), Zoom),
            MenuItem::separator(),
            MenuItem::action(lang.tr("Toggle Full Screen"), FullScreen),
        ],
    });
    menus.push(system_menu(Page::Help, lang, local));
    menus
}

fn application() -> objc2::rc::Retained<NSApplication> {
    NSApplication::sharedApplication(MainThreadMarker::new().expect("AppKit main thread"))
}

pub(crate) fn install_system_menu(lang: Language, local: bool, cx: &App) {
    #[cfg(feature = "workflows")]
    let services = auraterm_native::workflows::current().is_some();
    #[cfg(not(feature = "workflows"))]
    let services = false;
    cx.set_menus(menus(lang, local, services));

    // GPUI only recognizes the English "Window" title. Tell AppKit explicitly
    // which localized menus host the window list and Help search after a rebuild.
    let app = application();
    // SAFETY: GPUI just installed these menus on the main thread. AppKit retains
    // the submenus and we use only items from the current main menu.
    unsafe {
        if let Some(main) = app.mainMenu() {
            let submenu = |name| {
                main.itemWithTitle(&NSString::from_str(lang.tr(name)))?
                    .submenu()
            };
            app.setWindowsMenu(submenu("Window").as_deref());
            app.setHelpMenu(submenu("Help").as_deref());
        }
    }
}

impl Desktop {
    fn system_commands_enabled(&self) -> bool {
        #[cfg(feature = "ssh")]
        if self.ui.ssh_dialog.is_some() || self.ui.tools_modal() {
            return false;
        }
        self.ui.preferences.is_none()
            && self.ui.picker.is_none()
            && self.ui.input.dialog.is_none()
            && self.ui.form.is_none()
    }

    pub(in crate::workspace_ui) fn with_system_menu(
        &self,
        root: gpui::Div,
        cx: &Context<Self>,
    ) -> gpui::Div {
        let root = root
            .on_action(|_: &Minimize, w, _| w.minimize_window())
            .on_action(|_: &Zoom, w, _| w.zoom_window())
            .on_action(|_: &FullScreen, w, _| w.toggle_fullscreen())
            .on_action(cx.listener(|d, _: &About, w, cx| d.show_help(false, w, cx)))
            .on_action(cx.listener(|d, _: &Shortcuts, w, cx| d.show_help(true, w, cx)));
        if !self.system_commands_enabled() {
            return root;
        }
        root.on_action(cx.listener(|d, action: &SystemCommand, w, cx| {
            // A held shortcut must not close or open a succession of sessions.
            // SAFETY: isARepeat is valid for keyboard events only.
            let repeated = application()
                .currentEvent()
                .is_some_and(|e| unsafe { e.r#type() == NSEventType::KeyDown && e.isARepeat() });
            if !repeated && d.system_commands_enabled() {
                d.command(action.0, w, cx);
            }
        }))
    }
}

#[cfg(feature = "workflows")]
pub(in crate::workspace_ui) fn native_menus_match(lang: Language) -> bool {
    use objc2_foundation::{NSBundle, ns_string};

    let app = application();
    // SAFETY: this smoke step runs on the main thread after menu installation.
    unsafe {
        NSBundle::mainBundle()
            .objectForInfoDictionaryKey(ns_string!("CFBundleName"))
            .and_then(|name| name.downcast::<NSString>().ok())
            .is_some_and(|name| name.to_string() == "AuraTerm")
            && app
                .mainMenu()
                .and_then(|m| m.itemAtIndex(0))
                .is_some_and(|item| item.title().to_string() == "AuraTerm")
            && app
                .helpMenu()
                .is_some_and(|m| m.title().to_string() == lang.tr("Help"))
            && app
                .windowsMenu()
                .is_some_and(|m| m.title().to_string() == lang.tr("Window"))
    }
}

#[cfg(feature = "workflows")]
pub(in crate::workspace_ui) fn smoke_sync_status(
    lang: Language,
    w: &mut Window,
    cx: &mut App,
) -> bool {
    use gpui::OwnedMenuItem;
    if !native_menus_match(lang) {
        return false;
    }
    let menus = cx.get_menus().unwrap_or_default();
    let Some(cloud) = menus.iter().find(|m| m.name.as_ref() == lang.tr("Cloud")) else {
        return false;
    };
    let Some(sync) = cloud.items.iter().find_map(|i| match i {
        OwnedMenuItem::Submenu(m) if m.name.as_ref() == lang.tr("Sync") => Some(m),
        _ => None,
    }) else {
        return false;
    };
    for item in &sync.items {
        if let OwnedMenuItem::Action { action, .. } = item
            && matches!(
                action.as_any().downcast_ref::<SystemCommand>(),
                Some(SystemCommand(Cmd::Run(
                    _,
                    tools::Tool(_, "get_sync_config", _)
                )))
            )
        {
            w.dispatch_action(action.boxed_clone(), cx);
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has_action(menu: &Menu, expected: impl gpui::Action) -> bool {
        menu.items.iter().any(
            |item| matches!(item, MenuItem::Action { action, .. } if action.partial_eq(&expected)),
        )
    }

    #[test]
    fn localized_help_and_window_menus_are_available_without_services() {
        for lang in [Language::English, Language::Chinese] {
            let bar = menus(lang, true, false);
            let names: Vec<&str> = bar.iter().map(|m| m.name.as_ref()).collect();
            assert_eq!(
                names,
                [
                    "AuraTerm",
                    "File",
                    "Edit",
                    "View",
                    "Session",
                    "Bookmarks",
                    "Window",
                    "Help"
                ]
                .map(|name| lang.tr(name))
            );
            let help = bar.last().unwrap();
            assert!(has_action(help, Manual));
            assert!(has_action(help, Shortcuts));
            assert!(!has_action(help, About));
            assert!(has_action(&bar[0], About));
            for command in [
                Cmd::Settings,
                Cmd::ManageBookmarks,
                Cmd::Find,
                Cmd::Act(Action::Close),
            ] {
                assert_eq!(
                    bar.iter()
                        .filter(|m| has_action(m, SystemCommand(command)))
                        .count(),
                    1
                );
            }
            assert!(has_action(&bar[2], Clipboard::Copy));
            assert!(has_action(&bar[2], Clipboard::Paste));
            assert_eq!(
                has_action(&bar[1], SystemCommand(Cmd::Act(Action::Add))),
                !MAC_SANDBOX
            );
            assert_eq!(
                has_action(&bar[1], SystemCommand(Cmd::Ssh)),
                cfg!(feature = "ssh")
            );
        }
    }

    #[test]
    fn standalone_window_has_help_but_no_workspace_creation_or_empty_menus() {
        let bar = menus(Language::English, false, true);
        assert!(bar.iter().all(|m| !m.items.is_empty()));
        assert!(has_action(bar.last().unwrap(), Manual));
        for cmd in [
            Cmd::Settings,
            Cmd::Save,
            Cmd::NewSession,
            Cmd::Act(Action::Add),
        ] {
            assert!(!bar.iter().any(|m| has_action(m, SystemCommand(cmd))));
        }
    }

    #[cfg(feature = "workflows")]
    #[test]
    fn service_menus_keep_one_ai_settings_entry_and_help_last() {
        let bar = menus(Language::Chinese, true, true);
        let names: Vec<&str> = bar.iter().map(|m| m.name.as_ref()).collect();
        assert!(names.ends_with(&["工具", "云端", "窗口", "帮助"]));
        let ai = bar
            .iter()
            .flat_map(|m| &m.items)
            .find_map(|item| match item {
                MenuItem::Submenu(m) if m.name.as_ref() == Language::Chinese.tr("AI") => Some(m),
                _ => None,
            })
            .unwrap();
        assert!(has_action(ai, SystemCommand(Cmd::AiSettings)));
        assert!(has_action(
            ai,
            SystemCommand(Cmd::Run(3, tools::GROUPS[3].1[4]))
        ));
        assert_eq!(ai.items.len(), tools::GROUPS[3].1.len() - 3);
    }
}
