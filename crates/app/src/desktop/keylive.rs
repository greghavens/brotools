//! Tracks that record keyboards during a take, and a take that records nothing
//! else. That one has no input, so only what the output plays tells its time.
use super::*;
use brotools_engine::{
    midi_heard::Pass,
    midi_take::{Merge, Overdub, Round},
};
use live::FULL;
use multitrack::Multitrack;
use overdub::Clock;
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

/// The end of a take is heard later than it was sent. A device that never tells
/// when is not waited for any longer than this.
const LATE: Duration = Duration::from_secs(1);

#[cfg(not(test))]
fn now() -> Instant {
    Instant::now()
}
#[cfg(test)]
thread_local! {
    /// Simulated devices run ahead of the computer.
    pub static NOW: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}
#[cfg(test)]
fn now() -> Instant {
    NOW.get().unwrap_or_else(Instant::now)
}

/// What a take replaces is not heard under it either.
pub(super) fn silence(
    rest: &mut Session,
    tracks: &BTreeSet<usize>,
    range: Range<u64>,
) -> Result<()> {
    for &i in tracks {
        let gone = Round {
            range: range.clone(),
            ..Default::default()
        };
        rest.record_midi(i, &[gone], Overdub::Replace)?;
    }
    Ok(())
}

/// The part of the timeline that a take goes over.
#[derive(Clone)]
pub(super) struct Plan {
    pub clock: Arc<Clock>,
    pub start: u64,
    pub length: Option<u64>,
    /// It goes over the length again and again.
    pub looped: bool,
}
impl Plan {
    /// Frames between the start of the take and what is heard now, below zero
    /// ahead of it.
    fn heard(&self) -> i64 {
        let ahead = self.clock.before();
        let given = (self.clock.asked() as i64).saturating_sub(ahead);
        let heard = self.clock.place().map_or(-ahead, |place| place(now()));
        heard.max(-ahead).min(given)
    }
    /// Where it ended, counted in the same way.
    fn end(&self) -> i64 {
        let all = self.clock.span().min(self.clock.asked());
        (all as i64).saturating_sub(self.clock.before())
    }
}

