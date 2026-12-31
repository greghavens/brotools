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
    /// Recordings that were not read in time, and the first place of them.
    gaps: AtomicU64,
    lacked: AtomicU64,
}

impl Notices {
    #[cfg(test)]
    pub fn xruns(&self) -> u64 {
        self.xruns.load(Relaxed)
    }
    /// So many of one kind at once.
    pub fn add(&self, kind: ErrorKind, count: u64, frame: u64) -> bool {
        match kind {
            ErrorKind::Xrun => {
                let _ = self
                    .first
                    .compare_exchange(0, frame.saturating_add(1), Relaxed, Relaxed);
                self.xruns.fetch_add(count, Release);
            }
            ErrorKind::DeviceChanged => {
                self.changes.fetch_add(count, Relaxed);
            }
            ErrorKind::RealtimeDenied => self.denied.store(true, Relaxed),
            _ => return false,
        }
        true
    }
    pub fn lack(&self, count: u64, frame: u64) {
        let first = frame.saturating_add(1);
        let _ = self.lacked.compare_exchange(0, first, Relaxed, Relaxed);
        self.gaps.fetch_add(count, Release);
    }
    // Only call from the control thread.
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        let count = self.xruns.load(Acquire);
        if count > 0 {
            let first = self.first.load(Relaxed).saturating_sub(1);
            parts.push(format!("{count} xrun(s), possible gap near frame {first}"));
        }
        let gaps = self.gaps.load(Acquire);
        if gaps > 0 {
            let first = self.lacked.load(Relaxed).saturating_sub(1);
            parts.push(format!(
                "the disk was too slow {gaps} time(s), silence near frame {first}"
            ));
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
        assert!(n.add(ErrorKind::RealtimeDenied, 1, 0));
        assert!(n.add(ErrorKind::DeviceChanged, 1, 4));
        assert!(n.add(ErrorKind::Xrun, 1, 64));
        assert!(n.add(ErrorKind::Xrun, 1, 128));
        assert!(!n.add(ErrorKind::DeviceNotAvailable, 1, 256));
        assert!(!n.add(ErrorKind::StreamInvalidated, 1, 256));
        let s = n.summary();
        assert!(
            s.contains("2 xrun")
                && s.contains("frame 64")
                && s.contains("1 device change")
                && s.contains("denied")
        );
    }
}
