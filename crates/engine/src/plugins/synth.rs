//! Instruments made from oscillators and models. No recordings, original designs.
use super::{
    Act, Frame, Process,
    filter::{Section, Shape, gain, narrow, pole, settle},
    harmonic::Noise,
    motion::Rotor,
    space::Reverb,
    tools::{pulse, saw},
};
use std::f64::consts::{FRAC_PI_2, PI, TAU};

/// Back to the start of a cycle, for steps shorter than one.
#[inline]
fn wrap(phase: f64) -> f64 {
    if phase >= 1. { phase - 1. } else { phase }
}
/// Sine of a phase in cycles, up to eight either way. Off by less than 4e-6.
#[inline]
fn wave(phase: f64) -> f64 {
    let x = phase - f64::from((phase + 8.5) as i32 - 8);
    let x = if x > 0.25 {
        0.5 - x
    } else if x < -0.25 {
        -0.5 - x
    } else {
        x
    } * TAU;
    let s = x * x;
    x * (1. - s / 6. * (1. - s / 20. * (1. - s / 42. * (1. - s / 72.))))
}
fn hertz(key: f64) -> f64 {
    440. * ((key - 69.) / 12.).exp2()
}
/// Level of each side for a place between minus and plus one, unity in the middle.
fn sides(place: f64) -> [f64; 2] {
    let (right, left) = ((place + 1.) * FRAC_PI_2 / 2.).sin_cos();
    [left * 2f64.sqrt(), right * 2f64.sqrt()]
}
/// Bend and wheel of every channel.
#[derive(Default)]
struct Hands {
    bend: [f64; 16],
    wheel: [f64; 16],
}
impl Hands {
    fn take(&mut self, act: Act) {
        match act {
            Act::Bend(channel, x) => {
                let at = (f32::from(x) - 8192.) / 8191.;
                self.bend[usize::from(channel & 15)] = at.max(-1.).into();
            }
            Act::Control(channel, 1, x) => {
                self.wheel[usize::from(channel & 15)] = (f32::from(x) / 127.).into();
            }
            _ => {}
        }
    }
    fn of(&self, channel: u8) -> [f64; 2] {
        let i = usize::from(channel & 15);
        [self.bend[i], self.wheel[i]]
    }
}
/// Which voices sound which notes.
struct Desk {
    /// Note, still held, and when it began. None is free.
    slots: Vec<Option<(u32, bool, u64)>>,
    clock: u64,
}
impl Desk {
    fn new(count: usize) -> Self {
        Self {
            slots: vec![None; count],
            clock: 0,
        }
    }
    /// A free voice, or else the oldest, with released ones first.
    fn take(&mut self, id: u32) -> usize {
        self.clock += 1;
        let order = |s: &Option<(u32, bool, u64)>| s.map_or((false, 0), |s| (s.1, s.2 + 1));
        let slots = self.slots.iter().enumerate();
        let i = slots.min_by_key(|s| order(s.1)).map_or(0, |s| s.0);
        self.slots[i] = Some((id, true, self.clock));
        i
    }
    /// Voices to let go of. No number means all of them.
    fn release(&mut self, id: Option<u32>, mut each: impl FnMut(usize)) {
        for (i, slot) in self.slots.iter_mut().enumerate() {
            if let Some(slot) = slot.as_mut().filter(|s| s.1 && id.is_none_or(|n| n == s.0)) {
                slot.1 = false;
                each(i);
            }
        }
    }
    fn reset(&mut self) {
        self.slots.fill(None);
        self.clock = 0;
    }
}

