//! Fan-out of raw terminal output events to per-session subscribers.
//!
//! `TerminalEventHub` sits between the transport read loop and everything that
//! consumes terminal output. Events carry the **raw bytes exactly as read from
//! the transport** — before Zmodem routing and before UTF-8 decoding — so a
//! future consumer (e.g. the Cloud Console agent) can forward a true byte
//! stream, while the local Tauri UI adapter keeps doing Zmodem + streaming
//! UTF-8 decoding on its side of the seam.
//!
//! Dispatch is synchronous on the publisher's (reader) thread, which preserves
//! backpressure from slow consumers. The PTY reader can only run ahead by
//! its bounded queue. Subscribers that need buffering must bound it too.
//!
//! Locking: the subscriber map lock is never held while a callback runs, so a
//! callback may freely subscribe/unsubscribe other sessions. A callback must
//! not publish to its own session (it would deadlock on its own entry lock).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

/// One event on a terminal session's output path.
#[derive(Clone, Debug, PartialEq)]
pub enum TerminalEvent {
    /// Raw bytes read from the transport (pre-Zmodem, pre-UTF-8-decode).
    Output(Vec<u8>),
    /// A recoverable transport interruption (currently SSH auto-reconnect).
    Disconnected(String),
    /// The same logical session resumed after a transport interruption.
    Reconnected,
    /// The session's read loop ended (clean close, read error, or kill).
    Exit(String),
}

type Callback = Box<dyn FnMut(&TerminalEvent) + Send>;

struct Subscriber {
    token: u64,
    retired: Option<SubscriptionMark>,
    callback: Arc<Mutex<Callback>>,
}

/// While a PTY is live it publishes to current subscribers. On close they
/// move to a private audience so even a delayed Exit reaches only them.
#[derive(Default)]
pub(crate) struct PtyAudience(OnceLock<SubscriptionMark>);

/// Handle returned by [`TerminalEventHub::subscribe`]; pass it back to
/// [`TerminalEventHub::unsubscribe`] to stop receiving events.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubscriptionToken {
    session_id: String,
    token: u64,
}

/// A position in subscription order; see [`TerminalEventHub::mark`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubscriptionMark(u64);

impl SubscriptionMark {
    /// After every subscription, past and future.
    pub const ALL: Self = Self(u64::MAX);
}

#[derive(Default)]
pub struct TerminalEventHub {
    subscribers: Mutex<HashMap<String, Vec<Subscriber>>>,
    next_token: AtomicU64,
}

impl TerminalEventHub {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register `callback` for every event published on `session_id`.
    /// Subscribing before the session exists is allowed (and is how the local
    /// UI avoids missing the first prompt bytes).
    pub fn subscribe(
        &self,
        session_id: &str,
        callback: impl FnMut(&TerminalEvent) + Send + 'static,
    ) -> SubscriptionToken {
        let mut guard = self.subscribers.lock().unwrap_or_else(|e| e.into_inner());
        let token = self.next_token.fetch_add(1, Ordering::Relaxed);
        guard
            .entry(session_id.to_string())
            .or_default()
            .push(Subscriber {
                token,
                retired: None,
                callback: Arc::new(Mutex::new(Box::new(callback))),
            });
        SubscriptionToken {
            session_id: session_id.to_string(),
            token,
        }
    }

    pub fn unsubscribe(&self, subscription: &SubscriptionToken) {
        let mut guard = self.subscribers.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(list) = guard.get_mut(&subscription.session_id) {
            list.retain(|s| s.token != subscription.token);
            if list.is_empty() {
                guard.remove(&subscription.session_id);
            }
        }
    }

    /// Deliver `event` to every subscriber of `session_id`, in subscription
    /// order, on the calling thread. Publishing to a session nobody follows is
    /// a no-op.
    pub fn publish(&self, session_id: &str, event: &TerminalEvent) {
        self.publish_matching(session_id, event, |s| s.retired.is_none());
    }

    /// Change the audience and tag the subscribers under the same lock as
    /// dispatch snapshots. No callback runs under this lock.
    pub(crate) fn retire_pty(&self, session_id: &str, audience: &PtyAudience) {
        let mut guard = self.subscribers.lock().unwrap_or_else(|e| e.into_inner());
        let mark = SubscriptionMark(self.next_token.fetch_add(1, Ordering::Relaxed));
        let _ = audience.0.set(mark);
        if let Some(list) = guard.get_mut(session_id) {
            for subscriber in list {
                subscriber.retired.get_or_insert(mark);
            }
        }
    }

    pub(crate) fn publish_pty(
        &self,
        session_id: &str,
        event: &TerminalEvent,
        audience: &PtyAudience,
    ) {
        self.publish_matching(session_id, event, |s| {
            s.retired.as_ref() == audience.0.get()
        });
    }

    pub(crate) fn drop_pty(&self, session_id: &str, audience: &PtyAudience) {
        self.drop_matching(session_id, |s| s.retired.as_ref() == audience.0.get());
    }

