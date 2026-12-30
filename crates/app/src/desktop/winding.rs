//! Rewind and Fast Forward: how fast they go, and going on by themselves.
use super::*;

pub(super) const SPEEDS: std::ops::RangeInclusive<u32> = 100..=3200;

/// What the Preferences say about it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Choices {
    /// A press goes on until something else is asked for.
    pub latch: bool,
    /// In percent of normal playback.
    pub speed: u32,
}
impl Default for Choices {
    fn default() -> Self {
        Self {
            latch: false,
            speed: 1000,
        }
    }
}
/// A wind that goes on without a button being held.
pub(super) struct Latched {
    forward: bool,
    /// Where it is itself, as the cursor may play on meanwhile.
    at: Option<u64>,
    /// It ends with its session.
    path: PathBuf,
}
impl Studio {
    /// Frames to wind in this many seconds.
    pub(super) fn wound(&self, seconds: f64) -> u64 {
        let rate = self.doc.as_ref().map_or(48_000, |d| d.sample_rate.max(1));
        (seconds * f64::from(self.preferences.winding.speed) / 100. * f64::from(rate)) as u64
    }
    /// Whether it winds this way by itself.
    pub(super) fn latched(&self, forward: bool) -> bool {
        self.latched.as_ref().is_some_and(|l| l.forward == forward)
    }
    pub(super) fn latch_winding(&mut self, forward: bool) {
        if self.taken() {
            // Refused like any other move, and told.
            return self.action(Action::Seek(self.cursor));
        }
        if self.doc.is_some() && !self.latched(forward) {
            self.latched = Some(Latched {
                forward,
                at: None,
                path: self.path.clone(),
            });
        }
    }
    /// Winds on. A dialog, a take, another session or either end stops it, and
    /// so does whatever else goes through `run`.
    pub(super) fn wind_on(&mut self, ctx: &egui::Context, free: bool) {
        let Some(mut own) = self.latched.take() else {
            return;
        };
        if !free || self.taken() || self.doc.is_none() || own.path != self.path {
            return;
        }
        self.catch_up();
        let step = self.wound(ctx.input(|i| f64::from(i.stable_dt.min(0.1))));
        let at = own.at.unwrap_or(self.cursor);
        let to = match own.forward {
            true => (at + step).min(self.end),
            false => at.saturating_sub(step),
        };
        let over = to == if own.forward { self.end } else { 0 };
        if let Err(e) = self.run(Action::Seek(to)) {
            self.status = format!("Error · {e}");
            return;
        }
        own.at = Some(to);
        self.latched = Some(own).filter(|_| !over);
        ctx.request_repaint();
    }
}
