//! The MIDI Operations window. It stays open and works on the notes that are
//! selected when Apply is pressed.
use super::*;
use brotools_engine::midi::{Grid, Score};
use brotools_engine::{
    ClipMoves, Clips, Criteria, Duration, Feel, Length, Level, Lines, Notes, Performed, Pick,
    Pitch, Ramp, Shape, Split, Velocity,
};
use edits::Command;
use std::{
    collections::{BTreeSet, HashMap},
    ops::{Range, RangeInclusive},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Page {
    Quantize,
    Restore,
    Flatten,
    Velocity,
    Duration,
    Transpose,
    Pick,
    Input,
    Step,
}
impl Page {
    const ALL: [(Self, &str); 9] = [
        (Self::Quantize, "Quantize"),
        (Self::Restore, "Restore Performance"),
        (Self::Flatten, "Flatten Performance"),
        (Self::Velocity, "Change Velocity"),
        (Self::Duration, "Change Duration"),
        (Self::Transpose, "Transpose"),
        (Self::Pick, "Select/Split Notes"),
        (Self::Input, "Input Quantize"),
        (Self::Step, "Step Input"),
    ];
}
/// What Apply does, with the seed of its random part.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Change {
    Velocity(Velocity, u64),
    Duration(Duration, u64),
    Transpose(Pitch),
    Quantize(Quantizing),
    /// The same for the sounds within clips on Elastic Audio tracks.
    Events(Quantizing),
    Restore(Performed),
    Flatten(Performed),
}
/// What to quantize, and how.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Quantizing {
    pub to: brotools_engine::Quantize,
    /// A template in place of a grid.
    pub groove: Option<(Arc<brotools_engine::Groove>, Feel)>,
    pub audio: bool,
    pub seed: u64,
}
impl Quantizing {
    pub fn notes(&self) -> bool {
        self.groove.is_some() || self.to.starts || self.to.ends
    }
}
impl Change {
    /// Returns where the notes are now.
    pub fn apply(&self, doc: &mut Session, notes: &Notes) -> Result<Notes> {
        match self {
            Self::Velocity(to, seed) => doc.change_velocity(notes, *to, *seed),
            Self::Duration(to, seed) => doc.change_duration(notes, *to, *seed),
            Self::Transpose(to) => doc.transpose_notes(notes, *to),
            Self::Quantize(how) => match &how.groove {
                Some((groove, feel)) => doc.groove_notes(notes, groove, feel),
                None => doc.quantize_notes(notes, &how.to, how.seed),
            },
            Self::Events(_) => Err("sounds within clips are quantized on their own".into()),
            Self::Restore(what) => doc.restore_notes(notes, *what),
            Self::Flatten(what) => doc.flatten_notes(notes, *what),
        }
    }
    /// Whether notes and audio clips are meant, and what becomes of them, for
    /// the operations that take both.
    pub fn both(&self) -> Option<(bool, bool, &'static str)> {
        match self {
            Self::Quantize(how) => Some((how.notes(), how.audio, "Quantized")),
            Self::Restore(what) => Some((true, what.timing, "Restored")),
            Self::Flatten(what) => Some((true, what.timing, "Flattened")),
            _ => None,
        }
    }
    /// How far it moves each clip.
    pub fn moves(&self, doc: &Session, clips: &Clips) -> Result<ClipMoves> {
        match self {
            Self::Quantize(how) => match &how.groove {
                Some((groove, feel)) => doc.groove_quantize_moves(clips, groove, feel),
                None => doc.quantize_moves(clips, &how.to, how.seed),
            },
            Self::Restore(_) => doc.restore_moves(clips),
            _ => Ok(ClipMoves::new()),
        }
    }
    pub fn apply_audio(&self, doc: &mut Session, clips: &Clips) -> Result<()> {
        match self {
            Self::Quantize(how) => match &how.groove {
                Some((groove, feel)) => doc.groove_audio(clips, groove, feel),
                None => doc.quantize_audio(clips, &how.to, how.seed),
            },
            Self::Restore(_) => doc.restore_audio(clips),
            Self::Flatten(_) => doc.flatten_audio(clips),
            _ => Ok(()),
        }
    }
}

