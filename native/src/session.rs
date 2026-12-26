//! A synchronous hub subscriber only queues bytes. Each parser keeps running
//! while its tab is hidden, even if GPUI never drains the repaint notification.
use async_channel::{Receiver, Sender};
use auraterm_session_core::{
    pty_broker::{CloseReason, LOCAL_OWNER, OpenTerminalRequest, PtyBroker, TerminalSize},
    terminal_event_hub::{SubscriptionToken, TerminalEvent},
};
use auraterm_terminal_model::TerminalModel;
use std::{
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::Instant,
};

const CAPACITY: usize = 32;
type Packet = (Instant, TerminalEvent);

pub struct Screen {
    pub model: TerminalModel,
    pub size: TerminalSize,
    pub status: String,
    pub bytes: u64,
    pub peak: usize,
    pub lag_us: u128,
}

pub struct Session {
    broker: Arc<PtyBroker>,
    id: String,
    token: SubscriptionToken,
    pub screen: Arc<Mutex<Screen>>,
    queue: Receiver<Packet>,
    worker: Option<JoinHandle<()>>,
}

impl Session {
    pub fn start(
        broker: Arc<PtyBroker>,
        request: OpenTerminalRequest,
        repaint: Sender<()>,
    ) -> Self {
        let id = request.session_id.clone();
        let ticket = broker.begin_open(&id);
        let (tx, queue) = async_channel::bounded(CAPACITY);
        let token = broker.hub().subscribe(&id, move |event| {
            // Closing the receiver unblocks a publisher even at full capacity.
            let _ = tx.send_blocking((Instant::now(), event.clone()));
        });
        let screen = Arc::new(Mutex::new(Screen {
            model: TerminalModel::new(request.size.cols, request.size.rows),
            size: request.size,
            status: "Starting".into(),
            bytes: 0,
            peak: 0,
            lag_us: 0,
        }));
        let worker = {
            let broker = broker.clone();
            let id = id.clone();
            let rx = queue.clone();
            let screen = screen.clone();
            thread::spawn(move || {
                let run = || -> Result<String, String> {
                    if ticket.is_cancelled() {
                        return Ok("Cancelled".into());
                    }
                    broker.open_started(&ticket, request)?;
                    drop(ticket);
                    {
                        let mut state = screen.lock().unwrap();
                        broker.resize(&id, state.size, LOCAL_OWNER)?;
                        state.status.clear();
                    }
                    let _ = repaint.try_send(());
                    let mut detector = crate::detector::Detector::default();
                    while let Ok((at, event)) = rx.recv_blocking() {
                        let mut state = screen.lock().unwrap();
                        state.peak = state.peak.max((rx.len() + 1).min(CAPACITY));
                        state.lag_us = state.lag_us.max(at.elapsed().as_micros());
                        match event {
                            TerminalEvent::Output(data) => {
                                state.bytes += data.len() as u64;
                                let (text, transfer) = detector.push(&data);
                                state.model.feed(&text);
                                let replies = state.model.take_replies();
                                drop(state);
                                if !replies.is_empty()
                                    && let Err(error) =
                                        broker.input(&id, LOCAL_OWNER, &replies, LOCAL_OWNER)
                                {
                                    // A natural exit may already have retired the PTY.
                                    // Always drain its queued tail before reporting exit.
                                    screen.lock().unwrap().status = error;
                                }
                                if transfer.is_some() {
                                    // No file writes or rendering binary data in the prototype.
                                    return Err(
                                        "Zmodem requires the stable client. Session stopped."
                                            .into(),
                                    );
                                }
                            }
                            TerminalEvent::Disconnected(msg) => state.status = msg,
                            TerminalEvent::Reconnected => state.status.clear(),
                            TerminalEvent::Exit(msg) => {
                                state.model.feed(&detector.finish());
                                return Ok(msg);
                            }
                        }
                        let _ = repaint.try_send(());
                    }
                    Ok("Closed".into())
                };
                let status = run().unwrap_or_else(|error| error);
                rx.close();
                let _ = broker.close(&id, CloseReason::LocalRequest);
                screen.lock().unwrap().status = status;
                let _ = repaint.try_send(());
            })
        };
        Self {
            broker,
            id,
            token,
            screen,
            queue,
            worker: Some(worker),
        }
    }

    pub fn send(&self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        if let Err(error) = self.broker.input(&self.id, LOCAL_OWNER, data, LOCAL_OWNER) {
            self.screen.lock().unwrap().status = error;
        }
    }

    pub fn resize(&self, size: TerminalSize) {
        let mut screen = self.screen.lock().unwrap();
        if screen.size == size {
            return;
        }
        if let Err(error) = self.broker.resize(&self.id, size, LOCAL_OWNER) {
            screen.status = error;
            return;
        }
        screen.size = size;
        screen.model.resize(size.cols, size.rows);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let start = Instant::now();
        self.queue.close();
        self.broker.hub().unsubscribe(&self.token);
        let _ = self.broker.close(&self.id, CloseReason::LocalRequest);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        let state = self.screen.lock().unwrap();
        eprintln!(
            "{} bytes={} queue_peak={} max_lag_us={} close_us={}",
            self.id,
            state.bytes,
            state.peak,
            state.lag_us,
            start.elapsed().as_micros()
        );
    }
}
