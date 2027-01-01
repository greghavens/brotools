//! Tracks by samples or by ticks. What is on a track by ticks keeps its bars and beats when
//! the tempo changes, and the rest stays at its time. Audio keeps its length either way,
//! but with Elastic Audio it is stretched, so that all of it stays on its bars and beats.
//!
//! Everything in a session has its place in frames, or notes in ticks. Going to another
//! tempo rounds that. So a track remembers its places as they were before, which are its
//! home. What it has now is always worked out from there, never from the last result, and
//! back in the tempo of its home it is exactly what it was. An edit makes a home void.
mod reclock;
use super::*;
use elastic::Bend;
use midi::{Clock, Event, Score};
use std::{
    collections::{BTreeMap, BTreeSet, btree_map::Entry},
    ops::Range,
    sync::atomic::{AtomicBool, Ordering::Relaxed},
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
    /// The number of the tempo then, which `Song::was` has.
    tempo: u64,
    places: Places,
    /// Tells whether the track is still what was made of these places.
    made: u64,
}
impl Home {
    fn part(&self) -> Part {
        match self.places {
            Places::Automation(_) => Part::Automation,
            Places::Notes { .. } => Part::Notes,
            Places::Clips(_) => Part::Clips,
            Places::Stretched(_) => Part::Stretched,
        }
    }
    pub(super) fn clips_mut(&mut self) -> &mut [Clip] {
        match &mut self.places {
            Places::Stretched(clips) => clips,
            _ => &mut [],
        }
    }
}
/// A tempo that a session had.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Tempo {
    start: u64,
    rate: u32,
    ppq: u16,
    /// Ticks, and microseconds per quarter from there on.
    changes: Vec<(u64, u32)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    links: Vec<[u64; 2]>,
}
/// What has a home of its own.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Part {
    Automation,
    Notes,
    /// Of audio.
    Clips,
    /// Of audio that is stretched.
    Stretched,
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Places {
    /// The frames of every line.
    Automation(Vec<Vec<u64>>),
    Notes {
        events: Arc<Vec<Event>>,
        clips: Vec<Clip>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        end: Option<u64>,
    },
    Clips(Vec<Shape>),
    /// Of audio that is stretched, with their files.
    Stretched(Vec<Clip>),
}
/// All of a clip of audio that another tempo can change, and what it goes by.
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
    /// How far into the clip its sync point is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sync: Option<u64>,
}
fn mark(of: &impl Serialize) -> Result<u64> {
    let next = |n: u64, b: &u8| (n ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3);
    let all = serde_json::to_vec(of)?;
    Ok(all.iter().fold(0xcbf2_9ce4_8422_2325, next))
}
/// A session-independent tempo signature. The original two-element
/// representation remains unchanged on stepped maps.
#[derive(Serialize, PartialEq, Eq)]
struct Heard(
    u64,
    Vec<(u64, u64, u32)>,
    #[serde(skip_serializing_if = "Vec::is_empty")] Vec<[(u64, u64); 2]>,
);

