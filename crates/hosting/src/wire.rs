//! What Bro Tools and a helper say to each other. Every message is its kind, the
//! length of what follows, and that. A length that does not fit the kind ends the
//! talk before anything is read or reserved for it, and what is too much for a
//! message is an error of whoever wants to send it. Nothing is cut.
//!
//! What can be long, as the state of a plug-in, comes in parts. Others may come
//! between two of them, so that audio never waits for it.
use super::{
    Frame, Result,
    notes::{STRIKES, Strike, Strikes},
};
pub use brotools_engine::plugins::Spot;
use std::{
    collections::BTreeSet,
    io::{Read, Write},
    sync::Arc,
};

/// Both sides have to speak the same.
pub const VERSION: u16 = 16;
/// Frames in each block of audio.
pub const BLOCK: usize = 128;
/// The helper says this first, once it is up and before it touches a plug-in.
pub const GREETING: [u8; 8] = *b"\x00BTHELP\n";
/// Longest text, in bytes.
pub const TEXT: usize = 1024;
/// Longest delay a plug-in may have, in frames.
pub const LATEST: u32 = 1 << 20;
const AUDIO: usize = 12 + BLOCK * 8;
/// The sound of a key input, behind all else of a block that has one.
const KEY: usize = BLOCK * 8;
/// A place in the session: where in the block it counts from, and all that is told of it.
const SPOT: usize = 72;
/// So many can be told of in one block. Of more the last ones count.
pub const SPOTS: usize = 4;
/// What plug-ins are told of the session, behind the audio.
const PLACES: usize = 1 + SPOTS * SPOT;
/// So many moves of controls go with one block.
pub const MOVES: usize = 32;
/// A move: its control, its sample and its place.
const MOVE: usize = 9;
/// All of them, behind the audio.
const RIDES: usize = 1 + MOVES * MOVE;
/// The same for notes.
const NOTES: usize = 1 + STRIKES * Strike::BYTES;
/// All of a block but what its key input gets.
const WHOLE: usize = AUDIO + PLACES + RIDES + NOTES;
/// The most controls a plug-in may have.
pub const KNOBS: usize = 8192;
/// The longest name of one, in bytes. Longer ones are only shown shorter.
pub const NAME: usize = 256;
/// A control that is set: its number and its value.
const SET: usize = 12;
/// The same with the number of an edit.
const EDIT: usize = SET + 8;
/// The longest unit of one and the longest name of a step, in bytes, and the most bytes
/// for the steps of all controls together. What is beyond that has no name.
const UNIT: usize = 32;
pub const STEP: usize = 64;
const NAMED: usize = 1 << 20;
/// What is left of these bytes. Whoever makes, writes or reads names goes by it.
pub struct Room(usize);
impl Default for Room {
    fn default() -> Self {
        Self(NAMED)
    }
}
impl Room {
    /// Whether another name of so many bytes fits, which then counts.
    pub fn takes(&mut self, long: usize) -> bool {
        // Its value and its length go along.
        let left = self.0.checked_sub(10 + long);
        self.0 = left.unwrap_or(0);
        left.is_some()
    }
}
/// The most that all controls take, with their names.
const LIST: usize = KNOBS * (41 + 2 * (2 + NAME) + UNIT) + NAMED;
/// The most that a plug-in may want to be given back, in bytes.
pub const STATE: usize = 16 << 20;
/// The most that is told of a file.
pub const SAYS: usize = 4 << 20;
/// The most of a long message that comes at once.
pub const PART: usize = 16 << 10;
/// What comes ahead of it: which one, whether it is the last, and its number.
const HEAD: usize = 10;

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
    pub words: Words,
}
/// How a control says where it stands.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Words {
    /// Behind its numbers, such as dB.
    pub unit: String,
    /// What some of its values are called.
    pub names: Vec<(f64, String)>,
}
impl Words {
    /// The name of a value, if it has one.
    pub fn name(&self, value: f64) -> Option<&str> {
        // A control has its values in single precision.
        let same = |n: &&(f64, String)| n.0 as f32 == value as f32;
        let away = |n: &(f64, String)| (n.0 - value).abs();
        let near = || {
            let all = self.names.iter();
            let one = all.min_by(|a, b| away(a).total_cmp(&away(b)))?;
            let others = self.names.iter().filter(|n| n.0 != one.0);
            let next = others.map(|n| (n.0 - one.0).abs()).fold(f64::MAX, f64::min);
            (away(one) <= (1e-6 * value.abs()).min(next / 2.)).then_some(one)
        };
        let one = self.names.iter().find(same).or_else(near);
        one.map(|n| &*n.1)
    }
    /// The value that only one name belongs to, or only one if its letters may be small or
    /// large.
    pub fn value(&self, text: &str) -> Option<f64> {
        let one = |same: &dyn Fn(&str) -> bool| {
            let mut all = self.names.iter().filter(|n| same(&n.1));
            all.next().filter(|_| all.next().is_none()).map(|n| n.0)
        };
        one(&|n| n == text).or_else(|| one(&|n| n.to_lowercase() == text.to_lowercase()))
    }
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
    fn of(bits: u8) -> Result<Self> {
        if bits > 15 {
            return Err("a control is of an unknown kind".into());
        }
        let [steps, automated, hidden, shows] = [0, 1, 2, 3].map(|n| bits >> n & 1 == 1);
        Ok(Self {
            steps,
            automated,
            hidden,
            shows,
        })
    }
}
impl Knob {
    /// A value as it is shown.
    pub fn text(&self, value: f64) -> String {
        match (self.words.name(value), &*self.words.unit) {
            (Some(name), _) => name.into(),
            (None, "") => format!("{value:.2}"),
            (None, unit) => format!("{value:.2} {unit}"),
        }
    }
    /// The least and the most that it can be set to.
    pub fn range(&self) -> [f64; 2] {
        match self.kind.steps {
            true => [self.least.ceil(), self.most.floor()],
            false => [self.least, self.most],
        }
    }
    /// The value that it can have next to this one.
    pub fn fits(&self, value: f64) -> f64 {
        let value = if value.is_finite() { value } else { self.start };
        let value = if self.kind.steps {
            value.round()
        } else {
            value
        };
        let [least, most] = self.range();
        value.clamp(least, most)
    }
    /// Whether its numbers make sense, and something can be set by its own.
    pub fn is_sound(&self) -> bool {
        let all = [self.least, self.most, self.start, self.now];
        let [least, most] = self.range();
        let whole = |x: f64| !self.kind.steps || x.fract() == 0.;
        let place = |x: f64| (least..=most).contains(&x) && whole(x);
        self.id != u32::MAX
            && all.iter().all(|x| x.is_finite())
            && least <= most
            && place(self.start)
            && place(self.now)
            && self.words.names.iter().all(|n| n.0.is_finite())
    }
}
/// Whether each of these makes sense, and no two have the same number.
pub fn are_sound(knobs: &[Knob]) -> bool {
    let mut seen = BTreeSet::new();
    knobs.len() <= KNOBS && knobs.iter().all(|k| k.is_sound() && seen.insert(k.id))
}
/// What of these values a plug-in with such controls takes, in the same order. It is
/// the one rule for what is set, whether it comes from a hand or from a session.
/// Those that nothing can be set by are left out.
pub fn accepted(knobs: &[Knob], values: &[(u32, f64)]) -> Vec<(u32, f64)> {
    let known = knobs.iter().filter(|k| !k.kind.shows);
    let known = known.map(|k| (k.id, k));
    let known = known.collect::<std::collections::HashMap<_, _>>();
    let fit = |(id, value): &(u32, f64)| Some((*id, known.get(id)?.fits(*value)));
    values.iter().filter_map(fit).collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Block {
    /// Counts all blocks.
    pub number: u64,
    /// Counts the jumps of playback. Nothing sounds across one.
    pub turn: u32,
    pub audio: [Frame; BLOCK],
    /// What its key input gets at the same samples. Only on the way there.
    pub key: Option<[Frame; BLOCK]>,
    pub places: Places,
    pub rides: Rides,
    /// Only on the way there.
    pub notes: Strikes,
    /// All places of automated controls have come by this block that were asked for with this
    /// number. Stays on this side.
    pub told: u64,
}
/// Controls that move within a block, in the order of their samples. Each goes to a place
/// between the least and the most that it has in the plug-in by then.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rides {
    all: [(u32, u8, f32); MOVES],
    count: u8,
}
impl Rides {
    /// Returns its place among them, if there is room.
    pub fn add(&mut self, id: u32, at: usize, spot: f32) -> Option<usize> {
        let place = usize::from(self.count);
        *self.all.get_mut(place)? = (id, at as u8, spot);
        self.count += 1;
        Some(place)
    }
    /// Has this one of them go elsewhere.
    pub fn turn(&mut self, place: usize, spot: f32) {
        self.all[place].2 = spot;
    }
    pub fn all(&self) -> &[(u32, u8, f32)] {
        &self.all[..self.count.into()]
    }
    pub fn clear(&mut self) {
        self.count = 0;
    }
    /// The others, for one that is not to hear of these.
    pub fn without(&self, ids: &[u32]) -> Self {
        let mut own = Self::default();
        for &(id, at, spot) in self.all().iter().filter(|m| !ids.contains(&m.0)) {
            own.add(id, at.into(), spot);
        }
        own
    }
}
/// Where the samples of a block lie in the session. Each place counts from its sample up
/// to the next one. Without any they lie nowhere.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Places {
    all: [(u8, Spot); SPOTS],
    count: u8,
}
impl Places {
    pub fn clear(&mut self) {
        self.count = 0;
    }
    pub fn note(&mut self, at: usize, spot: Spot) {
        let same = self.all().last().is_some_and(|l| usize::from(l.0) == at);
        match usize::from(self.count) {
            _ if same => {}
            SPOTS => self.all.rotate_left(1),
            _ => self.count += 1,
        }
        self.all[usize::from(self.count) - 1] = (at as u8, spot);
    }
    pub fn all(&self) -> &[(u8, Spot)] {
        &self.all[..self.count.into()]
    }
    /// The block in pieces that each go on from one place, as samples from and to.
    pub fn pieces(&self) -> impl Iterator<Item = (std::ops::Range<usize>, Option<Spot>)> + use<> {
        let own = *self;
        let first = own.all().first().map_or(BLOCK, |p| p.0.into());
        let ahead = (first > 0).then_some((0..first, None));
        let count = usize::from(own.count);
        ahead.into_iter().chain((0..count).map(move |n| {
            let (at, spot) = own.all[n];
            let next = if n + 1 < count {
                own.all[n + 1].0.into()
            } else {
                BLOCK
            };
            (usize::from(at)..next, Some(spot))
        }))
    }
}
impl Default for Block {
    fn default() -> Self {
        Self {
            number: u64::MAX,
            turn: 0,
            audio: [[0.; 2]; BLOCK],
            key: None,
            places: Places::default(),
            rides: Rides::default(),
            notes: Strikes::default(),
            told: 0,
        }
    }
}
/// How the plug-in's own window is to be shown.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Show {
    /// Every opening and closing has one, and each is larger than the last.
    pub number: u64,
    pub title: String,
    /// The window of Bro Tools that it floats above, as its system numbers it. Zero if
    /// nobody knows that.
    pub above: u64,
    /// How much larger than usual everything is on this screen.
    pub scale: f32,
    /// Where it is to be, as `Answer::Stands` has told of another one.
    pub at: Option<[i32; 2]>,
}
/// How it stands with that window.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Pane {
    #[default]
    Closed,
    /// It was asked for.
    Coming,
    Open,
    /// There is none, and this is why.
    None(String),
}
/// What a hand does in that window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HandMove {
    /// It is on this control now.
    On(u32),
    To(u32, f64),
    Off(u32),
    /// Whatever it was on, it has let go.
    AllOff,
}
// Nearly all of them are audio.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    Open {
        version: u16,
        rate: u32,
        /// For a file, where nobody waits for the audio.
        offline: bool,
        /// Its key input has a source.
        keyed: bool,
        id: String,
        /// What it said earlier that it wants to be given back.
        state: Option<Arc<[u8]>>,
        /// Where its controls stand from the start, but for those that stand where
        /// the plug-in has them.
        values: Vec<(u32, f64)>,
    },
    Audio(Block),
    /// Counts from the next block on. The number of the edit comes last.
    Set(u32, f64, u64),
    /// What the plug-in wants to be given back is asked for, with this number.
    Save(u64),
    /// Nobody plays it any more. It says its state once more, and ends.
    End,
    /// Opens its own window, or brings it to the front.
    Show(Show),
    /// Closes that. It is answered with the same number, whether there was one or not.
    Hide(u64),
    /// What a hand did to this control was refused, so it goes back at once.
    Fix(u32),
    /// Another plays it from the next block on. What automation has moved goes back.
    Anew,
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
        /// Controls that were left out, as they make no sense.
        omitted: u32,
        /// What its key input is called, if it has one.
        accepts_notes: bool,
        key: Option<String>,
        knobs: Vec<Knob>,
    },
    /// It cannot be opened, or cannot go on, and this is why.
    Refused(String),
    Audio(Block),
    /// The plug-in wants another delay, which takes a new start. No audio follows.
    Latency(u32),
    Tail(u32),
    /// The plug-in has moved a control by itself, once it had all up to this edit.
    Moved(u32, f64, u64),
    /// Answers `Save` with its number, and all with a lower one. It is zero if the
    /// plug-in changed by itself.
    Saved(u64, Saved),
    /// All controls anew, as they are others now.
    Knobs(Vec<Knob>),
    /// Its own window has come or gone.
    Window(u64, Pane),
    /// A hand has moved something in there.
    Hand(HandMove),
    /// What a file has, see `clap::Told`.
    Told(Arc<[u8]>),
    /// Its window is there, by the count of the system.
    Stands([i32; 2]),
    /// The state is said, and the helper ends.
    Done,
}

