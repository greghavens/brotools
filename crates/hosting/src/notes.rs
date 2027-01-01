//! Notes and controllers on their way to a plug-in. A block takes so many along, and what has
//! no room goes with the next one. What ends sound waits for nothing but what it ends. Nothing
//! here takes memory while it plays. Both sides know by `Channels` what has been played.
use super::{Unit, wire::BLOCK};
use brotools_engine::plugins::{
    Act, BEND, Channels, Key, MIDDLE, PRESSURE, RELEASE, SET, TOGETHER,
};
use std::collections::VecDeque;

/// The most that go with one block, and the most of them that do not end sound.
pub const STRIKES: usize = 128;
const PLAIN: usize = 112;
/// All that can be told of a plug-in at once, with both ends and the sounds of each channel.
const WHOLE: usize = 2 + 2 * TOGETHER + SET + 16 * 5;
/// So many can wait for a block, and of these so many notes only as long as there is room for
/// all else.
const WAITS: usize = 2 * WHOLE;
const BEGIN: usize = WAITS - 2 * TOGETHER;
/// The most that one block can bring to a plug-in, as when all of it changes at once.
pub const ROOM: usize = 2 * WHOLE + STRIKES;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum What {
    /// With a number that pairs it with its end, and how hard it is struck.
    On,
    /// How fast it is let go.
    Off,
    /// All 14 bits of it.
    Bend,
    /// The number of the controller is in place of the key.
    Control,
    /// Pressure of one key.
    Touch,
    /// Of all keys of the channel.
    Press,
    Program,
    /// All notes end, and controllers go back to where they rest.
    #[default]
    Hush,
    /// Ahead and behind all that stands right now. Whatever else the plug-in has is over.
    Again,
    Done,
}
/// One of them, and the sample of the block that it is for. Values are those of MIDI.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Strike {
    pub at: u8,
    pub what: What,
    pub channel: u8,
    pub key: u8,
    pub value: u16,
    pub id: u32,
}
impl Strike {
    pub const BYTES: usize = 10;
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
        let [at, what, channel, key, a, b, c, d, e, f] = *own;
        let what = *all.get(usize::from(what))?;
        let value = u16::from_le_bytes([a, b]);
        let most = if what == Bend { 1 << 14 } else { 1 << 7 };
        let good = usize::from(at) < BLOCK && channel < 16 && key < 128 && value < most;
        good.then(|| Self {
            at,
            what,
            channel,
            key,
            value,
            id: u32::from_le_bytes([c, d, e, f]),
        })
    }
    fn mark(what: What, at: u8) -> Self {
        Self {
            at,
            what,
            ..Self::default()
        }
    }
    /// The end of this note.
    fn off(key: &Key, release: u8, at: u8) -> Self {
        Self {
            at,
            what: What::Off,
            channel: key.channel,
            key: key.key,
            value: (release & 127).into(),
            id: key.id,
        }
    }
    /// None for the end of a note that is not among these.
    fn of(act: Act, at: u8, keys: &[Key]) -> Option<Self> {
        let own = |what, channel: u8, key: u8, value: u16| Self {
            at,
            what,
            channel: channel & 15,
            key: key & 127,
            value,
            id: 0,
        };
        let whole = |x: u8| u16::from(x & 127);
        Some(match act {
            Act::On {
                id,
                channel,
                key,
                velocity,
            } => Self {
                id,
                ..own(What::On, channel, key, whole(velocity))
            },
            Act::Off { id, release } => Self::off(keys.iter().find(|k| k.id == id)?, release, at),
            Act::Bend(channel, x) => own(What::Bend, channel, 0, x & 0x3fff),
            Act::Control(channel, n, x) => own(What::Control, channel, n, whole(x)),
            Act::Press(channel, Some(key), x) => own(What::Touch, channel, key, whole(x)),
            Act::Press(channel, None, x) => own(What::Press, channel, 0, whole(x)),
            Act::Program(channel, x) => own(What::Program, channel, x, 0),
            Act::Beat { .. } => return None,
        })
    }
    fn act(&self) -> Option<Act> {
        let (id, channel, key, value) = (self.id, self.channel, self.key, self.value as u8);
        Some(match self.what {
            What::On => Act::On {
                id,
                channel,
                key,
                velocity: value,
            },
            What::Off => Act::Off { id, release: value },
            What::Bend => Act::Bend(channel, self.value),
            What::Control => Act::Control(channel, key, value),
            What::Touch => Act::Press(channel, Some(key), value),
            What::Press => Act::Press(channel, None, value),
            What::Program => Act::Program(channel, key),
            What::Hush | What::Again | What::Done => return None,
        })
    }
    /// The value from zero to one.
    pub fn part(&self) -> f32 {
        f32::from(self.value) / 127.
    }
    /// The bend from minus one to one.
    pub fn bend(&self) -> f32 {
        (f32::from(self.value) - f32::from(MIDDLE)) / f32::from(MIDDLE)
    }
    /// The number of what this moves, with those of `Act::moves`.
    pub fn number(&self) -> Option<u16> {
        match self.what {
            What::Control => Some(self.key.into()),
            What::Press => Some(PRESSURE),
            What::Bend => Some(BEND),
            _ => None,
        }
    }
    /// The same as MIDI, and how many bytes that has.
    pub fn midi(&self) -> Option<([u8; 3], usize)> {
        let (kind, key) = (|n: u8| n << 4 | self.channel & 15, self.key & 127);
        let value = self.value as u8 & 127;
        Some(match self.what {
            // Struck with zero is an end.
            What::On => ([kind(9), key, value.max(1)], 3),
            What::Off => ([kind(8), key, value], 3),
            What::Bend => ([kind(14), value, (self.value >> 7) as u8 & 127], 3),
            What::Control => ([kind(11), key, value], 3),
            What::Touch => ([kind(10), key, value], 3),
            What::Press => ([kind(13), value, 0], 2),
            What::Program => ([kind(12), key, 0], 2),
            What::Hush | What::Again | What::Done => return None,
        })
    }
    fn is_pedal(&self) -> bool {
        self.what == What::Control && self.key == 64
    }
    /// Whether notes end with it, which must never wait for anything else.
    fn ends(&self) -> bool {
        match self.what {
            What::Off | What::Hush => true,
            What::Control => self.key >= 120 || self.key == 64 && self.value < 64,
            _ => false,
        }
    }
    /// Whether that one, which waits, has to come ahead of this one, which ends notes.
    fn follows(&self, other: &Self) -> bool {
        let strikes = match self.what {
            What::Off => other.what == What::On && other.id == self.id,
            _ if self.key >= 120 => true,
            _ => other.what == What::On,
        };
        other.channel == self.channel && (strikes || other.is_pedal())
            || matches!(other.what, What::Hush)
    }
    /// Whether the other one, which waits, does not matter any more with this one.
    fn replaces(&self, other: &Self) -> bool {
        let own = |s: &Self| Some((s.act()?.moves()?.0, s.value < 64));
        // The numbered parameters only mean something in their order.
        let plain = self
            .number()
            .is_none_or(|n| !matches!(n, 6 | 38 | 96..=101));
        plain
            && match (own(self), own(other)) {
                (Some(a), Some(b)) if self.is_pedal() => a == b,
                (Some(a), Some(b)) => a.0 == b.0,
                _ => false,
            }
    }
    /// The bank counts with the next program.
    fn sounds(&self) -> bool {
        self.what == What::Program || self.what == What::Control && matches!(self.key, 0 | 32)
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
    /// Keeps room for the ends of notes.
    fn admit(&mut self, own: Strike) -> bool {
        (own.ends() || usize::from(self.count) < PLAIN) && self.add(own)
    }
    pub fn clear(&mut self) {
        self.count = 0;
    }
}