impl Tempo {
    fn of(score: &Score, rate: u32) -> Self {
        let clock = score.timing(rate);
        Self {
            start: clock.start,
            rate,
            ppq: clock.ppq,
            changes: clock.segments.iter().map(|s| (s.0, s.2)).collect(),
            links: clock.links,
        }
    }
    /// The same for all that are heard alike, however finely they count.
    fn heard(&self) -> Heard {
        let ppq = u64::from(self.ppq);
        let least = |mut a: u64, mut b: u64| {
            while b > 0 {
                (a, b) = (b, a % b);
            }
            a.max(1)
        };
        let all = self.changes.iter().map(|&(tick, micros)| {
            let by = least(ppq, tick);
            (tick / by, ppq / by, micros)
        });
        let mut all = all.collect::<Vec<_>>();
        if self.links.is_empty() {
            all.dedup_by_key(|c| c.2);
        }
        let reduce = |tick| {
            let by = least(ppq, tick);
            (tick / by, ppq / by)
        };
        Heard(
            self.start,
            all,
            self.links.iter().map(|link| link.map(reduce)).collect(),
        )
    }
    pub(super) fn is_sound(&self, rate: u32) -> bool {
        self.rate == rate && self.clock().is_ok()
    }
    fn clock(&self) -> Result<Clock> {
        let mut segments = Vec::<(u64, u128, u32)>::with_capacity(self.changes.len());
        for &(tick, micros) in &self.changes {
            let base = match segments.last() {
                Some(&(last, base, tempo)) => {
                    let ticks = tick.checked_sub(last).filter(|n| *n > 0);
                    let ticks = ticks.ok_or("an earlier tempo makes no sense")?;
                    base + u128::from(ticks) * u128::from(tempo)
                }
                None => 0,
            };
            segments.push((tick, base, micros));
        }
        let sound = segments.first().is_some_and(|s| s.0 == 0) && self.ppq > 0;
        match sound && segments.iter().all(|s| s.2 > 0) {
            true => {
                let mut clock = Clock {
                    start: self.start,
                    rate: self.rate,
                    ppq: self.ppq,
                    segments,
                    links: self.links.clone(),
                };
                clock.interpolate()?;
                Ok(clock)
            }
            false => Err("an earlier tempo makes no sense".into()),
        }
    }
}
/// The frame that has the same bar and beat in another tempo.
fn there(from: &Clock, to: &Clock, frame: u64) -> Result<u64> {
    let [a, b] = [from.ppq, to.ppq].map(|n| u128::from(n) * PARTS);
    let place = from.place(frame, b)?;
    Ok(to.frame_at(place, a)?.unwrap_or(0))
}
/// A stretched clip without what depends on whether its file is written, and where.
fn unmade(clip: &Clip) -> Clip {
    let mut own = clip.clone();
    if let Some(warp) = &mut own.props.warp {
        own.media.clone_from(&warp.media);
        own.sha256.clone_from(&warp.sha256);
        own.right.clone_from(&warp.right);
        warp.live = None;
        warp.cuts.clear();
    }
    for (path, hash) in own.sources_mut() {
        if hash.is_some() {
            *path = PathBuf::new();
        }
    }
    own
}
/// What stretching changes of a clip goes from one to another.
fn lend(from: &Clip, to: &mut Clip) {
    (to.start, to.offset, to.frames) = (from.start, from.offset, from.frames);
    to.media.clone_from(&from.media);
    to.sha256.clone_from(&from.sha256);
    to.right.clone_from(&from.right);
    to.fades = from.fades;
    let (own, new) = (&from.props, &mut to.props);
    (new.layer, new.sync) = (own.layer, own.sync);
    new.groups.clone_from(&own.groups);
    new.line.clone_from(&own.line);
    new.bypassed.clone_from(&own.bypassed);
    new.warp.clone_from(&own.warp);
}
impl Places {
    /// Tells them from others. A stretched clip is the same one in a file as while it
    /// plays, and wherever its recordings are.
    fn seal(&self) -> Result<u64> {
        let Self::Stretched(all) = self else {
            return mark(self);
        };
        mark(&all.iter().map(unmade).collect::<Vec<_>>())
    }
    fn of(track: &mut Track, part: Part) -> Result<Self> {
        Ok(match part {
            Part::Stretched => {
                let own = |c: &Clip| {
                    let mut out = Clip {
                        muted: false,
                        sha256: None,
                        media: PathBuf::new(),
                        right: None,
                        start: 0,
                        offset: 0,
                        frames: 0,
                        fades: None,
                        gain: 1.,
                        props: Default::default(),
                    };
                    lend(c, &mut out);
                    out
                };
                Self::Stretched(track.clips.iter().map(own).collect())
            }
            Part::Notes => {
                let midi = track.midi.as_ref().ok_or("not a MIDI track")?;
                Self::Notes {
                    events: midi.events.clone(),
                    clips: track.clips.clone(),
                    end: track.props.notes_end,
                }
            }
            Part::Clips => {
                let shape = |c: &Clip| Shape {
                    start: c.start,
                    frames: c.frames,
                    layer: c.props.layer,
                    fades: c.fades,
                    groups: c.props.groups.clone(),
                    sync: c.sync_point().map(|at| at - c.start),
                };
                Self::Clips(track.clips.iter().map(shape).collect())
            }
            Part::Automation => {
                let mut lines = Vec::new();
                track.each_line(&mut |line| {
                    lines.push(line.to_vec());
                    Ok(line.to_vec())
                })?;
                Self::Automation(lines)
            }
        })
    }
    fn is_empty(&self) -> bool {
        match self {
            Self::Automation(lines) => lines.is_empty(),
            Self::Clips(clips) => clips.is_empty(),
            Self::Stretched(clips) => clips.is_empty(),
            Self::Notes { events, clips, .. } => clips.is_empty() && events.len() < 2,
        }
    }
    /// Only for a track that still is what was made of these.
    fn put(&self, track: &mut Track) -> Result<()> {
        match self {
            Self::Notes { events, clips, end } => {
                let midi = track.midi.as_mut().ok_or("not a MIDI track")?;
                midi.events = events.clone();
                track.clips.clone_from(clips);
                track.props.notes_end = *end;
            }
            Self::Clips(all) => {
                for (clip, shape) in track.clips.iter_mut().zip(all) {
                    (clip.start, clip.frames) = (shape.start, shape.frames);
                    (clip.props.layer, clip.fades) = (shape.layer, shape.fades);
                    clip.props.groups.clone_from(&shape.groups);
                }
            }
            Self::Stretched(all) => {
                let both = all.iter().zip(&mut track.clips);
                both.for_each(|(from, to)| lend(from, to));
            }
            Self::Automation(lines) => {
                let mut lines = lines.iter();
                track.each_line(&mut |line| {
                    let own = lines.next().filter(|own| own.len() == line.len());
                    Ok(own.ok_or("automation has lost its places")?.clone())
                })?;
            }
        }
        Ok(())
    }
}

