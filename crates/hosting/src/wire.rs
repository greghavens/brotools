//! What Bro Tools and a helper say to each other. Every message is its kind, the
//! length of what follows, and that. A length that does not fit the kind ends
//! the talk before anything is read or reserved for it.
use super::{Frame, Result};
use std::{
    io::{Read, Write},
    sync::Arc,
};

/// Both sides have to speak the same.
pub const VERSION: u16 = 4;
/// Frames in each block of audio.
pub const BLOCK: usize = 128;
/// The helper says this first. Whatever comes ahead of it is passed over, as a
/// program may greet with something of its own.
pub const GREETING: [u8; 8] = *b"\x00BTHELP\n";
/// How much may come ahead of it.
const NOISE: usize = 1 << 16;
/// Longest text, in bytes.
pub const TEXT: usize = 1024;
/// Longest delay a plug-in may have, in frames.
pub const LATEST: u32 = 1 << 20;
const AUDIO: usize = 12 + BLOCK * 8;
/// The most controls a plug-in may have.
pub const KNOBS: usize = 8192;
/// The longest name of one, in bytes.
pub const NAME: usize = 256;
/// A control that is set: its number and its value.
const SET: usize = 12;
/// The most that all controls take, with their names.
const LIST: usize = KNOBS * (37 + 2 * (2 + NAME));
/// The most that a plug-in may want to be given back, in bytes.
pub const STATE: usize = 16 << 20;

/// A control of a plug-in, as it tells of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Knob {
    /// Stays the same for as long as the plug-in has it.
    pub id: u32,
    pub name: String,
    /// What it belongs to, with a slash between a group and one within it.
    pub group: String,
    pub least: f64,
    pub most: f64,
    /// Where it stands at first.
    pub start: f64,
    /// Where it stood when the plug-in had been opened.
    pub now: f64,
    pub kind: Kind,
}
/// What can be done with a control.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Kind {
    /// It has whole numbers alone.
    pub steps: bool,
    pub automated: bool,
    pub hidden: bool,
    /// It only shows something.
    pub shows: bool,
}
impl Kind {
    fn bits(self) -> u8 {
        let all = [self.steps, self.automated, self.hidden, self.shows];
        let all = all.into_iter().enumerate();
        all.map(|(n, on)| u8::from(on) << n).sum()
    }
    fn of(bits: u8) -> Self {
        let [steps, automated, hidden, shows] = [0, 1, 2, 3].map(|n| bits >> n & 1 == 1);
        Self {
            steps,
            automated,
            hidden,
            shows,
        }
    }
}
impl Knob {
    /// The value that it can have next to this one.
    pub fn fits(&self, value: f64) -> f64 {
        let value = if value.is_finite() { value } else { self.start };
        let value = if self.kind.steps {
            value.round()
        } else {
            value
        };
        value.clamp(self.least, self.most)
    }
    /// Whether its numbers make sense.
    pub fn is_sound(&self) -> bool {
        let all = [self.least, self.most, self.start, self.now];
        let range = self.least..=self.most;
        all.iter().all(|x| x.is_finite())
            && self.least <= self.most
            && range.contains(&self.start)
            && range.contains(&self.now)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Block {
    /// Counts all blocks.
    pub number: u64,
    /// Counts the jumps of playback. Nothing sounds across one.
    pub turn: u32,
    pub audio: [Frame; BLOCK],
}
impl Default for Block {
    fn default() -> Self {
        Self {
            number: u64::MAX,
            turn: 0,
            audio: [[0.; 2]; BLOCK],
        }
    }
}
// Nearly all of them are audio.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    Open {
        version: u16,
        rate: u32,
        id: String,
        /// What it said earlier that it wants to be given back.
        state: Option<Arc<[u8]>>,
        /// Where its controls stand from the start, but for those that stand where
        /// the plug-in has them.
        values: Vec<(u32, f64)>,
    },
    Audio(Block),
    /// Counts from the next block on.
    Set(u32, f64),
    /// What the plug-in wants to be given back is asked for, with this number.
    Save(u64),
    /// Gives it back to one that is open. Its controls are to be set anew then.
    Load(Arc<[u8]>),
}
/// What a plug-in wants to be given back when it is opened again.
#[derive(Clone, Debug, PartialEq)]
pub enum Saved {
    /// It has no more than its controls.
    Nothing,
    State(Arc<[u8]>),
    /// It could not say, and this is why.
    Failed(String),
}
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Ready {
        version: u16,
        latency: u32,
        /// Frames of sound after the input stops. The largest number is forever.
        tail: u32,
        knobs: Vec<Knob>,
    },
    Refused(String),
    Audio(Block),
    /// The plug-in wants another delay, which takes a new start.
    Latency(u32),
    /// Answers `Save` with its number, and all with a lower one. It is zero if the
    /// plug-in changed by itself.
    Saved(u64, Saved),
}