/// Writes a message at once, through a buffer that is used again.
fn send(to: &mut impl Write, kind: u8, fill: impl FnOnce(&mut Vec<u8>)) -> Result<()> {
    let mut all = Vec::with_capacity(5 + (WHOLE + KEY).max(HEAD + PART));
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
/// Always as long, however many there are.
fn put_rides(all: &mut Vec<u8>, rides: &Rides) {
    let end = all.len() + RIDES;
    all.push(rides.count);
    for (id, at, spot) in rides.all() {
        all.extend(id.to_le_bytes());
        all.push(*at);
        all.extend(spot.to_le_bytes());
    }
    all.resize(end, 0);
}
/// Always as long, however many there are.
fn put_notes(all: &mut Vec<u8>, notes: &Strikes) {
    let end = all.len() + NOTES;
    all.push(notes.all().len() as u8);
    notes.all().iter().for_each(|n| n.write(all));
    all.resize(end, 0);
}
/// Always as long, whatever of it counts.
fn put_places(all: &mut Vec<u8>, places: &Places) {
    let end = all.len() + PLACES;
    all.push(places.count);
    for (at, spot) in places.all() {
        let turns = [spot.plays, spot.records, spot.cycle.is_some()];
        all.push(*at);
        all.extend(spot.frame.to_le_bytes());
        for x in [spot.quarter, spot.tempo, spot.bar] {
            all.extend(x.to_le_bytes());
        }
        all.extend((spot.bars as i32).to_le_bytes());
        all.push(spot.count);
        all.push(spot.unit.trailing_zeros() as u8);
        all.push((0..3).map(|n| u8::from(turns[n]) << n).sum());
        for (frame, quarter) in spot.cycle.unwrap_or_default() {
            all.extend(frame.to_le_bytes());
            all.extend(quarter.to_le_bytes());
        }
    }
    all.resize(end, 0);
}
/// For whoever reads what went wrong, and only that.
fn short(text: &str) -> &[u8] {
    &text.as_bytes()[..text.floor_char_boundary(TEXT)]
}
/// A text that something follows, and that is only shown.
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
        self.samples(12, &mut block.audio)?;
        Ok(block)
    }
    fn samples(&self, from: usize, to: &mut [Frame; BLOCK]) -> Result<()> {
        for (n, x) in to.iter_mut().flatten().enumerate() {
            *x = f32::from_le_bytes(self.part(from + n * 4)?);
            // So small that nobody hears it, and slow to reckon with.
            if x.is_subnormal() {
                *x = 0.;
            }
        }
        Ok(())
    }
    /// The sound of a key input, if there is any behind here.
    fn key(&self, from: usize) -> Result<Option<[Frame; BLOCK]>> {
        if self.0.len() == from {
            return Ok(None);
        }
        let mut key = [[0.; 2]; BLOCK];
        self.samples(from, &mut key)?;
        Ok(Some(key))
    }
    fn rides(&self, from: usize) -> Result<Rides> {
        let [count] = self.part(from)?;
        let mut own = Rides::default();
        for n in 0..usize::from(count) {
            let at = from + 1 + n * MOVE;
            let id = u32::from_le_bytes(self.part(at)?);
            let [place] = self.part(at + 4)?;
            let spot = f32::from_le_bytes(self.part(at + 5)?);
            let last = own.all().last().map_or(0, |m| m.1);
            let good = (0. ..=1.).contains(&spot) && (last..BLOCK as u8).contains(&place);
            if !good || own.add(id, place.into(), spot).is_none() {
                return Err("a move of a control makes no sense".into());
            }
        }
        Ok(own)
    }
    fn notes(&self, from: usize) -> Result<Strikes> {
        let [count] = self.part(from)?;
        let mut own = Strikes::default();
        let mut last = 0;
        for n in 0..usize::from(count) {
            let one = Strike::read(&self.part(from + 1 + n * Strike::BYTES)?);
            let one = one.filter(|s| s.at >= last && own.add(*s));
            last = one.ok_or("a note makes no sense")?.at;
        }
        Ok(own)
    }
    fn places(&self) -> Result<Places> {
        let [count] = self.part(AUDIO)?;
        if usize::from(count) > SPOTS {
            return Err("a block has too many places".into());
        }
        let mut own = Places {
            count,
            ..Places::default()
        };
        for (n, (place, spot)) in own.all[..count.into()].iter_mut().enumerate() {
            let from = AUDIO + 1 + n * SPOT;
            let whole = |at: usize| self.part(from + at).map(i64::from_le_bytes);
            let real = |at: usize| match self.part(from + at).map(f64::from_le_bytes) {
                Ok(x) if !x.is_finite() => Err("a place is no number".into()),
                other => other,
            };
            let [at, own] = [0, 39].map(|n| self.part::<1>(from + n).map(|b| b[0]));
            let [count, unit] = self.part(from + 37)?;
            let (at, own) = (at?, own?);
            if usize::from(at) >= BLOCK || unit > 16 {
                return Err("a place makes no sense".into());
            }
            *place = at;
            *spot = Spot {
                frame: whole(1)?,
                quarter: real(9)?,
                tempo: real(17)?,
                bar: real(25)?,
                bars: i32::from_le_bytes(self.part(from + 33)?).into(),
                count,
                unit: 1 << unit,
                plays: own & 1 != 0,
                records: own & 2 != 0,
                cycle: match own & 4 {
                    0 => None,
                    _ => Some([(whole(40)?, real(48)?), (whole(56)?, real(64)?)]),
                },
            };
        }
        match own.all().is_sorted_by(|a, b| a.0 < b.0) {
            true => Ok(own),
            false => Err("the places of a block are out of order".into()),
        }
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
        let mut room = Room::default();
        while at < self.0.len() {
            if all.len() == KNOBS {
                return Err("a plug-in has too many controls".into());
            }
            let number = |n: usize| self.part(at + 5 + 8 * n).map(f64::from_le_bytes);
            let (name, next) = self.name(at + 37, NAME)?;
            let (group, next) = self.name(next, NAME)?;
            let (unit, next) = self.name(next, UNIT)?;
            let mut words = Words {
                unit,
                names: vec![],
            };
            let count = u16::from_le_bytes(self.part(next)?);
            let mut next = next + 2;
            for _ in 0..count {
                let value = self.part(next).map(f64::from_le_bytes)?;
                let (name, end) = self.name(next + 8, STEP)?;
                if !room.takes(name.len()) {
                    return Err("a plug-in names too many steps".into());
                }
                words.names.push((value, name));
                next = end;
            }
            let knob = Knob {
                id: u32::from_le_bytes(self.part(at)?),
                name,
                group,
                least: number(0)?,
                most: number(1)?,
                start: number(2)?,
                now: number(3)?,
                kind: Kind::of(self.part::<1>(at + 4)?[0])?,
                words,
            };
            all.push(knob);
            at = next;
        }
        match are_sound(&all) {
            true => Ok(all),
            false => Err("a control has numbers that make no sense".into()),
        }
    }
    fn place(&self, at: usize) -> Result<[i32; 2]> {
        let [x, y] = [at, at + 4].map(|n| self.part(n).map(i32::from_le_bytes));
        Ok([x?, y?])
    }
    fn latency(&self, at: usize) -> Result<u32> {
        let late = u32::from_le_bytes(self.part(at)?);
        match late <= LATEST {
            true => Ok(late),
            false => Err(format!("a delay of {late} frames is too long").into()),
        }
    }
}
fn put_knobs(all: &mut Vec<u8>, knobs: &[Knob]) {
    let mut room = Room::default();
    for knob in knobs {
        all.extend(knob.id.to_le_bytes());
        all.push(knob.kind.bits());
        let numbers = [knob.least, knob.most, knob.start, knob.now];
        all.extend(numbers.iter().flat_map(|x| x.to_le_bytes()));
        put_name(all, &knob.name, NAME);
        put_name(all, &knob.group, NAME);
        put_name(all, &knob.words.unit, UNIT);
        let fits = |n: &&(f64, String)| room.takes(n.1.floor_char_boundary(STEP));
        let names = knob.words.names.iter().take(usize::from(u16::MAX));
        let names = names.take_while(fits).collect::<Vec<_>>();
        all.extend((names.len() as u16).to_le_bytes());
        for (value, name) in names {
            all.extend(value.to_le_bytes());
            put_name(all, name, STEP);
        }
    }
}
impl Ask {
    /// Whether it can be sent at all. Ask before starting a helper for it.
    pub fn check(id: &str, state: Option<&[u8]>, values: usize) -> Result<()> {
        if id.len() > TEXT {
            return Err("the name of the plug-in and its file is too long".into());
        }
        if state.is_some_and(|s| s.len() > STATE) {
            return Err("the state of the plug-in is too large".into());
        }
        if values > KNOBS {
            return Err(format!("{values} controls are set, and {KNOBS} are the most").into());
        }
        Ok(())
    }
    pub fn write(&self, to: &mut impl Write) -> Result<()> {
        match self {
            Self::Open {
                version,
                rate,
                offline,
                keyed,
                id,
                state,
                values,
            } => {
                Self::check(id, state.as_deref(), values.len())?;
                send(to, 1, |all| {
                    all.extend(version.to_le_bytes());
                    all.extend(rate.to_le_bytes());
                    all.push(u8::from(*offline) | u8::from(*keyed) << 1);
                    put_name(all, id, TEXT);
                    all.push(state.is_some().into());
                    if let Some(state) = state {
                        all.extend((state.len() as u32).to_le_bytes());
                        all.extend(&**state);
                    }
                    values.iter().for_each(|v| put_value(all, *v));
                })
            }
            Self::Audio(block) => send(to, 2, |all| {
                put_audio(all, block);
                put_places(all, &block.places);
                put_rides(all, &block.rides);
                put_notes(all, &block.notes);
                let key = block.key.iter().flatten().flatten();
                all.extend(key.flat_map(|x| x.to_le_bytes()));
            }),
            Self::Set(id, value, edit) => send(to, 3, |all| {
                put_value(all, (*id, *value));
                all.extend(edit.to_le_bytes());
            }),
            Self::Save(number) => send(to, 4, |all| all.extend(number.to_le_bytes())),
            Self::End => send(to, 5, |_| {}),
            Self::Show(show) => send(to, 6, |all| {
                all.extend(show.number.to_le_bytes());
                all.extend(show.above.to_le_bytes());
                all.extend(show.scale.to_le_bytes());
                all.push(show.at.is_some().into());
                let at = show.at.unwrap_or_default();
                all.extend(at.iter().flat_map(|n| n.to_le_bytes()));
                all.extend(short(&show.title));
            }),
            Self::Hide(number) => send(to, 7, |all| all.extend(number.to_le_bytes())),
            Self::Anew => send(to, 8, |_| {}),
            Self::Fix(id) => send(to, 9, |all| all.extend(id.to_le_bytes())),
        }
    }
    pub fn read(from: &mut impl Read) -> Result<Self> {
        let fits = |kind, length| match kind {
            1 => (10..=14 + TEXT + STATE + KNOBS * SET).contains(&length),
            2 => [0, KEY].contains(&length.wrapping_sub(WHOLE)),
            3 => length == EDIT,
            4 => length == 8,
            5 | 8 => length == 0,
            6 => (29..=29 + TEXT).contains(&length),
            7 => length == 8,
            9 => length == 4,
            _ => false,
        };
        let (kind, body) = Body::read(from, fits)?;
        Ok(match kind {
            1 => {
                let (id, end) = body.name(7, TEXT)?;
                let (state, end) = body.state(end)?;
                let rest = body.0.len() - end;
                if !rest.is_multiple_of(SET) || rest / SET > KNOBS {
                    return Err("a message has too many controls, or is cut short".into());
                }
                let values = (end..body.0.len()).step_by(SET);
                Self::Open {
                    version: u16::from_le_bytes(body.part(0)?),
                    rate: u32::from_le_bytes(body.part(2)?),
                    offline: body.part::<1>(6)?[0] & 1 != 0,
                    keyed: body.part::<1>(6)?[0] & 2 != 0,
                    id,
                    state,
                    values: values.map(|at| body.value(at)).collect::<Result<_>>()?,
                }
            }
            2 => Self::Audio(Block {
                key: body.key(WHOLE)?,
                notes: body.notes(AUDIO + PLACES + RIDES)?,
                places: body.places()?,
                rides: body.rides(AUDIO + PLACES)?,
                ..body.audio()?
            }),
            4 => Self::Save(u64::from_le_bytes(body.part(0)?)),
            5 => Self::End,
            6 => {
                let scale = f32::from_le_bytes(body.part(16)?);
                Self::Show(Show {
                    number: u64::from_le_bytes(body.part(0)?),
                    above: u64::from_le_bytes(body.part(8)?),
                    scale: if scale.is_finite() {
                        scale.clamp(0.5, 8.)
                    } else {
                        1.
                    },
                    at: (body.part::<1>(20)? != [0])
                        .then(|| body.place(21))
                        .transpose()?,
                    title: body.text(29)?,
                })
            }
            7 => Self::Hide(u64::from_le_bytes(body.part(0)?)),
            8 => Self::Anew,
            9 => Self::Fix(u32::from_le_bytes(body.part(0)?)),
            _ => {
                let (id, value) = body.value(0)?;
                Self::Set(id, value, u64::from_le_bytes(body.part(SET)?))
            }
        })
    }
}
/// A long answer on its way.
pub struct Long {
    what: u8,
    number: u64,
    body: Arc<[u8]>,
    at: usize,
}
/// The most that a long answer of this kind may have.
fn most(what: u8) -> Option<usize> {
    [STATE, TEXT, 0, LIST, SAYS].get(usize::from(what)).copied()
}
/// The body of a list of controls. None if they make no sense or are too many.
pub(crate) fn listed(knobs: &[Knob]) -> Option<Arc<[u8]>> {
    let mut all = vec![];
    if are_sound(knobs) {
        put_knobs(&mut all, knobs);
    }
    (all.len() <= LIST && (knobs.is_empty() || !all.is_empty())).then(|| all.into())
}
impl Long {
    pub(crate) fn listed(body: Arc<[u8]>) -> Self {
        Self {
            what: 3,
            number: 0,
            body,
            at: 0,
        }
    }
    /// Writes its next part. Returns whether that was the last.
    pub fn step(&mut self, to: &mut impl Write) -> Result<bool> {
        let end = self.body.len().min(self.at + PART);
        let last = end == self.body.len();
        send(to, 5, |all| {
            all.extend([self.what, last.into()]);
            all.extend(self.number.to_le_bytes());
            all.extend(&self.body[self.at..end]);
        })?;
        self.at = end;
        Ok(last)
    }
}
impl Answer {
    /// Those that can be long, to be written part by part.
    pub fn long(&self) -> Result<Option<Long>> {
        let (what, number, body): (_, _, Arc<[u8]>) = match self {
            Self::Saved(number, Saved::State(state)) => (0, *number, state.clone()),
            Self::Saved(number, Saved::Failed(why)) => (1, *number, short(why).into()),
            Self::Saved(number, Saved::Nothing) => (2, *number, [].into()),
            Self::Knobs(knobs) => {
                if !are_sound(knobs) {
                    return Err("the controls make no sense".into());
                }
                let mut all = vec![];
                put_knobs(&mut all, knobs);
                (3, 0, all.into())
            }
            Self::Told(all) => (4, 0, all.clone()),
            _ => return Ok(None),
        };
        if most(what).is_none_or(|most| body.len() > most) {
            return Err("an answer is too long".into());
        }
        Ok(Some(Long {
            what,
            number,
            body,
            at: 0,
        }))
    }
    pub fn write(&self, to: &mut impl Write) -> Result<()> {
        if let Some(mut long) = self.long()? {
            while !long.step(to)? {}
            return Ok(());
        }
        match self {
            Self::Ready {
                version,
                latency,
                tail,
                omitted,
                accepts_notes,
                key,
                knobs,
            } => {
                if !are_sound(knobs) {
                    return Err("the controls make no sense".into());
                }
                send(to, 1, |all| {
                    all.extend(version.to_le_bytes());
                    for n in [latency, tail, omitted] {
                        all.extend(n.to_le_bytes());
                    }
                    all.push(u8::from(*accepts_notes));
                    put_name(all, key.as_deref().unwrap_or_default(), TEXT);
                    put_knobs(all, knobs);
                })
            }
            Self::Refused(why) => send(to, 2, |all| all.extend(short(why))),
            Self::Audio(block) => send(to, 3, |all| put_audio(all, block)),
            Self::Latency(late) => send(to, 4, |all| all.extend(late.to_le_bytes())),
            Self::Tail(tail) => send(to, 6, |all| all.extend(tail.to_le_bytes())),
            Self::Moved(id, value, edit) => send(to, 7, |all| {
                put_value(all, (*id, *value));
                all.extend(edit.to_le_bytes());
            }),
            Self::Window(number, pane) => send(to, 9, |all| {
                all.extend(number.to_le_bytes());
                let (kind, why) = match pane {
                    Pane::Closed => (0, ""),
                    Pane::Coming => (1, ""),
                    Pane::Open => (2, ""),
                    Pane::None(why) => (3, why.as_str()),
                };
                all.push(kind);
                all.extend(short(why));
            }),
            Self::Hand(hand) => send(to, 10, |all| {
                let (kind, id, value) = match *hand {
                    HandMove::On(id) => (0, id, 0.),
                    HandMove::To(id, value) => (1, id, value),
                    HandMove::Off(id) => (2, id, 0.),
                    HandMove::AllOff => (3, 0, 0.),
                };
                all.push(kind);
                put_value(all, (id, value));
            }),
            Self::Stands(at) => send(to, 11, |all| {
                all.extend(at.iter().flat_map(|n| n.to_le_bytes()));
            }),
            _ => send(to, 8, |_| {}),
        }
    }
}
/// Reads answers, and puts long ones together again.
#[derive(Default)]
pub struct Inbox(Option<(u8, u64, Vec<u8>)>);
impl Inbox {
    pub fn read(&mut self, from: &mut impl Read) -> Result<Answer> {
        loop {
            let fits = |kind, length| match kind {
                1 => (17..=17 + TEXT + LIST).contains(&length),
                2 => length <= TEXT,
                3 => length == AUDIO,
                4 | 6 => length == 4,
                5 => (HEAD..=HEAD + PART).contains(&length),
                7 => length == EDIT,
                8 => length == 0,
                9 => (9..=9 + TEXT).contains(&length),
                10 => length == 1 + SET,
                11 => length == 8,
                _ => false,
            };
            let (kind, body) = Body::read(from, fits)?;
            return Ok(match kind {
                1 => {
                    let (key, end) = body.name(15, TEXT)?;
                    Answer::Ready {
                        version: u16::from_le_bytes(body.part(0)?),
                        latency: body.latency(2)?,
                        tail: u32::from_le_bytes(body.part(6)?),
                        omitted: u32::from_le_bytes(body.part(10)?),
                        accepts_notes: match body.part::<1>(14)? {
                            [0] => false,
                            [1] => true,
                            _ => return Err("invalid note input flag".into()),
                        },
                        key: Some(key).filter(|k| !k.is_empty()),
                        knobs: body.knobs(end)?,
                    }
                }
                2 => Answer::Refused(body.text(0)?),
                3 => Answer::Audio(body.audio()?),
                4 => Answer::Latency(body.latency(0)?),
                6 => Answer::Tail(u32::from_le_bytes(body.part(0)?)),
                7 => {
                    let (id, value) = body.value(0)?;
                    Answer::Moved(id, value, u64::from_le_bytes(body.part(SET)?))
                }
                8 => Answer::Done,
                11 => Answer::Stands(body.place(0)?),
                9 => {
                    let pane = match body.part(8)? {
                        [0] => Pane::Closed,
                        [1] => Pane::Coming,
                        [2] => Pane::Open,
                        _ => Pane::None(body.text(9)?),
                    };
                    Answer::Window(u64::from_le_bytes(body.part(0)?), pane)
                }
                10 => {
                    let (id, value) = body.value(1)?;
                    Answer::Hand(match body.part(0)? {
                        [0] => HandMove::On(id),
                        [1] => HandMove::To(id, value),
                        [2] => HandMove::Off(id),
                        _ => HandMove::AllOff,
                    })
                }
                _ => match self.take(&body)? {
                    Some(whole) => whole,
                    None => continue,
                },
            });
        }
    }
    /// Adds a part, and returns the whole if it was the last.
    fn take(&mut self, body: &Body) -> Result<Option<Answer>> {
        let [what, last] = body.part(0)?;
        let number = u64::from_le_bytes(body.part(2)?);
        let (_, _, all) = match &mut self.0 {
            Some(old) if (old.0, old.1) == (what, number) => old,
            Some(_) => return Err("two long answers are mixed up".into()),
            None => self.0.insert((what, number, vec![])),
        };
        let part = &body.0[HEAD..];
        if last > 1 || most(what).is_none_or(|most| all.len() + part.len() > most) {
            return Err("a long answer makes no sense".into());
        }
        // Only the last may be short, or it would never come to an end.
        if last == 0 && part.len() < PART {
            return Err("a part of an answer is too short".into());
        }
        all.extend(part);
        if last == 0 {
            return Ok(None);
        }
        let all = self.0.take().map(|own| own.2).unwrap_or_default();
        Ok(Some(match what {
            0 => Answer::Saved(number, Saved::State(all.into())),
            1 => Answer::Saved(number, Saved::Failed(Body(all).text(0)?)),
            2 => Answer::Saved(number, Saved::Nothing),
            3 => Answer::Knobs(Body(all).knobs(0)?),
            _ => Answer::Told(all.into()),
        }))
    }
}
pub fn greeted(from: &mut impl Read) -> Result<()> {
    let mut first = [0; GREETING.len()];
    from.read_exact(&mut first)?;
    match first == GREETING {
        true => Ok(()),
        false => Err("the helper does not greet".into()),
    }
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
    fn knob(id: u32) -> Knob {
        Knob {
            id,
            name: "Größe".into(),
            group: "Amp/Low".into(),
            least: -1.,
            most: 4.,
            start: 0.5,
            now: 0.75,
            kind: Kind {
                automated: true,
                ..Kind::default()
            },
            words: Words {
                unit: "dB".into(),
                names: vec![(0., "Nähe".into())],
            },
        }
    }
    fn ready(knobs: Vec<Knob>) -> Answer {
        Answer::Ready {
            version: 9,
            latency: LATEST,
            tail: u32::MAX,
            omitted: 3,
            accepts_notes: true,
            key: Some("Side Chain".into()),
            knobs,
        }
    }
    fn open(id: &str, state: Option<usize>, values: usize) -> Ask {
        Ask::Open {
            version: VERSION,
            rate: 48_000,
            offline: true,
            keyed: true,
            id: id.into(),
            state: state.map(|n| vec![7; n].into()),
            values: (0..values as u32).map(|n| (n, -0.25)).collect(),
        }
    }
    #[test]
    fn a_control_keeps_to_what_it_can_be() {
        let mut own = knob(1);
        let all = [-2., 0.6, 9., f64::NAN].map(|x| own.fits(x));
        assert_eq!(all, [-1., 0.6, 4., 0.5]);
        // In whole numbers between 0.5 and 2.5 there are one and two.
        own.kind.steps = true;
        (own.least, own.most, own.start, own.now) = (0.5, 2.5, 1., 2.);
        assert!(own.is_sound());
        assert_eq!([0., 1.4, 1.6, 9.].map(|x| own.fits(x)), [1., 1., 2., 2.]);
        let with = |change: fn(&mut Knob)| {
            let mut own = own.clone();
            change(&mut own);
            own
        };
        let wrong = [
            with(|k| k.id = u32::MAX),
            with(|k| (k.least, k.most) = (1.2, 1.8)),
            with(|k| k.start = 1.5),
            with(|k| k.now = 3.),
            with(|k| k.least = f64::NAN),
            with(|k| (k.least, k.most) = (2., 1.)),
        ];
        for wrong in wrong {
            assert!(!wrong.is_sound(), "{wrong:?}");
            assert!(ready(vec![wrong]).write(&mut vec![]).is_err());
        }
        assert!(are_sound(&[knob(1), knob(2)]) && !are_sound(&[knob(1), knob(1)]));
        // A helper that does not keep to it is not listened to either.
        let mut all = vec![];
        ready(vec![knob(1), knob(2)]).write(&mut all).unwrap();
        // Behind the numbers and the name of the key input.
        let flag = 5 + 14;
        let first = flag + 1 + 2 + "Side Chain".len();
        let second = first + (all.len() - first) / 2;
        for (at, byte) in [(flag, 2), (second, 1), (first, 255), (first + 4, 16)] {
            let mut all = all.clone();
            all[at] = byte;
            if byte == 255 {
                all[first..first + 4].fill(255);
            }
            assert!(Inbox::default().read(&mut &all[..]).is_err(), "{at}");
        }
    }
    #[test]
    fn values_of_a_session_go_by_the_rule_for_a_hand() {
        let mut shows = knob(3);
        shows.kind.shows = true;
        let mut steps = knob(4);
        (steps.kind.steps, steps.start, steps.now) = (true, 1., 1.);
        let knobs = [knob(2), shows, steps];
        let values = [(4, 2.6), (9, 1.), (3, 1.), (2, 99.)];
        assert_eq!(accepted(&knobs, &values), [(4, 3.), (2, 4.)]);
    }
    #[test]
    fn what_is_said_is_understood() -> Result<()> {
        let asks = [
            open("test/half", None, 2),
            open("", Some(3), 1),
            open("a", Some(0), 0),
            // As much as there may be of everything.
            open(&"x".repeat(TEXT), Some(STATE), KNOBS),
            Ask::Audio(block()),
            Ask::Set(3, 0.5, 9),
            Ask::Save(u64::MAX),
            Ask::End,
        ];
        let mut all = vec![];
        asks.iter().try_for_each(|a| a.write(&mut all))?;
        let mut from = &all[..];
        for a in &asks {
            assert!(Ask::read(&mut from)? == *a);
        }
        assert!(from.is_empty());
        let answers = [
            ready((0..KNOBS as u32).map(knob).collect()),
            Answer::Refused("no".into()),
            Answer::Audio(block()),
            Answer::Latency(3),
            Answer::Tail(9),
            Answer::Moved(4, -1.5, 7),
            Answer::Saved(0, Saved::Nothing),
            Answer::Saved(1, Saved::State([].into())),
            Answer::Saved(2, Saved::State(vec![1; PART].into())),
            Answer::Saved(u64::MAX, Saved::State(vec![9; STATE].into())),
            Answer::Saved(3, Saved::Failed("full".into())),
            Answer::Knobs(vec![knob(1), knob(2)]),
            Answer::Told([1, 2].into()),
            Answer::Done,
        ];
        all.clear();
        answers.iter().try_for_each(|a| a.write(&mut all))?;
        let (mut from, mut inbox) = (&all[..], Inbox::default());
        for a in &answers {
            assert!(inbox.read(&mut from)? == *a);
        }
        // Only what somebody reads who wonders what went wrong gets shorter.
        all.clear();
        Answer::Refused("ä".repeat(TEXT)).write(&mut all)?;
        let read = Inbox::default().read(&mut &all[..])?;
        assert_eq!(read, Answer::Refused("ä".repeat(TEXT / 2)));
        Ok(())
    }
    #[test]
    fn too_much_is_an_error_before_anything_is_sent() {
        for (id, state, values, why) in [
            (TEXT + 1, None, 0, "too long"),
            (1, Some(STATE + 1), 0, "too large"),
            (1, None, KNOBS + 1, "are the most"),
        ] {
            let mut all = vec![];
            let told = open(&"x".repeat(id), state, values).write(&mut all);
            assert!(told.unwrap_err().to_string().contains(why));
            assert!(all.is_empty());
        }
        let mut all = vec![];
        let big = Answer::Saved(1, Saved::State(vec![0; STATE + 1].into()));
        assert!(big.write(&mut all).is_err() && all.is_empty());
        let many = (0..=KNOBS as u32).map(knob).collect();
        assert!(ready(many).write(&mut all).is_err() && all.is_empty());
        // One control more than there may be, hidden in the room for a state.
        open("", None, KNOBS).write(&mut all).unwrap();
        all.extend([0; SET]);
        let length = (all.len() - 5) as u32;
        all[1..5].copy_from_slice(&length.to_le_bytes());
        let told = Ask::read(&mut &all[..]).unwrap_err().to_string();
        assert!(told.contains("too many"), "{told}");
    }
    #[test]
    fn audio_passes_between_the_parts_of_a_state() -> Result<()> {
        let state = Answer::Saved(5, Saved::State(vec![3; PART * 3 + 1].into()));
        let mut long = state.long()?.unwrap();
        let mut all = vec![];
        let mut parts = 1;
        while !long.step(&mut all)? {
            Answer::Audio(block()).write(&mut all)?;
            parts += 1;
        }
        assert_eq!(parts, 4);
        let (mut from, mut inbox) = (&all[..], Inbox::default());
        for _ in 0..3 {
            assert_eq!(inbox.read(&mut from)?, Answer::Audio(block()));
        }
        assert_eq!(inbox.read(&mut from)?, state);
        // Another long one in between makes no sense, and neither does one that
        // grows without an end.
        let part = |what: u8, number: u64, last: u8, size: usize| {
            let mut all = vec![];
            send(&mut all, 5, |all| {
                all.extend([what, last]);
                all.extend(number.to_le_bytes());
                all.resize(5 + HEAD + size, 0);
            })
            .unwrap();
            all
        };
        for wrong in [
            [part(0, 1, 0, PART), part(0, 2, 1, 1)].concat(),
            [part(0, 1, 0, PART), part(3, 1, 1, 0)].concat(),
            part(0, 1, 0, 1),
            part(0, 1, 2, 1),
            part(9, 1, 1, 0),
            part(2, 1, 1, 1),
            part(0, 1, 0, PART).repeat(STATE / PART + 1),
        ] {
            assert!(Inbox::default().read(&mut &wrong[..]).is_err());
        }
        Ok(())
    }
    #[test]
    fn what_is_too_small_to_hear_is_silence() {
        let mut small = block();
        let tiny = f32::MIN_POSITIVE / 2.;
        small.audio[0] = [tiny, -tiny];
        small.audio[1] = [f32::MIN_POSITIVE, f32::NAN];
        let mut all = vec![];
        Ask::Audio(small).write(&mut all).unwrap();
        let mut back = vec![];
        Answer::Audio(small).write(&mut back).unwrap();
        let there = Ask::read(&mut &all[..]).unwrap();
        let here = Inbox::default().read(&mut &back[..]).unwrap();
        let (Ask::Audio(there), Answer::Audio(here)) = (there, here) else {
            panic!()
        };
        for block in [there, here] {
            assert_eq!(block.audio[0], [0.; 2]);
            assert_eq!(block.audio[1][0], f32::MIN_POSITIVE);
            assert!(block.audio[1][1].is_nan());
        }
    }
    #[test]
    fn nonsense_is_refused_before_it_is_read() {
        let long = u32::MAX.to_le_bytes();
        for kind in 0..=255 {
            let head = [&[kind][..], &long].concat();
            assert!(Ask::read(&mut &head[..]).is_err());
            // Not for want of more bytes, but at once.
            let e = Inbox::default().read(&mut &head[..]).unwrap_err();
            assert!(e.to_string().contains("no sense"), "{kind} {e}");
        }
        // A state that is longer than its message, or too long.
        for long in [4, STATE as u32 + 1, u32::MAX] {
            let mut all = vec![];
            open("", Some(3), 0).write(&mut all).unwrap();
            all[14..18].copy_from_slice(&long.to_le_bytes());
            assert!(Ask::read(&mut &all[..]).is_err(), "{long}");
        }
        // Every message, cut short anywhere or with a byte changed.
        let mut all = vec![];
        Answer::Audio(block()).write(&mut all).unwrap();
        for n in 0..all.len() {
            assert!(Inbox::default().read(&mut &all[..n]).is_err(), "{n}");
        }
        for message in [
            ready(vec![knob(1)]),
            Answer::Latency(1),
            Answer::Refused("ab".into()),
            Answer::Saved(1, Saved::Nothing),
            Answer::Saved(1, Saved::Failed("ä".into())),
            Answer::Moved(1, 1., 2),
            Answer::Knobs(vec![knob(1)]),
        ] {
            let mut all = vec![];
            message.write(&mut all).unwrap();
            for n in 0..all.len() {
                for byte in 0..=255 {
                    let mut all = all.clone();
                    all[n] = byte;
                    match Inbox::default().read(&mut &all[..]) {
                        Ok(Answer::Latency(late)) => assert!(late <= LATEST),
                        Ok(Answer::Moved(_, value, _)) => assert!(value.is_finite()),
                        Ok(Answer::Ready { latency, knobs, .. }) => {
                            assert!(latency <= LATEST && are_sound(&knobs));
                        }
                        Ok(Answer::Knobs(knobs)) => assert!(are_sound(&knobs)),
                        _ => {}
                    }
                }
            }
        }
        assert!(greeted(&mut &GREETING[..]).is_ok());
        assert!(greeted(&mut &b"hello world"[..]).is_err());
    }
}
