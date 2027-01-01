//! Notes and controllers on their way to a plug-in. A block takes so many along, and what has
//! no room goes ahead of all others with the next one. Nothing here takes memory while it
//! plays, and no note is left without its end.
use super::{Unit, wire::BLOCK};
use brotools_engine::plugins::Act;
use std::collections::VecDeque;

/// The most that go with one block.
pub const STRIKES: usize = 64;
/// The most notes that are held, as in the engine.
const NOTES: usize = 512;
/// So many can wait for a block. Of these notes only begin while there is room for the ends
/// of all.
const WAITS: usize = 4096;
/// The most that one block can bring to a plug-in, as when all ends at once.
pub const ROOM: usize = 4 * NOTES + SET + STRIKES;
/// Everything else that is known of a plug-in to be told again: controllers, pressure of keys,
/// of channels, programs and bends of sixteen channels.
const SET: usize = 16 * (128 + 128 + 3);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum What {
    /// With a number that pairs it with its end, and how hard it is struck, up to one.
    On,
    /// How fast it is let go.
    Off,
    /// Between minus and plus one.
    Bend,
    /// The number of the controller is in place of the key. Values go up to 127 here.
    Control,
    /// Pressure of one key.
    Touch,
    /// Of all keys of the channel.
    Press,
    Program,
    /// All notes end, and controllers go back to where they rest.
    #[default]
    Hush,
    /// Ahead and behind all that stands right now, as some of it may not have come. Notes that
    /// are not in between have ended.
    Again,
    Done,
}
/// One of them, and the sample of the block that it is for.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Strike {
    pub at: u8,
    pub what: What,
    pub channel: u8,
    pub key: u8,
    pub value: f32,
    pub id: u32,
}
impl Strike {
    pub const BYTES: usize = 12;
    pub(crate) fn write(&self, all: &mut Vec<u8>) {
        all.extend([self.at, self.what as u8, self.channel, self.key]);
        all.extend(self.value.to_le_bytes());
        all.extend(self.id.to_le_bytes());
    }
    /// None if it makes no sense.
    pub(crate) fn read(own: &[u8; Self::BYTES]) -> Option<Self> {
        use What::*;
        let all = [
            On, Off, Bend, Control, Touch, Press, Program, Hush, Again, Done,
        ];
        let [at, what, channel, key, a, b, c, d, e, f, g, h] = *own;
        let value = f32::from_le_bytes([a, b, c, d]);
        let good = usize::from(at) < BLOCK && channel < 16 && key < 128;
        let good = good && (-1. ..=127.).contains(&value);
        Some(Self {
            at,
            what: *all.get(usize::from(what)).filter(|_| good)?,
            channel,
            key,
            value,
            id: u32::from_le_bytes([e, f, g, h]),
        })
    }
    fn of(act: Act, at: usize) -> Option<Self> {
        let own = |what, channel: u8, key: u8, value| Self {
            at: at as u8,
            what,
            channel: channel & 15,
            key: key & 127,
            value,
            id: 0,
        };
        let whole = |x: u8| f32::from(x & 127);
        Some(match act {
            Act::On {
                id,
                channel,
                key,
                velocity,
            } => Self {
                id,
                ..own(What::On, channel, key, whole(velocity) / 127.)
            },
            Act::Off { id, release } => Self {
                id,
                ..own(What::Off, 0, 0, whole(release) / 127.)
            },
            Act::Bend(channel, x) => own(What::Bend, channel, 0, x.clamp(-1., 1.)),
            Act::Wheel(channel, x) => own(What::Control, channel, 1, (x * 127.).clamp(0., 127.)),
            Act::Control(channel, n, x) => own(What::Control, channel, n, whole(x)),
            Act::Press(channel, Some(key), x) => own(What::Touch, channel, key, whole(x)),
            Act::Press(channel, None, x) => own(What::Press, channel, 0, whole(x)),
            Act::Program(channel, x) => own(What::Program, channel, x, 0.),
            Act::Beat { .. } => return None,
        })
    }
    /// The same as MIDI, and how many bytes that has.
    pub fn midi(&self) -> Option<([u8; 3], usize)> {
        let whole = |x: f32| x.round().clamp(0., 127.) as u8;
        let (kind, key) = (|n: u8| n << 4 | self.channel & 15, self.key & 127);
        Some(match self.what {
            // Struck with zero is an end.
            What::On => ([kind(9), key, whole(self.value * 127.).max(1)], 3),
            What::Off => ([kind(8), key, whole(self.value * 127.)], 3),
            What::Bend => {
                let all = (f64::from(self.value) * 8192. + 8192.).round();
                let all = all.clamp(0., 16_383.) as u16;
                ([kind(14), (all & 127) as u8, (all >> 7) as u8], 3)
            }
            What::Control => ([kind(11), key, whole(self.value)], 3),
            What::Touch => ([kind(10), key, whole(self.value)], 3),
            What::Press => ([kind(13), whole(self.value), 0], 2),
            What::Program => ([kind(12), key, 0], 2),
            What::Hush | What::Again | What::Done => return None,
        })
    }
    /// Whether this one takes the place of the other.
    fn replaces(&self, old: &Self) -> bool {
        let one = self.what == What::Program || self.key == old.key;
        (self.what, self.channel) == (old.what, old.channel) && one
    }
}
/// Those of one block, in order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Strikes {
    all: [Strike; STRIKES],
    count: u8,
}
impl Default for Strikes {
    fn default() -> Self {
        Self {
            all: [Strike::default(); STRIKES],
            count: 0,
        }
    }
}
impl Strikes {
    pub fn all(&self) -> &[Strike] {
        &self.all[..self.count.into()]
    }
    pub fn add(&mut self, own: Strike) -> bool {
        let place = self.all.get_mut(usize::from(self.count));
        let fits = place.map(|p| *p = own).is_some();
        self.count += u8::from(fits);
        fits
    }
    pub fn clear(&mut self) {
        self.count = 0;
    }
}

