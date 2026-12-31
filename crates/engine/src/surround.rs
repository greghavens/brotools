//! Surround: outputs of more than two channels, where a track stands among their
//! speakers, and how that becomes sends into pairs of channels. The strips that do it are
//! put behind the tracks before a session is prepared, so that playback itself knows
//! nothing of it, and a session without surround is just what it was.
use super::*;
use std::borrow::Cow;

/// Numbers of the outputs that are pairs of a wider one begin here.
pub(super) const PAIRS: usize = 1024;
/// The exit of a strip that only sends.
const NOWHERE: usize = usize::MAX;

/// The channels of an output, in the order of its device: the front pair, center and
/// LFE, then all others in pairs.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    #[serde(rename = "5.1")]
    Five,
    #[serde(rename = "7.1")]
    Seven,
    #[serde(rename = "7.1.4")]
    Dome,
}
/// One loudspeaker of a layout.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Speaker {
    pub name: &'static str,
    /// Degrees to the left of the front, and up. None for the LFE.
    pub angles: Option<(i32, i32)>,
    /// From left to right, from the back to the front and up, each from -1 to 1.
    place: [f32; 3],
    /// Its bit in the channel mask of a WAV file.
    pub mask: u32,
}
const fn speaker(
    name: &'static str,
    angles: Option<(i32, i32)>,
    place: [f32; 3],
    mask: u32,
) -> Speaker {
    Speaker {
        name,
        angles,
        place,
        mask,
    }
}
const LFE: usize = 3;
const FRONT: [Speaker; 4] = [
    speaker("L", Some((30, 0)), [-1., 1., 0.], 1),
    speaker("R", Some((-30, 0)), [1., 1., 0.], 2),
    speaker("C", Some((0, 0)), [0., 1., 0.], 4),
    speaker("LFE", None, [0.; 3], 8),
];
const FIVE: [Speaker; 6] = [
    FRONT[0],
    FRONT[1],
    FRONT[2],
    FRONT[3],
    speaker("Ls", Some((110, 0)), [-1., -1., 0.], 0x10),
    speaker("Rs", Some((-110, 0)), [1., -1., 0.], 0x20),
];
const DOME: [Speaker; 12] = [
    FRONT[0],
    FRONT[1],
    FRONT[2],
    FRONT[3],
    speaker("Lss", Some((90, 0)), [-1., 0., 0.], 0x200),
    speaker("Rss", Some((-90, 0)), [1., 0., 0.], 0x400),
    speaker("Lsr", Some((135, 0)), [-1., -1., 0.], 0x10),
    speaker("Rsr", Some((-135, 0)), [1., -1., 0.], 0x20),
    speaker("Ltf", Some((45, 30)), [-1., 1., 1.], 0x1000),
    speaker("Rtf", Some((-45, 30)), [1., 1., 1.], 0x4000),
    speaker("Ltr", Some((135, 30)), [-1., -1., 1.], 0x8000),
    speaker("Rtr", Some((-135, 30)), [1., -1., 1.], 0x20000),
];
impl Layout {
    pub const ALL: [(Self, &str); 3] = [
        (Self::Five, "5.1"),
        (Self::Seven, "7.1"),
        (Self::Dome, "7.1.4"),
    ];
    pub fn name(self) -> &'static str {
        Self::ALL.iter().find(|l| l.0 == self).map_or("", |l| l.1)
    }
    pub fn speakers(self) -> &'static [Speaker] {
        match self {
            Self::Five => &FIVE,
            Self::Seven => DOME.split_at(8).0,
            Self::Dome => &DOME,
        }
    }
    /// How loud each speaker plays what stands at a place.
    pub fn gains(self, at: &Position, center: f32, lfe: f32) -> Vec<f32> {
        let all = self.speakers();
        let mut out = vec![0f32; all.len()];
        let high = all.iter().any(|s| s.place[2] > 0.);
        let up = if high { at.z.clamp(0., 1.) } else { 0. };
        // Equal power from one to the other, exact at both ends.
        let both = |part: f32| match part {
            p if p <= 0. => [1., 0.],
            p if p >= 1. => [0., 1.],
            p => {
                let turn = p * std::f32::consts::FRAC_PI_2;
                [turn.cos(), turn.sin()]
            }
        };
        let x = at.x.clamp(-1., 1.);
        for (level, share) in [0f32, 1.].into_iter().zip(both(up)) {
            let own = |s: &&Speaker| s.angles.is_some() && s.place[2] == level;
            let mut rows = all
                .iter()
                .filter(own)
                .map(|s| s.place[1])
                .collect::<Vec<_>>();
            rows.sort_by(f32::total_cmp);
            rows.dedup();
            let y = at.y.clamp(-1., 1.);
            let Some(n) = rows.iter().rposition(|r| *r <= y) else {
                continue;
            };
            let next = rows.get(n + 1).copied();
            let part = next.map_or(0., |next| (y - rows[n]) / (next - rows[n]));
            for (row, depth) in [Some(rows[n]), next].into_iter().zip(both(part)) {
                for (s, gain) in all.iter().zip(&mut out) {
                    if !own(&s) || Some(s.place[1]) != row {
                        continue;
                    }
                    let [left, right] = both((x + 1.) / 2.);
                    let front = s.place[1] == 1. && level == 0.;
                    // The center speaker takes its share of what the front pair has.
                    let share_c = if front { center.clamp(0., 1.) } else { 0. };
                    let [side, middle] = both(1. - x.abs());
                    let wide = match s.place[0] {
                        p if p < 0. => {
                            let near = if x <= 0. { side } else { 0. };
                            (share_c * near * near + (1. - share_c) * left * left).sqrt()
                        }
                        p if p > 0. => {
                            let near = if x >= 0. { side } else { 0. };
                            (share_c * near * near + (1. - share_c) * right * right).sqrt()
                        }
                        _ => share_c.sqrt() * middle,
                    };
                    *gain = wide * depth * share;
                }
            }
        }
        out[LFE] = lfe.clamp(0., 1.);
        out
    }
}

