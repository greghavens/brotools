//! The automation of a stretch of time: copied, pasted, cleared, moved along
//! with an edit, or thinned out. Points made at the edges keep the values
//! outside the stretch. Playback draws a moving pan in straight pieces between
//! its points, so a new point inside a move also makes the pieces around it
//! shorter. The level there changes by less than 0.001, but by more beside hard
//! left and right, where the pan law is steep and long pieces miss it most.
use super::*;
use midi::Score;
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

/// Which automation an edit is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moves {
    /// Volume and pan, of the sends too.
    All,
    Volume,
    /// Of the sends too.
    Pan,
}
impl Moves {
    fn volume(self) -> bool {
        self != Self::Pan
    }
    fn pan(self) -> bool {
        self != Self::Volume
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
    /// By the bus they go to, and which of the sends there it is.
    sends: Vec<(String, usize, Vec<GainPoint>, Vec<PanPoint>)>,
}
impl Automation {
    pub fn is_empty(&self) -> bool {
        self.volume.is_empty() && self.pan.is_empty() && self.sends.is_empty()
    }
}

/// Where the musical positions in a stretch lie.
#[derive(Clone, Debug, PartialEq)]
pub struct Beats {
    /// Frames and ticks from its start, at every tempo change and both ends.
    spots: Vec<(u64, f64)>,
}
impl Beats {
    fn tick(&self, frame: u64) -> f64 {
        let next = self.spots.partition_point(|s| s.0 <= frame);
        let next = next.clamp(1, self.spots.len() - 1);
        let (a, b) = (self.spots[next - 1], self.spots[next]);
        a.1 + (b.1 - a.1) * (frame as f64 - a.0 as f64) / (b.0 - a.0) as f64
    }
    /// Where the stretch ends if it starts at this frame.
    pub fn end(&self, doc: &Session, at: u64) -> Result<u64> {
        let score = Score::compile(doc)?;
        let ticks = self.spots.last().map_or(0., |s| s.1);
        frame_of(&score, tick_of(&score, at)? + ticks)
    }
}
/// The musical position of a frame, between ticks too.
fn tick_of(score: &Score, frame: u64) -> Result<f64> {
    let next = phrases::first_tick(score, frame.checked_add(1).ok_or("no time left")?)?;
    let tick = next
        .checked_sub(1)
        .ok_or("a frame ahead of the first tick")?;
    let (at, end) = (score.frame_at_tick(tick)?, score.frame_at_tick(next)?);
    Ok(tick as f64 + (frame - at) as f64 / (end - at) as f64)
}
fn frame_of(score: &Score, tick: f64) -> Result<u64> {
    let whole = tick.floor();
    let (at, end) = (whole as u64, whole as u64 + 1);
    let (at, end) = (score.frame_at_tick(at)?, score.frame_at_tick(end)?);
    Ok(at + ((end - at) as f64 * (tick - whole)).round() as u64)
}
fn fitted<P: Point>(points: &[P], places: &impl Fn(u64) -> Result<u64>) -> Result<Vec<P>> {
    let mut out = Vec::<P>::with_capacity(points.len());
    for p in points {
        let new = p.with(places(p.frame())?, p.spot(), p.step());
        // Two at one frame leave the later one, but the start keeps its value.
        match out.last_mut().filter(|o| o.frame() >= new.frame()) {
            Some(old) if old.frame() > 0 => *old = new,
            Some(_) => {}
            None => out.push(new),
        }
    }
    Ok(out)
}
impl Automation {
    /// The same at the tempo of this range, as notes copied along with it.
    pub fn fitted(&self, doc: &Session, beats: &Beats, to: Range<u64>) -> Result<Self> {
        if to.is_empty() {
            return Err("select a range first".into());
        }
        let score = Score::compile(doc)?;
        let start = tick_of(&score, to.start)?;
        let last = to.end - to.start - 1;
        let place = |frame: u64| {
            let new = frame_of(&score, start + beats.tick(frame))?;
            let new = new.saturating_sub(to.start);
            // Places are rounded to frames before and after.
            Ok(if new.abs_diff(frame) <= 1 { frame } else { new }.min(last))
        };
        let send = |(bus, nth, gains, pans): &(String, usize, Vec<_>, Vec<_>)| {
            let new = (fitted(gains, &place)?, fitted(pans, &place)?);
            Ok((bus.clone(), *nth, new.0, new.1))
        };
        Ok(Self {
            frames: to.end - to.start,
            volume: fitted(&self.volume, &place)?,
            pan: fitted(&self.pan, &place)?,
            sends: self.sends.iter().map(send).collect::<Result<_>>()?,
        })
    }
    /// Whether it is for sends too that this track does not have.
    pub fn misses(&self, track: &Track) -> bool {
        self.sends.iter().any(|(bus, nth, ..)| {
            let own = track.routing.sends.iter().filter(|s| s.bus == *bus);
            own.count() <= *nth
        })
    }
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
    fn slack(self) -> f64 {
        match self {
            Self::Little => 0.002,
            Self::Some => 0.01,
            Self::More => 0.03,
            Self::Most => 0.1,
        }
    }
}

trait Point: Copy {
    fn frame(self) -> u64;
    fn step(self) -> bool;
    fn spot(self) -> [f32; 2];
    fn with(self, frame: u64, spot: [f32; 2], step: bool) -> Self;
    /// How much this value may change when it is thinned.
    fn slack(self, share: f64) -> f64;
}
impl Point for GainPoint {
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
impl Point for PanPoint {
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
    let t = (frame - left.frame()) as f64 / (right.frame() - left.frame()) as f64;
    let (a, b) = (left.spot(), right.spot());
    let mix = |n: usize| ((1. - t) * f64::from(a[n]) + t * f64::from(b[n])) as f32;
    Some(left.with(frame, [mix(0), mix(1)], false))
}
/// Remove those of the points made at these frames that change nothing.
fn tidy<P: Point>(points: &mut Vec<P>, made: &[u64]) {
    for frame in made {
        let Ok(n) = points.binary_search_by_key(frame, |p| p.frame()) else {
            continue;
        };
        let spot = points[n].spot();
        let same = |p: Option<&P>| p.is_none_or(|p| p.spot() == spot);
        let before = n.checked_sub(1).and_then(|n| points.get(n));
        let after = points.get(n + 1);
        let held = before.is_some_and(|p| p.step()) && points[n].step();
        let alone = before.is_none() && after.is_none();
        if !alone && same(before) && (same(after) || held) {
            points.remove(n);
        }
    }
}
fn part<P: Point>(points: &[P], range: &Range<u64>) -> Vec<P> {
    let mut out = Vec::new();
    out.extend(value(points, range.start));
    let inside = |p: &&P| range.start < p.frame() && p.frame() < range.end;
    out.extend(points.iter().filter(inside));
    out.iter_mut()
        .for_each(|p| *p = p.with(p.frame() - range.start, p.spot(), p.step()));
    let last = range.end - 1;
    if out.last().is_some_and(|p| p.frame() < last - range.start) {
        let end = value(points, last);
        out.extend(end.map(|p| p.with(last - range.start, p.spot(), p.step())));
        tidy(&mut out, &[last - range.start]);
    }
    out
}
/// Put these points in place of what is in the range. `rest` is the value of a
/// lane without points.
fn splice<P: Point>(points: &[P], range: &Range<u64>, new: &[P], rest: P) -> Vec<P> {
    let own = [rest.with(0, rest.spot(), false)];
    let points = if points.is_empty() { &own } else { points };
    let mut out = Vec::<P>::with_capacity(points.len() + new.len() + 3);
    out.extend(points.iter().filter(|p| p.frame() < range.start));
    let mut made = Vec::new();
    if let Some(edge) = range.start.checked_sub(1) {
        made.push(edge);
        if out.last().is_none_or(|p| p.frame() < edge) {
            out.extend(value(points, edge));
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
    out.extend(value(points, range.end));
    made.push(range.end);
    out.extend(points.iter().filter(|p| p.frame() > range.end));
    // Only points that were not there before may go.
    made.retain(|f| points.binary_search_by_key(f, |p| p.frame()).is_err());
    tidy(&mut out, &made);
    out
}
/// Take the points out. What is on either side keeps its slope.
fn cleared<P: Point>(points: &[P], range: &Range<u64>) -> Vec<P> {
    let mut out = Vec::<P>::with_capacity(points.len() + 2);
    out.extend(points.iter().filter(|p| p.frame() < range.start));
    out.extend(value(points, range.start));
    out.extend(value(points, range.end));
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
        out.extend(value(points, edge));
        made.push(edge);
    }
    let after = value(points, range.end).into_iter();
    let after = after.chain(points.iter().filter(|p| p.frame() > range.end).copied());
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
        }
        out.push(held.with(edge, held.spot(), true));
    }
    let after = value(points, at).into_iter();
    let after = after.chain(points.iter().filter(|p| p.frame() > at).copied());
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
    let all = || all.iter().filter(|m| m.1 != 0 && !m.0.is_empty());
    for (range, _) in all() {
        out = cleared(&out, range);
    }
    for (range, by) in all() {
        let to = |at: u64| at.checked_add_signed(*by).ok_or("move leaves the session");
        let to = to(range.start)?..to(range.end)?;
        out = splice(&out, &to, &part(points, range), points[0]);
    }
    Ok(out)
}
/// Drop points that lie almost on the line between those that stay.
fn thinned<P: Point>(points: &[P], range: &Range<u64>, share: f64) -> Vec<P> {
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
    pub(super) fn rides(&self) -> bool {
        let mut sends = self.routing.sends.iter();
        let own = !(self.gain_points.is_empty() && self.pan_points.is_empty());
        own || sends.any(|s| !(s.gain_points.is_empty() && s.pan_points.is_empty()))
    }
    fn lanes(
        &mut self,
        what: Moves,
        gain: &mut impl FnMut(&[GainPoint]) -> Result<Vec<GainPoint>>,
        pan: &mut impl FnMut(&[PanPoint]) -> Result<Vec<PanPoint>>,
    ) -> Result<()> {
        let [send_gain, send_pan] = what.sends();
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
        let start = tick_of(&score, range.start)?;
        let mut spots = vec![(0, 0.)];
        for (frame, _) in score.tempos() {
            if range.start < frame && frame < range.end {
                spots.push((frame - range.start, tick_of(&score, frame)? - start));
            }
        }
        spots.push((range.end - range.start, tick_of(&score, range.end)? - start));
        spots.dedup_by_key(|s| s.0);
        Ok(Beats { spots })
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
        let [gain, pan] = what.sends();
        for (n, send) in track.routing.sends.iter().enumerate() {
            let gains = if gain { &*send.gain_points } else { &[] };
            let pans = if pan { &*send.pan_points } else { &[] };
            if !(gains.is_empty() && pans.is_empty()) {
                let parts = (part(gains, &range), part(pans, &range));
                let bus = send.bus.clone();
                let nth = track.routing.sends[..n].iter().filter(|s| s.bus == bus);
                out.sends.push((bus.clone(), nth.count(), parts.0, parts.1));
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
        if range.is_empty() || rows.iter().any(|(_, new)| new.frames == 0) {
            return Err("select a range first".into());
        }
        let mut own = rows.iter().copied().collect::<BTreeMap<_, _>>();
        for &(i, new) in rows {
            for side in self.sides(i) {
                own.entry(side).or_insert(new);
            }
        }
        // Each copy can take one point more than it has.
        let points = |a: &Automation| {
            let sends = a.sends.iter().map(|s| s.2.len() + s.3.len() + 2);
            (a.volume.len() + a.pan.len() + 2 + sends.sum::<usize>()) as u64
        };
        let mut count = 0u64;
        for new in own.values() {
            let times = (range.end - range.start).div_ceil(new.frames);
            let all = times.checked_mul(points(new));
            count = count.saturating_add(all.unwrap_or(u64::MAX));
        }
        if count > MOST {
            return Err("the range holds too many copies".into());
        }
        let tracks = rows.iter().map(|r| r.0).collect();
        self.moved(&tracks, |i, t| {
            let new = own[&i];
            let odd = |pan: Option<Pan>, points: &[PanPoint]| {
                let side = pan.map(|p| p.right.is_some());
                !points.is_empty() && side != points.first().map(|p| p.right.is_some())
            };
            let name = &t.name;
            let refused = || format!("the pan automation does not fit {name}");
            if odd(t.pan, &new.pan) {
                return Err(refused().into());
            }
            let unity = GainPoint {
                frame: 0,
                gain: 1.,
                step: false,
            };
            if !new.volume.is_empty() {
                t.gain_points = fill(&t.gain_points, &range, &new.volume, new.frames, unity);
            }
            if let Some(pan) = t.pan.filter(|_| !new.pan.is_empty()) {
                t.pan_points = fill(&t.pan_points, &range, &new.pan, new.frames, still(pan));
            }
            for (bus, nth, gains, pans) in &new.sends {
                let mut there = t.routing.sends.iter_mut().filter(|s| s.bus == *bus);
                let Some(send) = there.nth(*nth) else {
                    continue;
                };
                if odd(send.pan, pans) {
                    return Err(refused().into());
                }
                if !gains.is_empty() {
                    send.gain_points = fill(&send.gain_points, &range, gains, new.frames, unity);
                }
                if let Some(pan) = send.pan.filter(|_| !pans.is_empty()) {
                    send.pan_points = fill(&send.pan_points, &range, pans, new.frames, still(pan));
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
            t.lanes(what, &mut |p| Ok(cleared(p, &range)), &mut |p| {
                Ok(cleared(p, &range))
            })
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
            t.lanes(Moves::All, &mut |p| Ok(closed(p, &range)), &mut |p| {
                Ok(closed(p, &range))
            })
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
            t.lanes(Moves::All, &mut |p| opened(p, at, frames), &mut |p| {
                opened(p, at, frames)
            })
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
            t.lanes(Moves::All, &mut |p| carried(p, all), &mut |p| {
                carried(p, all)
            })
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
            t.lanes(what, &mut |p| Ok(thinned(p, &range, share)), &mut |p| {
                Ok(thinned(p, &range, share))
            })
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
const MOST: u64 = 1_000_000;
fn still(pan: Pan) -> PanPoint {
    PanPoint {
        frame: 0,
        left: pan.left,
        right: pan.right,
        step: false,
    }
}
/// Copies one after the other, the last one cut to fit.
fn fill<P: Point>(points: &[P], range: &Range<u64>, new: &[P], frames: u64, rest: P) -> Arc<[P]> {
    let length = range.end - range.start;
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
    splice(points, range, &all, rest).into()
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
            let full = fill(&old, &range, &new, size, rest);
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
