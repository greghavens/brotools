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
    /// The marker was moved in a pause. Playback goes on from there.
    pub sought: bool,
    /// It has unlinked the selections, and links them again in the end.
    pub links: bool,
}
impl Dynamic {
    /// Another session, whose insertion is here.
    pub fn reset(&mut self, at: u64) {
        *self = Self {
            on: self.on,
            links: self.links,
            at,
            ..Self::default()
        };
    }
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
    pub(super) fn choose_scrolling(&mut self, mode: scrolling::Mode) {
        if mode == scrolling::Mode::Center && self.dynamic.on {
            self.turn_dynamic();
            if self.dynamic.on {
                return;
            }
        }
        self.scrolling.mode = mode;
        self.scrolling.resume();
    }
    pub(super) fn turn_dynamic(&mut self) {
        if self.tape.live.is_some() {
            self.status = format!("Error · {}", live::BUSY);
            return;
        }
        if !self.dynamic.on && self.scrolling.mode == scrolling::Mode::Center {
            self.choose_scrolling(scrolling::Mode::Still);
        }
        self.dynamic.on ^= true;
        self.keep_dynamic();
        self.dynamic.sought = false;
        if self.dynamic.on {
            self.dynamic.links = self.split.is_none();
            self.unlink();
            // While it plays the insertion is where it goes back to.
            let own = self.began.filter(|_| self.is_under_way());
            self.dynamic.at = own.unwrap_or(self.cursor);
            self.dynamic.seen = self.timeline_range();
            match self.loopable() {
                Some(range) => self.cycle.recall(Some(range)),
                // Without a selection all of the session would play again and again.
                None => {
                    let kept = self.cycle.kept(self.end);
                    self.cycle.enabled |= kept;
                }
            }
        }
        if !self.dynamic.on && std::mem::take(&mut self.dynamic.links) && self.split.is_some() {
            self.turn_link();
        }
        self.take_loop();
    }
    /// It plays, or is in a pause.
    fn is_under_way(&self) -> bool {
        self.playback.is_some() || self.aside
    }
    /// Has what plays go on with the loop as it is now, and not end with a selection that
    /// was played by itself.
    pub(super) fn take_loop(&mut self) {
        if self.alone.is_some() {
            // That plays what it was given. The loop is for what comes after it.
            return;
        }
        let part = self.part.take();
        if self.paused || self.aside {
            // It is prepared anew once it goes on.
            return self.lend_output();
        }
        let fits = self.prepared.0 == self.looped(self.cursor);
        if self.playback.is_some() && (part.is_some() || !fits) && !self.prepare_again() {
            self.part = part;
        }
    }
    /// Where the transport is, for whatever moves it from there.
    pub(super) fn whence(&self) -> u64 {
        match self.dynamic.on && (!self.is_under_way() || self.dynamic.sought) {
            true => self.dynamic.at,
            false => self.cursor,
        }
    }
    /// The loop for playback from here. The marker can be behind it, and then it plays on.
    pub(super) fn looped(&self, from: u64) -> Option<Range<u64>> {
        if let Some(alone) = &self.alone {
            return alone.looped(self.end);
        }
        let own = self.cycle.active();
        let own = own.filter(|_| !self.sync.leads());
        own.filter(|r| !self.dynamic.on || from < r.end)
    }
    /// Puts the insertion there. Playback goes on, and comes back to that.
    pub(super) fn place_insertion(&mut self, frame: u64) {
        let frame = frame.min(self.end);
        self.editors.mark = None;
        if !self.preferences.stays {
            self.dynamic.at = frame;
            self.dynamic.sought = self.paused || self.aside;
        }
        if self.is_under_way() {
            self.began = Some(frame);
        } else {
            self.cursor = frame;
            self.settle_point();
        }
    }
    /// Puts the marker there while nothing plays. Returns false if something does.
    pub(super) fn move_marker(&mut self, frame: u64) -> bool {
        let still = self.playback.is_none() || self.paused;
        if still {
            self.dynamic.at = frame.min(self.end);
            self.dynamic.sought = self.is_under_way();
        }
        still
    }
    /// Has playback go on from there. What was written up to now is settled by then.
    /// Returns whether that is done, and else what plays can go there by itself.
    pub(super) fn relocate(&mut self, frame: u64) -> Result<bool> {
        let at = frame.min(self.end);
        self.dynamic.at = at;
        if at >= self.end {
            self.cursor = at;
            self.end_playback("End of session");
            return Ok(true);
        }
        let new = self.looped(at);
        if self.prepared.0 == new && new.is_none_or(|r| r.contains(&at)) {
            return Ok(false);
        }
        self.sync.jumped = true;
        self.play_marker(false).map(|()| true)
    }
    /// Plays from the marker, in place of whatever played or was in a pause. The insertion
    /// stays, and playback goes back to it. With `fresh` that is a new start, with all that
    /// comes ahead of one.
    pub(super) fn play_marker(&mut self, fresh: bool) -> Result<()> {
        let Some(doc) = self.doc.clone().filter(|_| self.end > 0) else {
            return Ok(());
        };
        let under_way = self.is_under_way();
        let rest = self.began.filter(|_| under_way).unwrap_or(self.cursor);
        let at = match self.dynamic.at {
            at if at < self.end => at,
            _ => 0,
        };
        self.click.records = false;
        if fresh {
            self.come_back(false);
        }
        let mut p = self.player(&doc)?;
        self.alone = None;
        let looped = self.looped(at);
        p.set_loop(looped.clone())?;
        match &looped {
            Some(range) if at < range.start => p.approach(at),
            Some(_) => p.seek(at),
            None => p.seek(at.saturating_sub(self.rolls.active()[0] * u64::from(fresh))),
        }
        self.quiet_auditions();
        let count = match fresh {
            true => self.count_in(&doc, p.position()),
            false => Default::default(),
        };
        if fresh {
            self.riding.start_over();
        }
        (self.part, self.began) = (None, None);
        self.release("Stopped");
        self.set_out_from(at);
        if let Err(e) = self.roll(p, None, count, looped) {
            self.cursor = rest;
            return Err(e);
        }
        self.began = Some(rest);
        // It can be over before the next frame.
        self.scrolling.watch(true);
        Ok(())
    }
    /// The marker and the loop go along with a new selection.
    pub(super) fn poll_dynamic(&mut self) {
        if std::mem::take(&mut self.dynamic.plays) && (self.playback.is_none() || self.paused) {
            self.action(Action::Play);
        }
        if !self.dynamic.on || self.drag.is_some() || self.tape.live.is_some() {
            return;
        }
        let range = self.timeline_range();
        if range == self.dynamic.seen {
            return;
        }
        self.dynamic.seen.clone_from(&range);
        let Some(range) = range else { return };
        if !self.preferences.stays {
            self.dynamic.at = range.start;
            self.dynamic.sought = (self.paused || self.aside) && self.alone.is_none();
        }
        if let Some(own) = self.loopable().filter(|_| self.cycle.enabled) {
            let start = own.start;
            self.cycle.recall(Some(own));
            if self.preferences.jump
                && self.playback.is_some()
                && !self.paused
                && self.alone.is_none()
                && !self.sync.leads()
            {
                let marker = self.dynamic.at;
                self.dynamic.at = start;
                self.sync.jumped = true;
                let result = self.play_marker(false);
                self.dynamic.at = marker;
                if let Err(e) = result {
                    self.status = format!("Error · {e}");
                }
                return;
            }
            // What plays goes on, and into the new loop once it gets there.
            self.take_loop();
        }
    }
    /// The point of the keypad and then an arrow.
    pub(super) fn dynamic_keys(&mut self, ctx: &egui::Context) -> bool {
        use egui::{Key, Modifiers};
        if !self.dynamic.on || !self.keypad.pointed(ctx.input(|i| i.time)) {
            return false;
        }
        let range = self.timeline_range();
        let insertion = self.began.unwrap_or(self.cursor);
        let start = range.as_ref().map_or(insertion, |r| r.start);
        let end = range.as_ref().map_or(insertion, |r| r.end);
        for (key, to) in [
            (Key::ArrowLeft, start),
            (Key::ArrowRight, end),
            (Key::ArrowDown, self.edited().start),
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