/// Where something stands: from left to right and from the back to the front, each from
/// -1 to 1, and from the floor to the ceiling, 0 to 1.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Position {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SurroundPoint {
    pub frame: u64,
    pub at: Position,
}
/// The surround panner of a track. It counts where the track plays into an output that
/// is wider than stereo, in place of its pan.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Surround {
    pub at: Position,
    /// How far the sides of a stereo track stand from there, 0 to 1.
    pub width: f32,
    /// How much of the center speaker is used, 0 to 1.
    pub center: f32,
    /// How much goes to the LFE, 0 to 1.
    pub lfe: f32,
    /// An object keeps its position in an ADM file and stays out of the bed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub object: bool,
    /// Moves it over time, in a straight line from each to the next.
    #[serde(default, skip_serializing_if = "<[SurroundPoint]>::is_empty")]
    pub points: Arc<[SurroundPoint]>,
    /// Only its part of the LFE is wanted, as the rest is in a file by itself.
    #[serde(skip)]
    pub bare: bool,
}
impl Default for Surround {
    fn default() -> Self {
        Self {
            at: Position {
                x: 0.,
                y: 1.,
                z: 0.,
            },
            width: 1.,
            center: 1.,
            lfe: 0.,
            object: false,
            points: Default::default(),
            bare: false,
        }
    }
}
impl Surround {
    pub(super) fn valid(&self) -> bool {
        let unit = |x: f32| (0.0..=1.0).contains(&x);
        let place = |p: &Position| p.x.abs() <= 1. && p.y.abs() <= 1. && unit(p.z);
        [self.width, self.center, self.lfe].into_iter().all(unit)
            && place(&self.at)
            && self.points.iter().all(|p| place(&p.at))
            && self.points.windows(2).all(|p| p[0].frame < p[1].frame)
    }
    /// Where it is at this frame.
    pub fn at(&self, frame: u64) -> Position {
        let n = self.points.partition_point(|p| p.frame <= frame);
        let last = n.checked_sub(1).map(|n| self.points[n]);
        match (last, self.points.get(n)) {
            (None, None) => self.at,
            (Some(one), None) => one.at,
            (None, Some(one)) => one.at,
            (Some(a), Some(b)) => {
                let part = (frame - a.frame) as f32 / (b.frame - a.frame) as f32;
                let mix = |a: f32, b: f32| a + (b - a) * part;
                Position {
                    x: mix(a.at.x, b.at.x),
                    y: mix(a.at.y, b.at.y),
                    z: mix(a.at.z, b.at.z),
                }
            }
        }
    }
    /// The left side, the right one, or both in one, which stand beside its place.
    pub(super) fn side(&self, at: Position, side: f32) -> Position {
        Position {
            x: (at.x + side * self.width).clamp(-1., 1.),
            ..at
        }
    }
    /// The frames at which its level is told anew. The way between two places is
    /// curved in level, so it is laid out in pieces.
    fn frames(&self) -> Vec<u64> {
        const PIECES: u64 = 16;
        let mut out = Vec::new();
        for p in self.points.windows(2) {
            let long = p[1].frame - p[0].frame;
            let count = if p[0].at == p[1].at { 1 } else { PIECES };
            // Points can be as far apart as frames can be counted.
            let part = |n| (u128::from(long) * u128::from(n) / u128::from(count)) as u64;
            out.extend((0..count).map(|n| p[0].frame + part(n)));
        }
        out.extend(self.points.last().map(|p| p.frame));
        out.dedup();
        out
    }
}
/// A mono strip plays its left input alone.
pub(super) fn is_mono(t: &Track) -> bool {
    t.pan.is_some_and(|p| p.right.is_none())
}
/// The left input alone, to the left or to the right.
fn to_side(right: bool) -> Option<Pan> {
    Some(Pan {
        left: if right { 1. } else { -1. },
        right: None,
        center: 0.,
    })
}
/// All of a track behind its fader, without its pan. What follows that goes on doing so.
pub(super) fn whole(track: &Track, bus: String) -> Send {
    let pan = match is_mono(track) {
        true => to_side(false),
        false => Some(Pan {
            left: -1.,
            right: Some(1.),
            center: 0.,
        }),
    };
    Send {
        bus,
        gain: 1.,
        pan,
        ..Default::default()
    }
}
/// Whether this exit is a pair of that output.
pub(super) fn is_part(exit: usize, output: Option<usize>) -> bool {
    (PAIRS..NOWHERE).contains(&exit) && Some(exit % PAIRS) == output
}

