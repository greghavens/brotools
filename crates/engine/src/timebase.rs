//! Tracks by samples or by ticks. What is on a track by ticks keeps its bars and beats when
//! the tempo changes, and the rest stays at its time. Audio keeps its length either way.
//!
//! Everything in a session has its place in frames, or notes in ticks. Going to another
//! tempo rounds that. So a track remembers its places as they were before, and goes to
//! every later tempo from there, and back to exactly what it was. An edit makes that void.
use super::*;
use midi::{Clock, Event, Score};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Timebase {
    Samples,
    Ticks,
}
/// See `TrackProps::placed`. It is no part of what a session holds, so all are equal.
#[derive(Clone, Copy, Debug, Default)]
pub struct Placed(pub(super) bool);
impl PartialEq for Placed {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
/// Parts of a tick, for each tick of a quarter note on the other side.
const PARTS: u128 = 1 << 20;

/// Where a track has its places from.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Home {
    tempo: Tempo,
    places: Places,
    /// Tells whether the track is still what was made of these places.
    made: u64,
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
struct Tempo {
    start: u64,
    rate: u32,
    ppq: u16,
    /// Ticks, and microseconds per quarter from there on.
    changes: Vec<(u64, u32)>,
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default, deny_unknown_fields)]
struct Places {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    clips: Vec<Shape>,
    /// The frames of every line of automation.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    lines: Vec<Vec<u64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    notes: Option<Notes>,
}
/// All of a clip of audio that another tempo can change.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
struct Shape {
    start: u64,
    frames: u64,
    layer: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fades: Option<Fades>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    groups: Vec<ClipGroup>,
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
struct Notes {
    events: Arc<Vec<Event>>,
    clips: Vec<Clip>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    end: Option<u64>,
}
impl Tempo {
    fn of(score: &Score, rate: u32) -> Self {
        let clock = score.timing(rate);
        Self {
            start: clock.start,
            rate,
            ppq: clock.ppq,
            changes: clock.segments.iter().map(|s| (s.0, s.2)).collect(),
        }
    }
    fn song(&self) -> Song {
        let tempos = self.changes.iter().map(|&(tick, micros)| {
            let micros = micros.to_be_bytes()[1..].to_vec();
            song::sign(tick, 0x51, micros)
        });
        Song {
            ppq: self.ppq,
            start: self.start,
            events: tempos.collect(),
            spread: Default::default(),
        }
    }
}
/// The frame that has the same bar and beat in another tempo.
fn there(from: &Clock, to: &Clock, frame: u64) -> Result<u64> {
    let [a, b] = [from.ppq, to.ppq].map(|n| u128::from(n) * PARTS);
    let place = from.place(frame, b)?;
    Ok(to.frame_at(place, a)?.unwrap_or(0))
}
impl Places {
    fn of(track: &mut Track, by_ticks: bool) -> Result<Self> {
        let mut own = Self::default();
        if !by_ticks {
            let midi = track.midi.as_ref().ok_or("not a MIDI track")?;
            own.notes = Some(Notes {
                events: midi.events.clone(),
                clips: track.clips.clone(),
                end: track.props.notes_end,
            });
            return Ok(own);
        }
        if track.midi.is_none() {
            let shape = |c: &Clip| Shape {
                start: c.start,
                frames: c.frames,
                layer: c.props.layer,
                fades: c.fades,
                groups: c.props.groups.clone(),
            };
            own.clips = track.clips.iter().map(shape).collect();
        }
        track.each_line(&mut |line| {
            own.lines.push(line.to_vec());
            Ok(line.to_vec())
        })?;
        Ok(own)
    }
    /// Nothing if the track does not have as much.
    fn put(&self, track: &mut Track) -> Result<bool> {
        if let (Some(notes), Some(midi)) = (&self.notes, &mut track.midi) {
            midi.events = notes.events.clone();
            track.clips.clone_from(&notes.clips);
            track.props.notes_end = notes.end;
            return Ok(true);
        }
        let mut many = Vec::new();
        track.each_line(&mut |line| {
            many.push(line.len());
            Ok(line.to_vec())
        })?;
        let audio = track.midi.is_none();
        let fits = !audio || self.clips.len() == track.clips.len();
        if !fits || !self.lines.iter().map(Vec::len).eq(many) || self.notes.is_some() {
            return Ok(false);
        }
        for (clip, shape) in track.clips.iter_mut().zip(&self.clips) {
            (clip.start, clip.frames) = (shape.start, shape.frames);
            (clip.props.layer, clip.fades) = (shape.layer, shape.fades);
            clip.props.groups.clone_from(&shape.groups);
        }
        let mut lines = self.lines.iter();
        track.each_line(&mut |_| Ok(lines.next().cloned().unwrap_or_default()))?;
        Ok(true)
    }
    fn mark(&self) -> Result<u64> {
        let next = |n: u64, b: &u8| (n ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3);
        let all = serde_json::to_vec(self)?;
        Ok(all.iter().fold(0xcbf2_9ce4_8422_2325, next))
    }
}

impl Track {
    pub(super) fn usual_timebase(&self) -> Timebase {
        match self.midi {
            Some(_) => Timebase::Ticks,
            None => Timebase::Samples,
        }
    }
}
impl Session {
    /// All lanes and sides of a track have that of its first lane.
    pub fn timebase(&self, track: usize) -> Timebase {
        let own = &self.tracks[track];
        let first = own.take.filter(|t| t.lane != 0).and_then(|take| {
            let mut all = self.tracks.iter();
            all.find(|t| t.take.is_some_and(|t| (t.group, t.lane) == (take.group, 0)))
        });
        let own = first.unwrap_or(own);
        own.props.timebase.unwrap_or(own.usual_timebase())
    }
    fn by_ticks(&self, track: usize) -> bool {
        self.timebase(track) == Timebase::Ticks
    }
    /// Nothing moves by that. It counts for the next change of tempo.
    pub fn set_timebase(&mut self, tracks: &BTreeSet<usize>, to: Timebase) -> Result<()> {
        self.staged(|doc| {
            let of = |i: &usize| doc.tracks.get(*i).and_then(|t| t.take).map(|t| t.group);
            let groups = tracks.iter().filter_map(of).collect::<BTreeSet<_>>();
            for (i, track) in doc.tracks.iter_mut().enumerate() {
                let lane = track.take.is_some_and(|t| groups.contains(&t.group));
                if !lane && !tracks.contains(&i) {
                    continue;
                }
                track.thawed()?;
                if to == Timebase::Ticks && track.props.elastic.is_some() {
                    return Err("Elastic Audio tracks stay by samples".into());
                }
                track.props.timebase = Some(to).filter(|to| *to != track.usual_timebase());
                track.props.home = None;
            }
            Ok(())
        })
    }
    /// The tracks that go along with the bars, and with `samples` all others.
    pub(super) fn framed(&self, notes: bool, samples: bool) -> BTreeSet<usize> {
        let goes = |i: &usize| if self.by_ticks(*i) { notes } else { samples };
        (0..self.tracks.len()).filter(goes).collect()
    }
    /// An edit of time has put these where they belong.
    pub(super) fn set_placed(&mut self, tracks: impl IntoIterator<Item = usize>) {
        for i in tracks {
            self.tracks[i].props.placed.0 = true;
        }
    }
    /// Brings everything together after an edit: clips of notes with their notes, and if
    /// the tempo changed, tracks by ticks with the bars and notes by samples with their
    /// time.
    pub fn settle(&mut self, before: Option<&Self>) -> Result<()> {
        let Some(before) = before else {
            return self.settle_note_clips(None);
        };
        // Most edits leave the tempo alone.
        let homes = self
            .tracks
            .iter()
            .any(|t| t.props.home.is_some() || t.props.placed.0);
        let same = before.sample_rate == self.sample_rate && before.says_tempo(self);
        if same && !homes {
            return self.settle_note_clips(Some(before));
        }
        let (old, new) = (Score::compile(before)?, Score::compile(self)?);
        let other = (old.start(), old.tempos()) != (new.start(), new.tempos());
        let known = |t: &Track| before.tracks.iter().any(|o| o.is(t));
        let goes = |(i, t): &(usize, &Track)| {
            let holds = t.midi.is_some() || self.by_ticks(*i);
            other && holds && !t.props.placed.0 && t.frozen.is_none() && known(t)
        };
        let goes = self.tracks.iter().enumerate().filter(goes);
        let goes = goes.map(|t| t.0).collect::<Vec<_>>();
        let (ticks, notes) = goes
            .into_iter()
            .partition::<Vec<_>, _>(|i| self.by_ticks(*i));
        if !notes.is_empty() && self.song.is_none() {
            // Their own events may hold the tempo, which does not go along with them.
            self.put_song(self.gathered())?;
        }
        let was = Tempo::of(&old, before.sample_rate);
        let mut homes = BTreeMap::new();
        for t in notes {
            let home = self.go_home(t, &was)?;
            self.hold_notes(t, &home.tempo, &new)?;
            homes.insert(t, home);
        }
        self.settle_note_clips(Some(before))?;
        for &t in &ticks {
            homes.insert(t, self.go_home(t, &was)?);
        }
        self.follow_bars(&ticks, &homes, &new)?;
        let now = Tempo::of(&new, self.sample_rate);
        for t in 0..self.tracks.len() {
            let by_ticks = self.by_ticks(t);
            let track = &mut self.tracks[t];
            track.props.placed.0 = false;
            match homes.remove(&t) {
                // It is back, with the clips of its notes as they were too.
                Some(home) if home.tempo == now => {
                    home.places.put(track)?;
                    track.props.home = None;
                }
                Some(mut home) => {
                    let places = Places::of(track, by_ticks)?;
                    home.made = places.mark()?;
                    let same = home.places == places;
                    track.props.home = (!same).then(|| Box::new(home));
                }
                None => {
                    // An edit has made its own places.
                    let same = |o: &Track| *o == *track;
                    if track.props.home.is_none() || before.tracks.iter().any(same) {
                        continue;
                    }
                    let mark = Places::of(track, by_ticks)?.mark()?;
                    track.props.home.take_if(|h| h.made != mark);
                }
            }
        }
        Ok(())
    }
    /// Whether the tempo is written in both in the very same way.
    fn says_tempo(&self, other: &Self) -> bool {
        fn said(doc: &Session) -> impl Iterator<Item = (u64, &[u8])> {
            let song = doc.song.iter().flat_map(|s| &s.events);
            let midi = doc.tracks.iter().filter_map(|t| t.midi.as_ref());
            let all = song.chain(midi.flat_map(|m| m.events.iter()));
            let all = all.filter(|e| e.meta == Some(0x51));
            all.map(|e| (e.tick, &e.data[..]))
        }
        let start = |doc: &Self| doc.song.as_ref().map(|s| (s.start, s.ppq));
        start(self) == start(other) && said(self).eq(said(other))
    }
    /// Puts a track back to the places that it remembers, or has it remember those that it
    /// has in this tempo.
    fn go_home(&mut self, t: usize, was: &Tempo) -> Result<Home> {
        let by_ticks = self.by_ticks(t);
        let track = &mut self.tracks[t];
        let places = Places::of(track, by_ticks)?;
        if let Some(home) = track.props.home.take()
            && home.tempo.rate == was.rate
            && home.made == places.mark()?
            && home.places.put(track)?
        {
            return Ok(*home);
        }
        Ok(Home {
            tempo: was.clone(),
            places,
            made: 0,
        })
    }
    /// Gives the notes of a track the ticks that are at their time in another tempo.
    fn hold_notes(&mut self, t: usize, from: &Tempo, new: &Score) -> Result<()> {
        // All by itself, with the tempo that its ticks are from.
        let mut alone = self.clone();
        alone.tracks = vec![self.tracks[t].clone()];
        alone.tracks[0].take = None;
        alone.song = Some(Arc::new(from.song()));
        let old = Score::compile(&alone)?;
        alone.slide_ticks(0..0, song::held(&old, new)?, &[0].into(), false)?;
        let held = alone.tracks.pop().ok_or("unknown track")?;
        let track = &mut self.tracks[t];
        (track.midi, track.clips) = (held.midi, held.clips);
        track.props.notes_end = held.props.notes_end;
        track.props.sheet_rules = true;
        Ok(())
    }
    /// Puts tracks by ticks, which are at home, where their bars are in another tempo.
    fn follow_bars(
        &mut self,
        tracks: &[usize],
        homes: &BTreeMap<usize, Home>,
        new: &Score,
    ) -> Result<()> {
        let to = new.timing(self.sample_rate);
        let noted = self.tracks.iter().flat_map(|t| &t.clips);
        let noted = noted.filter(|c| c.holds_notes());
        let noted = noted.flat_map(|c| c.props.groups.iter().map(|g| g.id));
        let noted = noted.collect::<BTreeSet<_>>();
        type Key = (usize, u32, i128);
        /// Where a group ended, and where its last clip did and does.
        type Ends = (i128, u64, u64);
        let mut ends = BTreeMap::<Key, Ends>::new();
        let mut groups = Vec::new();
        for &t in tracks {
            let home = homes.get(&t).ok_or("unknown track")?;
            let from = Score::compile(&Self {
                song: Some(Arc::new(home.tempo.song())),
                tracks: vec![],
                ..self.clone()
            })?;
            let from = from.timing(home.tempo.rate);
            let go = |frame: u64| there(&from, &to, frame);
            let track = &mut self.tracks[t];
            track.each_line(&mut |line| {
                let mut out = Vec::<u64>::with_capacity(line.len());
                for (n, &frame) in line.iter().enumerate() {
                    // No two of them may come to one frame that were apart.
                    let least = n.checked_sub(1).map_or(0, |last| {
                        let apart = u64::from(line[last] < frame);
                        out[last] + apart
                    });
                    out.push(go(frame)?.max(least));
                }
                Ok(out)
            })?;
            if track.midi.is_some() {
                continue;
            }
            let was = track.clips.iter().map(|c| c.start..c.end());
            let was = was.collect::<Vec<_>>();
            let corners = track.clips.iter().map(Clip::corners).collect::<Vec<_>>();
            shift_clips(&mut track.clips, &go)?;
            for (c, corners) in corners.into_iter().enumerate() {
                let own = track.clips[c].props.groups.iter().map(|g| g.id);
                let own = own.collect::<Vec<_>>();
                let mut places = corners.clone();
                for (depth, (id, at)) in own.into_iter().zip(&mut places).enumerate() {
                    // Notes in it have said already where it is.
                    if noted.contains(&id) {
                        continue;
                    }
                    let key = (depth, id, at[0]);
                    let end = ends.entry(key).or_insert((at[1], 0, 0));
                    end.1 = end.1.max(was[c].end);
                    end.2 = end.2.max(track.clips[c].end());
                    for x in at {
                        *x = match u64::try_from(*x) {
                            Ok(frame) => go(frame)?.into(),
                            Err(_) => *x,
                        };
                    }
                }
                groups.push((t, c, corners, places));
            }
        }
        for (t, c, corners, mut places) in groups {
            let clip = &mut self.tracks[t].clips[c];
            for (depth, (at, was)) in places.iter_mut().zip(&corners).enumerate() {
                let key = (depth, clip.props.groups[depth].id, was[0]);
                // Audio keeps its length, so a group ends with its last clip.
                if let Some(end) = ends.get(&key)
                    && end.0 == i128::from(end.1)
                {
                    at[1] = end.2.into();
                }
            }
            if !places.is_empty() {
                clip.put_corners(&places)?;
            }
        }
        Ok(())
    }
}
/// Every clip goes with its sync point or its start. Crossfades stay as long as they were,
/// or go if there is too little left for them, and of clips that overlap now the later one
/// is heard.
fn shift_clips(clips: &mut [Clip], go: &impl Fn(u64) -> Result<u64>) -> Result<()> {
    let spans = |clips: &[Clip]| clips.iter().map(|c| c.start..c.end()).collect::<Vec<_>>();
    let was = spans(clips);
    let meet = |a: &Range<u64>, b: &Range<u64>| a.start < b.end && b.start < a.end;
    let mut order = (0..clips.len()).collect::<Vec<_>>();
    order.sort_by_key(|&n| (clips[n].start, n));
    let mut fades = Vec::new();
    for (i, &a) in order.iter().enumerate() {
        let later = order[i + 1..].iter().copied();
        let later = later.take_while(|&b| was[b].start < was[a].end);
        fades.extend(
            later
                .filter(|&b| clips::hands_over(&clips[a], &clips[b]))
                .map(|b| (a, b)),
        );
    }
    for clip in clips.iter_mut() {
        let point = clip.sync_point().unwrap_or(clip.start);
        clip.start = go(point)?
            .checked_sub(point - clip.start)
            .ok_or("a clip would lie before the session")?;
        clip.start
            .checked_add(clip.frames)
            .ok_or("clips exceed the timeline")?;
    }
    for &(a, b) in &fades {
        if clips::hands_over(&clips[a], &clips[b]) {
            continue;
        }
        let Some((mut out, mut rise)) = clips[a].fades.zip(clips[b].fades) else {
            continue;
        };
        let wanted = clips[b].start.saturating_add(out.fade_out);
        let frames = wanted.checked_sub(clips[a].start);
        let frames = frames.filter(|n| *n <= clips[a].frames && *n >= out.fade_in + out.fade_out);
        if let Some(frames) = frames {
            clips[a].frames = frames;
            out.end = clips[a].offset + frames;
        } else {
            (out.fade_out, rise.fade_in) = (0, 0);
        }
        (clips[a].fades, clips[b].fades) = (Some(out), Some(rise));
    }
    let now = spans(clips);
    let mut order = (0..clips.len()).collect::<Vec<_>>();
    order.sort_by_key(|&n| (now[n].start, was[n].start, n));
    for (i, &b) in order.iter().enumerate() {
        let below = order[..i].iter().copied().filter(|&a| {
            let new = meet(&now[a], &now[b]) && !meet(&was[a], &was[b]);
            (new || fades.contains(&(a, b)) && meet(&now[a], &now[b]))
                && !clips::hands_over(&clips[a], &clips[b])
        });
        let top = below.map(|a| clips[a].props.layer).max();
        if let Some(top) = top.filter(|top| *top >= clips[b].props.layer) {
            clips[b].props.layer = top + 1;
        }
    }
    Ok(())
}