/// The tracks that record keyboards, and the parts of the take that each one
/// wants, in frames since it began. The last one can still be open.
pub(super) struct KeyLanes {
    plan: Plan,
    lanes: BTreeMap<usize, Vec<Range<i64>>>,
    /// How it is written, from which frame on.
    over: Vec<(i64, Overdub)>,
    release: Merge,
    /// From when on what is played could end the wait for a note, if there was
    /// one.
    pub first: Option<Instant>,
    /// The tracks that have recorded ever since it ended.
    early: BTreeSet<usize>,
}
impl KeyLanes {
    /// As many parts as one track may have.
    const MOST: usize = 200;
    /// These record from the first frame on.
    pub fn new(plan: Plan, open: &BTreeSet<usize>, how: Overdub, release: Merge) -> Self {
        let whole = |&i: &usize| (i, std::iter::once(0..i64::MAX).collect());
        let lanes = open.iter().map(whole).collect();
        let over = vec![(0, how)];
        Self {
            plan,
            lanes,
            over,
            release,
            first: None,
            early: open.clone(),
        }
    }
    fn is_open(parts: &[Range<i64>]) -> bool {
        parts.last().is_some_and(|p| p.end == i64::MAX)
    }
    pub fn open(&self, track: usize) -> bool {
        self.lanes.get(&track).is_some_and(|l| Self::is_open(l))
    }
    pub fn any_open(&self) -> bool {
        self.lanes.values().any(|l| Self::is_open(l))
    }
    /// Whether any track records or has recorded.
    pub fn any(&self) -> bool {
        self.lanes.values().any(|l| !l.is_empty())
    }
    /// Whether these tracks can record from now on.
    pub fn check(&self, wanted: &BTreeSet<usize>) -> Result<()> {
        let full = |i| {
            let parts = self.lanes.get(i);
            parts.is_some_and(|p| p.len() >= Self::MOST && !Self::is_open(p))
        };
        match wanted.iter().any(full) {
            true => Err(FULL.into()),
            false => Ok(()),
        }
    }
    /// From now on these tracks record, and no others.
    pub fn set(&mut self, wanted: &BTreeSet<usize>) {
        // Nothing is recorded ahead of the take.
        let at = self.plan.heard().max(0);
        for (i, parts) in &mut self.lanes {
            if !wanted.contains(i)
                && Self::is_open(parts)
                && let Some(last) = parts.last_mut()
            {
                last.end = at;
            }
            parts.retain(|p| !p.is_empty());
            if parts.is_empty() {
                self.early.remove(i);
            }
        }
        for &i in wanted {
            let parts = self.lanes.entry(i).or_default();
            if !Self::is_open(parts) {
                parts.push(at..i64::MAX);
            }
        }
    }
    /// From now on it is written like this.
    pub fn write_as(&mut self, how: Overdub, release: Merge) {
        // This counts for all of it, even if it is chosen while Merge is off.
        self.release = release;
        if self.over.last().is_none_or(|last| last.1 != how) {
            self.over.push((self.plan.heard().max(0), how));
        }
    }
    /// What each track recorded, up to the end of the take.
    fn recorded(&self) -> BTreeMap<usize, Vec<Range<i64>>> {
        let end = self.plan.end();
        let end = match self.plan.length.filter(|_| !self.plan.looped) {
            Some(n) => end.min(i64::try_from(n).unwrap_or(i64::MAX)),
            None => end,
        };
        let cut = |p: &Range<i64>| p.start..p.end.min(end);
        let lanes = self.lanes.iter().map(|(i, parts)| {
            let parts = parts.iter().map(cut).filter(|p| !p.is_empty());
            (*i, parts.collect::<Vec<_>>())
        });
        lanes.filter(|l| !l.1.is_empty()).collect()
    }
    /// The passes of one track, cut where the take went back to its start. A
    /// short loop has very many, so they come one by one.
    fn passes(&self, parts: Vec<Range<i64>>) -> impl Iterator<Item = Pass> + use<> {
        let Plan { start, length, .. } = self.plan;
        let long = length.filter(|_| self.plan.looped);
        let long = long.map_or(i64::MAX, |n| i64::try_from(n).unwrap_or(i64::MAX).max(1));
        parts.into_iter().flat_map(move |part| {
            let mut at = part.start;
            std::iter::from_fn(move || {
                let from = at;
                let lap = from / long * long;
                at = lap.saturating_add(long).min(part.end);
                let place = |at: i64| start.saturating_add((at - lap) as u64);
                let range = place(from)..place(at);
                (from < part.end).then_some(Pass { from, range })
            })
        })
    }
    /// Tells of a take that the output cut short.
    fn cut_short(&self, doc: &Session, tracks: &BTreeSet<usize>) -> Option<String> {
        let Plan { clock, length, .. } = &self.plan;
        let planned = length.filter(|_| !self.plan.looped);
        let end = self.plan.end().max(0) as u64;
        if !clock.lost() || planned.is_some_and(|n| end >= n) {
            return None;
        }
        let names = tracks.iter().filter_map(|&i| doc.tracks.get(i));
        let names = names.map(|t| t.name.as_str()).collect::<Vec<_>>();
        let names = Some(names.join(", ")).filter(|n| !n.is_empty())?;
        let told = live::short(&names, end, planned, doc.sample_rate);
        Some(format!("{told}: {}", multitrack::OUTPUT_LOST))
    }
}

/// A take without any audio input.
pub(super) struct Solo {
    plan: Plan,
    /// Frames that play after it.
    after: u64,
    left: std::cell::Cell<bool>,
    ended: std::cell::Cell<Option<Instant>>,
}
impl Solo {
    fn position(&self) -> (u64, Option<(u32, u32)>) {
        let Plan { start, length, .. } = self.plan;
        let heard = self.plan.heard();
        let Ok(on) = u64::try_from(heard) else {
            // The timeline stands still during the count-off.
            let clock = &self.plan.clock;
            let roll = clock.before().saturating_sub_unsigned(clock.held()).max(0) as u64;
            return (start - heard.unsigned_abs().min(roll), Some((1, 1)));
        };
        match length.filter(|&n| n > 0) {
            Some(n) if self.plan.looped => {
                let pass = u32::try_from(on / n).unwrap_or(u32::MAX - 1) + 1;
                (start + on % n, Some((pass, pass)))
            }
            Some(n) => {
                let on = on.min(n.saturating_add(self.after));
                (start.saturating_add(on), Some((1, 1)))
            }
            None => (start.saturating_add(on), None),
        }
    }
    /// The last of it was heard, or all that a lost output still played.
    fn over(&self) -> bool {
        let clock = &self.plan.clock;
        let planned = self.plan.length.filter(|_| !self.plan.looped);
        // As it was planned for the output.
        let whole = |n: u64| {
            let all = n.saturating_add(self.after);
            all.saturating_add_signed(clock.before())
        };
        let whole = planned.map(whole);
        let gone = clock.left() || clock.lost();
        let Some(end) = gone.then(|| clock.span()).or(whole) else {
            return false;
        };
        if !gone && !clock.given(end) {
            return false;
        }
        let since = self.ended.get().unwrap_or_else(Instant::now);
        self.ended.set(Some(since));
        // What a keyboard sent by then may still be on its way.
        let way = i64::from(clock.rate() / 50);
        let end = i64::try_from(end.saturating_add_signed(-clock.before())).unwrap_or(i64::MAX);
        let end = end.saturating_add(way);
        since.elapsed() >= LATE || clock.place().is_none_or(|place| place(now()) >= end)
    }
}

