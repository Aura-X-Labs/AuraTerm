use super::*;
use services::settings::{OutputRule, Settings};

pub fn host(session: &Value) -> &str {
    ["sshConfig", "telnetConfig", "serialConfig"]
        .iter()
        .find_map(|k| session[*k]["host"].as_str())
        .unwrap_or("localhost")
}
fn applies(rule: &OutputRule, hostname: &str) -> bool {
    rule.enabled
        && !rule.pattern.is_empty()
        && (rule.scope == "global"
            || rule.scope == "hosts"
                && rule.hosts.iter().any(|s| {
                    let literal = regex::escape(s).replace(r"\*", ".*");
                    regex::Regex::new(&format!("(?i)^{literal}$"))
                        .is_ok_and(|re| re.is_match(hostname))
                }))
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
    name: String,
    bell: bool,
    notify: bool,
}

impl Stream {
    pub fn configure_rules(&self, record: &Value, settings: &Settings) -> Vec<Highlight> {
        let session = &record["session"];
        let mut patterns = vec![];
        let mut triggers = vec![];
        if !matches!(session["protocol"].as_str(), Some("assist" | "relay")) {
            for r in &settings.output_rules {
                if !applies(r, host(session)) {
                    continue;
                }
                let Ok(regex) = compile(r) else { continue };
                let color = |s: &Option<String>| {
                    s.as_ref()
                        .and_then(|s| u32::from_str_radix(s.trim_start_matches('#'), 16).ok())
                };
                let fg = color(&r.foreground);
                let bg = color(&r.background);
                if fg.is_some() || bg.is_some() {
                    patterns.push(Highlight {
                        regex: regex.clone(),
                        fg,
                        bg,
                    });
                }
                let reply = r
                    .auto_response
                    .clone()
                    .filter(|s| !s.is_empty())
                    .map(|s| s.replace("\\r", "\r").replace("\\n", "\n"));
                if r.bell || r.notify || reply.is_some() {
                    triggers.push(Trigger {
                        matcher: Output {
                            rule: Some(regex),
                            cooldown: Duration::from_millis(r.cooldown_ms.max(500)),
                            reply,
                            ..Default::default()
                        },
                        name: if r.name.is_empty() {
                            r.pattern.clone()
                        } else {
                            r.name.clone()
                        },
                        bell: r.bell,
                        notify: r.notify,
                    });
                }
            }
        }
        let mut out = self.output.lock().unwrap();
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
                router.notify("rule-match",json!({"id":self.id,"text":trigger.name,"bell":trigger.bell,"notify":trigger.notify}));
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
    fn literal_host_rule_and_safe_log_name() {
        let rule:OutputRule=serde_json::from_value(json!({"name":"r","id":"r","pattern":"a.b","scope":"hosts","hosts":["*.example"],"isRegex":false})).unwrap();
        assert!(applies(&rule, "db.example"));
        assert!(!applies(&rule, "dbxexample"));
        let regex = compile(&rule).unwrap();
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