/// Everything that shapes a voice.
#[derive(Clone, Copy, Default)]
struct Tone {
    /// Shares of saw, pulse and modulated sine.
    mix: [f64; 3],
    detune: f64,
    ratio: f64,
    index: f64,
    /// Cutoff in octaves above the note, and what the envelope adds.
    cutoff: f64,
    sweep: f64,
    around: f64,
    /// Attack, decay and release in seconds. Sustain is a share.
    attack: f64,
    decay: f64,
    sustain: f64,
    release: f64,
}
const fn tone(mix: [f64; 3], fm: [f64; 3], filter: [f64; 3], envelope: [f64; 4]) -> Tone {
    Tone {
        mix,
        detune: fm[0],
        ratio: fm[1],
        index: fm[2],
        cutoff: filter[0],
        sweep: filter[1],
        around: filter[2],
        attack: envelope[0],
        decay: envelope[1],
        sustain: envelope[2],
        release: envelope[3],
    }
}
/// Pad, strings, brass, lead, bass, pluck, keys, bell, organ.
const TONES: [Tone; 9] = [
    tone(
        [0.6, 0.3, 0.1],
        [9., 1., 0.3],
        [2.5, 1., 0.8],
        [0.35, 1.5, 0.8, 0.9],
    ),
    tone(
        [1., 0., 0.],
        [12., 1., 0.],
        [3.5, 0.5, 0.7],
        [0.12, 0.8, 0.9, 0.35],
    ),
    tone(
        [1., 0., 0.],
        [5., 1., 0.],
        [1., 3., 0.9],
        [0.04, 0.4, 0.8, 0.15],
    ),
    tone(
        [0.5, 0.5, 0.],
        [6., 1., 0.],
        [3.5, 1.5, 1.2],
        [0.004, 0.3, 0.8, 0.12],
    ),
    tone(
        [0.6, 0.2, 0.4],
        [3., 1., 0.2],
        [1.5, 2.5, 1.],
        [0.003, 0.35, 0.6, 0.08],
    ),
    tone(
        [0.7, 0.3, 0.],
        [5., 1., 0.],
        [1., 4., 1.1],
        [0.001, 0.35, 0., 0.3],
    ),
    tone(
        [0., 0., 1.],
        [2., 1., 1.2],
        [6., 1., 0.7],
        [0.002, 1.8, 0.1, 0.25],
    ),
    tone(
        [0., 0., 1.],
        [1., 3.5, 2.2],
        [8., 0., 0.7],
        [0.001, 2.5, 0., 1.5],
    ),
    tone(
        [0., 0., 1.],
        [0., 2., 0.6],
        [8., 0., 0.7],
        [0.005, 0.1, 1., 0.04],
    ),
];
/// Frames between updates of pitch and filter, on the clock of each voice.
const STEP: u32 = 16;
/// Two oscillators, a low pass and an envelope for both.
#[derive(Clone, Copy, Default)]
struct Voice {
    tone: Tone,
    key: f64,
    goal: f64,
    level: f64,
    place: [f64; 2],
    phase: [f64; 4],
    step: [f64; 2],
    /// Step and depth of the modulating sine.
    turn: [f64; 2],
    open: f64,
    /// Attack, decay and release per frame.
    rates: [f64; 3],
    rising: bool,
    held: bool,
    channel: u8,
    filter: Section,
    clock: u32,
}
impl Voice {
    fn sounding(&self) -> bool {
        self.held || self.open > 1e-5
    }
    fn shape(&mut self, tone: Tone, rate: f64) {
        self.tone = tone;
        // The attack aims past the top, so it ends on time.
        let times = [tone.attack / 1.5, tone.decay / 3., tone.release / 3.];
        self.rates = times.map(|t| pole(t, rate));
    }
    fn start(&mut self, key: f64, level: f64, place: f64) {
        if !self.sounding() {
            *self = Self::default();
        }
        (self.key, self.goal) = (key, key);
        (self.level, self.place) = (level, sides(place));
        (self.held, self.rising, self.clock) = (true, true, 0);
    }
    /// Pitch offset in semitones, modulation wheel and glide per update.
    fn run(&mut self, rate: f64, bend: f64, wheel: f64, glide: f64) -> [f64; 2] {
        let t = &self.tone;
        if self.clock == 0 {
            self.clock = STEP;
            self.key = self.goal + (self.key - self.goal) * glide;
            let sway = wheel * 0.5 * (TAU * self.phase[3]).sin();
            self.phase[3] = (self.phase[3] + 5.5 * f64::from(STEP) / rate).fract();
            let hz = hertz(self.key + bend + sway);
            let apart = (t.detune / 2_400.).exp2();
            self.step = [hz * apart, hz / apart].map(|hz| (hz / rate).min(0.45));
            // High notes carry fewer overtones, which would fold back.
            let step = self.step[0];
            let index = t.index * (0.25 - step * (1. + t.ratio)).max(0.) * 4. / TAU;
            self.turn = [(step * t.ratio).fract(), index];
            let hz = hz * (t.cutoff + t.sweep * self.open).exp2();
            self.filter
                .design(Shape::Low, hz.clamp(20., 18_000.), t.around, 0., rate);
        }
        self.clock -= 1;
        let (want, i) = match (self.held, self.rising) {
            (true, true) => (1.3, 0),
            (true, false) => (t.sustain, 1),
            _ => (0., 2),
        };
        self.open = want + (self.open - want) * self.rates[i];
        if self.open >= 1. {
            (self.open, self.rising) = (1., false);
        }
        let mut y = 0.;
        for (phase, step) in self.phase.iter_mut().zip(self.step) {
            *phase = wrap(*phase + step);
            if t.mix[0] > 0. {
                y += saw(*phase, step) * t.mix[0];
            }
            if t.mix[1] > 0. {
                y += pulse(*phase, step, 0.42) * t.mix[1];
            }
        }
        if t.mix[2] > 0. {
            let [turn, index] = self.turn;
            self.phase[2] = wrap(self.phase[2] + turn);
            let bent = self.phase[0] + index * self.open * wave(self.phase[2]);
            y += wave(bent) * 2. * t.mix[2];
        }
        let y = self.filter.run(0, y) * self.open * self.level * 0.18;
        self.place.map(|side| y * side)
    }
}

