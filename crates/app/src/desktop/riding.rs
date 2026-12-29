//! Faders that are moved while the session plays, and what that writes.
use super::*;
use brotools_engine::{Attribute, AutomationMode, Control, Track};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
};

/// A fader that is being written.
struct Hold {
    /// Without the VCA masters above it.
    level: f32,
    /// Frames and levels so far.
    ride: Vec<(u64, f32)>,
    /// Someone has a hand on it.
    hand: bool,
}
impl Hold {
    fn note(&mut self, at: u64) {
        match self.ride.last_mut() {
            Some(last) if last.0 >= at => last.1 = self.level,
            _ => self.ride.push((at, self.level)),
        }
    }
}
#[derive(Default)]
pub(super) struct Riding {
    held: BTreeMap<usize, Hold>,
    /// Written since the stream was prepared, so its own curves are old and
    /// these faders are led from here.
    led: BTreeSet<usize>,
    /// Where the last look at the transport found it.
    at: u64,
}
impl Riding {
    /// A new stream knows all that was written.
    pub fn fresh(&mut self) {
        self.led.clear();
    }
    fn own(&self, doc: &Session, i: usize, at: u64) -> f32 {
        let held = self.held.get(&i).map(|h| h.level);
        held.unwrap_or_else(|| doc.tracks[i].level_at(at))
    }
    /// Where a fader stands at this moment, moved by its automation, by a hand
    /// and by the VCA masters above it.
    pub fn fader(&self, doc: &Session, i: usize, at: u64) -> f32 {
        doc.fader_with(i, |n| self.own(doc, n, at))
    }
    /// A track with its fader there.
    pub fn shown<'a>(&self, doc: &'a Session, i: usize, at: u64) -> Cow<'a, Track> {
        let mut track = groups::shown(doc, i);
        let gain = self.fader(doc, i, at);
        if track.gain != gain {
            track.to_mut().gain = gain;
        }
        track
    }
    /// The hands are off all faders.
    pub fn let_go(&mut self) {
        self.held.values_mut().for_each(|h| h.hand = false);
    }
}
/// The volume is written for as long as a hand is on it, and no longer.
fn brief(mode: AutomationMode) -> bool {
    matches!(mode, AutomationMode::Touch | AutomationMode::TouchLatch)
}