/// Writes a message at once, through a buffer that is used again.
fn send(to: &mut impl Write, kind: u8, fill: impl FnOnce(&mut Vec<u8>)) -> Result<()> {
    let mut all = Vec::with_capacity(5 + AUDIO);
    all.extend([kind, 0, 0, 0, 0]);
    fill(&mut all);
    let length = u32::try_from(all.len() - 5)?;
    all[1..5].copy_from_slice(&length.to_le_bytes());
    to.write_all(&all)?;
    Ok(to.flush()?)
}
fn put_audio(all: &mut Vec<u8>, block: &Block) {
    all.extend(block.number.to_le_bytes());
    all.extend(block.turn.to_le_bytes());
    let samples = block.audio.iter().flatten();
    all.extend(samples.flat_map(|x| x.to_le_bytes()));
}
fn put_text(all: &mut Vec<u8>, text: &str) {
    all.extend(&text.as_bytes()[..text.floor_char_boundary(TEXT)]);
}
/// A text that something follows.
fn put_name(all: &mut Vec<u8>, text: &str, most: usize) {
    let text = &text.as_bytes()[..text.floor_char_boundary(most)];
    all.extend((text.len() as u16).to_le_bytes());
    all.extend(text);
}
fn put_value(all: &mut Vec<u8>, (id, value): (u32, f64)) {
    all.extend(id.to_le_bytes());
    all.extend(value.to_le_bytes());
}
/// Takes what a message holds from its front.
struct Body(Vec<u8>);
impl Body {
    /// The kind of the next message, and what it holds, if that is as long as
    /// `fits` says.
    fn read(from: &mut impl Read, fits: impl Fn(u8, usize) -> bool) -> Result<(u8, Self)> {
        let mut head = [0; 5];
        from.read_exact(&mut head)?;
        let [kind, length @ ..] = head;
        let length = usize::try_from(u32::from_le_bytes(length))?;
        if !fits(kind, length) {
            return Err(format!("message {kind} of {length} bytes makes no sense").into());
        }
        let mut body = vec![0; length];
        from.read_exact(&mut body)?;
        Ok((kind, Self(body)))
    }
    fn part<const N: usize>(&self, at: usize) -> Result<[u8; N]> {
        let part = self.0.get(at..at + N).ok_or("a message is cut short")?;
        Ok(part.try_into()?)
    }
    fn audio(&self) -> Result<Block> {
        let mut block = Block {
            number: u64::from_le_bytes(self.part(0)?),
            turn: u32::from_le_bytes(self.part(8)?),
            ..Block::default()
        };
        for (n, x) in block.audio.iter_mut().flatten().enumerate() {
            *x = f32::from_le_bytes(self.part(12 + n * 4)?);
        }
        Ok(block)
    }
    fn text(&self, at: usize) -> Result<String> {
        let text = self.0.get(at..).ok_or("a message is cut short")?;
        Ok(std::str::from_utf8(text)?.into())
    }
    /// A text and where it ends.
    fn name(&self, at: usize, most: usize) -> Result<(String, usize)> {
        let long = usize::from(u16::from_le_bytes(self.part(at)?));
        let (from, to) = (at + 2, at + 2 + long);
        let text = self.0.get(from..to).filter(|_| long <= most);
        let text = std::str::from_utf8(text.ok_or("a name is cut short")?)?;
        Ok((text.into(), to))
    }
    /// A state, if there is one, and where it ends.
    fn state(&self, at: usize) -> Result<(Option<Arc<[u8]>>, usize)> {
        match self.part(at)? {
            [0] => Ok((None, at + 1)),
            [1] => {
                let long = usize::try_from(u32::from_le_bytes(self.part(at + 1)?))?;
                let from = at + 5;
                let to = from.checked_add(long).filter(|_| long <= STATE);
                let state = to.and_then(|to| self.0.get(from..to));
                let state = state.ok_or("a state is cut short")?;
                Ok((Some(state.into()), from + long))
            }
            _ => Err("a message makes no sense".into()),
        }
    }
    fn value(&self, at: usize) -> Result<(u32, f64)> {
        let id = u32::from_le_bytes(self.part(at)?);
        let value = f64::from_le_bytes(self.part(at + 4)?);
        match value.is_finite() {
            true => Ok((id, value)),
            false => Err("a control is set to what is no number".into()),
        }
    }
    fn knobs(&self, mut at: usize) -> Result<Vec<Knob>> {
        let mut all = Vec::<Knob>::new();
        while at < self.0.len() {
            if all.len() == KNOBS {
                return Err("a plug-in has too many controls".into());
            }
            let number = |n: usize| self.part(at + 5 + 8 * n).map(f64::from_le_bytes);
            let (name, next) = self.name(at + 37, NAME)?;
            let (group, next) = self.name(next, NAME)?;
            let knob = Knob {
                id: u32::from_le_bytes(self.part(at)?),
                name,
                group,
                least: number(0)?,
                most: number(1)?,
                start: number(2)?,
                now: number(3)?,
                kind: Kind::of(self.part::<1>(at + 4)?[0]),
            };
            if !knob.is_sound() {
                return Err("a control has numbers that make no sense".into());
            }
            all.push(knob);
            at = next;
        }
        Ok(all)
    }
    fn latency(&self, at: usize) -> Result<u32> {
        let late = u32::from_le_bytes(self.part(at)?);
        match late <= LATEST {
            true => Ok(late),
            false => Err(format!("a delay of {late} frames is too long").into()),
        }
    }
}
impl Ask {
    pub fn write(&self, to: &mut impl Write) -> Result<()> {
        match self {
            Self::Open {
                version,
                rate,
                id,
                state,
                values,
            } => send(to, 1, |all| {
                all.extend(version.to_le_bytes());
                all.extend(rate.to_le_bytes());
                put_name(all, id, TEXT);
                all.push(state.is_some().into());
                if let Some(state) = state {
                    all.extend((state.len() as u32).to_le_bytes());
                    all.extend(&**state);
                }
                values.iter().take(KNOBS).for_each(|v| put_value(all, *v));
            }),
            Self::Set(id, value) => send(to, 3, |all| put_value(all, (*id, *value))),
            Self::Audio(block) => send(to, 2, |all| put_audio(all, block)),
            Self::Save(number) => send(to, 4, |all| all.extend(number.to_le_bytes())),
            Self::Load(state) => send(to, 5, |all| all.extend(&**state)),
        }
    }
    pub fn read(from: &mut impl Read) -> Result<Self> {
        let fits = |kind, length| match kind {
            1 => (9..=13 + TEXT + STATE + KNOBS * SET).contains(&length),
            2 => length == AUDIO,
            3 => length == SET,
            4 => length == 8,
            5 => length <= STATE,
            _ => false,
        };
        let (kind, body) = Body::read(from, fits)?;
        Ok(match kind {
            1 => {
                let (id, end) = body.name(6, TEXT)?;
                let (state, end) = body.state(end)?;
                if (body.0.len() - end) % SET != 0 {
                    return Err("a message is cut short".into());
                }
                let values = (end..body.0.len()).step_by(SET);
                Self::Open {
                    version: u16::from_le_bytes(body.part(0)?),
                    rate: u32::from_le_bytes(body.part(2)?),
                    id,
                    state,
                    values: values.map(|at| body.value(at)).collect::<Result<_>>()?,
                }
            }
            2 => Self::Audio(body.audio()?),
            4 => Self::Save(u64::from_le_bytes(body.part(0)?)),
            5 => Self::Load(body.0.into()),
            _ => {
                let (id, value) = body.value(0)?;
                Self::Set(id, value)
            }
        })
    }
}
impl Answer {
    pub fn write(&self, to: &mut impl Write) -> Result<()> {
        match self {
            Self::Ready {
                version,
                latency,
                tail,
                knobs,
            } => send(to, 1, |all| {
                all.extend(version.to_le_bytes());
                all.extend(latency.to_le_bytes());
                all.extend(tail.to_le_bytes());
                for knob in knobs.iter().take(KNOBS) {
                    all.extend(knob.id.to_le_bytes());
                    all.push(knob.kind.bits());
                    let numbers = [knob.least, knob.most, knob.start, knob.now];
                    all.extend(numbers.iter().flat_map(|x| x.to_le_bytes()));
                    put_name(all, &knob.name, NAME);
                    put_name(all, &knob.group, NAME);
                }
            }),
            Self::Refused(why) => send(to, 2, |all| put_text(all, why)),
            Self::Audio(block) => send(to, 3, |all| put_audio(all, block)),
            Self::Latency(late) => send(to, 4, |all| all.extend(late.to_le_bytes())),
            Self::Saved(number, saved) => send(to, 5, |all| {
                all.extend(number.to_le_bytes());
                match saved {
                    Saved::Nothing => all.push(0),
                    Saved::State(state) => {
                        all.push(1);
                        all.extend(&**state);
                    }
                    Saved::Failed(why) => {
                        all.push(2);
                        put_text(all, why);
                    }
                }
            }),
        }
    }
    pub fn read(from: &mut impl Read) -> Result<Self> {
        let fits = |kind, length| match kind {
            1 => (10..=10 + LIST).contains(&length),
            2 => length <= TEXT,
            3 => length == AUDIO,
            4 => length == 4,
            5 => (9..=9 + STATE).contains(&length),
            _ => false,
        };
        let (kind, body) = Body::read(from, fits)?;
        Ok(match kind {
            1 => Self::Ready {
                version: u16::from_le_bytes(body.part(0)?),
                latency: body.latency(2)?,
                tail: u32::from_le_bytes(body.part(6)?),
                knobs: body.knobs(10)?,
            },
            2 => Self::Refused(body.text(0)?),
            3 => Self::Audio(body.audio()?),
            5 => {
                let saved = match (body.part(8)?, body.0.len() - 9) {
                    ([0], 0) => Saved::Nothing,
                    ([1], _) => Saved::State(body.0[9..].into()),
                    ([2], ..=TEXT) => Saved::Failed(body.text(9)?),
                    _ => return Err("a state makes no sense".into()),
                };
                Self::Saved(u64::from_le_bytes(body.part(0)?), saved)
            }
            _ => Self::Latency(body.latency(0)?),
        })
    }
}
/// Reads up to the end of the greeting.
pub fn greeted(from: &mut impl Read) -> Result<()> {
    let mut last = [0; GREETING.len()];
    for _ in 0..NOISE {
        last.rotate_left(1);
        from.read_exact(&mut last[GREETING.len() - 1..])?;
        if last == GREETING {
            return Ok(());
        }
    }
    Err("the helper does not greet".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block() -> Block {
        let mut block = Block {
            number: 1 << 40,
            turn: 7,
            ..Block::default()
        };
        for (n, x) in block.audio.iter_mut().flatten().enumerate() {
            *x = n as f32 / -3.;
        }
        block
    }
    fn knob() -> Knob {
        Knob {
            id: 12,
            name: "Größe".into(),
            group: "Amp/Low".into(),
            least: -1.,
            most: 4.,
            start: 0.5,
            now: 0.75,
            kind: Kind {
                automated: true,
                shows: true,
                ..Kind::default()
            },
        }
    }
    #[test]
    fn a_control_keeps_to_what_it_can_be() {
        let mut knob = knob();
        let all = [-2., 0.6, 9., f64::NAN].map(|x| knob.fits(x));
        assert_eq!(all, [-1., 0.6, 4., 0.5]);
        knob.kind.steps = true;
        assert_eq!(knob.fits(0.6), 1.);
        for (least, most, start) in [(1., 0., 0.5), (0., 1., 2.), (f64::NAN, 1., 0.)] {
            let wrong = Knob {
                least,
                most,
                start,
                now: start,
                ..knob.clone()
            };
            let mut all = vec![];
            let ready = Answer::Ready {
                version: VERSION,
                latency: 0,
                tail: 0,
                knobs: vec![wrong],
            };
            ready.write(&mut all).unwrap();
            assert!(Answer::read(&mut &all[..]).is_err());
        }
        for kind in 0..16 {
            assert_eq!(Kind::of(kind).bits(), kind);
        }
    }
    #[test]
    fn what_is_said_is_understood() -> Result<()> {
        let id = "ä".repeat(TEXT);
        let asks = [
            Ask::Open {
                version: VERSION,
                rate: 48_000,
                id: "test/half".into(),
                state: None,
                values: vec![(7, -0.25), (u32::MAX, 1e300)],
            },
            Ask::Open {
                version: VERSION,
                rate: 1,
                id: String::new(),
                state: Some([1, 2, 3].into()),
                values: vec![(7, -0.25)],
            },
            Ask::Open {
                version: VERSION,
                rate: 1,
                id: "a".into(),
                state: Some([].into()),
                values: vec![],
            },
            Ask::Save(u64::MAX),
            Ask::Load([].into()),
            Ask::Load(vec![7; STATE].into()),
            Ask::Audio(block()),
            Ask::Set(3, 0.5),
        ];
        let answers = [
            Answer::Ready {
                version: 9,
                latency: LATEST,
                tail: u32::MAX,
                knobs: vec![knob(), knob()],
            },
            Answer::Refused("no".into()),
            Answer::Audio(block()),
            Answer::Latency(3),
            Answer::Saved(0, Saved::Nothing),
            Answer::Saved(1, Saved::State([].into())),
            Answer::Saved(u64::MAX, Saved::State(vec![9; STATE].into())),
            Answer::Saved(2, Saved::Failed("full".into())),
        ];
        let mut all = vec![];
        asks.iter().try_for_each(|a| a.write(&mut all))?;
        let mut from = &all[..];
        for a in &asks {
            assert_eq!(Ask::read(&mut from)?, *a);
        }
        assert!(from.is_empty());
        all.clear();
        answers.iter().try_for_each(|a| a.write(&mut all))?;
        let mut from = &all[..];
        for a in &answers {
            assert_eq!(Answer::read(&mut from)?, *a);
        }
        // A long text is cut between two letters.
        all.clear();
        Answer::Refused(id.clone()).write(&mut all)?;
        let read = Answer::read(&mut &all[..])?;
        assert_eq!(read, Answer::Refused(id[..TEXT].into()));
        Ok(())
    }
    #[test]
    fn nonsense_is_refused_before_it_is_read() {
        let long = u32::MAX.to_le_bytes();
        for kind in 0..=255 {
            let head = [&[kind][..], &long].concat();
            assert!(Ask::read(&mut &head[..]).is_err());
            // Not for want of more bytes, but at once.
            let e = Answer::read(&mut &head[..]).unwrap_err().to_string();
            assert!(e.contains("no sense"), "{kind} {e}");
        }
        // A state that is longer than its message, or too long.
        for long in [4, STATE as u32 + 1, u32::MAX] {
            let mut all = vec![];
            let open = Ask::Open {
                version: VERSION,
                rate: 1,
                id: String::new(),
                state: Some([1, 2, 3].into()),
                values: vec![],
            };
            open.write(&mut all).unwrap();
            all[14..18].copy_from_slice(&long.to_le_bytes());
            assert!(Ask::read(&mut &all[..]).is_err(), "{long}");
        }
        for message in [
            Ask::Load(vec![0; STATE + 1].into()),
            Ask::Open {
                version: VERSION,
                rate: 1,
                id: String::new(),
                state: Some(vec![0; STATE + 1].into()),
                values: vec![],
            },
        ] {
            let mut all = vec![];
            message.write(&mut all).unwrap();
            assert!(Ask::read(&mut &all[..]).is_err());
        }
        let mut all = vec![];
        let big = Saved::State(vec![0; STATE + 1].into());
        Answer::Saved(1, big).write(&mut all).unwrap();
        assert!(Answer::read(&mut &all[..]).is_err());
        // Every message, cut short anywhere or with a byte changed.
        let mut all = vec![];
        Answer::Audio(block()).write(&mut all).unwrap();
        for n in 0..all.len() {
            assert!(Answer::read(&mut &all[..n]).is_err(), "{n}");
        }
        for message in [
            Answer::Ready {
                version: 1,
                latency: 0,
                tail: 0,
                knobs: vec![knob()],
            },
            Answer::Latency(1),
            Answer::Refused("ab".into()),
            Answer::Saved(1, Saved::Nothing),
            Answer::Saved(1, Saved::Failed("ä".into())),
        ] {
            let mut all = vec![];
            message.write(&mut all).unwrap();
            for n in 0..all.len() {
                for byte in 0..=255 {
                    let mut all = all.clone();
                    all[n] = byte;
                    match Answer::read(&mut &all[..]) {
                        Ok(Answer::Latency(latency)) => assert!(latency <= LATEST),
                        Ok(Answer::Ready { latency, knobs, .. }) => {
                            assert!(latency <= LATEST && knobs.iter().all(Knob::is_sound));
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    #[test]
    fn a_greeting_is_found_behind_other_words() {
        let all = [&b"running 1 test\n\x00BTHE"[..], &GREETING, b"x"].concat();
        let mut from = &all[..];
        greeted(&mut from).unwrap();
        assert_eq!(from, b"x");
        assert!(greeted(&mut &vec![0; NOISE * 2][..]).is_err());
        assert!(greeted(&mut &b"BTHELP"[..]).is_err());
    }
}