pub const PARTS: usize = 4;
/// Controls ahead of the parts, and controls of one part.
pub const SHARED: usize = 7;
pub const PART: usize = 7;
const VOICES: usize = 48;
#[derive(Clone, Copy, Default)]
struct Part {
    on: bool,
    tone: Tone,
    level: f64,
    place: f64,
    shift: f64,
    keys: [u8; 2],
}
/// Four layers over the keyboard, each with a sound of its own.
pub struct Layers {
    rate: f64,
    voices: Vec<Voice>,
    desk: Desk,
    parts: [Part; PARTS],
    level: f64,
    range: f64,
    hands: Hands,
    longest: f64,
}
impl Layers {
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            voices: vec![Voice::default(); VOICES],
            desk: Desk::new(VOICES),
            parts: Default::default(),
            level: 1.,
            range: 2.,
            hands: Hands::default(),
            longest: 0.,
        }
    }
}
impl Process for Layers {
    // attack, decay, release, cutoff, envelope, level, bend range,
    // then per part: on, sound, level, pan, transpose, low key, high key
    fn set(&mut self, p: &[f32]) {
        let v = |i: usize| f64::from(p[i]);
        let stretch = |i: usize| (v(i) / 25.).exp2();
        self.level = gain(v(5));
        self.range = v(6);
        self.longest = 0.;
        for (part, p) in self.parts.iter_mut().zip(p[SHARED..].as_chunks::<PART>().0) {
            let mut tone = TONES[(p[1] as usize).min(TONES.len() - 1)];
            tone.attack *= stretch(0);
            tone.decay *= stretch(1);
            tone.release *= stretch(2);
            tone.cutoff += v(3) / 25.;
            tone.sweep += v(4) / 25.;
            *part = Part {
                on: p[0] > 0.5,
                tone,
                level: gain(p[2].into()),
                place: f64::from(p[3]) / 100.,
                shift: f64::from(p[4]).round(),
                keys: [p[5] as u8, p[6] as u8],
            };
            self.longest = self.longest.max(tone.release * 4.);
        }
    }
    fn cue(&mut self, act: Act) {
        match act {
            Act::On {
                id,
                channel,
                key,
                velocity,
            } => {
                let hit = f64::from(velocity) / 127.;
                for part in self.parts.iter().filter(|p| p.on) {
                    if (part.keys[0]..=part.keys[1]).contains(&key) {
                        let at = f64::from(key) + part.shift;
                        let i = self.desk.take(id);
                        self.voices[i].start(at, part.level * hit.powf(1.5), part.place);
                        self.voices[i].shape(part.tone, self.rate);
                        self.voices[i].channel = channel;
                    }
                }
            }
            Act::Off { id, .. } => {
                let voices = &mut self.voices;
                self.desk.release(Some(id), |i| voices[i].held = false);
            }
            _ => self.hands.take(act),
        }
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        for (voice, slot) in self.voices.iter_mut().zip(&mut self.desk.slots) {
            if slot.is_none() {
                continue;
            }
            let [bend, wheel] = self.hands.of(voice.channel);
            for f in audio.iter_mut() {
                let y = voice.run(self.rate, bend * self.range, wheel, 0.);
                *f = [0, 1].map(|ch| narrow(f64::from(f[ch]) + y[ch] * self.level));
                if !voice.sounding() {
                    *slot = None;
                    *voice = Voice::default();
                    break;
                }
            }
        }
        0.
    }
    fn hush(&mut self) {
        let voices = &mut self.voices;
        self.desk.release(None, |i| voices[i].held = false);
        self.hands = Hands::default();
    }
    fn reset(&mut self) {
        self.voices.fill(Voice::default());
        self.desk.reset();
        self.hands = Hands::default();
    }
    fn tail(&self) -> f64 {
        self.longest
    }
}