impl Studio {
    /// Automation is written while the session plays. A take has its own plans
    /// for the session, so nothing is written during one.
    fn rides(&self) -> bool {
        let counting = |p: &Playback| p.ctrl.waits.load(Relaxed) > 0;
        let plays = self.playback.as_ref().is_some_and(|p| !counting(p));
        plays && !self.paused && self.tape.live.is_none()
    }
    /// A hand is on this fader, which moves its group too.
    pub(super) fn touch(&mut self, i: usize) {
        let Some(doc) = self.doc.as_ref().filter(|_| self.rides()) else {
            return;
        };
        for n in doc.followers(i, Attribute::Volume) {
            if !doc.tracks[n].props.automation.mode.writes() {
                continue;
            }
            let (at, level) = (self.cursor, self.riding.own(doc, n, self.cursor));
            let hold = self.riding.held.entry(n).or_insert_with(|| Hold {
                level,
                ride: vec![(at, level)],
                hand: true,
            });
            hold.hand = true;
        }
    }
    /// Move a fader and its group to what the mixer shows as `goal`.
    pub(super) fn turn_volume(&mut self, i: usize, goal: f32) -> Result<()> {
        self.touch(i);
        let Some(doc) = &mut self.doc else {
            return Ok(());
        };
        // The group moves from where its faders are now.
        let mut moved = doc.clone();
        for (n, track) in moved.tracks.iter_mut().enumerate() {
            let level = self.riding.own(doc, n, self.cursor);
            track.stand(level);
        }
        moved.turn(i, Control::Volume, goal, false)?;
        let mut kept = None;
        for n in doc.followers(i, Attribute::Volume) {
            let level = moved.tracks[n].level();
            let track = &mut doc.tracks[n];
            if let Some(hold) = self.riding.held.get_mut(&n) {
                hold.level = level;
                hold.note(self.cursor);
            } else if track.is_ridden() {
                kept = kept.or((level != track.level_at(self.cursor)).then_some(n));
                continue;
            } else {
                track.set_level(level);
            }
            track.props.over.clone_from(&moved.tracks[n].props.over);
        }
        if let Some(n) = kept {
            let how = match self.tape.live {
                Some(_) => "It cannot be written during a recording",
                None => "Write it in touch, latch or write mode while playing",
            };
            let name = &doc.tracks[n].name;
            self.status = format!("{name} follows its volume automation · {how}");
        }
        Ok(())
    }
    /// Look after the faders, with the transport at `cursor`.
    pub(super) fn ride(&mut self) {
        if !self.rides() {
            return;
        }
        let at = self.cursor;
        if at < self.riding.at {
            // A loop begins again, and with it another pass.
            self.end_pass();
        }
        self.riding.at = at;
        let Some(doc) = &self.doc else { return };
        for (i, track) in doc.tracks.iter().enumerate() {
            let props = &track.props;
            if props.automation.mode == AutomationMode::Write && props.folder.is_none() {
                let level = self.riding.own(doc, i, at);
                self.riding.held.entry(i).or_insert_with(|| Hold {
                    level,
                    ride: vec![],
                    hand: false,
                });
            }
        }
        self.riding.held.values_mut().for_each(|h| h.note(at));
        let over = self.riding.held.iter().filter(|(i, h)| {
            let track = doc.tracks.get(**i);
            !h.hand && track.is_none_or(|t| brief(t.props.automation.mode))
        });
        let over = over.map(|(&i, _)| i).collect::<Vec<_>>();
        if !over.is_empty() {
            self.write_rides(&over);
        }
        self.lead();
    }
    /// The stream gets the faders that its own curves know nothing about.
    fn lead(&self) {
        let (Some(play), Some(doc)) = (&self.playback, &self.doc) else {
            return;
        };
        let own = self.riding.held.keys().chain(&self.riding.led);
        let reached = doc.led_by(&own.copied().collect());
        for i in 0..doc.tracks.len() {
            let level = self.riding.fader(doc, i, self.cursor);
            play.mixer.hold(i, level, reached.contains(&i));
        }
    }
    /// Put every open move into the session, ahead of an edit.
    pub(super) fn land_rides(&mut self) {
        let all = self.riding.held.keys().copied().collect::<Vec<_>>();
        if !all.is_empty() {
            self.write_rides(&all);
        }
    }
    /// The transport stopped, or a loop came round.
    pub(super) fn end_pass(&mut self) {
        self.land_rides();
        self.riding.at = 0;
        let Some(doc) = &mut self.doc else { return };
        // Another pass in write mode would erase this one.
        for track in &mut doc.tracks {
            let mode = &mut track.props.automation.mode;
            if *mode == AutomationMode::Write {
                *mode = AutomationMode::Touch;
                self.recovery.changed();
            }
        }
    }
    /// One undo step for these faders.
    fn write_rides(&mut self, which: &[usize]) {
        self.settle_mix();
        let Some(doc) = &mut self.doc else { return };
        let before = doc.clone();
        for i in which {
            let Some(hold) = self.riding.held.remove(i) else {
                continue;
            };
            if let Err(e) = write(doc, *i, &hold) {
                self.status = format!("Error · {e}");
            }
            self.riding.led.insert(*i);
        }
        if *doc != before {
            self.history.record(before);
            self.recovery.changed();
            self.status = "Volume automation written".into();
        }
        self.mix();
    }
    /// An edit is replacing the session without having asked for these moves.
    /// They become part of it.
    pub(super) fn carry_rides(&mut self, next: &mut Session, same: bool) {
        let held = std::mem::take(&mut self.riding.held);
        let Some(old) = self.doc.as_ref().filter(|_| same && !held.is_empty()) else {
            return;
        };
        let places = solo::Solo::places(old, next);
        for (i, hold) in held {
            if let Some(n) = places.get(i).copied().flatten()
                && let Err(e) = write(next, n, &hold)
            {
                self.status = format!("Error · {e}");
            }
        }
    }
    /// Choose what the automation of a track and its group does.
    pub(super) fn set_automation(&mut self, i: usize, mode: AutomationMode) -> Result<()> {
        // Another mode ends what is being written.
        self.commit_pending_mix();
        let before = self.doc.clone().ok_or("open a session")?;
        let mut next = before.clone();
        next.set_automation(i, mode, self.cursor)?;
        if next == before {
            return Ok(());
        }
        let moves = |t: &Track| {
            let sends = &t.routing.sends;
            let own = !t.gain_points.is_empty() || !t.pan_points.is_empty();
            own || sends
                .iter()
                .any(|s| !s.gain_points.is_empty() || !s.pan_points.is_empty())
        };
        let mut pairs = before.tracks.iter().zip(&next.tracks);
        let heard = pairs.any(|(a, b)| a.is_automation_off() != b.is_automation_off() && moves(a));
        if heard {
            let kept = (self.selection, self.span.clone(), self.paste_target);
            self.editing.carry = true;
            let done = self.refresh(next, self.path.clone(), self.pool.clone());
            self.editing.carry = false;
            done?;
            (self.selection, self.span, self.paste_target) = kept;
            if let Some(track) = self.selection.map(|s| s.0).or(self.paste_target) {
                self.board.pick(track);
            }
        } else {
            self.doc = Some(next);
            self.recovery.changed();
            self.mix();
        }
        self.history.record(before);
        self.status = format!("Automation · {}", mode.name());
        Ok(())
    }
}
/// The fader returns to its earlier automation within a quarter of a second.
fn write(doc: &mut Session, i: usize, hold: &Hold) -> Result<()> {
    let back = u64::from(doc.sample_rate) / 4;
    let track = doc.tracks.get_mut(i).ok_or("unknown track")?;
    track.write_volume(&hold.ride, back)
}

#[cfg(test)]
#[path = "riding_tests.rs"]
mod tests;
