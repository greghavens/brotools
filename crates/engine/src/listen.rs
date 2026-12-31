//! Soloed tracks on a path of their own: after the fader (AFL) or before it (PFL).
use super::{
    Frame, HardwareOutput, Mixer, Result,
    editor::Listened,
    plugins::{self, Pad},
    routing::TILE,
};
use serde::{Deserialize, Serialize};

/// What the Solo button does.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum SoloMode {
    /// It mutes the other tracks.
    #[default]
    Sip,
    /// It sends the track to the AFL/PFL path, behind its fader and pan.
    Afl,
    /// The same ahead of them.
    Pfl,
}
/// The AFL/PFL path of a session. Without one there are no such solos.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Listen {
    #[serde(skip_serializing_if = "is_plain")]
    pub mode: SoloMode,
    /// An output of the session, or `Listen::MASTER`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// The levels of AFL and PFL solos, in tenths of a decibel.
    #[serde(skip_serializing_if = "is_plain")]
    pub afl: i16,
    #[serde(skip_serializing_if = "is_plain")]
    pub pfl: i16,
}
fn is_plain<T: Default + PartialEq>(x: &T) -> bool {
    *x == T::default()
}
impl Listen {
    /// No output and no bus can have this name.
    pub const MASTER: &str = "Master";
    /// From silence up to 12 dB.
    pub const LEAST: i16 = -600;
    pub const MOST: i16 = 120;
    /// The mode that counts, as the path can be gone.
    pub fn mode(&self) -> SoloMode {
        match self.path {
            Some(_) => self.mode,
            None => SoloMode::Sip,
        }
    }
    /// The level of this mode.
    pub fn level_mut(&mut self, mode: SoloMode) -> &mut i16 {
        match mode {
            SoloMode::Pfl => &mut self.pfl,
            _ => &mut self.afl,
        }
    }
    pub fn gain(&self) -> f32 {
        let level = match self.mode {
            SoloMode::Pfl => self.pfl,
            _ => self.afl,
        };
        match level.min(Self::MOST) {
            n if n <= Self::LEAST => 0.,
            n => 10f32.powf(f32::from(n) / 200.),
        }
    }
    pub(super) fn output(&self, all: &[HardwareOutput]) -> Option<usize> {
        all.iter().position(|o| Some(&o.name) == self.path.as_ref())
    }
}

