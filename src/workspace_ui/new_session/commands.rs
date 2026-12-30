use super::*;

pub(super) struct Command {
    name: String,
    detail: String,
    keys: String,
    icon: &'static str,
    cmd: Cmd,
}
impl Command {
    fn new(
        lang: Language,
        section: &str,
        name: &str,
        alias: &str,
        hint: &str,
        icon: &'static str,
        cmd: Cmd,
    ) -> Self {
        let detail = if hint.is_empty() {
            lang.tr(section).to_owned()
        } else {
            format!("{}  ·  {}", lang.tr(section), lang.tr(hint))
        };
        let keys = format!("{name} {} {section} {detail} {alias}", lang.tr(name)).to_lowercase();
        Self {
            name: lang.tr(name).into(),
            detail,
            keys,
            icon,
            cmd,
        }
    }
}

pub(super) fn catalog(lang: Language, _pane: &Pane) -> Vec<Command> {
    let mut list: Vec<_> = menu::workspace_commands()
        .map(|(section, name, hint, cmd)| {
            Command::new(lang, section, name, "", &hint, "prompt", cmd)
        })
        .collect();
    if !MAC_SANDBOX {
        list.insert(
            1,
            Command::new(
                lang,
                "File",
                "Local Shell",
                "terminal",
                if cfg!(target_os = "macos") {
                    "⌘ T"
                } else {
                    "Ctrl ⇧ T"
                },
                "terminal",
                Cmd::Act(Action::Add),
            ),
        );
    }
    #[cfg(feature = "workflows")]
    if auraterm_native::workflows::current().is_some() {
        add_tools(&mut list, lang, ssh_available(_pane));
    }
    list
}

#[cfg(feature = "workflows")]
fn add_tools(list: &mut Vec<Command>, lang: Language, ssh: bool) {
    use tools::Panel;
    let requires = if ssh { "" } else { "Requires SSH" };
    list.push(Command::new(
        lang,
        "Tools",
        "Tool results",
        "",
        "Ctrl ⇧ P",
        "layers",
        Cmd::Results,
    ));
    list.push(Command::new(
        lang,
        "Tools",
        "Session tools",
        "",
        "Ctrl ⇧ M",
        "tools",
        Cmd::Menu(menu::Page::Tools),
    ));
    list.push(Command::new(
        lang,
        "Cloud",
        "Cloud status",
        "",
        "",
        "cloud",
        Cmd::Menu(menu::Page::Cloud),
    ));
    list.push(Command::new(
        lang,
        "AI",
        "AI assistant",
        "chat 对话",
        "",
        "ai",
        Cmd::Panel(Panel::Ai),
    ));
    list.push(Command::new(
        lang,
        "AI",
        "AI settings",
        "model api key 模型 密钥 测试连接",
        "",
        "settings",
        Cmd::AiSettings,
    ));
    for (i, (section, group)) in tools::GROUPS.iter().enumerate() {
        for &tool in *group {
            let (name, alias, hint, cmd) = match tool.1 {
                "model" | "apikey" | "ai_clear_api_key" | "ai_test_connection" => continue,
                "assist_status" => (
                    "Remote assistance",
                    "Live Share guests approvals 访客审批 远程协助",
                    "",
                    Cmd::Panel(Panel::Assist),
                ),
                "ls" => (
                    "Remote files",
                    "sftp ls 文件管理",
                    requires,
                    Cmd::Panel(Panel::Files),
                ),
                "tunnels" => (
                    "SSH tunnels",
                    "forwarding 端口转发",
                    requires,
                    Cmd::Panel(Panel::Tunnels),
                ),
                "put" | "get" => (tool.0, "sftp scp", requires, Cmd::Run(i, tool)),
                "arm" | "disarm" | "send" => (tool.0, "zmodem", "", Cmd::Run(i, tool)),
                _ => (
                    tool.0,
                    tool.1,
                    if i < 2 { requires } else { "" },
                    Cmd::Run(i, tool),
                ),
            };
            let icon = [
                "folder", "connect", "log", "ai", "user", "sync", "screen", "antenna",
            ][i];
            list.push(Command::new(lang, section, name, alias, hint, icon, cmd));
        }
    }
}

pub(super) fn filter(list: &[Command], query: &str, lang: Language) -> Results {
    let q = query.to_lowercase();
    let mut matches = list
        .iter()
        .filter(|c| q.split_whitespace().all(|s| c.keys.contains(s)))
        .collect::<Vec<_>>();
    if !q.is_empty() {
        matches.sort_by_key(|c| {
            let name = c.name.to_lowercase();
            (name != q, !name.starts_with(&q), !name.contains(&q))
        })
    }
    Results {
        rows: matches
            .into_iter()
            .map(|c| Row {
                name: c.name.clone(),
                detail: c.detail.clone(),
                icon: c.icon,
                action: Pick::Command(c.cmd),
            })
            .collect(),
        error: Some(lang.tr("No matching commands").into()),
        ..Default::default()
    }
}

#[cfg(all(test, feature = "workflows"))]
mod tests {
    use super::*;
    #[test]
    fn chinese_english_and_protocol_queries_use_registered_commands() {
        let lang = Language::Chinese;
        let mut list = Vec::new();
        add_tools(&mut list, lang, true);
        for query in ["SFTP", "远程文件", "files 远程"] {
            assert!(matches!(
                filter(&list, query, lang).rows[0].action,
                Pick::Command(Cmd::Panel(tools::Panel::Files))
            ));
        }
        assert!(matches!(
            filter(&list, "端口转发", lang).rows[0].action,
            Pick::Command(Cmd::Panel(tools::Panel::Tunnels))
        ));
        assert!(filter(&list, "not-a-command", lang).rows.is_empty());
        for query in ["Live Share", "访客审批"] {
            assert!(matches!(
                filter(&list, query, lang).rows[0].action,
                Pick::Command(Cmd::Panel(tools::Panel::Assist))
            ));
        }
    }
}