/// What runs behind a take, until its files are finished.
pub(super) enum Reel {
    Audio(Multitrack),
    Keys(Solo),
}
impl Reel {
    #[cfg(test)]
    pub fn audio(&self) -> &Multitrack {
        match self {
            Self::Audio(take) => take,
            Self::Keys(_) => panic!("a take without audio"),
        }
    }
    pub fn frames(&self) -> u64 {
        match self {
            Self::Audio(take) => take.frames(),
            Self::Keys(take) => take.plan.heard().max(0) as u64,
        }
    }
    pub fn pass_position(&self) -> (u64, Option<(u32, u32)>) {
        match self {
            Self::Audio(take) => take.pass_position(),
            Self::Keys(take) => take.position(),
        }
    }
    pub fn early(&self) -> bool {
        match self {
            Self::Audio(take) => take.early(),
            Self::Keys(take) => {
                let end = take.plan.end().min(take.plan.heard());
                take.plan.clock.before() > 0 && end <= 0
            }
        }
    }
    /// Something of the take itself was heard, and did not pass in silence.
    pub fn begun(&self) -> bool {
        match self {
            Self::Audio(take) => take.entered() && !take.early(),
            Self::Keys(_) => !self.empty(),
        }
    }
    /// It ended before anything of the take was heard.
    pub fn empty(&self) -> bool {
        match self {
            Self::Audio(take) => take.early(),
            Self::Keys(take) => take.plan.end().min(take.plan.heard()) <= 0,
        }
    }
    pub fn counting(&self) -> bool {
        match self {
            Self::Audio(take) => take.counting(),
            Self::Keys(take) => {
                let clock = &take.plan.clock;
                let played = take.plan.heard() + clock.before();
                played < clock.held() as i64
            }
        }
    }
    pub fn peaks(&self, n: usize) -> [f32; 2] {
        match self {
            Self::Audio(take) => take.peaks(n),
            Self::Keys(_) => [0.; 2],
        }
    }
    /// Nothing more will come.
    pub fn over(&self) -> bool {
        match self {
            Self::Audio(take) => take.broken() || take.reached_out(),
            Self::Keys(take) => take.over(),
        }
    }
    pub fn leave(&self) {
        match self {
            Self::Audio(take) => take.leave(),
            Self::Keys(take) => take.left.set(take.left.get() || !take.plan.clock.lost()),
        }
    }
    pub fn broke(&self) -> bool {
        match self {
            Self::Audio(take) => take.broke(),
            Self::Keys(take) => take.plan.clock.lost() && !take.left.get(),
        }
    }
    pub fn trouble(&self) -> String {
        match self {
            Self::Audio(take) => take.trouble(),
            Self::Keys(_) if self.broke() => multitrack::OUTPUT_LOST.into(),
            Self::Keys(_) => String::new(),
        }
    }
}

