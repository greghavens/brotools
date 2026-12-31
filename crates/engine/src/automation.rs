//! Track-relative gain applied at absolute session frames.
use super::{Frame, Pan, Result, Send, plugins::Pad};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct GainPoint {
    pub frame: u64,
    pub gain: f32,
    /// Hold until the following point instead of interpolating to it.
    #[serde(default)]
    pub step: bool,
}

/// Loudest point of tracks and sends.
pub(super) const MAX_GAIN: f32 = 4.;

pub(super) fn valid(points: &[GainPoint], most: f32) -> bool {
    points.iter().all(|p| (0.0..=most).contains(&p.gain))
        && points.windows(2).all(|w| w[0].frame < w[1].frame)
}

/// Mutes or opens a track or a send from this frame on.
#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MutePoint {
    pub frame: u64,
    pub mute: bool,
}
pub(super) fn valid_mutes(points: &[MutePoint]) -> bool {
    points.windows(2).all(|w| w[0].frame < w[1].frame)
}
/// What it is at this frame. The first point also covers everything ahead of it.
pub(super) fn mute_at(points: &[MutePoint], frame: u64) -> bool {
    let next = points.partition_point(|p| p.frame <= frame);
    points.get(next.saturating_sub(1)).is_some_and(|p| p.mute)
}
/// Silent wherever any of these is.
pub(super) fn any_mute(all: &[&[MutePoint]]) -> Arc<[MutePoint]> {
    if let [one] = all {
        return (*one).into();
    }
    let mut events = Vec::new();
    for (n, points) in all.iter().enumerate() {
        events.extend(points.iter().map(|p| (p.frame, n, p.mute)));
    }
    events.sort_unstable();
    let mut now = all
        .iter()
        .map(|points| points.first().is_some_and(|p| p.mute))
        .collect::<Vec<_>>();
    let mut count = now.iter().filter(|m| **m).count();
    let mut out = Vec::<MutePoint>::new();
    if let Some(first) = events.first() {
        out.push(MutePoint {
            frame: first.0,
            mute: count > 0,
        });
    }
    for (n, &(frame, lane, mute)) in events.iter().enumerate() {
        match (std::mem::replace(&mut now[lane], mute), mute) {
            (false, true) => count += 1,
            (true, false) => count -= 1,
            _ => {}
        }
        // Several lanes can change at once.
        let last = events.get(n + 1).is_none_or(|e| e.0 != frame);
        if last && out.last().is_some_and(|p| p.mute != (count > 0)) {
            let mute = count > 0;
            match out.last_mut().filter(|p| p.frame == frame) {
                Some(p) => p.mute = mute,
                None => out.push(MutePoint { frame, mute }),
            }
        }
    }
    out.into()
}
/// The same as a level. It opens and closes over `glide` frames, which does not
/// click, or in fewer where the next change is closer.
pub(super) fn gate(points: &[MutePoint], glide: u64) -> Result<Points> {
    if !valid_mutes(points) {
        return Err("mute automation is out of order".into());
    }
    let point = |frame, mute| GainPoint {
        frame,
        gain: if mute { 0. } else { 1. },
        step: false,
    };
    let mut changes = points.to_vec();
    changes.dedup_by_key(|p| p.mute);
    let mut out = vec![];
    let Some(first) = changes.first() else {
        return Ok(out.into());
    };
    out.push(point(0, first.mute));
    for (n, p) in changes.iter().enumerate().skip(1) {
        let room = changes.get(n + 1).map_or(u64::MAX, |o| o.frame - p.frame);
        // It may set out where the last one arrived.
        if out.last().is_none_or(|o| o.frame < p.frame) {
            out.push(point(p.frame, !p.mute));
        }
        out.push(point(p.frame.saturating_add(glide.min(room)), p.mute));
    }
    Ok(out.into())
}