/// The side of Bro Tools.
pub(crate) struct Player {
    /// What waits for the next block.
    waits: VecDeque<Strike>,
    /// Notes that have begun and not ended.
    held: Vec<Strike>,
    /// Where all else stands.
    set: Vec<Strike>,
}
impl Default for Player {
    fn default() -> Self {
        Self {
            waits: VecDeque::with_capacity(WAITS + NOTES + SET),
            held: Vec::with_capacity(NOTES),
            set: Vec::with_capacity(SET),
        }
    }
}
impl Player {
    pub fn cue(&mut self, act: Act, at: usize, to: &mut Strikes) {
        let Some(own) = Strike::of(act, at) else {
            return;
        };
        match own.what {
            What::On => {
                let room = WAITS - 2 * NOTES > self.waits.len();
                if !room || self.held.len() == NOTES {
                    return;
                }
                self.held.push(own);
            }
            What::Off => {
                let Some(n) = self.held.iter().position(|h| h.id == own.id) else {
                    return;
                };
                let on = self.held.swap_remove(n);
                let (channel, key) = (on.channel, on.key);
                return self.send(
                    Strike {
                        channel,
                        key,
                        ..own
                    },
                    to,
                );
            }
            // An order and no place, so it is only heard once.
            What::Control if own.key >= 120 => {}
            _ => match self.set.iter().position(|s| own.replaces(s)) {
                Some(n) => self.set[n] = own,
                None if self.set.len() < SET => self.set.push(own),
                None => {}
            },
        }
        self.send(own, to);
    }
    fn send(&mut self, own: Strike, to: &mut Strikes) {
        if !self.waits.is_empty() || !to.add(own) {
            self.wait(own);
        }
    }
    /// The ends of notes always have room, as only so many can begin.
    fn wait(&mut self, own: Strike) {
        let ends = matches!(own.what, What::Off | What::Hush);
        // What is told again can come on top of that.
        let most = self.waits.capacity() - if ends { 0 } else { NOTES };
        if self.waits.len() < most {
            self.waits.push_back(Strike { at: 0, ..own });
        } else if ends {
            // Rather all of them end than one is forgotten.
            self.hush_now();
        }
    }
    fn hush_now(&mut self) {
        self.waits.clear();
        self.held.clear();
        self.set.clear();
        self.waits.push_back(Strike::default());
    }
    /// All notes end at this sample.
    pub fn hush(&mut self, at: usize, to: &mut Strikes) {
        self.hush_now();
        let own = Strike {
            at: at as u8,
            ..Strike::default()
        };
        if to.add(own) {
            self.waits.clear();
        }
    }
    /// A block begins, with those that wait.
    pub fn begin(&mut self, to: &mut Strikes) {
        while let Some(own) = self.waits.front()
            && to.add(*own)
        {
            self.waits.pop_front();
        }
    }
    /// Nothing waits for a later block.
    pub fn is_through(&self) -> bool {
        self.waits.is_empty()
    }
    /// The block is on its way, or goes nowhere. Then the next one tells all anew.
    pub fn end(&mut self, to: &mut Strikes, taken: bool) {
        if !taken {
            self.again();
        }
        to.clear();
    }
    /// The plug-in may hold anything by now, or nothing.
    pub fn again(&mut self) {
        let mark = |what| Strike {
            what,
            ..Strike::default()
        };
        self.waits.clear();
        self.waits.push_back(mark(What::Again));
        let all = self.set.iter().chain(&self.held);
        self.waits.extend(all.map(|s| Strike { at: 0, ..*s }));
        self.waits.push_back(mark(What::Done));
    }
    /// Playback jumped, for which the plug-in lets go of all by itself.
    pub fn reset(&mut self, to: &mut Strikes) {
        self.waits.clear();
        self.held.clear();
        self.set.clear();
        to.clear();
    }
}

