//! What has been played by now, channel by channel: the keys that are down, those that only
//! the pedal holds, where controllers, bend and pressure are, and the sound with its bank.
//! The timeline, live play, and both sides of a plug-in of others go by this.
use super::TOGETHER;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    /// The number pairs a note with its end.
    On {
        id: u32,
        channel: u8,
        key: u8,
        velocity: u8,
    },
    Off {
        id: u32,
        /// How fast the key was let go.
        release: u8,
    },
    /// Channel, and the 14 bits of MIDI.
    Bend(u8, u16),
    /// Channel, controller and value, with all modes of a channel.
    Control(u8, u8, u8),
    /// Channel, the key if it is not for all of them, and how hard it is pressed.
    Press(u8, Option<u8>, u8),
    /// Channel, and the sound.
    Program(u8, u8),
    Beat {
        meter: Option<bool>,
        divisions: u16,
    },
}
/// Numbers of the pressure of a channel and of its bend, behind those of all controllers.
pub const PRESSURE: u16 = 128;
pub const BEND: u16 = 129;
const KEYS: u16 = 256;
/// Where a bend rests.
pub const MIDDLE: u16 = 8192;
/// Everything that stays where it is put, at most.
pub const SET: usize = 16 * (130 + 128);
const PEDAL: u8 = 64;

