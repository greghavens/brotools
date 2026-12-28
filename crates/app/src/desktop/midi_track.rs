//! Notes on the instrument tracks of the Edit window.
use super::*;
use brotools_engine::midi::{Grid, Score};
use midi_edit::{Do, Reach, key_command};
use roll::{Did, Hand, Kit, Pane, Rows, Shape, Value};
use rulers::Bars;

pub(super) struct Strip<'a> {
    pub doc: &'a Session,
    pub score: &'a Score,
    pub bars: &'a Bars<'a>,
    pub track: usize,
    pub lane: Rect,
    pub color: C,
    pub tool: tools::Tool,
    pub mode: tools::Mode,
    pub grid: Grid,
    pub x: &'a dyn Fn(u64) -> f32,
    pub frame: &'a dyn Fn(f32) -> u64,
}
impl Strip<'_> {
    /// Draw the notes and follow the mouse. Returns whether the notes have it.
    pub fn show(
        &self,
        ui: &egui::Ui,
        touch: &egui::Response,
        hand: &mut Hand,
        did: &mut Vec<Did>,
        lane: &mut Option<usize>,
    ) -> bool {
        let notes = self.score.notes.get(self.track).map_or(&[][..], |n| n);
        let rows = fit(notes.iter().map(|n| n.key), self.lane);
        let rate = self.doc.sample_rate;
        let nearest = |tick| {
            let frame = self.score.snap(self.bars.frame(tick), rate, self.grid);
            self.bars.tick(frame)
        };
        let gridded = self.mode == tools::Mode::Grid;
        let pane = Pane {
            doc: self.doc,
            score: self.score,
            bars: self.bars,
            area: self.lane,
            rows: &rows,
            x: &|tick| (self.x)(self.bars.frame(tick)),
            tick: &|x| self.bars.tick((self.frame)(x)),
            tracks: &[self.track],
            pencil: &[self.track],
            kit: match self.tool {
                tools::Tool::Smart => Kit::Smart,
                tools::Tool::Zoom => Kit::Zoom,
                tools::Tool::Trim => Kit::Trim,
                tools::Tool::Select => Kit::Select,
                tools::Tool::Grab => Kit::Grab,
            },
            shape: Shape::Free,
            snap: gridded.then_some(&nearest),
            grid: value(self.grid),
            length: Value::new(4),
            velocity: 80,
        };
        let p = ui.painter_at(self.lane);
        if notes.is_empty() {
            let at = self.lane.left_center() + vec2(10., 0.);
            let words = "No notes yet";
            p.text(
                at,
                Align2::LEFT_CENTER,
                words,
                FontId::proportional(11.),
                DIM,
            );
        }
        let shade = |_, v: u8| {
            self.color
                .gamma_multiply(0.45 + f32::from(v) / 230.)
                .to_opaque()
        };
        pane.paint(&p, hand, &shade, &|_, _| String::new());
        let m = ui.input(|i| i.modifiers);
        let origin = ui.input(|i| i.pointer.press_origin());
        let at = origin.or(touch.hover_pos());
        let busy = hand.dragging();
        let ours = at.is_some_and(|at| self.lane.contains(at) && hand.wants(&pane, at, m));
        // A drag belongs to the track it began on.
        if !ours || busy && !touch.dragged() && !touch.drag_stopped() {
            if touch.clicked() || touch.drag_started() {
                hand.let_go();
            }
            return false;
        }
        did.extend(hand.touch(ui, touch, &pane, self.mode == tools::Mode::Spot));
        if touch.clicked() || touch.drag_started() {
            *lane = Some(self.track);
        }
        true
    }
}
/// Rows for every note in use with some room around, as large as the track
/// allows.
fn fit(keys: impl Iterator<Item = u8> + Clone, lane: Rect) -> Rows {
    let low = i32::from(keys.clone().min().unwrap_or(55)) - 2;
    let high = i32::from(keys.max().unwrap_or(65)) + 2;
    let want = (lane.height() / 10.) as i32;
    let extra = (want - (high - low + 1)).max(0);
    let low = (low - extra / 2).max(0);
    let high = (high + extra - extra / 2).min(127);
    let keys: Vec<u8> = (low..=high).rev().map(|k| k as u8).collect();
    Rows {
        high: (lane.height() - 2.) / keys.len() as f32,
        top: lane.top() + 1.,
        keys,
    }
}
/// The note value of the Edit window's grid. Samples have none.
fn value(grid: Grid) -> Value {
    match grid {
        Grid::Quarter => Value::new(4),
        Grid::Eighth => Value::new(8),
        Grid::EighthTriplet => Value {
            triplet: true,
            ..Value::new(8)
        },
        Grid::ThirtySecond => Value::new(32),
        Grid::Slip | Grid::Samples(_) | Grid::Sixteenth => Value::new(16),
    }
}