/// Where picked notes go.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Target {
    /// Whether they are cut.
    Clipboard(bool),
    Tracks(Split),
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    All,
    Between,
    Top,
    Bottom,
}
/// The page that picks notes. Beats and ticks are kept as ticks, and the first
/// beat of a bar is 1.
struct Picking {
    way: Way,
    between: (u8, u8),
    top: u8,
    bottom: u8,
    velocity: (bool, (u8, u8)),
    duration: (bool, (u64, u64)),
    position: (bool, (u64, u64)),
    split: bool,
    cut: bool,
    /// The clipboard, a track, or one for each pitch.
    to: u8,
    controllers: bool,
}
const PLACES: [&str; 3] = ["The Clipboard", "A New Track", "A New Track per Pitch"];
impl Picking {
    fn what(&self) -> (Criteria, Option<Target>) {
        let beat = |at: u64| (at / QUARTER, at % QUARTER);
        let by = Criteria {
            pick: match self.way {
                Way::All => Pick::All,
                Way::Between => Pick::Between(self.between.0, self.between.1),
                Way::Top => Pick::Top(self.top),
                Way::Bottom => Pick::Bottom(self.bottom),
            },
            velocity: self.velocity.0.then_some(self.velocity.1),
            duration: self.duration.0.then_some(self.duration.1),
            position: (self.position.0)
                .then_some((beat(self.position.1.0), beat(self.position.1.1))),
        };
        let to = match self.to {
            0 => Target::Clipboard(self.cut),
            to => Target::Tracks(Split {
                cut: self.cut,
                pitches: to == 2,
                controllers: self.controllers,
            }),
        };
        (by, self.split.then_some(to))
    }
    fn rows(&mut self, ui: &mut egui::Ui) {
        let way = &mut self.way;
        choice(ui, way, Way::All, "All notes", |_| false);
        choice(ui, way, Way::Between, "Notes between", |ui| {
            two(ui, &mut self.between, pitch)
        });
        for (this, name, count) in [
            (Way::Top, "Top", &mut self.top),
            (Way::Bottom, "Bottom", &mut self.bottom),
        ] {
            choice(ui, way, this, name, |ui| {
                let changed = typed(ui, count, 1..=127, 0.1, |v| v.to_string(), whole);
                ui.label("of each chord");
                changed
            });
        }
        switched(ui, &mut self.velocity, "Velocity between", |ui, v| {
            two(ui, v, velocity)
        });
        switched(ui, &mut self.duration, "Duration between", |ui, v| {
            two(ui, v, length)
        });
        switched(ui, &mut self.position, "Position between", |ui, v| {
            two(ui, v, beat)
        });
        skin::radio_value(ui, &mut self.split, false, "Select notes");
        ui.end_row();
        let split = &mut self.split;
        choice(ui, split, true, "Split notes:", |ui| {
            let was = (self.cut, self.to);
            egui::ComboBox::from_id_salt("copy or cut")
                .width(60.)
                .selected_text(if self.cut { "Cut" } else { "Copy" })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.cut, false, "Copy");
                    ui.selectable_value(&mut self.cut, true, "Cut");
                });
            ui.label("to");
            egui::ComboBox::from_id_salt("where notes go")
                .width(150.)
                .selected_text(PLACES[usize::from(self.to)])
                .show_ui(ui, |ui| {
                    for (to, name) in (0..).zip(PLACES) {
                        ui.selectable_value(&mut self.to, to, name);
                    }
                });
            (self.cut, self.to) != was
        });
        ui.label("");
        let controllers =
            egui::Checkbox::new(&mut self.controllers, "Include all continuous MIDI data");
        ui.add_enabled(self.split && self.to > 0, controllers);
        ui.end_row();
    }
}
/// The lowest and the highest value of a range.
fn two<T>(ui: &mut egui::Ui, range: &mut (T, T), field: fn(&mut egui::Ui, &mut T) -> bool) -> bool {
    let low = field(ui, &mut range.0);
    ui.label("and");
    field(ui, &mut range.1) | low
}
/// The operations of a page that share its limits and its random part.
#[derive(Clone, Copy, Debug, PartialEq)]
enum How {
    Set,
    Add,
    Subtract,
    Scale,
    Legato,
    Part,
    Pedal,
    Smooth,
    SmoothScale,
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Move {
    By,
    FromTo,
    To,
    InKey,
}
/// The values of a page, which stay while another operation is chosen.
#[derive(Clone, Debug)]
struct Values<T> {
    how: How,
    set: T,
    add: T,
    subtract: T,
    scale: u16,
    smooth: (T, T),
    percent: (u16, u16),
    curve: i8,
    limit: (bool, T, T),
    random: (bool, u8),
}
impl<T: Copy> Values<T> {
    fn new(set: T, by: T, low: T, high: T) -> Self {
        Self {
            how: How::Set,
            set,
            add: by,
            subtract: by,
            scale: 100,
            smooth: (high, low),
            percent: (100, 50),
            curve: 0,
            limit: (false, low, high),
            random: (false, 50),
        }
    }
    fn smooth(&self) -> Ramp<T> {
        let (from, to) = self.smooth;
        let curve = self.curve;
        Ramp { from, to, curve }
    }
    fn percent(&self) -> Ramp<u16> {
        let (from, to) = self.percent;
        let curve = self.curve;
        Ramp { from, to, curve }
    }
    fn limit(&self) -> Option<(T, T)> {
        self.limit.0.then_some((self.limit.1, self.limit.2))
    }
    fn random(&self) -> u8 {
        if self.random.0 { self.random.1 } else { 0 }
    }
    /// Rows for all but what only lengths have.
    fn first(&mut self, ui: &mut egui::Ui, field: Field<T>) {
        let how = &mut self.how;
        let mut row = |name, this, value| {
            choice(ui, how, this, name, |ui| field(ui, value));
        };
        row("Set all to:", How::Set, &mut self.set);
        row("Add:", How::Add, &mut self.add);
        row("Subtract:", How::Subtract, &mut self.subtract);
        choice(ui, how, How::Scale, "Scale by:", |ui| {
            percent(ui, &mut self.scale)
        });
    }
    fn last(&mut self, ui: &mut egui::Ui, smooth: [&str; 2], field: Field<T>) {
        let how = &mut self.how;
        let (from, to) = &mut self.smooth;
        choice(ui, how, How::Smooth, smooth[0], |ui| {
            let from = field(ui, from);
            ui.label("to");
            field(ui, to) | from
        });
        let (from, to) = &mut self.percent;
        choice(ui, how, How::SmoothScale, smooth[1], |ui| {
            let from = percent(ui, from);
            ui.label("to");
            percent(ui, to) | from
        });
        ui.label("Curve:");
        ui.horizontal(|ui| {
            let curve = &mut self.curve;
            typed(ui, curve, -99..=99, 1., |v| v.to_string(), whole);
            ui.add(egui::Slider::new(curve, -99..=99).show_value(false));
        });
        ui.end_row();
        let (on, low, high) = &mut self.limit;
        ui.checkbox(on, "Limit to:");
        ui.horizontal(|ui| {
            let low = field(ui, low);
            ui.label("to");
            *on |= field(ui, high) | low;
        });
        ui.end_row();
        let (on, by) = &mut self.random;
        ui.checkbox(on, "Randomize:");
        *on |= typed(ui, by, 1..=100, 1., |v| format!("{v}%"), read_percent);
        ui.end_row();
    }
}
type Field<T> = fn(&mut egui::Ui, &mut T) -> bool;

/// The settings of the Quantize page. Those with a switch count while it is on.
#[derive(Clone, Debug)]
pub(super) struct Settings {
    starts: bool,
    ends: bool,
    keep: bool,
    audio: bool,
    /// Sounds within clips, in place of whole ones.
    events: bool,
    /// The grid of the session, if there is none.
    pub note: Option<(u8, Shape)>,
    tuplet: (bool, (u8, u8)),
    pub offset: (bool, i16),
    pub swing: (bool, u16),
    include: (bool, u8),
    exclude: (bool, u8),
    pub strength: (bool, u8),
    random: (bool, u8),
    /// In place of all grids.
    pub groove: Option<grooves::Chosen>,
    recall: bool,
    copy_name: String,
    copy_comment: String,
    timing: (bool, u16),
    duration: (bool, u16),
    velocity: (bool, u16),
    pre: bool,
    /// Why a template could not be taken.
    refused: Option<String>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            starts: true,
            ends: false,
            keep: true,
            audio: false,
            events: false,
            note: Some((16, Shape::Straight)),
            tuplet: (false, (3, 2)),
            offset: (false, 0),
            swing: (false, 50),
            include: (false, 50),
            exclude: (false, 10),
            strength: (false, 75),
            random: (false, 5),
            groove: None,
            recall: false,
            copy_name: String::new(),
            copy_comment: String::new(),
            timing: (true, 100),
            duration: (false, 100),
            velocity: (true, 100),
            pre: false,
            refused: None,
        }
    }
}
const FOLLOW: &str = "Follow Bars|Beats Grid";
fn note_name(note: Option<(u8, Shape)>) -> String {
    let Some((note, shape)) = note else {
        return FOLLOW.into();
    };
    let shape = match shape {
        Shape::Straight => "",
        Shape::Dotted => " dotted",
        Shape::Triplet => " triplet",
    };
    format!("1/{note}{shape}")
}
/// A value with a switch. A new value also turns it on.
pub(super) fn switched<T>(
    ui: &mut egui::Ui,
    (on, value): &mut (bool, T),
    name: &str,
    fields: impl FnOnce(&mut egui::Ui, &mut T) -> bool,
) {
    ui.checkbox(on, name);
    *on |= ui.horizontal(|ui| fields(ui, value)).inner;
    ui.end_row();
}
pub(super) fn upto(ui: &mut egui::Ui, value: &mut u8, range: RangeInclusive<u8>) -> bool {
    typed(ui, value, range, 1., |v| format!("{v}%"), read_percent)
}
impl Settings {
    /// Whether an option is on that the toolbars do not show.
    pub fn has_more(&self) -> bool {
        let fields = [self.include, self.exclude, self.random];
        self.tuplet.0 || self.offset.0 || fields.iter().any(|f| f.0)
    }
    pub fn grid_name(&self) -> String {
        if let Some(groove) = &self.groove {
            return groove.name.clone();
        }
        match self.note {
            None => "Follow Grid".into(),
            Some((_, Shape::Straight)) => note_name(self.note) + " note",
            _ => note_name(self.note),
        }
    }
    /// The symbol next to its name.
    pub fn grid_art(&self) -> Option<&'static str> {
        let Some((part, shape)) = self.note else {
            return Some("timebase-ticks");
        };
        let (dotted, triplet) = (shape == Shape::Dotted, shape == Shape::Triplet);
        icons::note_beside(part.into(), dotted, triplet)
    }
    /// The entries of the Quantize Grid menu. True if another one was chosen.
    pub fn grids(&mut self, ui: &mut egui::Ui) -> bool {
        let shapes = [Shape::Straight, Shape::Dotted, Shape::Triplet];
        let notes = [1, 2, 4, 8, 16, 32, 64].into_iter();
        let notes = notes.flat_map(|n| shapes.map(|shape| Some((n, shape))));
        let mut new = false;
        for note in notes.chain([None]) {
            let on = self.groove.is_none() && self.note == note;
            if ui.selectable_label(on, note_name(note)).clicked() && !on {
                (self.note, self.groove, new) = (note, None, true);
            }
        }
        new
    }
    /// To this grid, for notes or audio clips.
    #[cfg(test)]
    pub fn only(starts: bool, audio: bool, grid: Grid) -> Change {
        let own = Self {
            starts,
            audio,
            ..Self::default()
        };
        Change::Quantize(own.how(1, grid).unwrap())
    }
    fn how(&self, seed: u64, grid: Grid) -> Result<Quantizing> {
        let (note, kind) = match (self.note, grid) {
            (Some(note), _) => note,
            (None, Grid::Quarter) => (4, Shape::Straight),
            (None, Grid::Eighth) => (8, Shape::Straight),
            (None, Grid::EighthTriplet) => (8, Shape::Triplet),
            (None, Grid::Sixteenth) => (16, Shape::Straight),
            (None, Grid::ThirtySecond) => (32, Shape::Straight),
            _ if self.groove.is_some() => (16, Shape::Straight),
            _ => return Err("the grid is not in bars and beats. Choose a note value".into()),
        };
        fn own<T: Copy>(value: &(bool, T)) -> Option<T> {
            value.0.then_some(value.1)
        }
        let feel = Feel {
            timing: own(&self.timing),
            duration: own(&self.duration),
            velocity: own(&self.velocity),
            pre: self.pre,
        };
        let groove = self.groove.as_ref().map(|g| (g.groove.clone(), feel));
        let sounds = self.audio || self.events;
        if groove.is_none() && !self.starts && !self.ends && !sounds {
            return Err("choose what to quantize".into());
        }
        let to = brotools_engine::Quantize {
            starts: self.starts,
            ends: self.ends,
            keep: self.keep,
            lines: Lines {
                note,
                kind,
                tuplet: own(&self.tuplet),
                offset: own(&self.offset).unwrap_or(0).into(),
                swing: own(&self.swing).unwrap_or(0),
            },
            include: own(&self.include),
            exclude: own(&self.exclude),
            strength: own(&self.strength).unwrap_or(100),
            random: own(&self.random).unwrap_or(0),
        };
        let audio = self.audio;
        Ok(Quantizing {
            to,
            groove,
            audio,
            seed,
        })
    }
    /// Clips move as they are, or the sounds within them do.
    fn sounds(&mut self, ui: &mut egui::Ui) {
        if ui
            .checkbox(&mut self.events, "Elastic Audio Events")
            .clicked()
            && self.events
        {
            self.audio = false;
        }
        if ui.checkbox(&mut self.audio, "Audio Clips").clicked() && self.audio {
            self.events = false;
        }
    }
    /// The menu of all grids, and with `grooves` of templates as well.
    fn grid_row(&mut self, ui: &mut egui::Ui, grooves: bool) {
        ui.label("Quantize Grid:");
        let name = match &self.groove {
            Some(groove) => groove.name.clone(),
            None => note_name(self.note),
        };
        egui::ComboBox::from_id_salt("quantize grid")
            .width(170.)
            .selected_text(name)
            .show_ui(ui, |ui| {
                if self.grids(ui) {
                    self.refused = None;
                }
                if grooves {
                    ui.separator();
                    let was = self.groove.clone();
                    let refused = grooves::menu(ui, &mut self.groove);
                    if refused.is_some() {
                        self.refused = refused;
                    } else if let Some(now) = &self.groove
                        && was
                            .as_ref()
                            .is_none_or(|old| !Arc::ptr_eq(&old.groove, &now.groove))
                    {
                        self.refused = None;
                        self.copy_name.clear();
                        self.copy_comment.clone_from(&now.groove.comment);
                        self.recall_options();
                    }
                }
            });
        ui.end_row();
        if let Some(refused) = &self.refused {
            ui.label("");
            ui.colored_label(skin::RED, refused);
            ui.end_row();
        }
    }
    fn recall_options(&mut self) {
        if self.recall
            && let Some(options) = self.groove.as_ref().and_then(|g| g.groove.options)
        {
            self.timing = options.timing;
            self.duration = options.duration;
            self.velocity = options.velocity;
            self.pre = options.pre;
        }
    }
    fn options(&self) -> brotools_engine::GrooveOptions {
        brotools_engine::GrooveOptions {
            timing: self.timing,
            duration: self.duration,
            velocity: self.velocity,
            pre: self.pre,
        }
    }
    /// The page while a groove template is chosen.
    fn groove_rows(&mut self, ui: &mut egui::Ui) {
        self.grid_row(ui, true);
        ui.label("");
        if ui
            .checkbox(&mut self.recall, "Recall with Template")
            .changed()
        {
            self.recall_options();
        }
        ui.end_row();
        if let Some(chosen) = &self.groove {
            ui.label("");
            ui.label(chosen.groove.about());
            ui.end_row();
            if !chosen.groove.comment.is_empty() {
                ui.label("Comments:");
                ui.add(egui::Label::new(&chosen.groove.comment).wrap());
                ui.end_row();
            }
        }
        ui.label("What to Quantize:");
        ui.vertical(|ui| self.sounds(ui));
        ui.end_row();
        ui.label("");
        ui.checkbox(&mut self.pre, "Pre-Quantize");
        ui.end_row();
        for (name, value) in [
            ("Timing:", &mut self.timing),
            ("Duration:", &mut self.duration),
            ("Velocity:", &mut self.velocity),
        ] {
            switched(ui, value, name, |ui, by| {
                let slider = egui::Slider::new(by, 0..=200).suffix("%");
                ui.add(slider).changed()
            });
        }
        ui.label("");
        ui.collapsing("Save Template As…", |ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.copy_name)
                    .hint_text("Folder/Name")
                    .char_limit(200),
            );
            ui.add(
                egui::TextEdit::multiline(&mut self.copy_comment)
                    .hint_text("Comments")
                    .desired_rows(2)
                    .char_limit(brotools_engine::GROOVE_COMMENT),
            );
            if ui.button("Save New Template").clicked()
                && let Some(chosen) = &self.groove
            {
                match chosen.save_copy(
                    ui.ctx(),
                    &self.copy_name,
                    &self.copy_comment,
                    self.options(),
                ) {
                    Ok(saved) => {
                        self.groove = Some(saved);
                        self.copy_name.clear();
                        self.refused = None;
                    }
                    Err(e) => self.refused = Some(e.to_string()),
                }
            }
        });
        ui.end_row();
    }
    /// `clips` tells whether there can be audio clips to move.
    fn rows(&mut self, ui: &mut egui::Ui, clips: bool) {
        if !clips {
            // Takes go to a grid.
            self.groove = None;
        }
        if self.groove.is_some() {
            return self.groove_rows(ui);
        }
        ui.label("What to Quantize:");
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.starts, "Note On");
                ui.checkbox(&mut self.ends, "Note Off");
            });
            let one = self.starts != self.ends;
            let keep = egui::Checkbox::new(&mut self.keep, "Preserve Note Duration");
            ui.add_enabled(one, keep);
            if clips {
                self.sounds(ui);
            }
        });
        ui.end_row();
        self.grid_row(ui, clips);
        switched(ui, &mut self.tuplet, "Tuplet:", |ui, (notes, of)| {
            let one = typed(ui, notes, 1..=99, 0.1, |v| v.to_string(), whole);
            ui.label("in time of");
            typed(ui, of, 1..=99, 0.1, |v| v.to_string(), whole) | one
        });
        switched(ui, &mut self.offset, "Offset Grid by:", |ui, by| {
            number(ui, by, -9_999..=9_999, " ticks")
        });
        switched(ui, &mut self.swing, "Swing:", |ui, by| {
            let (id, range) = (shared(ui, "Swing"), (0..=300, 1.));
            typed_as(ui, id, by, range, |v| format!("{v}%"), read_percent)
        });
        switched(ui, &mut self.include, "Include Within:", |ui, by| {
            upto(ui, by, 0..=100)
        });
        switched(ui, &mut self.exclude, "Exclude Within:", |ui, by| {
            upto(ui, by, 0..=100)
        });
        switched(ui, &mut self.strength, "Strength:", |ui, by| {
            let (id, range) = (shared(ui, "Strength"), (0..=100, 1.));
            typed_as(ui, id, by, range, |v| format!("{v}%"), read_percent)
        });
        switched(ui, &mut self.random, "Randomize:", |ui, by| {
            upto(ui, by, 1..=100)
        });
    }
}