impl Act {
    /// The controller that this moves, and where to.
    pub fn moves(&self) -> Option<((u8, u16), u16)> {
        let (channel, number, value) = match *self {
            Self::Bend(channel, x) => (channel, BEND, x),
            Self::Control(channel, n @ ..120, x) => (channel, n.into(), x.into()),
            Self::Press(channel, None, x) => (channel, PRESSURE, x.into()),
            Self::Press(channel, Some(key), x) => (channel, KEYS + u16::from(key), x.into()),
            _ => return None,
        };
        Some(((channel & 15, number), value))
    }
    /// The other way around.
    pub fn moved((channel, number): (u8, u16), value: u16) -> Self {
        let x = value.min(127) as u8;
        match number {
            BEND => Self::Bend(channel, value),
            PRESSURE => Self::Press(channel, None, x),
            KEYS.. => Self::Press(channel, Some((number - KEYS) as u8), x),
            n => Self::Control(channel, n as u8, x),
        }
    }
    /// The same where it is let go. None for what stays, as the volume does.
    pub fn rest(&self) -> Option<Self> {
        let (own, _) = self.moves()?;
        let value = match own.1 {
            1 | 2 | 4 | 64..=69 | PRESSURE | KEYS.. => 0,
            11 => 127,
            BEND => MIDDLE,
            _ => return None,
        };
        Some(Self::moved(own, value))
    }
    fn bank(&self) -> Option<(u8, usize, u8)> {
        match *self {
            Self::Control(channel, n @ (0 | 32), x) => Some((channel, usize::from(n / 32), x)),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Key {
    pub id: u32,
    pub channel: u8,
    pub key: u8,
    pub velocity: u8,
    /// Let go so fast, and only held by the pedal.
    pub up: Option<u8>,
}
/// A bank only counts once a program is chosen.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Sound {
    bank: [Option<u8>; 2],
    now: Option<([Option<u8>; 2], u8)>,
}
#[derive(Clone, Debug, Default)]
pub struct Channels {
    /// In the order in which they were struck.
    pub keys: Vec<Key>,
    /// Controllers that are not at rest, each once, in the order in which they were moved.
    pub set: Vec<Act>,
    sounds: [Sound; 16],
}
impl Channels {
    /// With room for all that there can be.
    pub fn full() -> Self {
        Self {
            keys: Vec::with_capacity(TOGETHER),
            set: Vec::with_capacity(SET),
            ..Self::default()
        }
    }
    pub fn clear(&mut self) {
        self.keys.clear();
        self.set.clear();
        self.sounds = Default::default();
    }
    /// All that is held is let go of. What stays where it was put does so, as the volume.
    pub fn hush(&mut self) {
        self.keys.clear();
        self.set.retain(|a| a.rest().is_none());
    }
    /// Takes no memory if there is enough.
    pub fn copy(&mut self, from: &Self) {
        self.keys.clear();
        self.keys.extend_from_slice(&from.keys);
        self.set.clear();
        self.set.extend_from_slice(&from.set);
        self.sounds = from.sounds;
    }
    pub fn now(&self, own: (u8, u16)) -> Option<u16> {
        let mut all = self.set.iter().filter_map(Act::moves);
        all.find(|m| m.0 == own).map(|m| m.1)
    }
    pub fn pedal(&self, channel: u8) -> bool {
        let now = self.now((channel & 15, PEDAL.into()));
        now.is_some_and(|x| x >= 64)
    }
    /// The one with this number, if it is down.
    pub fn down(&self, id: u32) -> Option<Key> {
        let mut all = self.keys.iter();
        all.find(|k| k.id == id && k.up.is_none()).copied()
    }
    /// Ends what fits. `ends` hears of each.
    pub fn end(&mut self, which: impl Fn(&Key) -> bool, mut ends: impl FnMut(Key)) {
        let count = self.keys.len();
        self.keys.retain(|k| {
            let over = which(k);
            if over {
                ends(*k);
            }
            !over
        });
        if self.keys.len() < count {
            // The pressure of a key goes with it.
            let keys = &self.keys;
            let there = |own| keys.iter().any(|k| (k.channel, k.key) == own);
            (self.set).retain(|a| !matches!(*a, Act::Press(c, Some(k), _) if !there((c & 15, k))));
        }
    }
    fn lift(&mut self, channel: u8, ends: impl FnMut(Key)) {
        self.end(|k| k.channel == channel && k.up.is_some(), ends);
    }
    /// Follows what is played. `ends` hears of each note that sounds no more.
    pub fn take(&mut self, act: Act, mut ends: impl FnMut(Key)) {
        match act {
            Act::On {
                id,
                channel,
                key,
                velocity,
            } => {
                // Checked ahead of that.
                if self.keys.len() < TOGETHER {
                    self.keys.push(Key {
                        id,
                        channel: channel & 15,
                        key,
                        velocity,
                        up: None,
                    });
                }
            }
            Act::Off { id, release } => {
                let Some(own) = self.down(id) else { return };
                if self.pedal(own.channel) {
                    let mut all = self.keys.iter_mut();
                    if let Some(k) = all.find(|k| k.id == id && k.up.is_none()) {
                        k.up = Some(release);
                    }
                } else {
                    self.end(|k| k.id == id && k.up.is_none(), ends);
                }
            }
            Act::Control(channel, 120, _) => self.end(|k| k.channel == channel & 15, ends),
            Act::Control(channel, 121, _) => {
                let own = |a: &Act| a.moves().is_some_and(|m| m.0.0 == channel & 15);
                self.set.retain(|a| !own(a) || a.rest().is_none());
                self.lift(channel & 15, ends);
            }
            Act::Control(channel, 123.., _) => {
                let channel = channel & 15;
                if self.pedal(channel) {
                    let own = self.keys.iter_mut().filter(|k| k.channel == channel);
                    own.for_each(|k| k.up = k.up.or(Some(super::RELEASE)));
                } else {
                    self.end(|k| k.channel == channel, ends);
                }
            }
            Act::Program(channel, program) => {
                let own = &mut self.sounds[usize::from(channel & 15)];
                own.now = Some((own.bank, program));
            }
            _ => {
                if let Some((channel, part, x)) = act.bank() {
                    self.sounds[usize::from(channel & 15)].bank[part] = Some(x);
                    return;
                }
                let Some((own, x)) = act.moves() else { return };
                let there = |key| self.keys.iter().any(|k| (k.channel, k.key) == (own.0, key));
                // It means nothing without the key.
                if matches!(act, Act::Press(_, Some(key), _) if !there(key)) {
                    return;
                }
                self.set
                    .retain(|a| a.moves().is_none_or(|(other, _)| other != own));
                if act.rest() != Some(act) && self.set.len() < SET {
                    self.set.push(act);
                }
                if own.1 == u16::from(PEDAL) && x < 64 {
                    self.lift(own.0, &mut ends);
                }
            }
        }
    }
    /// The sound of a channel: its bank, its program, and the bank for the next one.
    fn sound(&self, channel: u8, mut to: impl FnMut(Act)) {
        let own = self.sounds[usize::from(channel)];
        let bank = |own: [Option<u8>; 2], to: &mut dyn FnMut(Act)| {
            for (n, x) in [0, 32].into_iter().zip(own) {
                x.into_iter().for_each(|x| to(Act::Control(channel, n, x)));
            }
        };
        if let Some((chosen, program)) = own.now {
            bank(chosen, &mut to);
            to(Act::Program(channel, program));
        }
        if own.now.is_none_or(|n| n.0 != own.bank) {
            bank(own.bank, &mut to);
        }
    }
    /// Brings a plug-in that rests to this. What it has of `has` already is left out.
    pub fn tell(&self, has: Option<&Self>, notes: bool, mut to: impl FnMut(Act)) {
        for channel in 0..16 {
            let own = |c: &Self| c.sounds[usize::from(channel)];
            if has.is_none_or(|h| own(h) != own(self)) {
                self.sound(channel, &mut to);
            }
        }
        // The pedal is the last, and ahead of the notes that it holds.
        let pedal = |a: &&Act| matches!(a, Act::Control(_, PEDAL, _));
        let all = self.set.iter().filter(|a| !pedal(a));
        let all = all.chain(self.set.iter().filter(pedal));
        for act in all.filter(|a| has.is_none_or(|h| !h.set.contains(a))) {
            to(*act);
        }
        let there = |k: &Key| has?.keys.iter().find(|h| h.id == k.id);
        for k in self.keys.iter().filter(|k| notes && there(k).is_none()) {
            to(Act::On {
                id: k.id,
                channel: k.channel,
                key: k.key,
                velocity: k.velocity,
            });
        }
        for k in self.keys.iter().filter(|_| notes) {
            if let Some(release) = k.up.filter(|_| there(k).is_none_or(|h| h.up.is_none())) {
                to(Act::Off { id: k.id, release });
            }
        }
    }
    /// Keys and pedals are let go, as at the end of what is played.
    pub fn let_go(&self, mut to: impl FnMut(Act)) {
        for k in self.keys.iter().filter(|k| k.up.is_none()) {
            to(Act::Off {
                id: k.id,
                release: super::RELEASE,
            });
        }
        for act in &self.set {
            if let Act::Control(channel, n @ (64 | 66 | 69), _) = *act {
                to(Act::Control(channel, n, 0));
            }
        }
    }
}
