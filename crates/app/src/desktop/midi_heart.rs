//! One MIDI output and what the equipment on it has by now: the notes that sound and whose
//! they are, the controllers, and the sound of each channel. `wish` tells what it should
//! have, `bring` takes it there from whatever it has, and `send_due` sends what the tracks
//! play, all of them together in the order of time. Every end, edit, mute and loss is one
//! and the same: another wish.
use brotools_engine::{
    Spoken, What,
    midi_heard::{Listen, Played},
};
use std::{
    collections::BTreeMap,
    ops::Range,
    sync::Arc,
    time::{Duration, Instant},
};

pub(super) type Sent = Result<(), String>;
pub(super) type Sink = Box<dyn FnMut(&[u8]) -> Sent + Send>;
/// A note off, where the note was struck without one of its own.
const OFF: u8 = 64;
/// Items that one call sends at most, so that nothing else has to wait.
const MOST: usize = 2048;

/// Where playback is, by the counters of the callback alone.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Line {
    /// Each start and each seek has a number of its own.
    pub run: u64,
    /// Its first frame.
    pub began: u64,
    pub round: Option<Range<u64>>,
    /// Nothing behind this is played.
    pub end: u64,
}
impl Line {
    /// The frame that a turn of the loop begins with, and the one it ends ahead of.
    fn turn(&self, turn: u64) -> Range<u64> {
        match &self.round {
            Some(r) if turn > 0 => r.clone(),
            Some(r) => self.began..r.end,
            None => self.began..self.end.max(self.began),
        }
    }
    /// Frames that were played before this turn.
    pub fn base(&self, turn: u64) -> u64 {
        let first = self.turn(0);
        match turn {
            0 => 0,
            n => {
                let round = self.turn(1);
                (first.end - first.start) + (n - 1) * (round.end - round.start)
            }
        }
    }
    /// How many frames were played up to this one in this turn.
    pub fn played(&self, turn: u64, frame: i64) -> i64 {
        let start = self.turn(turn).start;
        self.base(turn) as i64 + frame - start as i64
    }
    /// The turn that so many played frames lie in, and the frame there.
    fn place(&self, played: u64) -> (u64, u64) {
        let first = self.turn(0);
        let left = played.checked_sub(first.end - first.start);
        match (left, &self.round) {
            (Some(left), Some(r)) => {
                let long = r.end - r.start;
                (1 + left / long, r.start + left % long)
            }
            _ => (0, self.began + played),
        }
    }
    fn goes_on(&self, other: &Self) -> bool {
        (self.run, self.began, &self.round) == (other.run, other.began, &other.round)
    }
}
/// What plays at a moment: where, and how many frames of it were heard by then. That is
/// below zero ahead of the first.
pub(super) type Place = (Line, f64);

/// A track that goes to this port.
#[derive(Clone, PartialEq)]
pub(super) struct Lane {
    pub mark: u64,
    pub spoken: Arc<Spoken>,
    /// It is neither muted nor hidden by solos, but for automation.
    pub on: bool,
    /// Frames that it is later, all offsets together.
    pub later: i64,
}
impl Lane {
    fn is_on(&self, port: &str, channel: u8) -> bool {
        let mut to = self.spoken.to.iter();
        to.any(|to| to.channel == channel && *to.port == *port)
    }
}
/// All that the window wants of a port.
#[derive(Clone, Default, PartialEq)]
pub(super) struct View {
    pub lanes: Vec<Lane>,
    /// What tracks take from keyboards.
    pub hears: Vec<(Listen, u64, crate::thru::Monitor)>,
    /// The keyboard that is this very device, which sounds by itself.
    pub echo: Vec<Arc<str>>,
    pub hz: u32,
    pub beat: Option<(Arc<brotools_engine::midi::BeatClock>, i32)>,
}