/// The side of Bro Tools.
pub(crate) struct Player {
    /// What waits for the next block.
    waits: VecDeque<Strike>,
    /// What the plug-in is to have once it has all of that.
    now: Channels,
    /// The block from which on it has been told all. One that began later knows nothing.
    told: u64,
    /// The block that is being filled.
    number: u64,
}
impl Default for Player {
    fn default() -> Self {
        Self {
            waits: VecDeque::with_capacity(WAITS),
            now: Channels::full(),
            told: 0,
            number: 0,
        }
    }
}
impl Player {
    pub fn cue(&mut self, act: Act, at: usize, to: &mut Strikes) {
        let many = || self.now.keys.len() == TOGETHER || self.waits.len() >= BEGIN;
        let gone = |id| self.now.down(id).is_none();
        if matches!(act, Act::On { .. } if many()) || matches!(act, Act::Off { id, .. } if gone(id))
        {
            return;
        }
        if let Some(own) = Strike::of(act, at as u8, &self.now.keys) {
            self.now.take(act, |_| {});
            self.send(own, to);
        }
    }
    fn send(&mut self, own: Strike, to: &mut Strikes) {
        // An end counts at once for all that sounds already, whatever else waits.
        let free =
            self.waits.is_empty() || own.ends() && !self.waits.iter().any(|w| own.follows(w));
        let sent = free && to.admit(own);
        if self.waits.is_empty() && sent {
            return;
        }
        let own = Strike { at: 0, ..own };
        if own.ends() {
            match self.waits.iter().rposition(|w| own.follows(w)) {
                Some(last) => self.wait(last + 1, own),
                None if sent => {}
                None => {
                    let ahead = self.waits.iter().position(|w| !w.ends());
                    self.wait(ahead.unwrap_or(self.waits.len()), own);
                }
            }
            return;
        }
        let blocks = |w: &Strike| w.channel == own.channel && own.sounds() && w.sounds();
        let last = self
            .waits
            .iter()
            .rposition(|w| own.replaces(w) || blocks(w));
        // Only within one piece without an end or a mark, as what it holds depends on it.
        let fits = |n: &usize| {
            let rest = self.waits.range(*n..);
            own.replaces(&self.waits[*n])
                && !rest.into_iter().any(|w| {
                    w.ends() && w.channel == own.channel
                        || matches!(w.what, What::Hush | What::Done)
                })
        };
        match last.filter(fits) {
            Some(n) => self.waits[n] = own,
            None => self.wait(self.waits.len(), own),
        }
    }
    fn wait(&mut self, place: usize, own: Strike) {
        match self.waits.len() < WAITS {
            true => self.waits.insert(place, own),
            // What it comes to is known, and is much less.
            false => self.again(),
        }
    }
    /// All notes end at this sample.
    pub fn hush(&mut self, at: usize, to: &mut Strikes) {
        self.waits.clear();
        self.now.hush();
        self.told = self.number;
        if !to.add(Strike::mark(What::Hush, at as u8)) {
            self.waits.push_back(Strike::mark(What::Hush, 0));
            self.told = u64::MAX;
        }
    }
    /// A block of this number begins, with those that wait.
    pub fn begin(&mut self, to: &mut Strikes, number: u64) {
        self.number = number;
        while let Some(own) = self.waits.front()
            && to.admit(*own)
        {
            if matches!(own.what, What::Again | What::Hush) {
                self.told = number;
            }
            self.waits.pop_front();
        }
    }
    /// Nothing waits for a later block.
    pub fn is_through(&self) -> bool {
        self.waits.is_empty()
    }
    /// The block is on its way, or goes nowhere. Then the next ones tell all anew.
    pub fn end(&mut self, to: &mut Strikes, taken: bool) {
        if !taken {
            self.again();
        }
        to.clear();
    }
    /// A plug-in is told all from the next block on, whatever it has by then.
    pub fn again(&mut self) {
        let Self { waits, now, .. } = self;
        waits.clear();
        waits.push_back(Strike::mark(What::Again, 0));
        now.tell(None, true, |act| {
            waits.extend(Strike::of(act, 0, &now.keys))
        });
        waits.push_back(Strike::mark(What::Done, 0));
        self.told = u64::MAX;
    }
    /// A block has come back from one that plays without a gap since that number.
    pub fn heard(&mut self, from: u64) {
        if from > self.told {
            self.again();
        }
    }
    /// Playback jumped, for which the plug-in lets go of all by itself from this block on.
    pub fn reset(&mut self, to: &mut Strikes, number: u64) {
        self.waits.clear();
        self.now.hush();
        (self.told, self.number) = (number, number);
        to.clear();
    }
}