/// The side of the plug-in: which notes sound there.
pub(crate) struct Voices {
    /// Without a place in a block. `at` says whether it is still to be told again.
    held: Vec<Strike>,
    /// Let go, but held by the pedal, for one that does not know that by itself.
    rings: Vec<Strike>,
    down: [bool; 16],
    /// Controllers, bends and pressure that are not where they rest.
    moved: Vec<Strike>,
}
impl Voices {
    pub fn new() -> Self {
        Self {
            held: Vec::with_capacity(2 * NOTES),
            rings: Vec::with_capacity(2 * NOTES),
            down: [false; 16],
            moved: Vec::with_capacity(SET),
        }
    }
    pub fn take(&mut self, all: &Strikes, unit: &mut dyn Unit) {
        for own in all.all() {
            self.one(*own, unit);
        }
    }
    fn one(&mut self, own: Strike, unit: &mut dyn Unit) {
        let pedal = unit.knows_pedal();
        let at = usize::from(own.channel & 15);
        match own.what {
            What::Hush => return self.hush(own.at, unit),
            What::Again => return self.held.iter_mut().for_each(|h| h.at = 1),
            What::Done => {
                while let Some(n) = self.held.iter().position(|h| h.at == 1) {
                    let on = self.held.swap_remove(n);
                    unit.strike(&Strike {
                        at: own.at,
                        what: What::Off,
                        value: 0.5,
                        ..on
                    });
                }
                return;
            }
            What::On => {
                if let Some(there) = self.held.iter_mut().find(|h| h.id == own.id) {
                    there.at = 0;
                    return;
                }
                if self.held.len() == self.held.capacity() {
                    return;
                }
                // A key that still rings is struck anew.
                self.end_rings(
                    own.at,
                    |r| (r.channel, r.key) == (own.channel, own.key),
                    unit,
                );
                self.held.push(Strike { at: 0, ..own });
            }
            What::Off => {
                let Some(n) = self.held.iter().position(|h| h.id == own.id) else {
                    return;
                };
                let on = self.held.swap_remove(n);
                let end = Strike {
                    channel: on.channel,
                    key: on.key,
                    ..own
                };
                if self.down[usize::from(on.channel)]
                    && !pedal
                    && self.rings.len() < self.rings.capacity()
                {
                    self.rings.push(end);
                } else {
                    unit.strike(&end);
                }
                return;
            }
            What::Control if own.key == 64 && !pedal => {
                self.down[at] = own.value >= 64.;
                if !self.down[at] {
                    self.end_rings(own.at, |r| r.channel == own.channel, unit);
                }
                return;
            }
            What::Control | What::Bend | What::Press | What::Touch => {
                let rests = own.value == 0.;
                match self.moved.iter().position(|m| own.replaces(m)) {
                    Some(n) if rests => _ = self.moved.swap_remove(n),
                    None if !rests && goes_back(&own) && self.moved.len() < SET => {
                        self.moved.push(own);
                    }
                    _ => {}
                }
            }
            What::Program => {}
        }
        unit.strike(&own);
    }
    fn end_rings(&mut self, at: u8, which: impl Fn(&Strike) -> bool, unit: &mut dyn Unit) {
        self.rings.retain(|r| {
            let ends = which(r);
            if ends {
                unit.strike(&Strike { at, ..*r });
            }
            !ends
        });
    }
    /// All notes end at this sample, and what has moved goes back.
    pub fn hush(&mut self, at: u8, unit: &mut dyn Unit) {
        self.down = [false; 16];
        self.end_rings(at, |_| true, unit);
        for own in self.held.drain(..) {
            unit.strike(&Strike {
                at,
                what: What::Off,
                value: 0.5,
                ..own
            });
        }
        for own in self.moved.drain(..) {
            unit.strike(&Strike {
                at,
                value: 0.,
                ..own
            });
        }
    }
}
/// Volume and the like stay where they are, and only what a hand holds goes back.
fn goes_back(own: &Strike) -> bool {
    own.what != What::Control || matches!(own.key, 1 | 2 | 64..=69)
}