const STACKED: usize = 16;
/// One voice that follows the latest key.
pub struct Solo {
    rate: f64,
    voice: Voice,
    tone: Tone,
    /// Held notes in the order they came, with their channels, keys and levels.
    held: [(u32, u8, u8, u8); STACKED],
    count: usize,
    level: f64,
    glide: f64,
    range: f64,
    hands: Hands,
}
impl Solo {
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            voice: Voice::default(),
            tone: Tone::default(),
            held: [(0, 0, 0, 0); STACKED],
            count: 0,
            level: 1.,
            glide: 0.,
            range: 2.,
            hands: Hands::default(),
        }
    }
    fn follow(&mut self, fresh: bool) {
        let Some(&(_, channel, key, velocity)) = self.held[..self.count].last() else {
            self.voice.held = false;
            return;
        };
        let from = self.voice.key;
        let slides = self.voice.sounding() && self.glide > 0.;
        if fresh {
            let hit = f64::from(velocity) / 127.;
            self.voice.start(key.into(), hit, 0.);
            self.voice.shape(self.tone, self.rate);
        }
        self.voice.channel = channel;
        self.voice.goal = key.into();
        self.voice.key = if slides { from } else { key.into() };
    }
}
impl Process for Solo {
    // saw, pulse, sine %, detune cents, cutoff octaves, resonance, sweep, attack ms, decay ms,
    // sustain %, release ms, glide ms, level, bend range
    fn set(&mut self, p: &[f32]) {
        let v = |i: usize| f64::from(p[i]);
        self.tone = tone(
            [v(0) / 100., v(1) / 100., v(2) / 100.],
            [v(3), 1., 0.],
            [v(4), v(6), 0.6 + v(5) / 100. * 9.],
            [v(7) / 1000., v(8) / 1000., v(9) / 100., v(10) / 1000.],
        );
        self.voice.shape(self.tone, self.rate);
        self.glide = if p[11] <= 0. {
            0.
        } else {
            pole(v(11) / 3000., self.rate / f64::from(STEP))
        };
        self.level = gain(v(12));
        self.range = v(13);
    }
    fn cue(&mut self, act: Act) {
        match act {
            Act::On {
                id,
                channel,
                key,
                velocity,
            } => {
                if self.count == STACKED {
                    self.held.rotate_left(1);
                    self.count -= 1;
                }
                self.held[self.count] = (id, channel, key, velocity);
                self.count += 1;
                self.follow(true);
            }
            Act::Off { id, .. } => {
                let held = &mut self.held[..self.count];
                if let Some(i) = held.iter().position(|h| h.0 == id) {
                    held[i..].rotate_left(1);
                    self.count -= 1;
                    self.follow(false);
                }
            }
            _ => self.hands.take(act),
        }
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        for f in audio {
            if !self.voice.sounding() {
                break;
            }
            let [bend, wheel] = self.hands.of(self.voice.channel);
            let bend = bend * self.range;
            let y = self.voice.run(self.rate, bend, wheel, self.glide);
            *f = [0, 1].map(|ch| narrow(f64::from(f[ch]) + y[ch] * 2. * self.level));
        }
        0.
    }
    fn hush(&mut self) {
        (self.count, self.voice.held) = (0, false);
        self.hands = Hands::default();
    }
    fn reset(&mut self) {
        self.voice = Voice::default();
        self.count = 0;
        self.hands = Hands::default();
    }
    fn tail(&self) -> f64 {
        self.tone.release * 4.
    }
}

