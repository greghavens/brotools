//! Rewind and Fast Forward: how fast they go, and going on by themselves. The
//! buttons on the screen and on control surfaces all wind with `wind_by`.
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
#[derive(Default)]
pub(super) struct Winding {
    /// Where the wind has got to, as the cursor may play on meanwhile. None
    /// before its first step.
    at: Option<u64>,
    /// It goes on by itself, forward or not, until its session goes.
    latched: Option<(bool, PathBuf)>,
    /// Its own seek runs now, which does not end it.
    own: bool,
    /// Counts what begins or ends a wind. A button that is still down since
    /// before that begins no other one.
    turns: u64,
}
impl Studio {
    /// Whether it winds this way by itself.
    pub(super) fn latched(&self, forward: bool) -> bool {
        let latched = self.winding.latched.as_ref();
        latched.is_some_and(|l| l.0 == forward)
    }
    #[cfg(test)]
    pub(super) fn winding_is_over(&self) -> bool {
        self.winding.latched.is_none()
    }
    /// A button went down. Returns what a wind that it begins later goes by.
    pub(super) fn hold_to_wind(&mut self) -> u64 {
        if self.winding.latched.is_none() {
            self.winding.at = None;
        }
        self.winding.turns
    }
    /// Whether nothing has begun or ended a wind since then.
    pub(super) fn still_to_wind(&self, turns: u64) -> bool {
        self.winding.turns == turns
    }
    /// Something else is asked for. A button that is held goes on from there.
    pub(super) fn end_winding(&mut self) {
        if !self.winding.own {
            (self.winding.at, self.winding.latched) = (None, None);
            self.winding.turns += 1;
        }
    }
    pub(super) fn latch_winding(&mut self, forward: bool) {
        if self.taken() {
            // Refused like any other move, and told.
            return self.action(Action::Seek(self.cursor));
        }
        if self.doc.is_some() && !self.latched(forward) {
            self.end_winding();
            self.winding.latched = Some((forward, self.path.clone()));
        }
    }
    /// Winds for so many seconds. Returns false if there is nothing left that
    /// way, at either end of the session or the edge of a loop that plays.
    pub(super) fn wind_by(&mut self, forward: bool, seconds: f64) -> bool {
        self.catch_up();
        let rate = self.doc.as_ref().map_or(48_000, |d| d.sample_rate.max(1));
        let speed = f64::from(self.preferences.winding.speed) / 100.;
        let step = (seconds * speed * f64::from(rate)) as u64;
        let at = self.winding.at.unwrap_or(self.cursor);
        if step == 0 {
            return true;
        }
        let mut to = match forward {
            true => (at + step).min(self.end),
            false => at.saturating_sub(step),
        };
        if self.playback.is_some() && !self.paused {
            // As a seek would, which goes nowhere outside.
            to = folded(&self.prepared.0, to);
        }
        let on = if forward { to > at } else { to < at };
        if !on {
            return false;
        }
        self.winding.own = true;
        let done = self.run(Action::Seek(to));
        self.winding.own = false;
        if let Err(e) = done {
            self.status = format!("Error · {e}");
            return false;
        }
        self.winding.at = Some(to);
        true
    }
    /// A latched wind goes on, once a frame. A dialog, a take or another
    /// session ends it.
    pub(super) fn wind_on(&mut self, ctx: &egui::Context, free: bool) {
        let Some((forward, path)) = &self.winding.latched else {
            return;
        };
        let forward = *forward;
        let gone = !free || self.taken() || self.doc.is_none() || *path != self.path;
        let seconds = ctx.input(|i| f64::from(i.stable_dt.min(0.1)));
        if gone || !self.wind_by(forward, seconds) {
            self.end_winding();
        }
        ctx.request_repaint();
    }
}
