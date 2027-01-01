//! The automation of a stretch of time: copied, pasted, cleared, moved along
//! with an edit, or thinned out. Points made at the edges keep the values
//! outside the stretch. Playback draws a moving pan in straight pieces between
//! its points, so a new point inside a move also makes the pieces around it
//! shorter. The level there changes by less than 0.001, but by more beside hard
//! left and right, where the pan law is steep and long pieces miss it most.
use super::*;
use automation::{along, edges};
use midi::Score;
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

/// Which automation an edit is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moves {
    /// Volume, pan and mute, of the sends too, and what moves in plug-ins.
    All,
    Volume,
    /// Of the sends too.
    Pan,
    /// The controls of plug-ins.
    Plugins,
}
impl Moves {
    fn volume(self) -> bool {
        matches!(self, Self::All | Self::Volume)
    }
    fn pan(self) -> bool {
        matches!(self, Self::All | Self::Pan)
    }
    fn plugins(self) -> bool {
        matches!(self, Self::All | Self::Plugins)
    }
    fn mute(self) -> bool {
        self == Self::All
    }
    fn sends(self) -> [bool; 2] {
        [self == Self::All, self.pan()]
    }
}
/// Automation taken from one track, counted from the start of the stretch.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Automation {
    pub frames: u64,
    volume: Vec<GainPoint>,
    pan: Vec<PanPoint>,
    mute: Vec<MutePoint>,
    /// By the bus they go to, and which of the sends there it is.
    sends: Vec<Lanes>,
    /// By the plug-in, which of those in the chain it is, and the control.
    plugins: Vec<Knob>,
    /// Of surround panners, of the track or of a send as above.
    rooms: Vec<Room>,
}
type Room = (Option<(String, usize)>, Axis, Vec<GainPoint>);
type Knob = (String, usize, String, Vec<GainPoint>);
type Lanes = (String, usize, Vec<GainPoint>, Vec<PanPoint>, Vec<MutePoint>);
impl Automation {
    pub fn is_empty(&self) -> bool {
        let own = self.volume.is_empty() && self.pan.is_empty() && self.mute.is_empty();
        own && self.sends.is_empty() && self.plugins.is_empty() && self.rooms.is_empty()
    }
}