pub type Points = Arc<[GainPoint]>;
/// Multiplies the lanes of one edit or one mix, equal ones once. The limit
/// counts what lanes hold, so it is the same after a session was reopened.
#[derive(Default)]
pub(super) struct Products {
    made: Vec<(Vec<Points>, f32, Points)>,
    count: usize,
}
impl Products {
    /// All of these at once. Points end where a fader does, so a fader has to
    /// add the factor that comes first.
    pub fn of(&mut self, lanes: Vec<Points>) -> Result<(f32, Points)> {
        if lanes.len() < 2 {
            return Ok((1., lanes.into_iter().next().unwrap_or_default()));
        }
        let same = |(a, b): (&Points, &Points)| Arc::ptr_eq(a, b) || a == b;
        let mut made = self.made.iter();
        let known = made.find(|m| m.0.len() == lanes.len() && m.0.iter().zip(&lanes).all(same));
        if let Some((_, share, out)) = known {
            return Ok((*share, out.clone()));
        }
        let mut out = lanes[0].to_vec();
        for lane in &lanes[1..] {
            out = product(&out, lane, MAX_KNOTS - self.count)?;
            self.count += out.len();
        }
        let peak = out.iter().map(|p| p.gain).fold(0., f32::max);
        let share = (peak / MAX_GAIN).max(1.);
        if share > 1. {
            for p in &mut out {
                p.gain = (p.gain / share).min(MAX_GAIN);
            }
        }
        let out = Points::from(out);
        self.made.push((lanes, share, out.clone()));
        Ok((share, out))
    }
}
/// Where both lanes move, the bend between their points is followed to within
/// 0.0001 dB of unity.
fn product(a: &[GainPoint], b: &[GainPoint], mut most: usize) -> Result<Vec<GainPoint>> {
    let mut frames = a
        .iter()
        .chain(b.iter())
        .map(|p| p.frame)
        .collect::<Vec<_>>();
    frames.sort_unstable();
    frames.dedup();
    let at = |frame| Curve::new(a, frame).sample() * Curve::new(b, frame).sample();
    let full = "the mix holds too much automation";
    let mut spend = |points: u64| -> Result<()> {
        let left = usize::try_from(points).ok();
        most = left.and_then(|n| most.checked_sub(n)).ok_or(full)?;
        Ok(())
    };
    let mut out = Vec::<GainPoint>::with_capacity(frames.len());
    let mut push = |frame, gain, step| match out.last_mut() {
        Some(last) if last.frame == frame => last.step = step,
        _ => out.push(GainPoint { frame, gain, step }),
    };
    for (n, &from) in frames.iter().enumerate() {
        let Some(&to) = frames.get(n + 1) else {
            spend(1)?;
            push(from, at(from), false);
            break;
        };
        let span = to - from;
        let ([a0, a1], [b0, b1]) = (reach(a, from, to), reach(b, from, to));
        let next = at(to);
        if a0 == a1 && b0 == b1 {
            spend(1)?;
            push(from, at(from), next != at(from));
            continue;
        }
        let bend = (a1 - a0).abs() * (b1 - b0).abs();
        // Points sit on whole frames, so the longest piece has to fit.
        let piece = (span as f64 * (4e-5 / bend).sqrt()).clamp(1., span as f64);
        let count = span.div_ceil(piece as u64);
        let place = |i: u64| (u128::from(span) * u128::from(i) / u128::from(count)) as u64;
        // One lane jumps at the next point. Hold the frame before it.
        let jump = (a1 * b1) as f32 != next;
        spend(count + u64::from(jump && place(count - 1) < span - 1))?;
        let mix = |ahead: u64| {
            let t = ahead as f64 / span as f64;
            ((a0 + (a1 - a0) * t) * (b0 + (b1 - b0) * t)) as f32
        };
        for i in 0..count {
            push(from + place(i), mix(place(i)), false);
        }
        if jump {
            push(to - 1, mix(span - 1), true);
        }
    }
    Ok(out)
}
/// Gain at `from`, and what it heads for at `to` with no point in between.
fn reach(points: &[GainPoint], from: u64, to: u64) -> [f64; 2] {
    let next = points.partition_point(|p| p.frame <= from);
    let start = f64::from(Curve::new(points, from).sample());
    let Some(left) = next.checked_sub(1).map(|n| points[n]).filter(|p| !p.step) else {
        return [start; 2];
    };
    let Some(right) = points.get(next) else {
        return [start; 2];
    };
    let part = (to - left.frame) as f64 / (right.frame - left.frame) as f64;
    let (a, b) = (f64::from(left.gain), f64::from(right.gain));
    [start, a + (b - a) * part]
}

