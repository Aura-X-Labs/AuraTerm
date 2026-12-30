//! One bounded queue per recording. Slow storage cannot delay VT parsing,
//! remote input, or the teardown of other sessions.
use super::{Bytes, Write};
use std::{sync::mpsc, thread};

const CAPACITY: usize = 256;

pub(super) struct Writer {
    tx: async_channel::Sender<Bytes>,
    result: mpsc::Receiver<Result<(), String>>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Writer {
    pub(super) fn start(
        mut file: impl Write + Send + 'static,
        report: impl FnOnce(&str) + Send + 'static,
    ) -> Result<Self, String> {
        let (tx, rx) = async_channel::bounded::<Bytes>(CAPACITY);
        let (done, result) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("terminal-log".into())
            .spawn(move || {
                let mut write = || -> std::io::Result<()> {
                    while let Ok(bytes) = rx.recv_blocking() {
                        file.write_all(&bytes)?;
                    }
                    file.flush()
                };
                let outcome = write().map_err(|e| e.to_string());
                rx.close();
                drop(file);
                if let Err(message) = &outcome {
                    report(message);
                }
                let _ = done.send(outcome);
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            tx,
            result,
            worker: Some(worker),
        })
    }

    pub(super) fn active(&self) -> bool {
        !self.tx.is_closed()
    }

    pub(super) fn enqueue(&self, bytes: &Bytes) -> Result<(), &'static str> {
        match self.tx.try_send(bytes.clone()) {
            Ok(()) => Ok(()),
            Err(async_channel::TrySendError::Full(_)) => {
                self.tx.close();
                Err("Log stopped because storage could not keep up. The file is incomplete.")
            }
            // The writer already reported the underlying I/O error.
            Err(async_channel::TrySendError::Closed(_)) => Ok(()),
        }
    }

    /// Explicit stop acknowledges a flushed file. Implicit drop never waits.
    pub(super) fn finish(self) -> Result<(), String> {
        self.tx.close();
        self.result
            .recv()
            .map_err(|_| "Log worker stopped".to_string())?
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.tx.close();
        if let Some(worker) = self.worker.take() {
            crate::session::retire(worker);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writer_reports_disk_failure_and_does_not_claim_a_flush() {
        struct Failing;
        impl Write for Failing {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("write failed"))
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let (tx, rx) = mpsc::channel();
        let log =
            Writer::start(Failing, move |message| tx.send(message.to_owned()).unwrap()).unwrap();
        log.enqueue(&Bytes::from_static(b"log")).unwrap();
        assert_eq!(log.finish().unwrap_err(), "write failed");
        assert_eq!(rx.recv().unwrap(), "write failed");
        assert!(rx.recv().is_err());
    }

    #[test]
    fn stalled_disk_stops_recording_and_drains_accepted_output() {
        struct Slow(mpsc::Receiver<()>, mpsc::Sender<u8>);
        impl Write for Slow {
            fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
                let _ = self.0.recv();
                self.1.send(data[0]).unwrap();
                Ok(data.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let (release, wait) = mpsc::channel();
        let (out, received) = mpsc::channel();
        let log = Writer::start(Slow(wait, out), |_| panic!()).unwrap();
        let accepted: Vec<_> = (0..CAPACITY + 2)
            .map(|i| i as u8)
            .take_while(|&n| log.enqueue(&Bytes::from(vec![n])).is_ok())
            .collect();
        assert!(!log.active());
        assert!((CAPACITY..=CAPACITY + 1).contains(&accepted.len()));
        drop(log);
        drop(release);
        assert_eq!(received.iter().collect::<Vec<_>>(), accepted);
    }
}