impl Studio {
    /// Plays for a take that has keyboards only.
    pub(super) fn start_keys(
        &mut self,
        mut player: Player,
        plan: (u64, Option<u64>, bool),
        around: multitrack::Around,
    ) -> Result<(Reel, Playback)> {
        let (start, length, looped) = plan;
        let rate = player.sample_rate();
        let multitrack::Around { count, rolls, .. } = around;
        let before = rolls[0].min(start);
        let after = length.filter(|_| !looped).map_or(0, |_| rolls[1]);
        player.approach(start - before);
        let mut clock = Clock::new(rate, player.latency() as u64, false);
        clock.rolls = [count.frames + before, after];
        clock.counted = count.frames;
        if let Some(n) = length.filter(|_| !looped) {
            clock.plan(clock.rolls[0].saturating_add(n).saturating_add(after));
        }
        let clock = Arc::new(clock);
        let out = self.open_out(rate)?;
        let playback = out.play_cued(player, Some(clock.clone()), None, count)?;
        let plan = Plan {
            clock,
            start,
            length,
            looped,
        };
        let solo = Solo {
            plan,
            after,
            left: Default::default(),
            ended: Default::default(),
        };
        Ok((Reel::Keys(solo), playback))
    }
    /// Record Enable of a track of notes while a take runs. False if this is
    /// not one, or if the buttons do more than that now.
    /// None if this is not about such a track.
    pub(super) fn arm_live(&mut self, i: usize, how: arm::Press) -> Option<Result<()>> {
        let (Some(doc), Some(live)) = (&self.doc, &self.tape.live) else {
            return None;
        };
        let one = matches!(
            how,
            arm::Press::Record(arm::Reach::One | arm::Reach::Isolated | arm::Reach::Picked)
        );
        if !one || !arm::playable(doc, i) || live.by_track().is_some() {
            return None;
        }
        let before = self.arm.clone();
        let picked = self.chosen();
        let picked = picked.into_iter().filter(|&n| arm::playable(doc, n));
        let done = self.arm.press(doc, i, &picked.collect(), how, false);
        // Audio tracks stay as they are until the take is over.
        self.arm.on = before.on.clone();
        let done = done.and_then(|()| self.follow_buttons());
        if done.is_err() {
            self.arm = before;
        }
        Some(done)
    }
    /// Arms the next or the last track of notes in place of this one.
    pub(super) fn pass_arming(&mut self, back: bool) {
        let from = self.chosen().first().copied();
        let Some(doc) = &self.doc else { return };
        let before = self.arm.clone();
        self.arm.pass_on(doc, from, back);
        if self.tape.live.is_some()
            && let Err(e) = self.follow_buttons()
        {
            self.arm = before;
            self.status = format!("Error · {e}");
        }
    }
    /// The button of MIDI Merge, which also counts from now on in a take.
    pub(super) fn merge_key(&mut self, ui: &mut egui::Ui, place: Rect) {
        let looped = self.tape.mode == live::Mode::Loop;
        self.inputs.take.merge_button(ui, place, looped);
        self.follow_merge();
    }
    /// The same without the button, which is off in Loop Record.
    pub(super) fn turn_merge(&mut self) {
        if self.tape.mode != live::Mode::Loop {
            self.inputs.take.merge ^= true;
            self.follow_merge();
        }
    }
    pub(super) fn follow_merge(&mut self) {
        if let Some(live) = &mut self.tape.live {
            let take = &self.inputs.take;
            live.keys.write_as(take.how(live.loop_record), take.release);
        }
    }
    /// Writes what the keyboards played, in one step with the audio if that is placed
    /// already. Then `moved` has the new place of each track. Returns the number of tracks, and what to tell of them,
    /// first what is only good to know.
    pub(super) fn place_keys(
        &mut self,
        keys: &KeyLanes,
        looped: bool,
        moved: Option<Vec<Option<usize>>>,
    ) -> (usize, [Vec<String>; 2]) {
        let mut told = [vec![], vec![]];
        let placed = moved.is_some();
        let place = |i: usize| {
            let new = moved.as_ref().and_then(|all| *all.get(i)?);
            new.unwrap_or(i)
        };
        let lanes = keys.recorded().into_iter().map(|(i, l)| (place(i), l));
        let lanes = lanes.collect::<BTreeMap<_, _>>();
        let early = keys
            .early
            .iter()
            .map(|i| place(*i))
            .collect::<BTreeSet<_>>();
        let tracks = lanes.keys().copied().collect::<BTreeSet<_>>();
        let clock = keys.plan.clock.place();
        let (Some(clock), false) = (clock, lanes.is_empty()) else {
            self.inputs.take.give_up();
            return (0, told);
        };
        if !placed {
            self.commit_pending_mix();
        }
        let Some(before) = self.doc.clone() else {
            return (0, told);
        };
        told[0].extend(keys.cut_short(&before, &tracks));
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let seed = seed.map_or(0, |t| t.as_nanos() as u64);
        let way = keytake::Way {
            over: keys.over.clone(),
            release: keys.release,
            heard_only: looped,
            first: keys.first.map(|from| (from, early)),
            quantize: self.editing.midi_ops.input(seed, self.grid_value()),
        };
        let mut next = before.clone();
        let lanes = lanes.into_iter().map(|(i, parts)| (i, keys.passes(parts)));
        let new = match self
            .inputs
            .take
            .write(&mut next, lanes.collect(), &way, clock)
        {
            Ok(new) => new,
            Err(e) => {
                told[1].push(e.to_string());
                return (0, told);
            }
        };
        if next != before {
            if let Err(e) = self.keep_take(next) {
                told[1].push(e.to_string());
                return (0, told);
            }
            if !placed {
                self.history.record(before);
            }
        }
        if keys.plan.clock.stalled() {
            told[0].push(
                "playback stood still for a moment, and the notes follow what was heard".into(),
            );
        }
        let count = new.tracks;
        match new.written.left_out {
            0 => {}
            1 => told[0].push("1 note ended ahead of bar 1 and is left out".into()),
            n => told[0].push(format!("{n} notes ended ahead of bar 1 and are left out")),
        }
        told[0].extend(new.unmoved);
        told[1].extend(new.lost);
        if new.full {
            told[1].push("more was played than a take can hold, and the end is missing".into());
        }
        (count, told)
    }
}
