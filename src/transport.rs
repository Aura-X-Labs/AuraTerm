//! One bounded command stream per connection. No socket or UART I/O on the UI thread.
use crate::{
    serial_link::{self, OpenedLink, SerialSink},
    serial_params::{SerialParams, SerialTransport},
    util::{TelnetIacFilter, telnet_escape_outbound},
};
use auraterm_session_core::{
    pty_broker::{
        CloseReason, INPUT_QUEUE_CAPACITY, InputBudget, InputChunk, LocalTerminalPort,
        OpenTerminalRequest, PortablePtyAdapter, TerminalHandle, TerminalSize,
    },
    terminal_event_hub::TerminalEvent,
};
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

mod device;
pub use device::{Control, Device, parse_hex};
mod endpoint;
pub mod route;
pub use endpoint::Endpoint;

enum Command {
    Write(InputChunk),
    Resize(TerminalSize),
    Control(Control),
}
struct Handle {
    budget: InputBudget,
    tx: async_channel::Sender<Command>,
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
            .try_send(Command::Write(self.budget.reserve(b, "Terminal")?))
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
        self.tx.close();
        Ok(())
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        self.tx.close();
    }
}

pub const MAC_SANDBOX: bool = cfg!(all(target_os = "macos", feature = "mac-app-store"));
pub const SHELL_DISABLED: &str =
    "Local shells are disabled in the Mac App Store sandbox. Use + to start a session.";

