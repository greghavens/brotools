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
    processed_release: Option<u8>,
}
/// Where a keyboard has put a wheel, or whatever else goes back once it is let go.
#[derive(Clone, Copy, PartialEq)]
struct Wheel {
    port: u16,
    /// The channel, and which one.
    of: (u8, u16),
    at: u16,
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
    /// Sustain pedals that are down, by keyboard and channel, and how far.
    pedals: Vec<(u16, u8, u8)>,
    /// The last place of each wheel, in the order they were moved.
    wheels: Vec<Wheel>,
    /// Notes that sound or are held.
    count: u32,
    next: u32,
    own: Option<Own>,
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
            work: 0,
            cut: 0,
        }
    }
    /// Takes one message of a channel. `to` is the instrument of the track, or with `true`
    /// all plug-ins of others there. Those get the pedal and all else as it comes.
    pub fn play(
        &mut self,
        port: u16,
        [status, key, value]: [u8; 3],
        now: u64,
        scales: &[(u64, u16)],
        mut to: impl FnMut(bool, Act),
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
                let release = if status >> 4 == 8 { value } else { RELEASE };
                self.raise(i, release, &mut to);
            }
            11 => match key {
                64 if value >= 64 => {
                    self.pedals.retain(|p| (p.0, p.1) != (port, channel));
                    if self.pedals.len() < TOGETHER {
                        self.pedals.push((port, channel, value));
                    }
                    to(true, Act::Control(channel, 64, value));
                }
                64 => self.lift(port, channel, value, &mut to),
                // All sound off, and all notes off. A change of mode is one too. They are
                // passed on as the ends of these keys, or others would be cut as well.
                120 | 123..=127 => {
                    let own = |k: &Key| (k.port, k.channel) == (port, channel);
                    while let Some(i) = self.keys.iter().position(|k| own(k) && !k.up) {
                        self.raise(i, RELEASE, &mut to);
                    }
                    if key == 120 && !self.keys.iter().any(|k| k.channel == channel && !own(k)) {
                        self.end_if(own, &mut to);
                        to(true, Act::Control(channel, 120, value));
                    } else if key == 120 && self.keys.iter().any(own) {
                        // What the pedal holds only ends with that.
                        self.end_if(|k| k.channel == channel && k.up, &mut to);
                        let last = self.pedals.iter().rfind(|p| p.1 == channel);
                        let last = last.map_or(0, |p| p.2);
                        to(true, Act::Control(channel, 64, 0));
                        to(true, Act::Control(channel, 64, last));
                    }
                }
                121 => {
                    self.lift(port, channel, 0, &mut to);
                    self.give_back(port, channel, &mut to);
                }
                _ => {
                    let act = Act::Control(channel, key, value);
                    self.wheel(port, act, &mut to);
                }
            },
            10 => to(true, Act::Press(channel, Some(key), value)),
            12 => to(true, Act::Program(channel, key)),
            13 => self.wheel(port, Act::Press(channel, None, key), &mut to),
            14 => {
                let at = u16::from(value) * 128 + u16::from(key);
                self.wheel(port, Act::Bend(channel, at), &mut to);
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
        mut to: impl FnMut(bool, Act),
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
            let on = Act::On {
                id,
                channel: note.channel,
                key: note.key,
                velocity: note.velocity,
            };
            to(false, on);
            to(true, on);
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
            processed_release: None,
        });
    }
    /// Where the wheel is: where it was put last, by whichever keyboard.
    fn wheel_now(&self, of: (u8, u16)) -> u16 {
        let last = self.wheels.iter().rfind(|w| w.of == of);
        let rest = Act::moved(of, 0).rest().and_then(|a| a.moves());
        last.map_or(rest.map_or(0, |r| r.1), |w| w.at)
    }
    fn wheel(&mut self, port: u16, act: Act, to: &mut impl FnMut(bool, Act)) {
        let Some((of, at)) = act.moves().filter(|_| act.rest().is_some()) else {
            // It stays where it is.
            return to(true, act);
        };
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
        turned(act, to);
    }
    /// The wheels of this keyboard no longer count, as in a take. Those of
    /// another do again.
    fn give_back(&mut self, port: u16, channel: u8, to: &mut impl FnMut(bool, Act)) {
        let own = |w: &Wheel| w.port == port && w.of.0 == channel;
        while let Some(i) = self.wheels.iter().position(own) {
            let of = self.wheels[i].of;
            let was = self.wheel_now(of);
            self.wheels.remove(i);
            let now = self.wheel_now(of);
            if now != was {
                turned(Act::moved(of, now), to);
            }
        }
    }
    fn pedal(&self, channel: u8) -> bool {
        self.pedals.iter().any(|p| p.1 == channel)
    }
    /// One keyboard lets go of its pedal. Another may still hold its own.
    fn lift(&mut self, port: u16, channel: u8, value: u8, to: &mut impl FnMut(bool, Act)) {
        self.pedals.retain(|p| (p.0, p.1) != (port, channel));
        if !self.pedal(channel) {
            self.end_if(|k| k.up && k.channel == channel, to);
            to(true, Act::Control(channel, 64, value));
        }
    }
    /// A key goes up. The pedal may hold its notes.
    fn raise(&mut self, i: usize, release: u8, to: &mut impl FnMut(bool, Act)) {
        let key = self.keys[i];
        let processed = self.touch.release(key.key, release, key.first as usize);
        self.keys[i].processed_release = processed;
        let release = processed.unwrap_or(release);
        for n in 0..key.notes {
            let id = key.first.wrapping_add(n);
            to(true, Act::Off { id, release });
        }
        self.keys[i].up = true;
        if !self.pedal(key.channel) {
            self.keys.remove(i);
            self.end(key, release, to);
        }
    }
    /// What others get of that they have had as the key went up.
    fn end(&mut self, key: Key, release: u8, to: &mut impl FnMut(bool, Act)) {
        self.count -= key.notes;
        self.work += key.notes as usize;
        for n in 0..key.notes {
            let id = key.first.wrapping_add(n);
            if let Some(own) = &mut self.own {
                own.end(id);
            }
            to(false, Act::Off { id, release });
        }
    }
    fn end_if(&mut self, which: impl Fn(&Key) -> bool, to: &mut impl FnMut(bool, Act)) {
        let mut i = 0;
        while let Some(key) = self.keys.get(i).copied() {
            if which(&key) {
                self.keys.remove(i);
                self.end(key, key.processed_release.unwrap_or(RELEASE), to);
            } else {
                i += 1;
            }
        }
    }
    /// A keyboard has gone, and with it all that it holds.
    pub fn leave(&mut self, port: u16, mut to: impl FnMut(bool, Act)) {
        while let Some(i) = self.keys.iter().position(|k| k.port == port && !k.up) {
            self.raise(i, RELEASE, &mut to);
        }
        while let Some(&(_, channel, _)) = self.pedals.iter().find(|p| p.0 == port) {
            self.lift(port, channel, 0, &mut to);
        }
        for channel in 0..16 {
            self.give_back(port, channel, &mut to);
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
/// Ours know the bend and the modulation wheel.
fn turned(act: Act, to: &mut impl FnMut(bool, Act)) {
    if matches!(act, Act::Bend(..) | Act::Control(_, 1, _)) {
        to(false, act);
    }
    to(true, act);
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
        let (size, mut now) = (hand.wheels.capacity(), [[8192u16, 0]; 16]);
        let mut to = |_, act| match act {
            Act::Bend(c, x) => now[usize::from(c)][0] = x,
            Act::Control(c, 1, x) => now[usize::from(c)][1] = x.into(),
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
        assert_eq!(now, [[8192, 0]; 16]);
    }
    /// Whatever is played, nothing grows, and every note that began has an end.
    #[test]
    fn no_memory_is_taken_and_no_note_is_left() {
        for (apply, attack, release) in [(0., 42, 17), (1., 100, 42), (2., 42, 42)] {
            let mut effect = Insert::new("velocitycontrol");
            effect.params.extend([
                ("apply".into(), apply),
                ("mode".into(), 1.),
                ("set".into(), 42.),
            ]);
            let mut hand = Hand::new(0, &track(vec![effect]), 48_000, &mut Instrument::default());
            let mut seen = Vec::new();
            for bytes in [
                [0xb0, 64, 127],
                [0x90, 60, 100],
                [0x80, 60, 17],
                [0xb0, 64, 0],
            ] {
                hand.play(1, bytes, 0, &[], |other, act| match act {
                    Act::On { velocity, .. } if other => seen.push(velocity),
                    Act::Off { release, .. } => seen.push(release),
                    _ => {}
                });
            }
            assert_eq!(
                seen,
                [attack, release, if apply == 0. { RELEASE } else { release }]
            );
        }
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
                hand.play(
                    n / 128 + 9,
                    [0x90, (n % 128) as u8, 100],
                    0,
                    &[],
                    |others, act| {
                        if let (false, Act::On { id, .. }) = (others, act) {
                            assert!(sounding.insert(id));
                        }
                    },
                );
                assert!(sounding.len() <= TOGETHER);
            }
            assert!(hand.count as usize > TOGETHER - 32);
            assert_eq!(size(&hand), before);
            for port in 9..41 {
                hand.leave(port, |others, act| {
                    if let (false, Act::Off { id, .. }) = (others, act) {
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
                let act = |others, act| match (others, act) {
                    (false, Act::On { id, .. }) => assert!(sounding.insert(id)),
                    (false, Act::Off { id, .. }) => assert!(sounding.remove(&id)),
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
                hand.leave(port, |others, act| {
                    if let (false, Act::Off { id, .. }) = (others, act) {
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
