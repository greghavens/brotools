//! Callback-safe reporting for CPAL notifications that leave a stream active.
use super::*;
use cpal::ErrorKind;
use std::sync::atomic::Ordering::{Acquire, Release};

#[derive(Default)]
pub(super) struct Notices {
    xruns: AtomicU64,
    first: AtomicU64,
    changes: AtomicU64,
    denied: AtomicBool,
}

impl Notices {
    #[cfg(test)]
    pub fn xruns(&self) -> u64 {
        self.xruns.load(Relaxed)
    }
    pub fn recoverable(&self, kind: ErrorKind, frame: u64) -> bool {
        match kind {
            ErrorKind::Xrun => {
                let _ = self
                    .first
                    .compare_exchange(0, frame.saturating_add(1), Relaxed, Relaxed);
                self.xruns.fetch_add(1, Release);
            }
            ErrorKind::DeviceChanged => {
                self.changes.fetch_add(1, Relaxed);
            }
            ErrorKind::RealtimeDenied => self.denied.store(true, Relaxed),
            _ => return false,
        }
        true
    }
    // Only call from the control thread.
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        let count = self.xruns.load(Acquire);
        if count > 0 {
            let first = self.first.load(Relaxed).saturating_sub(1);
            parts.push(format!("{count} xrun(s), possible gap near frame {first}"));
        }
        let changes = self.changes.load(Relaxed);
        if changes > 0 {
            parts.push(format!("{changes} device change(s)"));
        }
        if self.denied.load(Relaxed) {
            parts.push("real-time scheduling denied".to_owned());
        }
        parts.join(" · ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn notices_keep_first_position_and_distinguish_disconnects() {
        let n = Notices::default();
        assert!(n.recoverable(ErrorKind::RealtimeDenied, 0));
        assert!(n.recoverable(ErrorKind::DeviceChanged, 4));
        assert!(n.recoverable(ErrorKind::Xrun, 64));
        assert!(n.recoverable(ErrorKind::Xrun, 128));
        assert!(!n.recoverable(ErrorKind::DeviceNotAvailable, 256));
        assert!(!n.recoverable(ErrorKind::StreamInvalidated, 256));
        let s = n.summary();
        assert!(
            s.contains("2 xrun")
                && s.contains("frame 64")
                && s.contains("1 device change")
                && s.contains("denied")
        );
    }
}
