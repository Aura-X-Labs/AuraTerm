use super::*;
use services::settings::{OutputRule, Settings};

pub fn host(session: &Value) -> &str {
    ["sshConfig", "telnetConfig", "serialConfig"]
        .iter()
        .find_map(|k| session[*k]["host"].as_str())
        .unwrap_or("localhost")
}
struct CompiledRule {
    source: OutputRule,
    regex: regex::Regex,
    hosts: Vec<regex::Regex>,
}

impl CompiledRule {
    fn new(source: OutputRule) -> Option<Self> {
        if !source.enabled || source.pattern.is_empty() {
            return None;
        }
        let regex = compile(&source).ok()?;
        let hosts = source
            .hosts
            .iter()
            .filter_map(|s| {
                let literal = regex::escape(s).replace(r"\*", ".*");
                regex::Regex::new(&format!("(?i)^{literal}$")).ok()
            })
            .collect();
        Some(Self {
            source,
            regex,
            hosts,
        })
    }

    fn applies(&self, hostname: &str) -> bool {
        self.source.scope == "global"
            || self.source.scope == "hosts" && self.hosts.iter().any(|r| r.is_match(hostname))
    }
}

/// Compiled once per settings revision. Each stream owns its own decoder,
/// partial match and cooldown, even when several streams use the same rule.
#[derive(Clone, Default)]
pub struct PanePreferences {
    rules: Vec<Arc<CompiledRule>>,
    pub auto_share: bool,
}

// Imported rules can share an id or even be identical. Match the full rule
// and pop prior instances in their original order, once per occurrence.
fn by_rule<'a, T>(
    entries: impl DoubleEndedIterator<Item = (&'a OutputRule, T)>,
) -> HashMap<&'a OutputRule, Vec<T>> {
    let mut prior: HashMap<_, Vec<T>> = HashMap::new();
    for (rule, value) in entries.rev() {
        prior.entry(rule).or_default().push(value);
    }
    prior
}

impl PanePreferences {
    fn update(&mut self, settings: Settings) {
        self.auto_share = settings.auto_share_to_cloud;
        let mut old = by_rule(self.rules.iter().map(|r| (&r.source, r)));
        self.rules = settings
            .output_rules
            .into_iter()
            .filter_map(|rule| {
                old.get_mut(&rule)
                    .and_then(Vec::pop)
                    .cloned()
                    .or_else(|| CompiledRule::new(rule).map(Arc::new))
            })
            .collect();
    }
}

impl Workflows {
    pub fn pane_preferences(&self) -> Result<PanePreferences, String> {
        let settings = services::settings::get_settings(self.app.clone())?;
        let mut prefs = self.pane_preferences.lock_recover();
        prefs.update(settings);
        Ok(prefs.clone())
    }
}

fn compile(r: &OutputRule) -> Result<regex::Regex, regex::Error> {
    let p = if r.is_regex {
        r.pattern.clone()
    } else {
        regex::escape(&r.pattern)
    };
    regex::RegexBuilder::new(&p)
        .case_insensitive(!r.case_sensitive)
        .size_limit(512 * 1024)
        .build()
}

#[derive(Clone)]
pub struct Highlight {
    pub regex: regex::Regex,
    pub fg: Option<u32>,
    pub bg: Option<u32>,
}
pub(super) struct Trigger {
    matcher: Output,
    rule: Arc<CompiledRule>,
}

