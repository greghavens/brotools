//! Writes where controls stand over more than the moment: what is being written to the
//! start, the end or the next point, and snapshots and glides over a selection.
use super::*;

/// How far what is being written goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::desktop) enum To {
    Start,
    All,
    End,
    /// Back to where the first control began.
    Punch,
    /// Up to the next point that was there.
    Next,
}
impl To {
    /// Those controls go on being written.
    fn stays(self) -> bool {
        matches!(self, Self::Start | Self::Punch)
    }
}
/// What is written over a selection, of which controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::desktop) enum Shot {
    /// Where the control stands.
    Write,
    /// On the way there, from where its automation is at the start.
    Glide,
    Thin,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::desktop) enum Which {
    /// The one in the lane that is selected.
    Current,
    /// All with automation that the Automation window enables.
    Enabled,
    Pans,
}
impl At {
    fn number(self) -> f32 {
        match self {
            Self::Level(x) | Self::Pan(_, x) | Self::Spot(x) | Self::Trim(x) => x,
            Self::Mute(on) => f32::from(u8::from(on)),
        }
    }
}
impl Line {
    /// The first point from this frame on.
    fn next(&self, frame: u64) -> Option<u64> {
        let n = frame.checked_sub(1).map_or(0, |f| self.before(f));
        (n..self.len()).map(|n| self.frame(n)).find(|&f| f >= frame)
    }
    fn steps(&self) -> bool {
        match self {
            Self::Mute(_) => true,
            Self::Spot(own) => own.switch,
            _ => false,
        }
    }
}
fn point(frame: u64, gain: f32) -> GainPoint {
    GainPoint {
        frame,
        gain,
        step: false,
    }
}
/// A level as it was in this range, this many times as loud.
fn louder((gain, points): &Volume, range: &Range<u64>, by: f32) -> Vec<GainPoint> {
    let at = |frame| level_at((*gain, points), frame);
    let new = |frame: u64, level: f32, step| GainPoint {
        frame: frame - range.start,
        gain: (level * by).min(MOST),
        step,
    };
    let held = points.iter().rfind(|p| p.frame <= range.start);
    let held = held.is_some_and(|p| p.step);
    let mut out = vec![new(range.start, at(range.start), held)];
    let inside = points.iter();
    let inside = inside.filter(|p| range.start < p.frame && p.frame < range.end);
    out.extend(inside.map(|p| new(p.frame, p.gain * gain, p.step)));
    let last = range.end - 1;
    if out
        .last()
        .is_some_and(|p| p.frame + range.start < last && !p.step)
    {
        out.push(new(last, at(last), false));
    }
    out
}

