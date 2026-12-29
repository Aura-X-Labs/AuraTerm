use super::*;
use std::net::Ipv6Addr;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SshDraft {
    pub host: String,
    pub port: u16,
    pub user: String,
}

impl SshDraft {
    pub(super) fn label(&self) -> String {
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        if self.user.is_empty() {
            format!("{host}:{}", self.port)
        } else {
            format!("{}@{host}:{}", self.user, self.port)
        }
    }
}

fn port(text: &str) -> Result<u16, String> {
    text.parse()
        .ok()
        .filter(|p| *p > 0)
        .ok_or_else(|| "Invalid SSH port".to_owned())
}

pub(in crate::workspace_ui) fn address(text: &str) -> Result<SshDraft, String> {
    let invalid = "Enter a hostname or IP address";
    let (user, addr) = match text.split_once('@') {
        Some((user, addr)) if !user.is_empty() && !user.contains([':', '/', '@']) => (user, addr),
        Some(_) => return Err(invalid.into()),
        None => ("", text),
    };
    let (host, port) = if let Some(ip) = addr.strip_prefix('[') {
        let (host, rest) = ip.split_once(']').ok_or(invalid)?;
        host.parse::<Ipv6Addr>().map_err(|_| invalid)?;
        (
            host,
            if rest.is_empty() {
                22
            } else {
                port(rest.strip_prefix(':').ok_or(invalid)?)?
            },
        )
    } else if addr.parse::<Ipv6Addr>().is_ok() {
        (addr, 22)
    } else {
        let (host, p) = match addr.split_once(':') {
            Some((h, p)) => (h, port(p)?),
            None => (addr, 22),
        };
        if host.is_empty()
            || host.starts_with('-')
            || !host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        {
            return Err(invalid.into());
        }
        (host, p)
    };
    Ok(SshDraft {
        host: host.into(),
        port,
        user: user.into(),
    })
}

// Preserve the existing protocol grammar. Short addresses only prefill a draft,
// so no DNS, host verification or login runs while typing.
pub(super) fn parse(text: &str) -> Result<Pick, String> {
    let fields = text.split_whitespace().collect::<Vec<_>>();
    match fields.as_slice() {
        ["local"] => Ok(Pick::Command(Cmd::Act(Action::Add))),
        ["ssh"] => Ok(Pick::Command(Cmd::Ssh)),
        ["ssh", addr] => address(addr).map(Pick::Ssh),
        ["telnet"] => Err(Protocol::Telnet.hint().into()),
        ["serial"] => Err(Protocol::Serial.hint().into()),
        ["rfc2217"] => Err(Protocol::NetworkSerial.hint().into()),
        ["tcp" | "raw-tcp"] => Err(Protocol::RawTcp.hint().into()),
        [addr] => address(addr).map(Pick::Ssh),
        [
            "ssh" | "tcp" | "raw-tcp" | "serial" | "telnet" | "rfc2217",
            ..,
        ] => Endpoint::parse(text).map(Pick::Direct),
        _ => Err("No matching bookmarks".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shorthand_prefills_ssh_and_rejects_invalid_ports_and_inline_passwords() {
        for (s, user, host, port) in [
            ("192.168.1.10", "", "192.168.1.10", 22),
            ("root@192.168.1.10", "root", "192.168.1.10", 22),
            ("root@192.168.1.10:2222", "root", "192.168.1.10", 2222),
            ("ssh user@server", "user", "server", 22),
            ("ssh user@[::1]:2222", "user", "::1", 2222),
            ("::1", "", "::1", 22),
        ] {
            let Pick::Ssh(draft) = parse(s).unwrap() else {
                panic!("{s}")
            };
            assert_eq!(
                (draft.user.as_str(), draft.host.as_str(), draft.port),
                (user, host, port)
            );
        }
        for s in [
            "a@host:0",
            "host:65536",
            "host:abc",
            "a:b@host",
            "@host",
            "x@@y",
            "ssh x@",
            "ssh://user:pass@host",
            "ssh root@bad:",
            "ssh user@host extra",
        ] {
            assert!(parse(s).is_err(), "{s}");
        }
    }

    #[test]
    fn legacy_syntax_preserves_jumps_and_transports() {
        for s in [
            "ssh demo 22 user via gateway 2222 alice auto",
            "telnet demo 23",
            "serial COM1 115200",
            "tcp abc 123",
            "raw-tcp abc 123",
            "rfc2217 demo 2217 adopt",
        ] {
            let Pick::Direct(ep) = parse(s).unwrap() else {
                panic!("{s}")
            };
            assert_eq!(ep, Endpoint::parse(s).unwrap());
        }
    }
}
