//! The Beat Detective window. It finds the beats in the selection, shows them
//! as lines in the tracks and cuts clips there.
use super::*;
use brotools_engine::{
    Attack, ChordBeat, Clip, Emphasis, Line, Meter, Passage, Pulse, Transient, Triggers,
};
use edits::Command;
use rulers::Bars;
use skin::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    sync::atomic::AtomicBool,
    thread,
};

pub(super) const NAME: &str = "Beat Detective";
const SIZE: egui::Vec2 = vec2(660., 240.);
const CHANGED: &str =
    "The selection, its contents or the kind of analysis changed. Click Analyze again.";
const MODES: [&str; 5] = [
    "Bar|Beat Marker Generation",
    "Groove Template Extraction",
    "Clip Separation",
    "Clip Conform",
    "Edit Smoothing",
];
const EMPHASES: [(Emphasis, &str); 3] = [
    (Emphasis::High, "High Emphasis"),
    (Emphasis::Low, "Low Emphasis"),
    (Emphasis::Full, "Enhanced Resolution"),
];
const CHORDS: [(ChordBeat, &str); 6] = [
    (ChordBeat::First, "First Note"),
    (ChordBeat::Last, "Last Note"),
    (ChordBeat::Loudest, "Loudest Note"),
    (ChordBeat::Average, "Average Location"),
    (ChordBeat::Highest, "Highest Note"),
    (ChordBeat::Lowest, "Lowest Note"),
];
const PULSES: [(Pulse, &str, f32); 3] = [
    (Pulse::Bar, "Bars", 3.),
    (Pulse::Beat, "Beats", 2.),
    (Pulse::SubBeat, "Sub-Beats", 1.),
];

/// A recording as it lies on the timeline: its files and channel, and how far
/// it is behind its own start. Ones that are stretched in other ways are others.
type Tape = (
    PathBuf,
    Option<PathBuf>,
    Option<u8>,
    i128,
    Option<brotools_engine::Stretched>,
);
/// From where to where one plays, as long as it goes on, however many clips it
/// is cut into. Ones that play at the same time stand each for itself.
type Stretch = (Range<u64>, Tape);

struct BeatArea {
    tracks: BTreeSet<usize>,
    range: Range<u64>,
}
/// What an analysis goes by.
#[derive(Clone, PartialEq)]
struct Source {
    path: PathBuf,
    range: Range<u64>,
    how: Emphasis,
    /// What is heard on each track, whatever its name and place.
    tracks: BTreeMap<u64, Vec<Stretch>>,
    notes: Option<Vec<Attack>>,
    chords: Option<(Passage, ChordBeat)>,
}
impl Source {
    fn attacks(&self, doc: &Session) -> Result<Vec<Attack>> {
        let tracks = doc
            .tracks
            .iter()
            .enumerate()
            .filter_map(|(i, t)| {
                (t.midi.is_some()
                    && t.frozen.is_none()
                    && self.tracks.contains_key(&t.props.mark.id()?))
                .then_some(i)
            })
            .collect::<BTreeSet<_>>();
        if tracks.is_empty() {
            return Ok(vec![]);
        }
        let (passage, how) = self.chords.as_ref().ok_or("Select a MIDI chord rule")?;
        Ok(passage.chords(doc.note_attacks(&tracks, &self.range)?, *how))
    }
    /// Whether all its tracks still play the same there.
    fn holds(&self, doc: &Session) -> bool {
        self.notes
            .as_ref()
            .is_none_or(|before| self.attacks(doc).is_ok_and(|now| now == *before))
            && self.tracks.iter().all(|(id, own)| {
                let track = |t: &&brotools_engine::Track| t.props.mark.id() == Some(*id);
                let now = doc.tracks.iter().find(track);
                now.is_some_and(|t| self.notes.is_some() || playing(t, &self.range) == *own)
            })
    }
}
struct Job {
    source: Source,
    /// The state of the session that it was last seen to fit.
    seen: u64,
    /// Nobody waits for it any more.
    gone: Arc<AtomicBool>,
    work: Option<thread::JoinHandle<std::result::Result<Vec<Transient>, String>>>,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.gone.store(true, Relaxed);
    }
}
/// What the window does.
#[derive(Clone, Copy, Default, PartialEq)]
enum Mode {
    #[default]
    Separate,
    /// The session's bars and tempos go by the beats.
    Mark,
    /// The feel of the beats becomes a template.
    Groove,
    Conform,
    Smooth,
}
/// A clip as it was cut: its recording and channel, where it begins there, how
/// long it is and where it lies.
type Piece = (
    PathBuf,
    Option<PathBuf>,
    Option<u8>,
    [u64; 3],
    Option<brotools_engine::Stretched>,
);
fn pieces(track: &brotools_engine::Track, range: &Range<u64>) -> BTreeSet<Piece> {
    let clips = track.clips.iter();
    let inside = clips.filter(|c| c.start < range.end && range.start < c.start + c.frames);
    inside.map(piece).collect()
}
fn piece(c: &Clip) -> Piece {
    let right = c.right.as_ref().map(|r| r.media.clone());
    let place = [c.offset, c.frames, c.start];
    (
        c.media.clone(),
        right,
        c.props.channel,
        place,
        c.stretched(),
    )
}
struct Cut {
    path: PathBuf,
    range: Range<u64>,
    /// Those of each track, by its mark.
    tracks: BTreeMap<u64, BTreeSet<Piece>>,
    beats: Triggers,
}
/// Beats collected from one track after the other.
struct Collection {
    path: PathBuf,
    range: Range<u64>,
    beats: Triggers,
    /// The analysis that each came with, the first one being 0.
    passes: BTreeMap<u64, usize>,
}
/// The lines of each analysis in a collection.
const INKS: [C; 12] = [
    C::from_rgb(120, 190, 255),
    C::from_rgb(255, 190, 90),
    C::from_rgb(150, 230, 130),
    C::from_rgb(240, 130, 200),
    C::from_rgb(230, 230, 110),
    C::from_rgb(100, 240, 235),
    C::from_rgb(255, 120, 100),
    C::from_rgb(190, 150, 255),
    C::from_rgb(210, 255, 160),
    C::from_rgb(255, 180, 170),
    C::from_rgb(140, 145, 255),
    C::from_rgb(100, 220, 170),
];
struct Found {
    source: Source,
    all: Triggers,
    seen: u64,
}
pub(super) struct Detective {
    mode: Mode,
    midi: bool,
    chord: ChordBeat,
    /// The beats that were cut at last. They count for the very clips that this made.
    cut: Option<Cut>,
    /// What Conform and Smooth have to say, each for itself.
    notes: [String; 2],
    /// The collection shows in place of what was found last.
    collects: bool,
    collected: Option<Collection>,
    /// Clips go to the beats of a template, or with none to the bars and beats.
    grooves: bool,
    pub groove: Option<grooves::Chosen>,
    timing: Option<u16>,
    /// To the bars and beats first.
    pre: bool,
    info: bool,
    /// The question what becomes of a template.
    extract: Option<grooves::Extract>,
    strength: Option<u8>,
    exclude: Option<u8>,
    /// Of these notes, by so much.
    swing: Option<(u8, u8)>,
    /// Milliseconds of each crossfade.
    fade: Option<u32>,
    start: String,
    end: String,
    beats: u8,
    unit: u8,
    contains: u8,
    triplet: bool,
    how: Emphasis,
    sensitivity: u8,
    down_to: Pulse,
    /// Milliseconds ahead of each beat.
    pad: u32,
    job: Option<Job>,
    found: Option<Found>,
    /// The beats that show, on these tracks.
    shown: Vec<Line>,
    /// What they were made with.
    made: Option<(Passage, u8, Pulse)>,
    tracks: BTreeSet<usize>,
    /// The beat chosen last, for the button that goes on to the next.
    chosen: Option<u64>,
    /// One that is being dragged, from where to where.
    drag: Option<(u64, u64)>,
    /// One that the last click made, as a second click there is no question.
    fresh: Option<u64>,
    times: bool,
    /// When End was tapped, in seconds.
    taps: Vec<f64>,
    message: String,
    /// Why no beats can show with what is typed.
    fault: Option<String>,
    /// Why no line can show, for as long as that is so.
    broken: Option<String>,
}
impl Default for Detective {
    fn default() -> Self {
        Self {
            mode: Mode::default(),
            midi: false,
            chord: ChordBeat::First,
            cut: None,
            notes: Default::default(),
            collects: false,
            collected: None,
            grooves: false,
            groove: None,
            timing: Some(100),
            pre: false,
            info: false,
            extract: None,
            strength: Some(100),
            exclude: None,
            swing: None,
            fade: None,
            start: "1|1".into(),
            end: "2|1".into(),
            beats: 4,
            unit: 4,
            contains: 16,
            triplet: false,
            how: Emphasis::Full,
            sensitivity: 0,
            down_to: Pulse::Beat,
            pad: 0,
            job: None,
            found: None,
            shown: vec![],
            made: None,
            tracks: BTreeSet::new(),
            chosen: None,
            drag: None,
            fresh: None,
            times: false,
            taps: vec![],
            message: String::new(),
            fault: None,
            broken: None,
        }
    }
}
#[derive(Clone, Copy, PartialEq)]
enum Press {
    Capture,
    Analyze,
    Separate,
    Generate,
    /// Ask what becomes of the template of these beats.
    Extract,
    Conform,
    Smooth,
    /// Put the beats that were found into the collection, all or only new ones.
    Collect(bool),
    SaveCollection,
    RecallCollection,
    /// Empty it.
    Forget,
    /// Go to the next beat, or the one before.
    Next(bool),
    /// The beat was tapped, at this second.
    Tap(f64),
}

