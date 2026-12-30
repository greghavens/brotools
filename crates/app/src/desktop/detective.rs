//! The Beat Detective window. It finds the beats in the selection, shows them
//! as lines in the tracks and cuts clips there.
use super::*;
use brotools_engine::{Clip, Emphasis, Meter, Passage, Pulse, Recorded, Transient};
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
const SIZE: egui::Vec2 = vec2(616., 250.);
const CHANGED: &str = "The selection or its audio changed. Click Analyze again.";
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

/// A stretch of a recording on the timeline: its files and channel, how far
/// it lies behind its own start, and from where to where it plays.
type Stretch = (PathBuf, Option<PathBuf>, Option<u8>, i128, u64, u64);
/// What is heard on each track. Cuts change nothing about it.
type Content = BTreeSet<Vec<Stretch>>;

/// What an analysis goes by.
#[derive(Clone, PartialEq)]
struct Source {
    path: PathBuf,
    range: Range<u64>,
    content: Content,
}
struct Job {
    source: Source,
    tracks: BTreeSet<usize>,
    /// Nobody waits for it any more.
    gone: Arc<AtomicBool>,
    work: thread::JoinHandle<Vec<Transient>>,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.gone.store(true, Relaxed);
    }
}
struct Found {
    source: Source,
    all: Vec<Transient>,
    /// The state of the session that it was last seen to fit.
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

/// What is heard on these tracks in a range, each stretch as long as its
/// recording goes on, however many clips it is cut into.
fn content(doc: &Session, tracks: impl IntoIterator<Item = usize>, range: &Range<u64>) -> Content {
    let of = |t: usize| {
        let track = doc.tracks.get(t)?;
        let clips = track.sounding();
        let mut out = Vec::<Stretch>::new();
        for part in track.heard_in(range) {
            let clip: &Clip = &clips[part.clip];
            let behind = i128::from(part.at.start) - i128::from(part.from);
            let right = clip.right.as_ref().map(|r| r.media.clone());
            let own = (clip.media.clone(), right, clip.props.channel, behind);
            let last = out.last_mut().filter(|l| {
                l.5 == part.at.start && (&l.0, &l.1, &l.2, &l.3) == (&own.0, &own.1, &own.2, &own.3)
            });
            match last {
                Some(last) => last.5 = part.at.end,
                None => out.push((own.0, own.1, own.2, own.3, part.at.start, part.at.end)),
            }
        }
        (!out.is_empty()).then_some(out)
    };
    tracks.into_iter().filter_map(of).collect()
}

impl Studio {
    pub(super) fn open_detective(&mut self) {
        if self.doc.is_none() {
            self.status = "Error · open a session".into();
        } else if self.editing.detective.is_none() {
            self.editing.detective = Some(Detective::default());
        }
    }
    /// The audio tracks of the selection, its range and what is heard there.
    fn evidence(&self) -> Result<(BTreeSet<usize>, Source)> {
        let area = self.work()?;
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let tracks = doc.linked(area.tracks);
        let content = content(doc, tracks.iter().copied(), &area.range);
        let source = Source {
            path: self.path.clone(),
            range: area.range,
            content,
        };
        Ok((tracks, source))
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
        let tick = |at: u64| bars.tick(at) as f64;
        let long = range.end - range.start;
        let (from, to) = (tick(range.start), tick(range.end));
        let slack = bars.ppq() as f64 / 100.;
        let even = (1..8).all(|n| {
            let at = range.start + long / 8 * n;
            let part = (at - range.start) as f64 / long as f64;
            (tick(at) - from - part * (to - from)).abs() <= slack.max(1.)
        });
        let last = range.end.saturating_sub(1).max(range.start);
        match even && bars.signature(last) == (beats, unit) {
            true => Ok(()),
            false => Err("The tempo or the meter changes within the selection".into()),
        }
    }
    /// Begins to look for sounds, on a thread of its own.
    fn analyze(&self, d: &mut Detective) -> Result<()> {
        let (tracks, source) = self.evidence()?;
        self.passage(d, source.range.clone())?;
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let mut all = Vec::new();
        for &t in &tracks {
            let mut own = Vec::<(Recorded, i128, Range<u64>)>::new();
            for part in doc.tracks[t].heard_in(&source.range) {
                let clip = self.peaks.get(t).and_then(|p| p.get(part.clip));
                let behind = i128::from(part.at.start) - i128::from(part.from);
                for sound in clip.into_iter().flatten() {
                    let new = sound.source();
                    let same = |(old, far, at): &&mut (Recorded, i128, Range<u64>)| {
                        let one = Arc::ptr_eq(old.audio(), new.audio()) && old.side() == new.side();
                        one && *far == behind && at.end == part.at.start
                    };
                    match own.iter_mut().rev().find(same) {
                        Some(last) => last.2.end = part.at.end,
                        None => own.push((new, behind, part.at.clone())),
                    }
                }
            }
            all.push(own);
        }
        if all.iter().all(Vec::is_empty) {
            return Err("There is no audio in the selection".into());
        }
        let (rate, how) = (doc.sample_rate, d.how);
        let gone = Arc::new(AtomicBool::new(false));
        let stop = gone.clone();
        let look = move || {
            let mut heard = Vec::new();
            for (recorded, behind, at) in all.into_iter().flatten() {
                if stop.load(Relaxed) {
                    return vec![];
                }
                let place = |at: u64, by: i128| u64::try_from(i128::from(at) + by).unwrap_or(0);
                let range = place(at.start, -behind)..place(at.end, -behind);
                let mut own = recorded.transients_in(&range, rate, how);
                own.iter_mut().for_each(|t| t.at = place(t.at, behind));
                heard.push(own);
            }
            brotools_engine::beats_of(heard, rate)
        };
        let work = thread::Builder::new().name("beats".into()).spawn(look)?;
        d.found = None;
        d.job = Some(Job {
            source,
            tracks,
            gone,
            work,
        });
        Ok(())
    }
    /// Keeps what shows in step with the search, the selection and the session.
    fn follow_beats(&self, d: &mut Detective) {
        if d.job.as_ref().is_some_and(|j| j.work.is_finished()) {
            let mut job = d.job.take();
            // Joining takes the thread out of the job.
            let done = job.as_mut().map(|j| {
                let empty = thread::spawn(Vec::new);
                let work = std::mem::replace(&mut j.work, empty);
                (j.source.clone(), j.tracks.clone(), work.join())
            });
            if let Some((source, tracks, all)) = done {
                let now = self.evidence();
                let fits = now.is_ok_and(|n| (&n.0, &n.1) == (&tracks, &source));
                match all {
                    Ok(all) if fits => {
                        d.message = match all.is_empty() {
                            true => "No beats were found".into(),
                            false => String::new(),
                        };
                        d.found = Some(Found {
                            source,
                            all,
                            seen: self.history.revision(),
                        });
                    }
                    Ok(_) => d.message = CHANGED.into(),
                    Err(_) => d.message = "The analysis failed".into(),
                }
            }
        }
        let revision = self.history.revision();
        if let (Some(found), Some(doc)) = (&mut d.found, &self.doc)
            && found.seen != revision
        {
            // Wherever its tracks are by now.
            let all = content(doc, 0..doc.tracks.len(), &found.source.range);
            match found.source.content.is_subset(&all) {
                true => found.seen = revision,
                false => {
                    d.found = None;
                    d.message = CHANGED.into();
                }
            }
        }
        d.shown.clear();
        d.tracks.clear();
        d.fault = None;
        // More or other tracks can be selected by now, as long as the range is
        // the same.
        if let (Some(found), Some(doc), Ok(area)) = (&d.found, &self.doc, self.work())
            && (&found.source.path, &found.source.range) == (&self.path, &area.range)
        {
            match self.passage(d, area.range) {
                Ok(passage) => {
                    let all = &found.all;
                    d.shown = brotools_engine::triggers(all, &passage, d.sensitivity, d.down_to);
                    d.tracks = doc.linked(area.tracks);
                }
                Err(e) => d.fault = Some(e.to_string()),
            }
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
        let before = (d.shown.clone(), d.tracks.clone());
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
        self.follow_beats(&mut d);
        let act = (press == Some(Press::Separate))
            .then(|| d.cuts(self))
            .flatten();
        if d.job.is_some() {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
        // The tracks were drawn before this window.
        if before != (d.shown.clone(), d.tracks.clone()) {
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
        for (at, pulse) in &self.shown {
            let x = x(*at);
            if lane.x_range().contains(x) {
                let wide = PULSES.iter().find(|(p, ..)| p == pulse).map_or(1., |p| p.2);
                p.vline(x, lane.y_range(), Stroke::new(wide, C::WHITE));
            }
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
            ui.horizontal_top(|ui| {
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