/// One operation. A new value for it also chooses it.
fn choice<T: PartialEq>(
    ui: &mut egui::Ui,
    how: &mut T,
    this: T,
    name: &str,
    fields: impl FnOnce(&mut egui::Ui) -> bool,
) {
    let picked = skin::radio(ui, *how == this, name).clicked();
    if ui.horizontal(fields).inner || picked {
        *how = this;
    }
    ui.end_row();
}
fn percent(ui: &mut egui::Ui, value: &mut u16) -> bool {
    typed(ui, value, 1..=400, 1., |v| format!("{v}%"), read_percent)
}
pub(super) fn velocity(ui: &mut egui::Ui, value: &mut u8) -> bool {
    typed(ui, value, 1..=127, 1., |v| v.to_string(), whole)
}
/// A beat of the bar, and ticks.
fn beat(ui: &mut egui::Ui, value: &mut u64) -> bool {
    let show = |v| quarters(v as u64);
    let read = |text: &str| Some(read_quarters(text).filter(|t| *t >= QUARTER)? as f64);
    typed(ui, value, QUARTER..=129 * QUARTER - 1, 10., show, read)
}
/// Quarter notes and ticks.
fn length(ui: &mut egui::Ui, value: &mut u64) -> bool {
    let show = |v| quarters(v as u64);
    let read = |text: &str| Some(read_quarters(text)? as f64);
    typed(ui, value, 0..=999 * QUARTER + 959, 10., show, read)
}
fn pitch(ui: &mut egui::Ui, value: &mut u8) -> bool {
    let read = |text: &str| read_key(text).map(f64::from);
    typed(ui, value, 0..=127, 0.2, |v| key_name(v as u8), read)
}
fn number(ui: &mut egui::Ui, value: &mut i16, range: RangeInclusive<i16>, unit: &str) -> bool {
    let read = |text: &str| whole(text.trim_end_matches(unit));
    typed(ui, value, range, 0.1, |v| format!("{v}{unit}"), read)
}
fn read_percent(text: &str) -> Option<f64> {
    whole(text.trim_end_matches('%'))
}
pub(super) fn whole(text: &str) -> Option<f64> {
    Some(f64::from(text.trim().parse::<i32>().ok()?))
}
/// What is written in the fields of the window.
#[derive(Clone, Default)]
struct Typed {
    /// The field being written in, its text, whether that can be read and its
    /// page.
    editing: Option<(egui::Id, String, bool, u8)>,
    /// What the toolkit calls that field while it has the keyboard.
    own: Option<egui::Id>,
    /// Texts that could not be read when their field was left, until they are
    /// put right. Those of other pages wait there, with the page.
    wrong: HashMap<egui::Id, (String, bool, u8)>,
    /// What is being written in a toolbar, as long as it cannot be read.
    bar: Option<InBar>,
    shown: Vec<egui::Id>,
    page: u8,
    entered: bool,
}
#[derive(Clone)]
struct InBar {
    field: egui::Id,
    /// The field of the page with the same value.
    of: egui::Id,
    text: String,
    /// Whether it was drawn since the window looked last.
    seen: bool,
}
impl Typed {
    fn id() -> egui::Id {
        egui::Id::new("fields of the MIDI operations")
    }
    fn of(ctx: &egui::Context) -> Self {
        ctx.data(|d| d.get_temp(Self::id())).unwrap_or_default()
    }
    fn keep(self, ctx: &egui::Context) {
        ctx.data_mut(|d| d.insert_temp(Self::id(), self));
    }
    /// The first field of this page that cannot be read, here or in a toolbar.
    fn unreadable(&self) -> Option<egui::Id> {
        let wrong = |id: &&egui::Id| {
            if self.bar.as_ref().is_some_and(|b| b.of == **id) {
                return true;
            }
            let editing = self.editing.as_ref().filter(|e| e.0 == **id);
            let own = editing.map(|e| e.2);
            own.or(self.wrong.get(*id).map(|w| w.1)) == Some(false)
        };
        self.shown.iter().find(wrong).copied()
    }
    /// Whether anything on this page cannot be read, also while it is written.
    fn unread(&self, page: Page) -> bool {
        let editing = self.editing.iter().map(|e| (e.2, e.3));
        let bar = self.bar.iter().map(|_| (false, Page::Quantize as u8));
        let wrong = self.wrong.values().map(|w| (w.1, w.2));
        let mut all = editing.chain(bar).chain(wrong);
        all.any(|(fine, on)| !fine && on == page as u8)
    }
    /// The field being written in went away with its page or the window, or lost
    /// the keyboard while a dialog hid it. What cannot be read waits as if the
    /// field had been left.
    fn left(&mut self, ctx: &egui::Context) {
        let focus = ctx.memory(|m| m.focused());
        let here = focus.is_some() && focus == self.own;
        let shown = &self.shown;
        let there = |id| here && shown.contains(&id);
        let gone = self.editing.take_if(|e| !there(e.0));
        if let Some((id, text, false, page)) = gone {
            self.wrong.insert(id, (text, false, page));
        }
    }
    /// The same for the field of a toolbar.
    fn left_bar(&mut self) {
        if let Some(bar) = self.bar.take() {
            let page = Page::Quantize as u8;
            self.wrong.insert(bar.of, (bar.text, false, page));
        }
    }
    /// The text of field `of` that could not be read, to be put right. Returns
    /// its field on the screen, and whether that gave a value.
    fn mend<T: egui::emath::Numeric>(
        &mut self,
        ui: &mut egui::Ui,
        of: egui::Id,
        value: &mut T,
        range: &RangeInclusive<T>,
        edit: impl FnOnce(&mut String) -> egui::TextEdit<'_>,
        read: impl Fn(&str) -> Option<f64>,
    ) -> Option<(egui::Response, bool)> {
        let (text, fine, _) = self.wrong.get_mut(&of)?;
        let edit = match fine {
            true => edit(text),
            false => edit(text).text_color(ui.visuals().error_fg_color),
        };
        let field = ui.add(edit);
        let mut changed = false;
        if field.changed() {
            let new = read(text);
            *fine = new.is_some();
            if let Some(new) = new {
                let (low, high) = (range.start().to_f64(), range.end().to_f64());
                *value = T::from_f64(new.clamp(low, high));
                changed = true;
            }
        }
        // Escape gives the text up.
        let given_up = ui.input(|i| i.key_pressed(egui::Key::Escape));
        if field.lost_focus() && (*fine || given_up) {
            self.wrong.remove(&of);
        }
        Some((field, changed))
    }
}
/// A field keeps what was written in it as long as its own window has the
/// keyboard there, and writes it once more when it is left. A value that came
/// from another window since replaces that. Returns the field if one did.
fn renew(ui: &egui::Ui, key: egui::Id, now: f64) -> Option<egui::Id> {
    let last = ui.data(|d| d.get_temp::<(egui::Id, f64)>(key.with("drawn")));
    let (field, _) = last.filter(|(_, value)| *value != now)?;
    forget(ui, field);
    Some(field)
}
/// What `renew` compares with.
fn drawn(ui: &egui::Ui, key: egui::Id, field: egui::Id, value: f64) {
    ui.data_mut(|d| d.insert_temp(key.with("drawn"), (field, value)));
}
/// Drops the text that the toolkit keeps for a field.
fn forget(ui: &egui::Ui, field: egui::Id) {
    ui.data_mut(|d| d.remove::<String>(field));
}
/// The field on the page of a value that the toolbars show as well.
fn shared(ui: &egui::Ui, name: &str) -> egui::Id {
    egui::Id::new(("quantize value", name, Typed::of(ui.ctx()).page))
}
/// Such a value in a toolbar, in percent. A text that cannot be read is marked
/// on the page and in every toolbar until it is put right in one of them.
/// Returns whether there is a new value.
pub(super) fn typed_in_bar<T: egui::emath::Numeric>(
    ui: &mut egui::Ui,
    place: Rect,
    name: &str,
    value: &mut T,
    range: RangeInclusive<T>,
) -> (egui::Response, bool) {
    let mut all = Typed::of(ui.ctx());
    let of = egui::Id::new(("quantize value", name, Page::Quantize as u8));
    if all.wrong.contains_key(&of) {
        let (id, mut changed) = (ui.id().with(of), false);
        let field = ui.put(place, |ui: &mut egui::Ui| {
            let field = all.mend(
                ui,
                of,
                value,
                &range,
                |text| {
                    egui::TextEdit::singleline(text)
                        .id(id)
                        .margin(vec2(2., 0.))
                        .min_size(place.size())
                        .vertical_align(egui::Align::Center)
                        .desired_width(place.width() - 4.)
                },
                read_percent,
            );
            let (field, new) = field.expect("it is there");
            changed = new;
            field
        });
        if field.changed() || field.lost_focus() {
            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
        }
        all.keep(ui.ctx());
        return (field, changed);
    }
    let last = std::cell::RefCell::new(None);
    let key = ui.id().with(of);
    if let Some(old) = renew(ui, key, value.to_f64()) {
        all.bar.take_if(|b| b.field == old);
    }
    let drag = egui::DragValue::new(&mut *value).range(range).suffix("%");
    let field = drag.custom_parser(|text| {
        let new = read_percent(text);
        *last.borrow_mut() = Some((text.to_owned(), new.is_some()));
        new
    });
    let field = ui.put(place, field);
    drawn(ui, key, field.id, value.to_f64());
    let mut changed = field.changed();
    if let Some((text, fine)) = last.into_inner() {
        // A new text alone is no new value.
        changed &= fine;
        all.bar.take_if(|b| b.field == field.id);
        // It replaces what another toolbar still has for this value. One that is
        // only read again as its field is left does not.
        if field.changed()
            && let Some(bar) = all.bar.take_if(|b| b.of == of)
        {
            forget(ui, bar.field);
        }
        // Another one that was left without a word.
        all.left_bar();
        // It replaces what the page still has for this value.
        if field.changed() && all.editing.take_if(|e| e.0 == of).is_some() {
            all.own.take().inspect(|own| forget(ui, *own));
        }
        all.bar = (!fine).then_some(InBar {
            field: field.id,
            of,
            text,
            seen: true,
        });
    }
    if let Some(bar) = all.bar.as_mut().filter(|b| b.field == field.id) {
        bar.seen = true;
        if !field.has_focus() {
            match ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                true => all.bar = None,
                false => all.left_bar(),
            }
            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
        }
    }
    all.keep(ui.ctx());
    (field, changed)
}
/// A field to drag or to write in. A text that cannot be read stays there.
pub(super) fn typed<T: egui::emath::Numeric>(
    ui: &mut egui::Ui,
    value: &mut T,
    range: RangeInclusive<T>,
    speed: f64,
    show: impl Fn(f64) -> String,
    read: impl Fn(&str) -> Option<f64>,
) -> bool {
    let id = ui.next_auto_id().with(("typed", Typed::of(ui.ctx()).page));
    typed_as(ui, id, value, (range, speed), show, read)
}
fn typed_as<T: egui::emath::Numeric>(
    ui: &mut egui::Ui,
    id: egui::Id,
    value: &mut T,
    (range, speed): (RangeInclusive<T>, f64),
    show: impl Fn(f64) -> String,
    read: impl Fn(&str) -> Option<f64>,
) -> bool {
    let mut all = Typed::of(ui.ctx());
    all.shown.push(id);
    let mut changed = false;
    let mended = all.mend(
        ui,
        id,
        value,
        &range,
        |text| egui::TextEdit::singleline(text).id(id).desired_width(60.),
        &read,
    );
    let left = if let Some((field, new)) = mended {
        changed = new;
        field.lost_focus()
    } else {
        let last = std::cell::RefCell::new(None);
        if renew(ui, id, value.to_f64()).is_some() {
            all.editing.take_if(|e| e.0 == id);
        }
        let field = egui::DragValue::new(&mut *value).range(range).speed(speed);
        let field = field.custom_formatter(|v, _| show(v));
        let field = ui.add(field.custom_parser(|text| {
            let new = read(text);
            *last.borrow_mut() = Some((id, text.to_owned(), new.is_some(), all.page));
            new
        }));
        drawn(ui, id, field.id, value.to_f64());
        changed |= field.changed();
        if let Some(last) = last.into_inner() {
            // A new text alone is no new value.
            changed &= last.2;
            (all.editing, all.own) = (Some(last), Some(field.id));
            // It replaces what another window still has for this value.
            if field.changed()
                && let Some(bar) = all.bar.take_if(|b| b.of == id)
            {
                forget(ui, bar.field);
            }
        }
        if field.lost_focus()
            && let Some((_, text, fine, _)) = all.editing.take_if(|e| e.0 == id)
            && !fine
            && !ui.input(|i| i.key_pressed(egui::Key::Escape))
        {
            all.wrong.insert(id, (text, false, all.page));
        }
        field.lost_focus()
    };
    all.entered |= left && ui.input(|i| i.key_pressed(egui::Key::Enter));
    all.keep(ui.ctx());
    changed
}

