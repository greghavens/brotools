//! Faders that are moved while the session plays, and what that writes.
//!
//! What a hand does is kept apart as moves over the volume that a track has.
//! With every frame of the window the session gets them. The stream plays by
//! curves without the held faders, whose levels are put on top. A pass belongs
//! to one playback, and goes on in a stream that takes its place. It ends when
//! a dialog or a render has the session to itself.
use super::*;
use brotools_engine::{
    Attribute, AutomationMode, Control as Knob, Kind, Points, Ride, Track, Volume, level_at, write,
};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
};

/// Whose hand is on a fader.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Hand {
    #[default]
    Window,
    /// On the strip of this track on a control surface.
    Desk(usize, u64),
}
/// The hands on one fader. Those that cannot tell when they let go do so by
/// themselves.
type Hands = BTreeMap<Hand, Option<Instant>>;

/// A fader that is being written, or was and waits for the session.
#[derive(Clone)]
struct Hold {
    track: usize,
    /// Where the fader stands, without the VCA masters above it.
    level: f32,
    /// The level that is heard, which is the one to write.
    heard: f32,
    /// Levels that nobody has heard yet, with what the strips that they change
    /// are marked with until then.
    waits: Vec<(u64, f32)>,
    ride: Ride,
    /// The part that the session does not have yet.
    rest: Ride,
    hands: Hands,
    open: bool,
    /// Nobody has heard it yet, so nothing is written. It begins where the stream
    /// tells that it does.
    fresh: bool,
    /// It was moved meanwhile, and that is no edit of its own.
    moved: bool,
    /// Until then a fader without automation is moved in the session itself.
    /// This is where it stood, unless that edit is done.
    stood: Option<f32>,
    /// What the session had before the moves, and has with them.
    wrote: Option<(Volume, Volume)>,
}
impl Hold {
    /// What is heard goes on up to this frame. Between looks that are no further
    /// apart than `near` a fader glides, and otherwise it has stood there.
    fn note(&mut self, at: u64, near: u64) {
        for ride in [&mut self.ride, &mut self.rest] {
            if ride.last().is_some_and(|l| l.0 + near < at) {
                ride.note(at - 1, self.heard);
            }
            ride.note(at, self.heard);
        }
    }
    /// The level of the last one that was marked with this or less is heard from
    /// this frame on. Returns whether there is one.
    fn hear(&mut self, mark: u64, at: u64, near: u64) -> bool {
        let count = self.waits.partition_point(|w| w.0 <= mark);
        let Some((_, level)) = self.waits.drain(..count).next_back() else {
            return false;
        };
        if std::mem::take(&mut self.fresh) {
            self.moved = false;
            (self.ride, self.rest) = Default::default();
        } else {
            self.note(at, near);
        }
        self.heard = level;
        self.note(at, near);
        true
    }
    /// The moves over `now`, which the track has. If that is no longer what
    /// was written, an edit came between and has the earlier ones in it.
    fn over(&self, now: &Volume, back: u64) -> Result<(Volume, Ride, Volume)> {
        let mut ride = self.ride.clone();
        let base = match &self.wrote {
            Some((base, done)) if done == now => base.clone(),
            Some(_) => {
                ride = self.rest.clone();
                now.clone()
            }
            None => now.clone(),
        };
        let done = write(&base, &ride, back)?;
        Ok((base, ride, done))
    }
}
/// A playback that is written, and where the tracks of its mixer are by now.
#[derive(Clone)]
struct Stream {
    ctrl: Arc<Control>,
    mixer: brotools_engine::Mixer,
    places: Option<Vec<Option<usize>>>,
}
impl Stream {
    fn place(&self, i: usize) -> Option<usize> {
        match &self.places {
            Some(places) => places.get(i).copied().flatten(),
            None => Some(i),
        }
    }
    /// The marks that were heard on each of so many tracks.
    fn taken(&self, tracks: usize, side: usize) -> Vec<Heard> {
        let mut all = vec![Heard::new(); tracks];
        let count = self.places.as_ref().map_or(tracks, Vec::len);
        for i in 0..count {
            if let Some(own) = self.place(i).and_then(|n| all.get_mut(n)) {
                own.extend(self.mixer.taken(i, side).iter().filter(|t| t[0] > 0));
            }
        }
        all
    }
}
/// Marks that were heard on a strip, with the frame and the turn of each.
type Heard = Vec<[u64; 3]>;
#[derive(Clone, Default)]
pub(super) struct Riding {
    /// The playback that can be written, after those that it goes on from. What
    /// was heard of them counts until it has begun.
    streams: Vec<Stream>,
    /// An undo ended the pass. Tracks in write mode wait for the next one.
    spent: bool,
    /// In the order they began. A track has at most one that is open.
    holds: Vec<Hold>,
    /// How far the pass has been followed, and the turns of the loop by then.
    place: Option<(u64, u64)>,
    /// Where the pass began or a pause ended, and the turns by then.
    first: Option<(u64, u64)>,
    /// Tracks in write mode that a pass has written. Another one would erase
    /// it, so they go on in touch mode.
    punched: BTreeSet<usize>,
    /// These are taken out of write mode, so nothing begins there.
    leaving: BTreeSet<usize>,
    /// What was written while an edit was prepared, and whether that goes on.
    tails: Option<Vec<(usize, bool, Ride)>>,
    /// The curves that the stream plays by.
    sent: Vec<Points>,
    /// It had no room for the next ones, so all that was set waits here and is
    /// tried again.
    late: bool,
    /// The last mark that was given out.
    marks: u64,
    /// Whose controls are being moved.
    pub hand: Hand,
}
impl Riding {
    /// A new stream plays by the curves of this session.
    pub fn fresh(&mut self, heard: &Session) {
        self.sent = curves(&heard.tracks);
        self.late = false;
    }
    /// This stream plays, in place of another one if that `goes_on` in it.
    pub fn begin(&mut self, play: &Playback, goes_on: bool) {
        if !goes_on {
            self.streams.clear();
        }
        self.streams.push(Stream {
            ctrl: play.ctrl.clone(),
            mixer: play.mixer.clone(),
            places: None,
        });
        if !goes_on {
            (self.place, self.first, self.spent) = (None, None, false);
        }
    }
    /// The session has other tracks. `places` has the new place of each.
    pub fn follow(&mut self, places: &[Option<usize>]) {
        let place = |i: usize| places.get(i).copied().flatten();
        self.holds.retain_mut(|h| {
            let there = place(h.track);
            h.track = there.unwrap_or(h.track);
            there.is_some()
        });
        self.punched = self.punched.iter().filter_map(|&i| place(i)).collect();
        for stream in &mut self.streams {
            stream.places = Some(match &stream.places {
                Some(old) => old.iter().map(|p| p.and_then(place)).collect(),
                None => places.to_vec(),
            });
        }
    }
    /// Another session.
    pub fn forget(&mut self) {
        (self.streams, self.holds, self.place) = Default::default();
        self.punched.clear();
    }
    /// There are moves that the session does not have yet.
    pub fn waits(&self) -> bool {
        self.is_written() || self.holds.iter().any(|h| h.moved)
    }
    /// The same without those that nobody has heard.
    fn is_written(&self) -> bool {
        self.holds.iter().any(|h| !h.fresh) || !self.punched.is_empty()
    }
    /// Something was moved that is written if the stream begins with it.
    pub fn is_early(&self) -> bool {
        self.holds.iter().any(|h| h.stood.is_some())
    }
    /// Those moves are part of an edit that is done.
    pub fn settle(&mut self) {
        self.holds.iter_mut().for_each(|h| h.stood = None);
    }
    fn mode(&self, doc: &Session, i: usize) -> AutomationMode {
        match self.punched.contains(&i) {
            true => AutomationMode::Touch,
            false => doc.tracks[i].props.automation.mode,
        }
    }
    /// Begins to hold a fader, once that is heard.
    fn hold(&mut self, track: usize, level: f32, at: u64) {
        self.marks += 1;
        self.holds.push(Hold {
            fresh: true,
            waits: vec![(self.marks, level)],
            ..new(track, level, at)
        });
    }
    /// The newest mark that belongs on each strip, as holds are heard on all
    /// tracks that they lead.
    fn marked(&self, doc: &Session) -> BTreeMap<usize, u64> {
        let mut marks = BTreeMap::new();
        for hold in self.holds.iter().filter(|h| h.open) {
            let Some(&(last, _)) = hold.waits.last() else {
                continue;
            };
            for i in doc.led_by(&BTreeSet::from([hold.track])) {
                let mark = marks.entry(i).or_default();
                *mark = last.max(*mark);
            }
        }
        marks
    }
    fn open(&self, i: usize) -> Option<&Hold> {
        self.holds.iter().find(|h| h.open && h.track == i)
    }
    /// The volume of a track with all moves that are over.
    fn volume(&self, doc: &Session, i: usize) -> Volume {
        let mut now = doc.tracks[i].volume();
        for hold in self.holds.iter().filter(|h| !h.open && h.track == i) {
            if let Ok((.., done)) = hold.over(&now, back(doc)) {
                now = done;
            }
        }
        now
    }
    fn own(&self, doc: &Session, i: usize, at: u64) -> f32 {
        if let Some(hold) = self.open(i) {
            return hold.level;
        }
        if !self.holds.iter().any(|h| h.track == i) {
            return doc.tracks[i].level_at(at);
        }
        let (gain, points) = self.volume(doc, i);
        level_at((gain, &points), at)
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
    /// The session as it sounds: held faders stand at their level, and all
    /// others have what was written.
    pub fn staged<'a>(&self, doc: &'a Session) -> Cow<'a, Session> {
        if self.holds.is_empty() {
            return Cow::Borrowed(doc);
        }
        let mut out = doc.clone();
        for i in self.holds.iter().map(|h| h.track).collect::<BTreeSet<_>>() {
            match self.open(i) {
                Some(hold) => out.tracks[i].stand(hold.level),
                None => {
                    let track = &mut out.tracks[i];
                    (track.gain, track.gain_points) = self.volume(doc, i);
                }
            }
        }
        Cow::Owned(out)
    }
    /// Curves for the stream in place of those it has, if any differ.
    fn changed(&self, tracks: &[Track]) -> Option<Vec<Points>> {
        let mut next = curves(tracks);
        if next.len() != self.sent.len() {
            return None;
        }
        let mut same = true;
        for (next, sent) in next.iter_mut().zip(&self.sent) {
            match Arc::ptr_eq(next, sent) || next == sent {
                // It knows them by this very one.
                true => next.clone_from(sent),
                false => same = false,
            }
        }
        (!same).then_some(next)
    }
}
fn curves(tracks: &[Track]) -> Vec<Points> {
    tracks.iter().map(|t| t.gain_points.clone()).collect()
}
/// The fader returns to its earlier automation within a quarter of a second.
fn back(doc: &Session) -> u64 {
    u64::from(doc.sample_rate) / 4
}
/// A hand is followed in steps no longer than this while the window keeps up.
fn near(doc: &Session) -> u64 {
    u64::from(doc.sample_rate) / 20
}
/// The volume is written for as long as a hand is on it, and no longer.
fn brief(mode: AutomationMode) -> bool {
    matches!(mode, AutomationMode::Touch | AutomationMode::TouchLatch)
}

