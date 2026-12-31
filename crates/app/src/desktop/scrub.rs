//! The Scrubber: one or two tracks are heard under the hand, forwards and backwards.
//! Shuttle Lock plays them at a speed that a key says.
use super::*;
use brotools_engine::{Aim, Kind, MOST_SHUTTLE};

pub(super) const FOLLOWS: &str = "Edit Insertion Follows Scrub/Shuttle";
/// Points from where the mouse went down for each time as fast as recorded.
const EACH: f32 = 60.;
/// Points beside the edge between two tracks that stand for both.
const EDGE: f32 = 7.;

pub(super) struct Scrub {
    aim: Arc<Aim>,
    /// None in tests without sound.
    play: Option<Playback>,
    /// The first of them is where the hand is.
    tracks: Vec<usize>,
    /// Where the mouse went down and where it was last.
    from: f32,
    last: f32,
    /// The frame that belongs to that.
    place: f64,
    /// The speed of Shuttle Lock, which goes on without a hand.
    lock: Option<f64>,
}
impl Scrub {
    pub fn heard(&self) -> u64 {
        self.aim.heard()
    }
}
/// The speeds of the keys from 1 to 9. The slowest are in the middle.
fn locked(digit: u8) -> f64 {
    match digit {
        0 => 0.,
        1..=4 => -f64::from(1 << (4 - digit)),
        _ => f64::from(1 << (digit - 5)).min(MOST_SHUTTLE),
    }
}
/// The tracks that a press here is for, with that under it first. `rows` are all that show.
pub(super) fn under(
    rows: &[(usize, Rect)],
    i: usize,
    at: egui::Pos2,
    span: Option<&tools::Span>,
    second: Option<u64>,
) -> Vec<usize> {
    let chosen = |s: &&tools::Span| {
        let at = second.is_some_and(|at| s.range().contains(&at));
        at && s.tracks().contains(&i)
    };
    if let Some(span) = span.filter(chosen) {
        let all = rows.iter().map(|r| r.0);
        let all = all.filter(|i| span.tracks().contains(i));
        return all.collect();
    }
    let Some(n) = rows.iter().position(|r| r.0 == i) else {
        return vec![i];
    };
    let row = rows[n].1;
    let next = match at.y {
        y if y > row.bottom() - EDGE => rows.get(n + 1),
        y if y < row.top() + EDGE => n.checked_sub(1).and_then(|n| rows.get(n)),
        _ => None,
    };
    std::iter::once(i).chain(next.map(|r| r.0)).collect()
}

