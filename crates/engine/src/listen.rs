//! Soloed tracks on a path of their own: after the fader (AFL) or before it (PFL).
use super::{
    Frame, HardwareOutput, Result,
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
    /// Frames until that is filled.
    wait: usize,
    gain: f32,
}
/// The same path while it plays. Nothing in here allocates or waits.
pub(super) struct Path {
    /// The exit that it plays into, or the master.
    pub exit: Option<usize>,
    taps: Vec<Tap>,
    /// What the strips have sent. Buses of live inputs stay apart from the tracks.
    sums: [[Frame; TILE]; 2],
    now: Listened,
    level: f32,
    /// How much of the usual sound is gone.
    share: f32,
    step: f32,
    begun: bool,
}
impl Path {
    pub fn new(exit: Option<usize>, late: &[usize], latency: usize, rate: u32) -> Result<Self> {
        let waits = late.iter().map(|l| latency.saturating_sub(*l));
        let frames = waits.clone().sum::<usize>() as f64;
        plugins::check_storage(frames * size_of::<Frame>() as f64)?;
        let tap = |late| Tap {
            pad: Pad::new(late),
            late,
            wait: 0,
            gain: 0.,
        };
        Ok(Self {
            exit,
            taps: waits.map(tap).collect(),
            sums: [[[0.; 2]; TILE]; 2],
            now: Listened::default(),
            level: 1.,
            share: 0.,
            // As long as a fader takes.
            step: 1. / (rate / 200).max(1) as f32,
            begun: false,
        })
    }
    /// Ahead of all strips of a tile.
    pub fn begin(&mut self, now: Listened, count: usize) {
        for sum in &mut self.sums {
            sum[..count].fill([0.; 2]);
        }
        if !self.begun {
            // A player that begins with it has nothing to change over from.
            self.begun = true;
            (self.share, self.level) = (f32::from(u8::from(now.on)), now.gain);
        }
        // What fades out goes on in the way it came.
        let pre = if now.on { now.pre } else { self.now.pre };
        self.now = Listened { pre, ..now };
    }
    /// Whether this strip has anything to send, and if so whether it is ahead of the
    /// fader.
    pub fn wants(&mut self, i: usize, on: bool) -> Option<bool> {
        let (on, tap) = (on && self.now.on, &mut self.taps[i]);
        if on && tap.gain == 0. && tap.wait == 0 {
            tap.pad.reset();
            tap.wait = tap.late + 1;
        }
        if !on && tap.gain == 0. {
            tap.wait = 0;
            return None;
        }
        Some(self.now.pre)
    }
    pub fn put(&mut self, i: usize, on: bool, bus: bool, n: usize, x: Frame) {
        let tap = &mut self.taps[i];
        let x = tap.pad.step(x);
        if tap.wait > 0 {
            tap.wait -= 1;
            if tap.wait > 0 {
                return;
            }
        }
        tap.gain = toward(tap.gain, on && self.now.on, self.step);
        let to = &mut self.sums[usize::from(bus)][n];
        *to = [to[0] + x[0] * tap.gain, to[1] + x[1] * tap.gain];
    }
    /// Takes the place of what is heard there otherwise.
    pub fn end(&mut self, own: &mut [Frame], buses: Option<&mut [Frame]>) {
        if self.share == 0. && !self.now.on && self.taps.iter().all(|t| t.gain == 0.) {
            return;
        }
        let mut buses = buses.unwrap_or_default().iter_mut();
        for (n, x) in own.iter_mut().enumerate() {
            self.share = toward(self.share, self.now.on, self.step);
            self.level += (self.now.gain - self.level) * self.step.min(1.) * 4.;
            let [own, bus] = [0, 1].map(|s| self.sums[s][n].map(|x| x * self.level));
            let dry = 1. - self.share;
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