#[derive(Clone, PartialEq)]
enum Owner {
    /// A track and the frame that its note begins with.
    Track { mark: u64, start: u64, turn: u64 },
    /// A keyboard and the channel it was played on there.
    Keys {
        port: Arc<str>,
        channel: u8,
        input: u8,
    },
}
struct Note {
    owner: Owner,
    key: u8,
    release: u8,
    /// When it ends, in played frames. Only the hand knows for a keyboard.
    until: Option<i64>,
}
type Values = BTreeMap<(u8, u8), [u8; 2]>;
/// A bank in its two halves, and a program in it.
type Bank = [Option<u8>; 2];
/// What stays on a channel.
#[derive(Clone, Default, PartialEq)]
struct Sound {
    /// Controllers, bend and pressure, by the kind of message and its number.
    values: Values,
    program: Option<(Bank, u8)>,
    /// Chosen for the next program.
    bank: Bank,
}
impl Sound {
    fn apply(&mut self, [status, first, second]: [u8; 3]) {
        match (status >> 4, first) {
            (0xb, 0) => self.bank = [Some(second), None],
            (0xb, 32) => self.bank[1] = Some(second),
            // Reset All Controllers.
            (0xb, 121) => self.values.retain(|(s, n), _| rest(*s, *n).is_none()),
            (0xb, 120..) => {}
            (0xb, n) => _ = self.values.insert((0xb0, n), [n, second]),
            (0xc, number) => self.program = Some((self.bank, number)),
            (0xd | 0xe, _) => _ = self.values.insert((status & 0xf0, 0), [first, second]),
            _ => {}
        }
    }
}
/// Where a controller is that nobody touches. None for those that stay where they are.
fn rest(status: u8, number: u8) -> Option<[u8; 2]> {
    match (status >> 4, number) {
        (0xe, _) => Some([0, 64]),
        (0xd, _) => Some([0, 0]),
        (0xb, 11) => Some([11, 127]),
        (0xb, 1 | 64..=69) => Some([number, 0]),
        _ => None,
    }
}
/// A keyboard and its channel, the controller that it has turned there, and how far.
type Held = (Arc<str>, u8, (u8, u8), [u8; 2]);
/// What one channel has.
#[derive(Default)]
struct Has {
    notes: Vec<Note>,
    sound: Sound,
    /// What keyboards hold there, the last one last.
    live: Vec<Held>,
    /// It was told less than this says, or something else may have told it more.
    unsure: bool,
}