/// How one strip gets there.
struct Tap {
    /// Until it is in time with all others.
    pad: Pad,
    late: usize,
    /// It has begun with this source and level.
    live: bool,
    pre: bool,
    level: f32,
    /// Frames until the pad is filled.
    wait: usize,
    gain: f32,
}
/// What a mixer says of the path, as a block takes it on.
struct Said {
    now: Listened,
    on: Vec<bool>,
}
/// The same path while it plays. Nothing in here allocates or waits.
pub(super) struct Path {
    /// The exit that it plays into, or the master.
    pub exit: Option<usize>,
    /// The other channels of that output, which carry nothing meanwhile.
    pub rest: Vec<usize>,
    /// How much of the usual sound is left, by the frames of the tile.
    pub dry: [f32; TILE],
    taps: Vec<Tap>,
    /// What the strips have sent. Buses of live inputs stay apart from the tracks.
    sums: [[Frame; TILE]; 2],
    said: Said,
    /// As it was read last, whole, and as it is being read.
    next: [Said; 2],
    /// From this frame of the tile on all new strips are in time. The ones before them
    /// stay until then.
    hold: usize,
    /// From this one on the first of them is, and the usual sound goes.
    leaves: usize,
    /// How much of it is gone.
    share: f32,
    step: f32,
    begun: bool,
}
impl Path {
    pub fn new(exit: Option<usize>, waits: &[usize], rate: u32) -> Result<Self> {
        let frames = waits.iter().sum::<usize>() as f64;
        plugins::check_storage(frames * size_of::<Frame>() as f64)?;
        let tap = |late| Tap {
            pad: Pad::new(late),
            late,
            live: false,
            pre: false,
            level: 1.,
            wait: 0,
            gain: 0.,
        };
        let said = || Said {
            now: Listened::default(),
            on: vec![false; waits.len()],
        };
        Ok(Self {
            exit,
            rest: vec![],
            dry: [1.; TILE],
            taps: waits.iter().copied().map(tap).collect(),
            sums: [[[0.; 2]; TILE]; 2],
            said: said(),
            next: [said(), said()],
            hold: 0,
            leaves: usize::MAX,
            share: 0.,
            // As long as a fader takes.
            step: 1. / (rate / 200).max(1) as f32,
            begun: false,
        })
    }
    /// See `Player::look`.
    pub fn look(&mut self, mixer: &Mixer) {
        let [next, read] = &mut self.next;
        let whole = mixer.listened_whole(|| {
            read.now = mixer.listened();
            for (i, on) in read.on.iter_mut().enumerate() {
                *on = mixer.is_listened(i);
            }
        });
        // Else all stays as it was for this block.
        if whole {
            std::mem::swap(next, read);
        }
    }
    pub fn accept(&mut self) {
        self.said.now = self.next[0].now;
        self.said.on.copy_from_slice(&self.next[0].on);
    }
    /// Playback goes on elsewhere, and nothing from before may be heard.
    pub fn reset(&mut self) {
        for tap in &mut self.taps {
            tap.pad.reset();
            (tap.live, tap.wait, tap.gain) = (false, 0, 0.);
        }
        self.begun = false;
    }
    /// Ahead of all strips of a tile.
    pub fn begin(&mut self, count: usize) {
        for sum in &mut self.sums {
            sum[..count].fill([0.; 2]);
        }
        let on = self.said.now.on;
        if !std::mem::replace(&mut self.begun, true) {
            // There is nothing to change over from.
            self.share = f32::from(u8::from(on));
        }
        let pre = self.said.now.pre;
        let mut first = None;
        self.hold = 0;
        for (tap, _) in self.taps.iter().zip(&self.said.on).filter(|t| on && *t.1) {
            // The frame at which it begins to sound, see `wants` and `put`.
            let from = match tap.live && tap.pre == pre {
                _ if tap.gain > 0. => 0,
                true => tap.wait,
                false => tap.late,
            };
            first = Some(first.map_or(from, |n: usize| n.min(from)));
            self.hold = self.hold.max(from);
        }
        self.leaves = match on {
            false => usize::MAX,
            true if self.share == 1. => 0,
            true => first.unwrap_or(0),
        };
    }
    /// Whether this strip has anything to send, and if so whether it is ahead of the
    /// fader. A new source waits until the old one has faded.
    pub fn wants(&mut self, i: usize) -> Option<bool> {
        let (now, tap) = (self.said.now, &mut self.taps[i]);
        if tap.gain == 0. {
            if !now.on || !self.said.on[i] {
                tap.live = false;
                return None;
            }
            if !tap.live || tap.pre != now.pre {
                tap.pad.reset();
                (tap.live, tap.pre, tap.level) = (true, now.pre, now.gain);
                tap.wait = tap.late;
            }
        }
        Some(tap.pre)
    }
    pub fn put(&mut self, i: usize, bus: bool, n: usize, x: Frame) {
        let (now, tap) = (self.said.now, &mut self.taps[i]);
        let x = tap.pad.step(x);
        if tap.wait > 0 {
            tap.wait -= 1;
            return;
        }
        let stays = now.on && tap.pre == now.pre && (self.said.on[i] || n < self.hold);
        tap.gain = toward(tap.gain, stays, self.step);
        if stays {
            tap.level += (now.gain - tap.level) * (self.step * 4.).min(1.);
        }
        let gain = tap.gain * tap.level;
        let to = &mut self.sums[usize::from(bus)][n];
        *to = [to[0] + x[0] * gain, to[1] + x[1] * gain];
    }
    /// Takes the place of what is heard there otherwise.
    pub fn end(&mut self, own: &mut [Frame], buses: Option<&mut [Frame]>) {
        let mut buses = buses.unwrap_or_default().iter_mut();
        for (n, x) in own.iter_mut().enumerate() {
            self.share = toward(self.share, n >= self.leaves, self.step);
            let ([own, bus], dry) = (self.sums.each_ref().map(|s| s[n]), 1. - self.share);
            if let Some(left) = self.dry.get_mut(n) {
                *left = dry;
            }
            *x = [x[0] * dry + own[0], x[1] * dry + own[1]];
            if let Some(x) = buses.next() {
                *x = [x[0] * dry + bus[0], x[1] * dry + bus[1]];
            }
        }
    }
}
fn toward(now: f32, on: bool, step: f32) -> f32 {
    match on {
        true => (now + step).min(1.),
        false => (now - step).max(0.),
    }
}