/// Where the musical positions in a stretch lie, as notes in it count them:
/// from the first tick in it, to the first one behind it.
#[derive(Clone, Debug, PartialEq)]
pub struct Beats {
    ticks: u64,
    /// Frames from its start and ticks, at every tempo change and both ends.
    spots: Vec<(u64, f64)>,
}
impl Beats {
    fn tick(&self, frame: u64) -> f64 {
        let next = self.spots.partition_point(|s| s.0 <= frame);
        let next = next.clamp(1, self.spots.len() - 1);
        let (a, b) = (self.spots[next - 1], self.spots[next]);
        a.1 + (b.1 - a.1) * (frame as f64 - a.0 as f64) / (b.0 - a.0) as f64
    }
    fn frame(&self, tick: f64) -> u64 {
        let next = self.spots.partition_point(|s| s.1 <= tick);
        let next = next.clamp(1, self.spots.len() - 1);
        let (a, b) = (self.spots[next - 1], self.spots[next]);
        let part = (tick - a.1) / (b.1 - a.1);
        (a.0 as f64 + (b.0 - a.0) as f64 * part).round() as u64
    }
}
/// The musical position of a frame, between ticks and ahead of the first too.
pub(super) fn tick_of(score: &Score, frame: u64) -> Result<f64> {
    if let Some(ahead) = score.start().checked_sub(frame).filter(|a| *a > 0) {
        return Ok(-(ahead as f64) * score.first_pace());
    }
    let next = phrases::first_tick(score, frame.checked_add(1).ok_or("no time left")?)?;
    let tick = next
        .checked_sub(1)
        .ok_or("a frame ahead of the first tick")?;
    let (at, end) = (score.frame_at_tick(tick)?, score.frame_at_tick(next)?);
    Ok(tick as f64 + (frame - at) as f64 / (end - at) as f64)
}
fn frame_of(score: &Score, tick: f64) -> Result<u64> {
    let whole = tick.max(0.).floor();
    let (at, end) = (whole as u64, whole as u64 + 1);
    let (at, end) = (score.frame_at_tick(at)?, score.frame_at_tick(end)?);
    Ok(at + ((end - at) as f64 * (tick.max(0.) - whole)).round() as u64)
}
/// Where a copied stretch goes at another tempo.
struct Fit<'a> {
    score: &'a Score,
    beats: &'a Beats,
    /// The tick there that its first one falls on.
    origin: u64,
    to: Range<u64>,
    /// Places where the tempo changes, before and after.
    bends: Vec<(u64, u64)>,
}
impl<'a> Fit<'a> {
    fn new(score: &'a Score, beats: &'a Beats, origin: u64, to: Range<u64>) -> Result<Self> {
        let mut fit = Self {
            score,
            beats,
            origin,
            to,
            bends: vec![],
        };
        let inner = &beats.spots[1..beats.spots.len() - 1];
        for &(frame, _) in inner {
            fit.bends.push((frame, fit.place(frame)?));
        }
        let frames = beats.spots[beats.spots.len() - 1].0;
        for (at, _) in score.tempos() {
            if fit.to.start < at && at < fit.to.end {
                let from = beats.frame(tick_of(score, at)? - origin as f64);
                if 0 < from && from < frames {
                    fit.bends.push((from, at - fit.to.start));
                }
            }
        }
        fit.bends.sort_unstable();
        fit.bends.dedup_by_key(|b| b.0);
        Ok(fit)
    }
    /// Where a frame goes, counted from the start there and ahead of it too.
    fn spot(&self, frame: u64) -> Result<i128> {
        let tick = self.origin as f64 + self.beats.tick(frame);
        Ok(match tick < 0. {
            true => -1,
            false => i128::from(frame_of(self.score, tick)?) - i128::from(self.to.start),
        })
    }
    fn place(&self, frame: u64) -> Result<u64> {
        let last = self.to.end - self.to.start - 1;
        Ok(self.spot(frame)?.clamp(0, last.into()) as u64)
    }
    fn points<P: Point>(&self, points: &[P]) -> Result<Vec<P>> {
        let (Some(first), Some(end)) = (points.first(), points.last()) else {
            return Ok(vec![]);
        };
        let mut all = Vec::with_capacity(points.len() + self.bends.len() + 1);
        // What comes ahead of the start there is only heard as the value at it.
        let ahead = tick_of(self.score, self.to.start)? - self.origin as f64;
        let ahead = self.beats.frame(ahead);
        if ahead > first.frame() {
            all.extend(value(points, ahead).map(|p| (ahead, 0, p)));
        }
        for p in points.iter().filter(|p| p.frame() >= ahead) {
            all.push((p.frame(), self.place(p.frame())?, *p));
        }
        // A straight line bends where the tempo changes.
        for &(from, to) in &self.bends {
            let new = value(points, from).filter(|p| !p.step());
            if let Some(new) = new.filter(|_| first.frame().max(ahead) < from && from < end.frame())
            {
                all.push((from, to, new));
            }
        }
        all.sort_by_key(|a| a.0);
        all.dedup_by_key(|a| a.0);
        let mut out = Vec::<P>::with_capacity(all.len());
        for (_, to, p) in all {
            let new = p.with(to, p.spot(), p.step());
            // Two at one frame leave the later one, but the start keeps its value.
            match out.last_mut().filter(|o| o.frame() >= to) {
                Some(old) if old.frame() > 0 => *old = new.with(old.frame(), p.spot(), p.step()),
                Some(_) => {}
                None => out.push(new),
            }
        }
        // The value at the start holds until its first tick there.
        if let Some(lead) = out
            .first()
            .copied()
            .filter(|p| first.frame() == 0 && p.frame() > 0)
        {
            out.insert(0, lead.with(0, lead.spot(), false));
        }
        Ok(out)
    }
    fn apply(&self, old: &Automation) -> Result<Automation> {
        let frames = self.to.end - self.to.start;
        let kept = |at: u64| Ok::<_, Box<dyn std::error::Error>>(self.spot(at)? == at.into());
        if old.frames == frames
            && kept(0)?
            && kept(frames)?
            && self.bends.iter().all(|b| b.0 == b.1)
        {
            return Ok(old.clone());
        }
        let send = |(bus, nth, gains, pans, mutes): &Lanes| {
            let moves = (self.points(gains)?, self.points(pans)?);
            Ok((bus.clone(), *nth, moves.0, moves.1, self.points(mutes)?))
        };
        let knob = |(plugin, nth, id, points): &Knob| {
            Ok((plugin.clone(), *nth, id.clone(), self.points(points)?))
        };
        let room = |(send, axis, points): &Room| Ok((send.clone(), *axis, self.points(points)?));
        Ok(Automation {
            rooms: old.rooms.iter().map(room).collect::<Result<_>>()?,
            plugins: old.plugins.iter().map(knob).collect::<Result<_>>()?,
            frames,
            volume: self.points(&old.volume)?,
            pan: self.points(&old.pan)?,
            mute: self.points(&old.mute)?,
            sends: old.sends.iter().map(send).collect::<Result<_>>()?,
        })
    }
}
/// The last value, held to the end of a piece, so that the next one starts anew.
fn follow_on<P: Point>(all: &mut Vec<P>, at: u64, piece: &[P], frames: u64) {
    all.extend(
        piece
            .iter()
            .map(|p| p.with(at + p.frame(), p.spot(), p.step())),
    );
    if let Some(p) = piece.last().filter(|p| p.frame() + 1 < frames) {
        all.push(p.with(at + frames - 1, p.spot(), p.step()));
    }
}
impl Automation {
    /// The same at the tempo of this range, as notes copied along with it.
    pub fn fitted(&self, doc: &Session, beats: &Beats, to: Range<u64>) -> Result<Self> {
        if to.is_empty() {
            return Err("select a range first".into());
        }
        self.fitted_at(&Score::compile(doc)?, beats, to)
    }
    /// The same for many, with the clock of the session.
    pub fn fitted_at(&self, score: &Score, beats: &Beats, to: Range<u64>) -> Result<Self> {
        // Only silence is pasted ahead of bar 1, and it keeps its length.
        if to.start < score.start() && to.end - to.start == self.frames {
            return Ok(self.clone());
        }
        let origin = phrases::first_tick(score, to.start)?;
        Fit::new(score, beats, origin, to)?.apply(self)
    }
    /// Refuses more points than one edit may make, before any copy is made.
    pub fn fits<'a>(all: impl IntoIterator<Item = &'a Self>, times: u64) -> Result<()> {
        let sizes = all.into_iter().map(Self::size).sum::<u64>();
        match sizes.checked_mul(times).is_some_and(|n| n <= MOST) {
            true => Ok(()),
            false => Err(FULL.into()),
        }
    }
    /// How many points one copy can take.
    fn size(&self) -> u64 {
        let sends = self.sends.iter();
        let sends = sends.map(|s| s.2.len() + s.3.len() + s.4.len() + 3);
        let plugins = self.plugins.iter().map(|k| k.3.len() + 1);
        let own = self.volume.len() + self.pan.len() + self.mute.len() + 3;
        let rooms = self.rooms.iter().map(|r| r.2.len() + 1);
        (own + sends.sum::<usize>() + plugins.chain(rooms).sum::<usize>()) as u64
    }
    fn append(&mut self, new: &Self) {
        let at = self.frames;
        follow_on(&mut self.volume, at, &new.volume, new.frames);
        follow_on(&mut self.pan, at, &new.pan, new.frames);
        follow_on(&mut self.mute, at, &new.mute, new.frames);
        for (all, new_lane) in self.sends.iter_mut().zip(&new.sends) {
            follow_on(&mut all.2, at, &new_lane.2, new.frames);
            follow_on(&mut all.3, at, &new_lane.3, new.frames);
            follow_on(&mut all.4, at, &new_lane.4, new.frames);
        }
        for (all, new_lane) in self.plugins.iter_mut().zip(&new.plugins) {
            follow_on(&mut all.3, at, &new_lane.3, new.frames);
        }
        for (all, new_lane) in self.rooms.iter_mut().zip(&new.rooms) {
            follow_on(&mut all.2, at, &new_lane.2, new.frames);
        }
        self.frames += new.frames;
    }
    /// What of it cannot go to this track.
    pub fn missing(&self, track: &Track) -> Missing {
        Missing {
            sends: self.sends.iter().any(|(bus, nth, ..)| {
                let own = track.routing.sends.iter().filter(|s| s.bus == *bus);
                own.count() <= *nth
            }),
            plugins: self.plugins.iter().any(|k| track.slot_for(k).is_none()),
            rooms: self.rooms.iter().any(|(send, ..)| {
                let own = match send {
                    None => track.props.surround.as_ref(),
                    Some((bus, nth)) => {
                        let mut all = track.routing.sends.iter().filter(|s| s.bus == *bus);
                        all.nth(*nth).and_then(|s| s.surround.as_ref())
                    }
                };
                own.is_none()
            }),
        }
    }
}
/// What a track has no place for, as it does not have it or it is frozen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Missing {
    pub sends: bool,
    pub plugins: bool,
    pub rooms: bool,
}
impl std::ops::BitOr for Missing {
    type Output = Self;
    fn bitor(self, other: Self) -> Self {
        Self {
            sends: self.sends || other.sends,
            plugins: self.plugins || other.plugins,
            rooms: self.rooms || other.rooms,
        }
    }
}
impl Track {
    /// The insert that takes these points: the same one of its kind, unless the
    /// frozen audio has it.
    fn slot_for(&self, (plugin, nth, id, _): &Knob) -> Option<usize> {
        let all = self.inserts.iter().enumerate();
        let (n, insert) = all.filter(|(_, i)| i.kind() == *plugin).nth(*nth)?;
        (!self.holds_insert(n) && insert.resting(id).is_some()).then_some(n)
    }
}
/// Copies of these behind their range, as often as the notes in it are repeated,
/// each at the tempo where it goes.
pub(super) fn repeated(
    doc: &Session,
    parts: &[(usize, Automation)],
    (range, after): (&Range<u64>, &Range<u64>),
    times: u32,
) -> Result<Vec<(usize, Automation)>> {
    let beats = doc.beats_of(range)?;
    let score = Score::compile(doc)?;
    let sizes = parts.iter().map(|p| p.1.size()).sum::<u64>();
    if sizes.saturating_mul(times.into()) > MOST {
        return Err(FULL.into());
    }
    let first = phrases::first_tick(&score, range.end)?;
    let place = |n: u64| {
        let ticks = beats.ticks.checked_mul(n);
        let tick = ticks.and_then(|t| first.checked_add(t));
        Ok::<_, Box<dyn std::error::Error>>(tick.ok_or("no time left")?)
    };
    let mut out = parts
        .iter()
        .map(|(i, old)| {
            let bare = |s: &Lanes| (s.0.clone(), s.1, vec![], vec![], vec![]);
            let sends = old.sends.iter().map(bare).collect();
            let bare = |k: &Knob| (k.0.clone(), k.1, k.2.clone(), vec![]);
            let plugins = old.plugins.iter().map(bare).collect();
            let bare = |r: &Room| (r.0.clone(), r.1, vec![]);
            let new = Automation {
                rooms: old.rooms.iter().map(bare).collect(),
                sends,
                plugins,
                ..Default::default()
            };
            (*i, new)
        })
        .collect::<Vec<_>>();
    // Tempo changes add points.
    let mut left = MOST;
    let mut at = after.start;
    for n in 0..u64::from(times) {
        let end = match n + 1 == u64::from(times) {
            true => after.end,
            false => score.frame_at_tick(place(n + 1)?)?.min(after.end),
        };
        if at < end {
            let fit = Fit::new(&score, &beats, place(n)?, at..end)?;
            for ((_, all), (_, old)) in out.iter_mut().zip(parts) {
                let new = fit.apply(old)?;
                left = left.checked_sub(new.size()).ok_or(FULL)?;
                all.append(&new);
            }
            at = end;
        }
    }
    Ok(out)
}

