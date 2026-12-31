//! A control handle belongs to one transport incarnation. It cannot outlive
//! the input queue or accidentally retune a replacement for the same port.
use super::*;
use crate::{
    MutexExt as _,
    serial_params::{SerialParams, SerialStatus},
};
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Control {
    Params(SerialParams),
    Break,
    Dtr(bool),
    Rts(bool),
}

impl Control {
    pub(super) fn apply(self, sink: &dyn SerialSink) -> Result<(), String> {
        match self {
            Self::Params(params) => {
                params.validate()?;
                sink.set_params(params)
            }
            Self::Break => sink.send_break(250),
            Self::Dtr(on) => sink.set_signals(Some(on), None),
            Self::Rts(on) => sink.set_signals(None, Some(on)),
        }
    }
}

#[derive(Default)]
struct State {
    tx: OnceLock<async_channel::Sender<Command>>,
    status: Mutex<Option<SerialStatus>>,
    feedback: Mutex<Option<Result<(), String>>>,
}

#[derive(Clone)]
pub struct Device {
    inner: Arc<State>,
    pub read_only: bool,
}

struct DevicePort(Endpoint, Device);

impl Device {
    pub fn port(endpoint: Endpoint) -> (impl LocalTerminalPort, Self) {
        let device = Self {
            inner: Arc::default(),
            read_only: !matches!(
                endpoint,
                Endpoint::Serial(..) | Endpoint::Rfc(_, _, _, false)
            ),
        };
        (DevicePort(endpoint, device.clone()), device)
    }

    pub(super) fn update(&self, status: SerialStatus) {
        *self.inner.status.lock_recover() = Some(status);
    }
    pub(super) fn complete(&self, result: Result<(), String>) {
        *self.inner.feedback.lock_recover() = Some(result);
    }
    pub fn status(&self) -> Option<SerialStatus> {
        self.inner.status.lock_recover().clone()
    }
    pub fn feedback(&self) -> Option<Result<(), String>> {
        self.inner.feedback.lock_recover().clone()
    }
    pub fn control(&self, op: Control) -> Result<(), String> {
        if self.read_only || !self.status().is_some_and(|s| s.controllable) {
            return Err("Line control unavailable".into());
        }
        if let Control::Params(p) = op {
            p.validate()?;
        }
        let mut feedback = self.inner.feedback.lock_recover();
        self.inner
            .tx
            .get()
            .ok_or("Disconnected")?
            .try_send(Command::Control(op))
            .map_err(|e| e.to_string())?;
        *feedback = None;
        Ok(())
    }
}
impl LocalTerminalPort for DevicePort {
    fn open(&self, r: &OpenTerminalRequest) -> Result<Box<dyn TerminalHandle>, String> {
        self.0.open_device(r, Some(self.1.clone()))
    }
}
pub(super) fn attach(device: &Device, tx: async_channel::Sender<Command>) -> Result<(), String> {
    device
        .inner
        .tx
        .set(tx)
        .map_err(|_| "Device already opened".to_string())
}

pub fn parse_hex(input: &str) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    for group in input.split_whitespace() {
        if !group.len().is_multiple_of(2) || !group.bytes().all(|v| v.is_ascii_hexdigit()) {
            return Err("Use pairs of hex digits".into());
        }
        for i in (0..group.len()).step_by(2) {
            bytes.push(u8::from_str_radix(&group[i..i + 2], 16).unwrap());
        }
    }
    if bytes.is_empty() {
        return Err("Enter hex bytes".into());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hex_is_binary_and_rejects_ambiguous_input() {
        assert_eq!(parse_hex("00 0D0a 80 ff").unwrap(), [0, 13, 10, 128, 255]);
        for invalid in ["", "ff f", "A B", "x0", "💡", "0xff"] {
            assert!(parse_hex(invalid).is_err());
        }
    }
    #[test]
    fn read_only_links_cannot_enqueue_control_even_after_negotiation() {
        for ep in [
            Endpoint::Tcp("example".into(), 1),
            Endpoint::Rfc("example".into(), 1, SerialParams::default(), true),
        ] {
            let (_, device) = Device::port(ep);
            let (tx, rx) = async_channel::bounded(2);
            attach(&device, tx).unwrap();
            device.update(SerialStatus::local("test", SerialParams::default()));
            assert!(device.control(Control::Break).is_err());
            assert!(rx.is_empty());
        }
    }
    #[test]
    fn line_controls_share_bounded_queue_and_stop_after_close() {
        let (_, device) = Device::port(Endpoint::Serial("test".into(), SerialParams::default()));
        let (tx, rx) = async_channel::bounded(1);
        attach(&device, tx).unwrap();
        device.update(SerialStatus::local("test", SerialParams::default()));
        device.control(Control::Dtr(false)).unwrap();
        assert!(device.control(Control::Rts(true)).is_err());
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::Control(Control::Dtr(false)))
        ));
        rx.close();
        assert!(device.control(Control::Break).is_err());
    }
}
