//! Volatile receive and explicit HEX capture. Timestamps come from the broker handoff, before
//! the parser queue. Never copy keyboard input or persist a capture.
use crate::MutexExt as _;
use std::{
    collections::VecDeque,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

const LIMIT: usize = 256;
const WIDTH: usize = 256;
#[derive(Clone, Debug)]
pub struct Event {
    pub sequence: u64,
    pub tx: bool,
    pub at: Instant,
    pub bytes: Vec<u8>,
}

#[derive(Default)]
pub struct Trace {
    enabled: AtomicBool,
    sequence: AtomicU64,
    clipped: AtomicBool,
    events: Mutex<VecDeque<Event>>,
}
impl Trace {
    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Acquire)
    }
    pub fn set(&self, on: bool) {
        let mut events = self.events.lock_recover();
        self.enabled.store(on, Ordering::Release);
        if !on {
            self.clipped.store(false, Ordering::Relaxed);
            events.clear()
        }
    }
    pub fn clipped(&self) -> bool {
        self.clipped.load(Ordering::Relaxed)
    }
    pub(super) fn receive(&self, at: Instant, bytes: &[u8]) {
        self.record(at, bytes, false)
    }
    /// Only the explicit binary sender calls this after a successful enqueue.
    pub fn queued_hex(&self, at: Instant, bytes: &[u8]) {
        self.record(at, bytes, true)
    }
    fn record(&self, at: Instant, mut bytes: &[u8], tx: bool) {
        if !self.enabled() || bytes.is_empty() {
            return;
        }
        let mut log = self.events.lock_recover();
        if !self.enabled() {
            return;
        }
        // Bound work even when a peer dumps a multi-megabyte line at once.
        if bytes.len() > LIMIT * WIDTH {
            self.clipped.store(true, Ordering::Relaxed);
        }
        bytes = &bytes[bytes.len().saturating_sub(LIMIT * WIDTH)..];
        while !bytes.is_empty() {
            if log.back().is_none_or(|e| {
                tx || e.tx
                    || e.bytes.len() == WIDTH
                    || e.bytes.last() == Some(&b'\n')
                    || at.saturating_duration_since(e.at) > Duration::from_millis(120)
            }) {
                if log.len() == LIMIT {
                    log.pop_front();
                    self.clipped.store(true, Ordering::Relaxed);
                }
                log.push_back(Event {
                    sequence: self.sequence.fetch_add(1, Ordering::Relaxed),
                    tx,
                    at,
                    bytes: Vec::new(),
                });
            }
            let line = &mut log.back_mut().unwrap().bytes;
            let part = &bytes[..bytes.len().min(WIDTH - line.len())];
            let n = if tx {
                part.len()
            } else {
                part.iter()
                    .position(|&b| b == b'\n')
                    .map_or(part.len(), |i| i + 1)
            };
            line.extend_from_slice(&part[..n]);
            bytes = &bytes[n..];
        }
    }
    pub fn locate(&self, sequence: u64) -> Option<Event> {
        self.events
            .lock_recover()
            .iter()
            .find(|e| e.sequence == sequence)
            .cloned()
    }
    pub fn closest(&self, at: Instant) -> Option<Event> {
        self.events
            .lock_recover()
            .iter()
            .min_by_key(|e| e.at.max(at) - e.at.min(at))
            .cloned()
    }
    pub fn recent(&self, filter: &str, limit: usize) -> Vec<Event> {
        self.events
            .lock_recover()
            .iter()
            .rev()
            .filter(|e| filter.is_empty() || String::from_utf8_lossy(&e.bytes).contains(filter))
            .take(limit)
            .cloned()
            .collect()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opt_in_split_lines_binary_and_clear() {
        let t = Trace::default();
        let at = Instant::now();
        t.receive(at, b"private");
        t.set(true);
        t.receive(at, b"OK\nID-");
        t.receive(at + Duration::from_millis(5), b"123\n\0\xff");
        assert_eq!(t.recent("ID-123", 1)[0].at, at);
        assert_eq!(t.recent("", 1)[0].bytes, [0, 255]);
        assert!(t.recent("private", 1).is_empty());
        t.receive(at, &vec![7; LIMIT * WIDTH * 2]);
        assert_eq!(t.recent("", usize::MAX).len(), LIMIT);
        t.set(false);
        assert!(t.recent("", 1).is_empty());
    }
    #[test]
    fn same_packet_lines_are_distinct_and_expired_events_do_not_jump() {
        let t = Trace::default();
        let at = Instant::now();
        t.set(true);
        t.receive(at, b"line one\nline two\n");
        let second = t.recent("two", 1)[0].sequence;
        t.queued_hex(at, b"\0\n\xff");
        let latest = t.recent("", 1).pop().unwrap();
        assert!(latest.tx);
        assert_eq!(latest.bytes, b"\0\n\xff");
        assert_eq!(t.locate(second).unwrap().bytes, b"line two\n");
        t.receive(at, &[b'\n'; LIMIT]);
        assert!(t.locate(second).is_none() && t.clipped());
        t.set(false);
        assert!(!t.clipped());
    }
    #[test]
    fn four_pane_timestamps_are_independent_of_parser_order() {
        let traces: [Trace; 4] = Default::default();
        let start = Instant::now();
        for (i, delay) in [40, 0, 20, 10].into_iter().enumerate() {
            traces[i].set(true);
            traces[i].receive(start + Duration::from_millis(delay), b"other\nboot-42\n");
        }
        let mut hits: Vec<_> = traces
            .iter()
            .enumerate()
            .map(|(i, t)| (t.recent("boot-42", 1)[0].at, i))
            .collect();
        hits.sort();
        assert_eq!(hits.iter().map(|h| h.1).collect::<Vec<_>>(), [1, 3, 2, 0]);
    }
}