/// How far thinned automation may be from what it was, as a share of the value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Thin {
    Little,
    #[default]
    Some,
    More,
    Most,
}
impl Thin {
    pub(super) fn slack(self) -> f64 {
        match self {
            Self::Little => 0.002,
            Self::Some => 0.01,
            Self::More => 0.03,
            Self::Most => 0.1,
        }
    }
    /// Of a line of levels, or of places in a field.
    pub(super) fn thin(self, line: &[(u64, f32)], field: bool) -> Vec<(u64, f32)> {
        let all = 0..u64::MAX;
        let (share, step) = (self.slack(), false);
        if field {
            let point = |&(frame, left): &(u64, f32)| PanPoint {
                frame,
                left,
                right: None,
                step,
            };
            let points = line.iter().map(point).collect::<Vec<_>>();
            let thin = thinned(&points, &all, share).into_iter();
            return thin.map(|p| (p.frame, p.left)).collect();
        }
        let point = |&(frame, gain): &(u64, f32)| GainPoint { frame, gain, step };
        let points = line.iter().map(point).collect::<Vec<_>>();
        let thin = thinned(&points, &all, share).into_iter();
        thin.map(|p| (p.frame, p.gain)).collect()
    }
}

pub(super) trait Point: Copy {
    /// Whether 1 and -1 are the ends of a field, which are left and reached at
    /// a frame that can be heard.
    const FIELD: bool;
    fn frame(self) -> u64;
    fn step(self) -> bool;
    fn spot(self) -> [f32; 2];
    fn with(self, frame: u64, spot: [f32; 2], step: bool) -> Self;
    /// How much this value may change when it is thinned.
    fn slack(self, share: f64) -> f64;
}
impl Point for GainPoint {
    const FIELD: bool = false;
    fn frame(self) -> u64 {
        self.frame
    }
    fn step(self) -> bool {
        self.step
    }
    fn spot(self) -> [f32; 2] {
        [self.gain, 0.]
    }
    fn with(self, frame: u64, [gain, _]: [f32; 2], step: bool) -> Self {
        Self { frame, gain, step }
    }
    fn slack(self, share: f64) -> f64 {
        // Below -40 dB nobody hears the difference.
        share * f64::from(self.gain.max(0.01))
    }
}
/// It always holds, so nothing lies between two of them.
impl Point for MutePoint {
    const FIELD: bool = false;
    fn frame(self) -> u64 {
        self.frame
    }
    fn step(self) -> bool {
        true
    }
    fn spot(self) -> [f32; 2] {
        [f32::from(u8::from(self.mute)), 0.]
    }
    fn with(self, frame: u64, [mute, _]: [f32; 2], _: bool) -> Self {
        Self {
            frame,
            mute: mute > 0.5,
        }
    }
    fn slack(self, _: f64) -> f64 {
        0.
    }
}
impl Point for PanPoint {
    const FIELD: bool = true;
    fn frame(self) -> u64 {
        self.frame
    }
    fn step(self) -> bool {
        self.step
    }
    fn spot(self) -> [f32; 2] {
        [self.left, self.right.unwrap_or(0.)]
    }
    fn with(self, frame: u64, [left, right]: [f32; 2], step: bool) -> Self {
        Self {
            frame,
            left,
            right: self.right.map(|_| right),
            step,
        }
    }
    fn slack(self, share: f64) -> f64 {
        share
    }
}

