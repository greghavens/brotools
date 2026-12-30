//! Rewind and Fast Forward: how fast they go, and going on by themselves. The
//! buttons on the screen and on control surfaces all wind through here.
//!
//! A press belongs to one wind. Once that is over, for whatever reason, the
//! press is spent until the button is let go. Only the latest press winds.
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
    /// The session it winds in.
    path: PathBuf,
    /// It goes on by itself, forward or not.
    latched: Option<bool>,
    /// Its own seek runs now, which does not end it.
    own: bool,
    /// The latest press, or a later number once that is spent.
    turns: u64,
}
/// A press of a winding button, for as long as that is down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Press(u64);

impl Studio {
    /// Whether it winds this way by itself.
    pub(super) fn latched(&self, forward: bool) -> bool {
        self.winding.latched == Some(forward)
    }
    #[cfg(test)]
    pub(super) fn winding_is_over(&self) -> bool {
        self.winding.latched.is_none()
    }
    /// A button went down, which spends every earlier press. A latched wind
    /// goes on until this press winds.
    pub(super) fn press_to_wind(&mut self) -> Press {
        self.winding.turns += 1;
        if self.winding.latched.is_none() {
            self.winding.at = None;
            self.winding.path.clone_from(&self.path);
        }
        Press(self.winding.turns)
    }
    /// The step of a click, which belongs to its press.
    pub(super) fn click_to_wind(&mut self, to: u64) {
        self.winding.own = true;
        self.action(Action::Seek(to));
        self.winding.own = false;
    }
    /// The button of this press is still down, so many seconds after the last
    /// time. Does nothing for a press that is spent.
    pub(super) fn hold_to_wind(&mut self, press: Press, forward: bool, seconds: f64) {
        if self.winding.turns != press.0 {
            return;
        }
        if self.preferences.winding.latch {
            self.latch_winding(forward);
        } else if !self.wind_by(forward, seconds) {
            self.end_winding();
        }
    }
    /// Something else is asked for, or there is nothing left that way.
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
            self.winding.latched = Some(forward);
            self.winding.path.clone_from(&self.path);
        }
    }
    /// Winds for so many seconds. Returns false if the wind is over: at either
    /// end of the session, at the edge of a loop that plays, or without its
    /// session.
    fn wind_by(&mut self, forward: bool, seconds: f64) -> bool {
        self.catch_up();
        let Some(doc) = &self.doc else { return false };
        if self.winding.path != self.path {
            return false;
        }
        let rate = f64::from(doc.sample_rate.max(1));
        let speed = f64::from(self.preferences.winding.speed) / 100.;
        let step = (seconds * speed * rate) as u64;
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
    /// Runs once a frame. A latched wind goes on, and a dialog or a take ends
    /// every wind.
    pub(super) fn wind_on(&mut self, ctx: &egui::Context, free: bool) {
        if !free || self.taken() {
            return self.end_winding();
        }
        let Some(forward) = self.winding.latched else {
            return;
        };
        let seconds = ctx.input(|i| f64::from(i.stable_dt.min(0.1)));
        if !self.wind_by(forward, seconds) {
            self.end_winding();
        }
        ctx.request_repaint();
    }
}
