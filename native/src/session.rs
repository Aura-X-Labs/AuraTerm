//! A synchronous hub subscriber only queues bytes. Each parser keeps running
//! while its tab is hidden, even if GPUI never drains the repaint notification.
use async_channel::{Receiver, Sender};
use auraterm_session_core::{
    pty_broker::{OpenTerminalRequest, PtyBroker, PtyLease, TerminalSize},
    terminal_event_hub::TerminalEvent,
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
    input_error: Option<String>,
    pub bytes: u64,
    pub peak: usize,
    pub lag_us: u128,
    /// Enabled only for the deterministic P1 source, one complete record per event.
    pub checked_lines: Option<u64>,
}

impl Screen {
    /// A rejected input is transient. Never replace a disconnect or an exit
    /// message with the result of an in-flight write.
    pub fn display_status(&self) -> &str {
        if self.status.is_empty() {
            self.input_error.as_deref().unwrap_or_default()
        } else {
            &self.status
        }
    }
}

pub fn log_record(line: u64) -> String {
    format!(
        "\x1b[38;2;{:03};128;200m{line:09} AuraTerm 中文 e\u{301} status=ok\x1b[0m\r\n",
        line % 256
    )
}

pub struct Session {
    broker: Arc<PtyBroker>,
    pub id: String,
    lease: Arc<PtyLease>,
    pub screen: Arc<Mutex<Screen>>,
    queue: Receiver<Packet>,
    first_activity: Receiver<()>,
    worker: Option<JoinHandle<()>>,
}

impl Session {
    pub fn start(
        broker: Arc<PtyBroker>,
        request: OpenTerminalRequest,
        repaint: Sender<()>,
    ) -> Self {
        Self::start_notifying(broker, request, move || {
            let _ = repaint.try_send(());
        })
    }

    /// The callback runs on the parser thread and must never block on the UI.
    pub fn start_notifying(
        broker: Arc<PtyBroker>,
        request: OpenTerminalRequest,
        repaint: impl Fn() + Send + 'static,
    ) -> Self {
        let id = request.session_id.clone();
        let ticket = broker.begin_open(&id);
        let (tx, queue) = async_channel::bounded(CAPACITY);
        let lease = Arc::new(PtyLease::from_ticket(&id, &ticket));
        let screen = Arc::new(Mutex::new(Screen {
            model: TerminalModel::new(request.size.cols, request.size.rows),
            size: request.size,
            status: "Starting".into(),
            input_error: None,
            bytes: 0,
            peak: 0,
            lag_us: 0,
            checked_lines: None,
        }));
        #[cfg(feature = "workflows")]
        let stream =
            crate::workflows::current().map(|flow| flow.register(&id, &broker, lease.clone()));
        let (activity, first_activity) = async_channel::bounded(1);
        let worker = {
            #[cfg(feature = "workflows")]
            let lease_id = id.clone();
            let broker = broker.clone();
            let lease = lease.clone();
            let rx = queue.clone();
            let screen = screen.clone();
            thread::spawn(move || {
                let mut token = None;
                let run = || -> Result<String, String> {
                    if ticket.is_cancelled() {
                        return Ok("Cancelled".into());
                    }
                    token = Some(broker.open_subscribed(&ticket, request, move |event| {
                        let _ = tx.send_blocking((Instant::now(), event.clone()));
                    })?);
                    drop(ticket);
                    {
                        let mut state = screen.lock().unwrap();
                        lease.resize(&broker, state.size)?;
                        state.status.clear();
                        state.input_error = None;
                    }
                    repaint();
                    let mut activity = Some(activity);
                    let mut detector = auraterm_protocols::zmodem::Detector::default();
                    while let Ok((at, event)) = rx.recv_blocking() {
                        if matches!(event, TerminalEvent::Output(_) | TerminalEvent::Reconnected)
                            && let Some(signal) = activity.take()
                        {
                            let _ = signal.try_send(());
                        }
                        let mut state = screen.lock().unwrap();
                        state.peak = state.peak.max((rx.len() + 1).min(CAPACITY));
                        state.lag_us = state.lag_us.max(at.elapsed().as_micros());
                        match event {
                            TerminalEvent::Output(data) => {
                                state.bytes += data.len() as u64;
                                #[cfg(feature = "workflows")]
                                let data = if let Some(port) = &stream {
                                    drop(state);
                                    let text = port.decode(&data)?;
                                    state = screen.lock().unwrap();
                                    text
                                } else {
                                    data
                                };
                                let (text, transfer) = detector.push(&data);
                                #[cfg(feature = "workflows")]
                                if let Some(port) = &stream {
                                    drop(state);
                                    port.observe(&text);
                                    state = screen.lock().unwrap();
                                }
                                state.model.feed(&text);
                                if let Some(previous) = state.checked_lines {
                                    let n = previous + 1;
                                    let expected =
                                        format!("{n:09} AuraTerm 中文 e\u{301} status=ok");
                                    if data != log_record(n).as_bytes()
                                        || state
                                            .model
                                            .preceding_row()
                                            .is_none_or(|s| s.trim_end() != expected)
                                    {
                                        return Err(format!("P1 output mismatch at {n}"));
                                    }
                                    state.checked_lines = Some(n);
                                }
                                let replies = state.model.take_replies();
                                drop(state);
                                if !replies.is_empty()
                                    && let Err(error) = lease.write(&broker, &replies)
                                {
                                    // A natural exit may already have retired the PTY.
                                    // Always drain its queued tail before reporting exit.
                                    screen.lock().unwrap().input_error = Some(error);
                                }
                                if transfer.is_some() {
                                    // No file writes or rendering binary data in the prototype.
                                    return Err(
                                        "Enable Zmodem in Files before transfer or use the stable client. Session stopped."
                                            .into(),
                                    );
                                }
                            }
                            TerminalEvent::Disconnected(msg) => state.status = msg,
                            TerminalEvent::Reconnected => {
                                state.status.clear();
                                state.input_error = None;
                            }
                            TerminalEvent::Exit(msg) => {
                                state.model.feed(&detector.finish());
                                return Ok(msg);
                            }
                        }
                        repaint();
                    }
                    Ok("Closed".into())
                };
                let status = run().unwrap_or_else(|error| error);
                #[cfg(feature = "workflows")]
                if let Some(flow) = crate::workflows::current() {
                    flow.end(&lease_id);
                }
                rx.close();
                if let Some(token) = token {
                    broker.hub().unsubscribe(&token)
                }
                let _ = lease.close(&broker);
                screen.lock().unwrap().status = status;
                repaint();
            })
        };
        Self {
            broker,
            id,
            lease,
            screen,
            queue,
            first_activity,
            worker: Some(worker),
        }
    }