/// The value at a frame, as a point there.
fn value<P: Point>(points: &[P], frame: u64) -> Option<P> {
    let next = points.partition_point(|p| p.frame() <= frame);
    let Some(left) = next.checked_sub(1).map(|n| points[n]) else {
        return points.first().map(|p| p.with(frame, p.spot(), false));
    };
    let Some(right) = points.get(next).filter(|_| !left.step()) else {
        return Some(left.with(frame, left.spot(), left.step()));
    };
    if left.frame() == frame {
        return Some(left);
    }
    Some(left.with(frame, on_ramp(&left, right, frame), false))
}
/// Between two points, rounded as playback does it.
fn on_ramp<P: Point>(left: &P, right: &P, frame: u64) -> [f32; 2] {
    let part = (frame - left.frame(), right.frame() - left.frame());
    let (a, b) = (left.spot(), right.spot());
    [0, 1].map(|n| along(a[n], b[n], part))
}
/// The points that a part of a ramp needs between its new ends, so that it
/// leaves and reaches the ends of the field at the same frames as before. The
/// new ends are rounded, and that alone could move these frames far. `from` and
/// `to` may not have another point between them.
pub(super) fn guards<P: Point>(points: &[P], from: u64, to: u64) -> Vec<P> {
    let next = points.partition_point(|p| p.frame() <= from);
    let ramp = next.checked_sub(1).map(|n| points[n]);
    let ramp = ramp.filter(|p| P::FIELD && !p.step()).zip(points.get(next));
    let Some((left, right)) = ramp.filter(|r| r.1.frame() >= to && from < to) else {
        return vec![];
    };
    let at = |frame| match frame == right.frame() {
        true => right.spot(),
        false => on_ramp(&left, right, frame),
    };
    let (a, b) = (left.spot(), right.spot());
    let turns = |n: usize| {
        let all = edges(a[n], b[n], right.frame() - left.frame());
        all.map(|t| t.map(|t| left.frame() + t))
    };
    let turns = [turns(0), turns(1)];
    let mut frames = BTreeSet::from([from, to]);
    loop {
        let all = frames.iter().copied().collect::<Vec<_>>();
        let mut lost = Vec::new();
        for w in all.windows(2) {
            let inside = |t: &u64| w[0] < *t && *t <= w[1];
            let (x, y) = (at(w[0]), at(w[1]));
            for (n, own) in turns.iter().enumerate() {
                let old = own.map(|t| t.filter(inside));
                let new = edges(x[n], y[n], w[1] - w[0]);
                if new.map(|t| t.map(|t| w[0] + t)) != old {
                    lost.extend(old.into_iter().flatten().flat_map(|t| [t - 1, t]));
                }
            }
        }
        let count = frames.len();
        frames.extend(lost);
        if frames.len() == count {
            break;
        }
    }
    let inner = frames.into_iter().filter(|&f| from < f && f < to);
    inner.map(|f| left.with(f, at(f), false)).collect()
}
/// Adds the curve from the last point there up to this frame, with one there.
fn lead_to<P: Point>(out: &mut Vec<P>, points: &[P], to: u64) {
    if let Some(last) = out.last().map(|p| p.frame()) {
        out.extend(guards(points, last, to));
    }
    out.extend(value(points, to));
}
/// Adds the curve from this frame up to the next point.
fn lead_from<P: Point>(out: &mut Vec<P>, points: &[P], from: u64) {
    out.extend(value(points, from));
    let next = points.partition_point(|p| p.frame() <= from);
    if let Some(next) = points.get(next) {
        out.extend(guards(points, from, next.frame()));
    }
}
/// Remove those of the points made at these frames that change nothing.
fn tidy<P: Point>(points: &mut Vec<P>, made: &[u64]) {
    let mut made = made.to_vec();
    made.sort_unstable();
    let mut made = made.into_iter().peekable();
    let mut out = Vec::<P>::with_capacity(points.len());
    for (n, p) in points.iter().enumerate() {
        while made.next_if(|&f| f < p.frame()).is_some() {}
        if made.peek() == Some(&p.frame()) {
            let same = |o: Option<&P>| o.is_none_or(|o| o.spot() == p.spot());
            let (before, after) = (out.last(), points.get(n + 1));
            let held = before.is_some_and(|b| b.step()) && p.step();
            let alone = before.is_none() && after.is_none();
            if !alone && same(before) && (same(after) || held) {
                continue;
            }
        }
        out.push(*p);
    }
    *points = out;
}
pub(super) fn part<P: Point>(points: &[P], range: &Range<u64>) -> Vec<P> {
    let last = range.end - 1;
    let mut out = Vec::new();
    let inside = |p: &&P| range.start < p.frame() && p.frame() < range.end;
    let mut inner = points.iter().filter(inside).copied().peekable();
    match inner.peek() {
        Some(_) => lead_from(&mut out, points, range.start),
        None => out.extend(value(points, range.start)),
    }
    out.extend(inner);
    if out.last().is_some_and(|p| p.frame() < last) {
        lead_to(&mut out, points, last);
        tidy(&mut out, &[last]);
    }
    out.iter_mut()
        .for_each(|p| *p = p.with(p.frame() - range.start, p.spot(), p.step()));
    out
}
/// Put these points in place of what is in each of the ranges, which come one
/// after the other. `rest` is the value of a lane without points.
pub(super) fn woven<P: Point>(points: &[P], pieces: &[(Range<u64>, Vec<P>)], rest: P) -> Vec<P> {
    let own = [rest.with(0, rest.spot(), false)];
    let points = if points.is_empty() { &own } else { points };
    let many = pieces.iter().map(|p| p.1.len() + 3).sum::<usize>();
    let mut out = Vec::<P>::with_capacity(points.len() + many);
    let mut made = Vec::new();
    // Where the old points show again, and how many are left behind by then.
    let (mut at, mut past) = (0, 0);
    for (n, (range, new)) in pieces.iter().enumerate() {
        if at < range.start {
            let next = points.partition_point(|p| p.frame() < range.start);
            let between = points.get(past..next).unwrap_or_default();
            if n > 0 {
                match between.is_empty() {
                    true => out.extend(value(points, at)),
                    false => lead_from(&mut out, points, at),
                }
                made.push(at);
            }
            out.extend(between);
            let edge = range.start - 1;
            made.push(edge);
            if out.last().is_none_or(|p| p.frame() < edge) {
                lead_to(&mut out, points, edge);
            }
        }
        let last = range.end - 1;
        let own = |p: &P| p.with(range.start + p.frame(), p.spot(), p.step());
        out.extend(new.iter().map(own));
        if out.last().is_some_and(|p| p.frame() < last) {
            let end = value(new, last - range.start);
            out.extend(end.as_ref().map(own));
            made.push(last);
        }
        at = range.end;
        past = points.partition_point(|p| p.frame() <= at);
    }
    if !pieces.is_empty() {
        lead_from(&mut out, points, at);
        made.push(at);
    }
    out.extend(&points[past..]);
    // Only points that were not there before may go.
    made.retain(|f| points.binary_search_by_key(f, |p| p.frame()).is_err());
    tidy(&mut out, &made);
    out
}
/// Take the points out. What is on either side keeps its slope.
pub(super) fn cleared<P: Point>(points: &[P], range: &Range<u64>) -> Vec<P> {
    let mut out = Vec::<P>::with_capacity(points.len() + 2);
    out.extend(points.iter().filter(|p| p.frame() < range.start));
    lead_to(&mut out, points, range.start);
    lead_from(&mut out, points, range.end);
    out.extend(points.iter().filter(|p| p.frame() > range.end));
    let mut made = vec![range.start, range.end];
    made.retain(|f| points.binary_search_by_key(f, |p| p.frame()).is_err());
    tidy(&mut out, &made);
    out
}
/// Take the time out, so that what follows moves up.
fn closed<P: Point>(points: &[P], range: &Range<u64>) -> Vec<P> {
    let mut out = Vec::<P>::with_capacity(points.len() + 2);
    let length = range.end - range.start;
    out.extend(points.iter().filter(|p| p.frame() < range.start));
    let mut made = vec![range.start];
    if let Some(edge) = range.start.checked_sub(1)
        && out.last().is_none_or(|p| p.frame() < edge)
    {
        lead_to(&mut out, points, edge);
        made.push(edge);
    }
    let mut after = Vec::new();
    lead_from(&mut after, points, range.end);
    let after = after
        .into_iter()
        .chain(points.iter().filter(|p| p.frame() > range.end).copied());
    out.extend(after.map(|p| p.with(p.frame() - length, p.spot(), p.step())));
    tidy(&mut out, &made);
    out
}
/// Put time in. The value ahead of it holds until what follows.
fn opened<P: Point>(points: &[P], at: u64, frames: u64) -> Result<Vec<P>> {
    let mut out = Vec::<P>::with_capacity(points.len() + 3);
    out.extend(points.iter().filter(|p| p.frame() < at));
    let mut made = Vec::new();
    if let Some(edge) = at.checked_sub(1)
        && let Some(held) = value(points, edge)
        && !out.is_empty()
    {
        if out.last().is_some_and(|p| p.frame() == edge) {
            out.pop();
        } else {
            made.push(edge);
            let last = out.last().map_or(0, |p| p.frame());
            out.extend(guards(points, last, edge));
        }
        out.push(held.with(edge, held.spot(), true));
    }
    let mut after = Vec::new();
    lead_from(&mut after, points, at);
    let after = after
        .into_iter()
        .chain(points.iter().filter(|p| p.frame() > at).copied());
    for p in after {
        let frame = p.frame().checked_add(frames);
        let frame = frame.ok_or("no time left to insert")?;
        out.push(p.with(frame, p.spot(), p.step()));
    }
    made.push(at + frames);
    tidy(&mut out, &made);
    Ok(out)
}
/// Move stretches, each by its own distance. All are taken from where they were,
/// cleared there, and then put in place of what is where they go.
fn carried<P: Point>(points: &[P], all: &[(Range<u64>, i64)]) -> Result<Vec<P>> {
    let mut out = points.to_vec();
    let Some(first) = points.first() else {
        return Ok(out);
    };
    let all = || all.iter().filter(|m| m.1 != 0 && !m.0.is_empty());
    for (range, _) in all() {
        out = cleared(&out, range);
    }
    for (range, by) in all() {
        let to = |at: u64| at.checked_add_signed(*by).ok_or("move leaves the session");
        let to = to(range.start)?..to(range.end)?;
        out = woven(&out, &[(to, part(points, range))], *first);
    }
    Ok(out)
}
/// Drop points that lie almost on the line between those that stay.
pub(super) fn thinned<P: Point>(points: &[P], range: &Range<u64>, share: f64) -> Vec<P> {
    let mut out = Vec::<P>::with_capacity(points.len());
    let inside = |p: &P| range.contains(&p.frame());
    let mut n = 0;
    while n < points.len() {
        let from = points[n];
        out.push(from);
        n += 1;
        if !inside(&from) {
            continue;
        }
        // The slopes that pass every point so far closely enough.
        let mut cone = [[f64::NEG_INFINITY, f64::INFINITY]; 2];
        let mut last = n;
        for (i, p) in points.iter().enumerate().skip(n) {
            if from.step() || !inside(p) {
                break;
            }
            let span = (p.frame() - from.frame()) as f64;
            let (a, b) = (from.spot(), p.spot());
            let rise = |n: usize| f64::from(b[n]) - f64::from(a[n]);
            let fits = |n: usize| (cone[n][0]..=cone[n][1]).contains(&(rise(n) / span));
            if fits(0) && fits(1) {
                last = i;
            } else {
                break;
            }
            if p.step() {
                break;
            }
            let slack = p.slack(share);
            for (n, [low, high]) in cone.iter_mut().enumerate() {
                *low = low.max((rise(n) - slack) / span);
                *high = high.min((rise(n) + slack) / span);
            }
        }
        n = n.max(last);
    }
    out
}

