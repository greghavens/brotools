//! A take on the armed tracks while the rest of the session plays. Nothing may
//! rebuild the session until the take has its place in it.
use super::*;
use brotools_engine::{Clip, midi_take::Overdub, plugins::Insert};
use keylive::{KeyLanes, Plan, Reel};
use multitrack::{Armed, Inputs, TrackTake};
use record::Passes;
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

pub(super) const BUSY: &str = "stop recording first";
pub(super) const DIALOG: &str = "close the dialog that is open first";
/// The picture of a running take holds this many columns a second.
const COLUMNS: u32 = 20;
pub(super) const FULL: &str = "a pass holds 200 punches. Stop to go on";
pub(super) type Place = (u64, Option<Range<u64>>, bool);

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum Mode {
    #[default]
    Normal,
    /// A take goes into the recording that lies there.
    Destructive,
    /// Pass after pass over the selection until stopped.
    Loop,
    /// The Record button records in and out while the session plays.
    Quick,
    /// So does the Record Enable button of each track, for that track.
    Track,
}
impl Mode {
    /// The one below it in the menu, and the first after the last.
    pub fn next(self) -> Self {
        let at = Self::ALL.iter().position(|m| m.0 == self);
        Self::ALL[at.map_or(0, |at| (at + 1) % Self::ALL.len())].0
    }
    pub const ALL: [(Self, &str); 5] = [
        (Self::Normal, "Normal"),
        (Self::Destructive, "Destructive"),
        (Self::Loop, "Loop"),
        (Self::Quick, "QuickPunch"),
        (Self::Track, "TrackPunch"),
    ];
    /// Stands in for its symbol on the Record button.
    pub fn letter(self) -> &'static str {
        match self {
            Self::Normal => "",
            Self::Destructive => "D",
            Self::Loop => "L",
            Self::Quick => "P",
            Self::Track => "T",
        }
    }
    /// Whether a pass is recorded in the background for punches.
    pub(super) fn punches(self) -> bool {
        matches!(self, Self::Quick | Self::Track)
    }
}
/// A moment of a take.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Mark {
    /// On the timeline, as far as the clocks are known by then.
    at: u64,
    /// Frames captured until then, which stay right once they are.
    taken: u64,
}
/// Parts of a take that are wanted, while all of it is recorded. One without
/// any length was asked for all the same.
#[derive(Default)]
struct Punches {
    done: Vec<Range<Mark>>,
    /// Where the running one began.
    open: Option<Mark>,
}
impl Punches {
    /// As many as one pass may have.
    const MOST: usize = 200;
    /// Whether no other one can begin.
    fn full(&self) -> bool {
        self.open.is_none() && self.done.len() >= Self::MOST
    }
    fn press(&mut self, at: Mark) -> Result<()> {
        if let Some(from) = self.open.take() {
            self.done.push(from..at);
            return Ok(());
        }
        if self.full() {
            return Err(FULL.into());
        }
        self.open = Some(at);
        Ok(())
    }
    /// All of them, with the running one up to `at`.
    fn list(&self, at: u64) -> impl Iterator<Item = Range<u64>> + '_ {
        let done = self.done.iter().map(|p| p.start.at..p.end.at);
        done.chain(self.open.map(|from| from.at..at))
    }
    fn any(&self) -> bool {
        self.open.is_some() || !self.done.is_empty()
    }
    /// All of them in captured frames. The running one goes on to the end.
    fn taken(&self) -> Vec<Range<u64>> {
        let done = self.done.iter().map(|p| p.start.taken..p.end.taken);
        let open = self.open.map(|from| from.taken..u64::MAX);
        done.chain(open).collect()
    }
}
#[derive(Default)]
pub(super) struct Tape {
    pub mode: Mode,
    pub guitar_next: bool,
    pub follow_destructive: bool,
    pub retire_destructive: bool,
    /// The next Play records.
    pub ready: bool,
    pub live: Option<Live>,
    pub wait: wait::Wait,
}
struct Lane {
    track: usize,
    stereo: bool,
    /// Loudest samples of each column.
    loud: Vec<[f32; 2]>,
    /// Without a button to punch with, all of the take is wanted.
    punches: Punches,
}
/// Clips for one track, or why there are none.
type Placed = (TrackTake, std::result::Result<Vec<Clip>, String>);
type Written = (Vec<Placed>, Vec<(usize, String)>);
type Finished = (
    Written,
    Option<String>,
    overwrite::Woven,
    overwrite::Rendered,
);
pub(super) struct Live {
    guitar: Option<(usize, Box<brotools_engine::ClipProps>)>,
    /// Gone once the files are being finished.
    take: Option<Reel>,
    /// Must outlive the take, so nothing else may end it.
    ctrl: Arc<Control>,
    /// What keyboards hold ends with the take, however long its files need.
    thru: thru::Thru,
    mouth: midi_out::Mouth,
    lanes: Vec<Lane>,
    /// The tracks that record keyboards.
    pub keys: KeyLanes,
    /// The same as plug-ins are told of it.
    records: Arc<brotools_engine::TakeSpan>,
    /// Each pass is a take of its own.
    pub loop_record: bool,
    pub start: u64,
    /// Where the take ends and playback goes on.
    until: u64,
    /// Tracks whose inputs open with the take and close with it, if anything
    /// plays around it.
    cue: Option<stage::Gates>,
    pub at: u64,
    /// Nothing of the take itself was heard yet.
    early: bool,
    /// Something of the take itself was heard.
    pub begun: bool,
    /// The count-off is still heard.
    counting: bool,
    /// Frames captured by then.
    taken: u64,
    rate: u32,
    /// Length of the session before the take.
    end: u64,
    stopping: Option<Instant>,
    /// Nothing of the take is wanted.
    cancelled: bool,
    /// The user has said so.
    called_off: bool,
    /// The cursor goes to the start of the session afterwards.
    pub home: bool,
    /// Whether the Record button is down, in a pass for punches.
    button: Option<bool>,
    /// The tracks have buttons for that too.
    by_track: bool,
    /// The clips that hold the take, if it is destructive.
    woven: overwrite::Woven,
    rendered: overwrite::Rendered,
    /// What ended a pass that holds no punch.
    trouble: String,
    pass: u32,
    written: Option<thread::JoinHandle<Finished>>,
}
impl Live {
    /// What the player of a take is to know of an insert that was changed.
    pub fn heard(&self, track: usize, insert: &Insert) -> Insert {
        let mut insert = insert.clone();
        if self.cue.is_some() && self.lanes.iter().any(|l| l.track == track) {
            still(&mut insert);
        }
        insert
    }
    /// Playback stops where it is, and the take ends with what was heard.
    pub fn stop(&mut self) {
        if self.stopping.is_none() {
            self.stopping = Some(Instant::now());
            if let Some(take) = &self.take {
                take.leave();
            }
            self.ctrl.command.store(PAUSE, SeqCst);
            self.thru.hush();
            self.mouth.hush();
        }
    }
    /// The Record button or its key, with these tracks armed.
    pub fn press(&mut self, armed: &BTreeSet<usize>) -> Result<()> {
        match self.button.filter(|_| self.stopping.is_none()) {
            Some(down) => self.turn(!down, armed),
            None => {
                self.stop();
                Ok(())
            }
        }
    }
    /// Punches every track in or out at one moment, so that each one records
    /// while both the Record button and its own are on. All of them, or none.
    fn turn(&mut self, down: bool, armed: &BTreeSet<usize>) -> Result<()> {
        if self.stopping.is_some() {
            return Ok(());
        }
        let keys = armed.iter().copied().filter(|&i| !self.holds(i));
        let keys = keys.filter(|_| down || self.button.is_none());
        let keys = keys.collect::<BTreeSet<_>>();
        self.keys.check(&keys)?;
        if self.button.is_none() {
            self.keys.set(&keys);
            return Ok(());
        }
        self.follow();
        let was = self.records_now();
        let (at, taken) = (self.at, self.taken);
        let wanted = |l: &Lane| down && armed.contains(&l.track);
        let lanes = &mut self.lanes;
        if lanes.iter().any(|l| wanted(l) && l.punches.full()) {
            return Err(FULL.into());
        }
        for lane in lanes {
            if wanted(lane) != lane.punches.open.is_some() {
                lane.punches.press(Mark { at, taken })?;
            }
        }
        self.keys.set(&keys);
        self.button = Some(down);
        match (was, self.records_now()) {
            (false, true) => self.records.begin(at),
            (true, false) => self.records.end(at),
            _ => {}
        }
        Ok(())
    }
    /// The tracks of a pass in which each one can be punched by itself.
    pub fn by_track(&self) -> Option<BTreeSet<usize>> {
        let open = self.by_track && self.stopping.is_none();
        open.then(|| self.lanes.iter().map(|l| l.track).collect())
    }
    /// Its Record button punches, and does not end it.
    pub fn punches(&self) -> bool {
        self.button.is_some()
    }
    /// Whether it records right now, and whether it still plays, as others are told.
    pub fn standing(&self) -> [bool; 2] {
        let on = self.stopping.is_none();
        let records = !self.counting && self.button.unwrap_or_else(|| self.within());
        [on && records, on]
    }
    /// The Record button is down, whether or not a track records.
    /// Record begins or ends a punch in it.
    pub fn takes_punches(&self) -> bool {
        self.button.is_some()
    }
    pub fn button(&self) -> bool {
        self.button == Some(true)
    }
    /// Whether the track is recorded, wanted or not.
    pub fn holds(&self, track: usize) -> bool {
        self.lanes.iter().any(|l| l.track == track)
    }
    /// Between what plays before the take and what plays after it.
    fn within(&self) -> bool {
        self.button.is_none() && (self.start..self.until).contains(&self.at)
    }
    /// Whether the input of the track waits for the take, or has had it.
    pub fn cued(&self, track: usize) -> bool {
        let cue = self.cue.as_ref().and_then(|c| c.get(track));
        cue.is_some_and(|c| c.load(Relaxed))
    }
    /// Tracks in Input Only hear their inputs all the time.
    pub fn cue(&self, only: &BTreeSet<usize>) {
        for (i, gate) in self.cue.iter().flat_map(|c| c.iter()).enumerate() {
            gate.store(self.holds(i) && !only.contains(&i), Relaxed);
        }
    }
    /// Whether what is played now goes into the session.
    pub fn records_now(&self) -> bool {
        !self.counting
            && (self.within()
                || self.keys.any_open() && self.button.is_some()
                || self.lanes.iter().any(|l| l.punches.open.is_some()))
    }
    /// The same, on a track whose recording would play otherwise.
    pub fn punched(&self, track: usize) -> bool {
        self.button.is_some() && (self.takes_over(track) || self.keys.open(track))
    }
    /// Whether the input of the track is heard in place of its recording.
    pub fn takes_over(&self, track: usize) -> bool {
        let mut lanes = self.lanes.iter().filter(|l| l.track == track);
        lanes.any(|l| self.within() || l.punches.open.is_some())
    }
    /// Stops and gives up the audio. Too late once the files are finished.
    pub fn cancel(&mut self) {
        if self.take.is_some() {
            (self.cancelled, self.called_off) = (true, true);
            self.stop();
        }
    }
    fn told(&self) -> &'static str {
        if self.counting {
            return count::TOLD;
        }
        if self.button.is_none() && !self.within() {
            return match self.at < self.start {
                true => "Pre-roll",
                false => "Post-roll",
            };
        }
        match (self.records_now(), self.by_track && self.button()) {
            (true, _) => "Recording",
            (_, true) => "Playing · Record Enable punches a track in",
            _ => "Playing · Record punches in",
        }
    }
    /// Whether this is a pass that was never punched, or a take that ended
    /// before its start.
    fn unused(&self) -> bool {
        match self.button {
            Some(_) => !self.keys.any() && !self.lanes.iter().any(|l| l.punches.any()),
            None => self.early,
        }
    }
    /// Takes in what was captured since the last call.
    fn follow(&mut self) {
        let Some(take) = &self.take else { return };
        // Counted first, as more may arrive before the position is read.
        self.taken = take.frames();
        let (at, pass) = take.pass_position();
        (self.at, self.early) = (at, take.early());
        self.begun |= take.begun();
        self.counting = take.counting();
        let pass = pass.map_or(1, |p| p.0);
        if pass != self.pass {
            // Each pass draws over the last one.
            self.pass = pass;
            self.lanes.iter_mut().for_each(|l| l.loud.clear());
        }
        if self.counting || self.at < self.start || self.at >= self.until {
            // Takes what is around the take off the meters.
            (0..self.lanes.len()).for_each(|n| _ = take.peaks(n));
            return;
        }
        let column = (self.at - self.start) * u64::from(COLUMNS) / u64::from(self.rate);
        for (n, lane) in self.lanes.iter_mut().enumerate() {
            let mut peaks = take.peaks(n);
            if !lane.stereo {
                peaks[1] = peaks[0];
            }
            let last = lane.loud.last().copied().unwrap_or_default();
            // A late frame leaves no hole in the picture.
            while (lane.loud.len() as u64) < column {
                lane.loud.push(last);
            }
            match lane.loud.get_mut(column as usize) {
                Some(kept) => *kept = [0, 1].map(|s| kept[s].max(peaks[s])),
                None => lane.loud.push(peaks),
            }
        }
    }
    /// The parts of a lane that `draw` covers, from left to right.
    pub fn covers(&self, i: usize, x: impl Fn(u64) -> f32) -> Vec<egui::Rangef> {
        let Some(own) = self.lanes.iter().find(|l| l.track == i) else {
            return vec![];
        };
        let wide = |part: Range<u64>| egui::Rangef::new(x(part.start), x(part.end));
        let mut parts: Vec<_> = match self.button {
            Some(_) => own.punches.list(self.at).map(wide).collect(),
            None => vec![wide(self.start..self.at.min(self.until).max(self.start))],
        };
        parts.retain(|p| p.span() > 0.);
        parts.sort_by(|a, b| a.max.total_cmp(&b.max));
        parts
    }
    /// The growing clip on one lane.
    pub fn draw(&self, p: &egui::Painter, i: usize, lane: Rect, x: impl Fn(u64) -> f32) {
        let Some(own) = self.lanes.iter().find(|l| l.track == i) else {
            return;
        };
        match self.button {
            Some(_) => {
                (own.punches.list(self.at)).for_each(|part| self.draw_part(p, own, part, lane, &x))
            }
            None => {
                let end = self.at.min(self.until).max(self.start);
                self.draw_part(p, own, self.start..end, lane, &x);
            }
        }
    }
    fn draw_part(
        &self,
        p: &egui::Painter,
        own: &Lane,
        part: Range<u64>,
        lane: Rect,
        x: &impl Fn(u64) -> f32,
    ) {
        let whole = Rect::from_x_y_ranges(x(part.start)..=x(part.end), lane.y_range());
        let rect = whole.shrink2(vec2(0., 1.)).intersect(lane);
        if !rect.is_positive() {
            return;
        }
        p.rect_filled(rect, 1., C::from_rgb(150, 44, 44));
        let sides = if own.stereo { 2 } else { 1 };
        let tall = rect.height() / sides as f32;
        let place = |n: usize| x(self.start + n as u64 * u64::from(self.rate) / u64::from(COLUMNS));
        // Only the columns in view, as a long pass may hold many punches.
        let until = |edge: f32| {
            let (mut low, mut high) = (0, own.loud.len());
            while low < high {
                let mid = low.midpoint(high);
                match place(mid) < edge {
                    true => low = mid + 1,
                    false => high = mid,
                }
            }
            low
        };
        let shown = until(rect.left()).saturating_sub(1)..until(rect.right());
        let level = |n: usize, side: usize| own.loud[n][side];
        for side in 0..sides {
            let mid = rect.top() + (side as f32 + 0.5) * tall;
            let mut from = shown.start;
            while from < shown.end {
                let left = place(from);
                let mut loud = level(from, side);
                from += 1;
                while from < shown.end && place(from) < left + 1. {
                    loud = loud.max(level(from, side));
                    from += 1;
                }
                let column =
                    Rect::from_x_y_ranges(left..=place(from).max(left + 1.), rect.y_range());
                let column = column.intersect(rect);
                if column.is_positive() {
                    let reach = loud.min(1.) * (tall / 2. - 2.);
                    let bar =
                        Rect::from_x_y_ranges(column.x_range(), mid - reach..=mid + reach.max(0.5));
                    p.rect_filled(bar, 0., C::from_gray(16));
                }
            }
        }
    }
}

