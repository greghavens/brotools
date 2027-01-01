//! Clips of notes. The notes of a track stay on its one sheet, which plays and which
//! every edit of notes works on. A clip is a window over it. It keeps what it had
//! outside that window, so it can be drawn out again. `settle_note_clips` brings the
//! two together after an edit: the sheet rules if it changed, and else the clips.
//!
//! On the sheet the first release of a key ends its first note. A clip holds each note
//! with its own release, so that no other notes around it can ever change that.
use super::*;
use clips::Layers;
use midi::{Event, Score};
use phrases::{Held, Sheet};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    hash::{DefaultHasher, Hash, Hasher},
    ops::Range,
};

/// A whole note, or something else that plays.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
struct Item {
    /// It goes by this, wherever its release is.
    event: Event,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    release: Option<Event>,
    /// Where both stood on the sheet they were read from, among others at their ticks.
    #[serde(default)]
    order: [usize; 2],
}
impl Item {
    fn is(&self, other: &Self) -> bool {
        (&self.event, &self.release) == (&other.event, &other.release)
    }
    /// The same at other ticks.
    fn moved(&self, by: i128) -> Result<Self> {
        let mut out = self.clone();
        for e in std::iter::once(&mut out.event).chain(&mut out.release) {
            let tick = i128::from(e.tick) + by;
            e.tick = u64::try_from(tick).map_err(|_| "notes ahead of the first bar")?;
        }
        Ok(out)
    }
    fn valid(&self) -> bool {
        let ends = |off: &Event| {
            let key = |e: &Event| (e.status & 15, e.data.first().copied());
            let ends = off.meta.is_none() && matches!(off.status >> 4, 8 | 9) && off.valid();
            ends && !off.on() && key(off) == key(&self.event) && self.event.tick <= off.tick
        };
        let plays = self.event.meta.is_none() && self.event.valid();
        plays
            && self
                .release
                .as_ref()
                .is_none_or(|off| self.event.on() && ends(off))
    }
}
/// What a clip of notes holds. Its own ticks count from where it was made.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NoteClip {
    /// Where the window begins on the timeline, and how long it is.
    tick: u64,
    ticks: u64,
    /// Where it begins in what the clip holds, which can be ahead of all that.
    skip: i64,
    items: Arc<Vec<Item>>,
    /// Start, offset and length of the clip when these ticks were worked out.
    seen: (u64, u64, u64),
    /// What all parts of one clip share, whatever becomes of their notes.
    #[serde(default, skip_serializing_if = "is_zero")]
    made: u64,
    /// Where time that was cut or put in leaves the groups of the clip.
    #[serde(skip)]
    groups: Option<Vec<[Spot; 4]>>,
}
/// A tick, and how many frames from there.
type Spot = (u64, i128);
fn spot(score: &Score, at: i128) -> Result<Spot> {
    let tick = score.tick_at_frame(u64::try_from(at).unwrap_or(0))?;
    Ok((tick, at - i128::from(score.frame_at_tick(tick)?)))
}
fn frame(score: &Score, (tick, by): Spot) -> Result<i128> {
    Ok(i128::from(score.frame_at_tick(tick)?) + by)
}
/// The same for all corners of groups.
fn each<A: Copy, B: Copy + Default>(
    all: &[[A; 4]],
    to: impl Fn(usize, A) -> Result<B>,
) -> Result<Vec<[B; 4]>> {
    let mut out = vec![[B::default(); 4]; all.len()];
    for (new, old) in out.iter_mut().zip(all) {
        for (n, (new, old)) in new.iter_mut().zip(old).enumerate() {
            *new = to(n, *old)?;
        }
    }
    Ok(out)
}
/// The first of the clips that one edit moved equally far: where it is now, and the tick
/// that it came from.
type Moved = BTreeMap<i128, (u64, i128)>;
fn is_zero(n: &u64) -> bool {
    *n == 0
}
impl NoteClip {
    /// The tick of a place in the clip, where the clip was before.
    fn edge(&self, score: &Score, at: u64) -> Result<i128> {
        let (start, offset, frames) = self.seen;
        let by = i128::from(at) - i128::from(offset);
        if by == 0 {
            return Ok(self.tick.into());
        }
        if by == i128::from(frames) {
            return Ok((self.tick + self.ticks).into());
        }
        let place = u64::try_from(i128::from(start) + by).unwrap_or(0);
        Ok(score.tick_at_frame(place)?.into())
    }
    /// From its own ticks to those of the timeline.
    fn shift(&self) -> i128 {
        i128::from(self.tick) - i128::from(self.skip)
    }
    fn on_timeline(&self, item: &Item) -> i128 {
        i128::from(item.event.tick) + self.shift()
    }
    fn holds_the_same(&self, other: &Self) -> bool {
        let (a, b) = (&self.items, &other.items);
        Arc::ptr_eq(a, b) || a.len() == b.len() && a.iter().zip(&**b).all(|(a, b)| a.is(b))
    }
    /// Tells it from clips with other notes, also where those do not show.
    pub(super) fn identity(&self) -> u64 {
        let mut all = DefaultHasher::new();
        for item in &*self.items {
            for e in std::iter::once(&item.event).chain(&item.release) {
                (e.tick, e.status, &e.data).hash(&mut all);
            }
        }
        all.finish()
    }
    /// It can be read. Nobody checks the notes that do not show anywhere else.
    pub(super) fn valid(&self) -> bool {
        let ends = i64::try_from(self.ticks).ok();
        let ends = ends.and_then(|n| self.skip.checked_add(n));
        let ends = ends.is_some() && self.tick.checked_add(self.ticks).is_some();
        ends && self.items.iter().all(Item::valid)
    }
}
/// A range with MIDI clips in it, in ticks and in frames at the tempo there.
#[derive(Clone, Copy, Debug)]
pub struct NoteRange {
    frames: u64,
    all: (u64, u64),
    ahead: (u64, u64),
}
/// What plays on a track, each note with its release.
fn read(score: &Score, doc: &Session, t: usize) -> Vec<Item> {
    let events = doc.tracks[t].midi.as_ref().map_or(&[][..], |m| &m.events);
    let pairs = score.notes[t].iter().filter_map(|n| Some((n.on, n.off?)));
    let pairs = pairs.collect::<BTreeMap<_, _>>();
    let ends = pairs.values().copied().collect::<BTreeSet<_>>();
    let own = events.iter().enumerate();
    let own = own.filter(|(i, e)| e.meta.is_none() && !ends.contains(i));
    let item = |(i, e): (usize, &Event)| {
        let off = pairs.get(&i).copied();
        Item {
            event: e.clone(),
            release: off.map(|off| events[off].clone()),
            order: [i, off.unwrap_or(i)],
        }
    };
    own.map(item).collect()
}
/// An item as it goes to the sheet, with its clip and its place in there.
struct Shown {
    from: (usize, usize),
    item: Item,
}
/// What these clips show, in time. A note that would outlast the next one of its key is
/// cut there, as a sheet cannot say that. Its clip keeps it whole.
/// Playback leaves out what is muted, which then cuts nothing either.
fn project(score: &Score, clips: &[Clip], plays: bool) -> Result<Vec<Shown>> {
    let mut out = Vec::new();
    let parts = heard_ticks(score, clips)?.into_iter();
    for (c, part) in parts.filter(|p| !plays || !clips[p.0].muted) {
        let Some(notes) = &clips[c].props.notes else {
            continue;
        };
        let part = i128::from(part.start)..i128::from(part.end);
        for (n, item) in notes.items.iter().enumerate() {
            if part.contains(&notes.on_timeline(item)) {
                let item = item.moved(notes.shift())?;
                out.push(Shown { from: (c, n), item });
            }
        }
    }
    let mut keys = BTreeMap::<_, Vec<(u64, u64, usize)>>::new();
    for (i, Item { event, release, .. }) in out.iter().map(|s| &s.item).enumerate() {
        if let Some(off) = release {
            let key = (event.status & 15, event.data[0]);
            let all = keys.entry(key).or_default();
            all.push((event.tick, off.tick, i));
        }
    }
    for all in keys.values_mut() {
        all.sort_unstable();
        for i in 0..all.len() {
            let (from, to, n) = all[i];
            let later = all[i + 1..].iter().take_while(|l| l.0 < to);
            let cut = later.filter(|l| l.0 > from && l.1 < to).map(|l| l.0).next();
            if let Some((cut, off)) = cut.zip(out[n].item.release.as_mut()) {
                (all[i].1, off.tick) = (cut, cut);
            }
        }
    }
    Ok(out)
}
/// The ticks where each of these clips is heard, from the first to the last.
fn heard_ticks(score: &Score, clips: &[Clip]) -> Result<Vec<(usize, Range<u64>)>> {
    let layers = Layers::new(clips);
    let mut out = Vec::new();
    for (c, clip) in clips.iter().enumerate() {
        let Some(notes) = &clip.props.notes else {
            continue;
        };
        for part in layers.audible(c) {
            let from = match part.start == clip.start {
                true => notes.tick,
                false => score.tick_at_frame(part.start)?,
            };
            let to = match part.end == clip.end() {
                true => notes.tick + notes.ticks,
                false => score.tick_at_frame(part.end)?,
            };
            if from < to {
                out.push((c, from..to));
            }
        }
    }
    out.sort_by_key(|(c, r)| (r.start, *c));
    Ok(out)
}
/// Whether two halves of a cut can be one again. Their notes can have been edited since.
pub(super) fn mends(a: &Clip, b: &Clip) -> bool {
    match (&a.props.notes, &b.props.notes) {
        (None, None) => true,
        (Some(x), Some(y)) => {
            let next = i128::from(x.skip) + i128::from(x.ticks);
            let one = x.made != 0 && x.made == y.made || x.holds_the_same(y);
            a.end() == b.start && next == i128::from(y.skip) && one
        }
        _ => false,
    }
}
/// The first clip gets what the second one has from its own beginning on. That is
/// all it shows, and what it holds behind that.
pub(super) fn join(a: &mut Clip, b: &Clip) {
    if let (Some(x), Some(y)) = (&mut a.props.notes, &b.props.notes)
        && !x.holds_the_same(y)
    {
        let later = |i: &&Item| i128::from(i.event.tick) >= i128::from(y.skip);
        let own = x.items.iter().filter(|i| !later(i));
        x.items = Arc::new(own.chain(y.items.iter().filter(later)).cloned().collect());
    }
}
fn shape(c: &Clip) -> (u64, u64, u64, i32, Option<&NoteClip>) {
    let notes = c.props.notes.as_deref();
    (c.start, c.offset, c.frames, c.props.layer, notes)
}
impl Track {
    /// Its clips of notes take edits, and not the notes themselves.
    pub fn shows_note_clips(&self) -> bool {
        self.midi.is_some() && self.props.note_clips
    }
}
impl Clip {
    pub fn holds_notes(&self) -> bool {
        self.props.notes.is_some()
    }
    /// How many frames a clip of notes could show at most, so there is no end to it.
    pub const OPEN: u64 = 1 << 53;
}