const QUARTER: u64 = 960;
fn quarters(ticks: u64) -> String {
    format!("{}|{:03}", ticks / QUARTER, ticks % QUARTER)
}
fn read_quarters(text: &str) -> Option<u64> {
    let (whole, ticks) = text.split_once('|').unwrap_or((text, "0"));
    let whole = whole.trim().parse::<u64>().ok()?;
    let ticks = ticks.trim().parse::<u64>().ok()?;
    whole.checked_mul(QUARTER)?.checked_add(ticks)
}
const NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];
pub(super) fn key_name(key: u8) -> String {
    brotools_engine::key_name(key, false)
}
/// A name, with sharps or flats, or a number.
fn read_key(text: &str) -> Option<u8> {
    let text = text.trim();
    if let Ok(key) = text.parse::<u8>() {
        return (key < 128).then_some(key);
    }
    let mut rest = text.chars();
    let letter = rest.next()?.to_ascii_uppercase().to_string();
    let step = NAMES.iter().position(|n| *n == letter)? as i16;
    let rest = rest.as_str();
    let (by, octave) = match (rest.strip_prefix('#'), rest.strip_prefix('b')) {
        (Some(rest), _) => (1, rest),
        (_, Some(rest)) => (-1, rest),
        _ => (0, rest),
    };
    let first = brotools_engine::lowest_octave()?;
    let octave = octave.parse::<i16>().ok()?.checked_sub(first)?;
    let octave = Some(octave).filter(|o| (0..=10).contains(o))?;
    let key = octave * 12 + step + by;
    u8::try_from(key).ok().filter(|k| *k < 128)
}

