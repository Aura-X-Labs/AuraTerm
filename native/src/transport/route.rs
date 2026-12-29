//! Public SSH connection metadata only. Credentials live in the running transport.
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Auth {
    #[default]
    Password,
    Agent,
    Key,
    #[serde(rename = "key+password")]
    KeyPassword,
    #[serde(alias = "none", alias = "keyboard-interactive")]
    Mfa,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Host {
    pub host: String,
    #[serde(default = "ssh_port")]
    pub port: u16,
    pub user: String,
    #[serde(default)]
    pub auth_type: Auth,
    #[serde(default)]
    pub host_fingerprint: String,
}
fn ssh_port() -> u16 {
    22
}

pub fn valid_pin(pin: &str) -> bool {
    pin.strip_prefix("SHA256:").is_some_and(|s| {
        s.len() == 43
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'+' || c == b'/')
    })
}

impl Host {
    pub fn label(&self) -> String {
        format!("{}@{}:{}", self.user, self.host, self.port)
    }
    pub fn parse(args: &[&str]) -> Result<Self, String> {
        let [host, port, user, tail @ ..] = args else {
            return Err(
                "Expected HOST PORT USER [SHA256:PIN] [password|key|key+password|mfa|agent]".into(),
            );
        };
        let (pin, tail) = match tail {
            [pin, rest @ ..] if valid_pin(pin) => (*pin, rest),
            _ => ("", tail),
        };
        let auth_type = match tail {
            [] if !pin.is_empty() => Auth::Key, // original pinned-key command
            [] | ["password"] => Auth::Password,
            ["mfa"] => Auth::Mfa,
            ["agent"] => Auth::Agent,
            ["key"] => Auth::Key,
            ["key+password"] => Auth::KeyPassword,
            _ => {
                return Err(
                    "Invalid SSH fingerprint or method. Enter secrets only when prompted.".into(),
                );
            }
        };
        Ok(Self {
            host: host.to_string(),
            port: port
                .parse()
                .ok()
                .filter(|p| *p != 0)
                .ok_or("Invalid SSH port")?,
            user: user.to_string(),
            auth_type,
            host_fingerprint: pin.into(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Route {
    #[serde(flatten)]
    pub target: Host,
    #[serde(default)]
    pub jump_hosts: Vec<Host>,
    #[serde(default)]
    pub auto_reconnect: bool,
}

impl Route {
    pub fn hosts(&self) -> impl Iterator<Item = &Host> {
        self.jump_hosts.iter().chain(std::iter::once(&self.target))
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.jump_hosts.len() > 8 {
            return Err("At most 8 jump hosts".into());
        }
        for node in self.hosts() {
            if node.port == 0
                || [&node.host, &node.user]
                    .iter()
                    .any(|v| v.trim().is_empty() || v.chars().any(char::is_control))
            {
                return Err("Invalid SSH host, port or user".into());
            }
            if !node.host_fingerprint.is_empty() && !valid_pin(&node.host_fingerprint) {
                return Err("Invalid SSH host fingerprint".into());
            }
        }
        Ok(())
    }
    pub fn parse(args: &[&str]) -> Result<Self, String> {
        // Consume all three required fields before interpreting control words.
        let node = |args: &[&str]| {
            let end = args
                .iter()
                .enumerate()
                .skip(3)
                .find(|(_, word)| matches!(**word, "via" | "auto"))
                .map_or(args.len(), |(n, _)| n);
            Host::parse(&args[..end]).map(|host| (host, end))
        };
        let (target, n) = node(args)?;
        let mut tail = &args[n..];
        let mut jump_hosts = Vec::new();
        while let ["via", fields @ ..] = tail {
            if jump_hosts.len() == 8 {
                return Err("At most 8 jump hosts".into());
            }
            let (hop, n) = node(fields)?;
            jump_hosts.push(hop);
            tail = &fields[n..];
        }
        let auto_reconnect = match tail {
            ["auto"] => true,
            [] => false,
            _ => {
                return Err(
                    "Invalid SSH fingerprint or method. Enter secrets only when prompted.".into(),
                );
            }
        };
        let route = Self {
            target,
            jump_hosts,
            auto_reconnect,
        };
        route.validate()?;
        Ok(route)
    }
    pub fn from_config(value: &Value) -> Result<Self, String> {
        let mut config = value.clone();
        for k in ["autoReconnect", "authType", "jumpHosts", "hostFingerprint"] {
            if config[k].is_null()
                && let Some(m) = config.as_object_mut()
            {
                m.remove(k);
            }
        }
        let mut route: Self = serde_json::from_value(config)
            .map_err(|_| "Invalid SSH settings or unsupported authentication method")?;
        match value["reconnectType"].as_str() {
            Some("manual") => route.auto_reconnect = false,
            Some("simple" | "screen" | "tmux") => route.auto_reconnect = true,
            _ => {}
        }
        route.validate()?;
        Ok(route)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn route_round_trips_without_authentication_material() {
        let mut value = json!({
            "host":"db", "user":"auto","authType":"key","privateKey":"SENSITIVE","reconnectType":"simple",
            "jumpHosts":[{"host":"gateway","user":"via","password":"SENSITIVE","port":2222},
                         {"host":"second","user":"admin","authType":"none","passphrase":"SENSITIVE"}]
        });
        let route = Route::from_config(&value).unwrap();
        let line = "db 22 auto key via gateway 2222 via via second 22 admin mfa auto";
        assert_eq!(
            Route::parse(&line.split_whitespace().collect::<Vec<_>>()).unwrap(),
            route
        );
        let saved = serde_json::to_value(&route).unwrap();
        assert!(!saved.to_string().contains("SENSITIVE"));
        assert_eq!(Route::from_config(&saved).unwrap(), route);
        value["reconnectType"] = json!("manual");
        value["autoReconnect"] = json!(true);
        assert!(!Route::from_config(&value).unwrap().auto_reconnect);
    }
    #[test]
    fn validate_every_hop_and_keep_legacy_key_command() {
        let pin = format!("SHA256:{}", "b".repeat(43));
        let route = Route::parse(&["db", "22", "user", &pin]).unwrap();
        assert_eq!(route.target.auth_type, Auth::Key);
        for tail in [
            "unexpected",
            "via",
            "via jump 0 user",
            "via jump 22 user SHA256:bad",
            "auto extra",
            &"via jump 22 user ".repeat(9),
        ] {
            let cmd = format!("db 22 user {tail}");
            assert!(
                Route::parse(&cmd.split_whitespace().collect::<Vec<_>>()).is_err(),
                "{tail}"
            );
        }
    }
}
