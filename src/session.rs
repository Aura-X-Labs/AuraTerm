//! A synchronous hub subscriber only queues bytes. Each parser keeps running
//! while its tab is hidden, even if GPUI never drains the repaint notification.
use crate::MutexExt as _;
use async_channel::{Receiver, Sender};
use auraterm_session_core::{
    pty_broker::{OpenTerminalRequest, PtyBroker, PtyLease, TerminalSize},
    terminal_event_hub::TerminalEvent,
};
use auraterm_terminal_model::TerminalModel;
use std::{
    sync::{Arc, Mutex, OnceLock},
    thread::{self, JoinHandle},
    time::Instant,
};

const CAPACITY: usize = 32;
type Packet = (Instant, TerminalEvent);

// Retire leases synchronously, but never wait for a pending open or queued
// parser tail on the window thread. Threads release their own resources.
static RETIRED: Mutex<Vec<JoinHandle<()>>> = Mutex::new(Vec::new());

pub(crate) fn retire(worker: JoinHandle<()>) {
    let mut threads = RETIRED.lock_recover();
    threads.retain(|t| !t.is_finished());
    threads.push(worker);
}

/// Called after GPUI drops its windows. A parser may itself retire a log writer.
pub fn drain_workers() {
    loop {
        let batch = std::mem::take(&mut *RETIRED.lock_recover());
        if batch.is_empty() {
            break;
        }
        for handle in batch {
            if handle.join().is_err() {
                eprintln!("Terminal worker failed during shutdown");
            }
        }
    }
}

pub struct Screen {
    pub model: TerminalModel,
    pub size: TerminalSize,
    /// The remote host determines wrapping and absolute cursor coordinates.
    pub host_grid: bool,
    pub status: String,
    pub connection_epoch: u64,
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

pub mod trace;
pub struct Session {
    pub trace: Arc<trace::Trace>,
    broker: Arc<PtyBroker>,
    pub id: String,
    lease: Arc<PtyLease>,
    pub screen: Arc<Mutex<Screen>>,
    queue: Receiver<Packet>,
    first_activity: Receiver<()>,
    closing: Arc<OnceLock<Instant>>,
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
        Self::start_notifying_with(
            broker,
            request,
            repaint,
            #[cfg(feature = "workflows")]
            |_| {},
        )
    }

