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
    Trim,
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
    pub(super) fn number(self) -> f32 {
        match self {
            Self::Level(x) | Self::Pan(_, x) | Self::Spot(x) | Self::Trim(x) => x,
            Self::Mute(on) => f32::from(u8::from(on)),
        }
    }
}
impl Line {
    /// The points from this frame on.
    pub(super) fn ahead(&self, frame: u64) -> impl Iterator<Item = u64> + '_ {
        (self.before(frame)..self.len()).map(|n| self.frame(n))
    }
    pub(super) fn has(&self, frame: u64) -> bool {
        self.next(frame) == Some(frame)
    }
    fn next(&self, frame: u64) -> Option<u64> {
        self.ahead(frame).next()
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
        const NONE: &str = "nothing is being written here now";
        if self.riding.memory.auditioning() {
            if self.taken() || self.asked() || to == To::Next {
                return Err("Preview cannot write here".into());
            }
            self.commit_pending_mix();
            self.follow_ride();
            return self.write_preview(to, chosen);
        }
        if !self.rides() {
            return Err(NONE.into());
        }
        self.advance();
        self.commit_pending_mix();
        self.follow_ride();
        let at = self.riding.place.map_or(self.cursor, |p| p.0);
        let only = chosen.then(|| self.chosen());
        if !self.lay_rides(to, at, (only, false))? {
            return Err(NONE.into());
        }
        // The step of the pass goes on, whatever is over by now.
        self.write_rides();
        self.mix();
        Ok(())
    }
    /// Preview has no held moves to commit. Only replace the requested interval.
    fn write_preview(&mut self, to: To, chosen: bool) -> Result<()> {
        let at = self.riding.place.map_or(self.cursor, |p| p.0);
        let only = chosen.then(|| self.chosen());
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let mut next = doc.clone();
        for (&(i, w), &value) in &self.riding.memory.preview {
            if only.as_ref().is_some_and(|set| !set.contains(&i))
                || !self.riding.eligible(doc, i, w, false)
            {
                continue;
            }
            let span = self.stretch_of(i);
            let first = span.as_ref().map_or(0, |r| r.start);
            let end = span.as_ref().map(|r| r.end);
            let (range, open) = match to {
                To::Start => (first..at.min(end.unwrap_or(at)), false),
                To::All => (first..end.unwrap_or(1), end.is_none()),
                To::End => {
                    let from = at.max(first);
                    (from..end.unwrap_or(from.saturating_add(1)), end.is_none())
                }
                To::Punch => (
                    self.riding.memory.since.max(first)..at.min(end.unwrap_or(at)),
                    false,
                ),
                To::Next => return Err("Next is unavailable during Preview".into()),
            };
            if range.is_empty() {
                continue;
            }
            if let At::Trim(factor) = value {
                let track = &mut next.tracks[i];
                let Some(Line::Volume((_, base))) = w.pass_line(track, true) else {
                    return Err("Trim requires a level".into());
                };
                let points = brotools_engine::lay_trim(&base, (range, open), factor)?;
                w.give_pass(track, Line::Volume((1., points)), true);
                let mut check = track.clone();
                owner!(w,&mut check,get_mut,own=>own.coalesce_level_trim())
                    .ok_or("the control is gone")??;
            } else {
                next.lay_curve(i, w.playlist(), (range, open), &[point(0, value.number())])?;
            }
        }
        if !self.put_curves(next)? {
            return Err("no preview automation to change here".into());
        }
        Ok(())
    }
    /// A pass ends here, and was told to do that then.
    pub(super) fn write_on_stop(&mut self, at: u64) {
        let Some((to, stays)) = self.riding.on_stop else {
            return;
        };
        if !stays {
            // It was for this pass, whatever comes of it.
            self.riding.on_stop = None;
        }
        if self.asked() {
            return;
        }
        self.write_rides();
        if let Err(e) = self.lay_rides(to, at, (None, true)) {
            self.status = format!("Error · {e}");
        }
    }
    /// The session has all that was written up to this frame. Goes on from what was heard
    /// there, with each control by itself: one that cannot be written further stays as it
    /// is. When the pass is over, that ends them. Returns whether any was written.
    fn lay_rides(
        &mut self,
        to: To,
        at: u64,
        (only, over): (Option<BTreeSet<usize>>, bool),
    ) -> Result<bool> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let goes = |h: &Hold| {
            let own = only.as_ref().is_none_or(|all| all.contains(&h.track));
            h.open && !h.fresh && own && self.riding.bar(doc, h.track, h.what).is_none()
        };
        let all = (0..self.riding.holds.len()).filter(|&n| goes(&self.riding.holds[n]));
        let all = all.collect::<Vec<_>>();
        let punch = all.iter().map(|&n| self.riding.holds[n].began).min();
        let mut next = doc.clone();
        let mut done = Vec::new();
        let mut wrong = None;
        for n in all {
            let hold = &self.riding.holds[n];
            match self.further(&next, hold, to, (punch.unwrap_or(at), at)) {
                Ok(Some((doc, line, way))) => {
                    next = doc;
                    let writes = self.riding.mode_of(&next, hold.track, hold.what);
                    let stays = over || to.stays() || writes == AutomationMode::Write;
                    done.push((n, line, way, stays));
                }
                Ok(None) => {}
                Err(e) => wrong = Some(e),
            }
        }
        if done.is_empty() {
            return wrong.map_or(Ok(false), Err);
        }
        self.doc = Some(next);
        self.recovery.changed();
        for (n, line, way, stays) in done {
            if let Some(doc) = self.doc.as_ref().filter(|_| !stays) {
                self.riding.note_passed(doc, n);
            }
            let hold = &mut self.riding.holds[n];
            // From here on the held value is absolute on the Trim playlist.
            // After Every Pass merges it when the hold ends.
            hold.separate |= matches!(hold.heard, At::Trim(_));
            hold.ride = Moves::new(at, hold.heard);
            hold.rest = hold.ride.clone();
            hold.wrote = Some((line.clone(), line));
            (hold.way, hold.open) = (way, stays);
            if !stays {
                // Nobody hears what is still on its way.
                hold.hands.clear();
                hold.waits.clear();
            }
        }
        Ok(true)
    }
    /// The session with this control written further, its line then, and the
    /// points in that of its own way back. None if there is nothing to write.
    fn further(
        &self,
        doc: &Session,
        hold: &Hold,
        to: To,
        (punch, at): (u64, u64),
    ) -> Result<Option<(Session, Line, BTreeSet<u64>)>> {
        let (i, what) = (hold.track, hold.what);
        let now = what
            .pass_line(&doc.tracks[i], hold.separate)
            .ok_or("the control is gone")?;
        // The curve under what this pass has written.
        let under = hold.wrote.as_ref().map_or(&now, |w| &w.0);
        let own = self.stretch_of(i);
        let first = own.as_ref().map_or(0, |r| r.start);
        let end = own.as_ref().map(|r| r.end);
        let (range, open) = match to {
            To::Start => (first..end.map_or(at, |end| at.min(end)), false),
            To::Punch => (punch..at, false),
            To::All => (first..end.unwrap_or(1), end.is_none()),
            To::End => {
                let from = at.max(first);
                (from..end.unwrap_or(from + 1), end.is_none())
            }
            To::Next => {
                // The points of its own way back were not there.
                let next = if hold.separate && self.riding.usual.coalesce == usual::Coalesce::Pass {
                    // A preceding Start or Punch can have moved this pass to
                    // temporary Trim points. Look ahead on the main playlist.
                    what.line(&doc.tracks[i]).and_then(|line| line.next(at + 1))
                } else {
                    under.ahead(at + 1).find(|f| !hold.way.contains(f))
                };
                (at..next.unwrap_or(at + 1), next.is_none())
            }
        };
        if range.is_empty() {
            return Ok(None);
        }
        let mut next = doc.clone();
        if let (At::Trim(factor), Moves::Trim(ride)) = (hold.heard, &hold.ride) {
            let track = &mut next.tracks[i];
            // The immediate policy has already written into the main line.
            // Restore its pre-pass shape and extend the delta on its own line.
            let base = if hold.separate {
                let Line::Volume(base) = under else {
                    return Err("Trim requires a level".into());
                };
                base.clone()
            } else {
                what.give(track, under.clone());
                (1., Points::default())
            };
            let (_, bare) = write(&base, ride, 1)?;
            let mut way = hold.way.clone();
            way.extend(
                bare.iter()
                    .filter(|p| p.frame > at && !under.has(p.frame))
                    .map(|p| p.frame),
            );
            let points = brotools_engine::lay_trim(&bare, (range, open), factor)?;
            what.give_pass(track, Line::Volume((1., points)), true);
            // A write across louder parts of the main curve must still fit.
            let mut check = track.clone();
            owner!(what,&mut check,get_mut,own=>own.coalesce_level_trim())
                .ok_or("the control is gone")??;
            let line = what.pass_line(track, true).ok_or("the control is gone")?;
            return Ok(Some((next, line, way)));
        }
        // Without the way back to what was there, which begins here.
        let bare = under.write(&now, &hold.ride, 1)?;
        let mut way = hold.way.clone();
        way.extend(bare.ahead(at + 1).filter(|&f| !under.has(f)));
        what.give(&mut next.tracks[i], bare);
        let points = [point(0, hold.heard.number())];
        next.lay_curve(i, what.playlist(), (range, open), &points)?;
        let line = what.line(&next.tracks[i]).ok_or("the control is gone")?;
        Ok(Some((next, line, way)))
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
        // By itself, whoever it goes along with.
        let may = |i: usize, what: What| {
            let track = &doc.tracks[i];
            let free = track.frozen.is_none() && self.riding.bar(doc, i, what).is_none();
            free && what.has_lane(track) && !self.riding.is_written_by_hand(i, what)
        };
        let mut left = 0;
        let (rows, range) = match which {
            Which::Current => {
                let (i, what, range) = self.chosen_points()?;
                if let Some(why) = self.riding.bar(doc, i, what) {
                    return Err(why.why().into());
                }
                if doc.tracks[i].frozen.is_some() {
                    return Err(lane_edit::FROZEN.into());
                }
                if self.riding.is_written_by_hand(i, what) {
                    return Err(lane_edit::TAKEN.into());
                }
                let lead = &doc.tracks[i];
                let mut rows = vec![(i, what)];
                for n in doc.point_followers(i, what.attribute(), false) {
                    match what.on(lead, &doc.tracks[n]).filter(|&own| may(n, own)) {
                        Some(own) => rows.push((n, own)),
                        None => left += 1,
                    }
                }
                (rows, range)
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
                        match may(i, what) {
                            true => rows.push((i, what)),
                            false => left += 1,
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
                for &(i, what) in &rows {
                    next.thin_curve(i, what.playlist(), &range, degree)?;
                }
            }
            Shot::Trim => {
                let others = BTreeSet::new();
                for &(i, what) in &rows {
                    let track = &doc.tracks[i];
                    let (Some(line), Some(to)) = (what.line(track), what.at(track, self.cursor))
                    else {
                        continue;
                    };
                    if line.steps() {
                        if which == Which::Current {
                            return Err("switches cannot be trimmed".into());
                        }
                        left += 1;
                        continue;
                    }
                    let Some(at) = line.at(range.start) else {
                        continue;
                    };
                    let (was, to) = (at.number(), to.number());
                    if was == to {
                        continue;
                    }
                    let by = if what.is_level() {
                        if was <= 0. {
                            return Err("cannot trim a level up from silence".into());
                        }
                        to / was
                    } else {
                        to - was
                    };
                    if !by.is_finite() {
                        return Err("trim exceeds control range".into());
                    }
                    let edit = brotools_engine::PointEdit::Trim {
                        range: range.clone(),
                        by,
                        anchors: true,
                    };
                    if what.is_spot() {
                        what.edit_plugs(&mut next, i, &others, &edit)?;
                    } else {
                        let knob = what.knob().ok_or("this control cannot be trimmed")?;
                        next.edit_points(i, &others, knob, &edit)?;
                    }
                }
            }
            Shot::Write | Shot::Glide => {
                for &(i, what) in &rows {
                    let track = &doc.tracks[i];
                    // What the mixer shows of it.
                    let (Some(line), Some(to)) = (what.line(track), what.at(track, self.cursor))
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
            Shot::Trim => "Automation trimmed",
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
        let long = end - start;
        if let (Some(next), true) = (next, long > 1 && !line.steps()) {
            let there = line.at(next).map_or(to, At::number);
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
    let points = match last {
        // No room for a way there.
        0 => vec![point(0, to)],
        _ => vec![point(0, was), point(last, to)],
    };
    ((start..end, next.is_none()), points)
}
