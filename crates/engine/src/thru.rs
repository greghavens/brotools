//! Notes that are heard as they are played, beside anything on the timeline.
//! Whatever is lost on the way, no note is left behind: `hush` ends them all.
use super::*;
use midi::{Instrument, Note, Voice};
use plugins::{Act, Insert, RELEASE, TOGETHER, Touch};

/// A key that was struck, and the notes the effects made of it.
#[derive(Clone, Copy)]
struct Key {
    port: u16,
    channel: u8,
    key: u8,
    /// The first of its notes. The others count up from there.
    first: u32,
    notes: u32,
    /// Let go, but held by the pedal.
    up: bool,
}
/// Where a keyboard has put a wheel of one channel.
#[derive(Clone, Copy, PartialEq)]
struct Wheel {
    port: u16,
    /// The channel, and whether it bends the pitch.
    of: (u8, bool),
    at: f32,
}
/// A note of the built-in sound.
struct Ring {
    id: u32,
    voice: Voice,
    at: u64,
}
/// The built-in sound of a track without an instrument of its own.
struct Own {
    /// What each key sounds like at full level.
    keys: Vec<Voice>,
    rings: Vec<Ring>,
}
/// What is played on one track. Nothing here allocates after `new`.
pub(super) struct Hand {
    pub track: usize,
    /// The waves that its voices are made of. They stay together, whichever
    /// strips play them.
    pub waves: Arc<Instrument>,
    touch: Touch,
    keys: Vec<Key>,
    /// Sustain pedals that are down, by keyboard and channel.
    pedals: Vec<(u16, u8)>,
    /// The last place of each wheel, in the order they were moved.
    wheels: Vec<Wheel>,
    /// Notes that sound or are held.
    count: u32,
    next: u32,
    own: Option<Own>,
    /// The instrument is one of somebody else, which gets the pedal and all else as it comes.
    whole: bool,
    /// Notes begun, ended and gone through by effects, ever.
    pub work: usize,
    /// See `Cuts`.
    pub cut: u64,
}
impl Hand {
    pub fn new(track: usize, t: &Track, rate: u32, instrument: &mut Instrument) -> Self {
        let patch = t.midi.as_ref().map(|m| m.patch);
        let built_in = patch.filter(|_| !t.inserts.iter().any(Insert::plays));
        let own = built_in.map(|patch| Own {
            keys: (0..128)
                .map(|key| {
                    let note = Note {
                        on: 0,
                        off: None,
                        channel: 0,
                        key,
                        velocity: 127,
                        start: 0,
                        stop: OPEN,
                    };
                    instrument.voice(&note, rate, patch)
                })
                .collect(),
            rings: Vec::with_capacity(TOGETHER),
        });
        Self {
            track,
            waves: Default::default(),
            touch: Touch::new(&t.inserts),
            keys: Vec::with_capacity(TOGETHER),
            pedals: Vec::with_capacity(TOGETHER),
            wheels: Vec::with_capacity(TOGETHER),
            count: 0,
            next: 0,
            own,
            whole: (t.inserts.iter().find(|i| i.plays())).is_some_and(|i| i.foreign.is_some()),
            work: 0,
            cut: 0,
        }
    }
    /// Takes one message of a channel. `to` is the instrument of the track.
    pub fn play(
        &mut self,
        port: u16,
        [status, key, value]: [u8; 3],
        now: u64,
        scales: &[(u64, u16)],
        mut to: impl FnMut(Act),
    ) {
        let channel = status & 15;
        match status >> 4 {
            9 if value > 0 => self.strike(port, channel, [key, value], now, scales, to),
            8 | 9 => {
                let same =
                    |k: &Key| (k.port, k.channel, k.key, k.up) == (port, channel, key, false);
                // The oldest strike ends first, as on the timeline.
                let Some(i) = self.keys.iter().position(same) else {
                    return;
                };
                if self.pedal(channel) && !self.whole {
                    self.keys[i].up = true;
                } else {
                    let key = self.keys.remove(i);
                    let release = if status >> 4 == 8 { value } else { RELEASE };
                    self.end(key, release, &mut to);
                }
            }
            11 => match key {
                1 => self.wheel(port, (channel, false), f32::from(value) / 127., &mut to),
                64 if value >= 64 => {
                    let down = (port, channel);
                    if !self.pedals.contains(&down) && self.pedals.len() < TOGETHER {
                        self.pedals.push(down);
                    }
                    if self.whole {
                        to(Act::Control(channel, 64, value));
                    }
                }
                64 => {
                    self.lift(port, channel, &mut to);
                    if self.whole && value > 0 && !self.pedal(channel) {
                        to(Act::Control(channel, 64, value));
                    }
                }
                // All sound off, and all notes off. A change of mode is one too.
                120 | 123..=127 => {
                    let held = key != 120 && self.pedal(channel) && !self.whole;
                    for k in &mut self.keys {
                        k.up |= held && (k.port, k.channel) == (port, channel);
                    }
                    if !held {
                        self.end_if(|k| (k.port, k.channel) == (port, channel), &mut to);
                    }
                    if self.whole && key == 120 {
                        to(Act::Control(channel, 120, 0));
                    }
                }
                121 => {
                    self.lift(port, channel, &mut to);
                    self.give_back(port, channel, &mut to);
                    if self.whole {
                        to(Act::Control(channel, 121, 0));
                    }
                }
                _ if self.whole => to(Act::Control(channel, key, value)),
                _ => {}
            },
            10 if self.whole => to(Act::Press(channel, Some(key), value)),
            12 if self.whole => to(Act::Program(channel, key)),
            13 if self.whole => to(Act::Press(channel, None, key)),
            14 => {
                let at = i32::from(value) * 128 + i32::from(key) - 8192;
                let at = (at as f32 / 8191.).max(-1.);
                self.wheel(port, (channel, true), at, &mut to);
            }
            _ => {}
        }
    }
    fn strike(
        &mut self,
        port: u16,
        channel: u8,
        [key, velocity]: [u8; 2],
        now: u64,
        scales: &[(u64, u16)],
        mut to: impl FnMut(Act),
    ) {
        let note = Note {
            on: 0,
            off: None,
            channel,
            key,
            velocity,
            start: now,
            stop: OPEN,
        };
        self.touch.strike(note, scales);
        self.work += self.touch.work;
        let notes = &self.touch.notes;
        let many = notes.len() as u32;
        // More than sound together on the timeline are not begun, so none of
        // those that sound loses its end.
        if self.keys.len() == TOGETHER || self.count + many > TOGETHER as u32 {
            return;
        }
        let first = self.next;
        for (n, note) in notes.iter().enumerate() {
            let id = first.wrapping_add(n as u32);
            if let Some(own) = &mut self.own {
                own.strike(id, note);
            }
            // An effect can go by them beside that.
            to(Act::On {
                id,
                channel: note.channel,
                key: note.key,
                velocity: note.velocity,
            });
        }
        self.next = first.wrapping_add(many);
        self.count += many;
        self.keys.push(Key {
            port,
            channel,
            key,
            first,
            notes: many,
            up: false,
        });
    }
    /// Where the wheel is: where it was put last, by whichever keyboard.
    fn wheel_now(&self, of: (u8, bool)) -> f32 {
        let last = self.wheels.iter().rfind(|w| w.of == of);
        last.map_or(0., |w| w.at)
    }
    fn wheel(&mut self, port: u16, of: (u8, bool), at: f32, to: &mut impl FnMut(Act)) {
        self.wheels.retain(|w| (w.port, w.of) != (port, of));
        if self.wheels.len() == TOGETHER {
            // There are fewer wheels than places, so one of them has two.
            let old = (0..TOGETHER).find(|&i| {
                let later = &self.wheels[i + 1..];
                later.iter().any(|w| w.of == self.wheels[i].of)
            });
            self.wheels.remove(old.unwrap_or(0));
        }
        self.wheels.push(Wheel { port, of, at });
        to(turned(of, at));
    }
    /// The wheels of this keyboard no longer count, as in a take. Those of
    /// another do again.
    fn give_back(&mut self, port: u16, channel: u8, to: &mut impl FnMut(Act)) {
        for of in [(channel, true), (channel, false)] {
            let was = self.wheel_now(of);
            self.wheels.retain(|w| (w.port, w.of) != (port, of));
            let now = self.wheel_now(of);
            if now != was {
                to(turned(of, now));
            }
        }
    }
    fn pedal(&self, channel: u8) -> bool {
        self.pedals.iter().any(|p| p.1 == channel)
    }
    /// One keyboard lets go of its pedal. Another may still hold its own.
    fn lift(&mut self, port: u16, channel: u8, to: &mut impl FnMut(Act)) {
        self.pedals.retain(|p| *p != (port, channel));
        if !self.pedal(channel) {
            self.end_if(|k| k.up && k.channel == channel, to);
            if self.whole {
                to(Act::Control(channel, 64, 0));
            }
        }
    }
    fn end(&mut self, key: Key, release: u8, to: &mut impl FnMut(Act)) {
        self.count -= key.notes;
        self.work += key.notes as usize;
        for n in 0..key.notes {
            let id = key.first.wrapping_add(n);
            if let Some(own) = &mut self.own {
                own.end(id);
            }
            to(Act::Off { id, release });
        }
    }
    fn end_if(&mut self, which: impl Fn(&Key) -> bool, to: &mut impl FnMut(Act)) {
        let mut i = 0;
        while let Some(key) = self.keys.get(i).copied() {
            if which(&key) {
                self.keys.remove(i);
                self.end(key, RELEASE, to);
            } else {
                i += 1;
            }
        }
    }
    /// A keyboard has gone, and with it all that it holds.
    pub fn leave(&mut self, port: u16, mut to: impl FnMut(Act)) {
        self.end_if(|k| k.port == port, &mut to);
        while let Some(&(_, channel)) = self.pedals.iter().find(|p| p.0 == port) {
            self.lift(port, channel, &mut to);
        }
        for channel in 0..16 {
            self.give_back(port, channel, &mut to);
            if self.whole {
                to(Act::Press(channel, None, 0));
            }
        }
    }
    /// Lets go of everything. The instrument has to be told as well.
    pub fn hush(&mut self) {
        self.keys.clear();
        self.pedals.clear();
        self.wheels.clear();
        self.count = 0;
        if let Some(own) = &mut self.own {
            own.rings.iter_mut().for_each(Ring::release);
        }
    }
    /// Adds the built-in sound.
    pub fn mix(&mut self, out: &mut [Frame]) {
        let Some(own) = &mut self.own else { return };
        for ring in &mut own.rings {
            let left = ring.voice.duration - ring.at;
            let count = out.len().min(usize::try_from(left).unwrap_or(usize::MAX));
            let (trim, curve) = (
                automation::Trim::fixed([1.; 2]),
                automation::Curve::new(&[], 0),
            );
            self.waves
                .mix(&ring.voice, ring.at, trim, curve, &mut out[..count]);
            ring.at += count as u64;
        }
        own.rings.retain(|r| r.at < r.voice.duration);
    }
}
/// Nobody holds a key this long, and nothing overflows on the way there.
const OPEN: u64 = u64::MAX / 4;
fn turned((channel, bends): (u8, bool), at: f32) -> Act {
    match bends {
        true => Act::Bend(channel, at),
        false => Act::Wheel(channel, at),
    }
}
impl Own {
    fn strike(&mut self, id: u32, note: &Note) {
        // Those that were let go still ring for a moment.
        if self.rings.len() == TOGETHER {
            let Some(old) = self.rings.iter().position(|r| r.voice.duration != OPEN) else {
                return;
            };
            self.rings.remove(old);
        }
        let mut voice = self.keys[usize::from(note.key & 127)];
        voice.level *= f32::from(note.velocity) / 127.;
        self.rings.push(Ring { id, voice, at: 0 });
    }
    fn end(&mut self, id: u32) {
        let held = |r: &&mut Ring| r.id == id && r.voice.duration == OPEN;
        if let Some(ring) = self.rings.iter_mut().find(held) {
            ring.release();
        }
    }
}
impl Ring {
    fn release(&mut self) {
        let end = self.at + self.voice.release;
        self.voice.duration = self.voice.duration.min(end);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(inserts: Vec<Insert>) -> Track {
        Track {
            midi: Some(midi::MidiTrack::empty(480, "Keys")),
            inserts,
            ..Track::auxiliary("Keys".into())
        }
    }
    const NOTE: Note = Note {
        on: 0,
        off: None,
        channel: 0,
        key: 60,
        velocity: 100,
        start: 0,
        stop: OPEN,
    };
    /// More keyboards than there is room for, and still each wheel goes back.
    #[test]
    fn wheels_go_back_once_every_keyboard_has_gone() {
        let mut hand = Hand::new(0, &track(vec![]), 48_000, &mut Instrument::default());
        let (size, mut now) = (hand.wheels.capacity(), [[0f32; 2]; 16]);
        let mut to = |act| match act {
            Act::Bend(c, x) => now[usize::from(c)][0] = x,
            Act::Wheel(c, x) => now[usize::from(c)][1] = x,
            _ => {}
        };
        // The first is the only one on its channel, and counts to the end.
        hand.play(700, [0xef, 0, 100], 0, &[], &mut to);
        for port in 0..700 {
            let channel = (port % 15) as u8;
            hand.play(port, [0xe0 | channel, 0, 100], 0, &[], &mut to);
            hand.play(port, [0xb0 | channel, 1, 100], 0, &[], &mut to);
        }
        assert_eq!(hand.wheels.len(), TOGETHER);
        for port in 0..=700 {
            hand.leave(port, &mut to);
        }
        assert!(hand.wheels.is_empty() && hand.wheels.capacity() == size);
        assert_eq!(now, [[0.; 2]; 16]);
    }
    /// Whatever is played, nothing grows, and every note that began has an end.
    #[test]
    fn no_memory_is_taken_and_no_note_is_left() {
        let mut stack = Insert::new("notestack");
        for p in plugins::spec("notestack").unwrap().params {
            if ["note_2", "note_3"].contains(&p.id) {
                stack.set(p, 1.);
            }
        }
        for (many, inserts) in [(1, vec![]), (3, vec![stack, Insert::new("layers")])] {
            let mut hand = Hand::new(0, &track(inserts), 48_000, &mut Instrument::default());
            let size = |h: &Hand| {
                let own = h.own.as_ref().map(|o| o.rings.capacity());
                let held = [h.keys.capacity(), h.pedals.capacity(), h.wheels.capacity()];
                (held, h.touch.size(), own)
            };
            let before = size(&hand);
            let mut sounding = std::collections::BTreeSet::new();
            assert_eq!(hand.touch.strike(NOTE, &[]).len(), many);
            // Far more keys at once than can sound, on many keyboards.
            for n in 0..4000u16 {
                hand.play(n / 128 + 9, [0x90, (n % 128) as u8, 100], 0, &[], |act| {
                    if let Act::On { id, .. } = act {
                        assert!(sounding.insert(id));
                    }
                });
                assert!(sounding.len() <= TOGETHER);
            }
            assert!(hand.count as usize > TOGETHER - 32);
            assert_eq!(size(&hand), before);
            for port in 9..41 {
                hand.leave(port, |act| {
                    if let Act::Off { id, .. } = act {
                        assert!(sounding.remove(&id));
                    }
                });
            }
            assert!(sounding.is_empty() && hand.count == 0);
            let mut x = 1u32;
            for _ in 0..200_000 {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let [a, b, c, d] = x.to_be_bytes();
                let status = [0x90, 0x90, 0x90, 0x80, 0xb0, 0xe0][usize::from(a % 6)] | (b & 1);
                let key = if status >> 4 == 11 {
                    [64, 64, 64, 64, 1, 123, 121, 120][usize::from(c % 8)]
                } else {
                    c & 127
                };
                let act = |act| match act {
                    Act::On { id, .. } => assert!(sounding.insert(id)),
                    Act::Off { id, .. } => assert!(sounding.remove(&id)),
                    _ => {}
                };
                if a == 255 {
                    hand.leave(u16::from(b & 3), act);
                } else {
                    let port = u16::from(b >> 1 & 3);
                    hand.play(port, [status, key, d & 127], 0, &[], act);
                }
                assert!(hand.keys.len() <= TOGETHER && sounding.len() <= TOGETHER);
            }
            assert_eq!(size(&hand), before);
            for port in 0..4 {
                hand.leave(port, |act| {
                    if let Act::Off { id, .. } = act {
                        assert!(sounding.remove(&id));
                    }
                });
            }
            assert!(sounding.is_empty() && hand.keys.is_empty() && hand.count == 0);
            let held = |r: &Ring| r.voice.duration == OPEN;
            assert!(!hand.own.is_some_and(|o| o.rings.iter().any(held)));
        }
    }
}
