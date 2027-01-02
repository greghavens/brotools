//! Notes and beats on their way to the plug-ins that sound them.
use super::{
    Act, Channels, Process, TILE,
    notes::{TOGETHER, peak},
};
use crate::{
    Result, Session,
    midi::{Note, Score},
};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone, Copy, Debug)]
pub struct Cue {
    pub frame: u64,
    pub act: Act,
}
/// Cues in order, with everything that still sounds at every `stride`th of them.
#[derive(Default)]
pub struct Timeline {
    cues: Vec<Cue>,
    marks: Vec<Channels>,
    stride: usize,
    /// How many controllers are not at rest together at most.
    most: usize,
}
pub type Cues = Arc<Timeline>;
/// For ours, and for those of others.
pub type Both = [Cues; 2];

/// Cues one instrument takes within so many frames.
const DENSE: usize = 1024;
const WINDOW: u64 = 64;
/// Where something lies in what a track has written: its frame, its event, and what comes
/// first of one event.
type Spot = (i128, usize, u8);

#[test]
fn release_only_velocity_keeps_the_strike_and_can_reach_zero() -> Result<()> {
    let doc: Session = serde_json::from_str(
        r#"{"version":1,"sample_rate":48000,"tracks":[
        {"name":"Keys","gain":1,"balance":0,"mute":false,"clips":[],
        "midi":{"format":1,"ppq":960,"events":[
          {"tick":0,"status":144,"data":[60,100]},
          {"tick":960,"status":128,"data":[60,12]},
          {"tick":960,"status":255,"meta":47,"data":[]}]}}]}"#,
    )?;
    let mut doc = doc;
    let mut effect = super::Insert::new("velocitycontrol");
    effect.params.extend([
        ("apply".into(), 1.),
        ("mode".into(), 3.),
        ("subtract".into(), 16.),
    ]);
    doc.tracks[0].inserts.push(effect);
    let score = Score::compile(&doc)?;
    for whole in [false, true] {
        let result = cues(&doc, 0, &score.notes[0], &score, 0, whole)?;
        assert!(
            result
                .cues
                .iter()
                .any(|c| matches!(c.act, Act::On { velocity: 100, .. }))
        );
        assert!(
            result
                .cues
                .iter()
                .any(|c| matches!(c.act, Act::Off { release: 0, .. }))
        );
    }
    Ok(())
}