impl Session {
    /// A strip behind the tracks, with a name that nothing else has.
    fn behind(&mut self, like: &str) -> usize {
        // Outputs that are not strips yet will be some by the same names.
        let taken = |name: &str| {
            let mut outputs = self.outputs.iter();
            self.tracks.iter().any(|t| t.name == name) || outputs.any(|o| o.name == name)
        };
        let names = (1..).map(|n| format!("{} · {n}", like.trim()));
        let name = names.into_iter().find(|n| !taken(n)).unwrap_or_default();
        self.tracks.push(Track::auxiliary(name));
        self.tracks.len() - 1
    }
    /// Sends the left input of a strip to the speakers.
    fn feed(&mut self, from: usize, layout: Layout, pairs: &[usize], own: &Surround, side: f32) {
        let frames = own.frames();
        let gains = |at: Position| {
            let at = own.side(at, side);
            // Both sides are as loud in the LFE as one.
            let lfe = if side == 0. { own.lfe } else { own.lfe * 0.5 };
            let mut all = layout.gains(&at, own.center, lfe);
            for (n, gain) in all.iter_mut().enumerate() {
                *gain *= f32::from(u8::from(!own.bare || n == LFE));
            }
            all
        };
        let still = gains(own.at(0));
        let moves = frames.iter().map(|f| gains(own.at(*f))).collect::<Vec<_>>();
        for (n, gain) in still.into_iter().enumerate() {
            let line = frames.iter().zip(&moves).map(|(frame, all)| GainPoint {
                frame: *frame,
                gain: all[n],
                step: false,
            });
            let line = line.collect::<Vec<_>>();
            let moved = line.iter().any(|p| p.gain != line[0].gain);
            let gain = line.first().filter(|_| !moved).map_or(gain, |p| p.gain);
            // Also where it is silent now, so that it can move while it plays.
            let bus = self.tracks[pairs[n / 2]].name.clone();
            self.tracks[from].routing.sends.push(Send {
                bus,
                gain: if moved { 1. } else { gain },
                pan: to_side(n % 2 == 1),
                gain_points: if moved {
                    line.into()
                } else {
                    Default::default()
                },
                ..Default::default()
            });
        }
    }
    /// A strip that takes a track or sends in, and stands where that says.
    fn stand(&mut self, layout: Layout, pairs: &[usize], own: &Surround, mono: bool) -> usize {
        let name = layout.name();
        let into = self.behind(name);
        // By itself it plays nowhere.
        self.tracks[into].routing.exit = Some(NOWHERE);
        if mono {
            self.feed(into, layout, pairs, own, 0.);
            return into;
        }
        self.feed(into, layout, pairs, own, -1.);
        let right = self.behind(name);
        self.tracks[right].routing.exit = Some(NOWHERE);
        let bus = self.tracks[right].name.clone();
        self.tracks[into].routing.sends.push(Send {
            bus,
            gain: 1.,
            // The other way round, as only a left input can go by itself.
            pan: Some(Pan {
                left: 1.,
                right: Some(-1.),
                center: 0.,
            }),
            ..Default::default()
        });
        self.feed(right, layout, pairs, own, 1.);
        into
    }
    /// The strips for an output of this layout, in place of one alone.
    pub(super) fn widen_output(&mut self, i: usize, layout: Layout, count: usize) {
        let name = self.outputs[i].name.clone();
        let all = layout.speakers();
        let pairs = (0..all.len() / 2).map(|k| {
            let n = self.behind(&name);
            self.tracks[n].routing.exit = Some(i + (k + 1) * PAIRS);
            n
        });
        let pairs = pairs.collect::<Vec<_>>();
        let plain = Surround::default();
        let (mut front, mut sink) = (None, None);
        for t in 0..count {
            let track = &self.tracks[t];
            let sends = track.routing.sends.iter().any(|s| s.bus == name);
            let plays = track.routing.output.as_ref() == Some(&name);
            let (own, mono) = (track.props.surround.clone(), is_mono(track));
            if let Some(own) = own.filter(|_| plays) {
                let into = self.stand(layout, &pairs, &own, mono);
                let sink = *sink.get_or_insert_with(|| {
                    let n = self.behind(&name);
                    self.tracks[n].routing.exit = Some(NOWHERE);
                    n
                });
                self.tracks[t].routing.output = Some(self.tracks[sink].name.clone());
                let send = whole(&self.tracks[t], self.tracks[into].name.clone());
                self.tracks[t].routing.sends.push(send);
            } else if plays || sends {
                // What has no place plays on the front pair.
                let into = *front.get_or_insert_with(|| self.stand(layout, &pairs, &plain, false));
                if plays {
                    self.tracks[t].routing.output = Some(self.tracks[into].name.clone());
                }
            }
            if sends {
                let into = *front.get_or_insert_with(|| self.stand(layout, &pairs, &plain, false));
                let to = self.tracks[into].name.clone();
                let sends = self.tracks[t].routing.sends.iter_mut();
                sends
                    .filter(|s| s.bus == name)
                    .for_each(|s| s.bus.clone_from(&to));
            }
        }
        // All of it on two channels, by the usual coefficients and without the LFE. It is
        // always there, and where it plays is up to the device.
        let fold = self.behind(&name);
        self.tracks[fold].routing.exit = Some(i);
        let fold = self.tracks[fold].name.clone();
        for (k, pair) in pairs.iter().enumerate() {
            let (left, right, gain) = match k {
                0 => (-1., Some(1.), 1.),
                1 => (0., None, 1.),
                _ => (-1., Some(1.), std::f32::consts::FRAC_1_SQRT_2),
            };
            self.tracks[*pair].routing.sends.push(Send {
                bus: fold.clone(),
                gain,
                pan: Some(Pan {
                    left,
                    right,
                    center: -3.01,
                }),
                ..Default::default()
            });
        }
    }
    /// The strips that carry the channels of each wide output while it plays, a pair in
    /// each, by the places of the outputs.
    pub fn channel_strips(&self) -> Result<BTreeMap<usize, Vec<usize>>> {
        let heard = self.heard()?;
        let mut out = BTreeMap::<_, Vec<_>>::new();
        for (n, t) in heard.tracks.iter().enumerate() {
            if let Some(exit) = t.routing.exit.filter(|e| (PAIRS..NOWHERE).contains(e)) {
                out.entry(exit % PAIRS).or_default().push(n);
            }
        }
        Ok(out)
    }
    /// The session as a device with so many channels plays it.
    pub fn for_width(&self, channels: Option<u16>) -> Cow<'_, Self> {
        if self.outputs.iter().all(|o| o.wide.is_none()) {
            return Cow::Borrowed(self);
        }
        let mut doc = self.clone();
        for o in &mut doc.outputs {
            let wide = o.wide.map_or(0, |w| w.speakers().len()) as u32;
            o.apart = channels.is_some_and(|n| u32::from(o.first) + wide <= n.into());
        }
        Cow::Owned(doc)
    }
}
/// The first channel of an exit and whether it has the next one. What does not play by
/// itself is beyond every device.
pub(super) fn place(exit: usize, all: &[HardwareOutput]) -> (u16, bool) {
    let nowhere = (u16::MAX - 1, true);
    let Some(k) = (exit / PAIRS).checked_sub(1) else {
        return match all.get(exit) {
            Some(o) if o.wide.is_some() && o.apart => nowhere,
            Some(o) => (o.first, o.stereo),
            None => (0, true),
        };
    };
    let own = all.get(exit % PAIRS).filter(|o| o.apart && exit != NOWHERE);
    own.map_or(nowhere, |o| (o.first.saturating_add(2 * k as u16), true))
}