/// The side of the plug-in: what it has, and what it is to have while that is told.
pub(crate) struct Voices {
    has: Channels,
    wants: Channels,
    told: bool,
    /// For `bring`.
    was: Channels,
}
impl Voices {
    pub fn new() -> Self {
        Self {
            has: Channels::full(),
            wants: Channels::full(),
            was: Channels::full(),
            told: false,
        }
    }
    pub fn take(&mut self, all: &Strikes, unit: &mut dyn Unit) {
        for own in all.all() {
            match own.what {
                What::Hush => self.hush(own.at, unit),
                What::Again => {
                    self.wants.clear();
                    self.told = true;
                }
                What::Done if self.told => {
                    self.told = false;
                    self.bring(own.at, unit);
                }
                _ => {
                    let Some(act) = own.act() else { continue };
                    if self.told {
                        self.wants.take(act, |_| {});
                    }
                    // What ends does so at once.
                    if !self.told || own.ends() {
                        self.play(act, own.at, unit);
                    }
                }
            }
        }
    }
    fn play(&mut self, act: Act, at: u8, unit: &mut dyn Unit) {
        let Self { has, .. } = self;
        let end = |k: Key, unit: &mut dyn Unit| {
            unit.strike(&Strike::off(&k, k.up.unwrap_or(RELEASE), at));
        };
        let own = Strike::of(act, at, &has.keys);
        match act {
            Act::On {
                id, channel, key, ..
            } => {
                if has.keys.len() == TOGETHER || has.keys.iter().any(|k| k.id == id) {
                    return;
                }
                if !unit.knows_pedal(channel) {
                    // A key that still rings is struck anew.
                    let rings = |k: &Key| k.up.is_some() && (k.channel, k.key) == (channel, key);
                    has.end(rings, |k| end(k, unit));
                }
            }
            Act::Off { id, .. } => {
                let Some(k) = has.down(id) else { return };
                if has.pedal(k.channel) && !unit.knows_pedal(k.channel) {
                    return has.take(act, |_| {});
                }
            }
            Act::Control(channel, 64, _) if !unit.knows_pedal(channel) => {
                return has.take(act, |k| end(k, unit));
            }
            Act::Control(channel, 120, _) => self.silence(channel, at, unit, true),
            Act::Control(channel, 121, _) => self.rest(channel, at, unit),
            Act::Control(channel, 123.., _) => {
                let knows = unit.knows_pedal(channel);
                if knows || !has.pedal(channel) {
                    for k in has.keys.iter().filter(|k| k.channel == channel) {
                        if k.up.is_none() {
                            end(*k, unit);
                        }
                    }
                }
                if !knows {
                    return has.take(act, |_| {});
                }
            }
            _ => {}
        }
        self.has.take(act, |_| {});
        if let Some(own) = own {
            unit.strike(&own);
        }
    }
    /// Ends all notes of a channel. What the pedal holds needs that to go up, and it can go
    /// back to where it was.
    fn silence(&mut self, channel: u8, at: u8, unit: &mut dyn Unit, back: bool) {
        let knows = unit.knows_pedal(channel);
        let pedal = self.has.now((channel, 64)).filter(|_| knows);
        let put = |value, unit: &mut dyn Unit| {
            let own = Act::Control(channel, 64, value);
            Strike::of(own, at, &[]).iter().for_each(|s| unit.strike(s));
        };
        if pedal.is_some() {
            put(0, unit);
        }
        self.has.end(
            |k| k.channel == channel,
            |k| {
                if k.up.is_none() || !knows {
                    unit.strike(&Strike::off(&k, k.up.unwrap_or(RELEASE), at));
                }
            },
        );
        if let Some(value) = pedal.filter(|_| back) {
            put(value as u8, unit);
        }
    }
    /// Lets go of the controllers of a channel, and of the notes that the pedal holds.
    fn rest(&mut self, channel: u8, at: u8, unit: &mut dyn Unit) {
        while let Some(rest) = (self.has.set.iter())
            .filter(|a| a.moves().is_some_and(|m| m.0.0 == channel))
            .find_map(Act::rest)
        {
            self.play(rest, at, unit);
        }
    }
    /// All notes end at this sample, and what has moved goes back.
    pub fn hush(&mut self, at: u8, unit: &mut dyn Unit) {
        self.told = false;
        for channel in 0..16 {
            self.silence(channel, at, unit, false);
            self.rest(channel, at, unit);
        }
    }
    /// Brings the plug-in from what it has to what it is to have.
    fn bring(&mut self, at: u8, unit: &mut dyn Unit) {
        let wants = std::mem::take(&mut self.wants);
        for channel in 0..16 {
            let wanted = |k: &Key| wants.keys.iter().any(|w| w.id == k.id);
            let over = |k: &Key| k.channel == channel && !wanted(k);
            let held = |k: &Key| over(k) && self.has.pedal(channel);
            if self.has.keys.iter().any(held) && unit.knows_pedal(channel) {
                // The pedal holds them all, so the others are struck again.
                self.play(Act::Control(channel, 64, 0), at, unit);
            }
            self.has.end(over, |k| {
                unit.strike(&Strike::off(&k, k.up.unwrap_or(RELEASE), at));
            });
        }
        let mut n = 0;
        while let Some(act) = self.has.set.get(n).copied() {
            let there = act.moves().and_then(|m| wants.now(m.0)).is_some();
            match act.rest().filter(|_| !there) {
                Some(rest) => self.play(rest, at, unit),
                None => n += 1,
            }
        }
        let mut was = std::mem::take(&mut self.was);
        was.copy(&self.has);
        wants.tell(Some(&was), true, |act| self.play(act, at, unit));
        (self.wants, self.was) = (wants, was);
    }
}