impl Stream {
    pub fn configure_rules(&self, record: &Value, prefs: &PanePreferences) -> Vec<Highlight> {
        let session = &record["session"];
        let hostname = host(session);
        let mut patterns = vec![];
        let mut triggers = vec![];
        let guest = matches!(session["protocol"].as_str(), Some("assist" | "relay"));
        for rule in prefs.rules.iter().filter(|r| !guest && r.applies(hostname)) {
            let r = &rule.source;
            let color = |s: &Option<String>| {
                s.as_ref()
                    .and_then(|s| u32::from_str_radix(s.trim_start_matches('#'), 16).ok())
            };
            let fg = color(&r.foreground);
            let bg = color(&r.background);
            if fg.is_some() || bg.is_some() {
                patterns.push(Highlight {
                    regex: rule.regex.clone(),
                    fg,
                    bg,
                });
            }
            let reply = r
                .auto_response
                .as_ref()
                .filter(|s| !s.is_empty())
                .map(|s| s.replace("\\r", "\r").replace("\\n", "\n"));
            if r.bell || r.notify || reply.is_some() {
                triggers.push(Trigger {
                    matcher: Output {
                        rule: Some(rule.regex.clone()),
                        cooldown: Duration::from_millis(r.cooldown_ms.max(500)),
                        reply,
                        ..Default::default()
                    },
                    rule: rule.clone(),
                });
            }
        }
        let mut out = self.output.lock_recover();
        if out.host == hostname && out.protocol == session["protocol"].as_str().unwrap_or_default()
        {
            let mut old = by_rule(
                out.triggers
                    .iter_mut()
                    .map(|t| (&t.rule.source, &mut t.matcher)),
            );
            for next in &mut triggers {
                if let Some(prev) = old.get_mut(&next.rule.source).and_then(Vec::pop) {
                    next.matcher = std::mem::take(prev);
                }
            }
        }
        out.triggers = triggers;
        out.label = record["title"].as_str().unwrap_or(&self.id).to_owned();
        out.host = host(session).to_owned();
        out.user = session["sshConfig"]["user"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        out.protocol = session["protocol"].as_str().unwrap_or_default().to_owned();
        patterns
    }
    pub(super) fn run_triggers(&self, output: &mut Output, bytes: &[u8], router: &Router) {
        for trigger in &mut output.triggers {
            if trigger.matcher.check(bytes).is_some() {
                let rule = &trigger.rule.source;
                let name = if rule.name.is_empty() {
                    &rule.pattern
                } else {
                    &rule.name
                };
                router.notify(
                    "rule-match",
                    json!({"id":self.id,"text":name,"bell":rule.bell,"notify":rule.notify}),
                );
                if let Some(text) = &trigger.matcher.reply
                    && let Err(e) = self.write(text.as_bytes())
                {
                    router.notify("reply-error", json!(e));
                }
            }
        }
    }
}

pub(super) fn filename(out: &Output, template: &str) -> String {
    let timestamp = chrono::Local::now().format("%Y%m%d_%H%M%S_%3f").to_string();
    let name = template
        .replace("{session}", &out.label)
        .replace("{host}", &out.host)
        .replace("{user}", &out.user)
        .replace("{protocol}", &out.protocol)
        .replace("{timestamp}", &timestamp);
    let mut name: String = name
        .chars()
        .take(150)
        .map(|c| {
            if c.is_control() || "/\\:*?\"<>|".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    if name.trim_matches([' ', '.']).is_empty() {
        name = timestamp;
    }
    if !name.ends_with(".log") {
        name.push_str(".log");
    }
    name
}

impl Workflows {
    pub fn auto_share(&self, id: &str, record: &Value) {
        let protocol = match record["session"]["protocol"].as_str() {
            Some("ssh") => SessionProtocol::Ssh,
            Some("local") => SessionProtocol::Local,
            Some("telnet") => SessionProtocol::Telnet,
            Some("serial" | "tcp" | "raw-tcp" | "rfc2217") => SessionProtocol::Serial,
            _ => return,
        };
        let Ok(stream) = self.stream(id) else { return };
        stream.identify(protocol);
        let data = json!({"local_session_id":id,"protocol":protocol,"label":record["title"],"tx_policy":"read_only"});
        let app = self.app.clone();
        let id = id.to_owned();
        let router = self.router.clone();
        services::runtime().spawn(async move {
            let result = app.invoke("cloud_bridge_share_session", data).await;
            if router.get(&id).is_err() {
                let _ = services::cloud_bridge::cloud_bridge_stop_share(app.state(), id).await;
            } else {
                router.notify("Auto share", result.unwrap_or_else(Value::String));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_rules_keep_independent_cooldowns_and_partial_matches_across_refreshes() {
        let dir = tempfile::tempdir().unwrap();
        let flow = Workflows::new(dir.path().to_owned());
        let broker = Arc::new(PtyBroker::new(
            Box::new(auraterm_session_core::pty_broker::ScriptedTerminalAdapter::new()),
            Arc::new(TerminalEventHub::new()),
        ));
        let stream = |id: &str| {
            let ticket = broker.begin_open(id);
            flow.register(id, &broker, Arc::new(PtyLease::from_ticket(id, &ticket)))
        };
        let first = stream("first");
        let second = stream("second");
        let record = json!({"session":{"protocol":"ssh","sshConfig":{"host":"db.example"}}});
        let mut settings = Settings {
            output_rules: serde_json::from_value(json!([
                {"id":"r","name":"demo","pattern":"sample","notify":true,"cooldownMs":60000},
                {"id":"h","name":"color","pattern":"bar","foreground":"#eeeeee"}
            ]))
            .unwrap(),
            ..Default::default()
        };
        services::settings::save_settings(flow.app.clone(), settings.clone()).unwrap();
        let before = flow.pane_preferences().unwrap();
        assert_eq!(first.configure_rules(&record, &before).len(), 1);
        second.configure_rules(&record, &before);
        let hits = || {
            flow.drain()
                .into_iter()
                .filter(|(key, _)| key == "rule-match")
                .map(|(_, v)| v["id"].clone())
                .collect::<Vec<_>>()
        };
        first.observe(b"sample");
        second.observe(b"sam");
        assert_eq!(hits(), [json!("first")]);

        settings.output_rules[1].pattern = "other".into();
        services::settings::save_settings(flow.app.clone(), settings.clone()).unwrap();
        let after = flow.pane_preferences().unwrap();
        assert!(Arc::ptr_eq(&before.rules[0], &after.rules[0]));
        assert!(!Arc::ptr_eq(&before.rules[1], &after.rules[1]));
        first.configure_rules(&record, &after);
        second.configure_rules(&record, &after);
        first.observe(b"sample");
        second.observe(b"ple");
        assert_eq!(hits(), [json!("second")]);

        settings.output_rules[0].pattern = "new".into();
        services::settings::save_settings(flow.app.clone(), settings).unwrap();
        let changed = flow.pane_preferences().unwrap();
        first.configure_rules(&record, &changed);
        first.observe(b"new");
        assert_eq!(hits(), [json!("first")]);
        let guest = json!({"session":{"protocol":"assist"}});
        assert!(first.configure_rules(&guest, &changed).is_empty());
        assert!(first.output.lock_recover().triggers.is_empty());
        first.observe(b"new");
        assert!(hits().is_empty());
    }

    #[test]
    fn duplicate_ids_keep_cooldowns_and_utf8_by_rule_and_occurrence() {
        let dir = tempfile::tempdir().unwrap();
        let flow = Workflows::new(dir.path().to_owned());
        let broker = Arc::new(PtyBroker::new(
            Box::new(auraterm_session_core::pty_broker::ScriptedTerminalAdapter::new()),
            Arc::new(TerminalEventHub::new()),
        ));
        let ticket = broker.begin_open("test");
        let stream = flow.register(
            "test",
            &broker,
            Arc::new(PtyLease::from_ticket("test", &ticket)),
        );
        let record = json!({"session":{"protocol":"local"}});
        let mut settings = Settings {
            output_rules: serde_json::from_value(json!([
                {"id":"dup","name":"A","pattern":"alpha","notify":true,"cooldownMs":60000},
                {"id":"dup","name":"B","pattern":"中文","notify":true,"cooldownMs":60000}
            ]))
            .unwrap(),
            ..Default::default()
        };
        let mut prefs = PanePreferences::default();
        prefs.update(settings.clone());
        stream.configure_rules(&record, &prefs);
        let (prefix, suffix) = "alpha中文alpha".as_bytes().split_at("alpha".len() + 1);
        stream.observe(prefix);
        let before = prefs.clone();
        settings.output_rules.swap(0, 1);
        settings.output_rules.push(settings.output_rules[1].clone());
        prefs.update(settings.clone());
        assert!(Arc::ptr_eq(&before.rules[0], &prefs.rules[1]));
        assert!(Arc::ptr_eq(&before.rules[1], &prefs.rules[0]));
        stream.configure_rules(&record, &prefs);

        // Only the original A is cooling down. A second refresh must not
        // exchange it with the newly added identical occurrence.
        let before = prefs.clone();
        prefs.update(settings);
        stream.configure_rules(&record, &prefs);
        for (old, new) in before.rules.iter().zip(&prefs.rules) {
            assert!(Arc::ptr_eq(old, new));
        }
        {
            let output = stream.output.lock_recover();
            assert!(output.triggers[1].matcher.last.is_some());
            assert!(output.triggers[2].matcher.last.is_none());
        }
        stream.observe(suffix);
        let hits: Vec<_> = flow
            .drain()
            .into_iter()
            .filter(|(key, _)| key == "rule-match")
            .map(|(_, value)| value["text"].clone())
            .collect();
        assert_eq!(hits, [json!("A"), json!("B"), json!("A")]);
    }

    #[test]
    fn literal_host_rule_and_safe_log_name() {
        let rule:OutputRule=serde_json::from_value(json!({"name":"r","id":"r","pattern":"a.b","scope":"hosts","hosts":["*.example"],"isRegex":false})).unwrap();
        let compiled = CompiledRule::new(rule).unwrap();
        assert!(compiled.applies("db.example"));
        assert!(!compiled.applies("dbxexample"));
        let regex = compiled.regex;
        assert!(regex.is_match("A.B"));
        assert!(!regex.is_match("axb"));
        let out = Output {
            label: "../../host".into(),
            user: "user".into(),
            ..Default::default()
        };
        assert_eq!(filename(&out, "{user}_{session}"), "user_.._.._host.log");
    }
}
