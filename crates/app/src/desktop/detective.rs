//! The Beat Detective window. It finds the beats in the selection, shows them
//! as lines in the tracks and cuts clips there.
use super::*;
use brotools_engine::{Clip, Emphasis, Meter, Passage, Pulse, Transient};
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
const SIZE: egui::Vec2 = vec2(630., 212.);
const CHANGED: &str =
    "The selection, its audio or the kind of analysis changed. Click Analyze again.";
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
const PULSES: [(Pulse, &str, f32); 3] = [
    (Pulse::Bar, "Bars", 3.),
    (Pulse::Beat, "Beats", 2.),
    (Pulse::SubBeat, "Sub-Beats", 1.),
];

/// A recording as it lies on the timeline: its files and channel, and how far
/// it is behind its own start.
type Tape = (PathBuf, Option<PathBuf>, Option<u8>, i128);
/// From where to where one plays, as long as it goes on, however many clips it
/// is cut into. Ones that play at the same time stand each for itself.
type Stretch = (Range<u64>, Tape);

/// What an analysis goes by.
#[derive(Clone, PartialEq)]
struct Source {
    path: PathBuf,
    range: Range<u64>,
    how: Emphasis,
    /// What is heard on each track, whatever its name and place.
    tracks: BTreeMap<u64, Vec<Stretch>>,
}
impl Source {
    /// Whether all its tracks still play the same there.
    fn holds(&self, doc: &Session) -> bool {
        self.tracks.iter().all(|(id, own)| {
            let track = |t: &&brotools_engine::Track| t.props.mark.id() == Some(*id);
            let now = doc.tracks.iter().find(track);
            now.is_some_and(|t| {
                heard(t, &self.range)
                    .into_iter()
                    .map(|h| h.0)
                    .eq(own.iter().cloned())
            })
        })
    }
}
struct Job {
    source: Source,
    /// The state of the session that it was last seen to fit.
    seen: u64,
    /// Nobody waits for it any more.
    gone: Arc<AtomicBool>,
    work: Option<thread::JoinHandle<Vec<Transient>>>,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.gone.store(true, Relaxed);
    }
}
struct Found {
    source: Source,
    all: Vec<Transient>,
    seen: u64,
}
pub(super) struct Detective {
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
    shown: Vec<(u64, Pulse)>,
    /// What they were made with.
    made: Option<(Passage, u8, Pulse)>,
    tracks: BTreeSet<usize>,
    message: String,
    /// Why no beats can show with what is typed.
    fault: Option<String>,
}
impl Default for Detective {
    fn default() -> Self {
        Self {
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
            message: String::new(),
            fault: None,
        }
    }
}
#[derive(Clone, Copy, PartialEq)]
enum Press {
    Capture,
    Analyze,
    Separate,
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
        let tape = (clip.media.clone(), right, clip.props.channel, behind);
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

impl Studio {
    pub(super) fn open_detective(&mut self) {
        if self.doc.is_none() {
            self.status = "Error · open a session".into();
        } else if self.editing.detective.is_none() {
            self.editing.detective = Some(Detective::default());
        }
    }
    /// Whether this range of this session is selected.
    fn aims(&self, source: &Source, area: &edits::Area) -> bool {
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
        let range = self.work()?.range;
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
        let area = self.work()?;
        self.passage(d, area.range.clone())?;
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let mut source = Source {
            path: self.path.clone(),
            range: area.range,
            how: d.how,
            tracks: BTreeMap::new(),
        };
        let mut all = Vec::new();
        for t in doc.linked(area.tracks) {
            let track = &doc.tracks[t];
            let own = heard(track, &source.range);
            for ((at, tape), clip) in &own {
                let sounds = self.peaks.get(t).and_then(|p| p.get(*clip));
                let sounds = sounds.into_iter().flatten();
                all.extend(sounds.map(|s| (s.source(), tape.3, at.clone())));
            }
            let id = track.props.mark.id().ok_or("this track is not ready yet")?;
            source
                .tracks
                .insert(id, own.into_iter().map(|h| h.0).collect());
        }
        if all.is_empty() {
            return Err("There is no audio in the selection".into());
        }
        let (rate, how) = (doc.sample_rate, d.how);
        let gone = Arc::new(AtomicBool::new(false));
        let stop = gone.clone();
        let look = move || {
            let mut heard = Vec::new();
            for (recorded, behind, at) in all {
                let place = |at: u64, by: i128| u64::try_from(i128::from(at) + by).unwrap_or(0);
                let range = place(at.start, -behind)..place(at.end, -behind);
                let mut own = recorded.transients_in(&range, rate, how, &stop);
                if stop.load(Relaxed) {
                    return vec![];
                }
                own.iter_mut().for_each(|t| t.at = place(t.at, behind));
                heard.push(own);
            }
            brotools_engine::beats_of(heard, rate)
        };
        let work = thread::Builder::new().name("beats".into()).spawn(look)?;
        d.found = None;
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
        let area = self.work().ok();
        let revision = self.history.revision();
        let (how, doc) = (d.how, self.doc.as_ref());
        let holds = |source: &Source, seen: &mut u64| {
            let same = *seen == revision || doc.is_some_and(|d| source.holds(d));
            *seen = revision;
            same && source.how == how
        };
        // A search is for this very selection.
        let same = d.job.as_mut().is_none_or(|j| {
            let ids = |a: &edits::Area| {
                let all = doc.into_iter().flat_map(|d| {
                    let own = d.linked(a.tracks.iter().copied()).into_iter();
                    own.filter_map(|t| d.tracks[t].props.mark.id())
                });
                all.collect::<BTreeSet<_>>()
            };
            let own = |a: &edits::Area| {
                self.aims(&j.source, a) && ids(a).iter().eq(j.source.tracks.keys())
            };
            area.as_ref().is_some_and(own) && holds(&j.source, &mut j.seen)
        });
        // What it found goes with its own tracks, whichever are selected.
        let same = same
            && d.found
                .as_mut()
                .is_none_or(|f| holds(&f.source, &mut f.seen));
        if !same {
            (d.job, d.found) = (None, None);
            d.message = CHANGED.into();
        }
        let ready = |j: &mut Job| j.work.as_ref().is_some_and(|w| w.is_finished());
        if let Some(mut job) = d.job.take_if(ready) {
            match job.work.take().map(thread::JoinHandle::join) {
                Some(Ok(all)) => {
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
                _ => d.message = "The analysis failed".into(),
            }
        }
        d.fault = None;
        let mut made = None;
        let mut tracks = BTreeSet::new();
        // More or other tracks can be selected by now, as long as the range is
        // the same.
        if let (Some(found), Some(doc), Some(area)) = (&d.found, doc, area)
            && self.aims(&found.source, &area)
        {
            match self.passage(d, area.range) {
                Ok(passage) => {
                    made = Some((passage, d.sensitivity, d.down_to));
                    tracks = doc.linked(area.tracks);
                }
                Err(e) => d.fault = Some(e.to_string()),
            }
        }
        let new = d.made != made || d.tracks != tracks;
        if d.made != made {
            d.shown = match (&made, &d.found) {
                (Some((passage, sensitivity, down_to)), Some(found)) => {
                    brotools_engine::triggers(&found.all, passage, *sensitivity, *down_to)
                }
                _ => vec![],
            };
            d.made = made;
        }
        d.tracks = tracks;
        new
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
        let mut press = None;
        let shell = window::Shell {
            id: egui::Id::new(NAME),
            title: NAME,
            size: SIZE,
            least: SIZE,
        };
        let (open, key) = window::show(ctx, &shell, |ui| {
            ui.add_enabled_ui(free, |ui| press = d.face(ui).or(press));
        });
        let done = match press {
            Some(Press::Capture) => self.capture(&mut d),
            Some(Press::Analyze) => self.analyze(&mut d),
            _ => Ok(()),
        };
        match done {
            Err(e) => d.message = e.to_string(),
            Ok(()) if press.is_some() => d.message.clear(),
            Ok(()) => {}
        }
        let new = self.follow_beats(&mut d);
        let act = (press == Some(Press::Separate))
            .then(|| d.cuts(self))
            .flatten();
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
impl Detective {
    /// A line through the track for each beat, the thicker the more it weighs.
    pub fn show(&self, p: &egui::Painter, track: usize, lane: Rect, x: impl Fn(u64) -> f32) {
        if !self.tracks.contains(&track) {
            return;
        }
        let first = self.shown.partition_point(|b| x(b.0) < lane.left());
        for (at, pulse) in &self.shown[first..] {
            let x = x(*at);
            if x > lane.right() {
                break;
            }
            let wide = PULSES.iter().find(|(p, ..)| p == pulse).map_or(1., |p| p.2);
            p.vline(x, lane.y_range(), Stroke::new(wide, C::WHITE));
        }
    }
    /// Cuts at the beats that show. A setting can have changed in this very
    /// frame.
    fn cuts(&self, studio: &Studio) -> Option<Action> {
        let range = &self.found.as_ref()?.source.range;
        let beats = self.shown.iter().map(|b| b.0);
        let cuts: BTreeMap<_, _> =
            brotools_engine::beat_cuts(beats, range, studio.frames_of(self.pad));
        (!self.shown.is_empty()).then_some(Action::Command(Command::SeparateBeats(cuts)))
    }
    fn face(&mut self, ui: &mut egui::Ui) -> Option<Press> {
        let mut press = None;
        egui::Frame::NONE.inner_margin(8).show(ui, |ui| {
            // The lines between the columns would take all the height.
            let columns = vec2(ui.available_width(), 168.);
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
                ui.vertical(|ui| press = self.detection(ui).or(press));
            });
            ui.add_space(4.);
            ui.horizontal(|ui| {
                let busy = match self.job {
                    Some(_) => "Analyzing…",
                    None => self.fault.as_ref().unwrap_or(&self.message),
                };
                ui.label(RichText::new(busy).size(11.).color(HEAD));
            });
        });
        press
    }
    fn operation(&mut self, ui: &mut egui::Ui) {
        ui.strong("Operation");
        // MIDI comes with the markers and the grooves.
        egui::ComboBox::from_id_salt("operation")
            .selected_text("Audio")
            .show_ui(ui, |ui| {
                _ = ui.selectable_label(true, "Audio");
                menus::later(ui, &["MIDI"]);
            });
        for mode in MODES {
            let own = mode == "Clip Separation";
            ui.add_enabled(own, egui::RadioButton::new(own, mode));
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
        press.clicked().then_some(Press::Capture)
    }
    fn detection(&mut self, ui: &mut egui::Ui) -> Option<Press> {
        let mut press = None;
        ui.strong("Detection");
        ui.horizontal(|ui| {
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
            if ui.button("Analyze").clicked() {
                press = Some(Press::Analyze);
            }
        });
        ui.label("Sensitivity");
        ui.add(egui::Slider::new(&mut self.sensitivity, 0..=100).suffix("%"));
        ui.label("Resolution");
        ui.horizontal(|ui| {
            for (pulse, name, _) in PULSES {
                ui.radio_value(&mut self.down_to, pulse, name);
            }
        });
        ui.horizontal(|ui| {
            let label = ui.label("Trigger Pad");
            ui.add(
                egui::DragValue::new(&mut self.pad)
                    .range(0..=50)
                    .suffix(" ms"),
            )
            .labelled_by(label.id);
            let ready = self.job.is_none() && !self.shown.is_empty();
            if ui
                .add_enabled(ready, egui::Button::new("Separate"))
                .clicked()
            {
                press = Some(Press::Separate);
            }
        });
        press
    }
}

#[cfg(test)]
#[path = "detective_tests.rs"]
mod tests;