impl Studio {
    /// The part of a track that a selection leaves to it.
    fn stretch_of(&self, i: usize) -> Option<Range<u64>> {
        let span = self.span.as_ref().filter(|_| self.ranged())?;
        span.tracks().contains(&i).then(|| span.range())
    }
    /// Writes what is being written now over more of its track or of the selection there,
    /// for the `chosen` tracks alone if asked.
    pub(in crate::desktop) fn write_to(&mut self, to: To, chosen: bool) {
        let done = self.try_write_to(to, chosen);
        self.status = match done {
            Ok(()) => "Automation written".into(),
            Err(e) => format!("Error · {e}"),
        };
    }
    fn try_write_to(&mut self, to: To, chosen: bool) -> Result<()> {
        const NONE: &str = "no automation is being written now";
        if !self.rides() {
            return Err(NONE.into());
        }
        self.advance();
        self.commit_pending_mix();
        self.follow_ride();
        let at = self.riding.place.map_or(self.cursor, |p| p.0);
        let only = chosen.then(|| self.chosen());
        if self.lay_rides(to, at, only)? == 0 {
            return Err(NONE.into());
        }
        self.end_step();
        self.mix();
        Ok(())
    }
    /// A pass ends here, and was told to do that then.
    pub(super) fn write_on_stop(&mut self, at: u64) {
        let Some((to, stays)) = self.riding.on_stop.filter(|_| !self.asked()) else {
            return;
        };
        self.write_rides();
        match self.lay_rides(to, at, None) {
            Ok(0) => {}
            Ok(_) if stays => {}
            Ok(_) => self.riding.on_stop = None,
            Err(e) => self.status = format!("Error · {e}"),
        }
    }
    /// The session has all that was written up to this frame. Returns how many controls
    /// were written further, or none at all if that fails.
    fn lay_rides(&mut self, to: To, at: u64, only: Option<BTreeSet<usize>>) -> Result<usize> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let mut next = doc.clone();
        let mut holds = self.riding.holds.clone();
        let goes = |h: &Hold| {
            let own = only.as_ref().is_none_or(|all| all.contains(&h.track));
            h.open && !h.fresh && own
        };
        let punch = holds.iter().filter(|h| goes(h)).map(|h| h.began).min();
        let back_in = self.riding.back(doc);
        let mut count = 0;
        for hold in holds.iter_mut().filter(|h| goes(h)) {
            let (i, what) = (hold.track, hold.what);
            // What was there before anything of this pass.
            let base = hold.first.clone();
            let base = base.or_else(|| hold.wrote.as_ref().map(|w| w.0.clone()));
            let base = base.or_else(|| what.line(&next.tracks[i]));
            let base = base.ok_or("the control is gone")?;
            let own = self.stretch_of(i);
            let first = own.as_ref().map_or(0, |r| r.start);
            let back = own.as_ref().map_or(at, |r| at.min(r.end));
            let (range, open) = match to {
                To::Start => (first..back, false),
                To::Punch => (punch.unwrap_or(at)..at, false),
                To::All => (first..own.as_ref().map_or(1, |r| r.end), own.is_none()),
                To::End => {
                    let from = at.max(first);
                    (
                        from..own.as_ref().map_or(from + 1, |r| r.end),
                        own.is_none(),
                    )
                }
                To::Next => {
                    let next = base.next(at + 1);
                    (at..next.unwrap_or(at + 1), next.is_none())
                }
            };
            let stays = to.stays() || self.riding.mode_of(doc, i, what) == AutomationMode::Write;
            if !range.is_empty() {
                let (mut range, mut points) = (range, vec![point(0, hold.level.number())]);
                if let (At::Trim(by), Line::Volume(line)) = (hold.level, &base) {
                    if open {
                        let last = line.1.last().map_or(0, |p| p.frame);
                        range.end = range.end.max(last.saturating_add(1));
                    }
                    points = louder(line, &range, by);
                }
                // Behind this it glides back, unless it is told to go on.
                let glide = at..at.saturating_add(back_in).saturating_add(2);
                restore(&mut next, (i, what), &base, glide)?;
                next.lay_curve(i, what.playlist(), (range, open), &points)?;
                count += 1;
                if let Some(line) = what.line(&next.tracks[i]).filter(|_| stays) {
                    hold.ride = Moves::new(at, hold.level);
                    hold.rest = hold.ride.clone();
                    hold.wrote = Some((line.clone(), line));
                    hold.first = Some(base);
                }
            }
            hold.open = stays;
        }
        if count > 0 {
            // Those that are over are in the curves, and glide back to nothing.
            holds.retain(|h| h.open);
            self.riding.holds = holds;
            self.doc = Some(next);
            self.recovery.changed();
        }
        Ok(count)
    }

    /// Writes, glides or thins automation over the selection. Without one a snapshot is
    /// written at the insertion point, and goes from there to the next point.
    pub(in crate::desktop) fn snapshot(&mut self, how: Shot, which: Which) {
        if let Err(e) = self.try_snapshot(how, which) {
            self.status = format!("Error · {e}");
        }
    }
    fn try_snapshot(&mut self, how: Shot, which: Which) -> Result<()> {
        if self.tape.live.is_some() {
            return Err(live::BUSY.into());
        }
        self.follow_ride();
        self.commit_pending_mix();
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let mut left = 0;
        let (rows, range) = match which {
            Which::Current => {
                let (i, what, range) = self.chosen_points()?;
                if let Some(why) = self.riding.bar(doc, i, what) {
                    return Err(why.why().into());
                }
                if let Some(why) = lane_edit::held_by(doc, &self.riding, false, i, what) {
                    return Err(why.into());
                }
                let (others, apart) = lane_edit::others(doc, i, what, false);
                left = apart;
                let lead = &doc.tracks[i];
                let rows = others.into_iter().chain([i]);
                let rows = rows.filter_map(|n| Some((n, what.on(lead, &doc.tracks[n])?)));
                (rows.collect::<Vec<_>>(), range)
            }
            _ => {
                let (tracks, range) = self.stretch().or_else(|_| self.at_insertion())?;
                let mut rows = Vec::new();
                for i in tracks {
                    for what in What::lanes(&doc.tracks[i]) {
                        let pan = matches!(what, What::Pan(_) | What::Room(None, _));
                        let bare = what.line(&doc.tracks[i]).is_none_or(|l| l.len() == 0);
                        // Without points it stands like this all the way already.
                        if bare || which == Which::Pans && !pan {
                            continue;
                        }
                        let held = lane_edit::held_by(doc, &self.riding, false, i, what);
                        match self.riding.bar(doc, i, what).is_some() || held.is_some() {
                            true => left += 1,
                            false => rows.push((i, what)),
                        }
                    }
                }
                (rows, range)
            }
        };
        if range.is_empty() && how != Shot::Write {
            return Err("select a range first".into());
        }
        let mut next = doc.clone();
        match how {
            Shot::Thin => {
                let degree = self.preferences.usual.thin;
                let degree = degree.ok_or("the Degree of Thinning in the Preferences is None")?;
                let mut thin = doc.clone();
                let tracks = rows.iter().map(|r| r.0).collect();
                thin.thin_automation(&tracks, range, brotools_engine::Moves::All, degree)?;
                for &(i, what) in &rows {
                    if let Some(line) = what.line(&thin.tracks[i]) {
                        what.put(&mut next.tracks[i], line);
                    }
                }
            }
            Shot::Write | Shot::Glide => {
                for &(i, what) in &rows {
                    let track = &doc.tracks[i];
                    let (Some(line), Some(to)) = (what.line(track), what.at(track, range.start))
                    else {
                        continue;
                    };
                    let glides = how == Shot::Glide;
                    if glides && line.steps() {
                        if which == Which::Current {
                            return Err("this control has steps and cannot glide".into());
                        }
                        left += 1;
                        continue;
                    }
                    let was = line.at(range.start).map_or(0., At::number);
                    let (stretch, points) = lay_out(&line, &range, (was, to.number()), glides);
                    next.lay_curve(i, what.playlist(), stretch, &points)?;
                }
            }
        }
        let done = match how {
            Shot::Write => "Automation written",
            Shot::Glide => "Automation glides",
            Shot::Thin => "Thinned automation",
        };
        let some = self.put_curves(next)?;
        let word = if left == 1 { "control" } else { "controls" };
        self.status = match (some, which, left) {
            (false, ..) => "No automation to change in the selection".into(),
            (_, Which::Current, n) => format!("{done}{}", lane_edit::apart(n)),
            (_, _, 0) => done.into(),
            (_, _, n) => format!("{done} · {n} {word} left as before"),
        };
        Ok(())
    }
    /// The tracks that a command without a range is for, and where.
    fn at_insertion(&self) -> Result<(BTreeSet<usize>, Range<u64>)> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let (tracks, at) = self.landing(doc)?;
        Ok((tracks, at..at))
    }
}
/// Gives a control what it had in this range.
fn restore(
    doc: &mut Session,
    (i, what): (usize, What),
    old: &Line,
    range: Range<u64>,
) -> Result<()> {
    let mut had = doc.clone();
    what.put(&mut had.tracks[i], old.clone());
    let curve = what.playlist();
    if let Some(piece) = had.copy_curve(i, curve, &range)? {
        return doc.paste_curves(&[(i, curve, &piece)], &range);
    }
    let stood = old.at(range.start).map_or(0., At::number);
    let one = (range.start..range.start + 1, true);
    doc.lay_curve(i, curve, one, &[point(0, stood)])
}
/// What to lay where, for a control that is here at the start and is to go there.
fn lay_out(
    line: &Line,
    range: &Range<u64>,
    (was, to): (f32, f32),
    glides: bool,
) -> ((Range<u64>, bool), Vec<GainPoint>) {
    let start = range.start;
    if range.is_empty() {
        // From the new value it goes straight to the next point.
        let next = line.next(start + 1);
        let end = next.unwrap_or(start + 1);
        let mut points = vec![point(0, to)];
        if let (Some(next), false) = (next, line.steps()) {
            let there = line.at(next).map_or(to, At::number);
            let long = next - start;
            let part = (long - 1) as f32 / long as f32;
            points.push(point(long - 1, to + (there - to) * part));
        }
        return ((start..end, next.is_none()), points);
    }
    if !glides {
        return ((range.clone(), false), vec![point(0, to)]);
    }
    // It stays there up to the next point.
    let next = line.next(range.end);
    let end = next.unwrap_or(range.end + 1);
    let last = (range.end - start).min(end - 1 - start);
    let points = vec![point(0, was), point(last, to)];
    ((start..end, next.is_none()), points)
}