/// A seek costs one binary search. Strictly increasing frame indices mean
/// at most one new knot per subsequent frame.
pub(super) struct Curve<'a> {
    points: &'a [GainPoint],
    next: usize,
    frame: u64,
}
impl<'a> Curve<'a> {
    pub fn new(points: &'a [GainPoint], frame: u64) -> Self {
        Self {
            points,
            next: points.partition_point(|p| p.frame < frame),
            frame,
        }
    }
    #[inline]
    pub fn sample(&mut self) -> f32 {
        let Some(right) = self.points.get(self.next) else {
            return self.points.last().map_or(1., |p| p.gain);
        };
        let frame = self.frame;
        // Nothing follows the last frame there can be.
        self.frame = frame.saturating_add(1);
        if frame == right.frame {
            self.next += 1;
            return right.gain;
        }
        if self.next == 0 {
            return right.gain;
        }
        let left = self.points[self.next - 1];
        if left.step {
            return left.gain;
        }
        let t = (frame - left.frame) as f64 / (right.frame - left.frame) as f64;
        ((1. - t) * f64::from(left.gain) + t * f64::from(right.gain)) as f32
    }
}

/// Where both sides of a strip or send sit from this frame on.
#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PanPoint {
    pub frame: u64,
    pub left: f32,
    /// Present exactly when the pan it moves places a right input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right: Option<f32>,
    /// Hold until the following point instead of moving to it.
    #[serde(default)]
    pub step: bool,
}
impl PanPoint {
    pub(super) fn at(&self, center: f32) -> Pan {
        Pan {
            left: self.left,
            right: self.right,
            center,
        }
    }
}
pub(super) fn valid_pans(points: &[PanPoint], pan: Option<Pan>) -> bool {
    let Some(pan) = pan else {
        return points.is_empty();
    };
    let fits = |p: &PanPoint| p.right.is_some() == pan.right.is_some() && p.at(pan.center).valid();
    points.iter().all(fits) && points.windows(2).all(|w| w[0].frame < w[1].frame)
}

/// A value that audio is multiplied by, for the left and the right input.
type Spot = [Frame; 2];
#[derive(Clone, Copy)]
struct Knot {
    frame: u64,
    step: bool,
    spot: Spot,
}
/// Automation prepared for the audio thread. It is delayed with the audio it
/// belongs to. Nothing here allocates after preparation.
#[derive(Default)]
pub(super) struct Lane {
    knots: Arc<[Knot]>,
    next: usize,
    frame: u64,
    late: Option<[Pad; 2]>,
}
/// Straight pieces for a pan that moves all the way across.
const PIECES: f32 = 128.;
/// Points one mix may prepare, all lanes together.
const MAX_KNOTS: usize = 4_000_000;