/// It keeps its settings while it is closed.
pub(super) struct Window {
    pub open: bool,
    pub page: Page,
    on: bool,
    off: bool,
    levels: Values<u8>,
    lengths: Values<u64>,
    /// Overlap instead of a gap, and how much of it.
    legato: (bool, u64),
    part: u64,
    delete: bool,
    way: Move,
    by: (i16, i16),
    from_to: (u8, u8),
    to: u8,
    steps: i16,
    pub settings: Settings,
    /// Whether notes are quantized as they are recorded, and how.
    input: (bool, Settings),
    /// Whether a value of these cannot be read.
    unread: bool,
    performed: Performed,
    picking: Picking,
    /// Quantize once with the settings as they are.
    pub now: bool,
    /// Nothing is written in its fields yet, whatever stood in the last one's.
    fresh: bool,
}
impl Default for Window {
    fn default() -> Self {
        Self {
            open: false,
            page: Page::Velocity,
            on: true,
            off: false,
            levels: Values::new(64, 10, 1, 127),
            lengths: Values::new(480, 120, 1, 4 * QUARTER),
            legato: (false, 0),
            part: 0,
            delete: false,
            way: Move::By,
            by: (0, 0),
            from_to: (60, 60),
            to: 60,
            steps: 0,
            settings: Settings::default(),
            input: Default::default(),
            unread: false,
            performed: Performed {
                timing: true,
                duration: true,
                velocity: true,
                pitch: true,
            },
            picking: Picking {
                way: Way::All,
                between: (60, 72),
                top: 1,
                bottom: 1,
                velocity: (false, (1, 127)),
                duration: (false, (0, QUARTER)),
                position: (false, (QUARTER, QUARTER)),
                split: false,
                cut: false,
                to: 0,
                controllers: false,
            },
            now: false,
            fresh: true,
        }
    }
}
impl Window {
    #[cfg(test)]
    pub fn quantize_input(&mut self) {
        self.input.0 = true;
    }
    /// How the notes of a take are quantized, if they are.
    pub fn input(&self, seed: u64, grid: Grid) -> Option<Result<(brotools_engine::Quantize, u64)>> {
        let (on, settings) = &self.input;
        on.then(|| match self.unread {
            true => Err("a value on the Input Quantize page cannot be read".into()),
            false => Ok((settings.how(seed, grid)?.to, seed)),
        })
    }
    fn change(&self, page: Page, seed: u64, grid: Grid) -> Result<Change> {
        Ok(match page {
            Page::Quantize => match self.settings.events {
                true => Change::Events(self.settings.how(seed, grid)?),
                false => Change::Quantize(self.settings.how(seed, grid)?),
            },
            Page::Pick | Page::Input | Page::Step => {
                return Err("this page changes no notes".into());
            }
            Page::Restore => Change::Restore(self.performed),
            Page::Flatten => Change::Flatten(self.performed),
            Page::Velocity => {
                let v = &self.levels;
                let how = match v.how {
                    How::Set => Level::Set(v.set),
                    How::Add => Level::Add(v.add),
                    How::Subtract => Level::Subtract(v.subtract),
                    How::Scale => Level::Scale(v.scale),
                    How::Smooth => Level::Smooth(v.smooth()),
                    How::SmoothScale => Level::SmoothScale(v.percent()),
                    _ => return Err("choose what to do with velocities".into()),
                };
                let to = Velocity {
                    on: self.on,
                    off: self.off,
                    how,
                    limit: v.limit(),
                    random: v.random(),
                };
                Change::Velocity(to, seed)
            }
            Page::Duration => {
                let v = &self.lengths;
                let how = match v.how {
                    How::Set => Length::Set(v.set),
                    How::Add => Length::Add(v.add),
                    How::Subtract => Length::Subtract(v.subtract),
                    How::Scale => Length::Scale(v.scale),
                    How::Legato => {
                        let by = i64::try_from(self.legato.1)?;
                        Length::Legato(if self.legato.0 { -by } else { by })
                    }
                    How::Part => Length::Part(self.part),
                    How::Pedal => Length::Pedal {
                        delete: self.delete,
                    },
                    How::Smooth => Length::Smooth(v.smooth()),
                    How::SmoothScale => Length::SmoothScale(v.percent()),
                };
                let to = Duration {
                    how,
                    limit: v.limit(),
                    random: v.random(),
                };
                Change::Duration(to, seed)
            }
            Page::Transpose => Change::Transpose(match self.way {
                Move::By => Pitch::By(self.by.0 * 12 + self.by.1),
                Move::FromTo => Pitch::By(i16::from(self.from_to.1) - i16::from(self.from_to.0)),
                Move::To => Pitch::To(self.to),
                Move::InKey => Pitch::InKey(i8::try_from(self.steps)?),
            }),
        })
    }
    fn controls(&mut self, ui: &mut egui::Ui) -> bool {
        let shown = Page::ALL.iter().find(|p| p.0 == self.page);
        egui::ComboBox::from_id_salt("MIDI operation")
            .selected_text(shown.map_or("", |p| p.1))
            .show_ui(ui, |ui| {
                for (page, name) in Page::ALL {
                    ui.selectable_value(&mut self.page, page, name);
                }
            });
        // The fields below are those of the page that was chosen just now.
        let mut fields = Typed::of(ui.ctx());
        fields.page = self.page as u8;
        fields.keep(ui.ctx());
        ui.separator();
        if self.page == Page::Step {
            return false;
        }
        if self.page == Page::Velocity {
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.on, "Note On");
                ui.checkbox(&mut self.off, "Note Off");
            });
        }
        if self.page == Page::Input {
            ui.checkbox(&mut self.input.0, "Enable Input Quantize");
        }
        egui::Grid::new(("notes", self.page as u8))
            .num_columns(2)
            .show(ui, |ui| match self.page {
                Page::Quantize => self.settings.rows(ui, true),
                Page::Input => self.input.1.rows(ui, false),
                Page::Restore | Page::Flatten => {
                    let what = &mut self.performed;
                    for (on, name) in [
                        (&mut what.timing, "Timing (Quantization)"),
                        (&mut what.duration, "Duration"),
                        (&mut what.velocity, "Velocity"),
                        (&mut what.pitch, "Pitch"),
                    ] {
                        ui.checkbox(on, name);
                        ui.end_row();
                    }
                }
                Page::Velocity => {
                    self.levels.first(ui, velocity);
                    let names = ["Change smoothly:", "Change smoothly by percentage:"];
                    self.levels.last(ui, names, velocity);
                }
                Page::Duration => self.durations(ui),
                Page::Transpose => self.pitches(ui),
                Page::Pick => self.picking.rows(ui),
                Page::Step => {}
            });
        // It counts from the next take on.
        if self.page == Page::Input {
            return false;
        }
        ui.separator();
        ui.button("Apply").clicked()
    }
    fn durations(&mut self, ui: &mut egui::Ui) {
        self.lengths.first(ui, length);
        let how = &mut self.lengths.how;
        let (over, by) = &mut self.legato;
        choice(ui, how, How::Legato, "Legato:", |ui| {
            let was = *over;
            egui::ComboBox::from_id_salt("legato")
                .width(70.)
                .selected_text(if was { "Overlap" } else { "Gap" })
                .show_ui(ui, |ui| {
                    ui.selectable_value(over, false, "Gap");
                    ui.selectable_value(over, true, "Overlap");
                });
            length(ui, by) | (*over != was)
        });
        choice(ui, how, How::Part, "Remove overlap:", |ui| {
            ui.label("Gap");
            length(ui, &mut self.part)
        });
        choice(ui, how, How::Pedal, "Transform sustain pedal", |ui| {
            let delete = ui.checkbox(&mut self.delete, "Delete sustain pedal events");
            delete.changed()
        });
        let names = [
            "Change continuously in ticks:",
            "Change continuously by percentage:",
        ];
        self.lengths.last(ui, names, length);
    }
    fn pitches(&mut self, ui: &mut egui::Ui) {
        let way = &mut self.way;
        choice(ui, way, Move::By, "Transpose by:", |ui| {
            let octaves = number(ui, &mut self.by.0, -10..=10, " oct");
            number(ui, &mut self.by.1, -127..=127, " semi") | octaves
        });
        choice(ui, way, Move::FromTo, "Transpose from:", |ui| {
            let from = pitch(ui, &mut self.from_to.0);
            ui.label("to");
            pitch(ui, &mut self.from_to.1) | from
        });
        choice(ui, way, Move::To, "Transpose all notes to:", |ui| {
            pitch(ui, &mut self.to)
        });
        choice(ui, way, Move::InKey, "Transpose in key by:", |ui| {
            number(ui, &mut self.steps, -70..=70, " steps")
        });
    }
}

