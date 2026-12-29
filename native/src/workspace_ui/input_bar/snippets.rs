use regex::{Captures, Regex};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, sync::LazyLock};

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Button {
    pub id: String,
    pub label: String,
    pub command: String,
    pub toolbar: Option<String>,
    pub group: Option<String>,
    pub hosts: Vec<String>,
    pub session_groups: Vec<String>,
    pub send_mode: Option<String>,
}

fn name_or<'a>(value: &'a Option<String>, fallback: &'a str) -> &'a str {
    value
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback)
}

// The legacy format has one wildcard. All other characters are literal.
fn matches(value: &str, patterns: &[String]) -> bool {
    if patterns.is_empty() {
        return true;
    }
    if value.is_empty() {
        return false;
    }
    let value = value.to_lowercase();
    patterns.iter().any(|pattern| {
        let pattern = pattern.trim().to_lowercase();
        let mut parts = pattern.split('*');
        let Some(mut rest) = value.strip_prefix(parts.next().unwrap()) else {
            return false;
        };
        let Some(last) = parts.next_back() else {
            return rest.is_empty();
        };
        let Some(mid) = rest.strip_suffix(last) else {
            return false;
        };
        rest = mid;
        for part in parts {
            let Some((_, next)) = rest.split_once(part) else {
                return false;
            };
            rest = next;
        }
        true
    })
}

static VARIABLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\{\{\s*([a-zA-Z0-9_.-]+)\s*\}\}").unwrap());
static CONTROL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i:\\x[0-9a-f]{2}|\\u[0-9a-f]{4})|\\[eEnrt\\]|\^[@-_]").unwrap()
});

fn decode(text: &str) -> String {
    CONTROL
        .replace_all(text, |captures: &Captures<'_>| {
            let s = &captures[0];
            let c = match s.as_bytes()[1] {
                ch if s.starts_with('^') => (ch & 31) as char,
                b'e' | b'E' => '\x1b',
                b'n' => '\n',
                b't' => '\t',
                b'r' => '\r',
                b'\\' => '\\',
                _ => char::from_u32(u32::from_str_radix(&s[2..], 16).unwrap())
                    .unwrap_or(char::REPLACEMENT_CHARACTER),
            };
            c.to_string()
        })
        .into_owned()
}

impl Button {
    pub fn title(&self) -> String {
        if self.label.trim().is_empty() {
            self.command
                .chars()
                .take(20)
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect()
        } else {
            self.label.trim().to_owned()
        }
    }
    pub fn toolbar(&self) -> &str {
        name_or(&self.toolbar, "Default")
    }
    pub fn group(&self) -> &str {
        name_or(&self.group, "General")
    }
    pub fn raw(&self) -> bool {
        self.send_mode.as_deref() == Some("raw")
    }
    pub fn applies(&self, host: &str, group: &str) -> bool {
        matches(host, &self.hosts) && matches(group, &self.session_groups)
    }
    pub fn variables(&self) -> Vec<String> {
        let mut fields = Vec::new();
        for cap in VARIABLE.captures_iter(&self.command) {
            if !fields.iter().any(|v| v == &cap[1]) {
                fields.push(cap[1].to_owned());
            }
        }
        fields
    }
    pub fn expand(&self, values: &HashMap<String, String>) -> Result<String, &'static str> {
        let mut text = String::new();
        let mut start = 0;
        for cap in VARIABLE.captures_iter(&self.command) {
            let span = cap.get(0).unwrap();
            // Escape syntax belongs to the template, not to literal input.
            // Decode segments independently so a trailing '\' cannot consume
            // the first character of the next value.
            text.push_str(&decode(&self.command[start..span.start()]));
            text.push_str(values.get(&cap[1]).ok_or("Missing variable")?);
            if text.len() > 65536 {
                return Err("Command too long");
            }
            start = span.end();
        }
        text.push_str(&decode(&self.command[start..]));
        if text.len() > 65536 {
            return Err("Command too long");
        }
        Ok(text)
    }
}

pub(super) fn payload(text: &str, raw: bool) -> Option<String> {
    if raw {
        return (!text.is_empty()).then(|| text.to_owned());
    }
    if text.trim().is_empty() {
        return None;
    }
    let mut data = text.replace("\r\n", "\n").replace('\n', "\r");
    if !data.ends_with('\r') {
        data.push('\r');
    }
    Some(data)
}