    /// Initialize the registered stream synchronously before opening the
    /// transport, so rules see even a prompt emitted immediately on open.
    pub fn start_notifying_with(
        broker: Arc<PtyBroker>,
        request: OpenTerminalRequest,
        repaint: impl Fn() + Send + 'static,
        #[cfg(feature = "workflows")] initialize: impl FnOnce(&crate::workflows::Stream),
    ) -> Self {
        let id = request.session_id.clone();
        let ticket = broker.begin_open(&id);
        let (tx, queue) = async_channel::bounded(CAPACITY);
        let lease = Arc::new(PtyLease::from_ticket(&id, &ticket));
        let screen = Arc::new(Mutex::new(Screen {
            model: TerminalModel::new(request.size.cols, request.size.rows),
            size: request.size,
            host_grid: false,
            status: "Starting".into(),
            connection_epoch: 0,
            input_error: None,
            bytes: 0,
            peak: 0,
            lag_us: 0,
            checked_lines: None,
        }));
        #[cfg(feature = "workflows")]
        let stream = crate::workflows::current().map(|flow| {
            let stream = flow.register(&id, &broker, lease.clone());
            initialize(&stream);
            stream
        });
        let (activity, first_activity) = async_channel::bounded(1);
        let closing = Arc::new(OnceLock::<Instant>::new());
        let trace = Arc::new(trace::Trace::default());
        let worker = {
            let trace = trace.clone();
            let closing = closing.clone();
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
                        let mut state = screen.lock_recover();
                        lease.resize(&broker, state.size)?;
                        state.status.clear();
                        state.input_error = None;
                    }
                    repaint();
                    let mut activity = Some(activity);
                    let mut detector = auraterm_protocols::zmodem::Detector::default();
                    let mut deadline = None;
                    let reply = |bytes: Vec<u8>| {
                        // Always drain the queued tail even if a natural exit
                        // has already retired the transport.
                        if !bytes.is_empty()
                            && let Err(error) = lease.write(&broker, &bytes)
                        {
                            screen.lock_recover().input_error = Some(error);
                        }
                    };
                    loop {
                        // Idle parsers block indefinitely. Arm a one-shot timer only
                        // while the VT parser buffers a synchronized update.
                        let packet = match deadline {
                            None => Some(rx.recv_blocking()),
                            Some(at) => futures_lite::future::block_on(futures_lite::future::or(
                                async {
                                    async_io::Timer::at(at).await;
                                    None
                                },
                                async { Some(rx.recv().await) },
                            )),
                        };
                        let Some(packet) = packet else {
                            let mut state = screen.lock_recover();
                            state.model.flush_expired();
                            deadline = state.model.sync_deadline();
                            let replies = state.model.take_replies();
                            drop(state);
                            reply(replies);
                            repaint();
                            continue;
                        };
                        let (at, event) = packet.unwrap_or_else(|_| {
                            (Instant::now(), TerminalEvent::Exit("Closed".into()))
                        });
                        if matches!(event, TerminalEvent::Output(_) | TerminalEvent::Reconnected)
                            && let Some(signal) = activity.take()
                        {
                            let _ = signal.try_send(());
                        }
                        let queued = (rx.len() + 1).min(CAPACITY);
                        let lag = at.elapsed().as_micros();
                        let lock_screen = || {
                            let mut state = screen.lock_recover();
                            state.peak = state.peak.max(queued);
                            state.lag_us = state.lag_us.max(lag);
                            state
                        };
                        match event {
                            TerminalEvent::Output(data) => {
                                let size = data.len() as u64;
                                #[cfg(feature = "workflows")]
                                let data = if let Some(port) = &stream {
                                    port.decode(data)?
                                } else {
                                    data
                                };
                                let (text, transfer) = if detector.passthrough(&data) {
                                    (data, None)
                                } else {
                                    let (text, transfer) = detector.push(&data);
                                    (text.into(), transfer)
                                };
                                #[cfg(feature = "workflows")]
                                if let Some(port) = &stream {
                                    port.observe_shared(&text);
                                }
                                trace.receive(at, &text);
                                let mut state = lock_screen();
                                state.bytes += size;
                                state.model.feed(&text);
                                deadline = state.model.sync_deadline();
                                if let Some(previous) = state.checked_lines {
                                    let n = previous + 1;
                                    let expected =
                                        format!("{n:09} AuraTerm 中文 e\u{301} status=ok");
                                    if text != log_record(n).as_bytes()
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
                                reply(replies);
                                if transfer.is_some() {
                                    // No file writes or rendering binary data in the prototype.
                                    return Err(
                                        "Enable Zmodem in Files before transfer or use the stable client. Session stopped."
                                            .into(),
                                    );
                                }
                            }
                            TerminalEvent::HostGrid(size) => {
                                let mut state = lock_screen();
                                state.host_grid = true;
                                if state.size != size {
                                    state.size = size;
                                    state.model.resize(size.cols, size.rows);
                                }
                            }
                            TerminalEvent::Disconnected(msg) => lock_screen().status = msg,
                            TerminalEvent::Reconnected => {
                                let mut state = lock_screen();
                                state.connection_epoch = state.connection_epoch.wrapping_add(1);
                                state.status.clear();
                                state.input_error = None;
                            }
                            TerminalEvent::Exit(msg) => {
                                let tail = detector.finish();
                                #[cfg(feature = "workflows")]
                                if !tail.is_empty()
                                    && let Some(port) = &stream
                                {
                                    port.observe(&tail);
                                }
                                if !tail.is_empty() {
                                    lock_screen().model.feed(&tail);
                                }
                                return Ok(msg);
                            }
                        }
                        repaint();
                    }
                };
                let status = run().unwrap_or_else(|error| error);
                let start = closing.get_or_init(Instant::now);
                #[cfg(feature = "workflows")]
                if let Some(flow) = crate::workflows::current() {
                    flow.end_lease(&lease_id, &lease);
                }
                rx.close();
                if let Some(token) = token {
                    broker.hub().unsubscribe(&token)
                }
                let _ = lease.close(&broker);
                let mut state = screen.lock_recover();
                state.model.finish_stream();
                state.status = status;
                let (bytes, peak, lag) = (state.bytes, state.peak, state.lag_us);
                drop(state);
                repaint();
                eprintln!(
                    "{lease_id} bytes={bytes} queue_peak={peak} max_lag_us={lag} close_us={}",
                    start.elapsed().as_micros()
                );
            })
        };
        Self {
            broker,
            id,
            lease,
            screen,
            trace,
            queue,
            first_activity,
            closing,
            worker: Some(worker),
        }
    }

    /// A single listener can distinguish a working session from a failed open
    /// without polling the screen or retaining the session itself.
    pub fn first_activity(&self) -> Receiver<()> {
        self.first_activity.clone()
    }

    pub fn is_closed(&self) -> bool {
        self.queue.is_closed()
    }

    pub fn disconnect(&self) {
        self.closing.get_or_init(Instant::now);
        self.queue.close();
        #[cfg(feature = "workflows")]
        if let Some(flow) = crate::workflows::current() {
            flow.end_lease(&self.id, &self.lease);
        }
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
        self.screen.lock_recover().input_error = result.as_ref().err().cloned();
        result
    }

    pub fn resize(&self, size: TerminalSize) {
        self.with_resized_screen(size, |_| ());
    }

    /// Read the grid at the requested size without releasing the lock between
    /// reflow and the read. On resize failure the previous grid stays visible.
    pub fn with_resized_screen<R>(
        &self,
        size: TerminalSize,
        read: impl FnOnce(&mut Screen) -> R,
    ) -> R {
        let mut screen = self.screen.lock_recover();
        self.resize_locked(&mut screen, size);
        read(&mut screen)
    }

    fn resize_locked(&self, screen: &mut Screen, size: TerminalSize) {
        if screen.host_grid || screen.size == size {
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
        self.disconnect();
        if let Some(worker) = self.worker.take() {
            retire(worker);
        }
    }
}