const STRINGS: usize = 32;
const PARTIALS: usize = 16;
/// A string as a row of overtones that turn and fade by themselves.
#[derive(Clone, Copy)]
struct Strung {
    /// Sine and cosine of each overtone, scaled by its level.
    now: [[f64; 2]; PARTIALS],
    turn: [[f64; 2]; PARTIALS],
    count: usize,
    fall: f64,
    /// Rises over a few milliseconds, as the hammer leaves.
    lift: f64,
    thump: f64,
    held: bool,
    place: [f64; 2],
    key: u8,
}
impl Strung {
    const REST: Self = Self {
        now: [[0.; 2]; PARTIALS],
        turn: [[0.; 2]; PARTIALS],
        count: 0,
        fall: 1.,
        lift: 0.,
        thump: 0.,
        held: false,
        place: [0.; 2],
        key: 0,
    };
}
/// Struck strings with stiff overtones, a hammer and a room.
pub struct Grand {
    rate: f64,
    strings: Vec<Strung>,
    desk: Desk,
    level: f64,
    bright: f64,
    dynamics: f64,
    length: f64,
    release: f64,
    damp: f64,
    noise: Noise,
    room: Reverb,
    wet: bool,
}
impl Grand {
    const SEED: Noise = Noise::new(0x4cf5_ad43);
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            strings: vec![Strung::REST; STRINGS],
            desk: Desk::new(STRINGS),
            level: 1.,
            bright: 0.,
            dynamics: 1.,
            length: 1.,
            release: 0.,
            damp: 1.,
            noise: Self::SEED,
            room: Reverb::new(rate),
            wet: false,
        }
    }
    fn strike(&self, key: u8, velocity: u8) -> Strung {
        let mut s = Strung::REST;
        let hz = hertz(key.into());
        let hit = f64::from(velocity) / 127.;
        // Without dynamics every key sounds as if struck firmly.
        let hit = 0.8 + (hit - 0.8) * self.dynamics;
        let height = (f64::from(key) - 60.) / 12.;
        let stiff = 0.000_3 * height.exp2();
        let seconds = 9. * (-height * 0.75).exp2() * self.length;
        let soft = 0.55 - 0.4 * hit - 0.15 * self.bright;
        let mut sum = 0.;
        for k in 0..PARTIALS {
            let n = k as f64 + 1.;
            let hz = hz * n * (1. + stiff * n * n).sqrt();
            if hz > (self.rate * 0.45).min(16_000.) {
                break;
            }
            // The hammer meets the string an eighth of the way along.
            let struck = (PI * n / 8.2).sin().abs();
            let level = struck / n.sqrt() * (-soft * k as f64).exp();
            sum += level * level;
            let fall = pole(seconds / 6.9 / (1. + 0.35 * k as f64), self.rate);
            let (sin, cos) = (TAU * hz / self.rate).sin_cos();
            s.now[k] = [0., level];
            s.turn[k] = [sin * fall, cos * fall];
            s.count = k + 1;
        }
        let scale = hit.powf(1.6) * 0.35 / sum.sqrt().max(1e-9);
        for now in &mut s.now {
            now[1] *= scale;
        }
        s.thump = hit * hit * 0.02;
        s.held = true;
        s.key = key;
        s.place = sides((height * 0.12).clamp(-0.5, 0.5));
        s
    }
}
impl Process for Grand {
    // level, brightness, dynamics %, length %, release ms, room %, room size
    fn set(&mut self, p: &[f32]) {
        let v = |i: usize| f64::from(p[i]);
        self.level = gain(v(0));
        self.bright = v(1) / 100.;
        self.dynamics = v(2) / 100.;
        self.length = v(3) / 100.;
        self.release = v(4) / 1000.;
        self.damp = pole(v(4) / 6900., self.rate);
        self.wet = p[5] > 0.;
        let seconds = [0.7, 1.4, 2.6][(p[6] as usize).min(2)];
        self.room
            .set(&[0., p[5] / 2., 0., p[6], 80., seconds, 12., 7_000., 20_000.]);
    }
    fn cue(&mut self, act: Act) {
        match act {
            Act::On {
                id, key, velocity, ..
            } => {
                let i = self.desk.take(id);
                self.strings[i] = self.strike(key, velocity);
            }
            Act::Off { id, .. } => {
                let strings = &mut self.strings;
                self.desk.release(Some(id), |i| strings[i].held = false);
            }
            _ => {}
        }
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        let (rise, dull) = (1. / (0.002 * self.rate), pole(0.006, self.rate));
        for f in audio.iter_mut() {
            let noise = self.noise.next();
            let mut out = [0.; 2];
            for (s, slot) in self.strings.iter_mut().zip(&mut self.desk.slots) {
                if slot.is_none() {
                    continue;
                }
                s.lift = (s.lift + rise).min(1.);
                // The shortest strings have no dampers.
                if !s.held && s.key < 90 {
                    s.fall *= self.damp;
                }
                let (mut y, mut left) = (0., 0f64);
                for (now, turn) in s.now[..s.count].iter_mut().zip(&s.turn) {
                    let [sin, cos] = *now;
                    *now = [sin * turn[1] + cos * turn[0], cos * turn[1] - sin * turn[0]];
                    y += now[0];
                    left += now[0].abs() + now[1].abs();
                }
                s.thump *= dull;
                let y = (y * s.lift + noise * s.thump) * s.fall;
                out[0] += y * s.place[0];
                out[1] += y * s.place[1];
                if (left + s.thump) * s.fall < 1e-6 {
                    *slot = None;
                }
            }
            *f = [0, 1].map(|ch| narrow(f64::from(f[ch]) + out[ch] * self.level));
        }
        if self.wet {
            self.room.run(audio, None);
        }
        0.
    }
    fn hush(&mut self) {
        let strings = &mut self.strings;
        self.desk.release(None, |i| strings[i].held = false);
    }
    fn reset(&mut self) {
        self.desk.reset();
        self.room.reset();
        self.noise = Self::SEED;
    }
    fn tail(&self) -> f64 {
        // The longest strings without dampers, or the dampers of the others,
        // take this long for sixty decibels.
        let own = (2.5 * self.length).max(self.release) * 1.5;
        own + if self.wet { self.room.tail() } else { 0. }
    }
}