/// What plays during a take. The input stands in for the whole strip of each
/// armed track, so nothing of that strip may sound or show a level, not even
/// in the moment between the end of a selection and that of the playback.
fn backing(doc: &Session, armed: &BTreeSet<usize>) -> Result<Session> {
    let mut rest = doc.clone();
    rest.allow_locked(|d| d.clear_range(armed, 0..u64::MAX, false))?;
    for &i in armed {
        rest.tracks[i].inserts.clear();
        rest.tracks[i].routing.sends.clear();
    }
    Ok(rest)
}
/// A generator sounds with the input already. It keeps its place, as controls
/// are found by it.
pub(super) fn still(insert: &mut Insert) {
    if insert.plugin == "signal" {
        insert.params.insert("level".into(), -95.);
        insert.moves.remove("level");
    }
}
/// The same if something plays around the take. The tracks are heard as they
/// are, but for `range`.
fn around(doc: &Session, armed: &BTreeSet<usize>, range: Range<u64>) -> Result<Session> {
    let mut rest = doc.clone();
    rest.allow_locked(|d| d.clear_range(armed, range, false))?;
    for &i in armed {
        rest.tracks[i].inserts.iter_mut().for_each(still);
    }
    Ok(rest)
}
/// A name every system accepts for a file.
fn plain(name: &str) -> String {
    let odd = |c: char| c.is_control() || r#"\/:*?"<>|"#.contains(c);
    let name = name.replace(odd, "_");
    match name.trim().trim_matches('.') {
        "" => "Audio".into(),
        name => name.chars().take(100).collect(),
    }
}
fn clips(take: &TrackTake, project: &Path) -> Result<Vec<Clip>> {
    // One pass is an ordinary clip.
    let take = TrackTake {
        passes: take.passes.filter(|p| p.count > 1),
        ..take.clone()
    };
    let doc = take.session(project)?;
    Ok(doc.tracks.into_iter().flat_map(|t| t.clips).collect())
}
/// Says how much is kept of a take that ended too early.
pub(super) fn short(names: &str, kept: u64, planned: Option<u64>, rate: u32) -> String {
    let planned = planned.map_or(String::new(), |p| format!(" of {}", clock(p, rate)));
    format!("{names} cut short, {}{planned} kept", clock(kept, rate))
}
/// Which tracks miss their end, how much they have, and why.
fn cut_short<'a>(
    doc: Option<&Session>,
    takes: impl Iterator<Item = &'a TrackTake>,
) -> Option<String> {
    let mut takes = takes.filter(|t| t.partial).peekable();
    // All tracks of a take end together.
    let one = *takes.peek()?;
    // Both sides of a pair go by the first, even if only the other is here.
    let first = |t: &TrackTake| doc?.linked([t.track]).first().copied();
    let tracks = takes.filter_map(first).collect::<BTreeSet<_>>();
    let name = |t: usize| Some(doc?.tracks.get(t)?.name.as_str());
    let names = tracks.into_iter().filter_map(name);
    let names = names.collect::<Vec<_>>().join(", ");
    let planned = one.passes.map(|p| p.total());
    let told = short(&names, one.kept, planned, one.rate);
    Some(match one.cause.as_str() {
        "" => told,
        cause => format!("{told}: {cause}"),
    })
}
type New = [(usize, Vec<Clip>)];
/// The punches of each track, in captured frames.
type Cuts = BTreeMap<usize, Vec<Range<u64>>>;
/// Which of these have every side of their track with them.
fn whole(doc: &Session, new: &New) -> Vec<bool> {
    let spans = |clips: &[Clip]| {
        clips
            .iter()
            .map(|c| (c.start, c.frames))
            .collect::<Vec<_>>()
    };
    let has = |i: usize, own: &[Clip]| new.iter().any(|(t, c)| *t == i && spans(c) == spans(own));
    let whole = |(t, own): &(usize, Vec<Clip>)| doc.linked([*t]).into_iter().all(|i| has(i, own));
    new.iter().map(whole).collect()
}
/// Leave only the latest pass of `length` frames to be placed, and return the
/// others. A last pass that ended before its middle is one of those, unless it is
/// all there is.
fn split(new: &mut New, length: u64) -> Vec<Vec<(usize, Vec<Clip>)>> {
    let mut earlier = Vec::new();
    for (track, clips) in new {
        let short = |c: &mut Clip| c.frames < length.div_ceil(2);
        let short = if clips.len() > 1 {
            clips.pop_if(short)
        } else {
            None
        };
        let latest = clips.split_off(clips.len().saturating_sub(1));
        let others = std::mem::replace(clips, latest).into_iter().chain(short);
        for (n, clip) in others.enumerate() {
            earlier.resize_with(earlier.len().max(n + 1), Vec::new);
            earlier[n].push((*track, vec![clip]));
        }
    }
    earlier
}
/// Put the new clips in, in place of what they cover.
fn lay(doc: &mut Session, new: &New) -> Result<()> {
    let span = |c: &Clip| c.start..c.start.saturating_add(c.frames);
    // Clear first, as both sides of a stereo pair are cleared together.
    for (track, clips) in new {
        for clip in clips {
            // A locked clip stays, and the take covers it.
            let _ = doc.clear_range(&BTreeSet::from([*track]), span(clip), false);
        }
    }
    let mut tops = Vec::new();
    for (track, clips) in new {
        for clip in clips {
            let own = span(clip);
            let sides = doc.linked([*track]).into_iter().chain([*track]);
            let under = sides.flat_map(|t| &doc.tracks[t].clips).filter(|c| {
                let other = span(c);
                other.start < own.end && own.start < other.end
            });
            let top = under.map(|c| c.props.layer).max();
            let above = top.map_or(Some(0), |t| t.checked_add(1));
            tops.push(above.ok_or("no layer is left above a locked clip")?);
        }
    }
    let new = new
        .iter()
        .flat_map(|(t, clips)| clips.iter().map(move |c| (*t, c)));
    for ((track, clip), top) in new.zip(tops) {
        let mut clip = clip.clone();
        clip.props.layer = top;
        doc.tracks[track].clips.push(clip);
    }
    Ok(())
}
/// Cuts the punches out of clips that hold a whole pass, numbered from one.
/// They are given in captured frames, and `takes` tell where those lie.
/// Returns the numbers of those that no audio was recorded for.
fn cut(new: &mut New, takes: &[TrackTake], punches: &Cuts) -> BTreeMap<usize, Vec<usize>> {
    let mut missed = BTreeMap::<_, Vec<_>>::new();
    for (track, clips) in new {
        let take = takes.iter().find(|t| t.track == *track);
        let (Some(take), Some(whole)) = (take, clips.pop()) else {
            continue;
        };
        let stem = whole.media.file_stem().unwrap_or_default();
        let mut stem = stem.to_string_lossy().into_owned();
        if whole.right.is_some() {
            stem = multitrack::both_sides(&stem);
        }
        let end = whole.start + whole.frames;
        let punches = punches.get(track).map_or(&[][..], |p| p);
        for (n, part) in punches.iter().enumerate() {
            let place = |taken: u64| match taken {
                u64::MAX => end,
                taken => take.place(taken).clamp(whole.start, end),
            };
            let (from, to) = (place(part.start), place(part.end));
            if from >= to {
                missed.entry(*track).or_default().push(n + 1);
                continue;
            }
            let mut clip = whole.clone();
            (clip.start, clip.frames) = (from, to - from);
            clip.offset += from - whole.start;
            clip.props.name = Some(format!("{stem}-{:02}", n + 1));
            clips.push(clip);
        }
    }
    missed
}
/// Fades each punch into the clip that ends or starts right at its edge, over
/// audio beside the punch itself. An edge where that cannot be done stays hard,
/// so no fade ever reaches into this punch or another one.
/// `files` are the whole passes.
fn soften(doc: &mut Session, new: &New, files: &[(usize, Clip)], length: u64) {
    for (track, clips) in new {
        let group = doc.linked([*track]);
        // Both sides of a pair are done together, with the first one.
        if group.first() != Some(track) {
            continue;
        }
        for edge in clips
            .iter()
            .flat_map(|c| [(c.start, true), (c.start + c.frames, false)])
        {
            let old = group.iter().map(|&t| doc.tracks[t].clips.clone());
            let old = old.collect::<Vec<_>>();
            let done = group.iter().all(|&t| {
                let file = files.iter().find(|f| f.0 == t);
                file.is_some_and(|f| fade(&mut doc.tracks[t], &f.1, edge, length))
            });
            if !done {
                for (&t, clips) in group.iter().zip(old) {
                    doc.tracks[t].clips = clips;
                }
            }
        }
    }
}
fn fade(
    track: &mut brotools_engine::Track,
    file: &Clip,
    (at, incoming): (u64, bool),
    length: u64,
) -> bool {
    let end = |c: &Clip| c.start + c.frames;
    let meets = |c: &Clip| {
        if incoming {
            c.start == at
        } else {
            end(c) == at
        }
    };
    let own = |c: &Clip| c.media == file.media && meets(c);
    let Some(own) = track.clips.iter().rposition(own) else {
        return false;
    };
    let from = if incoming {
        at.saturating_sub(length)
    } else {
        at
    };
    let beside = |(i, c): &(usize, &Clip)| *i != own && c.start < from + length && end(c) > from;
    let mut beside = track.clips.iter().enumerate().filter(beside);
    let (Some((_, other)), None) = (beside.next(), beside.next()) else {
        return false;
    };
    // It has to reach past the fade, and not into the punch.
    let touches = match incoming {
        true => end(other) == at && other.start < from,
        false => other.start == at && end(other) > at + length,
    };
    if !touches || other.media == file.media {
        return false;
    }
    let own = &mut track.clips[own];
    match incoming {
        true if own.offset >= length && own.start >= length => {
            own.offset -= length;
            own.start -= length;
        }
        false if end(own) + length <= end(file) => {}
        _ => return false,
    }
    own.frames += length;
    let shape = brotools_engine::FadeShape::EqualPower;
    track.crossfade(Some(from), shape).is_ok()
}
/// The key that gives up a running take.
pub(super) fn cancel_key(i: &mut egui::InputState) -> bool {
    use egui::{Key, KeyboardShortcut, Modifiers};
    // With Shift it ends notes, and no take.
    let hushes = window::struck(i, Key::Period).is_some_and(|m| m.shift);
    !hushes && i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::Period))
}
/// The one for All MIDI Notes Off.
pub(super) fn hush_key(i: &mut egui::InputState) -> bool {
    use egui::{Key, KeyboardShortcut, Modifiers};
    let held = Modifiers::COMMAND | Modifiers::SHIFT;
    i.consume_shortcut(&KeyboardShortcut::new(held, Key::Period))
}
/// The keys that record at once, and stop a running take.
pub(super) fn record_key(i: &mut egui::InputState) -> bool {
    use egui::{Key, Modifiers};
    let own = [
        (Modifiers::NONE, Key::F12),
        (Modifiers::COMMAND, Key::Space),
    ];
    own.map(|(held, key)| went_down(i, held, key))
        .contains(&true)
}
/// Space alone, which plays and stops.
pub(super) fn play_key(i: &mut egui::InputState) -> bool {
    went_down(i, egui::Modifiers::NONE, egui::Key::Space)
}
/// The keys that go online. True if it also records there. They come ahead of those that
/// play and record, which would take them.
pub(super) fn online_key(i: &mut egui::InputState) -> Option<bool> {
    use egui::{Key, Modifiers};
    let own = [
        (Modifiers::COMMAND | Modifiers::ALT, Key::Space, true),
        (Modifiers::COMMAND, Key::J, false),
        (Modifiers::ALT, Key::Space, false),
    ];
    let mut own = own.into_iter();
    own.find_map(|(held, key, records)| went_down(i, held, key).then_some(records))
}
/// Start and Space, which pauses.
pub(super) fn pause_key(i: &mut egui::InputState) -> bool {
    went_down(i, start::START, egui::Key::Space)
}
/// Consumes the key. One that is held down repeats itself, and counts once.
fn went_down(i: &mut egui::InputState, held: egui::Modifiers, own: egui::Key) -> bool {
    let same = |m: egui::Modifiers| match start::is_held(m) || start::is_held(held) {
        true => start::exact(m, held),
        // With Shift it takes the video online, and comes ahead.
        false => m.matches_logically(held) && !(own == egui::Key::J && m.shift),
    };
    let mut down = false;
    i.events.retain(|event| match event {
        egui::Event::Key {
            key,
            pressed: true,
            repeat,
            modifiers,
            ..
        } if *key == own && same(*modifiers) => {
            down |= !repeat;
            false
        }
        _ => true,
    });
    down
}

