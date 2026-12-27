//! Connection metadata and conversions for commands, saved sessions and bookmarks.
use crate::serial_params::SerialParams;
use serde_json::{Value, json};

/// Public connection metadata. A key path is supplied at connect time only.
#[derive(Clone, Debug, PartialEq)]
pub enum Endpoint {
    Local,
    Tcp(String, u16),
    Telnet(String, u16),
    Serial(String, SerialParams),
    Rfc(String, u16, SerialParams, bool),
    Ssh(String, u16, String, String),
    Inactive(String),
}

fn required(s: &str) -> Result<&str, String> {
    if s.trim().is_empty() || s.chars().any(char::is_control) {
        Err("Missing or invalid connection field".into())
    } else {
        Ok(s)
    }
}
fn port(s: &str) -> Result<u16, String> {
    s.parse()
        .ok()
        .filter(|v| *v != 0)
        .ok_or("Port must be 1–65535".into())
}
fn params(args: &[&str]) -> Result<SerialParams, String> {
    let get = |i: usize, default| args.get(i).copied().unwrap_or(default);
    SerialParams::from_wire(
        get(0, "9600").parse().map_err(|_| "Invalid baud")?,
        get(1, "8").parse().map_err(|_| "Invalid data bits")?,
        get(2, "1").parse().map_err(|_| "Invalid stop bits")?,
        get(3, "none"),
        get(4, "none"),
    )
}
impl Endpoint {
    pub fn parse(line: &str) -> Result<Self, String> {
        let v = line.split_whitespace().collect::<Vec<_>>();
        match v.as_slice() {
            ["local"] => Ok(Self::Local),
            ["tcp" | "raw-tcp", host, p] => Ok(Self::Tcp((*host).into(), port(p)?)),
            ["telnet", host, p] => Ok(Self::Telnet((*host).into(), port(p)?)),
            ["serial", device, args @ ..] if args.len() <= 5 => {
                Ok(Self::Serial((*device).into(), params(args)?))
            }
            ["rfc2217", host, p, "adopt"] => Ok(Self::Rfc(
                (*host).into(),
                port(p)?,
                SerialParams::default(),
                true,
            )),
            ["rfc2217", host, p, args @ ..] if args.len() <= 5 => {
                Ok(Self::Rfc((*host).into(), port(p)?, params(args)?, false))
            }
            ["ssh", host, p, user, pin] if pin.starts_with("SHA256:") && pin.len() == 50 => Ok(
                Self::Ssh((*host).into(), port(p)?, (*user).into(), (*pin).into()),
            ),
            _ => Err(concat!(
                "Use local, tcp HOST PORT, telnet HOST PORT, serial DEVICE [BAUD], ",
                "rfc2217 HOST PORT [BAUD|adopt] or ssh HOST PORT USER SHA256:PIN"
            )
            .into()),
        }
    }

    pub fn from_session(v: &Value) -> Result<Self, String> {
        let protocol = v["protocol"].as_str().unwrap_or("");
        let config = match protocol {
            "local" => return Ok(Self::Local),
            "ssh" => "sshConfig",
            "telnet" => "telnetConfig",
            "serial" | "rfc2217" | "raw-tcp" | "tcp" => "serialConfig",
            _ => return Err("Unsupported session protocol".into()),
        };
        let c = v.get(config).unwrap_or(v);
        let field = |key: &str| c[key].as_str().unwrap_or("");
        let address = || -> Result<(String, u16), String> {
            let p = c
                .get("netPort")
                .or_else(|| c.get("port"))
                .and_then(Value::as_u64)
                .unwrap_or(0);
            Ok((required(field("host"))?.into(), port(&p.to_string())?))
        };
        let settings = || -> Result<SerialParams, String> {
            let mut p = serde_json::to_value(SerialParams::default()).unwrap();
            for (key, val) in p.as_object_mut().unwrap() {
                if let Some(value) = c.get(key).filter(|v| !v.is_null()) {
                    *val = value.clone()
                }
            }
            let s: SerialParams = serde_json::from_value(p).map_err(|e| e.to_string())?;
            s.validate()
                .map_err(|_| "Invalid serial settings".to_owned())?;
            Ok(s)
        };
        if protocol == "serial" {
            return Ok(Self::Serial(
                required(field("portName"))?.into(),
                settings()?,
            ));
        }
        let (h, p) = address()?;
        Ok(match protocol {
            "ssh" => Self::Ssh(
                h,
                p,
                required(field("user"))?.into(),
                field("hostFingerprint").into(),
            ),
            "telnet" => Self::Telnet(h, p),
            "rfc2217" => Self::Rfc(h, p, settings()?, c["adoptServerParams"] == true),
            _ => Self::Tcp(h, p),
        })
    }

    pub fn title(&self) -> String {
        match self {
            Self::Local => "Local".into(),
            Self::Tcp(h, p) => format!("TCP {h}:{p}"),
            Self::Telnet(h, p) => format!("Telnet {h}:{p}"),
            Self::Serial(d, s) => format!("{d} · {}", s.baud_rate),
            Self::Rfc(h, p, _, _) => format!("RFC {h}:{p}"),
            Self::Ssh(h, _, u, _) => format!("{u}@{h}"),
            Self::Inactive(reason) => reason.clone(),
        }
    }
    pub fn session(&self) -> Value {
        match self {
            Self::Local => json!({"protocol":"local"}),
            Self::Ssh(h, p, u, pin) => {
                json!({"protocol":"ssh","sshConfig":{"host":h,"port":p,"user":u,"authType":"key","hostFingerprint":pin}})
            }
            Self::Telnet(h, p) => json!({"protocol":"telnet","telnetConfig":{"host":h,"port":p}}),
            Self::Inactive(_) => Value::Null,
            _ => {
                let (protocol, mut c) = match self {
                    Self::Serial(d, params) => (
                        "serial",
                        json!({"portName":d,"transport":"local","params":params}),
                    ),
                    Self::Rfc(h, p, params, adopt) => (
                        "rfc2217",
                        json!({"portName":format!("{h}:{p}"),"host":h,"netPort":p,"transport":"rfc2217","params":params,"adoptServerParams":adopt}),
                    ),
                    Self::Tcp(h, p) => (
                        "raw-tcp",
                        json!({"portName":format!("{h}:{p}"),"host":h,"netPort":p,"transport":"raw-tcp","params":SerialParams::default()}),
                    ),
                    _ => unreachable!(),
                };
                let config = c.as_object_mut().unwrap();
                let params = config.remove("params").unwrap();
                config.extend(params.as_object().unwrap().clone());
                json!({"protocol":protocol,"serialConfig":c})
            }
        }
    }
}