impl Studio {
    /// Begins at this frame. Only tracks of recordings are heard, and no more than two.
    pub(super) fn begin_scrub(&mut self, tracks: Vec<usize>, x: f32, at: u64) -> Result<()> {
        if self.recording.is_some() || self.tape.live.is_some() {
            return Err(live::BUSY.into());
        }
        let doc = self.doc.clone().ok_or("open a session")?;
        let audio = |i: &usize| doc.tracks.get(*i).is_some_and(|t| t.kind() == Kind::Audio);
        let mut tracks = tracks.into_iter().filter(audio).collect::<Vec<_>>();
        tracks.truncate(2);
        if tracks.is_empty() {
            return Err("only audio tracks can be scrubbed".into());
        }
        let aim = Arc::new(Aim::new(at));
        let player = self.sounding(|s| doc.scrub(&s.path, &mut s.pool, &tracks, &aim))?;
        self.quiet_auditions();
        let play = match self.deaf() {
            true => None,
            false => Some(self.start_audition(player)?),
        };
        self.scrub = Some(Scrub {
            aim,
            play,
            tracks,
            from: x,
            last: x,
            place: at as f64,
            lock: None,
        });
        Ok(())
    }
    /// The hand is here now. One point of the screen has so many frames.
    pub(super) fn move_scrub(&mut self, x: f32, frames: f64, keys: egui::Modifiers) {
        let end = self.end as f64;
        let Some(own) = self.scrub.as_mut().filter(|s| s.lock.is_none()) else {
            return;
        };
        let by = f64::from(x - std::mem::replace(&mut own.last, x)) * frames;
        if keys.alt {
            own.aim.run(f64::from((x - own.from) / EACH));
            // From here on again without the key.
            own.place = own.heard() as f64;
            return;
        }
        let fine = if keys.command { 0.1 } else { 1. };
        own.place = (own.place + by * fine).clamp(0., end);
        own.aim.follow(own.place);
    }
    /// Fades it out. Returns where it was, and its first track.
    pub(super) fn hush_scrub(&mut self) -> Option<(usize, u64)> {
        let own = self.scrub.take()?;
        let at = match &own.play {
            Some(_) => own.heard(),
            None => own.place as u64,
        };
        if let Some(play) = own.play {
            play.ctrl.retire.store(true, Relaxed);
            self.editors.ringing.push((play, Instant::now()));
        }
        Some((own.tracks[0], at.min(self.end)))
    }
    /// The insertion goes to where it stops, or the selection up to there.
    pub(super) fn end_scrub(&mut self, extends: bool) {
        let Some((track, at)) = self.hush_scrub() else {
            return;
        };
        if extends {
            let old = self.span.take().map(|s| s.leave_lane(self.end));
            let mut span = old.unwrap_or_else(|| tools::Span::new(track, self.cursor));
            span.extend(track, at);
            self.selection = None;
            let start = span.range().start;
            self.span = Some(span);
            self.action(Action::Place(start));
        } else if self.preferences.usual.scrubs {
            self.selection = None;
            self.span = Some(tools::Span::new(track, at));
            self.action(Action::Place(at));
        }
    }
    /// It was ended from elsewhere, or its output is lost.
    pub(super) fn poll_scrub(&mut self, ctx: &egui::Context) {
        let Some(own) = &self.scrub else { return };
        let over = |p: &Playback| p.failed() || p.ctrl.done.load(Relaxed);
        if own.play.as_ref().is_some_and(over) {
            self.scrub = None;
        } else {
            ctx.request_repaint();
        }
    }
    /// Shuttle Lock: the Start key with a digit of the keypad, then more digits, plus
    /// and minus. The space bar and Escape end it.
    pub(super) fn shuttle_keys(&mut self, ctx: &egui::Context) -> bool {
        use egui::{Key, Modifiers};
        let lock = self.scrub.as_ref().and_then(|s| s.lock);
        if lock.is_some() {
            let gone = |key| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, key));
            if gone(Key::Space) || gone(Key::Escape) {
                self.end_scrub(false);
                return true;
            }
        }
        let Some(start) = edit_menus::START else {
            return false;
        };
        let speed = match (keypad::started(ctx, start, lock.is_some()), lock) {
            (Some(digit), _) => locked(digit),
            (None, Some(now)) => {
                let side = |key, sign: f64| {
                    let hit = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, key));
                    hit.then_some(now.abs() * sign)
                };
                let side = side(Key::Plus, 1.).or_else(|| side(Key::Minus, -1.));
                let Some(speed) = side else { return false };
                speed
            }
            _ => return false,
        };
        if lock.is_none() {
            let own = self.span.as_ref().map(|s| s.tracks().collect::<Vec<_>>());
            let own = own.unwrap_or_else(|| self.chosen().into_iter().collect());
            let shown = |i: &usize| self.doc.as_ref().is_some_and(|d| board::seen(d, *i));
            let own = own.into_iter().filter(shown).collect();
            if let Err(e) = self.begin_scrub(own, 0., self.cursor) {
                self.status = format!("Error · {e}");
                return true;
            }
        }
        if let Some(own) = &mut self.scrub {
            own.aim.run(speed);
            own.lock = Some(speed);
        }
        true
    }
}

#[cfg(test)]
#[path = "scrub_tests.rs"]
mod tests;