/// Points of a pan and the level at its center.
type PanLane<'a> = (&'a [PanPoint], f32);
/// Prepares the lanes of one mix. Equal lanes share their points.
#[derive(Default)]
pub(super) struct Lanes<'a> {
    gains: Vec<(&'a [GainPoint], Arc<[Knot]>)>,
    pans: Vec<(PanLane<'a>, Arc<[Knot]>)>,
    count: usize,
}
impl<'a> Lanes<'a> {
    fn spend(&mut self, knots: usize) -> Result<()> {
        self.count += knots;
        if self.count > MAX_KNOTS {
            return Err("the mix holds too much automation".into());
        }
        Ok(())
    }
    pub fn gain(&mut self, points: &'a [GainPoint]) -> Result<Lane> {
        if let Some((_, knots)) = self.gains.iter().find(|l| l.0 == points) {
            return Ok(Lane::new(knots.clone()));
        }
        self.spend(points.len())?;
        let knot = |p: &GainPoint| Knot {
            frame: p.frame,
            step: p.step,
            spot: [[p.gain; 2]; 2],
        };
        let knots = points.iter().map(knot).collect::<Arc<_>>();
        self.gains.push((points, knots.clone()));
        Ok(Lane::new(knots))
    }
    /// The pan law is curved, so long moves are laid out in short pieces.
    pub fn pan(&mut self, points: &'a [PanPoint], center: f32) -> Result<Lane> {
        let mut made = self.pans.iter();
        if let Some((_, knots)) = made.find(|l| l.0 == (points, center)) {
            return Ok(Lane::new(knots.clone()));
        }
        let mut knots = Vec::new();
        for (n, p) in points.iter().enumerate() {
            let next = points.get(n + 1);
            let span = match next {
                Some(to) => to.frame.checked_sub(p.frame).filter(|s| *s > 0),
                None => Some(1),
            };
            let span = span.ok_or("pan automation is out of order")?;
            let ahead = next.map_or(vec![0], |to| pieces(p, to, span));
            self.spend(ahead.len())?;
            for ahead in ahead {
                let mix = |a, b| along(a, b, (ahead, span));
                let to = next.unwrap_or(p);
                let pan = Pan {
                    left: mix(p.left, to.left),
                    right: p.right.zip(to.right).map(|(a, b)| mix(a, b)),
                    center,
                };
                knots.push(Knot {
                    frame: p.frame + ahead,
                    step: p.step,
                    spot: pan.spread(),
                });
            }
        }
        let knots = Arc::<[Knot]>::from(knots);
        self.pans.push(((points, center), knots.clone()));
        Ok(Lane::new(knots))
    }
}
/// Where a side is so many frames into a move. In double precision to the end,
/// so that rounding takes nothing hard over that does not go there.
pub(super) fn along(from: f32, to: f32, part: (u64, u64)) -> f32 {
    let (a, b) = (f64::from(from), f64::from(to));
    (a + (b - a) * (part.0 as f64 / part.1 as f64)) as f32
}
/// The first frames of such a move at which it has left hard left or right, and
/// is there. Next to these the law may jump.
pub(super) fn edges(from: f32, to: f32, span: u64) -> [Option<u64>; 2] {
    let first = move |so: &dyn Fn(f32) -> bool| {
        let (mut no, mut yes) = (0, span);
        while no + 1 < yes {
            let middle = no + (yes - no) / 2;
            match so(along(from, to, (middle, span))) {
                true => yes = middle,
                false => no = middle,
            }
        }
        yes
    };
    let moves = from != to;
    let left = (moves && from.abs() == 1.).then(|| first(&|x| x != from));
    let there = (moves && to.abs() == 1.).then(|| first(&|x| x == to));
    [left, there]
}
/// Frames after `from` at which a move to `to` is worked out, starting at zero.
fn pieces(from: &PanPoint, to: &PanPoint, span: u64) -> Vec<u64> {
    let sides = [(from.left, to.left)]
        .into_iter()
        .chain(from.right.zip(to.right));
    let moves = sides
        .filter(|(a, b)| !from.step && a != b)
        .collect::<Vec<_>>();
    let far = moves.iter().map(|(a, b)| (b - a).abs()).fold(0., f32::max);
    let count = ((far / 2. * PIECES).ceil() as u64).clamp(1, span);
    let place = |i| (u128::from(span) * i / u128::from(count)) as u64;
    let mut out = (0..u128::from(count)).map(place).collect::<Vec<_>>();
    let first = out.get(1).copied().unwrap_or(span);
    let last = out.last().copied().unwrap_or(0);
    let steps = |room: u64| {
        std::iter::successors(Some(1u64), |n| n.checked_mul(2)).take_while(move |n| *n < room)
    };
    // Hard left and right are silent on the far side, and the law is steep next
    // to them. Close in on them sample by sample. A slow move stays there for
    // longer, and nothing changes meanwhile.
    for (a, b) in moves {
        let [left, there] = edges(a, b, span);
        if let Some(left) = left {
            out.extend(steps(first).filter(|n| *n > left));
            out.extend([left - 1, left]);
        }
        if let Some(there) = there {
            out.extend(steps(span - last).map(|n| span - n).filter(|n| *n < there));
            out.extend([there - 1, there]);
        }
    }
    out.retain(|n| *n < span);
    out.sort_unstable();
    out.dedup();
    out
}
impl Lane {
    fn new(knots: Arc<[Knot]>) -> Self {
        Self {
            knots,
            ..Self::default()
        }
    }
    pub fn is_empty(&self) -> bool {
        self.knots.is_empty()
    }
    pub fn delay(&mut self, frames: usize) {
        if !self.is_empty() && frames > 0 {
            self.late = Some([Pad::new(frames), Pad::new(frames)]);
        }
    }
    pub fn reset(&mut self) {
        self.late.iter_mut().flatten().for_each(Pad::reset);
    }
    pub fn seek(&mut self, frame: u64) {
        self.next = self.knots.partition_point(|k| k.frame < frame);
        self.frame = frame;
    }
    /// The value ahead of any delay. None without automation.
    fn now(&mut self) -> Option<Spot> {
        let last = self.knots.last()?;
        let Some(right) = self.knots.get(self.next) else {
            return Some(last.spot);
        };
        let frame = self.frame;
        self.frame += 1;
        if frame == right.frame {
            self.next += 1;
            return Some(right.spot);
        }
        let Some(left) = self.next.checked_sub(1).map(|n| self.knots[n]) else {
            return Some(right.spot);
        };
        if left.step {
            return Some(left.spot);
        }
        let t = (frame - left.frame) as f64 / (right.frame - left.frame) as f64;
        let mix = |a: f32, b: f32| ((1. - t) * f64::from(a) + t * f64::from(b)) as f32;
        let side = |n: usize| [0, 1].map(|ch| mix(left.spot[n][ch], right.spot[n][ch]));
        Some([side(0), side(1)])
    }
    #[inline]
    pub fn sample(&mut self) -> Option<Spot> {
        let now = self.now()?;
        Some(match &mut self.late {
            Some([a, b]) => [a.hold(now[0]), b.hold(now[1])],
            None => now,
        })
    }
}

/// Where a strip sits over time, which can change over to something else while
/// it plays. Without points it sits where the live pan is.
#[derive(Default)]
pub(super) struct Path {
    now: Lane,
    /// What it had before. Until that has come through the delay, and for a
    /// short fade more, it still sounds.
    old: Lane,
    /// Where the strip sat with it, for as long as it sounds.
    was: Option<Spot>,
    /// When the change began, on the clock of the player.
    pub start: u64,
}
impl From<Lane> for Path {
    fn from(now: Lane) -> Self {
        Self {
            now,
            ..Self::default()
        }
    }
}
impl Path {
    /// Where a gain reaches zero for good, if nothing older fades.
    pub fn silent_from(&self) -> u64 {
        let knots = self.now.knots.iter().rev();
        let silent = knots.take_while(|k| k.spot == [[0.; 2]; 2]);
        let from = silent.last().filter(|_| !self.fades());
        from.map_or(u64::MAX, |k| k.frame)
    }
    pub fn lane(&self) -> &Lane {
        &self.now
    }
    /// It sits still where the live pan is.
    pub fn is_empty(&self) -> bool {
        self.now.is_empty() && !self.fades()
    }
    pub fn fades(&self) -> bool {
        self.was.is_some()
    }
    pub fn settle(&mut self) {
        self.was = None;
    }
    pub fn delay(&mut self, frames: usize) {
        self.now.delay(frames);
    }
    pub fn reset(&mut self) {
        self.now.reset();
        self.old.reset();
    }
    pub fn seek(&mut self, frame: u64) {
        self.now.seek(frame);
        self.old.seek(frame);
    }
    /// Takes this lane, and leaves in it what is needed no more. The strip sat at
    /// `was` so far, if it is heard.
    pub fn turn(&mut self, new: &mut Lane, was: Option<Spot>, start: u64) {
        std::mem::swap(&mut self.now, new);
        if self.fades() {
            // What fades is older still, and nothing is heard meanwhile.
            return;
        }
        std::mem::swap(&mut self.old, new);
        (self.was, self.start) = (was, start);
    }
    /// The same for a mute that opens and closes what its button lets through,
    /// which is `live`.
    pub fn gate(&mut self, live: f32, share: f32) -> f32 {
        let now = self.now.sample().map_or(live, |s| s[0][0] * live);
        let Some([[was, _], _]) = self.was else {
            return now;
        };
        let old = self.old.sample().map_or(was, |s| s[0][0] * was);
        old + (now - old) * share
    }
    /// `live` is where the strip sits without points, and `share` how much of
    /// a change has come through.
    #[inline]
    pub fn sample(&mut self, live: Spot, share: f32) -> Spot {
        let now = self.now.sample().unwrap_or(live);
        let Some(was) = self.was else { return now };
        let old = self.old.sample().unwrap_or(was);
        if share >= 1. {
            return now;
        }
        let mix = |a: Frame, b: Frame| [0, 1].map(|ch| a[ch] * share + b[ch] * (1. - share));
        [mix(now[0], old[0]), mix(now[1], old[1])]
    }
    /// The same for a level, which its points multiply. `live` is the level now,
    /// and `was` holds the one that belongs to what it had before. Returns two
    /// factors.
    #[inline]
    pub fn level(&mut self, live: f32, share: f32) -> [f32; 2] {
        let now = self.now.sample().map_or(1., |l| l[0][0]);
        let Some([[was, _], _]) = self.was else {
            return [now, live];
        };
        let old = self.old.sample().map_or(1., |l| l[0][0]);
        match share >= 1. {
            true => [now, live],
            false => [now * live * share + old * was * (1. - share), 1.],
        }
    }
}

/// How a strip sounds right now. In this order: the fader pair with balance,
/// what lets sends ahead of the fader through next to the plain fader, the places
/// of the left and the right input, and the mute, which key inputs follow.
pub(super) type Levels = [Frame; 5];
/// The same on its way.
pub(super) type Trims = [Trim; 5];
/// The level of a send, and the places of the left and the right input.
pub(super) type Drawn = [Frame; 3];

/// The volume curves of all strips, and the pans of some, for a player that has
/// older ones. Made on the control thread, and freed there once
/// `Player::turn_over` has taken all.
pub struct Curves {
    pub(super) own: Turn,
    /// The same for what plays into key inputs.
    pub(super) keys: Turn,
}
pub(super) struct Turn {
    /// Leaves with what the player needs no more.
    pub curves: Vec<Points>,
    /// The same for the pans of these strips.
    pub paths: Vec<(usize, Lane)>,
    /// The levels and the pans of the sends at these places of these strips.
    pub sends: Vec<([usize; 2], [Lane; 2])>,
    /// The mutes that key inputs hear of these strips.
    pub gates: Vec<(usize, Lane)>,
}
/// By how many frames each strip of a player trails the timeline, and each strip
/// of what plays into its key inputs.
#[derive(Clone, Default)]
pub struct Delays {
    pub(super) own: Vec<usize>,
    pub(super) keys: Option<Vec<usize>>,
    /// Which strips have a pan of their own, and whether with two sides.
    pub(super) sides: Vec<Option<bool>>,
    /// The same for its sends, and those of what plays into its key inputs. The
    /// former come strip by strip, and both by their numbers.
    pub(super) sends: [Vec<Tail>; 2],
    /// How many sends each strip has, with those that are not heard.
    pub(super) counts: Vec<usize>,
}
/// A send of a player.
#[derive(Clone, Copy)]
pub(super) struct Tail {
    /// Its number in the mixer.
    pub number: usize,
    /// Its strip, and its place among all that leaves it.
    pub at: [usize; 2],
    /// Its place among the sends that its strip came with.
    pub place: usize,
    /// By how many frames its level and its pan trail the timeline.
    pub late: [usize; 2],
    /// Whether it has a pan of its own, and whether with two sides.
    pub wide: Option<bool>,
}
impl Curves {
    pub fn new(all: Vec<Points>) -> Self {
        let turn = |curves| Turn {
            curves,
            paths: vec![],
            sends: vec![],
            gates: vec![],
        };
        Self {
            own: turn(all.clone()),
            keys: turn(all),
        }
    }
    /// Has these strips move by other points of their pans too, which goes with
    /// the level at the center of each. Without points a strip sits where the
    /// mixer has it. `delays` are those of the player that this is for. It has
    /// room for one change of each strip that has a pan of its own.
    pub fn pans<'a>(
        mut self,
        delays: &Delays,
        all: impl IntoIterator<Item = (usize, &'a [PanPoint], f32)>,
    ) -> Result<Self> {
        let mut lanes = Lanes::default();
        for (i, points, center) in all {
            let Some(wide) = delays.sides.get(i).copied().flatten() else {
                continue;
            };
            if self.own.paths.iter().any(|p| p.0 == i) {
                return Err("a pan changes twice at once".into());
            }
            let like = Pan {
                left: 0.,
                right: wide.then_some(0.),
                center,
            };
            if !valid_pans(points, Some(like)) {
                return Err("this pan automation does not fit its track".into());
            }
            let made = lanes.pan(points, center)?;
            let delayed = |late: &[usize]| {
                let mut lane = Lane::new(made.knots.clone());
                lane.delay(late.get(i).copied().unwrap_or(0));
                (i, lane)
            };
            self.own.paths.push(delayed(&delays.own));
            if let Some(late) = &delays.keys {
                self.keys.paths.push(delayed(late));
            }
        }
        Ok(self)
    }
    /// Has key inputs hear these strips by other mutes too, which are those of
    /// `Track::key_gate`. Without points only the button counts.
    pub fn gates<'a>(
        mut self,
        delays: &Delays,
        all: impl IntoIterator<Item = (usize, &'a [GainPoint])>,
    ) -> Result<Self> {
        let mut lanes = Lanes::default();
        for (i, points) in all {
            if self.own.gates.iter().any(|g| g.0 == i) {
                return Err("a mute changes twice at once".into());
            }
            if !valid(points, 1.) {
                return Err("this mute automation does not fit its track".into());
            }
            let made = lanes.gain(points)?;
            let delayed = |late: &[usize]| {
                let mut lane = Lane::new(made.knots.clone());
                lane.delay(late.get(i).copied().unwrap_or(0));
                (i, lane)
            };
            self.own.gates.push(delayed(&delays.own));
            if let Some(late) = &delays.keys {
                self.keys.gates.push(delayed(late));
            }
        }
        Ok(self)
    }
    /// Has these sends move by the points they have here too, together with the
    /// levels and places that the mixer has for them by then. Each comes with
    /// its strip and its place among the sends there. A strip that has none in
    /// the player, as it is inactive or a live input, is left out, and so is a
    /// send to a frozen bus, whose audio has it already.
    pub fn sends<'a>(
        mut self,
        delays: &Delays,
        all: impl IntoIterator<Item = (usize, usize, &'a Send)>,
    ) -> Result<Self> {
        let mut lanes = Lanes::default();
        let taken = self.own.sends.iter().map(|s| s.0);
        let mut seen: std::collections::BTreeSet<_> = taken.collect();
        let [own, keys] = &delays.sends;
        for (strip, place, send) in all {
            let count = delays.counts.get(strip).copied().unwrap_or(0);
            if count > 0 && place >= count {
                return Err("there is no such send".into());
            }
            let found = own.binary_search_by_key(&(strip, place), |t| (t.at[0], t.place));
            let Ok(found) = found else { continue };
            let tail = &own[found];
            let number = tail.number;
            if !seen.insert(tail.at) {
                return Err("a send changes twice at once".into());
            }
            let key = keys.binary_search_by_key(&number, |t| t.number);
            let tails = [Some(tail), key.ok().map(|n| &keys[n])];
            if tails.iter().flatten().any(|t| {
                t.wide != send.pan.map(|p| p.right.is_some())
                    || !valid(&send.gain_points, MAX_GAIN)
                    || !valid_pans(&send.pan_points, send.pan)
            }) {
                return Err("this automation does not fit its send".into());
            }
            let center = send.pan.map_or(0., |p| p.center);
            for (turn, tail) in [&mut self.own, &mut self.keys].into_iter().zip(tails) {
                let Some(tail) = tail else { continue };
                let mut made = [
                    lanes.gain(send.curve())?,
                    lanes.pan(&send.pan_points, center)?,
                ];
                let late = made.iter_mut().zip(tail.late);
                late.for_each(|(lane, late)| lane.delay(late));
                turn.sends.push((tail.at, made));
            }
        }
        Ok(self)
    }
}
/// The curve a strip had before. Until that has come through the delays, and
/// for a short fade more, it still sounds.
#[derive(Clone, Default)]
pub(super) struct Fade {
    pub curve: Points,
    /// The faders that belong to it, as a pair and next to the mute gate, for as
    /// long as it sounds.
    pub was: Option<[Frame; 2]>,
    /// When it began, on the clock of the player.
    pub start: u64,
    /// The faders of the new one come with it, and have not been read yet.
    pub fresh: bool,
    /// The same for a pan.
    pub moved: bool,
}
/// The curves of all strips, and those before them.
pub(super) struct Moving<'a> {
    pub curves: &'a [Points],
    pub fades: &'a [Fade],
    /// Where each frame comes from, if a hand moves it.
    pub places: Option<&'a [u64]>,
    /// The clock at the first frame.
    pub now: u64,
    /// Of a fade.
    pub length: usize,
}

