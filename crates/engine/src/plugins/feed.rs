//! Notes and beats on their way to the plug-ins that sound them.
use super::{
    Process, TILE,
    notes::{TOGETHER, peak},
};
use crate::{
    Result, Session,
    midi::{Note, Score},
};
use std::sync::Arc;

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
    /// Channel, and a place between minus one and one.
    Bend(u8, f32),
    /// Channel, and the modulation wheel between zero and one.
    Wheel(u8, f32),
    Beat {
        first: bool,
    },
    /// All the others are only for plug-ins of others. Channel, controller and value. The pedal
    /// is one, and holds no notes here then.
    Control(u8, u8, u8),
    /// Channel, the key if it is not for all of them, and how hard it is pressed.
    Press(u8, Option<u8>, u8),
    /// Channel, and the sound.
    Program(u8, u8),
}
impl Act {
    /// What the next one of the same takes the place of.
    fn replaces(&self, old: &Self) -> bool {
        match (self, old) {
            (Self::Control(a, n, _), Self::Control(b, m, _)) => (a, n) == (b, m),
            (Self::Press(a, n, _), Self::Press(b, m, _)) => (a, n) == (b, m),
            (Self::Program(a, _), Self::Program(b, _)) => a == b,
            _ => false,
        }
    }
}
#[derive(Clone, Copy, Debug)]
pub struct Cue {
    pub frame: u64,
    pub act: Act,
}
/// Cues in order, with everything that still sounds at every `stride`th of them.
#[derive(Default)]
pub struct Timeline {
    cues: Vec<Cue>,
    marks: Vec<Held>,
    stride: usize,
    /// How many of `Held::others` there can be.
    others: usize,
}
pub type Cues = Arc<Timeline>;

/// Cues one instrument takes within so many frames.
const DENSE: usize = 1024;
const WINDOW: u64 = 64;
/// Held notes, bends and wheels at one moment.
#[derive(Clone, Default)]
struct Held {
    notes: Vec<Act>,
    bend: [f32; 16],
    wheel: [f32; 16],
    /// The last of all else, each once.
    others: Vec<Act>,
}
impl Held {
    fn take(&mut self, act: Act) {
        match act {
            Act::On { .. } => {
                // Checked while a session is prepared.
                if self.notes.len() < TOGETHER {
                    self.notes.push(act);
                }
            }
            Act::Off { id, .. } => {
                let same = |n: &Act| matches!(n, Act::On { id: other, .. } if *other == id);
                if let Some(i) = self.notes.iter().position(same) {
                    self.notes.remove(i);
                }
            }
            Act::Bend(channel, x) => self.bend[usize::from(channel & 15)] = x,
            Act::Wheel(channel, x) => self.wheel[usize::from(channel & 15)] = x,
            Act::Beat { .. } => {}
            act => match self.others.iter_mut().find(|old| act.replaces(old)) {
                Some(old) => *old = act,
                None => self.others.push(act),
            },
        }
    }
}