impl Studio {
    /// Show the window, on this page or the last one.
    pub(super) fn open_midi_ops(&mut self, page: Option<Page>) {
        if self.doc.is_none() {
            self.status = "Error · open a session".into();
            return;
        }
        let window = &mut self.editing.midi_ops;
        window.open = true;
        window.page = page.unwrap_or(window.page);
    }
    /// The button of both toolbars. True if it asks for the page.
    pub(super) fn input_quantize(&mut self, ui: &mut egui::Ui, place: egui::Rect) -> bool {
        let on = self.editing.midi_ops.input.0;
        let name = "Input Quantize";
        let help = "Quantize notes as they are recorded · right-click for its settings";
        let face = skin::Key::new(name, help).lit(on, toolbar::BLUE);
        let press = skin::key(ui, place, face);
        icons::mark(
            ui,
            place,
            "input-quantize",
            if on { C::WHITE } else { skin::LABEL },
        );
        if press.clicked() {
            self.editing.midi_ops.input.0 = !on;
        }
        press.secondary_clicked()
    }
    /// Quantize what is selected, with the settings of the window.
    pub(super) fn quantize_now(&mut self) {
        self.editing.midi_ops.now = true;
    }
    fn change_notes(&mut self, page: Page) {
        if page == Page::Pick {
            let (by, to) = self.editing.midi_ops.picking.what();
            return self.action(Action::Pick(by, to));
        }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let seed = now.map_or(0, |t| t.as_nanos() as u64);
        let grid = self.grid_value();
        match self.editing.midi_ops.change(page, seed, grid) {
            // Where no notes are selected in the Edit window, audio clips are meant.
            Ok(Change::Transpose(Pitch::By(by)))
                if !matches!(
                    self.chosen_notes(),
                    Some((midi_editor::Source::Window(_), _))
                ) && self.picked_notes().is_err()
                    && self.area().is_ok_and(|a| !a.clips.is_empty()) =>
            {
                if let Err(e) = self.transpose_clips(by) {
                    self.status = format!("Error · {e}");
                }
            }
            Ok(Change::Events(how)) => {
                if let Err(e) = self.quantize_events(how) {
                    self.status = format!("Error · {e}");
                }
            }
            Ok(change) => self.action(Action::Command(Command::Notes(change))),
            Err(e) => self.status = format!("Error · {e}"),
        }
    }
    fn note_area(&self) -> Result<(BTreeSet<usize>, Range<u64>)> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let own = self.span.as_ref().zip(self.time_range());
        let (span, range) = own.ok_or("select notes on a MIDI track first")?;
        let mut tracks = special::reach(doc, span.tracks());
        tracks.retain(|&i| doc.tracks[i].midi.is_some());
        Ok((tracks, range))
    }
    /// A range that selects moved notes, and clips with them, but nothing else.
    /// The old one if it does, or an empty one if none can.
    pub(super) fn around(
        &self,
        doc: &Session,
        notes: &Notes,
        audio: Option<(&BTreeSet<usize>, &Clips)>,
    ) -> Result<Range<u64>> {
        let (tracks, old) = self.note_area()?;
        let score = Score::compile(doc)?;
        let starts = notes.iter().filter_map(|&(track, on)| {
            let mut all = score.notes.get(track)?.iter();
            all.find(|n| n.on == on).map(|n| n.start)
        });
        let (mut from, mut to) = (u64::MAX, 0);
        for at in starts {
            (from, to) = (from.min(at), to.max(at + 1));
        }
        if let Some((_, clips)) = audio.filter(|a| !a.1.is_empty()) {
            let own = doc.clip_range(clips)?;
            (from, to) = (from.min(own.start), to.max(own.end));
        }
        let both = old.start.min(from)..old.end.max(to);
        for range in [old, both, from..to] {
            let clips = audio.is_none_or(|(on, clips)| doc.clips_in(on, &range) == *clips);
            if clips && doc.notes_in(&tracks, range.clone())? == *notes {
                return Ok(range);
            }
        }
        Ok(from..from)
    }
    /// The notes that an operation changes.
    pub(super) fn picked_notes(&self) -> Result<Notes> {
        match self.chosen_notes() {
            Some((midi_editor::Source::Window(_), notes)) if notes.is_empty() => {
                return Err("no MIDI notes begin in the selection".into());
            }
            Some((_, notes)) if !notes.is_empty() => return Ok(notes),
            _ => {}
        }
        let doc = self.doc.as_ref().ok_or("open a session")?;
        // A clip of notes stands for what it shows.
        let clips = match self.ranged() {
            true => Clips::new(),
            false => self.area().map(|a| a.clips).unwrap_or_default(),
        };
        let notes = match doc.notes_of(&clips)? {
            notes if !notes.is_empty() => notes,
            _ => {
                let (tracks, range) = self.note_area()?;
                doc.notes_in(&tracks, range)?
            }
        };
        match notes.is_empty() {
            true => Err("no MIDI notes begin in the selection".into()),
            false => Ok(notes),
        }
    }
    /// The notes to pick from: the selected ones, or all of the tracks that
    /// were clicked if nothing is selected.
    fn pickable(&self) -> Result<Notes> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        if !self.ranged() && self.selection.is_none() && !self.by_hand() {
            let mut tracks = special::reach(doc, self.chosen());
            tracks.retain(|&t| doc.tracks[t].midi.is_some());
            if !tracks.is_empty() {
                return doc.notes_in(&tracks, 0..u64::MAX);
            }
        }
        self.picked_notes()
    }
    pub(super) fn pick_notes(&mut self, by: &Criteria, to: Option<Target>) -> Result<()> {
        let from = self.pickable()?;
        let doc = self.doc.clone().ok_or("open a session")?;
        let notes = doc.pick_notes(&from, by)?;
        let count = match notes.len() {
            0 => return Err("no notes meet these criteria".into()),
            1 => "1 note".to_owned(),
            n => format!("{n} notes"),
        };
        match to {
            None => {
                let window = match self.chosen_notes() {
                    Some((midi_editor::Source::Window(id), _)) if self.by_hand() => Some(id),
                    _ => None,
                };
                let at = window.and_then(|id| self.editors.open.iter().position(|e| e.id == id));
                if let Some(at) = at {
                    let mut ed = self.editors.open.remove(at);
                    ed.hand.time(None);
                    ed.hand.choose(&doc, notes);
                    self.note_turn(&mut ed);
                    self.editors.open.insert(at, ed);
                } else {
                    (self.selection, self.span) = (None, None);
                    self.editors.edit.time(None);
                    self.editors.edit.choose(&doc, notes);
                }
                self.status = format!("Selected {count}");
            }
            Some(Target::Clipboard(cut)) => {
                let read = |&id: &roll::Id| Some((id, roll::read(&doc, &self.score, id)?));
                let all = notes.iter().map(read).collect::<Option<Vec<_>>>();
                let all = all.ok_or("a note is not there any more")?;
                let held = midi_edit::take(&doc, &self.score, &[], &all, None)?;
                if cut {
                    let gone = all.iter().map(|n| (n.0.0, (Some(n.0.1), None))).collect();
                    self.edit_midi(|doc| midi_edit::write(doc, gone))?;
                }
                self.editors.held = Some(held);
                self.clipboard = None;
                let done = if cut { "Cut" } else { "Copied" };
                self.status = format!("{done} {count}");
            }
            Some(Target::Tracks(how)) => {
                let done = format!("Split {count} to new tracks");
                self.rework(&done, |doc, _, _| doc.split_notes(&notes, &how))?;
            }
        }
        Ok(())
    }
    pub(super) fn midi_ops_window(&mut self, ctx: &egui::Context) {
        if self.editing.midi_ops.open {
            self.offer_grooves(ctx);
        }
        if std::mem::take(&mut self.editing.midi_ops.fresh) {
            Typed::default().keep(ctx);
        }
        if std::mem::take(&mut self.editing.midi_ops.now) && self.doc.is_some() {
            let page = Page::Quantize;
            if Typed::of(ctx).unread(page) {
                self.open_midi_ops(Some(page));
                self.status = "Error · correct the value that is marked first".into();
            } else {
                self.change_notes(page);
            }
        }
        let mut fields = Typed::of(ctx);
        // A toolbar that went away while it was written in.
        if (fields.bar.as_mut()).is_some_and(|b| !std::mem::take(&mut b.seen)) {
            fields.left_bar();
        }
        (fields.shown, fields.entered) = (vec![], false);
        if !self.editing.midi_ops.open || self.doc.is_none() {
            fields.keep(ctx);
            self.step_rest();
            return;
        }
        fields.keep(ctx);
        let (mut open, mut apply, mut press) = (true, false, None);
        egui::Window::new("MIDI Operations")
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .default_pos(pos2(420., 260.))
            .show(ctx, |ui| {
                apply = self.editing.midi_ops.controls(ui);
                if self.editing.midi_ops.page == Page::Step {
                    press = self.step_page(ui);
                }
            });
        let mut fields = Typed::of(ctx);
        fields.left(ctx);
        let (entered, wrong) = (fields.entered, fields.unreadable());
        let mut left = fields.wrong.values();
        let ops = &mut self.editing.midi_ops;
        ops.unread = left.any(|w| !w.1 && w.2 == Page::Input as u8)
            || ops.page == Page::Input && wrong.is_some();
        fields.keep(ctx);
        if self.editing.midi_ops.page == Page::Step {
            if entered {
                ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
            }
            self.editing.midi_ops.open = open;
            // What came while it was being closed is not entered.
            match open {
                true => self.step_input(ctx, press, wrong.is_some()),
                false => self.step_rest(),
            }
            return;
        }
        self.step_rest();
        if self.editing.midi_ops.page == Page::Input {
            if entered {
                ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
            }
            self.editing.midi_ops.open = open;
            return;
        }
        // Enter in one of its fields applies and closes it.
        if entered {
            ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
            apply = true;
            open &= wrong.is_some();
        }
        if let Some(id) = wrong.filter(|_| apply) {
            // What is still being written in a toolbar is marked here now.
            let mut fields = Typed::of(ctx);
            fields.left_bar();
            fields.keep(ctx);
            // Or the next keys would go to the timeline.
            ctx.memory_mut(|m| m.request_focus(id));
            self.status = "Error · correct the value that is marked first".into();
            apply = false;
        }
        self.editing.midi_ops.open = open;
        if apply {
            let page = self.editing.midi_ops.page;
            self.change_notes(page);
        }
    }
}

#[cfg(test)]
#[path = "midi_ops_tests.rs"]
mod tests;