pub const PADS: usize = 16;
/// Controls of one pad.
pub const PAD: usize = 5;
/// Key of the first pad.
pub const FIRST: u8 = 36;
/// Tone Hz, its first pitch, seconds of the drop, tone level, tone seconds, noise level, noise
/// seconds, noise edge Hz, metal level.
const DRUMS: [[f64; 9]; 14] = [
    [48., 5., 0.03, 1., 0.35, 0.15, 0.006, 1_500., 0.], // Kick
    [185., 1.6, 0.02, 0.5, 0.12, 0.6, 0.18, 1_200., 0.], // Snare
    [900., 1., 0.01, 0., 0.01, 0.9, 0.22, 900., 0.],    // Clap
    [1_700., 1., 0.01, 0.6, 0.02, 0.3, 0.015, 2_000., 0.], // Rim
    [400., 1., 0.01, 0., 0.01, 0.25, 0.05, 7_000., 0.35], // Closed hat
    [400., 1., 0.01, 0., 0.01, 0.25, 0.35, 7_000., 0.35], // Open hat
    [85., 1.8, 0.05, 0.9, 0.4, 0.08, 0.02, 1_000., 0.], // Low tom
    [125., 1.8, 0.05, 0.9, 0.33, 0.08, 0.02, 1_000., 0.], // Middle tom
    [180., 1.8, 0.04, 0.9, 0.27, 0.08, 0.02, 1_000., 0.], // High tom
    [400., 1., 0.01, 0., 0.01, 0.45, 1.4, 4_000., 0.25], // Crash
    [520., 1., 0.01, 0.08, 0.5, 0.12, 0.8, 6_000., 0.3], // Ride
    [560., 1., 0.01, 0.35, 0.18, 0., 0.01, 400., 0.45], // Cowbell
    [400., 1., 0.01, 0., 0.01, 0.4, 0.06, 5_000., 0.],  // Shaker
    [330., 1.2, 0.02, 0.8, 0.14, 0.1, 0.01, 1_500., 0.], // Conga
];
/// Ratios of the square waves behind metal.
const METAL: [f64; 6] = [1., 1.342, 1.2312, 1.6532, 1.9523, 2.1523];
#[derive(Clone, Copy, Default)]
struct Pad {
    sound: usize,
    level: f64,
    pitch: f64,
    length: f64,
    place: [f64; 2],
    hit: f64,
    age: f64,
    phase: f64,
    metal: [f64; 6],
    /// Drop, tone and noise envelopes with their speeds.
    now: [f64; 3],
    fall: [f64; 3],
    edge: Section,
}
/// Sixteen drums without recordings. Every pad plays one hit at a time.
pub struct Kit {
    live: Option<super::beats::Live>,
    rate: f64,
    pads: [Pad; PADS],
    level: f64,
    noise: Noise,
}
impl Kit {
    fn strike(&mut self, i: usize, velocity: u8) {
        // The first choice is an empty pad.
        let Some(drum) = self.pads[i].sound.checked_sub(1).map(|s| DRUMS[s]) else {
            return;
        };
        let pad = &mut self.pads[i];
        pad.hit = (f64::from(velocity) / 127.).powf(1.5);
        (pad.age, pad.phase, pad.metal) = (0., 0., [0.; 6]);
        pad.now = [1.; 3];
        let length = pad.length;
        pad.fall = [drum[2] / 3., drum[4] * length / 5., drum[6] * length / 5.]
            .map(|t| pole(t, self.rate));
        pad.edge.reset();
        pad.edge.design(Shape::High, drum[7], 0.8, 0., self.rate);
        // A closed hat ends an open one.
        if pad.sound == 5 {
            for pad in self.pads.iter_mut().filter(|p| p.sound == 6) {
                pad.fall = [pole(0.005, self.rate); 3];
            }
        }
    }