impl Track {
    fn usual_timebase(&self) -> Timebase {
        match self.midi {
            Some(_) => Timebase::Ticks,
            None => Timebase::Samples,
        }
    }
    fn home(&mut self, part: Part) -> &mut Option<Box<Home>> {
        match part {
            Part::Clips | Part::Stretched => &mut self.props.clips_home,
            _ => &mut self.props.home,
        }
    }
    /// Takes its homes out, each with the track as it is there, so that both can be changed
    /// alike. Those that are void or from a tempo that is not `known` are gone.
    pub(super) fn take_homes(&mut self, known: impl Fn(u64) -> bool) -> Result<Vec<AtHome>> {
        let mut out = Vec::new();
        for part in [Part::Automation, Part::Clips] {
            let Some(home) = self.home(part).take() else {
                continue;
            };
            let part = home.part();
            if known(home.tempo) && Places::of(self, part)?.seal()? == home.made {
                let mut track = self.clone();
                track.homeless();
                home.places.put(&mut track)?;
                out.push(AtHome { part, home, track });
            }
        }
        Ok(out)
    }
    pub(super) fn give_homes(&mut self, all: Vec<AtHome>) -> Result<()> {
        for mut own in all {
            own.home.places = Places::of(&mut own.track, own.part)?;
            own.home.made = Places::of(self, own.part)?.seal()?;
            *self.home(own.part) = Some(own.home);
        }
        Ok(())
    }
    /// Its homes are all sound, and only the names of files have changed since.
    pub(super) fn seal_homes(&mut self) -> Result<()> {
        for part in [Part::Automation, Part::Clips] {
            if let Some(mut home) = self.home(part).take() {
                home.made = Places::of(self, home.part())?.seal()?;
                *self.home(part) = Some(home);
            }
        }
        Ok(())
    }
    /// The clips that it has at home, with files that it then plays again.
    pub(super) fn at_home(&self) -> impl Iterator<Item = &Clip> {
        let home = self.props.clips_home.iter();
        home.flat_map(|h| match &h.places {
            Places::Stretched(clips) => clips.as_slice(),
            _ => &[],
        })
    }
    pub(super) fn homeless(&mut self) {
        (self.props.home, self.props.clips_home) = (None, None);
    }
}
/// A track as it is in the tempo of a home.
pub(super) struct AtHome {
    part: Part,
    home: Box<Home>,
    pub track: Track,
}
/// The homes that an edit works with, and their tempos.
type Homes = BTreeMap<(usize, Part), (Home, Arc<Tempo>)>;
/// The groups around each clip of each track, and where the clip is.
type Around = Vec<Vec<(Vec<[i128; 4]>, Range<u64>)>>;
impl Session {
    /// The tempo as it is now.
    pub(super) fn tempo_now(&self) -> Result<Tempo> {
        let mut lone = shared::blank(self.sample_rate);
        lone.song = Some(Arc::new(self.gathered()));
        lone.grouping.manual_tempo = self.grouping.manual_tempo;
        lone.grouping
            .tempo_links
            .clone_from(&self.grouping.tempo_links);
        Ok(Tempo::of(&Score::compile(&lone)?, self.sample_rate))
    }
    fn known(&self) -> Result<BTreeMap<u64, Arc<Tempo>>> {
        let all = self.song.iter().flat_map(|s| &s.was);
        all.map(|t| Ok((mark(t)?, t.clone()))).collect()
    }
    /// Whether another tempo takes something of a track along.
    fn goes_along(&self, t: usize) -> bool {
        let track = &self.tracks[t];
        track.frozen.is_none() && (track.midi.is_some() || self.by_ticks(t))
    }
    /// The one form in which tracks are compared: each part at home, with the tempo that
    /// its places are from. Going along with another tempo changes nothing of it.
    pub(super) fn truly(&self, t: usize, now: &Tempo) -> Result<(Track, impl Serialize)> {
        let known = self.known()?;
        let mut out = self.tracks[t].clone();
        let homes = out.take_homes(|n| known.contains_key(&n))?;
        let mut parts = BTreeMap::new();
        if self.goes_along(t) {
            parts.insert(self.part(t), now.heard());
            if out.midi.is_none() {
                parts.insert(self.clips_part(t), now.heard());
            }
        }
        for own in homes {
            own.home.places.put(&mut out)?;
            parts.insert(own.part, known[&own.home.tempo].heard());
        }
        let mut tempos = Vec::new();
        for (part, tempo) in parts {
            if !Places::of(&mut out, part)?.is_empty() {
                tempos.push(tempo);
            }
        }
        // A tempo apart from the tracks makes it format 1, which nobody hears.
        if let Some(midi) = &mut out.midi {
            midi.format = 1;
        }
        for clip in out.clips.iter_mut().filter(|c| c.props.warp.is_some()) {
            *clip = unmade(clip);
        }
        // Clips of notes by ticks say in ticks where they are.
        let ticks = self.by_ticks(t);
        for clip in out.clips.iter_mut().filter(|_| ticks) {
            if let Some(notes) = &mut clip.props.notes {
                notes.unseen();
                (clip.start, clip.offset, clip.frames) = (0, 0, 0);
                let groups = clip.props.groups.iter_mut();
                groups.for_each(|g| (g.start, g.frames) = (0, 0));
            }
        }
        Ok((out, tempos))
    }
    /// The tempo that the places of these tracks are from, and then those of their homes.
    /// Nothing if no tempo changes them.
    pub(super) fn tempos_of(&self, unit: &[usize]) -> Result<Vec<Arc<Tempo>>> {
        if !unit.iter().any(|&t| self.goes_along(t)) {
            return Ok(vec![]);
        }
        let mut out = vec![Arc::new(self.tempo_now()?)];
        for (n, tempo) in self.known()? {
            let has = |h: &Option<Box<Home>>| h.as_ref().is_some_and(|h| h.tempo == n);
            let has = |t: &usize| {
                let props = &self.tracks[*t].props;
                has(&props.home) || has(&props.clips_home)
            };
            if unit.iter().any(has) {
                out.push(tempo);
            }
        }
        Ok(out)
    }
    /// Without homes that are void, as others could not tell what those are.
    pub(super) fn tidy_homes(&self, t: usize, edit: impl Fn(&Track) -> Track) -> Result<Track> {
        let known = self.known()?;
        let mut out = self.tracks[t].clone();
        let mut homes = out.take_homes(|n| known.contains_key(&n))?;
        out = edit(&out);
        for own in &mut homes {
            own.track = edit(&own.track);
        }
        out.give_homes(homes)?;
        Ok(out)
    }
    /// Takes tracks with their homes along from these tempos, see `tempos_of`, to the one
    /// here.
    pub(super) fn bring(
        &mut self,
        tracks: &mut Vec<Track>,
        tempos: &[Arc<Tempo>],
        (project, pool): (&Path, &mut MediaPool),
    ) -> Result<()> {
        let Some((from, was)) = tempos.split_first() else {
            return Ok(());
        };
        // Scores with a tempo of their own only take these.
        for midi in tracks.iter_mut().filter_map(|t| t.midi.as_mut()) {
            midi.format = 1;
        }
        let mut was = was.to_vec();
        if from.heard() != self.tempo_now()?.heard() {
            let mut old = shared::blank(self.sample_rate);
            let signs = from.changes.iter();
            let signs = signs.map(|c| song::sign(c.0, 0x51, c.1.to_be_bytes()[1..].to_vec()));
            old.tracks = std::mem::take(tracks);
            for track in &mut old.tracks {
                track.props.mark = tracks::Mark::fresh();
            }
            old.grouping.tempo_links.clone_from(&from.links);
            old.song = Some(Arc::new(Song {
                start: from.start,
                ppq: from.ppq,
                events: signs.collect(),
                spread: vec![],
                was,
            }));
            let mut new = old.clone();
            let mut song = self.gathered();
            song.ppq = self.ppq().unwrap_or(from.ppq);
            song.was = old.song.iter().flat_map(|s| s.was.clone()).collect();
            new.grouping.manual_tempo = self.grouping.manual_tempo;
            new.grouping
                .tempo_links
                .clone_from(&self.grouping.tempo_links);
            new.put_song(song)?;
            new.settle_in(Some(&old), project, pool)?;
            was = new.song.iter().flat_map(|s| s.was.clone()).collect();
            *tracks = new.tracks;
        }
        if was.is_empty() {
            return Ok(());
        }
        if self.song.is_none() {
            let mut song = self.gathered();
            song.ppq = self.ppq().unwrap_or(from.ppq);
            self.put_song(song)?;
        }
        if let Some(own) = &mut self.song {
            let own = Arc::make_mut(own);
            was.retain(|t| !own.was.contains(t));
            own.was.extend(was);
        }
        Ok(())
    }
    /// The main lane of a track, which says what counts for all of its lanes and sides.
    fn main_lane(&self, track: usize) -> &Track {
        let own = &self.tracks[track];
        let first = own.take.and_then(|take| {
            let mut all = self.tracks.iter();
            all.find(|t| t.take.is_some_and(|t| (t.group, t.lane) == (take.group, 0)))
        });
        first.unwrap_or(own)
    }
    /// The Elastic Audio of a track, and whether it is made while it plays. Playlists have
    /// that of their track.
    pub(super) fn elastic(&self, track: usize) -> (Option<Elastic>, bool) {
        let own = match self.is_aside(track) {
            true => self.main_lane(track),
            false => &self.tracks[track],
        };
        (own.props.elastic, own.props.real_time)
    }
    pub fn timebase(&self, track: usize) -> Timebase {
        let own = self.main_lane(track);
        own.props.timebase.unwrap_or(own.usual_timebase())
    }
    pub(super) fn by_ticks(&self, track: usize) -> bool {
        self.timebase(track) == Timebase::Ticks
    }
    /// Nothing moves by that. It counts for the next change of tempo.
    pub fn set_timebase(&mut self, tracks: &BTreeSet<usize>, to: Timebase) -> Result<()> {
        self.staged(|doc| {
            let of = |i: &usize| doc.tracks.get(*i).and_then(|t| t.take).map(|t| t.group);
            let groups = tracks.iter().filter_map(of).collect::<BTreeSet<_>>();
            for (i, track) in doc.tracks.iter_mut().enumerate() {
                let lane = track.take.filter(|t| groups.contains(&t.group));
                if lane.is_none() && !tracks.contains(&i) {
                    continue;
                }
                track.thawed()?;
                let main = lane.is_none_or(|t| t.lane == 0);
                let own = Some(to).filter(|to| main && *to != track.usual_timebase());
                track.props.timebase = own;
                track.homeless();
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
    /// time. Clips that are stretched need `settle_in`.
    pub fn settle(&mut self, before: Option<&Self>) -> Result<()> {
        self.settle_by(before, None)
    }
    /// The same with the recordings of an open session. What is stretched is made while it
    /// plays, also on tracks that write it into files. `to_render` tells of those.
    pub fn settle_in(
        &mut self,
        before: Option<&Self>,
        project: &Path,
        pool: &mut MediaPool,
    ) -> Result<()> {
        self.settle_by(before, Some((project, pool)))
    }
    /// The recordings of all clips that are stretched once the tempo changes.
    fn to_stretch(&self) -> BTreeMap<&Path, Option<&str>> {
        let own = |t: &usize| {
            let free = self.tracks[*t].frozen.is_none();
            self.elastic(*t).0.is_some() && self.by_ticks(*t) && free
        };
        let clips = (0..self.tracks.len()).filter(own);
        let clips = clips.flat_map(|t| &self.tracks[t].clips);
        fn files(clip: &Clip) -> Vec<(&Path, Option<&str>)> {
            match &clip.props.warp {
                Some(warp) => warp.files().chain(warp.cut_files()).collect(),
                None => clip.files().collect(),
            }
        }
        clips.flat_map(files).collect()
    }
    /// Whether a change of tempo has all that it needs of the recordings.
    pub fn stretch_ready(&self, project: &Path, pool: &MediaPool) -> bool {
        let known = |path: &&Path| pool.is_searched(&parent(project).join(path), self.sample_rate);
        self.to_stretch().keys().all(known)
    }
    /// Reads and searches them, which is nothing for a window. `stop` ends it.
    pub fn prepare_stretch(
        &self,
        project: &Path,
        pool: &mut MediaPool,
        stop: &AtomicBool,
    ) -> Result<()> {
        for (path, hash) in self.to_stretch() {
            if stop.load(Relaxed) {
                return Err(Cancelled.into());
            }
            let full = parent(project).join(path);
            let full = full
                .canonicalize()
                .map_err(|e| format!("{}: {e}", full.display()))?;
            let audio = pool.open(full, self.sample_rate, hash, true)?;
            pool.begins(&audio, self.sample_rate, stop)?;
        }
        Ok(())
    }
    /// Clips of tracks by ticks that wait for `process_clips` to write their files.
    pub fn to_render(&self) -> Vec<(usize, usize)> {
        let waits = |t: &usize| {
            let (how, real_time) = self.elastic(*t);
            how.is_some() && !real_time && self.by_ticks(*t) && self.tracks[*t].frozen.is_none()
        };
        let tracks = (0..self.tracks.len()).filter(waits);
        let clips = tracks.flat_map(|t| self.elastic_clips(t));
        let live = |&(t, c): &(usize, usize)| self.tracks[t].clips[c].stretched().is_some();
        clips.filter(live).collect()
    }
    /// The tempo before an edit and the one now, if they are not heard alike.
    fn other_tempo(&self, before: &Self) -> Result<Option<(Score, Score)>> {
        // Most edits leave the tempo alone.
        if before.sample_rate == self.sample_rate && before.says_tempo(self) {
            return Ok(None);
        }
        let (old, new) = (Score::compile(before)?, Score::compile(self)?);
        let other = (old.start(), old.tempos()) != (new.start(), new.tempos())
            || ((old.interpolates() || new.interpolates())
                && before.grouping.tempo_links != self.grouping.tempo_links);
        Ok(other.then_some((old, new)))
    }
    /// Whether `settle_in` takes tracks along with another tempo.
    pub fn changes_tempo(&self, before: &Self) -> Result<bool> {
        Ok(self.other_tempo(before)?.is_some())
    }
    fn settle_by(
        &mut self,
        before: Option<&Self>,
        media: Option<(&Path, &mut MediaPool)>,
    ) -> Result<()> {
        let Some(before) = before else {
            return self.settle_note_clips(None);
        };
        self.check_manual_map(before)?;
        // Those have other bars by now than at home.
        let mut placed = BTreeSet::new();
        for (t, track) in self.tracks.iter_mut().enumerate() {
            if std::mem::take(&mut track.props.placed.0) {
                track.homeless();
                placed.insert(t);
            }
        }
        if let Some((old, new)) = self.other_tempo(before)? {
            let mut doc = self.clone();
            doc.retime(before, &placed, (&old, &new), media)?;
            *self = doc;
        } else {
            self.settle_note_clips(Some(before))?;
        }
        self.leave_homes(before)
    }
    /// An edit after which stretched clips sound as before, so they keep their home.
    pub(super) fn stay_at_home<R>(
        &mut self,
        edit: impl FnOnce(&mut Self) -> Result<R>,
    ) -> Result<R> {
        let seal = |track: &mut Track| Places::of(track, Part::Stretched)?.seal();
        let mut own = Vec::new();
        for (t, track) in self.tracks.iter_mut().enumerate() {
            let made = track.props.clips_home.as_ref().map(|h| h.made);
            if track.at_home().next().is_some() && made == Some(seal(track)?) {
                own.push(t);
            }
        }
        let done = edit(self)?;
        for t in own {
            let made = seal(&mut self.tracks[t])?;
            self.tracks[t]
                .props
                .clips_home
                .iter_mut()
                .for_each(|h| h.made = made);
        }
        Ok(done)
    }
    /// Gives up homes that an edit has made void, and tempos that are nobody's home.
    fn leave_homes(&mut self, before: &Self) -> Result<()> {
        let mut used = BTreeSet::new();
        for t in 0..self.tracks.len() {
            let parts = [self.part(t), self.clips_part(t)];
            let track = &mut self.tracks[t];
            if track.props.home.is_none() && track.props.clips_home.is_none() {
                continue;
            }
            let same = before.tracks.contains(track);
            for part in parts {
                let Some(made) = track.home(part).as_ref().map(|h| h.made) else {
                    continue;
                };
                if !same && made != Places::of(track, part)?.seal()? {
                    *track.home(part) = None;
                }
                used.extend(track.home(part).as_ref().map(|h| h.tempo));
            }
        }
        if let Some(song) = &mut self.song {
            let mut keep = Vec::new();
            for tempo in &song.was {
                keep.push(used.remove(&mark(tempo)?));
            }
            if keep.contains(&false) {
                let mut keep = keep.into_iter();
                let song = Arc::make_mut(song);
                song.was.retain(|_| keep.next() == Some(true));
            }
        }
        Ok(())
    }
    /// What `TrackProps::home` is for on this track.
    fn part(&self, t: usize) -> Part {
        match self.tracks[t].midi.is_some() && !self.by_ticks(t) {
            true => Part::Notes,
            false => Part::Automation,
        }
    }
    /// What `TrackProps::clips_home` is for.
    fn clips_part(&self, t: usize) -> Part {
        match self.elastic(t).0 {
            Some(_) => Part::Stretched,
            None => Part::Clips,
        }
    }
    /// Whether the tempo is written in both in the very same way.
    pub fn says_tempo(&self, other: &Self) -> bool {
        fn said(doc: &Session) -> impl Iterator<Item = (u64, &[u8])> {
            let song = doc.song.iter().flat_map(|s| &s.events);
            let midi = doc.tracks.iter().filter_map(|t| t.midi.as_ref());
            let all = song.chain(midi.flat_map(|m| m.events.iter()));
            let all = all.filter(|e| e.meta == Some(0x51));
            all.map(|e| (e.tick, &e.data[..]))
        }
        let start = |doc: &Self| doc.song.as_ref().map(|s| (s.start, s.ppq));
        self.manual_tempo() == other.manual_tempo()
            && self.grouping.tempo_links == other.grouping.tempo_links
            && start(self) == start(other)
            && said(self).eq(said(other))
    }
    /// Meter edits may consolidate track events into the song. Compare
    /// by tick, retaining the order of all simultaneous tempo changes.
    pub(super) fn check_manual_map(&self, before: &Session) -> Result<()> {
        if self.manual_tempo().is_none() || before.manual_tempo().is_none() {
            return Ok(());
        }
        if self.grouping.tempo_links != before.grouping.tempo_links {
            return self.require_conductor();
        }
        if self.ppq() == before.ppq() && self.says_tempo(before) {
            return Ok(());
        }
        fn tempos(doc: &Session) -> Vec<(u64, &[u8])> {
            let song = doc.song.iter().flat_map(|s| &s.events);
            let midi = doc.tracks.iter().filter_map(|t| t.midi.as_ref());
            let mut tempos = song
                .chain(midi.flat_map(|m| m.events.iter()))
                .filter(|e| e.meta == Some(0x51))
                .map(|e| (e.tick, e.data.as_slice()))
                .collect::<Vec<_>>();
            tempos.sort_by_key(|t| t.0);
            tempos
        }
        let fixed = tempos(before);
        if fixed != tempos(self) || (!fixed.is_empty() && self.ppq() != before.ppq()) {
            return self.require_conductor();
        }
        Ok(())
    }
    /// Takes all tracks from one tempo to another.
    fn retime(
        &mut self,
        before: &Self,
        placed: &BTreeSet<usize>,
        (old, new): (&Score, &Score),
        mut media: Option<(&Path, &mut MediaPool)>,
    ) -> Result<()> {
        let mut parts = Vec::new();
        for t in 0..self.tracks.len() {
            let track = &self.tracks[t];
            let known = before.tracks.iter().any(|o| o.is(track));
            let holds = track.midi.is_some() || self.by_ticks(t);
            if !holds || placed.contains(&t) || track.frozen.is_some() {
                continue;
            }
            if !known {
                self.tracks[t].homeless();
                continue;
            }
            parts.push((t, self.part(t)));
            if track.midi.is_none() {
                parts.push((t, self.clips_part(t)));
            }
        }
        // Tracks may hold the tempo in events of their own, which do not go along with it.
        if self.song.is_none()
            && !parts.is_empty()
            && self.manual_tempo().is_none()
            && before.manual_tempo().is_none()
        {
            self.put_song(self.gathered())?;
        }
        let around = |doc: &Self| -> Around {
            let one = |c: &Clip| (c.corners(), c.start..c.end());
            let all = doc.tracks.iter();
            all.map(|t| t.clips.iter().map(one).collect()).collect()
        };
        let was = around(self);
        let mut known = BTreeMap::new();
        for tempo in self.song.iter().flat_map(|s| &s.was) {
            known.insert(mark(tempo)?, tempo.clone());
        }
        let last = Arc::new(Tempo::of(old, before.sample_rate));
        known.insert(mark(&last)?, last.clone());
        let now = Tempo::of(new, self.sample_rate);
        let to = now.clock()?;
        // All go home first, as the clips of notes change the groups of others too.
        let mut homes = Homes::new();
        for &(t, part) in &parts {
            homes.insert((t, part), self.go_home(t, part, &known, &last)?);
        }
        // Each tempo that is a home is read once.
        let bends = homes.keys().any(|h| h.1 == Part::Stretched);
        let mut ways = Ways::new();
        for (_, tempo) in homes.values() {
            if let Entry::Vacant(own) = ways.entry(Arc::as_ptr(tempo)) {
                let back = **tempo == now;
                own.insert(Course::new(tempo.clock()?, &to, back, bends)?);
            }
        }
        let way = |tempo: &Arc<Tempo>| &ways[&Arc::as_ptr(tempo)];
        for (&(t, _), (_, tempo)) in homes.iter().filter(|h| h.0.1 == Part::Notes) {
            let own = Score::timed(self, way(tempo).from.clone(), t..t + 1)?;
            self.hold_sheet(t, &own, new)?;
            self.tracks[t].props.sheet_rules = true;
        }
        self.settle_note_clips(Some(before))?;
        // Where clips of audio are at home.
        let mut first = BTreeMap::new();
        for (&(t, part), (home, tempo)) in homes.iter().filter(|h| h.0.1 != Part::Notes) {
            let from = &way(tempo).from;
            let go = |frame: u64| there(from, &to, frame);
            let track = &mut self.tracks[t];
            home.places.put(track)?;
            if part != Part::Automation {
                first.insert(t, track.clips.iter().map(Clip::corners).collect::<Vec<_>>());
            }
            match part {
                Part::Clips => shift_clips(&mut track.clips, &go)?,
                Part::Stretched => {}
                _ => track.each_line(&mut |line| shift_line(line, &go))?,
            }
        }
        // Once all sides are at home.
        let mut done = BTreeSet::new();
        for (&(t, _), (_, tempo)) in homes.iter().filter(|h| h.0.1 == Part::Stretched) {
            for c in 0..self.tracks[t].clips.len() {
                if way(tempo).back || done.contains(&(t, c)) {
                    continue;
                }
                let media = media.as_mut().map(|(path, pool)| (*path, &mut **pool));
                done.extend(self.bend((t, c), way(tempo), media)?);
            }
        }
        for (&(t, _), (home, _)) in homes.iter().filter(|h| way(&h.1.1).back) {
            // It is back, with the clips of its notes as they were too.
            home.places.put(&mut self.tracks[t])?;
        }
        self.place_groups(&was, &first, &homes, &ways)?;
        let mut kept = false;
        for ((t, part), (mut home, tempo)) in homes {
            let track = &mut self.tracks[t];
            if !way(&tempo).back && !home.places.is_empty() {
                home.made = Places::of(track, part)?.seal()?;
                kept |= Arc::ptr_eq(&tempo, &last);
                *track.home(part) = Some(Box::new(home));
            }
        }
        if kept && self.song.is_none() {
            // Manual Tempo leaves every MIDI event on its original track.
            // Only create a song if a track needs retiming history.
            self.song = Some(Arc::new(Song {
                ppq: self.ppq().unwrap_or(960),
                start: 0,
                events: vec![],
                spread: vec![],
                was: vec![],
            }));
            for midi in self.tracks.iter_mut().filter_map(|t| t.midi.as_mut()) {
                midi.format = 1;
            }
        }
        if let Some(song) = self.song.as_mut().filter(|_| kept)
            && !song.was.contains(&last)
        {
            Arc::make_mut(song).was.push(last);
        }
        Ok(())
    }
    /// Puts a part of a track back to its home, or makes one of what it has in the last
    /// tempo.
    fn go_home(
        &mut self,
        t: usize,
        part: Part,
        known: &BTreeMap<u64, Arc<Tempo>>,
        last: &Arc<Tempo>,
    ) -> Result<(Home, Arc<Tempo>)> {
        let track = &mut self.tracks[t];
        let places = Places::of(track, part)?;
        if let Some(home) = track.home(part).take()
            && let Some(tempo) = known.get(&home.tempo)
            && home.made == places.seal()?
        {
            home.places.put(track)?;
            return Ok((*home, tempo.clone()));
        }
        let home = Home {
            tempo: mark(last)?,
            places,
            made: 0,
        };
        Ok((home, last.clone()))
    }
    /// Groups come last, once all of their clips are in place. `was` is from before, and
    /// `first` has clips of audio at home. Every clip of a group gets the same place for
    /// it, but for those that stay where they were.
    fn place_groups(
        &mut self,
        was: &Around,
        first: &BTreeMap<usize, Vec<Vec<[i128; 4]>>>,
        homes: &Homes,
        ways: &Ways,
    ) -> Result<()> {
        struct Member {
            at: (usize, usize),
            old: [i128; 4],
            was: Range<u64>,
        }
        let near = |a: i128, b: i128| a.abs_diff(b) <= u128::from(self.sample_rate / 100);
        let mut all = BTreeMap::<(usize, u32), Vec<Member>>::new();
        for (t, track) in self.tracks.iter().enumerate() {
            let moves = first.contains_key(&t) || track.midi.is_some();
            if !moves || was[t].len() != track.clips.len() {
                continue;
            }
            for (c, (clip, (corners, span))) in track.clips.iter().zip(&was[t]).enumerate() {
                let groups = clip.props.groups.iter().zip(corners).enumerate();
                for (depth, (group, &old)) in groups {
                    all.entry((depth, group.id)).or_default().push(Member {
                        at: (t, c),
                        old,
                        was: span.clone(),
                    });
                }
            }
        }
        let mut places = BTreeMap::<(usize, usize), Vec<[i128; 4]>>::new();
        for ((depth, _), mut members) in all {
            members.sort_by_key(|m| m.old[0]);
            // Copies can share a number, and are told apart by time.
            for own in members.chunk_by(|a, b| near(a.old[0], b.old[0])) {
                let Some(audio) = own.iter().find(|m| first.contains_key(&m.at.0)) else {
                    continue;
                };
                let (t, c) = audio.at;
                let clips = |t| {
                    homes
                        .get(&(t, Part::Clips))
                        .or(homes.get(&(t, Part::Stretched)))
                };
                let (_, tempo) = clips(t).ok_or("unknown track")?;
                let way = &ways[&Arc::as_ptr(tempo)];
                let home = first[&t][c][depth];
                let mut place = home;
                let back = own.iter().all(|m| {
                    let notes = homes.get(&(m.at.0, Part::Notes));
                    let mut homes = clips(m.at.0).into_iter().chain(notes);
                    homes.all(|(_, tempo)| ways[&Arc::as_ptr(tempo)].back)
                });
                if !back {
                    for at in &mut place {
                        if let Ok(frame) = u64::try_from(*at) {
                            *at = there(&way.from, way.to, frame)?.into();
                        }
                    }
                    // Audio keeps its length, so a group reaches from its first clip to
                    // the end of its last one if it did so before.
                    let clip = |m: &Member| &self.tracks[m.at.0].clips[m.at.1];
                    let start = own.iter().map(|m| (m.was.start, clip(m).start)).min();
                    let end = own.iter().map(|m| m.was.end).max();
                    let last = own.iter().map(|m| clip(m).end()).max();
                    if start.is_some_and(|s| near(s.0.into(), audio.old[0])) {
                        let start = own.iter().map(|m| clip(m).start).min();
                        place[0] = start.unwrap_or_default().into();
                    }
                    if end.is_some_and(|end| near(end.into(), audio.old[1])) {
                        place[1] = last.unwrap_or_default().into();
                    }
                    // A full pass can begin and end with the group.
                    for n in [0, 1] {
                        if home[2] == home[n] {
                            place[2] = place[n];
                        }
                    }
                }
                for m in own {
                    let corners = || self.tracks[m.at.0].clips[m.at.1].corners();
                    places.entry(m.at).or_insert_with(corners)[depth] = place;
                }
            }
        }
        for ((t, c), corners) in places {
            self.tracks[t].clips[c].put_corners(&corners)?;
        }
        Ok(())
    }
}
impl Session {
    /// Stretches a clip, and those that go with it on other sides, so that every sound has
    /// the bar and beat in one tempo that it had in the other. Returns what has changed.
    fn bend(
        &mut self,
        own: (usize, usize),
        way: &Course,
        media: Option<(&Path, &mut MediaPool)>,
    ) -> Result<Vec<(usize, usize)>> {
        let all = self.sides_of(own).unwrap_or_else(|_| vec![own]);
        let clip = &self.tracks[own.0].clips[own.1];
        let named = format!("{} on {}", clip.title(), self.tracks[own.0].name);
        let go = |frame: u64| there(&way.from, way.to, frame);
        let (start, end) = (clip.start, clip.end());
        let (new, last) = (go(start)?, go(end)?);
        let inside = &way.turns[way.turns.partition_point(|t| *t < start)..];
        let inside = &inside[..inside.partition_point(|t| *t < end)];
        // Warp lines join markers with straight segments. Split only where
        // the integrated midpoint differs by more than two source samples.
        let mut curved = Vec::new();
        if !way.from.links.is_empty() || !way.to.links.is_empty() {
            let mut previous = start;
            for edge in inside.iter().copied().chain([end]) {
                refine(previous, edge, &go, &mut curved)?;
                previous = edge;
            }
        }
        let by = new.wrapping_sub(start);
        let same = |frame: u64, to: u64| to.wrapping_sub(frame) == by;
        let straight = |b: &u64| go(*b).is_ok_and(|to| same(*b, to));
        let whole = same(end, last) && inside.iter().chain(&curved).all(straight);
        if whole {
            for (t, c) in &all {
                self.tracks[*t].clips[*c].start = new;
            }
            return Ok(all);
        }
        let (project, pool) = media.ok_or("open the session to stretch its clips")?;
        // As places of its file, from where the session begins.
        let file = clip.offset as i64;
        let zero = file - start as i64;
        let ahead = go(0)? as i64;
        let goes = |at: i64| {
            let to = match u64::try_from(at - zero) {
                Ok(frame) => go(frame).map_or(i64::MAX / 4, |f| f as i64),
                Err(_) => ahead + at - zero,
            };
            to - new as i64 + file
        };
        let turns = if curved.is_empty() {
            &way.turns
        } else {
            curved.extend_from_slice(&way.turns);
            curved.sort_unstable();
            &curved
        };
        let bend = Bend {
            start: new,
            goes: &goes,
            zero,
            turns,
            sounds: &[],
        };
        let bent = self.bend_clip(project, pool, own, bend);
        bent.map_err(|e| format!("{named} cannot follow the tempo: {e}"))?;
        Ok(all)
    }
}
/// Each split halves a finite interval. This runs only while editing a clip.
fn refine(a: u64, b: u64, go: &impl Fn(u64) -> Result<u64>, out: &mut Vec<u64>) -> Result<()> {
    if b - a < 2 {
        return Ok(());
    }
    let mid = a + (b - a) / 2;
    let first = go(a)?;
    let last = go(b)?;
    let ahead = u128::from(last.saturating_sub(first)) * u128::from(mid - a) / u128::from(b - a);
    if go(mid)?.abs_diff(first + ahead as u64) > 2 {
        out.push(mid);
        refine(a, mid, go, out)?;
        refine(mid, b, go, out)?;
    }
    Ok(())
}
/// From the clock of a home to that of now, with the frames of the home where either of
/// them changes its tempo, in order.
struct Course<'a> {
    from: Clock,
    to: &'a Clock,
    /// None where nothing is stretched.
    turns: Vec<u64>,
    /// Both are the same tempo.
    back: bool,
}
/// Those of all homes.
type Ways<'a> = BTreeMap<*const Tempo, Course<'a>>;
impl<'a> Course<'a> {
    fn new(from: Clock, to: &'a Clock, back: bool, bends: bool) -> Result<Self> {
        let frames = |clock: &Clock| {
            let ticks = clock.segments.iter().map(|s| i128::from(s.0) * 2);
            let frames = ticks.map(|tick| clock.frame_at(tick, 2));
            frames
                .filter_map(Result::transpose)
                .collect::<Result<Vec<_>>>()
        };
        let mut turns = Vec::new();
        if bends && !back {
            turns = frames(&from)?;
            for frame in frames(to)? {
                turns.push(there(to, &from, frame)?);
            }
        }
        turns.sort_unstable();
        turns.dedup();
        Ok(Self {
            from,
            to,
            turns,
            back,
        })
    }
}
/// No two points may come to one frame that were apart.
pub(super) fn shift_line(line: &[u64], go: &impl Fn(u64) -> Result<u64>) -> Result<Vec<u64>> {
    let mut out = Vec::<u64>::with_capacity(line.len());
    for (n, &frame) in line.iter().enumerate() {
        let least = n.checked_sub(1).map_or(0, |last| {
            let apart = u64::from(line[last] < frame);
            out[last] + apart
        });
        out.push(go(frame)?.max(least));
    }
    Ok(out)
}
/// Every clip goes with its sync point or its start. Crossfades stay as long as they were,
/// or go if there is too little left for them.
fn shift_clips(clips: &mut [Clip], go: &impl Fn(u64) -> Result<u64>) -> Result<()> {
    let was = clips.to_vec();
    let pairs = |all: &[Clip]| {
        let mut order = (0..all.len()).collect::<Vec<_>>();
        order.sort_by_key(|&n| (all[n].start, n));
        let mut out = Vec::new();
        for (i, &a) in order.iter().enumerate() {
            let later = order[i + 1..].iter().copied();
            let later = later.take_while(|&b| all[b].start < all[a].end());
            out.extend(
                later
                    .filter(|&b| all[b].end() > all[a].start)
                    .map(|b| (a, b)),
            );
        }
        out
    };
    for clip in clips.iter_mut() {
        let point = clip.sync_point().unwrap_or(clip.start);
        clip.start = go(point)?
            .checked_sub(point - clip.start)
            .ok_or("a clip would lie before the session")?;
        let end = clip.start.checked_add(clip.frames);
        end.ok_or("clips exceed the timeline")?;
    }
    for (a, b) in pairs(&was) {
        let meets = |all: &[Clip]| clips::hands_over(&all[a], &all[b]);
        if !meets(&was) || meets(clips) {
            continue;
        }
        let Some((mut out, mut rise)) = clips[a].fades.zip(clips[b].fades) else {
            continue;
        };
        let wanted = clips[b].start.saturating_add(out.fade_out);
        let frames = wanted.checked_sub(clips[a].start).filter(|&n| {
            let sync = clips[a].sync_point().map(|at| at - clips[a].start);
            let room = out.fade_in.saturating_add(out.fade_out);
            n <= clips[a].frames && n >= room && sync.is_none_or(|sync| sync < n)
        });
        if let Some(frames) = frames {
            clips[a].frames = frames;
            out.end = clips[a].offset + frames;
        } else {
            (out.fade_out, rise.fade_in) = (0, 0);
        }
        (clips[a].fades, clips[b].fades) = (Some(out), Some(rise));
    }
    let now = pairs(clips);
    stack(clips, &was, &now);
    Ok(())
}
/// Gives clips that overlap now layers: who covered whom before still does, those that
/// played together still do, and of two that have just met the later one covers.
fn stack(clips: &mut [Clip], was: &[Clip], pairs: &[(usize, usize)]) {
    // Clips that play together share a place in the order.
    let mut one = (0..clips.len()).collect::<Vec<_>>();
    fn find(one: &mut [usize], n: usize) -> usize {
        let mut root = n;
        while one[root] != root {
            root = one[root];
        }
        one[n] = root;
        root
    }
    let met = |a: usize, b: usize| {
        was[a].overlaps(&(was[b].start..was[b].end())) && !clips::hands_over(&was[a], &was[b])
    };
    let layer = |n: usize| was[n].props.layer;
    let apart = pairs.iter().copied();
    let apart = apart.filter(|&(a, b)| !clips::joined(&clips[a], &clips[b]));
    let (old, new) = apart.partition::<Vec<_>, _>(|&(a, b)| met(a, b) || met(b, a));
    for &(a, b) in old.iter().filter(|p| layer(p.0) == layer(p.1)) {
        let (a, b) = (find(&mut one, a), find(&mut one, b));
        one[a] = b;
    }
    // Those that each one covers.
    let mut below = vec![BTreeSet::new(); clips.len()];
    for &(a, b) in old.iter().filter(|p| layer(p.0) != layer(p.1)) {
        let (low, high) = if layer(a) < layer(b) { (a, b) } else { (b, a) };
        let (low, high) = (find(&mut one, low), find(&mut one, high));
        below[high].insert(low);
    }
    for &(a, b) in &new {
        let (a, b) = (find(&mut one, a), find(&mut one, b));
        // Unless the earlier one covers it by way of others, as it did before.
        let (mut seen, mut open) = (BTreeSet::new(), vec![a]);
        while let Some(n) = open.pop() {
            if seen.insert(n) {
                open.extend(&below[n]);
            }
        }
        if !seen.contains(&b) {
            below[b].insert(a);
        }
    }
    // From the lowest on, each above all that it covers.
    let mut ready = vec![None::<i64>; clips.len()];
    for n in 0..one.len() {
        let mut open = vec![find(&mut one, n)];
        while let Some(&top) = open.last() {
            let waits = below[top].iter().copied().filter(|&n| ready[n].is_none());
            let waits = waits.collect::<Vec<_>>();
            if waits.is_empty() || ready[top].is_some() {
                let least = below[top].iter().filter_map(|&n| ready[n]).max();
                let own = i64::from(layer(top));
                ready[top] = Some(own.max(least.map_or(own, |n| n + 1)));
                open.pop();
            } else {
                open.extend(waits);
            }
        }
    }
    let layers = (0..one.len()).map(|n| ready[find(&mut one, n)].unwrap_or(0));
    let layers = layers.collect::<Vec<_>>();
    // Without room above they are numbered anew in the same order.
    let order = layers.iter().copied().collect::<BTreeSet<_>>();
    let full = order.last().is_some_and(|n| i32::try_from(*n).is_err());
    for (clip, n) in clips.iter_mut().zip(layers) {
        let n = if full {
            order.range(..n).count() as i64
        } else {
            n
        };
        clip.props.layer = i32::try_from(n).unwrap_or(i32::MAX);
    }
}
