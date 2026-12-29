//! The MIDI Operations window. It stays open and works on the notes that are
//! selected when Apply is pressed.
use super::*;
use brotools_engine::{Duration, Length, Level, Notes, Pitch, Ramp, Velocity};
use edits::Command;
use std::ops::RangeInclusive;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Page {
    Velocity,
    Duration,
    Transpose,
}
impl Page {
    const ALL: [(Self, &str); 3] = [
        (Self::Velocity, "Change Velocity"),
        (Self::Duration, "Change Duration"),
        (Self::Transpose, "Transpose"),
    ];
}
/// What Apply does, with the seed of its random part.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Change {
    Velocity(Velocity, u64),
    Duration(Duration, u64),
    Transpose(Pitch),
}
impl Change {
    /// Returns where the notes are now.
    pub fn apply(self, doc: &mut Session, notes: &Notes) -> Result<Notes> {
        match self {
            Self::Velocity(to, seed) => doc.change_velocity(notes, to, seed),
            Self::Duration(to, seed) => doc.change_duration(notes, to, seed),
            Self::Transpose(to) => doc.transpose_notes(notes, to),
        }
    }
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
        let curved = matches!(how, How::Smooth | How::SmoothScale);
        let slider = egui::Slider::new(&mut self.curve, -99..=99);
        ui.add_enabled(curved, slider);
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
        let by = egui::DragValue::new(by).range(1..=100).suffix("%");
        *on |= ui.add(by).changed();
        ui.end_row();
    }
}
type Field<T> = fn(&mut egui::Ui, &mut T) -> bool;

/// One operation. A new value for it also chooses it.
fn choice<T: PartialEq>(
    ui: &mut egui::Ui,
    how: &mut T,
    this: T,
    name: &str,
    fields: impl FnOnce(&mut egui::Ui) -> bool,
) {
    let picked = ui.radio(*how == this, name).clicked();
    if ui.horizontal(fields).inner || picked {
        *how = this;
    }
    ui.end_row();
}
fn percent(ui: &mut egui::Ui, value: &mut u16) -> bool {
    let field = egui::DragValue::new(value).range(1..=400).suffix("%");
    ui.add(field).changed()
}
fn velocity(ui: &mut egui::Ui, value: &mut u8) -> bool {
    ui.add(egui::DragValue::new(value).range(1..=127)).changed()
}
/// Quarter notes and ticks.
fn length(ui: &mut egui::Ui, value: &mut u64) -> bool {
    let field = egui::DragValue::new(value).range(0..=999 * QUARTER + 959);
    let field = field.speed(10.);
    let field = field.custom_formatter(|v, _| quarters(v as u64));
    let field = field.custom_parser(|text| Some(read_quarters(text)? as f64));
    ui.add(field).changed()
}
fn pitch(ui: &mut egui::Ui, value: &mut u8) -> bool {
    let field = egui::DragValue::new(value).range(0..=127).speed(0.2);
    let field = field.custom_formatter(|v, _| key_name(v as u8));
    let field = field.custom_parser(|text| read_key(text).map(f64::from));
    ui.add(field).changed()
}
fn number(ui: &mut egui::Ui, value: &mut i16, range: RangeInclusive<i16>, unit: &str) -> bool {
    let field = egui::DragValue::new(value).range(range).speed(0.1);
    ui.add(field.suffix(unit)).changed()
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
/// Middle C is C3.
fn key_name(key: u8) -> String {
    let name = NAMES[usize::from(key % 12)];
    format!("{name}{}", i16::from(key / 12) - 2)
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
    let octave = octave
        .parse::<i16>()
        .ok()
        .filter(|o| (-2..=8).contains(o))?;
    let key = (octave + 2) * 12 + step + by;
    u8::try_from(key).ok().filter(|k| *k < 128)
}

/// It keeps its settings while it is closed.
pub(super) struct Window {
    open: bool,
    page: Page,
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
        }
    }
}
impl Window {
    fn change(&self, seed: u64) -> Result<Change> {
        Ok(match self.page {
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
        ui.separator();
        if self.page == Page::Velocity {
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.on, "Note On");
                ui.checkbox(&mut self.off, "Note Off");
            });
        }
        egui::Grid::new(("notes", self.page as u8))
            .num_columns(2)
            .show(ui, |ui| match self.page {
                Page::Velocity => {
                    self.levels.first(ui, velocity);
                    let names = ["Change smoothly:", "Change smoothly by percentage:"];
                    self.levels.last(ui, names, velocity);
                }
                Page::Duration => self.durations(ui),
                Page::Transpose => self.pitches(ui),
            });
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
    /// The notes that an operation changes.
    pub(super) fn picked_notes(&self) -> Result<Notes> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let span = self.span.as_ref().filter(|s| !s.range().is_empty());
        let span = span.ok_or("select notes on a MIDI track first")?;
        let mut tracks = special::reach(doc, span.tracks());
        tracks.retain(|&i| doc.tracks[i].midi.is_some());
        let notes = doc.notes_in(&tracks, span.range())?;
        match notes.is_empty() {
            true => Err("no MIDI notes begin in the selection".into()),
            false => Ok(notes),
        }
    }
    pub(super) fn midi_ops_window(&mut self, ctx: &egui::Context) {
        if !self.editing.midi_ops.open || self.doc.is_none() {
            return;
        }
        let window = &mut self.editing.midi_ops;
        let held = ctx.memory(|m| m.focused());
        let held = held
            .and_then(|id| ctx.read_response(id))
            .map(|r| r.layer_id);
        let (mut open, mut apply) = (true, false);
        let shown = egui::Window::new("MIDI Operations")
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .default_pos(pos2(420., 260.))
            .show(ctx, |ui| apply = window.controls(ui));
        // Enter in one of its fields applies and closes it.
        let own = shown.is_some_and(|s| held == Some(s.response.layer_id));
        let enter =
            |i: &mut egui::InputState| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
        if own && ctx.input_mut(enter) {
            (open, apply) = (false, true);
        }
        window.open = open;
        if apply {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
            match window.change(now.map_or(0, |t| t.as_nanos() as u64)) {
                Ok(change) => self.action(Action::Command(Command::Notes(change))),
                Err(e) => self.status = format!("Error · {e}"),
            }
        }
    }
}

#[cfg(test)]
#[path = "midi_ops_tests.rs"]
mod tests;