/// Time is counted in rendered frames, independently of timeline seeks.
#[derive(Clone, Copy)]
pub(super) struct Trim {
    from: Frame,
    to: Frame,
    elapsed: u32,
    length: u32,
}

impl Trim {
    pub fn fixed(value: Frame) -> Self {
        Self {
            from: value,
            to: value,
            elapsed: 0,
            length: 0,
        }
    }

    pub fn retarget(&mut self, target: Frame, length: u32) {
        if target != self.to {
            self.from = self.at(0);
            self.to = target;
            self.elapsed = 0;
            self.length = length;
        }
    }

    pub fn active(&self) -> bool {
        self.elapsed < self.length
    }

    pub fn advance(&mut self, frames: usize) {
        self.elapsed = self
            .elapsed
            .saturating_add(frames.min(self.length as usize) as u32)
            .min(self.length);
    }

    #[inline]
    pub fn at(&self, offset: usize) -> Frame {
        let remaining = (self.length - self.elapsed) as usize;
        if offset >= remaining {
            return self.to;
        }
        let f = (self.elapsed as usize + offset) as f32 / self.length as f32;
        [
            self.from[0] * (1. - f) + self.to[0] * f,
            self.from[1] * (1. - f) + self.to[1] * f,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn line(points: &[(u64, f32)]) -> Points {
        let point = |&(frame, gain): &(u64, f32)| GainPoint {
            frame,
            gain,
            step: false,
        };
        points.iter().map(point).collect()
    }
    #[test]
    fn products_stay_close_on_ramps_of_any_length() -> Result<()> {
        for span in (1..400).chain([1_009, 48_000, 191_999]) {
            for (from, to) in [(0., 1.), (1., 0.), (0.25, 4.)] {
                let a = line(&[(7, from), (7 + span, to)]);
                let out = Products::default().of(vec![a.clone(), a])?;
                let (share, out) = out;
                let mut curve = Curve::new(&out, 7);
                for n in 0..=span {
                    let at = f64::from(from) + f64::from(to - from) * n as f64 / span as f64;
                    let now = f64::from(curve.sample()) * f64::from(share);
                    assert!((now - at * at).abs() < 1.2e-5, "frame {n} of {span}: {now}");
                }
            }
        }
        Ok(())
    }
    #[test]
    fn products_are_made_once_and_within_a_limit() -> Result<()> {
        let zigzag = |n: u64| {
            let points = (0..n).map(|i| (i * 1_000, if i % 2 == 0 { 0. } else { 4. }));
            line(&points.collect::<Vec<_>>())
        };
        let (a, b) = (zigzag(100), zigzag(100));
        let mut made = Products::default();
        let first = made.of(vec![a.clone(), b.clone()])?.1;
        assert_eq!(made.count, first.len());
        // Equal is enough, since files do not know what was shared.
        assert!(Arc::ptr_eq(&first, &made.of(vec![b, a])?.1));
        assert_eq!(made.count, first.len());
        assert!(made.of(vec![zigzag(6_400); 2]).is_err());
        let whole = Products::default().of(vec![zigzag(4_000); 2])?.1;
        assert_eq!(whole.len(), 3_999_001);
        Ok(())
    }
}