    /// The point in subscription order reached so far: every subscription
    /// made from now on falls after it.
    ///
    /// A session id can be reused as soon as its session is closed, while the
    /// old session is still winding down. Marking the moment it closed lets
    /// the old session address only the subscribers it had.
    pub fn mark(&self) -> SubscriptionMark {
        SubscriptionMark(self.next_token.load(Ordering::SeqCst))
    }

    /// [`publish`](Self::publish), limited to subscriptions made before `mark`.
    pub fn publish_before(&self, session_id: &str, event: &TerminalEvent, mark: SubscriptionMark) {
        self.publish_matching(session_id, event, |s| s.token < mark.0);
    }

    fn publish_matching(
        &self,
        session_id: &str,
        event: &TerminalEvent,
        matches: impl Fn(&Subscriber) -> bool,
    ) {
        let callbacks: Vec<Arc<Mutex<Callback>>> = {
            let guard = self.subscribers.lock().unwrap_or_else(|e| e.into_inner());
            match guard.get(session_id) {
                Some(list) => list
                    .iter()
                    .filter(|s| matches(s))
                    .map(|s| Arc::clone(&s.callback))
                    .collect(),
                None => return,
            }
        };
        for callback in callbacks {
            if let Ok(mut cb) = callback.lock() {
                cb(event);
            }
        }
    }

    /// Remove every subscriber of `session_id` (used once a session's event
    /// stream has ended for good).
    pub fn drop_session(&self, session_id: &str) {
        self.drop_session_before(session_id, SubscriptionMark::ALL);
    }

    /// [`drop_session`](Self::drop_session), limited to subscriptions made
    /// before `mark`; later ones belong to a newer session with the same id.
    pub fn drop_session_before(&self, session_id: &str, mark: SubscriptionMark) {
        self.drop_matching(session_id, |s| s.token < mark.0);
    }

    fn drop_matching(&self, session_id: &str, matches: impl Fn(&Subscriber) -> bool) {
        let mut guard = self.subscribers.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(list) = guard.get_mut(session_id) {
            list.retain(|s| !matches(s));
            if list.is_empty() {
                guard.remove(session_id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect_into(sink: Arc<Mutex<Vec<TerminalEvent>>>) -> impl FnMut(&TerminalEvent) + Send {
        move |event| sink.lock().unwrap().push(event.clone())
    }

    #[test]
    fn delivers_raw_bytes_to_all_subscribers_in_order() {
        let hub = TerminalEventHub::new();
        let seen_a = Arc::new(Mutex::new(Vec::new()));
        let seen_b = Arc::new(Mutex::new(Vec::new()));
        hub.subscribe("s1", collect_into(seen_a.clone()));
        hub.subscribe("s1", collect_into(seen_b.clone()));

        // Raw bytes must pass through unmodified, including invalid UTF-8.
        let raw = vec![b'h', b'i', 0xFF, 0xFE];
        hub.publish("s1", &TerminalEvent::Output(raw.clone()));
        hub.publish("s1", &TerminalEvent::Exit("done".into()));

        let expect = vec![
            TerminalEvent::Output(raw),
            TerminalEvent::Exit("done".into()),
        ];
        assert_eq!(*seen_a.lock().unwrap(), expect);
        assert_eq!(*seen_b.lock().unwrap(), expect);
    }

    #[test]
    fn events_are_scoped_to_their_session() {
        let hub = TerminalEventHub::new();
        let seen = Arc::new(Mutex::new(Vec::new()));
        hub.subscribe("s1", collect_into(seen.clone()));

        hub.publish("other", &TerminalEvent::Output(b"x".to_vec()));
        assert!(seen.lock().unwrap().is_empty());
    }

    #[test]
    fn unsubscribe_stops_delivery() {
        let hub = TerminalEventHub::new();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let token = hub.subscribe("s1", collect_into(seen.clone()));

        hub.publish("s1", &TerminalEvent::Output(b"1".to_vec()));
        hub.unsubscribe(&token);
        hub.publish("s1", &TerminalEvent::Output(b"2".to_vec()));

        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    #[test]
    fn drop_session_removes_every_subscriber() {
        let hub = TerminalEventHub::new();
        let seen = Arc::new(Mutex::new(Vec::new()));
        hub.subscribe("s1", collect_into(seen.clone()));
        hub.subscribe("s1", collect_into(seen.clone()));

        hub.drop_session("s1");
        hub.publish("s1", &TerminalEvent::Output(b"x".to_vec()));
        assert!(seen.lock().unwrap().is_empty());
    }

    #[test]
    fn callback_may_unsubscribe_another_session_without_deadlock() {
        let hub = Arc::new(TerminalEventHub::new());
        let other = hub.subscribe("s2", |_| {});
        let hub_clone = Arc::clone(&hub);
        let other_clone = other.clone();
        hub.subscribe("s1", move |_| hub_clone.unsubscribe(&other_clone));

        hub.publish("s1", &TerminalEvent::Output(b"x".to_vec()));
        // s2's subscriber is gone: publishing to it reaches nobody.
        hub.publish("s2", &TerminalEvent::Exit("ignored".into()));
    }
}