impl Studio {
    /// The Record button of the transport.
    pub(super) fn press_record(&mut self) -> Result<()> {
        if self.tape.live.is_none() && self.machine_record() {
            return Ok(());
        }
        self.sync.hand();
        if self.tape.live.is_some() {
            return self.press_live();
        } else if !self.tape.ready && self.dialog_open() {
            return Err(DIALOG.into());
        } else if self.doc.is_none() {
            return self.begin_take(None);
        } else if !self.tape.ready && self.playback.is_some() && !self.paused {
            return Err("stop playback before recording".into());
        } else {
            self.tape.ready ^= true;
            self.drop_wait();
        }
        Ok(())
    }
    /// Record during a take: a punch, or the end of the take.
    pub(super) fn press_live(&mut self) -> Result<()> {
        let armed = self.armed_lanes();
        if let Some(live) = &mut self.tape.live {
            live.press(&armed)?;
            self.transport_status = live.told().into();
            self.trade();
        }
        Ok(())
    }
    /// The Record Enable buttons changed during a pass.
    pub(super) fn follow_buttons(&mut self) -> Result<()> {
        let armed = self.armed_lanes();
        if let Some(live) = &mut self.tape.live {
            live.turn(live.button(), &armed)?;
            self.transport_status = live.told().into();
            self.trade();
        }
        Ok(())
    }
    /// The recordings of the punched tracks fall silent as their inputs open,
    /// or come back as those close, with the same block and without waiting for
    /// the next frame.
    fn trade(&mut self) {
        let _together = self.ears.change();
        // A take cannot stop for what does not fit.
        self.set_strips();
        self.open_inputs();
    }
    /// The armed tracks, each with the other side of its pair.
    fn armed_lanes(&self) -> BTreeSet<usize> {
        let Some(doc) = &self.doc else {
            return BTreeSet::new();
        };
        let audio = doc.linked((0..doc.tracks.len()).filter(|&i| self.arm.has(i)));
        &audio | self.arm.keys()
    }
    /// Whether Play starts a pass to punch into.
    pub(super) fn punches(&self) -> bool {
        match self.tape.mode {
            Mode::Quick => self.arm.any()[0] || !self.arm.keys().is_empty(),
            Mode::Track => !self.arm.punchable().is_empty() || !self.arm.keys().is_empty(),
            _ => false,
        }
    }
    /// Whether this begins a take when nothing runs, or changes how one would.
    pub(super) fn records(&self, a: &Action) -> bool {
        let idle = self.playback.is_none() || self.paused;
        match a {
            Action::Record | Action::Wait => true,
            Action::Play => idle && (self.tape.ready || self.punches()),
            _ => false,
        }
    }
    /// Tells why nothing was recorded while a dialog holds the session, where
    /// buttons and keys are otherwise ignored. Returns whether it is refused.
    pub(super) fn refuse_take(&mut self, a: &Action) -> bool {
        let runs = self.recording.is_some() || self.tape.live.is_some();
        let refused = !runs && self.dialog_open() && self.records(a);
        if refused {
            self.status = format!("Error · {DIALOG}");
        }
        refused
    }
    /// Plays from the cursor and records in the background, for punches.
    pub(super) fn begin_punches(&mut self) -> Result<()> {
        self.begin(self.tape.ready)
    }
    /// Record now, at the selection or from the cursor on.
    pub(super) fn record(&mut self) -> Result<()> {
        self.begin(true)
    }
    fn begin(&mut self, at_once: bool) -> Result<()> {
        match self.tape.wait.on {
            true => self.begin_wait(at_once),
            false => self.begin_recording(at_once, None),
        }
    }
    /// What was played from `first` on began it.
    pub(super) fn begin_recording(&mut self, at_once: bool, first: Option<Instant>) -> Result<()> {
        self.tape.wait.first = first;
        self.take(at_once)?;
        // Until then another try still records.
        self.tape.ready = false;
        Ok(())
    }
    /// What Loop Playback goes over again and again. It does so for keyboards,
    /// but not for audio.
    fn goes_round(&self) -> Option<Range<u64>> {
        let keys = self.arm.keys();
        let alone = !keys.is_empty() && self.armed_lanes().is_subset(keys);
        let round = alone && self.tape.mode == Mode::Normal;
        self.cycle.active().filter(|_| round)
    }
    /// Where a take begins now, the range it covers if one is selected, and
    /// whether it goes over that again and again.
    pub(super) fn place(&self) -> Place {
        if self.sync.takes {
            // From where the code is, whatever is selected.
            let range = self.sync.range.clone();
            return (self.cursor, range, false);
        }
        let range = self.timeline_range();
        let range = range.filter(|_| !self.tape.mode.punches());
        let round = self.goes_round();
        let looped = self.tape.mode == Mode::Loop || round.is_some();
        let range = range.or(round);
        (
            range.as_ref().map_or(self.cursor, |r| r.start),
            range,
            looped,
        )
    }
    /// Starts a take. One for punches is recorded into the session `at_once`,
    /// or once the Record button is pressed.
    fn take(&mut self, at_once: bool) -> Result<()> {
        self.or_pause(|s| s.try_take(at_once))
    }
    fn try_take(&mut self, at_once: bool) -> Result<()> {
        // Of this take alone, even if it cannot begin.
        let played = self.tape.wait.first.take();
        if self.recording.is_some() || self.tape.live.is_some() {
            return Err("a recording is already running".into());
        }
        // Every way to a take comes through here.
        if self.dialog_open() {
            return Err(DIALOG.into());
        }
        self.commit_pending_mix();
        let doc = self.doc.clone().ok_or("open a session")?;
        let quick = self.tape.mode.punches();
        let (mut start, range, looped) = self.place();
        let began = start;
        let second = u64::from(doc.sample_rate);
        if self.tape.mode == Mode::Loop && range.as_ref().is_none_or(|r| r.end - r.start < second) {
            return Err("select at least one second to loop record".into());
        }
        let armed = self.armed(&doc)?;
        let guitar = if self.tape.guitar_next {
            if !matches!(self.tape.mode, Mode::Normal | Mode::Loop) || armed.len() != 1 {
                return Err(
                    "arm one audio track in Normal or Loop Record to store guitar settings".into(),
                );
            }
            let track = armed[0].track;
            Some((track, Box::new(doc.recording_guitar(track)?)))
        } else {
            None
        };
        let cycle = looped && self.tape.mode != Mode::Loop;
        let short = |r: &Range<u64>| r.end - r.start < second / 10;
        if cycle && range.as_ref().is_some_and(short) {
            return Err("a loop to record in lasts at least a tenth of a second".into());
        }
        let online = self.sync.takes;
        let [before, after] = if online { [0; 2] } else { self.rolls.active() };
        // The Play Start Marker takes the place of the pre-roll.
        let before = match self.dynamic.on && !online && !quick && self.dynamic.at < start {
            true => start - self.dynamic.at,
            false => before,
        };
        // Whoever has begun to play is not kept waiting.
        let waited = played.is_some();
        let before = if waited { 0 } else { before.min(start) };
        let length = range.as_ref().map(|r| r.end - r.start);
        // The new take is heard in place of what the tracks hold there.
        let tracks = armed.iter().map(|a| a.track).collect::<BTreeSet<_>>();
        // Nothing follows what goes on until it is stopped.
        let after = after * u64::from(length.is_some() && !looped);
        if quick && !at_once {
            start -= before;
        }
        let rolled = !quick && (before > 0 || after > 0);
        let first = start - before * u64::from(rolled);
        self.click.records = true;
        let counted = self.count_in(&doc, first);
        let count = counted.frames;
        // The files hold what comes before the first pass too.
        let ahead = count.saturating_add(before);
        let end = length.map_or(u64::MAX, |n| start.saturating_add(n));
        let until = if after > 0 { end } else { u64::MAX };
        let mut rest = match quick {
            // They play until they are punched.
            true => doc.clone(),
            false if rolled => around(&doc, &tracks, start..until)?,
            false => backing(&doc, &tracks)?,
        };
        let how = self.inputs.take.how(self.tape.mode == Mode::Loop);
        if !quick && how == Overdub::Replace {
            let end = if length.is_some() { end } else { rest.end()? };
            keylive::silence(&mut rest, self.arm.keys(), start..end.max(start))?;
        }
        // The loop may reach past the last clip, and so may the click and timecode.
        let clicks = !click::clicking(&doc).is_empty() || self.sync.coded_output().is_some();
        let least = rest.minimum_frames;
        let own = rest.heard_end(self.pool.midi_offset)?;
        if looped || clicks {
            let most = record::riff_limit(multitrack::widest(&armed));
            let far = length.map_or(start.saturating_add(most), |_| end.saturating_add(after));
            rest.minimum_frames = Some(least.unwrap_or(0).max(far));
        }
        self.quiet_auditions();
        self.make_way();
        self.come_back(true);
        let mut player = match self.player(&rest) {
            // More beats than can be counted still leave a take.
            Err(_) if clicks && !looped => {
                rest.minimum_frames = least;
                self.player(&rest)?
            }
            player => player?,
        };
        player.set_loop(range.filter(|_| looped))?;
        // Equipment plays what the take is heard with.
        let backing = rest.spoken()?;
        let records = Arc::new(brotools_engine::TakeSpan::default());
        player.record(&records);
        if rolled && !looped && length.is_some() {
            player.end_at(end.saturating_add(after));
        }
        if clicks && !looped {
            // Nothing else goes on for that.
            player.rest_at(own);
        }
        // Whether the devices share a clock shows later, so none is assumed.
        let delay = player.latency() as u64;
        let spare = |total| overdub::spare(doc.sample_rate, delay, true, total, [ahead, 0]);
        let passes = length.map(|frames| match looped {
            true => Passes::endless(frames, multitrack::widest(&armed), spare),
            false => Passes { frames, count: 1 },
        });
        // What is recorded into the session from the first frame on.
        let open = match quick {
            true => &tracks & &self.armed_lanes(),
            false => tracks.clone(),
        };
        let open = if at_once || !quick {
            open
        } else {
            BTreeSet::new()
        };
        // A pass can begin with Record down and no track that is armed.
        if !quick || at_once && !(open.is_empty() && self.arm.keys().is_empty()) {
            records.begin(start);
        }
        if !quick {
            records.end(end);
        }
        if quick {
            // Before the first block, as `mix` leaves them later.
            for &i in &open {
                player.mixer().mute(i);
            }
        }
        let cue = rolled.then(|| {
            let own = |i| tracks.contains(&i) && !self.arm.only().contains(&i);
            let gate = |i| AtomicBool::new(own(i));
            (0..doc.tracks.len()).map(gate).collect::<stage::Gates>()
        });
        let around = multitrack::Around {
            count: counted,
            rolls: if rolled { [before, after] } else { [0; 2] },
            cue: cue.clone(),
        };
        let (take, playback) = if armed.is_empty() {
            self.start_keys(player, (start, length, looped), around)?
        } else {
            let (take, playback) = self.start_take(&armed, player, start, passes, &open, around)?;
            take.reserve(self.history.reserved(&self.path, &doc));
            take.clock(doc.timecode);
            (Reel::Audio(take), playback)
        };
        let plan = Plan {
            clock: playback.clock().ok_or("the take has no clock")?,
            start,
            length,
            looped,
        };
        // Nothing can fail from here on, so the end of the take lets go of it.
        if !waited {
            self.inputs.take.begin();
        }
        let release = self.inputs.take.release;
        let mut keys = match at_once || !quick {
            true => KeyLanes::new(plan, self.arm.keys(), how, release),
            false => KeyLanes::new(plan, &BTreeSet::new(), how, release),
        };
        keys.first = played;
        let lanes = armed.iter().map(|a| Lane {
            track: a.track,
            stereo: matches!(a.inputs, Inputs::Stereo(..)),
            loud: vec![],
            punches: Punches {
                open: (quick && open.contains(&a.track)).then_some(Mark {
                    at: start,
                    taken: 0,
                }),
                ..Default::default()
            },
        });
        self.tape.guitar_next = false;
        self.tape.live = Some(Live {
            guitar,
            take: Some(take),
            ctrl: playback.ctrl.clone(),
            thru: self.inputs.thru.clone(),
            mouth: self.midi_out.mouth.clone(),
            lanes: lanes.collect(),
            keys,
            records,
            loop_record: self.tape.mode == Mode::Loop,
            start,
            until,
            cue,
            at: first,
            early: first < start || count > 0,
            begun: false,
            counting: count > 0,
            taken: 0,
            rate: doc.sample_rate,
            end: self.end,
            stopping: None,
            cancelled: false,
            called_off: false,
            home: false,
            button: quick.then_some(at_once),
            by_track: self.tape.mode == Mode::Track,
            woven: Default::default(),
            rendered: Default::default(),
            trouble: String::new(),
            pass: 1,
            written: None,
        });
        let stamp = playback.stamp;
        self.midi_out.take_up(backing);
        self.playback = Some(playback);
        self.paused = false;
        self.aside = false;
        // It can be over before the next frame.
        self.scrolling.watch(true);
        self.prepared = self.setup();
        self.prepared.4 = stamp;
        self.cursor = first;
        self.began = Some(began);
        self.playback_warning.clear();
        self.transport_status = self.tape.live.as_ref().map_or("", Live::told).into();
        self.mix();
        Ok(())
    }
    /// The armed tracks with a new file for each, beside the session.
    pub(super) fn armed(&self, doc: &Session) -> Result<Vec<Armed>> {
        let tracks = match self.tape.mode {
            Mode::Track => doc.linked(self.arm.punchable()),
            _ => &self.armed_lanes() - self.arm.keys(),
        };
        if tracks.is_empty() && self.arm.keys().is_empty() {
            return Err("record-enable a track first".into());
        }
        if let Some(&i) = tracks.iter().find(|&&i| !arm::able(doc, i)) {
            let name = &doc.tracks[i].name;
            let mut sides = doc.linked([i]).into_iter();
            let why = match sides.any(|n| doc.tracks[n].frozen.is_some()) {
                true => "frozen",
                false => "inactive",
            };
            return Err(format!("{name} is {why} and cannot be recorded").into());
        }
        let folder = self
            .path
            .parent()
            .unwrap_or(Path::new(""))
            .join("Audio Files");
        let reserved = self.history.reserved(&self.path, doc);
        let barred = |whole: &Path, path: &Path| {
            let name = path.file_name();
            name.is_some_and(|name| reserved.contains(&whole.join(name)))
        };
        let mut out = Vec::<Armed>::new();
        for i in tracks {
            let track = &doc.tracks[i];
            let input = track
                .input
                .ok_or(format!("choose an input for {}", track.name))?;
            let name = plain(&track.name);
            std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
            let whole = folder.canonicalize().ok();
            let sides: &[&str] = match input.stereo && doc.split_stereo {
                true => &[".L", ".R"],
                false => &[""],
            };
            let ending = doc.container.ending();
            let mut names = (1..100_000).map(|n| {
                let one = |side: &&str| folder.join(format!("{name}_{n:02}{side}.{ending}"));
                sides.iter().map(one).collect::<Vec<_>>()
            });
            let free = |path: &PathBuf| {
                !path.exists()
                    && out
                        .iter()
                        .all(|a| a.path != *path && a.right.as_ref() != Some(path))
                    && self.history.verify_take_path(&self.path, doc, path).is_ok()
                    && !whole.as_ref().is_some_and(|w| barred(w, path))
            };
            let names = names.find(|all| all.iter().all(free));
            let mut names = names.ok_or("no take name left")?.into_iter();
            out.push(Armed {
                track: i,
                inputs: audio_io::Pick {
                    first: input.first,
                    stereo: input.stereo,
                }
                .into(),
                depth: doc.bit_depth,
                path: names.next().ok_or("no take name left")?,
                right: names.next(),
            });
        }
        Ok(out)
    }
    /// Whether an editor holds a copy of something in the session.
    fn drafting(&self) -> bool {
        self.routes.is_some()
            || self.locations.is_some()
            || self.tempo.is_some()
            || self.gain_editor.is_some()
            || self.suites.busy()
            || self.synth.is_some()
            || self.inspector.is_some()
            || self.editing.dialog.is_some()
    }
    /// The keys that end a take work ahead of any dialog.
    pub(super) fn stop_keys(&mut self, ctx: &egui::Context) {
        let sync = &mut self.sync;
        let Some(live) = &mut self.tape.live else {
            let machine = sync.machine().is_some();
            if (machine || self.waiting()) && ctx.input_mut(cancel_key) {
                if machine {
                    self.sync.leave_machine();
                }
                self.give_up_wait();
            }
            if self.dialog_open() && ctx.input_mut(record_key) {
                self.refuse_take(&Action::Record);
            }
            if self.asked() {
                keypad::claim_beside_dialog(ctx);
            }
            return;
        };
        let typing = ctx.wants_keyboard_input();
        if ctx.input_mut(cancel_key) {
            if sync.machine().is_some() {
                sync.leave_machine();
            }
            sync.hand();
            live.cancel();
        } else if ctx.input_mut(record_key) {
            sync.hand();
            if let Err(e) = self.press_live() {
                self.status = format!("Error · {e}");
            }
        } else if !typing && ctx.input_mut(play_key) {
            self.stop_take();
        }
        if self.asked() {
            keypad::claim_beside_dialog(ctx);
        }
    }
    /// Ends the running take, by way of the machine if the transport drives that.
    pub(super) fn stop_take(&mut self) {
        if self.drives_machine(&Action::Stop) {
            return;
        }
        self.sync.hand();
        if let Some(live) = &mut self.tape.live {
            live.stop();
        }
    }
    /// Follows the running take and places it once its files are written.
    pub(super) fn poll_live(&mut self, ctx: &egui::Context) {
        if self.tape.live.is_some() && self.drafting() {
            // Its copy would lack the take, and undo it when applied.
            (self.routes, self.locations, self.tempo) = (None, None, None);
            self.gain_editor = None;
            (self.synth, self.inspector) = (None, None);
            self.editing.dialog = None;
            self.status = format!("Error · {BUSY}");
        }
        let Some(live) = &mut self.tape.live else {
            return;
        };
        ctx.request_repaint_after(Duration::from_millis(16));
        let last = live.told();
        live.follow();
        if live.stopping.is_none() && live.told() != last {
            self.transport_status = live.told().into();
        }
        self.cursor = live.at;
        #[cfg(test)]
        if let Some(meddle) = crate::LOOKED.take() {
            meddle();
        }
        if self.cursor >= self.end {
            // Room ahead of the take, so that the picture rarely changes scale.
            self.end = self.cursor + 30 * u64::from(live.rate);
        }
        let overdue = |s: Instant| s.elapsed() > Duration::from_secs(1);
        let over = live
            .take
            .as_ref()
            .is_some_and(|t| t.over() || live.stopping.is_some_and(overdue));
        if over {
            // More may have come in since.
            live.follow();
            if live.button.is_some() {
                // A pass ends where playback does, whatever its input did.
                live.at = live.ctrl.reached();
            }
            self.cursor = live.at;
        }
        let unused = live.unused();
        // A pass that was never punched leaves nothing.
        live.cancelled |= over && unused && live.button.is_some();
        let over = over || live.cancelled;
        if over && let Some(take) = live.take.take() {
            live.stop();
            if live.cancelled && unused && take.broke() {
                live.trouble = take.trouble();
            }
            // Of any other take the last block may still bring the first
            // audio, so that is only known when its files are finished.
            if let Reel::Audio(take) = &take {
                take.lapse();
            }
            self.transport_status = "Finishing the take".into();
            let project = self.path.clone();
            let cancelled = live.cancelled;
            // Tracks that were never punched leave no file either.
            let idle = live.lanes.iter().filter(|l| !l.punches.any());
            let idle = idle.filter(|_| live.button.is_some()).map(|l| l.track);
            let idle = idle.collect::<BTreeSet<_>>();
            let doc = self.doc.as_ref();
            let doc = doc.filter(|_| self.tape.mode == Mode::Destructive);
            let old = doc.map_or_else(Default::default, |d| {
                let tracks = live.lanes.iter().map(|l| l.track).collect();
                overwrite::under(d, &tracks, live.start)
            });
            let reserved =
                doc.map_or_else(Default::default, |d| self.history.reserved(&self.path, d));
            let early = (take.empty() || cancelled).then(|| take.trouble());
            let clock = self.playback.as_ref().and_then(|p| p.clock());
            let late = clock.is_some_and(|c| c.before() < 0);
            let retire = doc.is_some() && self.tape.retire_destructive;
            let stretch = doc
                .filter(|_| {
                    !cancelled
                        && old.values().any(|clip| {
                            clip.props
                                .warp
                                .as_ref()
                                .is_some_and(|warp| warp.live.is_some())
                        })
                })
                .cloned();
            let rendered = doc
                .filter(|d| {
                    self.tape.follow_destructive
                        && !cancelled
                        && !old.is_empty()
                        && d.tracks
                            .iter()
                            .flat_map(|t| &t.clips)
                            .chain(&d.loose)
                            .any(|c| c.props.warp.as_ref().is_some_and(|w| w.live.is_none()))
                })
                .cloned();
            live.written = Some(thread::spawn(move || {
                let Reel::Audio(take) = take else {
                    return (
                        (vec![], vec![]),
                        early.filter(|_| !cancelled),
                        Default::default(),
                        Default::default(),
                    );
                };
                if cancelled {
                    let left = take.cancel().into_iter().map(|e| (0, e));
                    return (
                        (vec![], left.collect()),
                        None,
                        Default::default(),
                        Default::default(),
                    );
                }
                let done = take.finish_captures(&idle, retire);
                let place = |take: TrackTake| {
                    let clips = clips(&take, &project).map_err(|e| e.to_string());
                    (take, clips)
                };
                let takes = done.takes.into_iter().map(place).collect::<Vec<_>>();
                let mut prints = stretch.map(|doc| overwrite::Prints::new(doc, &old));
                let weave = |(take, clips): &Placed| {
                    let old = old.get(&take.track)?;
                    let new = clips.as_ref().ok()?.first()?;
                    if late && take.lead < 0 {
                        let why = "the take began too late, so the old file stays as it was";
                        return Some((take.track, (old.clone(), Err(why.into()))));
                    }
                    let mut one =
                        overwrite::weave(prints.as_mut(), old, new, take, &project, &reserved);
                    if let Ok((joined, made)) = &mut one
                        && new.offset == 0
                        && new.frames == take.kept
                        && clips.as_ref().is_ok_and(|c| c.len() == 1)
                        && let Some(files) = done.originals.get(&take.track)
                        && files.len() == new.files().count()
                        && made.files.len() == joined.files().count()
                        && made
                            .files
                            .iter()
                            .chain(files)
                            .zip(joined.files().chain(new.files()))
                            .all(|(file, (_, expected))| {
                                expected.is_some_and(|hash| {
                                    brotools_engine::file_sha256(file)
                                        .is_ok_and(|actual| actual == hash)
                                })
                            })
                    {
                        made.originals.clone_from(files);
                    }
                    Some((take.track, (old.clone(), one.map_err(|e| e.to_string()))))
                };
                let woven = takes.iter().filter_map(weave).collect();
                let rendered = rendered
                    .filter(|_| done.lapsed.is_none())
                    .map(|doc| {
                        let recording = takes.iter().map(|(take, _)| take.track).collect();
                        overwrite::Rendered::prepare(doc, &woven, &recording, &project, &reserved)
                    })
                    .unwrap_or_default();
                ((takes, done.errors), done.lapsed, woven, rendered)
            }));
        }
        if live.written.as_ref().is_some_and(|w| w.is_finished()) {
            let mut live = self.tape.live.take();
            if let Some(p) = &mut self.playback {
                p.let_go = true;
            }
            let written = live.as_mut().and_then(|l| l.written.take());
            let mut written = written.map(|w| w.join());
            if let Some((live, Ok(done))) = live.as_mut().zip(written.as_mut()) {
                live.woven = std::mem::take(&mut done.2);
                live.rendered = std::mem::take(&mut done.3);
            }
            // It may have ended before its start even with a punch asked for.
            let mut lapsed = false;
            if let Some((live, Ok((_, why, _, _)))) = live.as_mut().zip(written.as_ref())
                && !live.cancelled
            {
                lapsed = why.is_some();
                // What the window saw last may be older than the last block.
                (live.cancelled, live.early) = (lapsed, lapsed);
                live.trouble = why.clone().unwrap_or_default();
            }
            let home = live.as_ref().is_some_and(|l| l.home);
            let cancelled = live
                .as_ref()
                .and_then(|l| l.cancelled.then_some(self.began.unwrap_or(l.start)));
            let unused = lapsed || live.as_ref().is_some_and(Live::unused);
            let ended = live.as_ref().map(|l| l.trouble.clone());
            let early = unused && live.as_ref().is_some_and(|l| l.button.is_none());
            let early = early || lapsed;
            // Also if nothing was punched in yet, but not after a mere Stop.
            let off = early || live.as_ref().is_some_and(|l| l.called_off);
            let back = cancelled.filter(|_| off && self.preferences.follows);
            let cancelled = cancelled.filter(|_| !unused);
            // The output may not have heard yet that a pass is over.
            let pass = live
                .as_ref()
                .filter(|l| l.button.is_some() && back.is_none());
            let pass = pass.filter(|_| self.preferences.follows);
            let pass = pass.map(|l| l.ctrl.clone());
            let punches = live.as_ref().filter(|l| l.button.is_some());
            let punches = punches.map(|l| {
                let lanes = l.lanes.iter();
                lanes.map(|l| (l.track, l.punches.taken())).collect()
            });
            let mut said = Ok(String::new());
            if let Some((live, written)) = live.zip(written) {
                self.end = live.end;
                if let Some(ctrl) = &pass {
                    // The marker goes there too once the take is placed.
                    self.cursor = ctrl.reached().min(self.end);
                }
                said = match written.map(|w| w.0) {
                    Ok((_, left)) if cancelled.is_some() => match left.is_empty() {
                        true => Ok("Recording canceled".to_owned()),
                        false => {
                            let left = left.into_iter().map(|e| e.1).collect::<Vec<_>>();
                            Err(format!("recording canceled · {}", left.join(" · ")))
                        }
                    },
                    Ok((_, left)) if unused => {
                        let left = left.into_iter().map(|e| e.1);
                        let ended = ended.filter(|e| !e.is_empty());
                        let all = ended.into_iter().chain(left).collect::<Vec<_>>();
                        match all.is_empty() {
                            true if early => Ok("Stopped before the take began".into()),
                            true => Ok("Stopped · nothing was punched in".into()),
                            false => Err(all.join(" · ")),
                        }
                    }
                    Ok(written) => self.place_live(written, punches, Some(&live)),
                    Err(_) => {
                        Err("the take could not be finished. Its audio is in Audio Files".into())
                    }
                };
                self.status = match &said {
                    Ok(said) => said.clone(),
                    Err(e) => format!("Error · {e}"),
                };
            }
            // Whatever became of it, nothing more is kept of what is played.
            self.inputs.take.give_up();
            let marker = self.dynamic.at;
            self.end_playback("Stopped");
            self.ears.renew();
            self.cursor = back.unwrap_or(self.cursor).min(self.end);
            if back.is_some() {
                // The marker stays where it was, as the insertion does.
                self.dynamic.at = marker.min(self.end);
            }
            self.landing = pass.map(|ctrl| (ctrl, self.cursor));
            if home {
                self.go_to_zero();
            }
            self.settle_point();
            self.end_script_take(said);
        }
    }
    /// Says what became of the take. No audio is given up here.
    fn place_live(
        &mut self,
        (takes, errors): Written,
        punches: Option<Cuts>,
        live: Option<&Live>,
    ) -> std::result::Result<String, String> {
        let mut trouble = errors.into_iter().map(|e| e.1).collect::<Vec<_>>();
        // Where the tracks went that were there, once the audio is placed.
        let mut placed_at = None;
        // Told of every take, wherever it ends up.
        let mut notes = Vec::from_iter(cut_short(self.doc.as_ref(), takes.iter().map(|t| &t.0)));
        notes.extend(takes.iter().map(|t| t.0.notices.clone()));
        let mut kept = Vec::new();
        let mut new = Vec::new();
        let mut lost = Vec::new();
        for (take, clips) in takes {
            match clips {
                Ok(clips) => {
                    new.push((take.track, clips));
                    kept.push(take);
                }
                Err(e) => {
                    trouble.push(e);
                    lost.push(take);
                }
            }
        }
        if let Some(before) = self.doc.clone() {
            let whole = whole(&before, &new);
            if whole.contains(&false) {
                trouble.push("a stereo pair came back without its other side".into());
            }
            let mut stays = whole.iter();
            new.retain(|_| stays.next() == Some(&true));
            let mut stays = whole.iter();
            lost.extend(kept.extract_if(.., |_| stays.next() == Some(&false)));
            if !new.is_empty() {
                self.commit_pending_mix();
                let mut next = before.clone();
                let whole = kept.first().and_then(|t| t.passes).map_or(0, |p| p.frames);
                let files = new.iter();
                let files = files.filter_map(|(t, c)| Some((*t, c.first()?.clone())));
                let files = files.collect::<Vec<_>>();
                let mut earlier = match &punches {
                    Some(punches) => {
                        for (track, missed) in cut(&mut new, &kept, punches) {
                            // Both sides of a pair miss the same ones.
                            if before.linked([track]).first() == Some(&track) {
                                let name = &before.tracks[track].name;
                                let missed = missed.iter().map(usize::to_string);
                                let missed = missed.collect::<Vec<_>>().join(", ");
                                trouble.push(format!("{name}: no audio in punch {missed}"));
                            }
                        }
                        // What cannot be placed at all is kept beside the session.
                        let empty =
                            |t: &TrackTake| new.iter().any(|(i, c)| *i == t.track && c.is_empty());
                        lost.extend(kept.extract_if(.., |t| empty(t)));
                        new.retain(|(_, clips)| !clips.is_empty());
                        vec![]
                    }
                    None => split(&mut new, whole),
                };
                for (track, clips) in new.iter_mut().chain(earlier.iter_mut().flatten()) {
                    next.identify_take(*track, clips);
                    if let Some((source, settings)) = live.and_then(|l| l.guitar.as_ref())
                        && source == track
                    {
                        for clip in clips {
                            clip.props.amp = settings.amp.clone();
                            clip.props.pedals = settings.pedals.clone();
                        }
                    }
                }
                let length =
                    u64::from(before.sample_rate) * u64::from(self.preferences.usual.punch) / 1000;
                // What goes into an old recording is no clip of its own.
                let mut inside = BTreeSet::new();
                for &(track, _) in &new {
                    let group = before.linked([track]);
                    let Some(woven) = live.map(|l| &l.woven).filter(|w| w.contains_key(&track))
                    else {
                        continue;
                    };
                    if group.first() != Some(&track) {
                        continue;
                    }
                    match overwrite::put(&mut next, &group, woven, &new) {
                        Ok(()) => inside.extend(group),
                        Err(e) => {
                            let name = &before.tracks[track].name;
                            notes.push(format!("{name}: the take is a clip of its own, {e}"));
                        }
                    }
                }
                let mut rendered = None;
                if self.tape.follow_destructive
                    && !inside.is_empty()
                    && let Some(live) = live
                {
                    overwrite::follow(&mut next, &inside, &live.woven);
                    match live.rendered.stage(&mut next, &inside) {
                        Ok(true) => rendered = Some(&live.rendered),
                        Ok(false) => {}
                        Err(e) => notes.push(e.to_string()),
                    }
                }
                let single = new.iter().filter(|(t, _)| !inside.contains(t));
                let single = single.cloned().collect::<Vec<_>>();
                let placed = lay(&mut next, &single)
                    .map(|()| {
                        if punches.is_some() && length > 0 {
                            soften(&mut next, &new, &files, length);
                        }
                    })
                    .and_then(|()| next.add_takes(&earlier))
                    .and_then(|()| self.keep_take(next));
                match placed {
                    Ok(()) if new.is_empty() => {}
                    Ok(()) => {
                        if let Some(batch) = rendered {
                            batch.keep();
                        }
                        let now = self.doc.as_ref();
                        placed_at = now.map(|doc| solo::Solo::places(&before, doc));
                        self.history.record(before);
                        for (track, (_, clip)) in live.iter().flat_map(|l| &l.woven) {
                            if let Ok((_, made)) = clip {
                                made.used.set(inside.contains(track));
                                if made.used.get() && !made.originals.is_empty() {
                                    let left = made.retire();
                                    if !left.is_empty() {
                                        notes.push(left);
                                    }
                                }
                            }
                        }
                    }
                    Err(e) => {
                        trouble.push(e.to_string());
                        lost.append(&mut kept);
                    }
                }
            }
        }
        trouble.extend(lost.iter().map(|take| match take.recover() {
            Ok(path) => format!("Open {}", path.display()),
            Err(e) => {
                let at = take.placements(u64::MAX).first().copied();
                let at = at.map_or(String::new(), |at| {
                    let (from, to) = (at.offset, at.start);
                    format!(
                        ". Its frame {from} belongs at frame {to}, {}",
                        clock(to, take.rate)
                    )
                });
                let paths = std::iter::once(&take.path).chain(&take.right);
                let paths = paths.map(|p| p.display().to_string()).collect::<Vec<_>>();
                format!("{e}. Audio kept at {}{at}", paths.join(" and "))
            }
        }));
        let keys = live.map(|l| self.place_keys(&l.keys, l.loop_record, placed_at));
        let (played, [more, lost]) = keys.unwrap_or_default();
        notes.extend(more);
        trouble.extend(lost);
        notes.retain(|n| !n.is_empty());
        notes.dedup();
        let count = kept.len() + played;
        let what = format!(
            "Recorded {count} track{}",
            if count == 1 { "" } else { "s" }
        );
        let lines = [notes.join(" · "), trouble.join(" · ")];
        let lines = lines.iter().filter(|l| !l.is_empty());
        let told = lines.fold(what, |all, line| format!("{all} · {line}"));
        match trouble.is_empty() {
            true => Ok(told),
            false => Err(told),
        }
    }
}

#[cfg(test)]
#[path = "live_tests.rs"]
mod tests;