impl Track {
    /// Whether it has any automation.
    pub fn rides(&self) -> bool {
        let own = !(self.gain_points.is_empty()
            && self.pan_points.is_empty()
            && self.trim_points().is_empty());
        own || !self.mute_points.is_empty()
            || self.props.surround.as_ref().is_some_and(|s| s.is_ridden())
            || self.inserts.iter().any(plugins::Insert::is_ridden)
            || self.routing.sends.iter().any(Send::rides)
    }
    /// Gives the points of every line of automation other frames, in the same order.
    pub(super) fn each_line(
        &mut self,
        to: &mut dyn FnMut(&[u64]) -> Result<Vec<u64>>,
    ) -> Result<()> {
        fn put<P: Point>(
            points: &[P],
            to: &mut dyn FnMut(&[u64]) -> Result<Vec<u64>>,
        ) -> Result<Vec<P>> {
            let frames = points.iter().map(|p| p.frame()).collect::<Vec<_>>();
            let all = points.iter().zip(to(&frames)?);
            Ok(all.map(|(p, at)| p.with(at, p.spot(), p.step())).collect())
        }
        let to = std::cell::RefCell::new(to);
        self.lanes(
            Moves::All,
            &mut |p| put(p, *to.borrow_mut()),
            &mut |p| put(p, *to.borrow_mut()),
            &mut |p| put(p, *to.borrow_mut()),
        )
    }
    fn lanes(
        &mut self,
        what: Moves,
        gain: &mut impl FnMut(&[GainPoint]) -> Result<Vec<GainPoint>>,
        pan: &mut impl FnMut(&[PanPoint]) -> Result<Vec<PanPoint>>,
        mute: &mut impl FnMut(&[MutePoint]) -> Result<Vec<MutePoint>>,
    ) -> Result<()> {
        if what.mute() {
            let sends = self.routing.sends.iter_mut().map(|s| &mut s.mute_points);
            for points in std::iter::once(&mut self.mute_points).chain(sends) {
                if !points.is_empty() {
                    *points = mute(points)?.into();
                }
            }
        }
        let [send_gain, send_pan] = what.sends();
        if what.volume() && !self.trim_points().is_empty() {
            self.set_trim_points(gain(self.trim_points())?.into());
        }
        if send_gain {
            for send in &mut self.routing.sends {
                if !send.trim_points.is_empty() {
                    send.trim_points = gain(&send.trim_points)?.into();
                }
            }
        }
        let sends = self.routing.sends.iter_mut();
        let sends = sends.map(|s| (&mut s.gain_points, &mut s.pan_points, send_gain, send_pan));
        let own = (
            &mut self.gain_points,
            &mut self.pan_points,
            what.volume(),
            what.pan(),
        );
        for (gains, pans, volume, moves) in std::iter::once(own).chain(sends) {
            // A lane without points has nothing to lose.
            if volume && !gains.is_empty() {
                *gains = gain(gains)?.into();
            }
            if moves && !pans.is_empty() {
                *pans = pan(pans)?.into();
            }
        }
        let places = self.routing.sends.iter_mut();
        let places = places.filter(|_| send_pan).map(|s| &mut s.surround);
        let own = what.pan().then_some(&mut self.props.surround);
        for place in places.chain(own).flatten().filter(|s| s.is_ridden()) {
            for points in place.every_line().filter(|p| !p.is_empty()) {
                *points = gain(points)?.into();
            }
        }
        // Frozen audio already has the moves of its plug-ins.
        let held = self.frozen.as_ref().map_or(0, |f| f.inserts);
        let open = self.inserts.iter_mut().skip(held);
        for insert in open.filter(|_| what.plugins()) {
            for points in insert.moves.values_mut().filter(|p| !p.is_empty()) {
                *points = gain(points)?.into();
            }
        }
        Ok(())
    }
}
impl Session {
    /// The musical positions in a range.
    pub fn beats_of(&self, range: &Range<u64>) -> Result<Beats> {
        if range.is_empty() {
            return Err("select a range first".into());
        }
        let score = Score::compile(self)?;
        let first = phrases::first_tick(&score, range.start)?;
        let end = phrases::first_tick(&score, range.end)?;
        // Time ahead of bar 1 counts as the notes in it do.
        let lead = phrases::lead(&score, range)?;
        let start = first as f64 - lead as f64;
        let mut spots = vec![(0, tick_of(&score, range.start)? - start)];
        for (frame, _) in score.tempos() {
            if range.start < frame && frame < range.end {
                spots.push((frame - range.start, tick_of(&score, frame)? - start));
            }
        }
        spots.push((range.end - range.start, tick_of(&score, range.end)? - start));
        spots.dedup_by_key(|s| s.0);
        Ok(Beats {
            ticks: end - first + lead,
            spots,
        })
    }
    /// The automation of a track in this range, with its value at both ends.
    pub fn copy_automation(
        &self,
        track: usize,
        range: Range<u64>,
        what: Moves,
    ) -> Result<Automation> {
        let track = self.tracks.get(track).ok_or("unknown track")?;
        if range.is_empty() {
            return Err("select a range first".into());
        }
        let mut out = Automation {
            frames: range.end - range.start,
            ..Default::default()
        };
        if what.volume() {
            out.volume = part(&track.gain_points, &range);
        }
        if what.pan() {
            out.pan = part(&track.pan_points, &range);
        }
        if what.mute() {
            out.mute = part(&track.mute_points, &range);
        }
        let [gain, pan] = what.sends();
        for (n, send) in track.routing.sends.iter().enumerate() {
            let gains = if gain { &*send.gain_points } else { &[] };
            let pans = if pan { &*send.pan_points } else { &[] };
            let mutes = if what.mute() { &*send.mute_points } else { &[] };
            if !(gains.is_empty() && pans.is_empty() && mutes.is_empty()) {
                let parts = (part(gains, &range), part(pans, &range));
                let mutes = part(mutes, &range);
                let bus = send.bus.clone();
                let nth = track.routing.sends[..n].iter().filter(|s| s.bus == bus);
                out.sends
                    .push((bus.clone(), nth.count(), parts.0, parts.1, mutes));
            }
        }
        let mut room = |own: &Option<Box<Surround>>, send: Option<(String, usize)>| {
            for axis in Axis::ALL {
                let points = own.as_ref().map(|s| s.line(axis)).unwrap_or_default();
                if !points.is_empty() {
                    out.rooms.push((send.clone(), axis, part(&points, &range)));
                }
            }
        };
        if what.pan() {
            room(&track.props.surround, None);
            for (n, send) in track.routing.sends.iter().enumerate() {
                let ahead = track.routing.sends[..n].iter();
                let nth = ahead.filter(|s| s.bus == send.bus).count();
                room(&send.surround, Some((send.bus.clone(), nth)));
            }
        }
        for (n, insert) in track.inserts.iter().enumerate().filter(|_| what.plugins()) {
            let same = track.inserts[..n]
                .iter()
                .filter(|i| i.kind() == insert.kind());
            let nth = same.count();
            for (id, points) in insert.moves.iter().filter(|m| !m.1.is_empty()) {
                let own = (insert.kind(), nth, id.clone());
                out.plugins
                    .push((own.0, own.1, own.2, part(points, &range)));
            }
        }
        Ok(out)
    }
    /// Put automation in this range of each track, as often as it takes to fill
    /// it. The other side of a pair takes the same, unless it has its own here.
    /// What there is none of stays, and sends the track does not have are left
    /// out. Returns whether anything changed.
    pub fn paste_automation(
        &mut self,
        rows: &[(usize, &Automation)],
        range: Range<u64>,
    ) -> Result<bool> {
        let rows = rows.iter().map(|&(i, new)| (i, range.clone(), new));
        self.paste_pieces(&rows.collect::<Vec<_>>())
    }
    /// The same with a range for each piece. Those of a track may not overlap.
    pub fn paste_pieces(&mut self, rows: &[(usize, Range<u64>, &Automation)]) -> Result<bool> {
        let mut own = BTreeMap::<_, Vec<(Range<u64>, &Automation)>>::new();
        for (i, range, new) in rows {
            if range.is_empty() || new.frames == 0 {
                return Err("select a range first".into());
            }
            own.entry(*i).or_default().push((range.clone(), *new));
        }
        let mut count = 0u64;
        for (i, all) in own.clone() {
            for side in self.sides(i) {
                own.entry(side).or_insert_with(|| all.clone());
            }
        }
        for all in own.values_mut() {
            all.sort_by_key(|p| p.0.start);
            if all.windows(2).any(|p| p[1].0.start < p[0].0.end) {
                return Err("the pieces of automation overlap".into());
            }
            for (range, new) in all {
                let times = (range.end - range.start).div_ceil(new.frames);
                let all = times.checked_mul(new.size());
                count = count.saturating_add(all.unwrap_or(u64::MAX));
            }
        }
        if count > MOST {
            return Err(FULL.into());
        }
        let tracks = own.keys().copied().collect();
        self.moved(&tracks, |i, t| {
            let all = &own[&i];
            let odd = |pan: Option<Pan>, points: &[PanPoint]| {
                let side = pan.map(|p| p.right.is_some());
                !points.is_empty() && side != points.first().map(|p| p.right.is_some())
            };
            let name = &t.name;
            let refused = || format!("the pan automation does not fit {name}");
            if all.iter().any(|(_, new)| odd(t.pan, &new.pan)) {
                return Err(refused().into());
            }
            let unity = GainPoint {
                frame: 0,
                gain: 1.,
                step: false,
            };
            fill(&mut t.gain_points, all, |new| &new.volume, unity);
            if let Some(pan) = t.pan {
                fill(&mut t.pan_points, all, |new| &new.pan, still(pan));
            }
            let button = |mute| MutePoint { frame: 0, mute };
            fill(&mut t.mute_points, all, |new| &new.mute, button(t.mute));
            let room = |own: &mut Option<Box<Surround>>, key: Option<(&str, usize)>| {
                let Some(own) = own else { return };
                for axis in Axis::ALL {
                    let lane = |new: &'_ Automation| {
                        let same = |r: &&Room| {
                            r.1 == axis && r.0.as_ref().map(|s| (s.0.as_str(), s.1)) == key
                        };
                        new.rooms
                            .iter()
                            .find(same)
                            .map(|r| r.2.clone())
                            .unwrap_or_default()
                    };
                    if all.iter().any(|(_, new)| !lane(new).is_empty()) {
                        let gain = own.spot(axis);
                        let mut points = own.line(axis);
                        fill(&mut points, all, lane, GainPoint { gain, ..unity });
                        own.set_line(axis, points);
                    }
                }
            };
            room(&mut t.props.surround, None);
            let mut nth = BTreeMap::new();
            for send in t.routing.sends.iter_mut() {
                let count = nth.entry(send.bus.clone()).or_insert(0);
                let key = (send.bus.as_str(), *count);
                *count += 1;
                room(&mut send.surround, Some(key));
                let lane = |new: &'_ Automation| {
                    let mut lanes = new.sends.iter();
                    lanes.position(|s| (s.0.as_str(), s.1) == key)
                };
                let gains = |new: &'_ Automation| lane(new).map(|n| new.sends[n].2.clone());
                let pans = |new: &'_ Automation| lane(new).map(|n| new.sends[n].3.clone());
                let pans = |new: &'_ Automation| pans(new).unwrap_or_default();
                if all.iter().any(|(_, new)| odd(send.pan, &pans(new))) {
                    return Err(refused().into());
                }
                fill(
                    &mut send.gain_points,
                    all,
                    |new| gains(new).unwrap_or_default(),
                    unity,
                );
                if let Some(pan) = send.pan {
                    fill(&mut send.pan_points, all, pans, still(pan));
                }
                let mutes = |new: &'_ Automation| lane(new).map(|n| new.sends[n].4.clone());
                fill(
                    &mut send.mute_points,
                    all,
                    |new| mutes(new).unwrap_or_default(),
                    button(send.mute),
                );
            }
            let knobs = all.iter().flat_map(|(_, new)| &new.plugins);
            let places = knobs.filter_map(|k| Some(((t.slot_for(k)?, k.2.clone()), k)));
            for ((n, id), knob) in places.collect::<BTreeMap<_, _>>() {
                let insert = &mut t.inserts[n];
                let Some(gain) = insert.resting(&id) else {
                    continue;
                };
                let lane = |new: &'_ Automation| {
                    let mut own = new.plugins.iter();
                    let own = own.find(|k| (&k.0, k.1, &k.2) == (&knob.0, knob.1, &knob.2));
                    own.map(|k| k.3.clone()).unwrap_or_default()
                };
                let mut points = insert.moves.get(&id).cloned().unwrap_or_default();
                fill(&mut points, all, lane, GainPoint { gain, ..unity });
                if !points.is_empty() {
                    insert.moves.insert(id, points);
                }
            }
            Ok(())
        })
    }
    /// Remove the automation in this range. It then moves straight from the
    /// value at one end to that at the other.
    pub fn clear_automation(
        &mut self,
        tracks: &BTreeSet<usize>,
        range: Range<u64>,
        what: Moves,
    ) -> Result<bool> {
        if range.is_empty() {
            return Err("select a range first".into());
        }
        self.moved(tracks, |_, t| {
            t.lanes(
                what,
                &mut |p| Ok(cleared(p, &range)),
                &mut |p| Ok(cleared(p, &range)),
                &mut |p| Ok(cleared(p, &range)),
            )
        })
    }
    /// Take this time out of the automation, as closing a gap does with clips.
    pub fn close_automation(
        &mut self,
        tracks: &BTreeSet<usize>,
        range: Range<u64>,
    ) -> Result<bool> {
        if range.is_empty() {
            return Err("select a range first".into());
        }
        self.moved(tracks, |_, t| {
            t.thawed()?;
            t.lanes(
                Moves::All,
                &mut |p| Ok(closed(p, &range)),
                &mut |p| Ok(closed(p, &range)),
                &mut |p| Ok(closed(p, &range)),
            )
        })
    }
    /// Move the automation from here on later.
    pub fn open_automation(
        &mut self,
        tracks: &BTreeSet<usize>,
        at: u64,
        frames: u64,
    ) -> Result<bool> {
        at.checked_add(frames).ok_or("no time left to insert")?;
        if frames == 0 {
            return Ok(false);
        }
        self.moved(tracks, |_, t| {
            t.thawed()?;
            t.lanes(
                Moves::All,
                &mut |p| opened(p, at, frames),
                &mut |p| opened(p, at, frames),
                &mut |p| opened(p, at, frames),
            )
        })
    }
    /// Move the automation of these stretches of tracks. Each side of a pair is
    /// named on its own.
    pub fn carry_automation(&mut self, moved: &Moved) -> Result<bool> {
        self.moved(&moved.keys().copied().collect(), |i, t| {
            let Some(all) = moved.get(&i) else {
                return Ok(());
            };
            if t.rides() && all.iter().any(|m| m.1 != 0) {
                t.thawed()?;
            }
            t.lanes(
                Moves::All,
                &mut |p| carried(p, all),
                &mut |p| carried(p, all),
                &mut |p| carried(p, all),
            )
        })
    }
    /// Remove points of dense automation that hardly change it.
    pub fn thin_automation(
        &mut self,
        tracks: &BTreeSet<usize>,
        range: Range<u64>,
        what: Moves,
        degree: Thin,
    ) -> Result<bool> {
        if range.is_empty() {
            return Err("select a range first".into());
        }
        let share = degree.slack();
        self.moved(tracks, |_, t| {
            let before = t.inserts.clone();
            t.lanes(
                what,
                &mut |p| Ok(thinned(p, &range, share)),
                &mut |p| Ok(thinned(p, &range, share)),
                &mut |p| Ok(thinned(p, &range, share)),
            )?;
            // Near where a switch turns, the least difference is all there is.
            for (own, old) in t.inserts.iter_mut().zip(&before) {
                own.keep_switches(old);
            }
            Ok(())
        })
    }
    /// Edit these tracks and the other sides of their pairs, all or none.
    fn moved(
        &mut self,
        tracks: &BTreeSet<usize>,
        edit: impl Fn(usize, &mut Track) -> Result<()>,
    ) -> Result<bool> {
        self.staged(|doc| {
            let before = doc.clone();
            let mut all = BTreeSet::new();
            for &i in tracks {
                doc.tracks.get(i).ok_or("unknown track")?;
                all.extend(doc.sides(i));
            }
            for i in all {
                edit(i, &mut doc.tracks[i])?;
            }
            if *doc == before {
                return Ok(false);
            }
            doc.check_less(&before)?;
            Ok(true)
        })
    }
}
/// Points one paste may make on all tracks and sends.
pub(super) const MOST: u64 = 1_000_000;
pub(super) const FULL: &str = "the range holds too many copies";
fn still(pan: Pan) -> PanPoint {
    PanPoint {
        frame: 0,
        left: pan.left,
        right: pan.right,
        step: false,
    }
}
/// Put a lane of each piece in its range, as often as it takes to fill it.
fn fill<'a, P: Point + 'a, L: AsRef<[P]>>(
    points: &mut Arc<[P]>,
    pieces: &[(Range<u64>, &'a Automation)],
    lane: impl Fn(&'a Automation) -> L,
    rest: P,
) {
    let mut all = Vec::new();
    for (range, new) in pieces {
        let lane = lane(new);
        if !lane.as_ref().is_empty() {
            let new = tiles(lane.as_ref(), new.frames, range.end - range.start);
            all.push((range.clone(), new));
        }
    }
    if !all.is_empty() {
        *points = woven(points, &all, rest).into();
    }
}
/// Copies one after the other, the last one cut to fit.
pub(super) fn tiles<P: Point>(new: &[P], frames: u64, length: u64) -> Vec<P> {
    let mut all = Vec::new();
    let mut at = 0;
    while at < length {
        let count = frames.min(length - at);
        let mut piece = part(new, &(0..count));
        // The next copy begins one frame after the last value of this one.
        if let Some(end) = value(new, count - 1)
            && piece.last().is_some_and(|p| p.frame() < count - 1)
        {
            piece.push(end);
        }
        all.extend(
            piece
                .iter()
                .map(|p| p.with(at + p.frame(), p.spot(), p.step())),
        );
        at += count;
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(points: &[(u64, f32, bool)]) -> Vec<GainPoint> {
        let point = |&(frame, gain, step): &(u64, f32, bool)| GainPoint { frame, gain, step };
        points.iter().map(point).collect()
    }
    /// Small numbers from a seed.
    struct Dice(u64);
    impl Dice {
        fn roll(&mut self, most: u64) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            (self.0 >> 33) % most
        }
        fn line(&mut self, end: u64) -> Vec<GainPoint> {
            let mut frames = (0..self.roll(7))
                .map(|_| self.roll(end))
                .collect::<Vec<_>>();
            frames.sort_unstable();
            frames.dedup();
            let point = |frame| GainPoint {
                frame,
                gain: self.roll(9) as f32 / 4.,
                step: self.roll(3) == 0,
            };
            frames.into_iter().map(point).collect()
        }
    }
    fn at(points: &[GainPoint], frame: u64) -> f32 {
        value(points, frame).map_or(1., |p| p.gain)
    }
    #[track_caller]
    fn near(a: f32, b: f32, what: &str, frame: u64) {
        assert!((a - b).abs() < 1e-6, "{what} at {frame}: {a} {b}");
    }

    #[test]
    fn every_edit_keeps_the_values_around_it() {
        const END: u64 = 40;
        for seed in 0..4_000 {
            let mut dice = Dice(seed);
            let old = dice.line(END);
            let start = dice.roll(END);
            let range = start..start + 1 + dice.roll(END - start);
            let length = range.end - range.start;
            let sound = |p: &[GainPoint]| automation::valid(p, automation::MAX_GAIN);
            // The same value as the audio thread works out.
            for frame in 0..END + 5 {
                let heard = automation::Curve::new(&old, frame).sample();
                near(at(&old, frame), heard, "value", frame);
            }
            let taken = part(&old, &range);
            assert!(sound(&taken));
            for frame in 0..length {
                near(at(&taken, frame), at(&old, start + frame), "copy", frame);
            }
            let clear = cleared(&old, &range);
            assert!(sound(&clear) && clear.is_empty() == old.is_empty());
            for frame in (0..=start).chain(range.end..END + 5) {
                near(at(&clear, frame), at(&old, frame), "clear", frame);
            }
            let short = closed(&old, &range);
            assert!(sound(&short));
            for frame in 0..END + 5 {
                let from = if frame < start { frame } else { frame + length };
                near(at(&short, frame), at(&old, from), "close", frame);
            }
            let long = opened(&old, start, length).unwrap();
            assert!(sound(&long));
            for frame in (0..start).chain(range.end..END + 5) {
                let from = if frame < start { frame } else { frame - length };
                near(at(&long, frame), at(&old, from), "open", frame);
            }
            let other = dice.line(END);
            if other.is_empty() {
                continue;
            }
            let size = 1 + dice.roll(12);
            let new = part(&other, &(0..size));
            let rest = line(&[(0, 1., false)])[0];
            let full = woven(
                &old,
                &[(range.clone(), tiles(&new, size, range.end - range.start))],
                rest,
            );
            assert!(sound(&full));
            for frame in 0..END + 5 {
                let want = match range.contains(&frame) {
                    true => at(&other, (frame - start) % size),
                    false => at(&old, frame),
                };
                near(at(&full, frame), want, "paste", frame);
            }
        }
    }
    #[test]
    fn edits_leave_no_needless_points() {
        let flat = line(&[(0, 0.5, false)]);
        assert_eq!(cleared(&flat, &(10..20)), flat);
        assert_eq!(closed(&flat, &(10..20)), flat);
        assert_eq!(opened(&flat, 10, 20).unwrap(), flat);
        let ramp = line(&[(0, 0., false), (100, 1., false)]);
        let gone = cleared(&ramp, &(25..75));
        let wanted = [
            (0, 0., false),
            (25, 0.25, false),
            (75, 0.75, false),
            (100, 1., false),
        ];
        assert_eq!(gone, line(&wanted));
    }
    #[test]
    fn thinned_automation_stays_close() {
        let point = |n: u32| GainPoint {
            frame: u64::from(n) * 100,
            gain: 1. + (f64::from(n) / 40.).sin() as f32 * 0.8,
            step: n % 250 == 249,
        };
        let dense = (0..1_000).map(point).collect::<Vec<_>>();
        let mut count = dense.len();
        for degree in [Thin::Little, Thin::Some, Thin::More, Thin::Most] {
            let thin = thinned(&dense, &(0..u64::MAX), degree.slack());
            assert!(thin.len() < count, "{degree:?} {}", thin.len());
            count = thin.len();
            for p in &dense {
                let off = f64::from((at(&thin, p.frame) - p.gain).abs());
                assert!(off <= p.slack(degree.slack()) + 1e-6, "{degree:?} {off}");
            }
            assert_eq!(thinned(&thin, &(0..0), 1.), thin);
        }
        let some = thinned(&dense, &(20_000..40_000), 0.03);
        let outside = |p: &&GainPoint| !(20_000..40_000).contains(&p.frame);
        assert!(some.iter().filter(outside).eq(dense.iter().filter(outside)));
        assert!(some.len() < dense.len());
    }
}