    const SEED: Noise = Noise::new(0x1b87_3593);
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            live: None,
            pads: Default::default(),
            level: 1.,
            noise: Self::SEED,
        }
    }
}
impl Process for Kit {
    // level, then per pad: sound, level, tuning, length %, pan
    fn set(&mut self, p: &[f32]) {
        self.level = gain(p[0].into());
        for (pad, p) in self.pads.iter_mut().zip(p[1..].as_chunks::<PAD>().0) {
            pad.sound = (p[0] as usize).min(DRUMS.len());
            pad.level = gain(p[1].into());
            pad.pitch = (f64::from(p[2]) / 12.).exp2();
            pad.length = f64::from(p[3]) / 100.;
            pad.place = sides(f64::from(p[4]) / 100.);
        }
    }
    fn cue(&mut self, act: Act) {
        let Act::On { key, velocity, .. } = act else {
            return;
        };
        let Some(i) = key
            .checked_sub(FIRST)
            .map(usize::from)
            .filter(|&i| i < PADS)
        else {
            return;
        };
        self.strike(i, velocity);
    }
    fn sequence(&mut self, s: &super::Sequence) {
        self.live = Some(super::beats::Live::new(s));
    }
    fn pace(&mut self, place: Option<&super::tempo::Place>) {
        if let (Some(live), Some(place)) = (&mut self.live, place) {
            live.tempo = place.on.tempo;
        }
    }
    fn live(&mut self, act: Act) {
        if let Some(live) = &mut self.live {
            match act {
                Act::On { id, key, .. } => live.play(id, key),
                Act::Off { id, .. } => live.stop(id),
                _ => {}
            }
        }
        self.cue(act);
    }
    fn release_live(&mut self) {
        if let Some(live) = &mut self.live {
            live.clear();
        }
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        for f in audio {
            if let Some(hits) = self.live.as_mut().and_then(|live| live.tick(self.rate)) {
                for (pad, velocity) in hits.into_iter().enumerate() {
                    if velocity > 0 {
                        self.strike(pad, velocity);
                    }
                }
            }
            let noise = self.noise.next();
            let mut out = [0.; 2];
            for pad in &mut self.pads {
                if pad.hit == 0. || pad.sound == 0 {
                    continue;
                }
                let drum = DRUMS[pad.sound - 1];
                let hz = drum[0] * pad.pitch * (1. + (drum[1] - 1.) * pad.now[0]);
                pad.phase = (pad.phase + hz / self.rate).fract();
                let mut rough = noise * drum[5];
                if drum[8] > 0. {
                    for (phase, ratio) in pad.metal.iter_mut().zip(METAL) {
                        let step = (drum[0] * pad.pitch * ratio / self.rate).min(0.4);
                        *phase = (*phase + step).fract();
                        rough += pulse(*phase, step, 0.5) * drum[8] / 3.;
                    }
                }
                // Several hands do not meet at once.
                let hands = if pad.sound == 3 && pad.age < 0.03 {
                    1. - (pad.age * 100.).fract()
                } else {
                    1.
                };
                pad.age += 1. / self.rate;
                let y = (TAU * pad.phase).sin() * drum[3] * pad.now[1]
                    + pad.edge.run(0, rough) * pad.now[2] * hands;
                for (now, fall) in pad.now.iter_mut().zip(pad.fall) {
                    *now = settle(*now * fall);
                }
                let y = y * pad.hit * pad.level * 0.7;
                out[0] += y * pad.place[0];
                out[1] += y * pad.place[1];
                if pad.now[1].max(pad.now[2]) < 1e-5 {
                    pad.hit = 0.;
                }
            }
            *f = [0, 1].map(|ch| narrow(f64::from(f[ch]) + out[ch] * self.level));
        }
        0.
    }
    fn sustains(&self) -> bool {
        // A hit is over once it has sounded.
        false
    }
    fn reset(&mut self) {
        self.release_live();
        for pad in &mut self.pads {
            pad.hit = 0.;
        }
        self.noise = Self::SEED;
    }
    fn tail(&self) -> f64 {
        let used = self.pads.iter().filter(|p| p.sound > 0);
        let last = used.map(|p| DRUMS[p.sound - 1][4].max(DRUMS[p.sound - 1][6]) * p.length * 2.4);
        last.fold(0., f64::max)
    }
}