impl LocalTerminalPort for Endpoint {
    fn open(&self, r: &OpenTerminalRequest) -> Result<Box<dyn TerminalHandle>, String> {
        self.open_device(r, None)
    }
}
impl Endpoint {
    fn open_device(
        &self,
        r: &OpenTerminalRequest,
        device: Option<Device>,
    ) -> Result<Box<dyn TerminalHandle>, String> {
        match self {
            Self::Local if MAC_SANDBOX => return Err(SHELL_DISABLED.into()),
            Self::Local => {
                return PortablePtyAdapter::open_shell(r, Some(env!("CARGO_PKG_VERSION")));
            }
            Self::Inactive(reason) => return Err(reason.clone()),
            Self::Ssh(..) => {
                return Err("Use the SSH connection dialog".into());
            }
            _ => {}
        }
        let (tx, commands) = async_channel::bounded(INPUT_QUEUE_CAPACITY);
        let (out, rx) = mpsc::sync_channel(32);
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let target = self.clone();
        let size = r.size;
        if let Some(ref control) = device {
            device::attach(control, tx.clone())?;
        }
        let shutdown = tx.clone();
        thread::spawn(move || {
            let result = pump(target, size, &stop, commands, &out, device);
            stop.store(true, Ordering::Release);
            shutdown.close();
            let _ = out.send(TerminalEvent::Exit(
                result.err().unwrap_or_else(|| "Disconnected".into()),
            ));
        });
        Ok(Box::new(Handle {
            budget: InputBudget::default(),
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

#[test]
fn transport_rejects_whole_pastes_and_refunds_failed_sends() {
    use auraterm_session_core::pty_broker::MAX_INPUT_BYTES;
    let (tx, rx) = async_channel::bounded(1);
    let handle = Handle {
        tx,
        budget: InputBudget::default(),
        cancel: Arc::new(AtomicBool::new(false)),
        rx: None,
    };
    let bytes = vec![7; MAX_INPUT_BYTES + 1];
    assert!(handle.write(&bytes).is_err());
    assert!(rx.try_recv().is_err());
    handle.write(b"x").unwrap();
    assert!(handle.write(b"full").is_err());
    drop(rx.recv_blocking().unwrap());
    handle.write(&bytes[..MAX_INPUT_BYTES]).unwrap();
    let writing = rx.recv_blocking().unwrap();
    assert!(handle.write(b"x").is_err());
    drop(writing);
    handle.write(b"ok").unwrap();
}

fn pump(
    target: Endpoint,
    size: TerminalSize,
    stop: &Arc<AtomicBool>,
    commands: async_channel::Receiver<Command>,
    out: &mpsc::SyncSender<TerminalEvent>,
    device: Option<Device>,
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
                if n > 0
                    && out
                        .send(TerminalEvent::Output(buf[..n].to_vec().into()))
                        .is_err()
                {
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
        if let Some(ref control) = device {
            control.update(sink.status(""));
        }
        let controls = device.clone();
        let sink = sink.clone();
        let errors = out.clone();
        let cancelled = stop.clone();
        thread::spawn(move || {
            while !cancelled.load(Ordering::Acquire) {
                let Ok(cmd) = commands.recv_blocking() else {
                    break;
                };
                if cancelled.load(Ordering::Acquire) {
                    break;
                }
                if let Command::Control(op) = cmd {
                    if let Some(ref control) = controls
                        && !control.read_only
                    {
                        control.complete(op.apply(sink.as_ref()));
                        control.update(sink.status(""));
                    }
                    continue;
                }
                if let Command::Write(b) = cmd
                    && let Err(e) = sink.write_data(b.bytes())
                {
                    cancelled.store(true, Ordering::Release);
                    let _ = errors.send(TerminalEvent::Exit(e));
                    break;
                }
            }
        });
        let Link::Bytes((reader, sink)) = &mut link else {
            unreachable!()
        };
        let mut buf = [0; 4096];
        while !stop.load(Ordering::Acquire) {
            let result = reader.read(&mut buf);
            if let Some(ref control) = device
                && let Some(status) = sink.status_if_changed("")
            {
                control.update(status);
            }
            match result {
                Ok(0) => continue,
                Ok(n) => {
                    if out
                        .send(TerminalEvent::Output(buf[..n].to_vec().into()))
                        .is_err()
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
    } else if let Link::Telnet(mut stream, codec) = link {
        // Serialize negotiation replies, NAWS and escaped user data, but
        // never hold this lock during a blocking read. Closing the command
        // channel wakes the writer which interrupts the reader via shutdown.
        let writer = stream.try_clone().map_err(|e| e.to_string())?;
        let shared = Arc::new(std::sync::Mutex::new((writer, codec)));
        let output = shared.clone();
        let cancelled = stop.clone();
        let errors = out.clone();
        thread::spawn(move || {
            while let Ok(cmd) = commands.recv_blocking() {
                if cancelled.load(Ordering::Acquire) {
                    break;
                }
                let mut pair = output.lock().unwrap_or_else(|e| e.into_inner());
                let (socket, codec) = &mut *pair;
                let bytes = match &cmd {
                    Command::Write(data) => {
                        telnet_escape_outbound(data.bytes(), codec.binary_out())
                    }
                    Command::Control(_) => continue,
                    Command::Resize(s) => codec.update_window_size(s.cols, s.rows),
                };
                if let Err(e) = socket.write_all(&bytes) {
                    cancelled.store(true, Ordering::Release);
                    let _ = socket.shutdown(std::net::Shutdown::Both);
                    drop(pair);
                    let _ = errors.send(TerminalEvent::Exit(e.to_string()));
                    return;
                }
            }
            let _ = output
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .0
                .shutdown(std::net::Shutdown::Both);
        });
        let mut buf = [0; 4096];
        while !stop.load(Ordering::Acquire) {
            let n = match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(e.to_string()),
            };
            let parsed = {
                let mut pair = shared.lock().unwrap_or_else(|e| e.into_inner());
                let (socket, codec) = &mut *pair;
                let parsed = codec.push(&buf[..n]);
                socket
                    .write_all(&parsed.response)
                    .map_err(|e| e.to_string())?;
                parsed
            };
            if !parsed.data.is_empty()
                && out.send(TerminalEvent::Output(parsed.data.into())).is_err()
            {
                break;
            }
        }
    }
    Ok(())
}

#[test]
fn telnet_writes_and_cancels_while_the_peer_is_silent() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let target = Endpoint::Telnet("127.0.0.1".into(), listener.local_addr().unwrap().port());
    let mut h = target
        .open(&OpenTerminalRequest {
            session_id: "silent".into(),
            size: TerminalSize { cols: 80, rows: 24 },
            shell_path: String::new(),
            cwd: None,
        })
        .unwrap();
    let events = h.take_events().unwrap();
    let deadline = Duration::from_secs(3);
    assert_eq!(
        events.recv_timeout(deadline).unwrap(),
        TerminalEvent::Reconnected
    );
    let (mut peer, _) = listener.accept().unwrap();
    peer.set_read_timeout(Some(deadline)).unwrap();
    h.write(b"a\xff").unwrap();
    let mut bytes = [0; 3];
    peer.read_exact(&mut bytes).unwrap();
    assert_eq!(&bytes, b"a\xff\xff");
    h.close(CloseReason::LocalRequest).unwrap();
    assert!(matches!(
        events.recv_timeout(deadline),
        Ok(TerminalEvent::Exit(_))
    ));
    assert!(h.write(b"x").is_err());
}