/// What is heard on a track in a range, each with a clip that plays it. Where
/// a recording plays more than once at a time, only how often counts.
fn heard(track: &brotools_engine::Track, range: &Range<u64>) -> Vec<(Stretch, usize)> {
    let clips = track.sounding();
    // How many more or fewer play from a frame on.
    let mut tapes = BTreeMap::<Tape, (usize, BTreeMap<u64, i64>)>::new();
    for part in track.heard_in(range) {
        let clip: &Clip = &clips[part.clip];
        let behind = i128::from(part.at.start) - i128::from(part.from);
        let right = clip.right.as_ref().map(|r| r.media.clone());
        let tape = (
            clip.media.clone(),
            right,
            clip.props.channel,
            behind,
            clip.stretched(),
        );
        let own = tapes.entry(tape).or_insert((part.clip, BTreeMap::new()));
        *own.1.entry(part.at.start).or_default() += 1;
        *own.1.entry(part.at.end).or_default() -= 1;
    }
    let mut out = Vec::new();
    for (tape, (clip, changes)) in tapes {
        let mut open = Vec::new();
        for (at, more) in changes {
            for _ in 0..more {
                open.push(at);
            }
            for start in (more..0).filter_map(|_| open.pop()) {
                out.push(((start..at, tape.clone()), clip));
            }
        }
    }
    out
}

/// The same without the clips.
fn playing(track: &brotools_engine::Track, range: &Range<u64>) -> Vec<Stretch> {
    heard(track, range).into_iter().map(|h| h.0).collect()
}