    /// A single listener can distinguish a working session from a failed open
    /// without polling the screen or retaining the session itself.
    pub fn first_activity(&self) -> Receiver<()> {
        self.first_activity.clone()
    }

    pub fn disconnect(&self) {
        #[cfg(feature = "workflows")]
        if let Some(flow) = crate::workflows::current() {
            flow.end(&self.id);
        }
        self.queue.close();
        let _ = self.lease.close(&self.broker);
    }

    pub fn send(&self, data: &[u8]) {
        let _ = self.try_send(data);
    }

    /// The receipt covers this enqueue only, never remote execution or a
    /// previous write's status. Replies and mouse reports can still use send.
    pub fn try_send(&self, data: &[u8]) -> Result<(), String> {
        if data.is_empty() || self.queue.is_closed() {
            return Err("Session closed".into());
        }
        let result = self.lease.write(&self.broker, data);
        self.screen.lock().unwrap().input_error = result.as_ref().err().cloned();
        result
    }

    pub fn resize(&self, size: TerminalSize) {
        self.with_resized_screen(size, |_| ());
    }

    /// Read the grid at the requested size without releasing the lock between
    /// reflow and the read. On resize failure the previous grid stays visible.
    pub fn with_resized_screen<R>(&self, size: TerminalSize, read: impl FnOnce(&Screen) -> R) -> R {
        let mut screen = self.screen.lock().unwrap();
        self.resize_locked(&mut screen, size);
        read(&screen)
    }

    fn resize_locked(&self, screen: &mut Screen, size: TerminalSize) {
        if screen.size == size {
            return;
        }
        // Preserve the final disconnect/error message while reflowing offline
        // scrollback. A pending open applies the latest grid size on attach.
        if !self.queue.is_closed()
            && screen.status != "Starting"
            && let Err(error) = self.lease.resize(&self.broker, size)
        {
            screen.status = error;
            return;
        }
        screen.size = size;
        screen.model.resize(size.cols, size.rows);
        #[cfg(feature = "workflows")]
        if let Some(flow) = crate::workflows::current()
            && let Ok(stream) = flow.stream(&self.id)
        {
            stream.report_size(size);
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let start = Instant::now();
        #[cfg(feature = "workflows")]
        if let Some(flow) = crate::workflows::current() {
            flow.end(&self.id);
        }
        self.queue.close();
        let _ = self.lease.close(&self.broker);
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
