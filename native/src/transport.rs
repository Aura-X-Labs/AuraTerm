//! One bounded command stream per connection. No socket or UART I/O on the UI thread.
use crate::{
    serial_link::{self, OpenedLink, SerialSink},
    serial_params::{SerialParams, SerialTransport},
    util::{TelnetIacFilter, telnet_escape_outbound},
};
use auraterm_session_core::{
    pty_broker::{
        CloseReason, LocalTerminalPort, OpenTerminalRequest, PortablePtyAdapter, TerminalHandle,
        TerminalSize,
    },
    terminal_event_hub::TerminalEvent,
};
use serde_json::{Value, json};
use std::{
    io::{ErrorKind, Read, Write},
    net::{TcpStream, ToSocketAddrs},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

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
        let settings = || {
            let mut p = serde_json::to_value(SerialParams::default()).unwrap();
            for (key, val) in p.as_object_mut().unwrap() {
                if let Some(value) = c.get(key).filter(|v| !v.is_null()) {
                    *val = value.clone()
                }
            }
            let s: SerialParams = serde_json::from_value(p).map_err(|e| e.to_string())?;
            if s.baud_rate == 0
                || !(5..=8).contains(&s.data_bits)
                || !(1..=2).contains(&s.stop_bits)
            {
                return Err("Invalid serial settings".to_owned());
            }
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

enum Command {
    Write(Vec<u8>),
    Resize(TerminalSize),
}
struct Handle {
    tx: mpsc::SyncSender<Command>,
    cancel: Arc<AtomicBool>,
    rx: Option<mpsc::Receiver<TerminalEvent>>,
}
impl TerminalHandle for Handle {
    fn take_events(&mut self) -> Option<mpsc::Receiver<TerminalEvent>> {
        self.rx.take()
    }
    fn write(&self, b: &[u8]) -> Result<(), String> {
        if self.cancel.load(Ordering::Acquire) {
            return Err("Disconnected".into());
        }
        self.tx
            .try_send(Command::Write(b.to_vec()))
            .map_err(|e| e.to_string())
    }
    fn resize(&self, s: TerminalSize) -> Result<(), String> {
        if self.cancel.load(Ordering::Acquire) {
            return Err("Disconnected".into());
        }
        self.tx
            .try_send(Command::Resize(s))
            .map_err(|e| e.to_string())
    }
    fn close(&mut self, _: CloseReason) -> Result<(), String> {
        self.cancel.store(true, Ordering::Release);
        Ok(())
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release)
    }
}

pub const MAC_SANDBOX: bool = cfg!(all(target_os = "macos", feature = "mac-app-store"));
pub const SHELL_DISABLED: &str =
    "Local shells are disabled in the Mac App Store sandbox. Use Connect.";

impl LocalTerminalPort for Endpoint {
    fn open(&self, r: &OpenTerminalRequest) -> Result<Box<dyn TerminalHandle>, String> {
        match self {
            Self::Local if MAC_SANDBOX => return Err(SHELL_DISABLED.into()),
            Self::Local => return PortablePtyAdapter.open(r),
            Self::Inactive(reason) => return Err(reason.clone()),
            Self::Ssh(..) => {
                return Err("SSH requires a verified fingerprint and a test key".into());
            }
            _ => {}
        }
        let (tx, commands) = mpsc::sync_channel(128);
        let (out, rx) = mpsc::sync_channel(32);
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let target = self.clone();
        let size = r.size;
        thread::spawn(move || {
            let result = pump(target, size, &stop, commands, &out);
            stop.store(true, Ordering::Release);
            let _ = out.send(TerminalEvent::Exit(
                result.err().unwrap_or_else(|| "Disconnected".into()),
            ));
        });
        Ok(Box::new(Handle {
            tx,
            cancel,
            rx: Some(rx),
        }))
    }
}

enum Link {
    Bytes(OpenedLink),
    Telnet(TcpStream, Box<TelnetIacFilter>),
}

fn pump(
    target: Endpoint,
    size: TerminalSize,
    stop: &Arc<AtomicBool>,
    commands: mpsc::Receiver<Command>,
    out: &mpsc::SyncSender<TerminalEvent>,
) -> Result<(), String> {
    if stop.load(Ordering::Acquire) {
        return Ok(());
    }
    let mut link = match target {
        Endpoint::Telnet(host, port) => {
            let mut addresses = (host.as_str(), port)
                .to_socket_addrs()
                .map_err(|e| e.to_string())?;
            let stream = addresses
                .find_map(|a| TcpStream::connect_timeout(&a, Duration::from_secs(5)).ok())
                .ok_or("Telnet connection failed")?;
            stream.set_nodelay(true).map_err(|e| e.to_string())?;
            stream
                .set_read_timeout(Some(Duration::from_millis(10)))
                .map_err(|e| e.to_string())?;
            stream
                .set_write_timeout(Some(Duration::from_secs(5)))
                .map_err(|e| e.to_string())?;
            Link::Telnet(
                stream,
                Box::new(TelnetIacFilter::with_window_size(size.cols, size.rows)),
            )
        }
        Endpoint::Serial(device, params) => {
            // The previous reader can still own the UART for one timeout after Disconnect.
            let mut retries = 3;
            loop {
                if stop.load(Ordering::Acquire) {
                    return Ok(());
                }
                match serial_link::open_local(&device, params) {
                    Ok(link) => break Link::Bytes(link),
                    Err(_) if retries > 0 => {
                        retries -= 1;
                        thread::sleep(Duration::from_millis(60))
                    }
                    Err(e) => return Err(e),
                }
            }
        }
        Endpoint::Tcp(h, p) => {
            let (reader, sink) = serial_link::connect_network(
                &h,
                p,
                SerialTransport::RawTcp,
                SerialParams::default(),
                false,
            )?;
            Link::Bytes((reader, sink))
        }
        Endpoint::Rfc(h, p, params, adopt) => {
            let (mut reader, sink) =
                serial_link::connect_network(&h, p, SerialTransport::Rfc2217, params, adopt)?;
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut buf = [0; 4096];
            while !stop.load(Ordering::Acquire) {
                let status = sink.status("");
                if status.rfc2217_negotiated && status.binary_negotiated {
                    break;
                }
                if (status.negotiation_settled && !status.rfc2217_negotiated)
                    || Instant::now() > deadline
                {
                    return Err("RFC 2217 / BINARY negotiation failed".into());
                }
                let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
                if n > 0 && out.send(TerminalEvent::Output(buf[..n].to_vec())).is_err() {
                    return Ok(());
                }
            }
            Link::Bytes((reader, sink))
        }
        _ => unreachable!(),
    };
    if stop.load(Ordering::Acquire) {
        return Ok(());
    }
    let _ = out.send(TerminalEvent::Reconnected);
    if let Link::Bytes((_, sink)) = &link {
        // Serial reads can block for a full timeout. Keep writes independent.
        let sink = sink.clone();
        let errors = out.clone();
        let cancelled = stop.clone();
        thread::spawn(move || {
            while !cancelled.load(Ordering::Acquire) {
                let cmd = match commands.recv_timeout(Duration::from_millis(50)) {
                    Ok(cmd) => cmd,
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                };
                if cancelled.load(Ordering::Acquire) {
                    break;
                }
                if let Command::Write(b) = cmd
                    && let Err(e) = sink.write_data(&b)
                {
                    cancelled.store(true, Ordering::Release);
                    let _ = errors.send(TerminalEvent::Exit(e));
                    break;
                }
            }
        });
        let Link::Bytes((reader, _)) = &mut link else {
            unreachable!()
        };
        let mut buf = [0; 4096];
        while !stop.load(Ordering::Acquire) {
            match reader.read(&mut buf) {
                Ok(0) => continue,
                Ok(n) => {
                    if out.send(TerminalEvent::Output(buf[..n].to_vec())).is_err() {
                        break;
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        ErrorKind::TimedOut | ErrorKind::WouldBlock | ErrorKind::Interrupted
                    ) =>
                {
                    continue;
                }
                Err(e) => return Err(e.to_string()),
            }
        }
    } else if let Link::Telnet(mut stream, mut codec) = link {
        let mut buf = [0; 4096];
        while !stop.load(Ordering::Acquire) {
            for cmd in commands.try_iter().take(64) {
                if stop.load(Ordering::Acquire) {
                    break;
                }
                let b = match cmd {
                    Command::Write(data) => telnet_escape_outbound(&data, codec.binary_out()),
                    Command::Resize(s) => codec.update_window_size(s.cols, s.rows),
                };
                stream.write_all(&b).map_err(|e| e.to_string())?;
            }
            match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let parsed = codec.push(&buf[..n]);
                    stream
                        .write_all(&parsed.response)
                        .map_err(|e| e.to_string())?;
                    if !parsed.data.is_empty()
                        && out.send(TerminalEvent::Output(parsed.data)).is_err()
                    {
                        break;
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        ErrorKind::TimedOut | ErrorKind::WouldBlock | ErrorKind::Interrupted
                    ) =>
                {
                    continue;
                }
                Err(e) => return Err(e.to_string()),
            }
        }
    }
    Ok(())
}
