//! Surround: outputs of more than two channels, where a track stands among their
//! speakers, and how that becomes sends into pairs of channels. The strips that do it are
//! put behind the tracks before a session is prepared, so that playback itself knows
//! nothing of it, and a session without surround is just what it was.
use super::*;
use std::{borrow::Cow, collections::BTreeSet};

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
impl Speaker {
    /// Directional speakers have a location. The subwoofer has its own level.
    pub fn position(&self) -> Option<Position> {
        let [x, y, z] = self.place;
        self.angles.map(|_| Position { x, y, z })
    }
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
    /// The names of the speakers of a pair.
    pub fn pair_name(self, pair: usize) -> String {
        let all = self.speakers().chunks(2).nth(pair).unwrap_or_default();
        all.iter().map(|s| s.name).collect::<Vec<_>>().join(" ")
    }
    pub fn speakers(self) -> &'static [Speaker] {
        match self {
            Self::Five => &FIVE,
            Self::Seven => DOME.split_at(8).0,
            Self::Dome => &DOME,
        }
    }
    /// How much of one of its pairs a pair of another layout gets. Speakers that are not
    /// there are played by the nearest ones, 3 dB softer.
    fn share(self, pair: usize, other: Self, to: usize) -> f32 {
        const LESS: f32 = std::f32::consts::FRAC_1_SQRT_2;
        if pair == 1 || to == 1 {
            return f32::from(u8::from(pair == to));
        }
        let has = |l: Self, place| l.speakers().iter().any(|s| s.place == place);
        let (a, b) = (self.speakers()[2 * pair], other.speakers()[2 * to]);
        let (side, rear) = ([-1., 0., 0.], [-1., -1., 0.]);
        if has(other, a.place) {
            let both = a.place == rear && has(self, side) && !has(other, side);
            let gain = if both { LESS } else { 1. };
            return if a.place == b.place { gain } else { 0. };
        }
        let near = match a.place {
            place if place == side => rear,
            [x, y, _] => [x, y, 0.],
        };
        if b.place == near { LESS } else { 0. }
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

/// Something with more than two channels: an output by its place in the session, or the
/// track of a bus.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum WideStrips {
    Output(usize),
    Bus(usize),
}
/// What leaves a wide bus in one of its ways, a strip for each pair, and the name of
/// where it goes, or the master.
pub(super) struct Way {
    of: usize,
    layout: Layout,
    /// With the numbers of their pairs.
    from: Vec<(usize, usize)>,
    to: Option<String>,
    anchor: Option<Box<Surround>>,
}
/// The strips of all pairs, each with the number of its pair.
fn numbered(pairs: &[usize]) -> Vec<(usize, usize)> {
    pairs.iter().copied().enumerate().collect()
}
/// How a pair of channels plays on two.
fn folded(pair: usize) -> (Pan, f32) {
    let (left, right, gain) = match pair {
        0 => (-1., Some(1.), 1.),
        1 => (0., None, 1.),
        _ => (-1., Some(1.), std::f32::consts::FRAC_1_SQRT_2),
    };
    let pan = Pan {
        left,
        right,
        center: -3.01,
    };
    (pan, gain)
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
/// A control of the surround panner that automation can move. Its points hold where it
/// stands on its way, from zero to one.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    Front,
    Depth,
    Height,
    Center,
    Lfe,
    Width,
    Object,
    Yaw,
    Roll,
    Spread,
    DepthScale,
    HeightScale,
    LeftX,
    LeftY,
    LeftZ,
    RightX,
    RightY,
    RightZ,
    Pitch,
}
impl Axis {
    pub const ALL: [Self; 19] = [
        Self::Front,
        Self::Depth,
        Self::Height,
        Self::Center,
        Self::Lfe,
        Self::Width,
        Self::Object,
        Self::Yaw,
        Self::Roll,
        Self::Spread,
        Self::DepthScale,
        Self::HeightScale,
        Self::LeftX,
        Self::LeftY,
        Self::LeftZ,
        Self::RightX,
        Self::RightY,
        Self::RightZ,
        Self::Pitch,
    ];
    pub fn stereo_only(self) -> bool {
        matches!(
            self,
            Self::Yaw
                | Self::Roll
                | Self::Pitch
                | Self::Spread
                | Self::DepthScale
                | Self::HeightScale
                | Self::LeftX
                | Self::LeftY
                | Self::LeftZ
                | Self::RightX
                | Self::RightY
                | Self::RightZ
        )
    }
    pub fn channel_offset(self) -> bool {
        matches!(
            self,
            Axis::LeftX | Axis::LeftY | Axis::LeftZ | Axis::RightX | Axis::RightY | Axis::RightZ
        )
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Front => "pan front",
            Self::Depth => "pan F/R",
            Self::Height => "pan height",
            Self::Center => "pan center %",
            Self::Lfe => "pan LFE",
            Self::Width => "pan width",
            Self::Object => "Object/Bus",
            Self::Yaw => "pan yaw",
            Self::Roll => "pan roll",
            Self::Pitch => "pan pitch",
            Self::Spread => "pan spread",
            Self::DepthScale => "pan depth scale",
            Self::HeightScale => "pan height scale",
            Self::LeftX => "pan left X",
            Self::LeftY => "pan left Y",
            Self::LeftZ => "pan left Z",
            Self::RightX => "pan right X",
            Self::RightY => "pan right Y",
            Self::RightZ => "pan right Z",
        }
    }
}
/// The surround panner of a track. It counts where the track plays into an output that
/// is wider than stereo, in place of its pan.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Surround {
    /// Move a complete speaker bed as one group. Never infer this from an
    /// old stereo panner on a bus whose format was subsequently changed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bed_anchor: bool,
    pub at: Position,
    /// How far the sides of a stereo track stand from there, 0 to 1.
    pub width: f32,
    /// Clockwise degrees around the vertical axis.
    #[serde(default, skip_serializing_if = "neutral")]
    pub yaw: f32,
    /// Degrees of tilt of the stereo pair, positive for right side up.
    #[serde(default, skip_serializing_if = "neutral")]
    pub roll: f32,
    /// Degrees of forward tilt, positive for the front going up.
    #[serde(default, skip_serializing_if = "neutral")]
    pub pitch: f32,
    /// Scale all local distances together, then rotate the pair.
    #[serde(default = "full", skip_serializing_if = "is_full")]
    pub spread: f32,
    #[serde(default = "full", skip_serializing_if = "is_full")]
    pub depth_scale: f32,
    #[serde(default = "full", skip_serializing_if = "is_full")]
    pub height_scale: f32,
    /// Left and right offsets from the anchor, in half-room units.
    #[serde(default = "offsets", skip_serializing_if = "straight")]
    pub offsets: [[f32; 3]; 2],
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
    /// The same for each control by itself. With any of them there are no points for all.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub lines: BTreeMap<Axis, Points>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub suspended: BTreeSet<Axis>,
    /// Keep only LFE in the bed during passages routed to an object.
    #[serde(skip)]
    pub bare: bool,
}
fn full() -> f32 {
    1.
}
fn is_full(value: &f32) -> bool {
    *value == full()
}
fn offsets() -> [[f32; 3]; 2] {
    [[-1., 0., 0.], [1., 0., 0.]]
}
fn straight(value: &[[f32; 3]; 2]) -> bool {
    *value == offsets()
}
fn neutral(value: &f32) -> bool {
    *value == 0.
}
impl Default for Surround {
    fn default() -> Self {
        Self {
            bed_anchor: false,
            at: Position {
                x: 0.,
                y: 1.,
                z: 0.,
            },
            width: 1.,
            yaw: 0.,
            roll: 0.,
            pitch: 0.,
            spread: full(),
            depth_scale: full(),
            height_scale: full(),
            offsets: offsets(),
            center: 1.,
            lfe: 0.,
            object: false,
            points: Default::default(),
            lines: Default::default(),
            suspended: Default::default(),
            bare: false,
        }
    }
}
impl Surround {
    /// Room origin with full width, depth and height.
    pub fn bed() -> Self {
        Self {
            bed_anchor: true,
            at: Position {
                x: 0.,
                y: 0.,
                z: 0.5,
            },
            ..Self::default()
        }
    }

