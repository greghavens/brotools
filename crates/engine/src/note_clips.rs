//! Clips of notes. The notes of a track stay on its one sheet, which plays and which
//! every edit of notes works on. A clip is a window over it. It keeps what it had
//! outside that window, so it can be drawn out again. Commands for clips change the
//! windows alone, and `settle_note_clips` brings the two together afterwards.
use super::*;
use clips::Layers;
use midi::{Event, Score};
use phrases::Sheet;
use std::{
    collections::{BTreeMap, VecDeque},
    ops::Range,
};

/// What a clip of notes holds. Its own ticks count from where it was made.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NoteClip {
    /// Where the window begins on the timeline, and how long it is.
    tick: u64,
    ticks: u64,
    /// Where it begins in what the clip holds.
    skip: u64,
    /// All of it, in the order of a track.
    pub(super) events: Arc<Vec<Event>>,
    /// Start, offset and length of the clip when these ticks were worked out.
    seen: (u64, u64, u64),
}
type Row = Vec<(Event, u64)>;

/// Each event with the tick it goes by. A note goes by its start.
fn rows(events: &[Event]) -> Row {
    let mut open = BTreeMap::<_, VecDeque<u64>>::new();
    let row = |e: &Event| {
        let key = || (e.status & 15, e.data[0]);
        let at = match e.status >> 4 {
            _ if e.meta.is_some() => None,
            9 if e.on() => {
                open.entry(key()).or_default().push_back(e.tick);
                None
            }
            8 | 9 => open.get_mut(&key()).and_then(VecDeque::pop_front),
            _ => None,
        };
        (e.clone(), at.unwrap_or(e.tick))
    };
    events.iter().map(row).collect()
}
fn ends(e: &Event) -> bool {
    e.meta.is_none() && (e.status >> 4 == 8 || e.status >> 4 == 9 && !e.on())
}
/// Whether two halves of a cut can be one again: what one shows, the other holds.
pub(super) fn mends(a: &Clip, b: &Clip) -> bool {
    match (&a.props.notes, &b.props.notes) {
        (None, None) => true,
        (Some(x), Some(y)) => {
            a.end() == b.start && x.skip + x.ticks == y.skip && x.events == y.events
        }
        _ => false,
    }
}
fn shape(c: &Clip) -> (u64, u64, u64, i32, Option<&NoteClip>) {
    let notes = c.props.notes.as_deref();
    (c.start, c.offset, c.frames, c.props.layer, notes)
}
impl NoteClip {
    /// It can be read. Nobody checks the notes that do not show anywhere else.
    pub(super) fn valid(&self) -> bool {
        let ordered = self.events.windows(2).all(|w| w[0].tick <= w[1].tick);
        let ends = [self.tick, self.skip].map(|from| from.checked_add(self.ticks));
        ordered && ends.iter().all(Option::is_some) && self.events.iter().all(Event::valid)
    }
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
    /// Brings notes and their clips together after an edit. Where clips changed, their
    /// notes go along. Where notes did, the clips take them up, and new clips from bar
    /// to bar hold what none did.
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
        for t in 0..self.tracks.len() {
            let track = &self.tracks[t];
            if !meant(track) {
                continue;
            }
            let was = had(track);
            let same = |o: &Track| o.clips.iter().map(shape).eq(track.clips.iter().map(shape));
            let placed = was.is_none_or(same);
            if !placed && !track.props.note_clips && was.is_some_and(|o| o.clips.is_empty()) {
                return Err(format!("show the MIDI clips of {} first", track.name).into());
            }
            let mut clips = track.clips.clone();
            for clip in &mut clips {
                (clip.gain, clip.fades) = (1., None);
                clip.settle_ticks(&score)?;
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
            let moved = clips.iter().map(shape).ne(track.clips.iter().map(shape));
            if !placed {
                self.tracks[t].clips = clips;
                self.write_sheet(&score, t)?;
                continue;
            }
            if moved {
                self.tracks[t].clips = clips;
            }
            self.take_up_notes(&score, t)?;
        }
        Ok(())
    }
    /// The sheet of a track as its clips have it. Tempo, meter and marks stay.
    fn write_sheet(&mut self, score: &Score, t: usize) -> Result<()> {
        let track = &self.tracks[t];
        let midi = track.midi.as_ref().ok_or("not a MIDI track")?;
        let (end, all) = midi.events.split_last().ok_or("missing end of track")?;
        // Tick, clip and place of each, so that all keep their order.
        let marks = all.iter().filter(|e| e.meta.is_some());
        let mut out = marks
            .map(|e| (e.tick, 0, e.clone(), e.tick))
            .collect::<Vec<_>>();
        let mut starts = BTreeMap::<_, Vec<(u64, usize)>>::new();
        for (n, (c, part)) in Self::heard_ticks(score, &track.clips)?
            .into_iter()
            .enumerate()
        {
            let Some(notes) = &track.clips[c].props.notes else {
                continue;
            };
            let place = |tick: u64| (tick + notes.tick).checked_sub(notes.skip);
            for (e, by) in rows(&notes.events) {
                let Some((by, tick)) = place(by).zip(place(e.tick)) else {
                    continue;
                };
                if part.contains(&by) {
                    if e.on() {
                        let key = (e.status & 15, e.data[0]);
                        starts.entry(key).or_default().push((tick, n + 1));
                    }
                    out.push((tick, n + 1, Event { tick, ..e }, by));
                }
            }
        }
        // A note ends where the next clip strikes its key again.
        for (tick, n, e, by) in &mut out {
            if ends(e)
                && let Some(all) = starts.get(&(e.status & 15, e.data[0]))
            {
                let next = all.iter().filter(|s| s.1 != *n && *by < s.0 && s.0 < *tick);
                if let Some(next) = next.map(|s| s.0).min() {
                    (*tick, e.tick) = (next, next);
                }
            }
        }
        out.sort_by_key(|x| (x.0, x.1));
        let events = out.into_iter().map(|x| (x.2, None)).collect();
        let sheet = Sheet {
            notes: vec![],
            events,
            end: end.clone(),
        };
        sheet.write(self, t).map(|_| ())
    }
    /// What clips show becomes what is on the sheet.
    fn take_up_notes(&mut self, score: &Score, t: usize) -> Result<()> {
        let track = &self.tracks[t];
        let midi = track.midi.as_ref().ok_or("not a MIDI track")?;
        let ppq = midi.ppq;
        let mut left = rows(&midi.events);
        left.retain(|(e, _)| e.meta.is_none());
        let parts = Self::heard_ticks(score, &track.clips)?;
        let mut clips = track.clips.clone();
        for (c, part) in &parts {
            let Some(notes) = &mut clips[*c].props.notes else {
                continue;
            };
            let own = part.start - notes.tick + notes.skip..part.end - notes.tick + notes.skip;
            let mut all = rows(&notes.events);
            let (tick, skip) = (notes.tick, notes.skip);
            let new = left.iter().filter(|(_, by)| part.contains(by));
            let new = new.map(|(e, by)| {
                let tick = e.tick - tick + skip;
                let event = Event { tick, ..e.clone() };
                (event, by - notes.tick + skip)
            });
            let new = new.collect::<Row>();
            let old = all.iter().filter(|(_, by)| own.contains(by));
            if !old.eq(&new) {
                all.retain(|(_, by)| !own.contains(by));
                all.extend(new);
                all.sort_by_key(|x| x.0.tick);
                notes.events = Arc::new(all.into_iter().map(|x| x.0).collect());
            }
        }
        left.retain(|(_, by)| !parts.iter().any(|p| p.1.contains(by)));
        // What is in no clip lies between two of them.
        let mut gaps = Vec::new();
        let mut from = 0;
        for (_, part) in &parts {
            gaps.push(from..part.start);
            from = from.max(part.end);
        }
        gaps.push(from..u64::MAX);
        for gap in gaps.into_iter().filter(|g| !g.is_empty()) {
            let own = left.iter().filter(|(_, by)| gap.contains(by));
            let own = own.cloned().collect::<Row>();
            let first = own.iter().map(|x| x.1).min();
            let last = own.iter().map(|x| x.0.tick).max();
            let Some((first, last)) = first.zip(last) else {
                continue;
            };
            let start = self.bar_around(ppq, first).start.max(gap.start);
            let bar = self.bar_around(ppq, last);
            let begins = own.iter().any(|x| x.1 == last);
            let end = if last == bar.start && !begins {
                last
            } else {
                bar.end
            };
            let end = end.min(gap.end);
            clips.push(Clip::of_notes(
                score,
                &self.tracks[t].name,
                clips.len() + 1,
                start..end,
                own.into_iter().map(|x| x.0).collect(),
            )?);
        }
        self.tracks[t].clips = clips;
        Ok(())
    }
    /// The notes of a track that muted clips keep silent, by where they start.
    pub(super) fn hush_clips(&self, track: usize, notes: &[midi::Note]) -> Option<Vec<midi::Note>> {
        let clips = &self.tracks[track].clips;
        let muted = |c: &Clip| c.muted && c.holds_notes();
        if !clips.iter().any(muted) {
            return None;
        }
        let layers = Layers::new(clips);
        let quiet = clips.iter().enumerate().filter(|(_, c)| muted(c));
        let quiet = quiet
            .flat_map(|(n, _)| layers.audible(n))
            .collect::<Vec<_>>();
        let heard = |n: &&midi::Note| !quiet.iter().any(|q| q.contains(&n.start));
        Some(notes.iter().filter(heard).cloned().collect())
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
            t.props.note_clips = false;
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
        events: Vec<Event>,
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
                    skip: ticks.start,
                    events: Arc::new(events),
                    seen: (start, start, frames),
                })),
                ..Default::default()
            }),
        })
    }
    /// Finds the ticks of a window that an edit moved or cut. One that no edit touched
    /// stays on its ticks, wherever the tempo puts them.
    fn settle_ticks(&mut self, score: &Score) -> Result<()> {
        let Some(notes) = &mut self.props.notes else {
            return Ok(());
        };
        let (start, offset, frames) = notes.seen;
        let edited = (self.start, self.offset, self.frames) != notes.seen;
        if edited {
            // Both edges where the clip was before, as its notes were there.
            let edge = |at: u64| -> Result<i128> {
                let by = i128::from(at) - i128::from(offset);
                if by == 0 {
                    return Ok(notes.tick.into());
                }
                if by == i128::from(frames) {
                    return Ok((notes.tick + notes.ticks).into());
                }
                let place = u64::try_from(i128::from(start) + by).unwrap_or(0);
                Ok(score.tick_at_frame(place)?.into())
            };
            let (from, to) = (edge(self.offset)?, edge(self.offset + self.frames)?);
            let skip = i128::from(notes.skip) + from - i128::from(notes.tick);
            notes.skip = u64::try_from(skip).unwrap_or(0);
            notes.ticks = u64::try_from(to - from).unwrap_or(0);
            notes.tick = score.tick_at_frame(self.start)?;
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
        Ok(())
    }
    /// The notes it shows, as start and length within the clip from 0 to 1, and key.
    pub fn sketch(&self) -> Vec<([f32; 2], u8)> {
        let Some(notes) = &self.props.notes else {
            return vec![];
        };
        let part = |tick: u64| (tick as f64 - notes.skip as f64) / notes.ticks.max(1) as f64;
        let window = notes.skip..notes.skip + notes.ticks;
        let all = rows(&notes.events).into_iter();
        let all = all.filter(|(e, by)| ends(e) && *by < e.tick && window.contains(by));
        all.map(|(e, by)| ([part(by) as f32, part(e.tick).min(1.) as f32], e.data[0]))
            .collect()
    }
}