impl Session {
    /// Where the bars around this tick begin.
    fn bar_around(&self, ppq: u16, tick: u64) -> Range<u64> {
        let own = self.tracks.iter().filter_map(|t| t.midi.as_ref());
        let own = own.flat_map(|m| m.events.iter());
        let song = self.song.iter().flat_map(|s| s.events.iter());
        let meters = own
            .chain(song)
            .filter(|e| e.meta == Some(0x58) && e.tick <= tick);
        let last = meters.max_by_key(|e| e.tick);
        let (from, beats, unit) = last.map_or((0, 4, 2), |e| (e.tick, e.data[0], e.data[1]));
        let bar = ((u64::from(ppq) * 4 * u64::from(beats)) >> unit.min(31)).max(1);
        let start = from + (tick - from) / bar * bar;
        start..start + bar
    }
    /// Brings notes and their clips together after an edit. If the notes of a track
    /// changed, its clips take them up where they are now, and new clips from bar to bar
    /// hold what none did. If only the clips changed, their notes go along. A track that
    /// was not edited stays as it is.
    pub fn settle_note_clips(&mut self, before: Option<&Self>) -> Result<()> {
        let stray = |t: &Track| {
            let notes = t.midi.is_some() && !t.routing.frozen;
            t.clips.iter().any(|c| c.holds_notes() != notes)
        };
        if let Some(t) = self.tracks.iter().find(|t| stray(t)) {
            return Err(match t.midi {
                Some(_) => format!("{} takes clips of notes only", t.name),
                None => format!("{} takes no clips of notes", t.name),
            }
            .into());
        }
        let own = |t: &Track| t.frozen.is_none() && t.midi.is_some();
        let meant = |t: &Track| own(t) && (t.props.note_clips || !t.clips.is_empty());
        let had = |t: &Track| before?.tracks.iter().find(|o| o.is(t) && o.midi.is_some());
        let meant = |t: &Track| meant(t) || own(t) && had(t).is_some_and(|o| !o.clips.is_empty());
        if !self.tracks.iter().any(meant) {
            return Ok(());
        }
        let score = Score::compile(self)?;
        let old = before.map(Score::compile).transpose()?;
        let same_clock = old.as_ref().is_some_and(|old| old.same_clock(&score));
        let old = old.filter(|_| !same_clock);
        // Clips that moved together stay as far apart as they were, at any tempo.
        let mut moved = Moved::new();
        for clip in self.tracks.iter().flat_map(|t| &t.clips) {
            if let (Some(notes), by @ 1.. | by @ ..=-1) = (&clip.props.notes, clip.moved()) {
                let here = (clip.start, notes.edge(&score, clip.offset)?);
                let first = moved.entry(by).or_insert(here);
                *first = here.min(*first);
            }
        }
        for t in 0..self.tracks.len() {
            let track = &self.tracks[t];
            if !meant(track) {
                continue;
            }
            let was = had(track);
            let same = |o: &Track| o.clips.iter().map(shape).eq(track.clips.iter().map(shape));
            let placed = was.is_some_and(same);
            let written = was.is_some_and(|o| match (&o.midi, &track.midi) {
                (Some(a), Some(b)) => Arc::ptr_eq(&a.events, &b.events) || a.events == b.events,
                _ => false,
            });
            let shown = was.is_some_and(|o| o.props.note_clips) == track.props.note_clips;
            let told = track.props.sheet_rules;
            if placed && written && shown && same_clock && !told {
                continue;
            }
            let mut clips = track.clips.clone();
            for clip in &mut clips {
                (clip.gain, clip.fades) = (1., None);
                clip.settle_ticks(&score, old.as_ref(), &moved)?;
            }
            clips.retain(|c| c.frames > 0);
            // Two clips cannot hold one stretch of the sheet. The newer one covers.
            for n in 1..clips.len() {
                let span = clips[n].start..clips[n].end();
                let below = clips[..n].iter().filter(|c| c.overlaps(&span));
                let layers = below.map(|c| c.props.layer).collect::<Vec<_>>();
                if layers.contains(&clips[n].props.layer) {
                    clips[n].props.layer = layers.into_iter().max().unwrap_or(0) + 1;
                }
            }
            // Only what shows its clips can have had its clips edited.
            let told = track.props.sheet_rules;
            let clips_rule = !told && written && !placed && track.props.note_clips;
            let bare = clips.is_empty() && !track.props.note_clips;
            self.tracks[t].clips = clips;
            self.tracks[t].props.sheet_rules = false;
            if clips_rule {
                self.write_sheet(&score, t)?;
                continue;
            }
            if bare {
                continue;
            }
            self.take_up_notes(&score, t)?;
        }
        Ok(())
    }
    /// The sheet of a track as its clips have it. Tempo, meter and marks stay.
    fn write_sheet(&mut self, score: &Score, t: usize) -> Result<()> {
        let shown = project(score, &self.tracks[t].clips, false)?;
        self.put_shown(t, shown)
    }
    fn put_shown(&mut self, t: usize, shown: Vec<Shown>) -> Result<()> {
        let track = &self.tracks[t];
        let midi = track.midi.as_ref().ok_or("not a MIDI track")?;
        let (end, all) = midi.events.split_last().ok_or("missing end of track")?;
        let marks = all.iter().filter(|e| e.meta.is_some());
        let mut events = marks.map(|e| (0, e.clone(), None)).collect::<Vec<_>>();
        let mut notes = Vec::new();
        for Shown { item, .. } in shown {
            let [on, off] = item.order.map(|n| n + 1);
            let Some(release) = item.release else {
                events.push((on, item.event, None));
                continue;
            };
            let id = notes.len();
            notes.push(Held {
                start: item.event.tick,
                stop: release.tick,
                key: (item.event.status & 15, item.event.data[0]),
                velocity: item.event.data[1],
                off: (release.status & 0xf0, release.data[1]),
                was: item.event.was.clone(),
            });
            events.push((on, item.event, Some(id)));
            events.push((off, release, Some(id)));
        }
        events.sort_by_key(|(order, e, _)| (e.tick, *order));
        // Clips lengthen the track for as long as they reach that far, and no longer.
        let own = track.props.notes_end.unwrap_or(end.tick);
        let last = events.last().map_or(0, |(_, e, _)| e.tick);
        let end = Event {
            tick: own,
            ..end.clone()
        };
        let mut sheet = Sheet {
            events: events.into_iter().map(|(_, e, id)| (e, id)).collect(),
            notes,
            end,
        };
        sheet.pair(&(0..sheet.notes.len()).collect());
        sheet.write(self, t)?;
        self.tracks[t].props.notes_end = (last > own).then_some(own);
        Ok(())
    }
    /// What clips show becomes what is on the sheet. A note that is there as its clip
    /// put it stays what the clip has, also where the sheet had to cut it.
    fn take_up_notes(&mut self, score: &Score, t: usize) -> Result<()> {
        let mut left = read(score, self, t);
        let track = &self.tracks[t];
        let ppq = track.midi.as_ref().ok_or("not a MIDI track")?.ppq;
        let parts = heard_ticks(score, &track.clips)?;
        let mut known = BTreeMap::<_, Vec<Shown>>::new();
        for shown in project(score, &track.clips, false)? {
            let at = (shown.from.0, shown.item.event.tick);
            known.entry(at).or_default().push(shown);
        }
        let mut clips = track.clips.clone();
        for (c, clip) in clips.iter_mut().enumerate() {
            let Some(notes) = &mut clip.props.notes else {
                continue;
            };
            let own = parts.iter().filter(|p| p.0 == c).map(|p| p.1.clone());
            let own = own.collect::<Vec<_>>();
            let shift = notes.shift();
            let shows = |item: &Item| {
                let tick = u64::try_from(notes.on_timeline(item));
                tick.is_ok_and(|tick| own.iter().any(|r| r.contains(&tick)))
            };
            let hidden = notes.items.iter().filter(|i| !shows(i));
            // Ahead of its first tick there is room, as all of it can move up.
            let new = left
                .iter()
                .filter(|i| own.iter().any(|r| r.contains(&i.event.tick)));
            let new = new.collect::<Vec<_>>();
            let least = new.iter().map(|i| i128::from(i.event.tick) - shift).min();
            let up = least.map_or(0, |least| (-least).max(0));
            let mut all = hidden.map(|i| i.moved(up)).collect::<Result<Vec<_>>>()?;
            for item in new {
                let same = known.get_mut(&(c, item.event.tick));
                let same = same.and_then(|all| {
                    let at = all.iter().position(|s| s.item.is(item))?;
                    Some(all.remove(at).from.1)
                });
                let order = item.order;
                all.push(Item {
                    order,
                    ..match same {
                        Some(n) => notes.items[n].moved(up)?,
                        None => item.moved(up - shift)?,
                    }
                });
            }
            all.sort_by_key(|i| (i.event.tick, i.order));
            notes.skip = notes
                .skip
                .checked_add(i64::try_from(up)?)
                .ok_or("too far out")?;
            notes.items = Arc::new(all);
        }
        left.retain(|i| !parts.iter().any(|p| p.1.contains(&i.event.tick)));
        // What is in no clip lies between two of them.
        let mut gaps = Vec::new();
        let mut from = 0;
        for (_, part) in &parts {
            gaps.push(from..part.start);
            from = from.max(part.end);
        }
        gaps.push(from..u64::MAX);
        for gap in gaps.into_iter().filter(|g| !g.is_empty()) {
            let own = left.iter().filter(|i| gap.contains(&i.event.tick));
            let own = own.cloned().collect::<Vec<_>>();
            let Some(first) = own.iter().map(|i| i.event.tick).min() else {
                continue;
            };
            let begins = own.iter().map(|i| i.event.tick).max().unwrap_or(first);
            let ends = own
                .iter()
                .filter_map(|i| Some(i.release.as_ref()?.tick))
                .max();
            let last = begins.max(ends.unwrap_or(0));
            let bar = self.bar_around(ppq, last);
            // One that ends on a bar line needs no bar behind it.
            let end = match last == bar.start && begins < last {
                true => last,
                false => bar.end,
            };
            let start = self.bar_around(ppq, first).start.max(gap.start);
            let (name, number) = (&self.tracks[t].name, clips.len() + 1);
            clips.push(Clip::of_notes(
                score,
                name,
                number,
                start..end.min(gap.end),
                own,
            )?);
        }
        self.tracks[t].clips = clips;
        Ok(())
    }
    /// Time was taken out here, or put in ahead of what follows, which goes where
    /// `place` says. The windows go along with the notes, and are cut where time was.
    pub(super) fn carry_windows(
        &mut self,
        ticks: &Range<u64>,
        place: impl Fn(u64) -> Result<u64>,
    ) -> Result<()> {
        let score = Score::compile(self)?;
        for track in self.tracks.iter_mut().filter(|t| t.midi.is_some()) {
            if let Some(end) = track.props.notes_end.as_mut().filter(|e| **e > ticks.start) {
                *end = place((*end).max(ticks.end))?;
            }
            if track.clips.is_empty() {
                continue;
            }
            track.props.sheet_rules = true;
            for clip in std::mem::take(&mut track.clips) {
                let Some(notes) = clip.props.notes.clone() else {
                    track.clips.push(clip);
                    continue;
                };
                let (from, to) = (notes.tick, notes.tick + notes.ticks);
                if from.max(ticks.start) < to.min(ticks.end) {
                    clip.editable()?;
                }
                let ahead = from..to.min(ticks.start);
                let behind = from.max(ticks.end)..to;
                for (part, moves) in [(ahead, false), (behind, true)] {
                    if part.is_empty() {
                        continue;
                    }
                    let mut new = notes.clone();
                    let into = part.start - from;
                    new.skip += i64::try_from(into)?;
                    (new.tick, new.ticks) = (part.start, part.end - part.start);
                    if moves {
                        new.tick = place(part.start)?;
                        new.ticks = place(part.end)?.saturating_sub(new.tick);
                    }
                    let mut clip = clip.clone();
                    // Its place in frames follows from the ticks, in the tempo to come.
                    let by = score.frame_at_tick(part.start)? - score.frame_at_tick(from)?;
                    // All that is in a group gets the same places for it.
                    let corners = each(&clip.corners(), |n, at| {
                        let (tick, by) = spot(&score, at)?;
                        let ends = n == 1 || n == 2;
                        if tick < ticks.start || ends && tick == ticks.start {
                            return Ok((tick, by));
                        }
                        let inside = tick < ticks.end;
                        Ok((place(tick.max(ticks.end))?, if inside { 0 } else { by }))
                    })?;
                    new.groups = Some(corners);
                    clip.start += by;
                    clip.offset += by;
                    new.seen = (clip.start, clip.offset, clip.frames);
                    clip.props.notes = Some(new);
                    track.clips.push(clip);
                }
            }
        }
        Ok(())
    }
    /// After the notes of a track were replaced, clips are made anew for what it has.
    pub(super) fn renew_note_clips(&mut self, t: usize) -> Result<()> {
        if self.tracks[t].midi.is_none() {
            return Ok(());
        }
        self.tracks[t].clips.clear();
        self.tracks[t].props.notes_end = None;
        match self.tracks[t].props.note_clips {
            true => self.take_up_notes(&Score::compile(self)?, t),
            false => Ok(()),
        }
    }
    /// The session as it plays: muted clips have no part in it, with their notes, pedals
    /// and all else that they hold.
    pub(super) fn hushed(&self) -> Result<Cow<'_, Self>> {
        let muted = |t: &Track| {
            let own = t.midi.is_some() && t.frozen.is_none();
            own && t.clips.iter().any(|c| c.muted && c.holds_notes())
        };
        if !self.tracks.iter().any(muted) {
            return Ok(Cow::Borrowed(self));
        }
        let score = Score::compile(self)?;
        let mut doc = self.clone();
        for t in (0..self.tracks.len()).filter(|&t| muted(&self.tracks[t])) {
            doc.put_shown(t, project(&score, &self.tracks[t].clips, true)?)?;
            // They have had their say. The end stays, however little is left.
            doc.tracks[t].clips.clear();
            doc.tracks[t].props.notes_end = None;
        }
        doc.minimum_frames = Some(self.end()?);
        Ok(Cow::Owned(doc))
    }
    /// How many frames a range of MIDI clips takes where it goes, and how much later its
    /// clips begin there than at the tempo that they come from.
    pub fn notes_last(&self, of: &NoteRange, at: u64) -> Result<(u64, i64)> {
        let score = Score::compile(self)?;
        let first = score.tick_at_frame(at)?;
        // What is no whole tick stays as long as it is.
        let more = |(ticks, frames): (u64, u64)| -> Result<i64> {
            let end = first.checked_add(ticks).ok_or("no time left")?;
            let here = score.frame_at_tick(end)? - score.frame_at_tick(first)?;
            Ok(i64::try_from(here)? - i64::try_from(frames)?)
        };
        Ok((
            of.frames.saturating_add_signed(more(of.all)?),
            more(of.ahead)?,
        ))
    }
    /// The musical length of a range, and of the part ahead of the first of its clips.
    pub fn note_range(&self, range: &Range<u64>, first: u64) -> Result<NoteRange> {
        let score = Score::compile(self)?;
        let from = score.tick_at_frame(range.start)?;
        let long = |to: u64| -> Result<(u64, u64)> {
            let to = score.tick_at_frame(to)?.max(from);
            Ok((
                to - from,
                score.frame_at_tick(to)? - score.frame_at_tick(from)?,
            ))
        };
        Ok(NoteRange {
            frames: range.end - range.start,
            all: long(range.end)?,
            ahead: long(first)?,
        })
    }
    /// The notes that these clips show.
    pub fn notes_of(&self, clips: &Clips) -> Result<Notes> {
        let score = Score::compile(self)?;
        let mut out = Notes::new();
        for t in clips.iter().map(|c| c.0).collect::<BTreeSet<_>>() {
            let track = self.tracks.get(t).ok_or("unknown track")?;
            let Some(midi) = &track.midi else { continue };
            let parts = heard_ticks(&score, &track.clips)?.into_iter();
            let parts = parts.filter(|p| clips.contains(&(t, p.0)));
            let parts = parts.map(|p| p.1).collect::<Vec<_>>();
            let all = score.notes[t].iter().filter(|n| n.off.is_some());
            let all = all.filter(|n| {
                let tick = midi.events[n.on].tick;
                parts.iter().any(|p| p.contains(&tick))
            });
            out.extend(all.map(|n| (t, n.on)));
        }
        Ok(out)
    }
    /// Shows clips of notes on a MIDI track, or its notes.
    pub fn show_note_clips(&mut self, track: usize, on: bool) -> Result<()> {
        let own = self.tracks.get_mut(track).ok_or("choose a track")?;
        own.thawed()?;
        if own.midi.is_none() {
            return Err(format!("{} is no MIDI track", own.name).into());
        }
        own.props.note_clips = on;
        Ok(())
    }
    /// Without the clips of notes. The notes themselves are all there.
    pub fn without_note_clips(&self) -> Self {
        let mut doc = self.clone();
        for t in &mut doc.tracks {
            t.clips.retain(|c| !c.holds_notes());
            (t.props.note_clips, t.props.notes_end) = (false, None);
            t.props.sheet_rules = false;
        }
        doc.loose.retain(|c| !c.holds_notes());
        doc
    }
    /// The clips of notes that `without_note_clips` took away.
    pub fn with_note_clips(&mut self, from: &Self) {
        for (t, old) in self.tracks.iter_mut().zip(&from.tracks) {
            if t.midi.is_some() && t.clips.is_empty() {
                t.clips.clone_from(&old.clips);
                t.props.note_clips = old.props.note_clips;
            }
        }
        let loose = from.loose.iter().filter(|c| c.holds_notes());
        self.loose.extend(loose.cloned());
    }
}
impl Clip {
    fn of_notes(
        score: &Score,
        track: &str,
        number: usize,
        ticks: Range<u64>,
        items: Vec<Item>,
    ) -> Result<Self> {
        let start = score.frame_at_tick(ticks.start)?;
        let frames = score.frame_at_tick(ticks.end)? - start;
        Ok(Self {
            muted: false,
            sha256: None,
            media: PathBuf::new(),
            right: None,
            start,
            // There is room to draw it out as far as the session begins.
            offset: start,
            frames,
            gain: 1.,
            fades: None,
            props: Box::new(ClipProps {
                name: Some(format!("{track}-{number:02}")),
                notes: Some(Box::new(NoteClip {
                    tick: ticks.start,
                    ticks: ticks.end - ticks.start,
                    skip: i64::try_from(ticks.start)?,
                    items: Arc::new(items),
                    seen: (start, start, frames),
                    made: 0,
                    groups: None,
                })),
                ..Default::default()
            }),
        })
    }
    /// How far an edit moved the clip since its ticks were worked out.
    fn moved(&self) -> i128 {
        self.props.notes.as_ref().map_or(0, |notes| {
            let place = |start: u64, offset: u64| i128::from(start) - i128::from(offset);
            place(self.start, self.offset) - place(notes.seen.0, notes.seen.1)
        })
    }
    /// Finds the ticks of a window that an edit moved or cut. One that no edit touched
    /// stays on its ticks, wherever the tempo puts them, and so do its groups. `old` is
    /// the clock until now, if there is another one.
    fn settle_ticks(&mut self, score: &Score, old: Option<&Score>, moved: &Moved) -> Result<()> {
        let (corners, by) = (self.corners(), self.moved());
        let Some(notes) = &mut self.props.notes else {
            return Ok(());
        };
        if notes.made == 0 {
            let mut all = DefaultHasher::new();
            (notes.identity(), notes.shift()).hash(&mut all);
            notes.made = all.finish().max(1);
        }
        let mut groups = match (notes.groups.take(), old) {
            (Some(groups), _) => Some(each(&groups, |_, at| frame(score, at))?),
            (None, Some(old)) => Some(each(&corners, |_, at| frame(score, spot(old, at)?))?),
            (None, None) => None,
        };
        let edited = (self.start, self.offset, self.frames) != notes.seen;
        if edited {
            // Both edges where the clip was before, as its notes were there.
            let from = notes.edge(score, self.offset)?;
            let to = notes.edge(score, self.offset + self.frames)?;
            let skip = i128::from(notes.skip) + from - i128::from(notes.tick);
            notes.skip = i64::try_from(skip)?;
            notes.ticks = u64::try_from(to - from).unwrap_or(0);
            notes.tick = score.tick_at_frame(self.start)?;
            if let Some(&(start, first)) = moved.get(&by) {
                let tick = score.tick_at_frame(start)?;
                let rounded = i128::from(score.frame_at_tick(tick)?) - i128::from(start);
                let shift = i128::from(tick) - first;
                notes.tick = u64::try_from(from + shift)?;
                groups = groups.map_or_else(
                    || {
                        let all = each(&corners, |_, at| {
                            let (tick, rest) = spot(score, at - by)?;
                            let tick = u64::try_from(i128::from(tick) + shift).unwrap_or(0);
                            let new = frame(score, (tick, rest))? - rounded;
                            // At one tempo they go as far as audio clips do.
                            Ok(if new.abs_diff(at) > 2 { new } else { at })
                        });
                        all.map(Some)
                    },
                    |groups| Ok(Some(groups)),
                )?;
            }
        }
        let end = notes
            .tick
            .checked_add(notes.ticks)
            .ok_or("clips exceed the timeline")?;
        let start = score.frame_at_tick(notes.tick)?;
        // A cut that went to its nearest tick took its place in the notes along.
        let by = i64::try_from(i128::from(start) - i128::from(self.start))?;
        if edited {
            self.offset = self.offset.saturating_add_signed(by);
        }
        self.start = start;
        self.frames = score.frame_at_tick(end)? - self.start;
        notes.seen = (self.start, self.offset, self.frames);
        groups.map_or(Ok(()), |groups| self.put_corners(&groups))
    }
    /// The notes it shows, as start and length within the clip from 0 to 1, and key.
    pub fn sketch(&self) -> Vec<([f32; 2], u8)> {
        let Some(notes) = &self.props.notes else {
            return vec![];
        };
        let part = |tick: i128| (tick - i128::from(notes.skip)) as f64 / notes.ticks.max(1) as f64;
        let window = 0f64..1.;
        let line = |i: &Item| {
            let ends = i.release.as_ref()?.tick;
            let [from, to] = [i.event.tick, ends].map(|tick| part(tick.into()));
            let line = [from as f32, to.min(1.) as f32];
            (window.contains(&from) && from < to).then_some((line, i.event.data[0]))
        };
        notes.items.iter().filter_map(line).collect()
    }
}
