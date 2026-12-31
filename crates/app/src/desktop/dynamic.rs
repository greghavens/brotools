//! Dynamic Transport: playback starts from a marker of its own, wherever the insertion
//! and the selection are.
use super::*;
use std::ops::Range;

pub(super) const FOLLOWS: &str = "Play Start Marker Follows Timeline Selection";

#[derive(Default)]
pub(super) struct Dynamic {
    pub on: bool,
    /// The Play Start Marker.
    pub at: u64,
    /// The selection as it was looked at last.
    seen: Option<Range<u64>>,
    /// A double-click on its strip.
    plays: bool,
    /// Playback only goes on elsewhere, so nothing is counted off.
    pub moves: bool,
}
impl Dynamic {
    /// The strip below the main ruler. Returns where the marker is to go.
    pub fn strip(
        &mut self,
        ui: &egui::Ui,
        (strip, end): (Rect, u64),
        x: impl Fn(u64) -> f32,
        frame: impl Fn(f32) -> u64,
    ) -> Option<u64> {
        let press = ui.interact(
            strip,
            ui.id().with("play start"),
            egui::Sense::click_and_drag(),
        );
        let to = press.interact_pointer_pos().map(|p| {
            let x = p.x.clamp(strip.left(), strip.right());
            frame(x).min(end)
        });
        let at = x(to.filter(|_| press.dragged()).unwrap_or(self.at));
        let ink = C::from_rgb(82, 150, 255);
        let corners = vec![
            pos2(at - 6., strip.top() + 3.),
            pos2(at + 6., strip.top() + 3.),
            pos2(at, strip.bottom() - 2.),
        ];
        let p = ui.painter_at(strip);
        p.add(egui::Shape::convex_polygon(corners, ink, Stroke::NONE));
        self.plays |= press.double_clicked();
        let done = press.clicked() || press.drag_stopped();
        to.filter(|_| done)
    }
}
impl Studio {
    pub(super) fn turn_dynamic(&mut self) {
        self.dynamic.on ^= true;
        if !self.dynamic.on {
            return;
        }
        // While it plays the insertion is where it goes back to.
        let playing = self.playback.is_some() || self.aside;
        let own = self.began.filter(|_| playing);
        self.dynamic.at = own.unwrap_or(self.cursor);
        self.dynamic.seen = self.time_range();
        match self.loopable() {
            Some(range) => self.cycle.recall(Some(range)),
            // Without a selection all of the session would play again and again.
            None => {
                let kept = self.cycle.kept(self.end);
                self.cycle.enabled |= kept;
            }
        }
    }
    /// Where the transport is, for whatever moves it from there.
    pub(super) fn whence(&self) -> u64 {
        match self.dynamic.on && self.playback.is_none() && !self.aside {
            true => self.dynamic.at,
            false => self.cursor,
        }
    }
    /// The loop for playback from here. The marker can be behind it, and then it plays on.
    pub(super) fn looped(&self, from: u64) -> Option<Range<u64>> {
        let own = self.cycle.active();
        own.filter(|r| !self.dynamic.on || from < r.end)
    }
    /// Puts the insertion there. Playback goes on, and comes back to that.
    pub(super) fn place_insertion(&mut self, frame: u64) {
        let frame = frame.min(self.end);
        self.editors.mark = None;
        if !self.preferences.stays {
            self.dynamic.at = frame;
        }
        if self.playback.is_some() || self.aside {
            self.began = Some(frame);
        } else {
            self.cursor = frame;
            self.settle_point();
        }
    }
    /// Puts the marker there. Returns whether nothing else is left to do.
    pub(super) fn move_marker(&mut self, frame: u64) -> Result<bool> {
        self.dynamic.at = frame.min(self.end);
        if self.playback.is_none() && !self.aside {
            return Ok(true);
        }
        let inside = |r: &Range<u64>| r.contains(&self.dynamic.at);
        let fits = match (&self.prepared.0, self.looped(self.dynamic.at)) {
            (Some(own), Some(new)) => *own == new && inside(own),
            (own, new) => *own == new,
        };
        if self.paused || self.aside || fits {
            return Ok(false);
        }
        // What plays has another loop, or none, so another one has to take its place.
        let (at, rest) = (self.dynamic.at, self.began.take());
        self.end_playback("Stopped");
        (self.dynamic.at, self.cursor) = (at, rest.unwrap_or(self.cursor));
        self.dynamic.moves = true;
        let done = self.turn_playback();
        self.dynamic.moves = false;
        done.map(|()| true)
    }
    /// The marker and the loop go along with a new selection.
    pub(super) fn poll_dynamic(&mut self) {
        if std::mem::take(&mut self.dynamic.plays) && (self.playback.is_none() || self.paused) {
            self.action(Action::Play);
        }
        if !self.dynamic.on || self.drag.is_some() || self.tape.live.is_some() {
            return;
        }
        let range = self.time_range();
        if range == self.dynamic.seen {
            return;
        }
        self.dynamic.seen.clone_from(&range);
        let Some(range) = range else { return };
        if !self.preferences.stays {
            self.dynamic.at = range.start;
        }
        if let Some(own) = self.loopable().filter(|_| self.cycle.enabled) {
            self.cycle.recall(Some(own));
            // What plays goes on, and into the new loop once it gets there.
            self.prepare_again();
        }
    }
    /// The point of the keypad and then an arrow.
    pub(super) fn dynamic_keys(&mut self, ctx: &egui::Context) -> bool {
        use egui::{Key, KeyboardShortcut, Modifiers};
        if let Some(start) = edit_menus::START {
            let keys = KeyboardShortcut::new(Modifiers::COMMAND | start, Key::P);
            if ctx.input_mut(|i| i.consume_shortcut(&keys)) {
                self.turn_dynamic();
                return true;
            }
        }
        if !self.dynamic.on || !self.keypad.pointed(ctx.input(|i| i.time)) {
            return false;
        }
        let range = self.time_range();
        let insertion = self.began.unwrap_or(self.cursor);
        let start = range.as_ref().map_or(insertion, |r| r.start);
        let end = range.as_ref().map_or(insertion, |r| r.end);
        for (key, to) in [
            (Key::ArrowLeft, start),
            (Key::ArrowRight, end),
            (Key::ArrowDown, start),
            (Key::ArrowUp, self.cursor),
        ] {
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, key)) {
                self.keypad.point_done();
                self.action(Action::Seek(to));
                return true;
            }
        }
        false
    }
}