/// The turn of the loop that a track is in, and what it sends next.
#[derive(Clone, Copy, Default)]
struct Cursor {
    turn: u64,
    next: usize,
}
pub(super) struct Heart {
    name: String,
    sink: Option<Sink>,
    has: BTreeMap<u8, Has>,
    view: View,
    line: Option<Line>,
    cursors: BTreeMap<u64, Cursor>,
    /// How far it has got, in played frames.
    sent: i64,
    last_run: Option<u64>,
    /// Last pulse sent for the active transport run.
    pulse: Option<(u64, u64)>,
    wrapped: u64,
}
/// What comes next, the first of all. Ends go ahead of what begins with the same frame.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Due {
    Off { channel: u8, note: usize },
    Turn { lane: usize },
    Event { lane: usize },
}
impl Heart {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.into(),
            sink: None,
            has: BTreeMap::new(),
            view: View::default(),
            line: None,
            cursors: BTreeMap::new(),
            sent: 0,
            last_run: None,
            pulse: None,
            wrapped: 0,
        }
    }
    pub fn is_open(&self) -> bool {
        self.sink.is_some()
    }
    /// Whether anything still sounds there, as far as is known.
    pub fn owes(&self) -> bool {
        let down = |v: (&(u8, u8), &[u8; 2])| matches!(v.0, (0xb0, 64 | 66 | 69)) && v.1[1] > 0;
        let mut all = self.has.values();
        all.any(|h| !h.notes.is_empty() || h.sound.values.iter().any(down))
    }
    /// The port is there, maybe again. What it still owes goes first.
    pub fn open(&mut self, sink: Sink, place: Option<Place>) -> Sent {
        self.pulse = None;
        self.sink = Some(sink);
        for channel in self.channels() {
            if let Some(has) = self.has.get_mut(&channel) {
                has.unsure = true;
                has.live.clear();
            }
            self.release(channel, |_| false)?;
        }
        if let Some((line, _)) = &place
            && self.last_run != Some(line.run)
        {
            return self.begin(Some(line.clone()));
        }
        self.join(place.map(|p| (p.0, p.1.floor() as i64)))
    }
    /// It is gone, or takes nothing more. All that it has stays noted.
    pub fn close(&mut self) {
        self.sink = None;
    }
    fn raw(&mut self, channel: u8, [status, first, second]: [u8; 3]) -> Sent {
        let bytes = [status & 0xf0 | channel, first, second];
        let long = if matches!(status >> 4, 0xc | 0xd) {
            2
        } else {
            3
        };
        let sink = self.sink.as_mut().ok_or("the port is not open")?;
        let done = sink(&bytes[..long]);
        if done.is_err() {
            self.sink = None;
        }
        done
    }
    /// Sends something that stays, and notes it.
    fn set(&mut self, channel: u8, bytes: [u8; 3]) -> Sent {
        self.raw(channel, bytes)?;
        self.has.entry(channel).or_default().sound.apply(bytes);
        Ok(())
    }
    /// Ends the notes that are not to `stay`.
    fn release(&mut self, channel: u8, stay: impl Fn(&Note) -> bool) -> Sent {
        let mut at = 0;
        while let Some(note) = self.has.get(&channel).and_then(|h| h.notes.get(at)) {
            if stay(note) {
                at += 1;
                continue;
            }
            self.raw(channel, [0x80, note.key, note.release])?;
            if let Some(has) = self.has.get_mut(&channel) {
                has.notes.remove(at);
            }
        }
        Ok(())
    }

    fn cursor(&self, lane: &Lane) -> Cursor {
        self.cursors.get(&lane.mark).copied().unwrap_or_default()
    }
    /// Whether a track is heard by now, also by its automation.
    fn is_open_lane(&self, lane: &Lane) -> bool {
        let gone = &lane.spoken.events[..self.cursor(lane).next.min(lane.spoken.events.len())];
        let gate = gone.iter().rev().find_map(|e| match e.1 {
            What::Mute(on) => Some(on),
            _ => None,
        });
        let plays = self.line.is_some();
        lane.on && !gate.filter(|_| plays).unwrap_or(false)
    }
    /// What a channel should have by now: all that its tracks have set since their first
    /// frame, in the order of time, and then what hands hold.
    fn wish(&self, channel: u8) -> Sound {
        let mut out = Sound::default();
        let lanes = self
            .view
            .lanes
            .iter()
            .filter(|l| l.is_on(&self.name, channel));
        let lanes = lanes.filter(|l| self.is_open_lane(l)).collect::<Vec<_>>();
        for bytes in lanes
            .iter()
            .flat_map(|l| &l.spoken.program)
            .flat_map(|p| p.messages())
        {
            out.apply(bytes);
        }
        if self.line.is_some() {
            let gone = lanes.iter().flat_map(|l| {
                let all = &l.spoken.events[..self.cursor(l).next.min(l.spoken.events.len())];
                all.iter().filter_map(|(frame, what)| match what {
                    What::Set(bytes) => Some((*frame as i64 + l.later, *bytes)),
                    _ => None,
                })
            });
            let mut gone = gone.collect::<Vec<_>>();
            gone.sort_by_key(|g| g.0);
            gone.iter().for_each(|g| out.apply(g.1));
        }
        let live = self.has.get(&channel).into_iter().flat_map(|h| &h.live);
        out.values.extend(live.map(|l| (l.2, l.3)));
        out
    }
    /// Takes a channel from what it has to what it should have.
    fn bring(&mut self, channel: u8) -> Sent {
        let wish = self.wish(channel);
        let (has, unsure) = match self.has.get(&channel) {
            Some(has) => (has.sound.clone(), has.unsure),
            None => (Sound::default(), true),
        };
        // What nobody wants any more, pedals among it, goes back first.
        for (&(status, number), now) in &has.values {
            let wanted = wish.values.get(&(status, number)).copied();
            if let Some([first, second]) =
                rest(status, number).filter(|r| wanted.is_none() && (unsure || now != r))
            {
                self.set(channel, [status, first, second])?;
            }
        }
        let select = |heart: &mut Self, bank: Bank| -> Sent {
            for (number, half) in [0, 32].into_iter().zip(bank) {
                if let Some(half) = half {
                    heart.set(channel, [0xb0, number, half])?;
                }
            }
            Ok(())
        };
        if let Some((bank, number)) = wish.program.filter(|p| unsure || has.program != Some(*p)) {
            select(self, bank)?;
            self.set(channel, [0xc0, number, 0])?;
        }
        let bank = self
            .has
            .get(&channel)
            .map(|h| h.sound.bank)
            .unwrap_or_default();
        if wish.bank != bank && wish.bank != Bank::default() {
            select(self, wish.bank)?;
        }
        for (&(status, _), &[first, second]) in &wish.values {
            let now = has
                .values
                .get(&(status, if status == 0xb0 { first } else { 0 }));
            if unsure || now != Some(&[first, second]) {
                self.set(channel, [status, first, second])?;
            }
        }
        self.has.entry(channel).or_default().unsure = false;
        Ok(())
    }
    fn channels(&self) -> Vec<u8> {
        let to = self.view.lanes.iter().flat_map(|l| &l.spoken.to);
        let to = to.filter(|to| *to.port == *self.name).map(|to| to.channel);
        let mut all = to.chain(self.has.keys().copied()).collect::<Vec<_>>();
        all.sort_unstable();
        all.dedup();
        all
    }
    /// Brings all channels up to date, after ending what has no reason to sound any more.
    fn settle(&mut self) -> Sent {
        for channel in self.channels() {
            let mut until = vec![];
            let notes = self.has.get(&channel).map_or(&[][..], |h| &h.notes);
            let mut used = std::collections::BTreeSet::new();
            for note in notes {
                until.push(match &note.owner {
                    Owner::Track { .. } => self.still(channel, note, &mut used).map(Some),
                    Owner::Keys {
                        port,
                        channel: from,
                        ..
                    } => self.hears(port, *from, channel).then_some(None),
                });
            }
            let live = self.has.get(&channel).map_or(vec![], |h| h.live.clone());
            let live = live.into_iter().filter(|l| self.hears(&l.0, l.1, channel));
            let live = live.collect();
            if let Some(has) = self.has.get_mut(&channel) {
                has.live = live;
                for (note, until) in has.notes.iter_mut().zip(&until) {
                    note.until = until.flatten();
                }
            }
            let gone = until.iter().map(Option::is_none).collect::<Vec<_>>();
            let at = std::cell::Cell::new(0);
            self.release(channel, |_| {
                let n = at.replace(at.get() + 1);
                !gone[n]
            })?;
            self.bring(channel)?;
        }
        Ok(())
    }
    /// When a note of a track ends, if that still has it and it still sounds.
    fn still(
        &self,
        channel: u8,
        note: &Note,
        used: &mut std::collections::BTreeSet<(u64, u64, usize)>,
    ) -> Option<i64> {
        let Owner::Track { mark, start, turn } = note.owner else {
            return None;
        };
        let line = self.line.as_ref()?;
        let lane = self.view.lanes.iter().find(|l| l.mark == mark)?;
        if !lane.is_on(&self.name, channel) || !self.is_open_lane(lane) {
            return None;
        }
        let events = &lane.spoken.events;
        let from = events.partition_point(|e| e.0 < start);
        let same = events[from..].iter().take_while(|e| e.0 == start);
        let end = same.enumerate().find_map(|(i, e)| match e.1 {
            What::Note { key, end, .. }
                if key == note.key && used.insert((mark, turn, from + i)) =>
            {
                Some(end)
            }
            _ => None,
        })?;
        Some(ends(line, turn, start, end) + lane.later).filter(|at| *at > self.sent)
    }
    /// Whether what this keyboard plays goes to this channel now.
    fn hears(&self, port: &Arc<str>, from: u8, channel: u8) -> bool {
        self.monitor(port, from, channel).is_some()
    }
    fn monitor(&self, port: &Arc<str>, from: u8, channel: u8) -> Option<crate::thru::Monitor> {
        if self.view.echo.contains(port) {
            return None;
        }
        let played = Played {
            port: port.clone(),
            at: Instant::now(),
            bytes: [0x90 | from, 0, 0],
        };
        // A shared destination has always received a single copy of each strike.
        self.view
            .lanes
            .iter()
            .filter(|l| l.is_on(&self.name, channel) && self.is_open_lane(l))
            .find_map(|l| {
                self.view
                    .hears
                    .iter()
                    .find(|h| h.1 == l.mark && h.0.takes(&played))
                    .map(|h| h.2)
            })
    }

    /// Each track goes on behind what has been sent by now.
    fn aim(&mut self) {
        self.cursors.clear();
        let Some(line) = &self.line else { return };
        for lane in &self.view.lanes {
            let (turn, frame) = match self.sent - lane.later {
                // Nothing of it has been sent, and it begins with the first frame.
                ..0 => (0, line.began),
                gone => {
                    let (turn, frame) = line.place(gone as u64);
                    (turn, frame + 1)
                }
            };
            let next = lane.spoken.events.partition_point(|e| e.0 < frame);
            self.cursors.insert(lane.mark, Cursor { turn, next });
        }
    }
    /// Playback begins anew, goes on elsewhere or ends.
    fn begin(&mut self, line: Option<Line>) -> Sent {
        (self.line, self.sent) = (None, i64::MIN / 2);
        // What the tracks held ends with what they played.
        for channel in self.channels() {
            self.release(channel, |n| matches!(n.owner, Owner::Keys { .. }))?;
            if let Some(has) = self.has.get_mut(&channel) {
                // Somebody else may have turned the knobs meanwhile.
                has.sound.program = None;
            }
        }
        self.last_run = line.as_ref().map(|l| l.run);
        self.wrapped = 0;
        self.line = line;
        self.aim();
        self.settle()
    }
    /// Takes up what has been playing for a while.
    fn join(&mut self, place: Option<(Line, i64)>) -> Sent {
        self.wrapped = 0;
        let (line, sent) = place.map_or((None, 0), |(line, at)| (Some(line), at));
        (self.line, self.sent) = (line, sent);
        self.aim();
        self.settle()
    }
    /// The window wants something else.
    pub fn take(&mut self, view: View) -> Sent {
        let old = std::mem::replace(&mut self.view, view);
        if !self.is_open() {
            // It all begins anew once the port is there.
            (self.line, self.cursors) = (None, BTreeMap::new());
            return Ok(());
        }
        if self.view.beat != old.beat {
            self.stop_clock()?;
        }
        // Who has the same events goes on where it was.
        let before = std::mem::take(&mut self.cursors);
        self.aim();
        for lane in &self.view.lanes {
            let was = old.lanes.iter().find(|l| l.mark == lane.mark);
            let same = was.is_some_and(|l| l.spoken.events == lane.spoken.events);
            if let Some(cursor) = before.get(&lane.mark).filter(|_| same) {
                self.cursors.insert(lane.mark, *cursor);
            }
        }
        self.settle()
    }
    /// The first of all that is left to do, and when.
    fn next(&self) -> Option<(i64, Due)> {
        let notes = self.has.iter().flat_map(|(channel, has)| {
            let all = has.notes.iter().enumerate();
            all.filter_map(|(note, n)| {
                Some((
                    n.until?,
                    Due::Off {
                        channel: *channel,
                        note,
                    },
                ))
            })
        });
        let line = self.line.as_ref();
        let lanes = self.view.lanes.iter().enumerate().filter_map(|(n, lane)| {
            let (line, cursor) = (line?, self.cursor(lane));
            let turn = line.turn(cursor.turn);
            let base = line.base(cursor.turn) as i64 + lane.later;
            let event = lane
                .spoken
                .events
                .get(cursor.next)
                .filter(|e| e.0 < turn.end);
            match event {
                Some(e) => Some((base + (e.0 - turn.start) as i64, Due::Event { lane: n })),
                None => {
                    line.round.as_ref()?;
                    let next = line.base(cursor.turn + 1) as i64 + lane.later;
                    Some((next, Due::Turn { lane: n }))
                }
            }
        });
        notes.chain(lanes).min()
    }
    /// Sends all that is due by now. Returns when the next is, in played frames.
    fn send_due(&mut self, now: i64) -> Result<Option<i64>, String> {
        for _ in 0..MOST {
            let Some((at, due)) = self.next() else {
                self.sent = self.sent.max(now);
                return Ok(None);
            };
            if at > now {
                self.sent = self.sent.max(now);
                return Ok(Some(at));
            }
            self.sent = self.sent.max(at);
            self.send(due)?;
        }
        Ok(Some(now))
    }
    fn send(&mut self, due: Due) -> Sent {
        let lane = match due {
            Due::Off { channel, note } => {
                let n = std::cell::Cell::new(0);
                return self.release(channel, |_| n.replace(n.get() + 1) != note);
            }
            Due::Turn { lane } | Due::Event { lane } => self.view.lanes[lane].clone(),
        };
        let Some(line) = self.line.clone() else {
            return Ok(());
        };
        let to = lane.spoken.to.iter().filter(|to| *to.port == *self.name);
        let to = to.map(|to| to.channel).collect::<Vec<_>>();
        let mut cursor = self.cursor(&lane);
        if let Due::Turn { .. } = due {
            cursor.turn += 1;
            if cursor.turn > self.wrapped {
                // Release even when the next pass also wants sustain down.
                for channel in self.channels() {
                    for number in [64, 66, 69] {
                        if self
                            .has
                            .get(&channel)
                            .and_then(|h| h.sound.values.get(&(0xb0, number)))
                            .is_some_and(|v| v[1] >= 64)
                        {
                            self.set(channel, [0xb0, number, 0])?;
                        }
                    }
                }
                self.leave(|_| true)?;
                for channel in self.channels() {
                    self.bring(channel)?;
                }
                self.wrapped = cursor.turn;
            }
            let start = line.turn(cursor.turn).start;
            cursor.next = lane.spoken.events.partition_point(|e| e.0 < start);
            self.cursors.insert(lane.mark, cursor);
            // Its controllers are as they were there.
            return to.into_iter().try_for_each(|channel| self.bring(channel));
        }
        let (frame, what) = lane.spoken.events[cursor.next];
        let open = self.is_open_lane(&lane);
        cursor.next += 1;
        // It is counted once it is sent, so what fails comes again.
        match what {
            What::Mute(on) => {
                self.cursors.insert(lane.mark, cursor);
                if on == open && lane.on {
                    return self.settle();
                }
            }
            What::Set(bytes) if open => {
                for &channel in &to {
                    self.set(channel, bytes)?;
                }
            }
            What::Note {
                key,
                velocity,
                end,
                release,
            } if open => {
                let until = ends(&line, cursor.turn, frame, end) + lane.later;
                for &channel in &to {
                    self.raw(channel, [0x90, key, velocity])?;
                    self.has.entry(channel).or_default().notes.push(Note {
                        owner: Owner::Track {
                            mark: lane.mark,
                            start: frame,
                            turn: cursor.turn,
                        },
                        key,
                        release,
                        until: Some(until),
                    });
                }
            }
            _ => {}
        }
        self.cursors.insert(lane.mark, cursor);
        Ok(())
    }
    fn realtime(&mut self, status: u8) -> Sent {
        let sink = self.sink.as_mut().ok_or("the port is not open")?;
        sink(&[status])
    }
    fn stop_clock(&mut self) -> Sent {
        if self.pulse.take().is_some() {
            self.realtime(0xfc)?;
        }
        Ok(())
    }
    fn beat_clock(&mut self, line: &Line, now: i64) -> Sent {
        let Some((clock, later)) = &self.view.beat else {
            return self.stop_clock();
        };
        let heard = now.saturating_sub(i64::from(*later));
        if heard < 0 {
            if self.pulse.is_some_and(|(run, _)| run != line.run) {
                self.stop_clock()?;
            }
            return Ok(());
        }
        let (turn, at) = line.place(heard as u64);
        if line.round.is_none() && at >= line.end {
            return self.stop_clock();
        }
        let mut phase = clock.phase(at) - clock.phase(line.began);
        if let Some(r) = &line.round {
            phase += turn as f64 * (clock.phase(r.end) - clock.phase(r.start));
        }
        let pulse = (phase + 1e-8).floor() as u64;
        let count = match self.pulse {
            Some((run, last)) if run == line.run => {
                if pulse <= last {
                    return Ok(());
                }
                // Skip stale ticks after a long delay rather than flooding the port.
                if pulse - last > 8 { 1 } else { pulse - last }
            }
            _ => {
                self.stop_clock()?;
                self.realtime(0xfa)?;
                1
            }
        };
        for _ in 0..count {
            self.realtime(0xf8)?;
        }
        self.pulse = Some((line.run, pulse));
        Ok(())
    }
    /// Follows playback. Returns how long nothing is due.
    pub fn turn(&mut self, place: Option<Place>) -> Result<Option<Duration>, String> {
        if !self.is_open() {
            return Ok(None);
        }
        let Some((line, heard)) = place else {
            self.stop_clock()?;
            if self.line.is_some() {
                self.begin(None)?;
            }
            return Ok(None);
        };
        // The nearest frame counts.
        let now = (heard + 0.5).floor() as i64;
        if self.line.as_ref().is_some_and(|old| !old.goes_on(&line)) {
            self.stop_clock()?;
        }
        self.beat_clock(&line, now)?;
        match &self.line {
            Some(old) if old.goes_on(&line) => self.line = Some(line),
            // The same stream with another loop.
            Some(old) if old.run == line.run => self.join(Some((line, now)))?,
            _ => self.begin(Some(line))?,
        }
        let next = self.send_due(now)?;
        let left = next.map(|at| (at as f64 - heard).max(0.) / f64::from(self.view.hz.max(1)));
        let sleep = left.map(|s| Duration::from_secs_f64(s.min(1.)));
        if self.view.beat.is_some() {
            let tick = Duration::from_micros(500);
            return Ok(Some(sleep.map_or(tick, |s| s.min(tick))));
        }
        Ok(sleep)
    }
    /// Whether a track has anything left to send or to end.
    pub fn is_through(&self) -> bool {
        self.next().is_none() && self.pulse.is_none()
    }

    /// Something was played on a keyboard. None says that the keyboard is gone.
    pub fn play(&mut self, port: &Arc<str>, bytes: Option<[u8; 3]>) -> Sent {
        if !self.is_open() {
            return Ok(());
        }
        let Some([status, first, second]) = bytes else {
            return self.leave(|p| p == port);
        };
        let from = status & 15;
        let own = |owner: &Owner| {
            *owner
                == Owner::Keys {
                    port: port.clone(),
                    channel: from,
                    input: first,
                }
        };
        if matches!(status >> 4, 8 | 9) && (status >> 4 == 8 || second == 0) {
            // Wherever it went, whatever has changed since.
            for channel in self.channels() {
                let notes = self.has.get(&channel).map_or(&[][..], |h| &h.notes);
                let at = notes.iter().position(|n| own(&n.owner));
                if let Some(at) = at {
                    let release = if status >> 4 == 8 { second } else { OFF };
                    self.raw(channel, [0x80, notes[at].key, release])?;
                    if let Some(has) = self.has.get_mut(&channel) {
                        has.notes.remove(at);
                    }
                }
            }
            return Ok(());
        }
        for channel in self.channels() {
            let Some(monitor) = self.monitor(port, from, channel) else {
                continue;
            };
            let input = first;
            let Some(bytes @ [_, first, second]) = monitor.apply([status & 0xf0, first, second])
            else {
                continue;
            };
            match status >> 4 {
                9 => {
                    self.raw(channel, bytes)?;
                    self.has.entry(channel).or_default().notes.push(Note {
                        owner: Owner::Keys {
                            port: port.clone(),
                            channel: from,
                            input,
                        },
                        key: first,
                        release: OFF,
                        until: None,
                    });
                }
                0xa => self.raw(channel, bytes)?,
                kind => {
                    self.set(channel, bytes)?;
                    if kind == 11 && first == 121 {
                        self.has
                            .entry(channel)
                            .or_default()
                            .live
                            .retain(|l| rest(l.2.0, l.2.1).is_none());
                    }
                    let number = if kind == 0xb { first } else { 0 };
                    let what = (status & 0xf0, number);
                    if let Some(rest) = rest(what.0, number) {
                        let live = &mut self.has.entry(channel).or_default().live;
                        live.retain(|l| (&l.0, l.1, l.2) != (port, from, what));
                        if [first, second] != rest {
                            live.push((port.clone(), from, what, [first, second]));
                        }
                    }
                }
            }
        }
        Ok(())
    }
    /// Lets go of all that these keyboards hold.
    pub fn leave(&mut self, gone: impl Fn(&Arc<str>) -> bool) -> Sent {
        if !self.is_open() {
            return Ok(());
        }
        for channel in self.channels() {
            self.release(channel, |n| match &n.owner {
                Owner::Keys { port, .. } => !gone(port),
                Owner::Track { .. } => true,
            })?;
            let has = self.has.entry(channel).or_default();
            let held = has.live.len();
            has.live.retain(|l| !gone(&l.0));
            if has.live.len() < held {
                self.bring(channel)?;
            }
        }
        Ok(())
    }
    /// All MIDI Notes Off: every channel, whoever began what sounds there.
    pub fn silence(&mut self) -> Sent {
        for channel in 0..16 {
            self.release(channel, |_| false)?;
            for number in [64, 66, 69, 123, 120] {
                self.raw(channel, [0xb0, number, 0])?;
            }
            if let Some(has) = self.has.get_mut(&channel) {
                has.live.clear();
                for number in [64, 66, 69] {
                    has.sound.values.remove(&(0xb0, number));
                }
            }
        }
        Ok(())
    }
}
/// When a note ends that begins in this turn, in played frames. None goes on behind a loop.
fn ends(line: &Line, turn: u64, start: u64, end: u64) -> i64 {
    let round = line.turn(turn);
    let end = end.min(round.end).max(start);
    (line.base(turn) + (end - round.start)) as i64
}

#[cfg(test)]
#[path = "midi_heart_tests.rs"]
mod tests;