/// Everything an instrument on this track plays, in order. It comes so many frames later, or
/// earlier below zero. `whole` has all that is written, and the pedal as it is, for plug-ins
/// of others. For ours the notes are as long as the pedal holds them.
pub fn cues(
    doc: &Session,
    track: usize,
    notes: &[Note],
    score: &Score,
    later: i64,
    whole: bool,
) -> Result<Cues> {
    let name = &doc.tracks[track].name;
    if peak(notes) > TOGETHER {
        return Err(format!("too many notes sound at once on {name}").into());
    }
    let mut out = Vec::<(Spot, Act)>::with_capacity(notes.len() * 2);
    let events = doc.tracks[track].midi.as_ref().map(|m| &m.events[..]);
    let events = events.unwrap_or_default();
    let place = |frame: u64| i128::from(frame) + i128::from(later);
    let real = || notes.iter().enumerate().filter(|(_, n)| n.stop > n.start);
    let releases = super::Touch::new(&doc.tracks[track].inserts);
    let mut modes = BTreeMap::<(u8, u64), Vec<usize>>::new();
    for (i, e) in events.iter().enumerate().filter(|_| whole) {
        if e.status >> 4 == 11 && matches!(e.data[0], 120 | 123..=127) {
            modes
                .entry((e.status & 15, score.frame_at_tick(e.tick)?))
                .or_default()
                .push(i);
        }
    }
    // The end of a note, and its event if that is where it lies.
    let end = |note: &Note| -> Result<(u64, usize)> {
        let own = note.off.and_then(|n| Some((n, events.get(n)?)));
        let own = own.filter(|(_, e)| whole && matches!(e.status >> 4, 8 | 9));
        let Some((n, event)) = own else {
            let mode = modes
                .get(&(note.channel, note.stop))
                .and_then(|v| v.get(v.partition_point(|i| *i <= note.on)))
                .copied();
            return Ok((
                note.stop,
                if whole { mode.unwrap_or(usize::MAX) } else { 0 },
            ));
        };
        let at = score.frame_at_tick(event.tick)?;
        let inside = (note.start..=note.stop).contains(&at);
        Ok((at.clamp(note.start, note.stop), if inside { n } else { 0 }))
    };
    // Where notes of a key end, and where these have begun.
    let mut ends = BTreeMap::<(u8, u8, u64), Vec<(usize, usize)>>::new();
    for (_, note) in real().filter(|_| whole) {
        let (stop, event) = end(note)?;
        let all = ends.entry((note.channel, note.key, stop)).or_default();
        all.push((note.on, event));
    }
    for (id, note) in real() {
        let id = u32::try_from(id)?;
        let (stop, last) = end(note)?;
        let release = note.off.and_then(|n| events.get(n));
        let release = release.filter(|e| e.status >> 4 == 8);
        let release = release.map_or(RELEASE, |e| e.data[1]);
        let source = events
            .get(note.on)
            .filter(|e| e.status >> 4 == 9)
            .and_then(|e| e.data.first())
            .copied()
            .unwrap_or(note.key);
        let release = releases
            .release(source, release, note.on)
            .unwrap_or(release);
        // Behind the end of an older note of the key at the same frame, or that would end it.
        let older = ends.get(&(note.channel, note.key, note.start));
        let older = older.into_iter().flatten().filter(|o| o.0 < note.on);
        let older = older
            .map(|o| o.1)
            .filter(|n| stop > note.start || *n < last);
        let first = older.fold(if whole { note.on } else { 1 }, usize::max);
        let on = Act::On {
            id,
            channel: note.channel,
            key: note.key,
            velocity: note.velocity,
        };
        out.push(((place(note.start), first, 1), on));
        out.push(((place(stop), last, 0), Act::Off { id, release }));
    }
    let mut pedals = BTreeMap::new();
    for (n, event) in events.iter().enumerate() {
        let channel = event.status & 15;
        let act = match (event.status >> 4, event.data.as_slice()) {
            (14, &[low, high]) => Act::Bend(channel, u16::from(high) * 128 + u16::from(low)),
            (11, &[number, value]) if whole || number == 1 => {
                if let 64 | 66 | 69 = number {
                    pedals.insert((channel, number), value);
                }
                Act::Control(channel, number, value)
            }
            (10, &[key, value]) if whole => Act::Press(channel, Some(key), value),
            (13, &[value]) if whole => Act::Press(channel, None, value),
            (12, &[program]) if whole => Act::Program(channel, program),
            _ => continue,
        };
        let n = if whole { n } else { 0 };
        out.push(((place(score.frame_at_tick(event.tick)?), n, 0), act));
    }
    // Nothing holds on behind the end of the track.
    if let Some(event) = events.last() {
        let at = place(score.frame_at_tick(event.tick)?);
        for ((channel, number), _) in pedals.into_iter().filter(|p| p.1 > 0) {
            out.push(((at, usize::MAX, 1), Act::Control(channel, number, 0)));
        }
    }
    out.sort_by_key(|c| c.0);
    // What is ahead of the session is found there as by playing from its middle.
    let mut held = Channels::default();
    let ahead = out.partition_point(|c| c.0.0 < 0);
    out.drain(..ahead).for_each(|c| held.take(c.1, |_| {}));
    // Of several moves of one controller at one moment only the last counts, if nothing else
    // comes in between.
    let mut last = BTreeMap::new();
    let mut cues = Vec::<Cue>::with_capacity(out.len());
    for ((frame, ..), act) in out {
        let cue = Cue {
            frame: u64::try_from(frame)?,
            act,
        };
        let plain =
            |own: (u8, u16)| ![0, 32, 64, 66, 69, 6, 38, 96, 97, 98, 99, 100, 101].contains(&own.1);
        let own = act.moves().map(|m| m.0).filter(|m| plain(*m));
        if own.is_none() || cues.last().is_some_and(|c| c.frame != cue.frame) {
            last.clear();
        }
        match own.and_then(|own| last.insert(own, cues.len())) {
            Some(i) => {
                cues[i] = cue;
                last.extend(own.map(|own| (own, i)));
            }
            None => cues.push(cue),
        }
    }
    let crowd = |w: &[Cue]| w[DENSE].frame - w[0].frame < WINDOW;
    if cues.windows(DENSE + 1).any(crowd) {
        return Err(format!("too many notes at one moment on {name}").into());
    }
    // Marks this far apart never take more memory than the cues themselves.
    let (mut all, mut stride, mut most) = (held.clone(), 64, held.set.len());
    for cue in &cues {
        all.take(cue.act, |_| {});
        most = most.max(all.set.len());
        stride = stride.max(all.keys.len() + most);
    }
    let mut marks = Vec::with_capacity(cues.len() / stride + 1);
    for (i, cue) in cues.iter().enumerate() {
        if i % stride == 0 {
            marks.push(held.clone());
        }
        held.take(cue.act, |_| {});
    }
    marks.push(held);
    Ok(Arc::new(Timeline {
        cues,
        marks,
        stride,
        most,
    }))
}

/// Meter and subdivision positions, already merged at frame precision.
pub fn beats(list: &[crate::midi::ClickSpot]) -> Cues {
    let cues = list
        .iter()
        .map(|pos| Cue {
            frame: pos.frame,
            act: Act::Beat {
                meter: pos.meter,
                divisions: pos.divisions,
            },
        })
        .collect();
    Arc::new(Timeline {
        cues,
        marks: vec![],
        stride: 1,
        most: 0,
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
    held: Channels,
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
            held: Channels::default(),
            ran: 0,
            entry: NONE,
            idle: false,
            until: NONE,
            over: false,
        }
    }
    /// What it plays from now on. Call ahead of playback.
    pub fn attach(&mut self, cues: &Cues) {
        self.held.clear();
        self.held.keys.reserve(TOGETHER);
        self.held.set.reserve(cues.most);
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
        self.held.copy(mark);
        for cue in &line.cues[self.next / line.stride * line.stride..self.next] {
            self.held.take(cue.act, |_| {});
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
            && !matches!(cue.act, Act::On { .. } | Act::Beat { .. })
        {
            self.held.take(cue.act, |_| {});
            self.next += 1;
        }
        let notes = to.sustains();
        self.held.tell(None, notes, |act| to.cue(act));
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
                self.held.let_go(|act| to.cue(act));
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