const WHEELS: usize = 91;
/// Key of the lowest wheel.
const LOWEST: i32 = 24;
/// Semitones each drawbar lies above the key.
const BARS: [i32; 9] = [-12, 7, 0, 12, 19, 24, 28, 31, 36];
const KEYS: usize = 32;
/// Wheels, drawbars, percussion and a turning speaker.
pub struct Organ {
    rate: f64,
    step: [f64; WHEELS],
    phase: [f64; WHEELS],
    now: [f64; WHEELS],
    want: [f64; WHEELS],
    ping: [f64; WHEELS],
    held: [Option<(u32, u8)>; KEYS],
    bars: [f64; 9],
    struck: Option<usize>,
    strength: f64,
    ring: f64,
    fade: f64,
    speed: f64,
    level: f64,
    speaker: Rotor,
    turning: bool,
    /// Keys changed since the wheels were set.
    loose: bool,
}
impl Organ {
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            step: std::array::from_fn(|i| hertz(f64::from(LOWEST + i as i32)) / rate),
            phase: [0.; WHEELS],
            now: [0.; WHEELS],
            want: [0.; WHEELS],
            ping: [0.; WHEELS],
            held: [None; KEYS],
            bars: [0.; 9],
            struck: None,
            strength: 0.,
            ring: 0.,
            fade: 0.,
            speed: 0.,
            level: 1.,
            speaker: Rotor::new(rate),
            turning: true,
            loose: false,
        }
    }
    /// Wheels repeat an octave at both ends of the row.
    fn wheel(key: u8, bar: i32) -> usize {
        let mut at = i32::from(key) + bar - LOWEST;
        while at < 0 {
            at += 12;
        }
        while at >= WHEELS as i32 {
            at -= 12;
        }
        at as usize
    }
    fn wire(&mut self) {
        self.want = [0.; WHEELS];
        for (_, key) in self.held.into_iter().flatten() {
            for (bar, level) in BARS.into_iter().zip(self.bars) {
                self.want[Self::wheel(key, bar)] += level;
            }
        }
    }
}
impl Process for Organ {
    // nine drawbars, percussion, its level, decay, harmonic, click %, speaker on, speed, drive,
    // balance, spread, level
    fn set(&mut self, p: &[f32]) {
        for (bar, p) in self.bars.iter_mut().zip(p) {
            // Each step of a drawbar is about three decibels.
            *bar = if *p <= 0. {
                0.
            } else {
                gain(f64::from(p - 8.) * 3.) * 0.09
            };
        }
        self.struck = (p[9] > 0.5).then_some(if p[12] > 0.5 { 4 } else { 3 });
        self.strength = f64::from(p[10]) / 100. * 0.2;
        self.fade = pole([1., 0.35][usize::from(p[11] > 0.5)] / 3., self.rate);
        // A slow contact hides the click of the keys.
        self.speed = pole(0.004 * (1. - f64::from(p[13]) / 100.) + 0.000_05, self.rate);
        self.turning = p[14] > 0.5;
        self.speaker
            .set(&[p[15], 0.8, 6.8, 1.2, p[18], p[17], p[16], 100.]);
        self.level = gain(p[19].into());
        self.wire();
    }
    fn cue(&mut self, act: Act) {
        match act {
            Act::On { id, key, .. } => {
                // Only the first key of a phrase is struck.
                if self.held.iter().all(Option::is_none) {
                    (self.ring, self.ping) = (1., [0.; WHEELS]);
                }
                if let Some(bar) = self.struck {
                    self.ping[Self::wheel(key, BARS[bar])] = self.strength;
                }
                if let Some(free) = self.held.iter_mut().find(|h| h.is_none()) {
                    *free = Some((id, key));
                }
            }
            Act::Off { id, .. } => {
                for held in &mut self.held {
                    if held.is_some_and(|h| h.0 == id) {
                        *held = None;
                    }
                }
            }
            _ => return,
        }
        // Many keys at one moment set the wheels once.
        self.loose = true;
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        if std::mem::take(&mut self.loose) {
            self.wire();
        }
        let release = if self.held.iter().any(Option::is_some) {
            1.
        } else {
            pole(0.01, self.rate)
        };
        for f in audio.iter_mut() {
            let mut y = 0.;
            self.ring = settle(self.ring * self.fade * release);
            for i in 0..WHEELS {
                let step = self.step[i];
                self.phase[i] = wrap(self.phase[i] + step);
                let now = self.want[i] + (self.now[i] - self.want[i]) * self.speed;
                self.now[i] = if now < 1e-9 { 0. } else { now };
                let level = self.now[i] + self.ping[i] * self.ring;
                if level > 0. && step < 0.45 {
                    y += wave(self.phase[i]) * level;
                }
            }
            *f = f.map(|x| narrow(f64::from(x) + y * self.level));
        }
        if self.turning {
            self.speaker.run(audio, None);
        }
        0.
    }
    fn hush(&mut self) {
        self.held = [None; KEYS];
        self.wire();
    }
    fn reset(&mut self) {
        self.hush();
        (self.phase, self.now) = ([0.; WHEELS], [0.; WHEELS]);
        self.ring = 0.;
        self.speaker.reset();
    }
    fn tail(&self) -> f64 {
        0.1 + self.speaker.tail()
    }
}