/// Everything an instrument on this track plays, in order.
/// It comes so many frames later, or earlier below zero. `whole` has all that is written, and
/// the pedal as it is, for plug-ins of others.
pub fn cues(
    doc: &Session,
    track: usize,
    notes: &[Note],
    score: &Score,
    later: i64,
    whole: bool,
) -> Result<Cues> {
    let most = peak(notes);
    if most > TOGETHER {
        let name = &doc.tracks[track].name;
        return Err(format!("too many notes sound at once on {name}").into());
    }
    // Marks this far apart never take more memory than the cues themselves.
    let stride = most.max(64);
    let mut out = Vec::with_capacity(notes.len() * 2);
    let place = |frame: u64| i128::from(frame) + i128::from(later);
    for (id, note) in notes.iter().enumerate().filter(|(_, n)| n.stop > n.start) {
        let id = u32::try_from(id)?;
        let on = Act::On {
            id,
            channel: note.channel,
            key: note.key,
            velocity: note.velocity,
        };
        let events = doc.tracks[track].midi.as_ref().map(|m| &m.events);
        let off = note.off.and_then(|n| events?.get(n));
        let off = off.filter(|e| matches!(e.status >> 4, 8 | 9));
        // The pedal goes along by itself, so each key ends where it was let go.
        let stop = match off.filter(|_| whole) {
            Some(off) => score.frame_at_tick(off.tick)?.clamp(note.start, note.stop),
            None => note.stop,
        };
        let release = match off {
            Some(off) if off.status >> 4 == 8 => off.data[1],
            _ => RELEASE,
        };
        out.push((place(note.start), on));
        out.push((place(stop), Act::Off { id, release }));
    }
    for event in doc.tracks[track].midi.iter().flat_map(|m| m.events.iter()) {
        let channel = event.status & 15;
        let act = match (event.status >> 4, event.data.as_slice()) {
            (14, &[low, high]) => {
                let at = i32::from(high) * 128 + i32::from(low) - 8192;
                Act::Bend(channel, (at as f32 / 8191.).max(-1.))
            }
            (11, &[1, value]) => Act::Wheel(channel, f32::from(value) / 127.),
            // Those behind it are no controllers, and end notes.
            (11, &[number @ ..120, value]) if whole => Act::Control(channel, number, value),
            (10, &[key, value]) if whole => Act::Press(channel, Some(key), value),
            (13, &[value]) if whole => Act::Press(channel, None, value),
            (12, &[program]) if whole => Act::Program(channel, program),
            _ => continue,
        };
        out.push((place(score.frame_at_tick(event.tick)?), act));
    }
    // Ends come first, so a repeated key starts afresh.
    out.sort_by_key(|&(frame, act)| {
        let order = match act {
            Act::Off { .. } => 0,
            Act::On { .. } | Act::Beat { .. } => 2,
            _ => 1,
        };
        (frame, order)
    });
    // What is ahead of the session is found there as by playing from its middle.
    let mut held = Held::default();
    let ahead = out.partition_point(|c| c.0 < 0);
    out.drain(..ahead).for_each(|c| held.take(c.1));
    // Of several moves of one controller at one moment only the last counts.
    let mut last = [None::<usize>; 32];
    let mut cues = Vec::<Cue>::with_capacity(out.len());
    for (frame, act) in out {
        let cue = Cue {
            frame: u64::try_from(frame)?,
            act,
        };
        if cues.last().is_some_and(|c| c.frame != cue.frame) {
            last = [None; 32];
        }
        let place = match cue.act {
            Act::Bend(channel, _) => usize::from(channel & 15),
            Act::Wheel(channel, _) => usize::from(channel & 15) + 16,
            _ => {
                cues.push(cue);
                continue;
            }
        };
        if let Some(i) = last[place] {
            cues[i] = cue;
        } else {
            last[place] = Some(cues.len());
            cues.push(cue);
        }
    }
    let crowd = |w: &[Cue]| w[DENSE].frame - w[0].frame < WINDOW;
    if cues.windows(DENSE + 1).any(crowd) {
        let name = &doc.tracks[track].name;
        return Err(format!("too many notes at one moment on {name}").into());
    }
    let mut marks = Vec::with_capacity(cues.len() / stride + 1);
    for (i, cue) in cues.iter().enumerate() {
        if i % stride == 0 {
            marks.push(held.clone());
        }
        held.take(cue.act);
    }
    let others = held.others.len();
    marks.push(held);
    Ok(Arc::new(Timeline {
        cues,
        marks,
        stride,
        others,
    }))
}

/// Beats and whether each opens a bar.
pub fn beats(list: &[(u64, bool)]) -> Cues {
    let mut cues = Vec::<Cue>::with_capacity(list.len());
    for &(frame, first) in list {
        // Beats closer than a frame sound once.
        if cues.last().is_none_or(|c| c.frame != frame) {
            cues.push(Cue {
                frame,
                act: Act::Beat { first },
            });
        }
    }
    Arc::new(Timeline {
        cues,
        marks: vec![],
        stride: 1,
        others: 0,
    })
}