    /// The speaker coordinates replace both stereo offsets. The transform,
    /// its automation and the anchor are common to every directional input.
    fn bed_pair(&self, layout: Layout, pair: usize) -> Self {
        let mut pan = self.clone();
        pan.lines.retain(|axis, _| !axis.channel_offset());
        pan.suspended.retain(|axis| !axis.channel_offset());
        pan.lfe = 0.;
        pan.lines.remove(&Axis::Lfe);
        for (i, point) in pan.offsets.iter_mut().enumerate() {
            let [x, y, z] = layout.speakers()[2 * pair + i].place;
            *point = [x, y, z * 2. - 1.];
        }
        pan
    }

    pub(super) fn valid(&self) -> bool {
        if self.bed_anchor
            && (self.object
                || !self.line(Axis::Object).is_empty()
                || self
                    .lines
                    .keys()
                    .any(|a| a.channel_offset() || *a == Axis::Lfe))
        {
            return false;
        }
        let unit = |x: f32| (0.0..=1.0).contains(&x);
        let place = |p: &Position| p.x.abs() <= 1. && p.y.abs() <= 1. && unit(p.z);
        [
            self.width,
            self.center,
            self.lfe,
            self.spread,
            self.depth_scale,
            self.height_scale,
        ]
        .into_iter()
        .all(unit)
            && self.offsets.iter().flatten().all(|v| v.abs() <= 1.)
            && [self.yaw, self.roll, self.pitch]
                .iter()
                .all(|angle| angle.abs() <= 180.)
            && place(&self.at)
            && self.points.iter().all(|p| place(&p.at))
            && self.points.windows(2).all(|p| p[0].frame < p[1].frame)
            && (self.points.is_empty() || self.lines.is_empty())
            && self.lines.values().all(|l| automation::valid(l, 1.))
            && self
                .lines
                .get(&Axis::Object)
                .is_none_or(|l| l.iter().all(|p| p.step && (p.gain == 0. || p.gain == 1.)))
    }
    /// None for a bed, an empty line for a fixed object, or the step gains
    /// for the object's channel. The bed keeps the complement in feed().
    pub(super) fn object_gains(&self, off: bool) -> Option<Points> {
        let points = self.line(Axis::Object);
        if off || self.suspended.contains(&Axis::Object) || points.is_empty() {
            return self.object.then(Points::default);
        }
        points.iter().any(|p| p.gain == 1.).then_some(points)
    }
    /// Whether anything of it moves.
    pub fn is_ridden(&self) -> bool {
        !self.points.is_empty() || self.lines.values().any(|l| !l.is_empty())
    }
    /// Where a control stands without its points, from zero to one. Left is up, as on
    /// other pans.
    pub fn spot(&self, axis: Axis) -> f32 {
        self.spot_at(axis, &self.at)
    }
    fn spot_at(&self, axis: Axis, at: &Position) -> f32 {
        match axis {
            Axis::Front => (1. - at.x) / 2.,
            Axis::Depth => (1. + at.y) / 2.,
            Axis::Height => at.z,
            Axis::Center => self.center,
            Axis::Lfe => self.lfe,
            Axis::Width => self.width,
            Axis::Object => f32::from(u8::from(self.object)),
            Axis::Yaw => (self.yaw + 180.) / 360.,
            Axis::Roll => (self.roll + 180.) / 360.,
            Axis::Pitch => (self.pitch + 180.) / 360.,
            Axis::Spread => self.spread,
            Axis::DepthScale => self.depth_scale,
            Axis::HeightScale => self.height_scale,
            Axis::LeftX => (self.offsets[0][0] + 1.) * 0.5,
            Axis::LeftY => (self.offsets[0][1] + 1.) * 0.5,
            Axis::LeftZ => (self.offsets[0][2] + 1.) * 0.5,
            Axis::RightX => (self.offsets[1][0] + 1.) * 0.5,
            Axis::RightY => (self.offsets[1][1] + 1.) * 0.5,
            Axis::RightZ => (self.offsets[1][2] + 1.) * 0.5,
        }
    }
    pub fn set_spot(&mut self, axis: Axis, spot: f32) {
        let spot = spot.clamp(0., 1.);
        match axis {
            Axis::Front => self.at.x = 1. - 2. * spot,
            Axis::Depth => self.at.y = 2. * spot - 1.,
            Axis::Height => self.at.z = spot,
            Axis::Center => self.center = spot,
            Axis::Lfe => self.lfe = spot,
            Axis::Width => self.width = spot,
            Axis::Object => self.object = spot >= 0.5,
            Axis::Yaw => self.yaw = spot * 360. - 180.,
            Axis::Roll => self.roll = spot * 360. - 180.,
            Axis::Pitch => self.pitch = spot * 360. - 180.,
            Axis::Spread => self.spread = spot,
            Axis::DepthScale => self.depth_scale = spot,
            Axis::HeightScale => self.height_scale = spot,
            Axis::LeftX => self.offsets[0][0] = 2. * spot - 1.,
            Axis::LeftY => self.offsets[0][1] = 2. * spot - 1.,
            Axis::LeftZ => self.offsets[0][2] = 2. * spot - 1.,
            Axis::RightX => self.offsets[1][0] = 2. * spot - 1.,
            Axis::RightY => self.offsets[1][1] = 2. * spot - 1.,
            Axis::RightZ => self.offsets[1][2] = 2. * spot - 1.,
        }
    }
    /// The points of one control.
    pub fn line(&self, axis: Axis) -> Points {
        let level = !matches!(axis, Axis::Front | Axis::Depth | Axis::Height);
        if self.points.is_empty() || level {
            return self.lines.get(&axis).cloned().unwrap_or_default();
        }
        let point = |p: &SurroundPoint| GainPoint {
            frame: p.frame,
            gain: self.spot_at(axis, &p.at),
            step: false,
        };
        self.points.iter().map(point).collect()
    }
    /// Gives one control these points. The others keep theirs, from now on for themselves.
    pub fn set_line(&mut self, axis: Axis, mut points: Points) {
        if axis == Axis::Object
            && points
                .iter()
                .any(|p| !p.step || (p.gain != 0. && p.gain != 1.))
        {
            for p in Arc::make_mut(&mut points) {
                p.gain = f32::from(u8::from(p.gain >= 0.5));
                p.step = true;
            }
        }
        self.part();
        match points.is_empty() {
            true => self.lines.remove(&axis),
            false => self.lines.insert(axis, points),
        };
    }
    fn part(&mut self) {
        if !self.points.is_empty() {
            for axis in [Axis::Front, Axis::Depth, Axis::Height] {
                self.lines.insert(axis, self.line(axis));
            }
            self.points = Default::default();
        }
    }
    /// The points of all controls, to change them.
    pub(super) fn every_line(&mut self) -> impl Iterator<Item = &mut Points> {
        self.part();
        self.lines.values_mut()
    }
    /// Gives a control a point at this frame, where it stands as told.
    pub fn keep(&mut self, axis: Axis, frame: u64, spot: f32) {
        let gain = spot.clamp(0., 1.);
        let mut all = self.line(axis).to_vec();
        let n = all.partition_point(|p| p.frame < frame);
        match all.get_mut(n).filter(|p| p.frame == frame) {
            Some(p) => p.gain = gain,
            None => all.insert(
                n,
                GainPoint {
                    frame,
                    gain,
                    step: false,
                },
            ),
        }
        self.set_line(axis, all.into());
    }
    /// It stays as it is at this frame. Its points are kept for later.
    pub(super) fn settle(&mut self, frame: u64) {
        let own = self.now(frame);
        self.object = own.object;
        (
            self.spread,
            self.depth_scale,
            self.height_scale,
            self.offsets,
        ) = (own.spread, own.depth_scale, own.height_scale, own.offsets);
        (self.yaw, self.roll, self.pitch) = (own.yaw, own.roll, own.pitch);
        (self.at, self.center, self.lfe, self.width) = (own.at, own.center, own.lfe, own.width);
    }
    pub(super) fn rest_suspended(&mut self) {
        for axis in std::mem::take(&mut self.suspended) {
            self.set_line(axis, Default::default());
        }
    }
    /// It stays as it was set.
    pub(super) fn rest(&mut self) {
        (self.points, self.lines) = Default::default();
    }
    /// All of it as it is at this frame, without points.
    pub fn now(&self, frame: u64) -> Self {
        let mut own = Self {
            points: Default::default(),
            lines: Default::default(),
            ..self.clone()
        };
        self.sample_into(frame, &mut own);
        own
    }
    fn sample_into(&self, frame: u64, own: &mut Self) {
        own.at = self.at_points(frame);
        for (axis, line) in self.lines.iter().filter(|l| !l.1.is_empty()) {
            own.set_spot(*axis, automation::Curve::new(line, frame).sample());
        }
        for &axis in &self.suspended {
            own.set_spot(axis, self.spot(axis));
        }
    }
    /// A read-only trace of the channel's final position on an offset lane.
    /// Reuse one panner throughout a draw. Only the stored offsets are editable.
    pub fn composite(&self, axis: Axis) -> Option<impl FnMut(u64) -> f32 + '_> {
        use Axis::*;
        let side = match axis {
            LeftX | LeftY | LeftZ => -1.,
            RightX | RightY | RightZ => 1.,
            _ => return None,
        };
        let mut own = self.held();
        Some(move |frame| {
            self.sample_into(frame, &mut own);
            let point = own.side(own.at, side);
            match axis {
                LeftX | RightX => (1. + point.x) * 0.5,
                LeftY | RightY => (1. + point.y) * 0.5,
                _ => point.z,
            }
        })
    }
    /// The same as it was set, whatever its points say.
    pub fn held(&self) -> Self {
        let mut own = self.clone();
        own.rest();
        own
    }
    /// Where it is at this frame.
    pub fn at(&self, frame: u64) -> Position {
        match self.lines.is_empty() && self.suspended.is_empty() {
            true => self.at_points(frame),
            false => self.now(frame).at,
        }
    }
    /// Its way from place to place, in straight lines.
    pub(super) fn way(&self) -> Vec<SurroundPoint> {
        if self.lines.is_empty() && self.suspended.is_empty() {
            return self.points.to_vec();
        }
        let place = |frame| SurroundPoint {
            frame,
            at: self.at(frame),
        };
        self.turns().into_iter().map(place).collect()
    }
    /// The frames between which every control goes straight.
    fn turns(&self) -> BTreeSet<u64> {
        let mut out = self.points.iter().map(|p| p.frame).collect::<BTreeSet<_>>();
        for line in self.lines.values() {
            out.extend(line.iter().map(|p| p.frame));
            // One that stays until the next one jumps there.
            let jumps = line.windows(2).filter(|p| p[0].step);
            out.extend(jumps.map(|p| p[1].frame - 1));
        }
        out
    }
    fn at_points(&self, frame: u64) -> Position {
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
    pub fn side(&self, at: Position, side: f32) -> Position {
        if side == 0. {
            return at;
        }
        self.transform(
            at,
            self.offsets[usize::from(side > 0.)],
            side.abs() * self.spread,
        )
    }
    /// Where a directional channel of a bed stands after this transform.
    pub fn bed_position(&self, at: Position, point: Position) -> Position {
        self.transform(at, [point.x, point.y, point.z * 2. - 1.], self.spread)
    }
    fn transform(&self, at: Position, [x, y, z]: [f32; 3], radius: f32) -> Position {
        let (x, y, z) = (
            x * radius * self.width,
            y * radius * self.depth_scale,
            z * radius * self.height_scale,
        );
        let (sin, cos) = self.yaw.to_radians().sin_cos();
        let (tilt, flat) = self.roll.to_radians().sin_cos();
        let edge = x * flat - z * tilt;
        let up = x * tilt + z * flat;
        let (y, up) = if self.pitch == 0. {
            (y, up)
        } else {
            let (rise, level) = self.pitch.to_radians().sin_cos();
            (y * level - up * rise, y * rise + up * level)
        };
        // The full height occupies one unit, the room width two.
        Position {
            x: (at.x + edge * cos + y * sin).clamp(-1., 1.),
            y: (at.y - edge * sin + y * cos).clamp(-1., 1.),
            z: (at.z + up * 0.5).clamp(0., 1.),
        }
    }
    /// The frames at which its level is told anew. The way between two places is curved in
    /// level, so it is laid out in pieces. Where these begin goes by the time of the session
    /// and not by the points, so that one more on a straight way changes nothing.
    fn frames(&self) -> Vec<u64> {
        const PIECE: u64 = 256;
        // Points can be as far apart as frames can be counted.
        const MOST: u64 = 1 << 15;
        let spots = |frame: u64| {
            let own = self.now(frame);
            Axis::ALL.map(|axis| own.spot(axis))
        };
        let turns = self.turns().into_iter().map(|f| (f, spots(f)));
        let turns = turns.collect::<Vec<_>>();
        let mut out = BTreeSet::new();
        for p in turns.windows(2).filter(|p| p[0].1 != p[1].1) {
            let (from, to) = (p[0].0, p[1].0);
            let mut piece = PIECE;
            while (to - from) / piece > MOST {
                piece *= 2;
            }
            out.extend((from.div_ceil(piece)..=to / piece).map(|n| n * piece));
        }
        let goes_straight = |p: &[(u64, [f32; Axis::ALL.len()])]| {
            let part = (p[1].0 - p[0].0) as f64 / (p[2].0 - p[0].0) as f64;
            let way = |n: usize| f64::from(p[2].1[n] - p[0].1[n]) * part;
            (0..Axis::ALL.len()).all(|n| (f64::from(p[1].1[n] - p[0].1[n]) - way(n)).abs() < 1e-6)
        };
        let bends = turns.windows(3).filter(|p| !goes_straight(p));
        out.extend(bends.map(|p| p[1].0));
        out.extend(turns.first().into_iter().chain(turns.last()).map(|t| t.0));
        out.into_iter().collect()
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

impl Track {
    /// A wide auxiliary can move a group but cannot be one mono or stereo object.
    pub fn can_anchor(&self) -> bool {
        self.has_place()
            || (self.routing.wide.is_some() && self.routing.auxiliary && !self.is_master())
    }

    /// Whether it can stand somewhere among the speakers, and so be an object. A surround
    /// bus has its channels there already.
    pub fn has_place(&self) -> bool {
        self.routing.wide.is_none()
            && self.routing.pair.is_none()
            && !self.is_control()
            && !self.is_master()
    }
    /// For playback: this pan in place of its own, also where it rests without automation.
    fn lay(&mut self, pan: Option<Pan>, send: Option<usize>) {
        let (own, points, still) = match send {
            Some(n) => {
                let send = &mut self.routing.sends[n];
                (&mut send.pan, &mut send.pan_points, &mut send.still)
            }
            None => {
                let still = &mut self.props.automation.still;
                (&mut self.pan, &mut self.pan_points, still)
            }
        };
        (*own, *points) = (pan, Default::default());
        if let Some(still) = still {
            still.pan = pan;
        }
    }
}
impl Session {
    /// Render an output as a speaker mix. Render the bed at its original width,
    /// converting its fixed channels only once. Objects retain independent panners
    /// and follow their trajectories on the destination speakers.
    pub fn render_objects(
        &self,
        project: &Path,
        pool: &mut MediaPool,
        options: &mixdown::Mixdown,
        target: Layout,
        reserved: &Reserved,
        watch: &render::Watch,
    ) -> Result<Vec<render::NewFile>> {
        let [mixdown::MixSource::Output(output)] = options.sources[..] else {
            return Err("choose one surround output".into());
        };
        if options.stems {
            return Err("render objects as one mix".into());
        }
        if !self.reached().contains(&output) {
            return Err("nothing plays into this output".into());
        }
        let mut doc = self.clone();
        let out = doc.outputs.get_mut(output).ok_or("this output is gone")?;
        let layout = out.wide.replace(target).ok_or("choose a surround output")?;
        let name = out.name.clone();
        if layout != target {
            let bed = doc.behind("Speaker bed");
            let bed_name = doc.tracks[bed].name.clone();
            doc.tracks[bed].routing.wide = Some(layout);
            doc.tracks[bed].routing.output = Some(name.clone());
            for track in &mut doc.tracks[..bed] {
                if track.is_master() || track.is_control() {
                    continue;
                }
                // Sends are part of the bed, even on an object track.
                for send in &mut track.routing.sends {
                    if send.bus == name {
                        send.bus.clone_from(&bed_name);
                    }
                }
                if track.routing.output.as_ref() != Some(&name) {
                    continue;
                }
                let gains = track
                    .props
                    .surround
                    .as_deref()
                    .filter(|_| track.has_place())
                    .and_then(|s| s.object_gains(track.is_automation_off()));
                if let Some(gains) = gains {
                    if gains.is_empty() {
                        continue;
                    }
                    // During object passages play directly at the new layout.
                    // Keep the LFE in the original speaker bed throughout.
                    let mut send = whole(track, name.clone());
                    send.gain_points = gains;
                    if let Some(own) = &mut track.props.surround {
                        let mut object = own.clone();
                        object.set_line(Axis::Lfe, Default::default());
                        object.lfe = 0.;
                        send.surround = Some(object);
                        own.bare = true;
                    }
                    track.routing.sends.push(send);
                }
                track.routing.output = Some(bed_name.clone());
            }
        }
        doc.bounce_mix(project, pool, options, reserved, watch)
    }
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
        let gains = |frame: u64| {
            let own = own.now(frame);
            let at = own.side(own.at, side);
            // Both sides are as loud in the LFE as one.
            let lfe = if side == 0. { own.lfe } else { own.lfe * 0.5 };
            let mut all = layout.gains(&at, own.center, lfe);
            for (n, gain) in all.iter_mut().enumerate() {
                *gain *= f32::from(u8::from(!own.bare || !own.object || n == LFE));
            }
            all
        };
        let still = gains(0);
        let moves = frames.iter().map(|f| gains(*f)).collect::<Vec<_>>();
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
        self.place_pair(into, layout, pairs, own, false);
        into
    }
    /// Split into two mono inputs behind the bus before assigning speaker gains.
    fn place_pair(
        &mut self,
        into: usize,
        layout: Layout,
        pairs: &[usize],
        own: &Surround,
        sub: bool,
    ) {
        let name = layout.name();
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
        if sub {
            let bus = self.tracks[pairs[LFE / 2]].name.clone();
            self.tracks[right].routing.sends.push(Send {
                bus,
                gain: 1.,
                pan: to_side(true),
                ..Default::default()
            });
        } else {
            self.feed(right, layout, pairs, own, 1.);
        }
    }
    /// The strips for an output of this layout, in place of one alone. Returns those of
    /// its channels, a pair in each.
    pub(super) fn widen_output(&mut self, i: usize, layout: Layout, count: usize) -> Vec<usize> {
        let name = self.outputs[i].name.clone();
        let all = layout.speakers();
        let pairs = (0..all.len() / 2).map(|k| {
            let n = self.behind(&name);
            self.tracks[n].routing.exit = Some(i + (k + 1) * PAIRS);
            n
        });
        let pairs = pairs.collect::<Vec<_>>();
        self.gather(&name, layout, &pairs, count);
        // All of it on two channels, by the usual coefficients and without the LFE. It is
        // always there, and where it plays is up to the device.
        let fold = self.behind(&name);
        self.tracks[fold].routing.exit = Some(i);
        self.fold(&numbered(&pairs), fold);
        pairs
    }
    /// Has strips of a wide bus play into this one of two channels.
    fn fold(&mut self, pairs: &[(usize, usize)], into: usize) {
        let into = self.tracks[into].name.clone();
        for (k, pair) in pairs {
            let (pan, gain) = folded(*k);
            self.tracks[*pair].routing.sends.push(Send {
                bus: into.clone(),
                gain,
                pan: Some(pan),
                ..Default::default()
            });
        }
    }
    /// The strips for the channels of a wide bus, which is the first of them. All of them
    /// have its plug-ins, its fader and its sends. What leaves them is still to be
    /// connected, and comes with the name of where it goes.
    pub(super) fn widen_bus(&mut self, bus: usize, layout: Layout) -> (Vec<usize>, Vec<Way>) {
        let count = layout.speakers().len() / 2;
        // Nothing of it has a place beside that of its channels.
        let track = &mut self.tracks[bus];
        track.balance = 0.;
        track.lay(None, None);
        (0..track.routing.sends.len()).for_each(|n| track.lay(None, Some(n)));
        let name = track.name.clone();
        let (noted, apart) = (track.routing.noted, track.routing.apart);
        let frozen = track.frozen.as_mut().map(|f| std::mem::take(&mut f.more));
        let sounds = frozen.unwrap_or_else(|| std::mem::take(&mut track.routing.more));
        let more = (1..count).map(|k| {
            let n = self.behind(&name);
            let mut own = Track {
                name: std::mem::take(&mut self.tracks[n].name),
                ..self.tracks[bus].clone()
            };
            own.props.mark = Default::default();
            (own.routing.led_by, own.routing.wide) = (Some(bus), None);
            own.routing.stand_in = false;
            let clips = sounds.get(k - 1).cloned().unwrap_or_default();
            match &mut own.frozen {
                Some(frozen) => frozen.clips = clips,
                None => own.clips = clips,
            }
            let (pan, gain) = folded(k);
            own.routing.fold = pan.spread().map(|side| side.map(|x| x * gain));
            self.tracks[n] = own;
            n
        });
        let more = more.collect::<Vec<_>>();
        let pairs = std::iter::once(bus).chain(more).collect::<Vec<_>>();
        for (k, pair) in pairs.iter().enumerate() {
            self.tracks[*pair].routing.noted = noted.map(|n| n + (k + 1) * PAIRS);
        }
        if let Some(number) = apart {
            for (k, pair) in pairs.iter().enumerate() {
                self.tracks[*pair].routing.exit = Some(number + (k + 1) * PAIRS);
            }
            return (pairs, vec![]);
        }
        let ways = self.leave(bus, layout, &numbered(&pairs));
        (pairs, ways)
    }
    /// The ways out of a track that holds two channels of a layout.
    pub(super) fn leave_pair(&mut self, t: usize, (layout, pair): (Layout, u8)) -> Vec<Way> {
        let track = &mut self.tracks[t];
        track.balance = 0.;
        track.lay(None, None);
        (0..track.routing.sends.len()).for_each(|n| track.lay(None, Some(n)));
        self.leave(t, layout, &[(pair.into(), t)])
    }
    /// What key inputs hear of a wide bus: all of it ahead of the fader, folded down.
    pub(super) fn lend_ear(&mut self, bus: usize) {
        let name = self.tracks[bus].name.clone();
        let (sink, ear) = (self.behind(&name), self.behind(&name));
        self.tracks[sink].routing.exit = Some(NOWHERE);
        let ear_name = self.tracks[ear].name.clone();
        self.tracks[ear].routing = Routing {
            output: Some(self.tracks[sink].name.clone()),
            ear: Some(bus),
            gate: self.tracks[bus].routing.gate.clone(),
            ..self.tracks[ear].routing.clone()
        };
        for insert in self.tracks.iter_mut().flat_map(|t| &mut t.inserts) {
            if insert.key.as_ref() == Some(&name) {
                insert.key = Some(ear_name.clone());
            }
        }
        self.tracks[bus].routing.sends.push(Send {
            bus: ear_name,
            gain: 1.,
            pre_fader: true,
            ..Default::default()
        });
    }
    fn leave(&mut self, of: usize, layout: Layout, pairs: &[(usize, usize)]) -> Vec<Way> {
        let name = self.tracks[of].name.clone();
        let routing = &self.tracks[of].routing;
        let sends = routing.sends.iter().map(|s| Some(s.bus.clone()));
        let all = std::iter::once(routing.output.clone()).chain(sends);
        let all = all.collect::<Vec<_>>();
        let mut ways = Vec::new();
        for (place, to) in all.into_iter().enumerate() {
            let mut from = Vec::new();
            for (k, pair) in pairs {
                let hub = self.behind(&name);
                self.tracks[hub].routing.exit = Some(NOWHERE);
                let hub_name = self.tracks[hub].name.clone();
                let routing = &mut self.tracks[*pair].routing;
                match place.checked_sub(1) {
                    None => routing.output = Some(hub_name),
                    Some(n) => routing.sends[n].bus = hub_name,
                }
                from.push((*k, hub));
            }
            let track = &self.tracks[of];
            let at = match place.checked_sub(1) {
                None => &track.props.surround,
                Some(n) => &track.routing.sends[n].surround,
            };
            let anchor = at
                .as_deref()
                .filter(|s| s.bed_anchor && track.routing.wide.is_some())
                .map(|s| {
                    Box::new(if track.is_automation_off() {
                        s.held()
                    } else {
                        s.clone()
                    })
                });
            ways.push(Way {
                anchor,
                of,
                layout,
                from,
                to,
            });
        }
        ways
    }
    /// Brings what leaves a wide bus to where it goes, which is one of these wide ones or
    /// has two channels.
    pub(super) fn connect(&mut self, way: Way, wide: &BTreeMap<String, (Layout, Vec<usize>)>) {
        let into = way.to.as_ref().and_then(|to| wide.get(to));
        let Some((layout, pairs)) = into else {
            let fold = self.behind(&self.tracks[way.of].name.clone());
            let routing = &mut self.tracks[fold].routing;
            (routing.output, routing.folds) = (way.to, Some(way.of));
            return self.fold(&way.from, fold);
        };
        if let Some(anchor) = way.anchor {
            for (index, from) in way.from {
                let pan = anchor.bed_pair(way.layout, index);
                self.place_pair(from, *layout, pairs, &pan, index == LFE / 2);
            }
            return;
        }
        for (n, (a, from)) in way.from.iter().enumerate() {
            for (b, to) in pairs.iter().enumerate() {
                let gain = way.layout.share(*a, *layout, b);
                // All channels of a bus have to arrive at the same time, also those that
                // get nothing.
                if gain > 0. || n == 0 {
                    let bus = self.tracks[*to].name.clone();
                    self.tracks[*from].routing.sends.push(Send {
                        bus,
                        gain,
                        ..Default::default()
                    });
                }
            }
        }
    }
    /// Places the tracks that play or send into a wide bus or output among its channels.
    pub(super) fn gather(&mut self, name: &str, layout: Layout, pairs: &[usize], count: usize) {
        let plain = Surround::default();
        let (mut front, mut sink) = (None, None);
        for t in 0..count {
            let track = &self.tracks[t];
            let sends = track.routing.sends.iter().any(|s| s.bus == name);
            let plays = track.routing.output.as_deref() == Some(name);
            let (own, mono) = (track.props.surround.clone(), is_mono(track));
            if let Some(own) = own.filter(|p| plays && !p.bed_anchor) {
                let into = self.stand(layout, pairs, &own, mono);
                let sink = *sink.get_or_insert_with(|| {
                    let n = self.behind(name);
                    self.tracks[n].routing.exit = Some(NOWHERE);
                    n
                });
                self.tracks[t].routing.output = Some(self.tracks[sink].name.clone());
                let send = whole(&self.tracks[t], self.tracks[into].name.clone());
                self.tracks[t].routing.sends.push(send);
            } else if plays || sends {
                // What has no place plays on the front pair.
                let into = *front.get_or_insert_with(|| self.stand(layout, pairs, &plain, false));
                if plays {
                    self.tracks[t].routing.output = Some(self.tracks[into].name.clone());
                }
            }
            for n in 0..self.tracks[t].routing.sends.len() {
                let send = &self.tracks[t].routing.sends[n];
                if send.bus != name {
                    continue;
                }
                let own = send.surround.clone().filter(|p| !p.bed_anchor);
                let into = match &own {
                    Some(own) => self.stand(layout, pairs, own, mono),
                    None => *front.get_or_insert_with(|| self.stand(layout, pairs, &plain, false)),
                };
                let to = self.tracks[into].name.clone();
                let sides = whole(&self.tracks[t], String::new()).pan;
                self.tracks[t].routing.sends[n].bus = to;
                if own.is_some() {
                    self.tracks[t].lay(sides, Some(n));
                }
            }
        }
    }
    /// The strips that carry the channels of each wide output or bus while it plays, a
    /// pair in each.
    pub fn channel_strips(&self) -> Result<BTreeMap<WideStrips, Vec<usize>>> {
        let heard = self.heard()?;
        let mut out = BTreeMap::<_, Vec<_>>::new();
        for (n, t) in heard.tracks.iter().enumerate() {
            if let Some(bus) = t.routing.led_by {
                let all = out.entry(WideStrips::Bus(bus)).or_default();
                if all.is_empty() {
                    all.push(bus);
                }
                all.push(n);
            }
            if let Some(exit) = t.routing.exit.filter(|e| (PAIRS..NOWHERE).contains(e)) {
                out.entry(WideStrips::Output(exit % PAIRS))
                    .or_default()
                    .push(n);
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