impl Studio {
    pub(super) fn track_notes_did(&mut self, did: Vec<Did>) {
        if did.is_empty() {
            return;
        }
        if let Some((track, _)) = self.editors.edit.chosen.first() {
            self.paste_target = Some(*track);
            self.selection = None;
            self.span = None;
        }
        let mut hand = std::mem::take(&mut self.editors.edit);
        self.obey(&mut hand, None, did);
        self.editors.edit = hand;
    }
    /// Keys that mean chosen notes and not clips. Returns whether one did.
    pub(super) fn edit_window_notes(&mut self, ctx: &egui::Context) -> bool {
        // Before the first frame of a new session nothing is drawn of it yet.
        let Some(doc) = &self.doc else { return false };
        self.editors.edit.watch(doc);
        if self.ranged() || self.selection.is_some() {
            self.editors.lane = None;
            return false;
        }
        if self.editors.edit.chosen.is_empty() {
            return self.paste_on_lane(ctx);
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            if !self.editors.edit.cancel() {
                self.editors.edit.let_go();
            }
            return true;
        }
        let Some(act) = ctx.input(|i| key_command(i, true)) else {
            return false;
        };
        let tracks: std::collections::BTreeSet<_> =
            self.editors.edit.chosen.iter().map(|n| n.0).collect();
        let tracks: Vec<usize> = tracks.into_iter().collect();
        let every = self.instruments();
        let keys: Vec<u8> = (0..128).rev().collect();
        let reach = Reach {
            tracks: &tracks,
            pencil: &tracks,
            grid: value(self.grid),
            keys: &keys,
        };
        let mut hand = std::mem::take(&mut self.editors.edit);
        let reach = match act {
            Do::Paste => Reach {
                tracks: &every,
                ..reach
            },
            _ => reach,
        };
        let done = self.note_command(&mut hand, &reach, act);
        self.editors.edit = hand;
        if done && matches!(act, Do::Copy | Do::Cut) {
            ctx.copy_text("Bro Tools notes".into());
        }
        true
    }
    /// Notes are pasted on the track that was worked on last, as long as
    /// nothing on the timeline is chosen and nothing else was copied since.
    fn paste_on_lane(&mut self, ctx: &egui::Context) -> bool {
        let every = self.instruments();
        let lane = self.editors.lane.filter(|t| every.contains(t));
        let Some(lane) = lane.filter(|_| self.editors.held.is_some()) else {
            return false;
        };
        if ctx.input(|i| key_command(i, false)) != Some(Do::Paste) {
            return false;
        }
        let keys: Vec<u8> = (0..128).rev().collect();
        let reach = Reach {
            tracks: &every,
            pencil: &[lane],
            grid: value(self.grid),
            keys: &keys,
        };
        let mut hand = std::mem::take(&mut self.editors.edit);
        self.note_command(&mut hand, &reach, Do::Paste);
        self.editors.edit = hand;
        true
    }
    /// Every track that can hold notes.
    fn instruments(&self) -> Vec<usize> {
        let tracks = self.doc.iter().flat_map(|d| d.tracks.iter().enumerate());
        let own = tracks.filter(|(_, t)| t.midi.is_some());
        own.map(|(i, _)| i).collect()
    }
}
