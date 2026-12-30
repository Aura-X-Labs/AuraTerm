//! Isolated platform exercise run only by --p2-smoke. This opens a PTY pair,
//! never an enumerated device or a user's saved connection.
use super::*;
use serialport::SerialPort;
use std::io::{Read, Write};

#[derive(Default)]
pub(in crate::workspace_ui) struct Loopback {
    master: Option<serialport::TTYPort>,
}
impl Loopback {
    pub(in crate::workspace_ui) fn step(
        &mut self,
        n: usize,
        d: &mut Desktop,
        w: &mut Window,
        cx: &mut Context<Desktop>,
        input: &mut Option<&'static str>,
    ) -> bool {
        const SAMPLE: &[u8] = &[0, 13, 10, 128, 255];
        let owner = Owner::of(d.tabs.focused(), cx);
        match n {
            56 => {
                let (mut master, slave) = serialport::TTYPort::pair().unwrap();
                master.set_timeout(Duration::from_millis(100)).unwrap();
                // macOS PTYs have no IOSSIOSPEED hardware clock.
                let params = auraterm_native::serial_params::SerialParams {
                    baud_rate: if cfg!(target_os = "macos") { 0 } else { 9600 },
                    ..Default::default()
                };
                let ep = Endpoint::Serial(slave.name().unwrap(), params);
                drop(slave);
                self.master = Some(master);
                d.connect(ep, Placement::NewTab, w, cx).unwrap();
                d.command(Cmd::Studio(Op::Open(Page::Device)), w, cx);
            }
            57 => {
                if owner.1 == 0 || d.device_pane(owner, cx).is_err() {
                    return false;
                }
                d.command(Cmd::Studio(Op::Capture(true)), w, cx);
                d.command(Cmd::Studio(Op::Edit(Input::Hex(owner))), w, cx);
                *input = Some("00 0D 0A 80 FF");
            }
            58 => {
                if !d
                    .ui
                    .studio
                    .hex
                    .as_ref()
                    .is_some_and(|(o, b)| *o == owner && b == SAMPLE)
                {
                    return false;
                }
                d.act(Action::Select(0), w, cx);
                assert!(d.run_studio(Op::Send(owner), w, cx).is_err());
                d.act(Action::Select(1), w, cx);
                d.command(Cmd::Studio(Op::Edit(Input::Hex(owner))), w, cx);
                *input = Some("00 0D 0A 80 FF");
            }
            59 => {
                if d.ui.studio.hex.is_none() {
                    return false;
                }
                d.command(Cmd::Studio(Op::Send(owner)), w, cx);
            }
            60 => {
                let master = self.master.as_mut().unwrap();
                let mut bytes = [0; 5];
                master.read_exact(&mut bytes).unwrap();
                assert_eq!(bytes, SAMPLE);
                assert_eq!(master.bytes_to_read().unwrap(), 0);
                master.write_all(SAMPLE).unwrap();
            }
            61 => {
                let trace = &d.tabs.focused().read(cx).session.trace;
                let events = trace.recent("", 16);
                let mut rx = Vec::new();
                let mut tx = Vec::new();
                for e in events.iter().rev() {
                    if e.tx {
                        tx.extend_from_slice(&e.bytes);
                    } else {
                        rx.extend_from_slice(&e.bytes);
                    }
                }
                if tx != SAMPLE || rx != SAMPLE {
                    return false;
                }
                d.command(Cmd::Studio(Op::Close), w, cx);
                d.act(Action::Close, w, cx);
                self.master = None;
                println!(
                    "AURATERM_SERIAL_SMOKE preview=ok stale=blocked tx=000D0A80FF rx=000D0A80FF"
                );
            }
            _ => unreachable!(),
        }
        true
    }
}