impl Studio {
    pub(super) fn open_detective(&mut self) {
        self.reveals();
        if self.doc.is_none() {
            self.status = "Error · open a session".into();
        } else if self.editing.detective.is_none() {
            self.editing.detective = Some(Detective::default());
        }
    }
    /// Whether this range of this session is selected.
    fn beat_area(&self, midi: bool) -> Result<BeatArea> {
        if midi {
            let (tracks, range) = self.note_area()?;
            if tracks.is_empty() {
                return Err("Select a range on MIDI tracks".into());
            }
            Ok(BeatArea { tracks, range })
        } else {
            let area = self.work()?;
            Ok(BeatArea {
                tracks: self
                    .doc
                    .as_ref()
                    .ok_or("open a session")?
                    .linked(area.tracks),
                range: area.range,
            })
        }
    }
    fn aims(&self, source: &Source, area: &BeatArea) -> bool {
        (&source.path, &source.range) == (&self.path, &area.range)
    }
    fn passage(&self, d: &Detective, range: Range<u64>) -> Result<Passage> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let bars = Bars::new(doc, &self.score);
        let ends = [beats::place(&d.start, &bars)?, beats::place(&d.end, &bars)?];
        let meter = Meter {
            beats: d.beats,
            unit: d.unit,
        };
        Passage::new(range, ends, meter, d.contains, d.triplet)
    }
    /// Takes the bars and beats of the selection from the tempo map.
    fn capture(&self, d: &mut Detective) -> Result<()> {
        let range = self.beat_area(d.midi)?.range;
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let bars = Bars::new(doc, &self.score);
        (d.start, d.end) = (bars.written(range.start), bars.written(range.end));
        let (beats, unit) = bars.signature(range.start);
        (d.beats, d.unit) = (beats, u8::try_from(unit.min(64))?);
        // Beats are laid out evenly between both ends.
        match bars.even(&range) {
            true => Ok(()),
            false => Err("The tempo or the meter changes within the selection".into()),
        }
    }
    /// Begins to look for sounds, on a thread of its own.
    fn analyze(&self, d: &mut Detective) -> Result<()> {
        let area = self.beat_area(d.midi)?;
        let passage = self.passage(d, area.range.clone())?;
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let mut source = Source {
            path: self.path.clone(),
            range: area.range,
            how: d.how,
            notes: None,
            chords: d.midi.then_some((passage, d.chord)),
            tracks: BTreeMap::new(),
        };
        let mut all = Vec::new();
        for t in area.tracks {
            let track = &doc.tracks[t];
            let own = if d.midi {
                vec![]
            } else {
                heard(track, &source.range)
            };
            for ((at, tape), clip) in &own {
                let sounds = self.peaks.get(t).and_then(|p| p.get(*clip));
                let sounds = sounds.into_iter().flatten();
                let clip = &track.clips[*clip];
                all.extend(sounds.map(|s| (s.source(), tape.3, at.clone(), clip.clone())));
            }
            let id = track.props.mark.id().ok_or("this track is not ready yet")?;
            source
                .tracks
                .insert(id, own.into_iter().map(|h| h.0).collect());
        }
        let mut attacks = Vec::new();
        if d.midi {
            let notes = source.attacks(doc)?;
            attacks.extend(notes.iter().map(|note| Transient {
                at: note.at,
                strength: f32::from(note.velocity) / 127.,
            }));
            source.notes = Some(notes);
            if all.is_empty() && attacks.is_empty() {
                return Err("There is no paired MIDI note in the selection".into());
            }
        } else if all.is_empty() {
            return Err("There is no audio in the selection".into());
        }
        let (rate, how) = (doc.sample_rate, d.how);
        let gone = Arc::new(AtomicBool::new(false));
        let stop = gone.clone();
        let look = move || {
            if !attacks.is_empty() {
                return Ok(attacks);
            }
            let mut heard = vec![];
            for (recorded, behind, at, clip) in all {
                let place = |at: u64, by: i128| u64::try_from(i128::from(at) + by).unwrap_or(0);
                let [from, to] = [at.start, at.end].map(|at| clip.searched(place(at, -behind)));
                let range = from..to;
                let own = recorded.transients_in(&range, rate, how, &stop);
                let mut own = own.map_err(|e| e.to_string())?;
                if stop.load(Relaxed) {
                    return Ok(vec![]);
                }
                own.iter_mut()
                    .for_each(|t| t.at = place(clip.found(t.at), behind));
                heard.push(own);
            }
            Ok(brotools_engine::beats_of(heard, rate))
        };
        let work = thread::Builder::new().name("beats".into()).spawn(look)?;
        (d.found, d.drag, d.chosen, d.fresh) = (None, None, None, None);
        d.job = Some(Job {
            source,
            seen: self.history.revision(),
            gone,
            work: Some(work),
        });
        Ok(())
    }
    /// Keeps what shows in step with the search, the selection and the session.
    /// Returns whether something else shows now.
    fn follow_beats(&self, d: &mut Detective) -> bool {
        let area = self.beat_area(d.midi).ok();
        let revision = self.history.revision();
        let (how, doc) = (d.how, self.doc.as_ref());
        let chords = if d.midi {
            area.as_ref()
                .and_then(|a| self.passage(d, a.range.clone()).ok())
                .map(|p| (p, d.chord))
        } else {
            None
        };
        let holds = |source: &Source, seen: &mut u64| {
            let same = *seen == revision || doc.is_some_and(|d| source.holds(d));
            *seen = revision;
            same && source.how == how && source.chords == chords
        };
        // A search is for this very selection.
        let same = d.job.as_mut().is_none_or(|j| {
            let ids = |a: &BeatArea| {
                let all = doc.into_iter().flat_map(|d| {
                    let own = a.tracks.iter().copied();
                    own.filter_map(|t| d.tracks[t].props.mark.id())
                });
                all.collect::<BTreeSet<_>>()
            };
            let own =
                |a: &BeatArea| self.aims(&j.source, a) && ids(a).iter().eq(j.source.tracks.keys());
            area.as_ref().is_some_and(own) && holds(&j.source, &mut j.seen)
        });
        // What it found goes with its own tracks, whichever are selected.
        let same = same
            && d.found
                .as_mut()
                .is_none_or(|f| holds(&f.source, &mut f.seen));
        if !same {
            (d.job, d.found, d.drag) = (None, None, None);
            d.message = CHANGED.into();
        }
        let ready = |j: &mut Job| j.work.as_ref().is_some_and(|w| w.is_finished());
        if let Some(mut job) = d.job.take_if(ready) {
            match job.work.take().map(thread::JoinHandle::join) {
                Some(Ok(Ok(all))) => {
                    let all = Triggers::new(&all);
                    d.message = match all.is_empty() {
                        true => "No beats were found".into(),
                        false => String::new(),
                    };
                    d.made = None;
                    d.found = Some(Found {
                        source: job.source.clone(),
                        all,
                        seen: job.seen,
                    });
                }
                Some(Ok(Err(e))) => d.message = format!("The analysis failed: {e}"),
                _ => d.message = "The analysis failed".into(),
            }
        }
        d.fault = None;
        let mut made = None;
        let mut tracks = BTreeSet::new();
        // More or other tracks can be selected by now, as long as the range is
        // the same.
        let from = match (d.collects, &d.collected, &d.found) {
            (true, Some(own), _) => Some((&own.path, &own.range)),
            (false, _, Some(found)) => Some((&found.source.path, &found.source.range)),
            _ => None,
        };
        if let (Some(from), Some(area)) = (from, area)
            && matches!(d.mode, Mode::Separate | Mode::Mark | Mode::Groove)
            && from == (&self.path, &area.range)
        {
            match self.passage(d, area.range) {
                Ok(passage) => {
                    made = Some((passage, d.sensitivity, d.down_to));
                    tracks = area.tracks;
                }
                Err(e) => d.fault = Some(e.to_string()),
            }
        }
        let new = d.made != made || d.tracks != tracks;
        if d.tracks != tracks {
            (d.tracks, d.drag) = (tracks, None);
        }
        if d.made != made {
            d.made = made;
            d.draw();
        }
        new
    }
    /// The bar and beat of the end, from beats that were tapped along.
    fn tap(&self, d: &mut Detective, at: f64) -> Result<()> {
        // A longer pause begins anew.
        if d.taps.last().is_some_and(|last| at - last > 3.) {
            d.taps.clear();
        }
        d.taps.push(at);
        let range = self.beat_area(d.midi)?.range;
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let bars = Bars::new(doc, &self.score);
        let start = beats::place(&d.start, &bars)?;
        let (first, last) = (d.taps[0], at);
        if last <= first {
            return Err("Go on tapping with the beat".into());
        }
        let pace = (d.taps.len() - 1) as f64 / (last - first);
        let long = (range.end - range.start) as f64 / f64::from(doc.sample_rate);
        let meter = Meter {
            beats: d.beats,
            unit: d.unit,
        };
        let count = (long * pace).round().max(1.) as u64;
        let end = brotools_engine::beats_later(start, count, meter);
        d.end = format!("{}|{}|{:03}", bars.number(end.bar), end.beat, end.tick);
        Ok(())
    }
    /// Shows the next beat, or the one before, in the middle of the window.
    fn next_beat(&mut self, d: &mut Detective, back: bool) {
        let sight = self.sight();
        // At first from the edge of what is in view.
        let first = sight.first();
        let next = match (back, d.chosen) {
            (true, from) => {
                let from = from.unwrap_or((first + sight.visible()) as u64);
                d.shown.iter().rfind(|l| l.at < from)
            }
            (false, Some(from)) => d.shown.iter().find(|l| l.at > from),
            (false, None) => d.shown.iter().find(|l| l.at as f64 >= first.floor()),
        };
        if let Some(line) = next {
            d.chosen = Some(line.at);
            let first = line.at as f64 - sight.visible() / 2.;
            self.show_from(first.max(0.), sight.visible());
        }
    }
    /// How far each selected clip goes to the bar and beat that it stands for.
    fn conform(&self, d: &Detective) -> Result<brotools_engine::ClipMoves> {
        let area = self.work()?;
        let plain = self.passage(d, area.range.clone())?;
        let clips = area.whole()?;
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let cut = d.cut.as_ref();
        let cut = cut.filter(|c| (&c.path, &c.range) == (&self.path, &area.range));
        let was_cut = |&&(t, c): &&(usize, usize)| {
            let track = &doc.tracks[t];
            let own = cut.zip(track.props.mark.id());
            let own = own.and_then(|(cut, id)| cut.tracks.get(&id));
            own.is_some_and(|own| own.contains(&piece(&track.clips[c])))
        };
        let (cut_ones, others): (brotools_engine::Clips, brotools_engine::Clips) =
            clips.iter().partition(was_cut);
        let bars = Bars::new(doc, &self.score);
        let how = brotools_engine::Conform {
            strength: d.strength.unwrap_or(100),
            exclude: d.exclude,
            swing: d.swing,
        };
        // Places count the ticks of the counters, as those of the bars do.
        let frame = |p: brotools_engine::Place| bars.at([p.bar, p.beat.into(), p.tick.into()]);
        let to = |clips: &brotools_engine::Clips, passage: &Passage| match &d.groove {
            Some(own) if d.grooves => {
                let groove = (&*own.groove, d.timing);
                doc.groove_moves(clips, passage, d.pre.then_some(&how), groove, frame)
            }
            _ if d.grooves => Err("choose a groove template".into()),
            _ => doc.conform_moves(clips, passage, &how, frame),
        };
        let mut moves = brotools_engine::ClipMoves::new();
        if !others.is_empty() {
            moves = to(&others, &plain)?;
        }
        if let Some(cut) = cut.filter(|_| !cut_ones.is_empty()) {
            let passage = cut.beats.pinned(&plain)?;
            moves.extend(to(&cut_ones, &passage)?);
        }
        Ok(moves)
    }
    /// The selected tracks were cut at these beats.
    pub(super) fn keep_beats(&mut self, beats: &Triggers) {
        let (Ok(area), Some(doc)) = (self.work(), &self.doc) else {
            return;
        };
        let own = |t: usize| {
            let track = &doc.tracks[t];
            Some((track.props.mark.id()?, pieces(track, &area.range)))
        };
        let tracks = doc.linked(area.tracks).into_iter().filter_map(own);
        let tracks = tracks.collect();
        if let Some(d) = &mut self.editing.detective {
            d.cut = Some(Cut {
                path: self.path.clone(),
                range: area.range,
                tracks,
                beats: beats.clone(),
            });
        }
    }
    fn save_collection(&mut self, d: &Detective) -> Result<()> {
        let own = d.collected.as_ref().ok_or("collect beats first")?;
        if own.path != self.path || own.range != self.beat_area(d.midi)?.range {
            return Err(CHANGED.into());
        }
        own.beats.pinned(&self.passage(d, own.range.clone())?)?;
        self.arrange("Saved Beat Detective collection", |doc| {
            let saved = own
                .beats
                .snapshot(own.range.clone(), doc.sample_rate, &own.passes)?;
            doc.grouping.beat_collection = Some(saved.into());
            Ok(())
        })
    }
    fn recall_collection(&self, d: &mut Detective) -> Result<()> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let saved = doc
            .grouping
            .beat_collection
            .as_ref()
            .ok_or("no saved collection in this session")?;
        if saved.sample_rate != doc.sample_rate {
            return Err("collection has a different sample rate".into());
        }
        if self.beat_area(d.midi)?.range != saved.range {
            return Err(format!(
                "select frames {} to {} to recall this collection",
                saved.range.start, saved.range.end
            )
            .into());
        }
        let (beats, passes) = saved.restore()?;
        beats.pinned(&self.passage(d, saved.range.clone())?)?;
        d.collected = Some(Collection {
            path: self.path.clone(),
            range: saved.range.clone(),
            beats,
            passes,
        });
        d.made = None;
        d.draw();
        Ok(())
    }
    /// Adds the beats that show in Normal to the collection.
    fn collect_beats(&self, d: &mut Detective, unique: bool) -> Result<()> {
        let found = d.found.as_ref().ok_or("Analyze a track in Normal first")?;
        let source = &found.source;
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let fits = self.aims(source, &self.beat_area(d.midi)?) && source.how == d.how;
        if !fits || !source.holds(doc) {
            return Err(CHANGED.into());
        }
        let passage = self.passage(d, source.range.clone())?;
        let shown = found.all.lines(&passage, d.sensitivity, d.down_to)?;
        if shown.is_empty() {
            return Err("No beats show in Normal. Raise Sensitivity there.".into());
        }
        let same = |c: &&Collection| (&c.path, &c.range) == (&source.path, &source.range);
        let old = d.collected.as_ref().filter(same);
        let mut beats = old.map_or_else(Default::default, |c| c.beats.clone());
        beats.collect(&found.all, &shown, self.frames_of(20), unique)?;
        beats.pinned(&passage)?;
        let pass = |at| old.and_then(|c| c.passes.get(&at)).copied();
        // New ones get a color that none of the others has.
        let used = beats.places().filter_map(pass).collect::<BTreeSet<_>>();
        let free = (0..).find(|n| !used.contains(n)).unwrap_or(0);
        let passes = beats.places().map(|at| (at, pass(at).unwrap_or(free)));
        let new = Collection {
            path: source.path.clone(),
            range: source.range.clone(),
            passes: passes.collect(),
            beats,
        };
        (d.collected, d.made) = (Some(new), None);
        d.draw();
        Ok(())
    }
    /// Has the bars of the session go by the beats that show. Where there are notes,
    /// it asks first what becomes of them.
    fn beat_marks(&mut self, d: &Detective) -> Result<Option<Action>> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        doc.require_conductor()?;
        let (Some((passage, ..)), Some(all)) = (&d.made, d.beats_shown()) else {
            return Err(CHANGED.into());
        };
        let marks = all.marks(passage, &d.shown)?;
        let meter = Meter {
            beats: d.beats,
            unit: d.unit,
        };
        if doc.tracks.iter().any(|t| t.midi.is_some()) {
            let ask = edit_dialogs::Dialog::Realign(marks, meter, true);
            self.editing.dialog = Some(ask);
            return Ok(None);
        }
        Ok(Some(Action::Command(Command::MarkBeats(
            marks, meter, true,
        ))))
    }
    /// The template of the beats that show.
    fn groove_of(&self, d: &Detective, comment: &str) -> Result<brotools_engine::Groove> {
        let (Some((passage, ..)), Some(all)) = (&d.made, d.beats_shown()) else {
            return Err(CHANGED.into());
        };
        let meter = Meter {
            beats: d.beats,
            unit: d.unit,
        };
        if !d.collects
            && let Some(found) = &d.found
            && let Some(notes) = &found.source.notes
        {
            if found
                .source
                .chords
                .as_ref()
                .is_none_or(|(p, c)| p != passage || *c != d.chord)
            {
                return Err(CHANGED.into());
            }
            return all.groove_with_notes(passage, &d.shown, meter, comment, notes);
        }
        all.groove(passage, &d.shown, meter, comment)
    }
    /// Does what was answered about a new template.
    fn keep_extract(&mut self, d: &mut Detective, keep: grooves::Keep) {
        let Some(mut asked) = d.extract.take() else {
            return;
        };
        let name = match keep {
            grooves::Keep::Cancel => return,
            grooves::Keep::Clipboard => None,
            grooves::Keep::Disk => Some(asked.name.clone()),
        };
        let done = self.groove_of(d, &asked.comment);
        if let Err(e) = done.and_then(|groove| self.keep_groove(groove, name.as_deref())) {
            asked.error = e.to_string();
            d.extract = Some(asked);
        } else if name.is_none() {
            // The window is not among what is being edited while it answers.
            grooves::replaced(&mut d.groove);
        }
    }
    /// Opens the question which bar and beat a line stands for.
    pub(super) fn ask_trigger(&mut self, at: u64) {
        let (Some(doc), Some(d)) = (&self.doc, &self.editing.detective) else {
            return;
        };
        let bars = Bars::new(doc, &self.score);
        if let Some(line) = d.shown.iter().find(|l| l.at == at) {
            let place = written(line, &bars);
            self.editing.dialog = Some(edit_dialogs::Dialog::Trigger { at, place });
        }
    }
    pub(super) fn set_trigger(&mut self, at: u64, place: String) {
        let done = (|| -> Result<()> {
            let doc = self.doc.as_ref().ok_or("open a session")?;
            let to = beats::place(&place, &Bars::new(doc, &self.score))?;
            let d = self.editing.detective.as_mut();
            let d = d.ok_or("Beat Detective is closed")?;
            let (Some(found), Some(made)) = (&mut d.found, &d.made) else {
                return Err(CHANGED.into());
            };
            found.all.set(at, to, &made.0)?;
            d.draw();
            Ok(())
        })();
        if let Err(e) = done {
            self.status = format!("Error · {e}");
            self.editing.dialog = Some(edit_dialogs::Dialog::Trigger { at, place });
        }
    }
    /// The window with a key pressed in it for the session, and an edit. `free`
    /// is false while a dialog or a recording holds the session.
    pub(super) fn detective_window(
        &mut self,
        ctx: &egui::Context,
        free: bool,
    ) -> (Option<Action>, Option<Action>) {
        let Some(mut d) = self.editing.detective.take() else {
            return (None, None);
        };
        self.offer_grooves(ctx);
        let (mut press, mut keep) = (None, None);
        let shell = window::Shell {
            id: egui::Id::new(NAME),
            title: NAME,
            size: SIZE,
            least: SIZE,
        };
        let (open, key) = window::show(ctx, &shell, |ui| {
            ui.add_enabled_ui(free, |ui| press = d.face(ui).or(press));
            if let Some(asked) = d.extract.as_mut().filter(|_| free) {
                keep = asked.show(ui.ctx()).or(keep);
            }
        });
        let done = match press {
            Some(Press::Capture) => self.capture(&mut d),
            Some(Press::Analyze) => self.analyze(&mut d),
            Some(Press::Tap(at)) => self.tap(&mut d, at),
            Some(Press::Collect(unique)) => self.collect_beats(&mut d, unique),
            Some(Press::SaveCollection) => self.save_collection(&d),
            Some(Press::RecallCollection) => self.recall_collection(&mut d),
            Some(Press::Extract) => self.groove_of(&d, "").map(|_| {
                d.extract = Some(grooves::Extract::default());
            }),
            Some(Press::Forget) => {
                (d.collected, d.made) = (None, None);
                d.draw();
                Ok(())
            }
            _ => Ok(()),
        };
        match done {
            Err(e) => d.told().clone_from(&e.to_string()),
            Ok(()) if press.is_some() => d.told().clear(),
            Ok(()) => {}
        }
        if let Some(keep) = keep {
            self.keep_extract(&mut d, keep);
        }
        let new = self.follow_beats(&mut d);
        if let Some(Press::Next(back)) = press {
            self.next_beat(&mut d, back);
            ctx.request_repaint();
        }
        let act = match press {
            Some(Press::Separate) => d.cuts(self),
            Some(Press::Smooth) => {
                let fade = d.fade.map(|ms| self.frames_of(ms));
                Some(Action::Command(Command::Smooth(fade)))
            }
            Some(Press::Generate) => match self.beat_marks(&d) {
                Ok(act) => act,
                Err(e) => {
                    d.message = e.to_string();
                    None
                }
            },
            Some(Press::Conform) => match self.conform(&d) {
                Ok(moves) => Some(Action::Command(Command::Conform(moves))),
                Err(e) => {
                    d.notes[0] = e.to_string();
                    None
                }
            },
            _ => None,
        };
        if d.job.is_some() {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
        // The tracks were drawn before this window.
        if new {
            ctx.request_repaint();
        }
        if open {
            self.editing.detective = Some(d);
        }
        (key, act)
    }
}
/// The bar and beat that a line stands for.
fn written(line: &Line, bars: &Bars) -> String {
    let place = line.place;
    format!(
        "{}|{}|{:03}",
        bars.number(place.bar),
        place.beat,
        place.tick
    )
}
/// A track under the mouse, while lines show there.
pub(super) struct Hand<'a> {
    pub touch: &'a egui::Response,
    /// Whether the mouse grabs here, by the tool and the part of the clip.
    pub grabs: &'a dyn Fn(egui::Pos2) -> bool,
    pub x: &'a dyn Fn(u64) -> f32,
    pub frame: &'a dyn Fn(f32) -> u64,
    /// Frames in a second.
    pub rate: u32,
}
/// What the mouse did to the lines of a track.
#[derive(Debug, PartialEq)]
pub(super) enum Handled {
    /// Nothing, so the clips can have it.
    No,
    Yes,
    /// It asks for the bar and beat of this one.
    Ask(u64),
}

