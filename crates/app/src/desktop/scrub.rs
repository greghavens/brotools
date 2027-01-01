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
    held: bool,
    trim: Option<Trim>,
}
struct Trim {
    targets: Vec<(usize, usize)>,
    zone: tools::Zone,
    revision: clip_list::Revision,
    frames: f64,
}
impl Scrub {
    pub fn heard(&self) -> u64 {
        self.aim.heard()
    }
}
/// The speeds of the keys from 1 to 9. The slowest are in the middle.
fn speed(digit: u8, lock_percent: u16) -> f64 {
    match digit {
        0 => 0.,
        9 => f64::from(lock_percent.clamp(50, 800)) / 100.,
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
        self.begin_aim(tracks, x, Aim::new(at), None)
    }
    pub(super) fn begin_scrub_trim(
        &mut self,
        tracks: Vec<usize>,
        x: f32,
        at: u64,
        flip: bool,
        frames: f64,
    ) -> Result<()> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let mut targets = Vec::new();
        for i in tracks {
            let track = &doc.tracks[i];
            if track.kind() == Kind::Audio
                && let Some(j) = edits::top(&track.clips, at)
            {
                targets.push((i, j));
            }
        }
        let &(track, clip) = targets
            .first()
            .ok_or("choose an audio clip to scrub trim")?;
        let clip = &doc.tracks[track].clips[clip];
        let left = at < clip.start + clip.frames / 2;
        let zone = if left ^ flip {
            tools::Zone::TrimStart
        } else {
            tools::Zone::TrimEnd
        };
        let revision = self.revision();
        self.begin_scrub(targets.iter().map(|p| p.0).collect(), x, at)?;
        if let Some(own) = &mut self.scrub {
            own.trim = Some(Trim {
                targets,
                zone,
                revision,
                frames,
            });
        }
        Ok(())
    }
    pub(super) fn held_shuttle(&mut self, request: Option<(f64, bool)>) {
        let held = self.scrub.as_ref().is_some_and(|s| s.held);
        if held {
            self.hush_scrub();
        }
        let Some((speed, repeat)) = request else {
            return;
        };
        let Some(range) = self.time_range() else {
            self.status = "Select an Edit range for Shuttle".into();
            return;
        };
        let tracks = self
            .span
            .as_ref()
            .into_iter()
            .flat_map(|s| s.tracks())
            .filter(|&i| self.doc.as_ref().is_some_and(|d| board::seen(d, i)))
            .collect();
        let done = Aim::selected(range, speed, repeat)
            .and_then(|aim| self.begin_aim(tracks, 0., aim, Some(speed)));
        if let Err(e) = done {
            self.status = format!("Error · {e}");
        }
    }
    fn begin_aim(&mut self, tracks: Vec<usize>, x: f32, aim: Aim, held: Option<f64>) -> Result<()> {
        let at = aim.heard();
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
        let aim = Arc::new(aim);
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
            lock: held,
            held: held.is_some(),
            trim: None,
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
        if keys.alt && own.trim.is_none() {
            own.aim.run(f64::from((x - own.from) / EACH));
            // From here on again without the key.
            own.place = own.heard() as f64;
            return;
        }
        let fine = if keys.command { 0.1 } else { 1. };
        own.place = (own.place + by * fine).clamp(0., end);
        own.aim.follow(own.place);
    }
    /// Every scrub ends here, whatever the reason: its sound, its drag and its lock.
    /// Returns where it was, and its first track.
    pub(super) fn hush_scrub(&mut self) -> Option<(usize, u64)> {
        if matches!(self.drag, Some(tools::Drag::Scrub)) {
            self.drag = None;
        }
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
        let point = tools::Span::new(track, at);
        let span = match extends {
            true => {
                let old = self.span.take().map(|s| s.leave_lane(self.end));
                let mut span = old.unwrap_or_else(|| tools::Span::new(track, self.insertion()));
                span.extend(track, at);
                span
            }
            false if self.preferences.usual.scrubs => point,
            false => return,
        };
        // As a click or a drag over the tracks does it.
        self.editors.picks += 1;
        self.choose_lane(track);
        let start = span.range().start;
        self.span = Some(span);
        self.action(Action::Place(start));
    }
    /// Looks in every frame whether it goes on. One of the mouse ends with its button, and
    /// a lock only by its keys.
    pub(super) fn poll_scrub(&mut self, ctx: &egui::Context) {
        let Some(own) = &self.scrub else { return };
        let lost = own.play.as_ref().is_some_and(|p| {
            let over = p.ctrl.done.load(Relaxed) || p.ctrl.retire.load(Relaxed);
            over || !self.carries(p)
        });
        let mouse = own.lock.is_none();
        if let Some(trim) = &own.trim
            && (trim.revision != self.revision() || !ctx.input(|i| i.focused) || self.dialog_open())
        {
            self.hush_scrub();
            return;
        }
        let dragged = matches!(self.drag, Some(tools::Drag::Scrub));
        let away = mouse && (!dragged || self.view != mix::View::Edit);
        if lost || away || mouse && tools::escaped(ctx) {
            self.hush_scrub();
            return;
        }
        let held = ctx.input(|i| i.pointer.primary_down() && zooming::released(i).is_none());
        if mouse
            && !held
            && let Some(trim) = &own.trim
        {
            let frames = trim.frames;
            let release = ctx.input(zooming::released);
            if let Some((at, keys)) = release {
                self.move_scrub(at.x, frames, keys);
            }
            let trim = self.scrub.as_mut().and_then(|s| s.trim.take());
            let to = self.scrub.as_ref().map_or(0, |s| s.place.round() as u64);
            self.hush_scrub();
            if release.is_some()
                && let Some(trim) = trim
            {
                self.action(Action::ScrubTrim(trim.targets, trim.zone, to));
            }
            return;
        }
        if mouse && !held {
            let extends = ctx.input(|i| i.modifiers.shift);
            self.end_scrub(extends);
            return;
        }
        ctx.request_repaint();
    }
    /// Shuttle Lock: the Start key with a digit of the keypad, then more digits, plus
    /// and minus. The space bar and Escape end it.
    pub(super) fn shuttle_keys(&mut self, ctx: &egui::Context) {
        use keypad::Stroke;
        for key in keypad::strokes(ctx) {
            match (key, self.locked()) {
                (Stroke::Digit(n, true), _) | (Stroke::Digit(n, _), Some(_)) => {
                    self.shuttle(speed(n, self.keypad.choices.lock_percent));
                }
                (Stroke::Forward, Some(now)) => self.shuttle(now.abs()),
                (Stroke::Back, Some(now)) => self.shuttle(-now.abs()),
                (Stroke::End, Some(_)) => self.end_scrub(false),
                _ => {}
            }
            keypad::tell_lock(ctx, self.locked().is_some());
        }
    }
    /// The speed of the lock, if there is one.
    pub(super) fn locked(&self) -> Option<f64> {
        self.scrub.as_ref().filter(|s| !s.held)?.lock
    }
    fn shuttle(&mut self, speed: f64) {
        if self.locked().is_none() {
            let own = self.span.as_ref().map(|s| s.tracks().collect::<Vec<_>>());
            let own = own.unwrap_or_else(|| self.chosen().into_iter().collect());
            let shown = |i: &usize| self.doc.as_ref().is_some_and(|d| board::seen(d, *i));
            let own = own.into_iter().filter(shown).collect();
            if let Err(e) = self.begin_scrub(own, 0., self.cursor) {
                self.status = format!("Error · {e}");
                return;
            }
        }
        if let Some(own) = &mut self.scrub {
            own.aim.run(speed);
            own.lock = Some(speed);
        }
    }
}

#[cfg(test)]
#[path = "scrub_tests.rs"]
mod tests;