impl Studio {
    /// Automation is written while the session plays. A take has its own plans
    /// for the session, so nothing is written during one, nor behind a dialog.
    fn rides(&self) -> bool {
        let counts = |p: &&Playback| p.ctrl.waits.load(Relaxed) > 0;
        let plays = self.ridden().is_some_and(|p| !counts(&p));
        plays && !self.paused && !self.taken()
    }
    /// The playback if it can be written, and is not that of a take.
    fn ridden(&self) -> Option<&Playback> {
        let of = &self.riding.streams.last()?.ctrl;
        self.playback.as_ref().filter(|p| Arc::ptr_eq(&p.ctrl, of))
    }
    /// Whether a fader can be moved now. One that follows its automation can
    /// only be written.
    fn is_loose(&self, i: usize) -> bool {
        let Some(doc) = &self.doc else { return false };
        let writes = self.rides() && self.riding.mode(doc, i).writes();
        writes || self.riding.open(i).is_some() || !doc.tracks[i].is_ridden()
    }
    /// A hand is on this fader, which moves its group too.
    pub(super) fn touch(&mut self, i: usize) {
        let known = self.doc.as_ref().is_some_and(|d| i < d.tracks.len());
        if !known || !self.rides() || !self.is_loose(i) {
            return;
        }
        let at = self.now();
        let Some(doc) = &self.doc else { return };
        let hand = self.riding.hand;
        let until = match hand {
            Hand::Desk(desk, id) if !self.surfaces.feels(desk, id) => {
                Some(Instant::now() + surfaces::REST)
            }
            _ => None,
        };
        let mut began = false;
        for n in doc.followers(i, Attribute::Volume) {
            if !self.riding.mode(doc, n).writes() {
                continue;
            }
            if self.riding.open(n).is_none() {
                let level = self.riding.own(doc, n, at);
                self.riding.hold(n, level, at);
                began = true;
            }
            let mut open = self.riding.holds.iter_mut().filter(|h| h.open);
            if let Some(hold) = open.find(|h| h.track == n) {
                hold.hands.insert(hand, until);
            }
        }
        if began {
            self.mix();
        }
    }
    /// Whoever this is true for has let go of all faders.
    pub(super) fn let_go(&mut self, who: impl Fn(Hand, Option<Instant>) -> bool) {
        // The stream may be further than the window has seen. It was held for
        // all of that.
        self.advance();
        let mut over = false;
        let begun = self.begun();
        let Some(doc) = &self.doc else { return };
        let punched = self.riding.punched.clone();
        for hold in self.riding.holds.iter_mut().filter(|h| h.open) {
            hold.hands.retain(|&hand, &mut until| !who(hand, until));
            let mode = match punched.contains(&hold.track) {
                true => AutomationMode::Touch,
                false => doc.tracks[hold.track].props.automation.mode,
            };
            // Before anything was played, no mode has latched.
            let early = hold.fresh && !begun && mode != AutomationMode::Write;
            // A short move ends once all of it was heard.
            let over_now = early || brief(mode) && hold.waits.is_empty();
            if hold.hands.is_empty() && over_now {
                hold.open = false;
                over = true;
            }
        }
        if over {
            self.drop_fresh(|h| !h.open);
            self.write_rides();
            self.mix();
        }
    }
    /// Move a fader and its group to what the mixer shows as `goal`.
    pub(super) fn turn_volume(&mut self, i: usize, goal: f32) -> Result<()> {
        if !self.is_loose(i) {
            self.tell_kept(i);
            return Ok(());
        }
        self.touch(i);
        let at = self.now();
        let begun = self.begun();
        let Some(doc) = &mut self.doc else {
            return Ok(());
        };
        // The group moves from where its faders are now.
        let mut moved = doc.clone();
        for (n, track) in moved.tracks.iter_mut().enumerate() {
            track.stand(self.riding.own(doc, n, at));
        }
        moved.turn(i, Knob::Volume, goal, false)?;
        let mut kept = None;
        for n in doc.followers(i, Attribute::Volume) {
            let level = moved.tracks[n].level();
            let mut open = self.riding.holds.iter_mut().filter(|h| h.open);
            if let Some(hold) = open.find(|h| h.track == n) {
                if hold.level != level {
                    self.riding.marks += 1;
                    hold.waits.push((self.riding.marks, level));
                }
                hold.level = level;
                let early = !begun || hold.stood.is_some();
                hold.moved = hold.fresh && !early;
                if hold.fresh && early && !doc.tracks[n].is_ridden() {
                    hold.stood.get_or_insert(doc.tracks[n].level());
                    doc.tracks[n].set_level(level);
                }
            } else if doc.tracks[n].is_ridden() {
                kept = kept.or((level != doc.tracks[n].level_at(at)).then_some(n));
                continue;
            } else {
                doc.tracks[n].set_level(level);
            }
            let over = &moved.tracks[n].props.over;
            doc.tracks[n].props.over.clone_from(over);
        }
        if let Some(n) = kept {
            self.tell_kept(n);
        }
        Ok(())
    }
    fn tell_kept(&mut self, i: usize) {
        let how = match self.tape.live {
            Some(_) => "It cannot be written during a recording",
            None => "Write it in touch, latch or write mode while playing",
        };
        if let Some(doc) = &self.doc {
            let name = &doc.tracks[i].name;
            self.status = format!("{name} follows its volume automation · {how}");
        }
    }
    /// Once in every frame of the window: go along with the transport, and let
    /// the session have what was moved.
    pub(super) fn ride(&mut self) {
        self.advance();
        let now = Instant::now();
        self.let_go(|_, until| until.is_some_and(|until| now >= until));
        self.write_rides();
        if self.riding.late {
            self.mix();
        }
    }
    /// Where a hand moves a fader. The window may not have seen the stream go on,
    /// or begin elsewhere.
    fn now(&mut self) -> u64 {
        self.advance();
        self.riding.place.map_or(self.cursor, |p| p.0)
    }
    /// Whether anything was played since the transport last began, as far as
    /// `now` has seen. The stream may be further already.
    fn begun(&self) -> bool {
        self.riding.place.is_some() && self.riding.place != self.riding.first
    }
    /// The stream goes on after a pause, which it may not even have noticed.
    pub(super) fn resume_rides(&mut self) {
        let now = self.ridden().and_then(|p| p.ctrl.moment());
        self.riding.place = now.map(|m| (m.at, m.turns));
        self.riding.first = self.riding.place;
    }
    /// The pass never began for these. What they moved is an edit already.
    fn drop_fresh(&mut self, which: impl Fn(&Hold) -> bool) {
        self.riding.holds.retain(|h| !h.fresh || !which(h));
    }
    /// Where the stream is, and what was heard on each strip up to there. Also
    /// how many of the streams before it have nothing more to tell.
    fn hear_holds(&self) -> Option<(Moment, Vec<Heard>, usize)> {
        let play = self.ridden()?;
        let tracks = self.doc.as_ref()?.tracks.len();
        let streams = &self.riding.streams;
        // Whatever these were heard with was told before the next one began.
        let begun = |s: &Stream| s.ctrl.begun.load(Acquire);
        let over = streams.iter().rposition(begun).unwrap_or(0);
        let mut own = vec![];
        let now = play.ctrl.moment_with(&mut |side| {
            own = streams.last().map_or(vec![], |s| s.taken(tracks, side));
        })?;
        let mut taken = vec![Heard::new(); tracks];
        let mut add = |heard: Vec<Heard>| {
            // One that is told of by now may be further on than this look.
            let by_now = |t: &[u64; 3]| (t[2], t[1]) <= (now.turns, now.at);
            for (all, new) in taken.iter_mut().zip(heard) {
                all.extend(new.into_iter().filter(by_now));
            }
        };
        add(own);
        for stream in streams.iter().rev().skip(1) {
            let mut old = vec![];
            stream
                .ctrl
                .told_with(&mut |side| old = stream.taken(tracks, side))?;
            add(old);
        }
        Some((now, taken, over))
    }
    /// The turn and the frame from which on all these strips are heard with what
    /// has this mark, or with something newer. A stream that goes on from
    /// another one tells of the same marks again, so the first time counts.
    fn began(strips: &BTreeSet<usize>, mark: u64, taken: &[Heard]) -> Option<(u64, u64)> {
        let first = |&i: &usize| {
            let all = taken[i].iter().filter(|t| t[0] >= mark);
            all.map(|&[_, at, turn]| (turn, at)).min()
        };
        let all = strips.iter().map(first).collect::<Option<Vec<_>>>()?;
        all.into_iter().max()
    }
    /// What is heard by this turn of the loop begins at the very frame where
    /// that did. Faders without automation go back to where they were before, as
    /// the moves are written now.
    fn begin_holds(&mut self, taken: &[Heard], turn: u64) {
        let Some(doc) = &mut self.doc else { return };
        let near = near(doc);
        for hold in self.riding.holds.iter_mut().filter(|h| h.open) {
            if hold.waits.is_empty() {
                continue;
            }
            let strips = doc.led_by(&BTreeSet::from([hold.track]));
            let began = |mark| Self::began(&strips, mark, taken).filter(|b| b.0 <= turn);
            // One level after the other. Of those that came at once, only the
            // last one was heard.
            while let Some(from) = hold.waits.first().and_then(|w| began(w.0)) {
                let same = hold.waits.iter().map(|w| w.0);
                let same = same.take_while(|&mark| began(mark) == Some(from));
                hold.hear(same.last().unwrap_or(0), from.1, near);
                let track = &mut doc.tracks[hold.track];
                if let Some(level) = hold.stood.take()
                    && !track.is_ridden()
                    && track.level() == hold.level
                {
                    track.set_level(level);
                }
            }
        }
    }
    /// Whether the next pass writes tracks by itself.
    pub(super) fn writes_next(&self) -> bool {
        let mut tracks = self.doc.iter().flat_map(|d| &d.tracks);
        tracks.any(|t| t.props.automation.mode == AutomationMode::Write)
    }
    /// The session gets all that was played up to now.
    pub(super) fn follow_ride(&mut self) {
        self.advance();
        self.write_rides();
    }
    /// The same, and nothing more is written.
    pub(super) fn rest_rides(&mut self) {
        self.follow_ride();
        if self.give_up() {
            self.end_step();
            self.mix();
        }
    }
    /// Notes all that the transport went through since the last time.
    fn advance(&mut self) {
        let Some((now, taken, over)) = self.hear_holds() else {
            return;
        };
        self.riding.first.get_or_insert((now.began, 0));
        if self.asked() {
            // The session stays as the dialog or the render has found it.
            if self.give_up() {
                self.end_step();
                self.mix();
            }
            // What it plays meanwhile is not written later either.
            self.riding.place = Some((now.at, now.turns));
            return;
        }
        if !self.rides() {
            return;
        }
        let (_, before) = *self.riding.place.get_or_insert((now.began, 0));
        let mut changed = false;
        if now.turns > before
            && let Some(range) = self.prepared.0.clone()
        {
            // The hands stay on for the turns nobody looked at. Those are alike
            // but for the first and the last, and where something begins.
            let mut turns = BTreeSet::from([before, now.turns - 1]);
            if let Some(doc) = &self.doc {
                for hold in self.riding.holds.iter().filter(|h| h.open) {
                    let strips = doc.led_by(&BTreeSet::from([hold.track]));
                    let began = |w: &(u64, f32)| Self::began(&strips, w.0, &taken);
                    let began = hold.waits.iter().filter_map(began).map(|b| b.0);
                    turns.extend(began.filter(|turn| (before..now.turns).contains(turn)));
                }
            }
            for turn in turns {
                self.begin_holds(&taken, turn);
                let end = range.end.saturating_sub(1).max(range.start);
                let hands = self.close_all(end);
                self.end_step();
                for held in hands {
                    let mut hold = new(held.track, held.heard, range.start);
                    // What nobody has heard begins with the turn that has it.
                    hold.fresh = held.hands.is_empty();
                    hold.moved = hold.fresh;
                    (hold.level, hold.waits) = (held.level, held.waits);
                    hold.hands = held.hands;
                    self.riding.holds.push(hold);
                }
            }
            changed = true;
        }
        self.begin_holds(&taken, now.turns);
        self.riding.streams.drain(..over);
        let near = self.doc.as_ref().map_or(0, near);
        let open = self.riding.holds.iter_mut().filter(|h| h.open);
        open.for_each(|h| h.note(now.at, near));
        self.riding.place = Some((now.at, now.turns));
        changed |= self.begin_writes(now.at);
        if changed {
            self.mix();
        }
    }
    /// The stream jumps, or a track goes into write mode. Such tracks are heard
    /// from there on as they will be written.
    pub(super) fn ready_writes(&mut self) {
        if !self.rides() {
            return;
        }
        let at = match (self.riding.place, &self.prepared.0) {
            (Some((at, _)), _) => at,
            // As the player does.
            (None, Some(range)) if !range.contains(&self.cursor) => range.start,
            (None, _) => self.cursor,
        };
        if self.begin_writes(at) {
            self.mix();
        }
    }
    /// Tracks in write mode are written from here on.
    fn begin_writes(&mut self, from: u64) -> bool {
        let Some(doc) = self.doc.as_ref().filter(|_| !self.riding.spent) else {
            return false;
        };
        let mut began = false;
        for (i, track) in doc.tracks.iter().enumerate() {
            // Only a basic folder has no fader.
            let writes = self.riding.mode(doc, i) == AutomationMode::Write;
            let writes = writes && !self.riding.leaving.contains(&i);
            if writes && track.kind() != Kind::Folder && self.riding.open(i).is_none() {
                let level = self.riding.own(doc, i, from);
                self.riding.hold(i, level, from);
                began = true;
            }
        }
        began
    }
    /// Ends all moves that are heard at this frame. Returns those that hands are
    /// still on or that go on to a level nobody has heard.
    fn close_all(&mut self, at: u64) -> Vec<Hold> {
        let mut held = Vec::new();
        let Some(doc) = &self.doc else { return held };
        for hold in self.riding.holds.iter_mut().filter(|h| h.open && !h.fresh) {
            hold.note(at, near(doc));
            hold.open = false;
            if doc.tracks[hold.track].props.automation.mode == AutomationMode::Write {
                self.riding.punched.insert(hold.track);
            }
            if !hold.hands.is_empty() || !hold.waits.is_empty() {
                held.push(hold.clone());
            }
            hold.hands.clear();
            hold.waits.clear();
        }
        held
    }
    /// The transport pauses or goes somewhere else.
    pub(super) fn end_pass(&mut self) {
        if self.finish_pass() {
            self.mix();
        }
    }
    /// The same for a stream that ends, which needs no other levels any more.
    /// Returns whether anything was held.
    pub(super) fn finish_pass(&mut self) -> bool {
        self.advance();
        let at = self.riding.place.map_or(self.cursor, |p| p.0);
        (self.riding.place, self.riding.first) = (None, None);
        let held = !self.riding.holds.is_empty();
        if held {
            // Nobody has heard these up to there.
            self.drop_fresh(|_| true);
            self.close_all(at);
        }
        self.end_step();
        held
    }
    /// Nothing more is written, and what was so far stays. Returns whether
    /// anything was held.
    pub(super) fn give_up(&mut self) -> bool {
        let Some(doc) = &self.doc else { return false };
        let held = !self.riding.holds.is_empty();
        for hold in self.riding.holds.drain(..).filter(|h| h.open && !h.fresh) {
            if doc.tracks[hold.track].props.automation.mode == AutomationMode::Write {
                self.riding.punched.insert(hold.track);
            }
        }
        held
    }
    /// Ends what is being written, as an undo comes next. What is played after
    /// that belongs to another state, so no track goes on by itself.
    pub(super) fn break_rides(&mut self) {
        let held = !self.riding.holds.is_empty();
        // The stream may begin with these at any time now. A move in a pass is
        // the step that is taken back.
        let at = self.riding.place.map_or(self.cursor, |p| p.0);
        let moved = |h: &&mut Hold| h.moved || !h.fresh && !h.waits.is_empty();
        for hold in self.riding.holds.iter_mut().filter(moved) {
            hold.hear(u64::MAX, at, 0);
        }
        self.drop_fresh(|_| true);
        for hold in &mut self.riding.holds {
            hold.open = false;
        }
        self.write_rides();
        self.riding.spent = true;
        if let Some(doc) = &self.doc {
            self.history.close(doc);
        }
        if held {
            // There may be no other state to go to.
            self.mix();
        }
    }
    /// An edit made `next` of the session as it was a moment ago. Whatever was
    /// written since goes into both, so that it is no part of the edit. The
    /// pass ends here unless it `goes_on` in another stream.
    pub(super) fn carry_rides(&mut self, next: &mut Session, goes_on: bool) {
        let Some(from) = self.doc.clone() else { return };
        if self.ridden().is_none() && !self.riding.waits() {
            return;
        }
        self.riding.tails = Some(vec![]);
        match goes_on {
            true => self.follow_ride(),
            false => {
                self.finish_pass();
                self.riding.streams.clear();
            }
        }
        let tails = self.riding.tails.take().unwrap_or_default();
        let written = self.riding.holds.iter_mut().filter(|h| !h.fresh);
        written.for_each(|h| h.rest.restart());
        let Some(to) = self.doc.as_ref().filter(|to| **to != from) else {
            return;
        };
        let places = solo::Solo::places(&from, next);
        let pairs = from.tracks.iter().zip(&to.tracks).zip(places);
        let back = back(next);
        for (i, ((was, is), place)) in pairs.enumerate() {
            let Some(track) = place.and_then(|n| next.tracks.get_mut(n)) else {
                continue;
            };
            if track.volume() == was.volume() {
                (track.gain, track.gain_points) = is.volume();
            } else {
                // The edit has moved or set some of it itself, and this goes on
                // top.
                for (.., ride) in tails.iter().filter(|t| t.0 == i) {
                    if let Ok(done) = write(&track.volume(), ride, back) {
                        (track.gain, track.gain_points) = done;
                    }
                }
            }
            if track.props.automation.mode == was.props.automation.mode {
                track.props.automation.mode = is.props.automation.mode;
            }
        }
        self.history.amend(from, to.clone());
    }
    /// Tracks in write mode are heard as they will be written from the very
    /// first frame of this player on, and faders that are held stay there.
    pub(super) fn arm_rides(&mut self, player: &mut Player, goes_on: bool) -> Result<()> {
        if !goes_on && !self.taken() {
            self.riding.spent = false;
            self.begin_writes(player.position());
        }
        let Some(doc) = self.doc.as_ref().filter(|_| !self.riding.holds.is_empty()) else {
            return Ok(());
        };
        let levels = self.strips(doc)?;
        let mixer = player.mixer();
        for (i, level) in levels.iter().enumerate() {
            mixer.set(i, level);
        }
        for (i, mark) in self.riding.marked(doc) {
            mixer.mark(i, mark);
        }
        self.riding.sent = curves(&levels);
        player.turn_over(&mut brotools_engine::Curves::new(self.riding.sent.clone()));
        Ok(())
    }
    /// They were made ready for nothing.
    pub(super) fn disarm_rides(&mut self) {
        self.riding.holds.retain(|h| !h.fresh);
    }
    /// Each strip as the stream should play it.
    fn strips(&self, doc: &Session) -> Result<Vec<Track>> {
        let mut levels = groups::levels(&self.riding.staged(doc), &self.solo)?;
        for (i, level) in levels.iter_mut().enumerate() {
            level.mute |= self.silent(i, &doc.tracks[i]);
        }
        Ok(levels)
    }
    /// What was written so far is one step.
    pub(super) fn end_step(&mut self) {
        self.write_rides();
        if self.riding.holds.iter().any(|h| !h.fresh) {
            return;
        }
        if let Some(doc) = &self.doc
            && self.history.close(doc)
        {
            self.status = "Volume automation written".into();
        }
    }
    /// The session gets all moves so far, and those still going on go on. A
    /// dialog or a render has the session as it was, so they wait for its end.
    pub(super) fn write_rides(&mut self) {
        if !self.riding.is_written() || self.asked() {
            return;
        }
        let Some(doc) = &mut self.doc else { return };
        // A move of the mixer that goes on has a step already.
        if self.mix_before.is_none() {
            self.history.open(|| doc.clone());
        }
        let back = back(doc);
        let mut changed = false;
        for hold in self.riding.holds.iter_mut().filter(|h| !h.fresh) {
            let track = &mut doc.tracks[hold.track];
            let now = track.volume();
            match hold.over(&now, back) {
                Ok((base, ride, done)) => {
                    changed |= done != now;
                    (track.gain, track.gain_points) = done.clone();
                    (hold.ride, hold.wrote) = (ride, Some((base, done)));
                    let Some(tails) = &mut self.riding.tails else {
                        hold.rest.restart();
                        continue;
                    };
                    // While it goes on it only gets longer.
                    let own = |t: &&(usize, bool, Ride)| t.0 == hold.track && t.1;
                    let same = tails.iter().rposition(|t| own(&t));
                    let tail = (hold.track, hold.open, hold.rest.clone());
                    match same {
                        Some(n) => tails[n] = tail,
                        None => tails.push(tail),
                    }
                }
                Err(e) => {
                    self.status = format!("Error · {e}");
                    hold.open = false;
                }
            }
        }
        self.riding.holds.retain(|h| h.open);
        for i in std::mem::take(&mut self.riding.punched) {
            let mode = &mut doc.tracks[i].props.automation.mode;
            changed |= *mode == AutomationMode::Write;
            if *mode == AutomationMode::Write {
                *mode = AutomationMode::Touch;
            }
        }
        if changed {
            self.recovery.changed();
        }
        if self.riding.place.is_none() && self.riding.holds.is_empty() && self.history.close(doc) {
            // The pass was over while a dialog was open.
            self.status = "Volume automation written".into();
        }
    }
    /// The strips and curves that the stream should play by. False if it has
    /// to be prepared again.
    pub(super) fn set_strips(&mut self) -> bool {
        let (Some(play), Some(doc)) = (&self.playback, &self.doc) else {
            return true;
        };
        let Ok(levels) = self.strips(doc) else {
            return false;
        };
        self.riding.late = false;
        if let Some(curves) = self.riding.changed(&levels) {
            let new = brotools_engine::Curves::new(curves.clone());
            self.riding.late = !self.ears.turn(play, new);
            if self.riding.late {
                // Without these the faders and marks would mean something else.
                return true;
            }
            self.riding.sent = curves;
        }
        let mut fits = true;
        let marks = self.riding.marked(doc);
        for (i, level) in levels.iter().enumerate() {
            fits &= play.mixer.set(i, level);
            if let Some(&mark) = marks.get(&i) {
                play.mixer.mark(i, mark);
            }
        }
        if let Some((mixer, _)) = &play.count {
            self.counted.level(&levels, mixer);
        }
        fits
    }
    /// Choose what the automation of a track and its group does.
    pub(super) fn set_automation(&mut self, i: usize, mode: AutomationMode) -> Result<()> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let own = doc.followers(i, Attribute::AutomationMode);
        let own = own.into_iter().collect::<BTreeSet<_>>();
        self.advance();
        self.commit_pending_mix();
        let before = self.doc.clone().ok_or("open a session")?;
        let mut next = before.clone();
        next.set_automation(i, mode, self.cursor)?;
        // Only these end what is being written, once they have the new mode.
        let kept = self.riding.clone();
        self.riding.holds.retain(|h| {
            let now = before.tracks[h.track].props.automation.mode;
            !own.contains(&h.track) || now == mode
        });
        if next == before {
            self.mix();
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
            let choice = (self.selection, self.span.clone(), self.paste_target);
            self.editing.carry = true;
            self.riding.leaving = own;
            let done = self.refresh(next, self.path.clone(), self.pool.clone());
            self.editing.carry = false;
            self.riding.leaving.clear();
            if let Err(e) = done {
                self.riding = kept;
                return Err(e);
            }
            (self.selection, self.span, self.paste_target) = choice;
            if let Some(track) = self.selection.map(|s| s.0).or(self.paste_target) {
                self.board.pick(track);
            }
        } else {
            self.doc = Some(next);
            self.recovery.changed();
            self.mix();
        }
        self.ready_writes();
        self.history.record(before);
        self.status = format!("Automation · {}", mode.name());
        Ok(())
    }
}
fn new(track: usize, level: f32, at: u64) -> Hold {
    let mut hold = Hold {
        track,
        level,
        heard: level,
        waits: vec![],
        ride: Ride::default(),
        rest: Ride::default(),
        hands: Hands::new(),
        open: true,
        fresh: false,
        moved: false,
        stood: None,
        wrote: None,
    };
    hold.note(at, 0);
    hold
}

#[cfg(test)]
#[path = "riding_tests.rs"]
mod tests;