/// How fast a key is let go if nobody says so.
pub const RELEASE: u8 = 64;
pub const NONE: u64 = u64::MAX;
/// The session frame of every sample a plug-in works on. Delayed audio takes
/// its frame numbers along, through loops too.
pub struct Times {
    line: Vec<u64>,
    at: usize,
    /// Frames that arrived since the last reset. Older ones do not count.
    valid: usize,
    pub now: [u64; TILE],
}
impl Times {
    pub fn new(late: usize) -> Self {
        Self {
            line: vec![NONE; late],
            at: 0,
            valid: 0,
            now: [NONE; TILE],
        }
    }
    pub fn enter(&mut self, from: u64, count: usize) {
        self.take((from..).take(count));
    }
    /// The same, wherever each of them comes from.
    pub fn take(&mut self, frames: impl Iterator<Item = u64>) {
        for (time, frame) in self.now.iter_mut().zip(frames) {
            if self.line.is_empty() {
                *time = frame;
                continue;
            }
            let old = std::mem::replace(&mut self.line[self.at], frame);
            self.at = (self.at + 1) % self.line.len();
            *time = if self.valid < self.line.len() {
                self.valid += 1;
                NONE
            } else {
                old
            };
        }
    }
    /// Whether both are as late.
    pub fn is_like(&self, other: &Self) -> bool {
        self.line.len() == other.line.len()
    }
    pub fn reset(&mut self) {
        self.valid = 0;
    }
}
/// Follows what a plug-in plays.
pub struct Feed {
    cues: Cues,
    next: usize,
    last: u64,
    times: Times,
    held: Held,
    /// Frames since the last jump, and where it led. Repeats shorter than the
    /// window stay silent.
    ran: u64,
    entry: u64,
    idle: bool,
    /// Nothing starts from this frame on, and what sounds is let go.
    pub until: u64,
    over: bool,
}
impl Feed {
    pub fn new(late: usize) -> Self {
        Self {
            cues: Arc::default(),
            next: 0,
            last: NONE,
            times: Times::new(late),
            held: Held {
                notes: Vec::with_capacity(TOGETHER),
                ..Held::default()
            },
            ran: 0,
            entry: NONE,
            idle: false,
            until: NONE,
            over: false,
        }
    }
    /// What it plays from now on. Call ahead of playback.
    pub fn attach(&mut self, cues: &Cues) {
        self.held.others.reserve(cues.others);
        self.cues = cues.clone();
    }
    /// Find what sounds just before this frame. Returns whether there can be
    /// anything.
    fn find(&mut self, time: u64) -> bool {
        let line = &self.cues;
        self.next = line.cues.partition_point(|c| c.frame < time);
        let Some(mark) = line.marks.get(self.next / line.stride.max(1)) else {
            return false;
        };
        self.held.notes.clear();
        self.held.notes.extend_from_slice(&mark.notes);
        (self.held.bend, self.held.wheel) = (mark.bend, mark.wheel);
        self.held.others.clear();
        self.held.others.extend_from_slice(&mark.others);
        for cue in &line.cues[self.next / line.stride * line.stride..self.next] {
            self.held.take(cue.act);
        }
        true
    }
    /// Take up what sounds at this frame.
    fn chase(&mut self, time: u64, to: &mut dyn Process) {
        if !self.find(time) {
            return;
        }
        // Notes that end right here do not start again.
        while let Some(cue) = self.cues.cues.get(self.next)
            && cue.frame == time
            && matches!(cue.act, Act::Off { .. })
        {
            self.held.take(cue.act);
            self.next += 1;
        }
        for act in &self.held.others {
            to.cue(*act);
        }
        for channel in 0..16u8 {
            let i = usize::from(channel);
            if self.held.bend[i] != 0. {
                to.cue(Act::Bend(channel, self.held.bend[i]));
            }
            if self.held.wheel[i] != 0. {
                to.cue(Act::Wheel(channel, self.held.wheel[i]));
            }
        }
        if to.sustains() {
            for note in &self.held.notes {
                to.cue(*note);
            }
        }
    }
    pub fn enter(&mut self, from: u64, count: usize) {
        self.times.enter(from, count);
    }
    /// Pass on what happens at this sample.
    pub fn play(&mut self, at: usize, to: &mut dyn Process) {
        let time = self.times.now[at];
        if time == NONE {
            return;
        }
        let fresh = self.last == NONE;
        let over = time >= self.until;
        if over {
            if !fresh && time != self.last + 1 {
                to.hush();
            } else if !self.over && self.find(self.until) {
                for note in &self.held.notes {
                    if let Act::On { id, .. } = *note {
                        to.cue(Act::Off {
                            id,
                            release: RELEASE,
                        });
                    }
                }
                for act in &self.held.others {
                    if let Act::Control(channel, 64, 1..) = *act {
                        to.cue(Act::Control(channel, 64, 0));
                    }
                }
            }
            (self.last, self.over) = (time, true);
            return;
        }
        self.over = false;
        if fresh || time != self.last + 1 {
            if !fresh {
                to.hush();
            }
            self.idle = !fresh && self.ran < WINDOW && time == self.entry;
            (self.ran, self.entry) = (0, time);
            if !self.idle {
                self.chase(time, to);
            }
        } else if self.idle && self.ran >= WINDOW {
            self.idle = false;
            self.chase(time, to);
        }
        self.last = time;
        if self.idle {
            return;
        }
        while let Some(cue) = self.cues.cues.get(self.next).filter(|c| c.frame == time) {
            to.cue(cue.act);
            self.next += 1;
        }
    }
    /// Samples from here on without anything new, at least one.
    pub fn quiet(&mut self, at: usize, most: usize) -> usize {
        let next = self.cues.cues.get(self.next).map_or(NONE, |c| c.frame);
        let most = if self.idle {
            most.min(WINDOW.saturating_sub(self.ran).max(1) as usize)
        } else {
            most
        };
        let mut n = 1;
        while n < most {
            let (before, time) = (self.times.now[at + n - 1], self.times.now[at + n]);
            if (time == next || time == self.until) && time != NONE
                || time != before.wrapping_add(u64::from(before != NONE))
            {
                break;
            }
            n += 1;
        }
        if self.times.now[at] != NONE {
            self.last = self.times.now[at + n - 1];
            self.ran = self.ran.saturating_add(n as u64);
        }
        n
    }
    pub fn reset(&mut self) {
        self.last = NONE;
        self.times.reset();
        (self.ran, self.entry, self.idle) = (0, NONE, false);
    }
}