#[derive(Default)]
pub(super) struct History {
    entries: Vec<String>,
    index: Option<usize>,
    draft: String,
}
impl History {
    pub fn push(&mut self, text: &str) {
        self.index = None;
        self.draft.clear();
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        self.entries.retain(|t| t != text);
        self.entries.insert(0, text.to_owned());
        self.entries.truncate(100);
    }
    pub fn navigate(&mut self, current: &str, older: bool) -> Option<String> {
        if let Some(i) = self.index
            && self.entries[i] != current
        {
            self.index = None;
        }
        self.index = match (self.index, older) {
            (None, true) if !self.entries.is_empty() => {
                self.draft = current.into();
                Some(0)
            }
            (Some(i), true) => Some((i + 1).min(self.entries.len() - 1)),
            (Some(i), false) => i.checked_sub(1),
            _ => return None,
        };
        Some(
            self.index
                .map_or_else(|| self.draft.clone(), |i| self.entries[i].clone()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_button_filters_and_variables() {
        let b:Button=serde_json::from_str(r#"{"label":"Print","command":"echo {{ name }} {{name}} {{a.b}}","hosts":["*.example.*"],"sessionGroups":["Prod*"],"sendMode":"raw"}"#).unwrap();
        assert!(b.applies("web.EXAMPLE.com", "prod/one") && b.raw());
        assert!(!b.applies("web-example.com", "Prod") && !b.applies("web.example.com", "dev"));
        assert!(!b.applies("", ""));
        assert_eq!(b.variables(), ["name", "a.b"]);
        assert_eq!(
            b.expand(&HashMap::from([
                ("name".into(), "hi".into()),
                ("a.b".into(), "ok".into())
            ]))
            .unwrap(),
            "echo hi hi ok"
        );
    }
    #[test]
    fn template_escapes_do_not_transform_variables_or_span_their_boundaries() {
        let button = Button {
            command: r"echo {{path}}\t{{path}}\n^{{key}}\{{code}}\r".into(),
            ..Button::default()
        };
        let path = r"C:\new\test\中文 目录\^C\x41";
        let expanded = button
            .expand(&HashMap::from([
                ("path".into(), path.into()),
                ("key".into(), "C".into()),
                ("code".into(), "n".into()),
            ]))
            .unwrap();
        assert_eq!(expanded, format!("echo {path}\t{path}\n^C\\n\r"));
        assert_eq!(
            payload(&expanded, false).unwrap(),
            format!("echo {path}\t{path}\r^C\\n\r")
        );
        assert_eq!(payload(&expanded, true).unwrap(), expanded);
        let multiline = "  设备\r\n\t^C\\r  ";
        let button = Button {
            command: "{{value}}".into(),
            ..Button::default()
        };
        let expanded = button
            .expand(&HashMap::from([("value".into(), multiline.into())]))
            .unwrap();
        assert_eq!(
            payload(&expanded, true).unwrap().as_bytes(),
            multiline.as_bytes()
        );
    }

    #[test]
    fn expansion_limit_also_applies_to_the_last_template_segment() {
        let button = Button {
            command: format!("{{{{x}}}}{}", "a".repeat(65536)),
            ..Button::default()
        };
        assert_eq!(
            button
                .expand(&HashMap::from([("x".into(), "b".into())]))
                .unwrap_err(),
            "Command too long"
        );
    }

    #[test]
    fn raw_and_multiline_match_terminal_input() {
        assert_eq!(payload("a\nb\r\n", false).unwrap(), "a\rb\r");
        assert_eq!(payload("hi", false).unwrap(), "hi\r");
        assert_eq!(
            payload(&decode(r"^C\e\x41\u4e2d\t\n\r\\"), true).unwrap(),
            "\x03\x1bA中\t\n\r\\"
        );
        assert!(payload("  ", false).is_none());
    }
    #[test]
    fn history_round_trip_and_limit() {
        let mut h = History::default();
        for i in 0..130 {
            h.push(&i.to_string())
        }
        h.push("129");
        assert_eq!(h.entries.len(), 100);
        assert_eq!(h.navigate("draft", true).unwrap(), "129");
        assert_eq!(h.navigate("129", true).unwrap(), "128");
        assert_eq!(h.navigate("128", false).unwrap(), "129");
        assert_eq!(h.navigate("129", false).unwrap(), "draft");
    }
}