/// The line closest to a frame. They are in order.
fn nearest(lines: &[Line], at: u64) -> Option<u64> {
    let n = lines.partition_point(|l| l.at < at).saturating_sub(1);
    let both = lines[n..].iter().take(2).map(|l| l.at);
    both.min_by_key(|l| l.abs_diff(at))
}

impl Detective {
    /// Where the operation that is chosen puts its words.
    fn told(&mut self) -> &mut String {
        match self.mode {
            Mode::Separate | Mode::Mark | Mode::Groove => &mut self.message,
            Mode::Conform => &mut self.notes[0],
            Mode::Smooth => &mut self.notes[1],
        }
    }
    /// Works out anew what shows.
    fn draw(&mut self) {
        let lines = match (&self.made, &self.found) {
            (Some((passage, ..)), _) if self.collects => match &self.collected {
                Some(own) => own.beats.lines(passage, 100, Pulse::SubBeat),
                None => Ok(vec![]),
            },
            (Some((passage, sensitivity, down_to)), Some(found)) => {
                found.all.lines(passage, *sensitivity, *down_to)
            }
            _ => Ok(vec![]),
        };
        self.broken = lines.as_ref().err().map(|e| e.to_string());
        self.shown = lines.unwrap_or_default();
    }
    /// Gives up a drag, and leaves the beat where it was.
    pub fn let_go(&mut self) {
        self.drag = None;
    }
    /// Gives it up too where the button was let go out of its sight, so that
    /// what shows is what is cut.
    pub fn missed(&mut self, ctx: &egui::Context) {
        if self.drag.is_some() && ctx.input(|i| !i.pointer.any_down() && !i.pointer.any_released())
        {
            self.let_go();
        }
    }
    /// The mouse on a track. As long as lines show, whoever grabs within the
    /// selection has hold of them and not of the clips.
    pub fn touch(&mut self, track: usize, hand: &Hand) -> Handled {
        let range = match self.collects {
            true => self.collected.as_ref().map(|c| c.range.clone()),
            false => self.found.as_ref().map(|f| f.source.range.clone()),
        };
        let Some(range) = range else {
            return Handled::No;
        };
        let ends = self.drag.is_some() && hand.touch.drag_stopped();
        if !self.tracks.contains(&track) || self.shown.is_empty() {
            self.drag = self.drag.filter(|_| !hand.touch.dragged() && !ends);
            return Handled::No;
        }
        let ctx = &hand.touch.ctx;
        let within = |at: egui::Pos2| range.contains(&(hand.frame)(at.x)) && (hand.grabs)(at);
        if self.collects {
            // What was collected is corrected on its own track, in Normal.
            let at = match hand.touch.drag_started() {
                true => ctx.input(|i| i.pointer.press_origin()),
                false => hand.touch.interact_pointer_pos(),
            };
            return match at.or(hand.touch.hover_pos()).is_some_and(within) {
                true => Handled::Yes,
                false => Handled::No,
            };
        }
        let under = |at: egui::Pos2| {
            let near = nearest(&self.shown, (hand.frame)(at.x));
            near.filter(|l| ((hand.x)(*l) - at.x).abs() <= 4.)
        };
        if hand.touch.drag_started() {
            let from = ctx.input(|i| i.pointer.press_origin());
            let Some(from) = from.filter(|at| within(*at)) else {
                return Handled::No;
            };
            self.drag = under(from).map(|at| (at, at));
            self.fresh = None;
            return Handled::Yes;
        }
        if let Some((from, _)) = self.drag
            && (hand.touch.dragged() || ends)
        {
            if let Some(at) = hand.touch.interact_pointer_pos() {
                // It stays between the ones beside it.
                let own = self.shown.partition_point(|l| l.at < from);
                let least = own
                    .checked_sub(1)
                    .map_or(range.start, |n| self.shown[n].at + 1);
                let most = self.shown.get(own + 1).map_or(range.end, |l| l.at) - 1;
                let to = (hand.frame)(at.x).max(least).min(most.max(least));
                self.drag = Some((from, to));
            }
            if ends && let Some((from, to)) = self.drag.take() {
                let done = self.change(|all, passage| all.shift(from, to, passage));
                self.chosen = Some(if done { to } else { from });
            }
            return Handled::Yes;
        }
        if hand.touch.clicked() || hand.touch.double_clicked() {
            let at = hand.touch.interact_pointer_pos();
            let Some(at) = at.filter(|at| within(*at)) else {
                return Handled::No;
            };
            let held = zooming::clicked_with(ctx);
            let (line, place) = (under(at), (hand.frame)(at.x));
            let fresh = self.fresh.take();
            match line {
                Some(line) if held.alt => {
                    self.change(|all, _| {
                        all.remove(line);
                        Ok(())
                    });
                    self.chosen = self.chosen.filter(|c| *c != line);
                }
                Some(line) if held.command => {
                    self.change(|all, _| {
                        all.keep(line);
                        Ok(())
                    });
                }
                Some(line) => {
                    self.chosen = Some(line);
                    if hand.touch.double_clicked() && fresh != Some(line) {
                        return Handled::Ask(line);
                    }
                }
                // Those keys are for a line that was missed.
                None if held.alt || held.command => {}
                None => {
                    let near = u64::from(hand.rate) / 50;
                    let next = nearest(&self.shown, place);
                    let old = next.filter(|l| l.abs_diff(place) <= near);
                    let done = self.change(|all, passage| match old {
                        Some(old) => all.shift(old, place, passage),
                        None => {
                            all.insert(place, near);
                            Ok(())
                        }
                    });
                    let own = if done { Some(place) } else { old };
                    (self.chosen, self.fresh) = (own, own);
                }
            }
            return Handled::Yes;
        }
        if let Some(at) = hand.touch.hover_pos().filter(|at| within(*at)) {
            ctx.set_cursor_icon(match under(at) {
                Some(_) => egui::CursorIcon::ResizeHorizontal,
                None => egui::CursorIcon::PointingHand,
            });
            return Handled::Yes;
        }
        Handled::No
    }
    /// Whether it could be done. If not, the message says why.
    fn change(&mut self, how: impl FnOnce(&mut Triggers, &Passage) -> Result<()>) -> bool {
        let (Some(found), Some(made)) = (&mut self.found, &self.made) else {
            return false;
        };
        let done = how(&mut found.all, &made.0);
        self.message = done
            .as_ref()
            .err()
            .map_or_else(String::new, |e| e.to_string());
        self.draw();
        done.is_ok()
    }
    /// A line through the track for each beat, the thicker the more it weighs.
    pub fn show(
        &self,
        p: &egui::Painter,
        track: usize,
        lane: Rect,
        x: impl Fn(u64) -> f32,
        bars: &Bars,
    ) {
        if !self.tracks.contains(&track) {
            return;
        }
        // One line more, as its time can reach into view.
        let first = self.shown.partition_point(|l| x(l.at) < lane.left());
        let mut free = f32::NEG_INFINITY;
        for line in &self.shown[first.saturating_sub(1)..] {
            let at = match self.drag {
                Some((from, to)) if from == line.at => to,
                _ => line.at,
            };
            let x = x(at);
            if x > lane.right() {
                break;
            }
            let wide = PULSES
                .iter()
                .find(|(p, ..)| *p == line.pulse)
                .map_or(1., |p| p.2);
            let own = self.collected.as_ref().filter(|_| self.collects);
            let ink = match own.and_then(|c| c.passes.get(&line.at)) {
                _ if self.chosen == Some(line.at) => ACCENT,
                Some(pass) => INKS[pass % INKS.len()],
                None => C::WHITE,
            };
            let p = p.with_clip_rect(p.clip_rect().intersect(lane));
            p.vline(x, lane.y_range(), Stroke::new(wide, ink));
            if self.times && x > free {
                let text =
                    p.layout_no_wrap(written(line, bars), egui::FontId::proportional(10.), ink);
                let own = Rect::from_min_size(pos2(x + 3., lane.top() + 14.), text.size());
                p.rect_filled(own.expand2(vec2(2., 0.)), 2., C::from_black_alpha(190));
                p.galley(own.min, text, ink);
                free = own.right() + 2.;
            }
        }
    }
    /// Cuts at the beats that show. A setting can have changed in this very
    /// frame.
    /// What the lines that show belong to.
    fn beats_shown(&self) -> Option<&Triggers> {
        match self.collects {
            true => self.collected.as_ref().map(|c| &c.beats),
            false => self.found.as_ref().map(|f| &f.all),
        }
    }
    fn cuts(&self, studio: &Studio) -> Option<Action> {
        // Only for the selection as it is now.
        self.made.as_ref()?;
        let (range, all) = match self.collects {
            true => self.collected.as_ref().map(|c| (&c.range, &c.beats))?,
            false => self.found.as_ref().map(|f| (&f.source.range, &f.all))?,
        };
        let beats = self.shown.iter().map(|l| l.at);
        let cuts: BTreeMap<_, _> =
            brotools_engine::beat_cuts(beats, range, studio.frames_of(self.pad));
        (!self.shown.is_empty()).then(|| Action::Command(Command::SeparateBeats(cuts, all.clone())))
    }
    fn face(&mut self, ui: &mut egui::Ui) -> Option<Press> {
        let mut press = None;
        egui::Frame::NONE.inner_margin(8).show(ui, |ui| {
            // The lines between the columns would take all the height.
            let columns = vec2(ui.available_width(), 196.);
            let across = egui::Layout::left_to_right(egui::Align::TOP);
            ui.allocate_ui_with_layout(columns, across, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(182.);
                    self.operation(ui);
                });
                ui.separator();
                ui.vertical(|ui| {
                    ui.set_width(182.);
                    press = self.selection(ui).or(press);
                });
                ui.separator();
                ui.vertical(|ui| {
                    let new = match self.mode {
                        Mode::Separate | Mode::Mark | Mode::Groove => self.detection(ui),
                        Mode::Conform => self.conforming(ui),
                        Mode::Smooth => self.smoothing(ui),
                    };
                    press = new.or(press);
                });
            });
            ui.add_space(4.);
            ui.horizontal(|ui| {
                let busy = match self.job {
                    _ if self.mode == Mode::Conform => &self.notes[0],
                    _ if self.mode == Mode::Smooth => &self.notes[1],
                    Some(_) => "Analyzing…",
                    None => self
                        .fault
                        .as_ref()
                        .or(self.broken.as_ref())
                        .unwrap_or(&self.message),
                };
                ui.label(RichText::new(busy).size(11.).color(HEAD));
            });
        });
        press
    }
    fn operation(&mut self, ui: &mut egui::Ui) {
        ui.strong("Operation");
        let before = self.midi;
        egui::ComboBox::from_id_salt("operation")
            .selected_text(if self.midi { "MIDI" } else { "Audio" })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.midi, false, "Audio");
                ui.selectable_value(&mut self.midi, true, "MIDI");
            });
        if before != self.midi {
            if self.midi && !matches!(self.mode, Mode::Mark | Mode::Groove) {
                self.mode = Mode::Groove;
            }
            self.job = None;
            self.found = None;
            self.drag = None;
            self.chosen = None;
            self.made = None;
            self.message.clear();
            self.collects = false;
            self.draw();
        }
        for mode in MODES {
            let own = match mode {
                "Bar|Beat Marker Generation" => Some(Mode::Mark),
                "Groove Template Extraction" => Some(Mode::Groove),
                "Clip Separation" => Some(Mode::Separate),
                "Clip Conform" => Some(Mode::Conform),
                "Edit Smoothing" => Some(Mode::Smooth),
                _ => None,
            };
            let own = own.filter(|m| !self.midi || matches!(m, Mode::Mark | Mode::Groove));
            let on = own == Some(self.mode);
            let press = ui.add_enabled(own.is_some(), skin::Radio::new(on, mode));
            if let Some(own) = own.filter(|_| press.clicked()) {
                self.mode = own;
            }
        }
    }
    fn selection(&mut self, ui: &mut egui::Ui) -> Option<Press> {
        ui.strong("Selection");
        egui::Grid::new("selection").num_columns(2).show(ui, |ui| {
            for (name, text) in [
                ("Start Bar|Beat", &mut self.start),
                ("End Bar|Beat", &mut self.end),
            ] {
                let label = ui.label(name);
                ui.add(egui::TextEdit::singleline(text).desired_width(76.))
                    .labelled_by(label.id);
                ui.end_row();
            }
            ui.label("Time Signature");
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut self.beats).range(1..=99));
                ui.label("/");
                egui::ComboBox::from_id_salt("unit")
                    .width(34.)
                    .selected_text(self.unit.to_string())
                    .show_ui(ui, |ui| {
                        for unit in [1, 2, 4, 8, 16, 32, 64] {
                            ui.selectable_value(&mut self.unit, unit, unit.to_string());
                        }
                    });
            });
            ui.end_row();
        });
        ui.label("Contains");
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.;
            for note in [4, 8, 16, 32] {
                ui.selectable_value(&mut self.contains, note, format!("1/{note}"));
            }
            ui.toggle_value(&mut self.triplet, "3")
                .on_hover_text("Triplet");
        });
        let press = ui.button("Capture Selection");
        let press = press.clicked().then_some(Press::Capture);
        let tap = ui
            .button("Tap End B|B")
            .on_hover_text("Tap along with the beat");
        // When the button went down counts, not when it was let go.
        let down = tap.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_pressed());
        let key = tap.clicked() && !ui.input(|i| i.pointer.primary_released());
        let tapped = (down || key).then(|| Press::Tap(ui.input(|i| i.time)));
        press.or(tapped)
    }
    fn conforming(&mut self, ui: &mut egui::Ui) -> Option<Press> {
        ui.strong("Conform");
        egui::ComboBox::from_id_salt("conform")
            .selected_text(if self.grooves { "Groove" } else { "Standard" })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.grooves, false, "Standard");
                ui.selectable_value(&mut self.grooves, true, "Groove");
            });
        if self.grooves {
            return self.groove_conforming(ui);
        }
        for (name, value, first) in [
            ("Strength", &mut self.strength, 100),
            ("Exclude Within", &mut self.exclude, 10),
        ] {
            ui.horizontal(|ui| {
                let mut on = value.is_some();
                if ui.checkbox(&mut on, name).changed() {
                    *value = on.then_some(first);
                }
                if let Some(value) = value {
                    ui.add(egui::Slider::new(value, 0..=100).suffix("%"));
                }
            });
        }
        ui.horizontal(|ui| {
            let mut on = self.swing.is_some();
            if ui.checkbox(&mut on, "Swing").changed() {
                self.swing = on.then_some((8, 100));
            }
            if let Some((note, percent)) = &mut self.swing {
                for (own, name) in [(8, "1/8"), (16, "1/16")] {
                    ui.selectable_value(note, own, name);
                }
                ui.add(egui::Slider::new(percent, 0..=150).suffix("%"));
            }
        });
        ui.button("Conform").clicked().then_some(Press::Conform)
    }
    fn groove_conforming(&mut self, ui: &mut egui::Ui) -> Option<Press> {
        let name = self.groove.as_ref().map(|g| g.name.clone());
        egui::ComboBox::from_id_salt("groove template")
            .width(170.)
            .selected_text(name.unwrap_or_else(|| "Groove Template".into()))
            .show_ui(ui, |ui| {
                if let Some(refused) = grooves::menu(ui, &mut self.groove) {
                    self.notes[0] = refused;
                }
            });
        ui.checkbox(&mut self.info, "Show Info");
        ui.horizontal(|ui| {
            let mut on = self.timing.is_some();
            if ui.checkbox(&mut on, "Timing").changed() {
                self.timing = on.then_some(100);
            }
            if let Some(timing) = &mut self.timing {
                ui.add(egui::Slider::new(timing, 0..=200).suffix("%"));
            }
        });
        ui.checkbox(&mut self.pre, "Pre-Process Using Standard Conform");
        let ready = ui.add_enabled(self.groove.is_some(), egui::Button::new("Conform"));
        if let Some(own) = self.groove.as_ref().filter(|_| self.info) {
            let words = format!("{}\n{}", own.groove.about(), own.groove.comment);
            ui.label(RichText::new(words.trim_end()).size(11.));
        }
        ready.clicked().then_some(Press::Conform)
    }
    fn smoothing(&mut self, ui: &mut egui::Ui) -> Option<Press> {
        ui.strong("Smoothing");
        if skin::radio(ui, self.fade.is_none(), "Fill Gaps").clicked() {
            self.fade = None;
        }
        if skin::radio(ui, self.fade.is_some(), "Fill And Crossfade").clicked() {
            self.fade = self.fade.or(Some(5));
        }
        if let Some(fade) = &mut self.fade {
            ui.horizontal(|ui| {
                let label = ui.label("Crossfade Length");
                ui.add(egui::DragValue::new(fade).range(1..=500).suffix(" ms"))
                    .labelled_by(label.id);
            });
        }
        ui.button("Smooth").clicked().then_some(Press::Smooth)
    }
    fn detection(&mut self, ui: &mut egui::Ui) -> Option<Press> {
        let mut press = None;
        ui.horizontal(|ui| {
            ui.strong("Detection");
            let names = [(false, "Normal"), (true, "Collection")];
            let was = self.collects;
            egui::ComboBox::from_id_salt("detection")
                .width(96.)
                .selected_text(names[usize::from(was)].1)
                .show_ui(ui, |ui| {
                    for (own, name) in names {
                        ui.selectable_value(&mut self.collects, own, name);
                    }
                });
            if self.collects != was {
                (self.made, self.drag, self.chosen) = (None, None, None);
                self.draw();
            }
        });
        if self.collects {
            ui.horizontal(|ui| {
                let found = self.job.is_none() && self.found.is_some();
                for (name, on, own) in [
                    ("Add Unique", found, Press::Collect(true)),
                    ("Add All", found, Press::Collect(false)),
                    ("Clear All", self.collected.is_some(), Press::Forget),
                    ("Save", self.collected.is_some(), Press::SaveCollection),
                    ("Recall", true, Press::RecallCollection),
                ] {
                    if ui.add_enabled(on, egui::Button::new(name)).clicked() {
                        press = Some(own);
                    }
                }
            });
            return self.cutting(ui).or(press);
        }
        ui.horizontal(|ui| {
            if self.midi {
                let name = CHORDS.iter().find(|(c, _)| *c == self.chord).unwrap().1;
                egui::ComboBox::from_id_salt("chord analysis")
                    .width(132.)
                    .selected_text(name)
                    .show_ui(ui, |ui| {
                        for (choice, label) in CHORDS {
                            ui.selectable_value(&mut self.chord, choice, label);
                        }
                    });
            } else {
                let name = EMPHASES
                    .iter()
                    .find(|e| e.0 == self.how)
                    .map_or("", |e| e.1);
                egui::ComboBox::from_id_salt("analysis")
                    .width(132.)
                    .selected_text(name)
                    .show_ui(ui, |ui| {
                        for (how, name) in EMPHASES {
                            ui.selectable_value(&mut self.how, how, name);
                        }
                    });
            }
            if ui.button("Analyze").clicked() {
                press = Some(Press::Analyze);
            }
        });
        ui.label("Sensitivity");
        ui.add(egui::Slider::new(&mut self.sensitivity, 0..=100).suffix("%"));
        ui.label("Resolution");
        ui.horizontal(|ui| {
            for (pulse, name, _) in PULSES {
                skin::radio_value(ui, &mut self.down_to, pulse, name);
            }
        });
        self.cutting(ui).or(press)
    }
    /// What both kinds of detection end with.
    fn cutting(&mut self, ui: &mut egui::Ui) -> Option<Press> {
        let mut press = None;
        let ready = self.job.is_none() && !self.shown.is_empty();
        ui.horizontal(|ui| {
            if self.mode == Mode::Groove {
                let button = ui.add_enabled(ready, egui::Button::new("Extract"));
                press = button.clicked().then_some(Press::Extract);
                return;
            }
            if self.mode == Mode::Mark {
                let button = ui.add_enabled(ready, egui::Button::new("Generate"));
                press = button.clicked().then_some(Press::Generate);
                return;
            }
            let label = ui.label("Trigger Pad");
            ui.add(
                egui::DragValue::new(&mut self.pad)
                    .range(0..=50)
                    .suffix(" ms"),
            )
            .labelled_by(label.id);
            if ui
                .add_enabled(ready, egui::Button::new("Separate"))
                .clicked()
            {
                press = Some(Press::Separate);
            }
        });
        ui.horizontal(|ui| {
            let next = ui.add_enabled(!self.shown.is_empty(), egui::Button::new("Scroll Next"));
            let next = next.on_hover_text("Alt-click for the beat before");
            if next.clicked() {
                press = Some(Press::Next(ui.input(|i| i.modifiers.alt)));
            }
            ui.checkbox(&mut self.times, "Show Trigger Time");
        });
        press
    }
}

#[cfg(test)]
#[path = "detective_tests.rs"]
mod tests;
