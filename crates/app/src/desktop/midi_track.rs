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
        // What plays on a frozen track is not what could be edited.
        if self.doc.tracks[self.track].frozen.is_some() {
            return false;
        }
        // Such a click sets the pre-roll or the post-roll, and chooses no notes.
        let rolls = self.tool == tools::Tool::Select && touch.clicked();
        if rolls && zooming::clicked_with(ui.ctx()).alt {
            return false;
        }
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
            // The track is chosen, whatever became of its notes.
            hand.turn += 1;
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
        Grid::Slip | Grid::Samples(_) | Grid::Frame(_) | Grid::Second(_) | Grid::Sixteenth => {
            Value::new(16)
        }
    }
}

impl Studio {
    pub(super) fn track_notes_did(&mut self, did: Vec<Did>) {
        if did.is_empty() {
            return;
        }
        // Notes were taken hold of, so nothing else is.
        self.selection = None;
        self.span = None;
        let mut hand = std::mem::take(&mut self.editors.edit);
        self.editors.away = true;
        self.obey(&mut hand, None, did);
        self.editors.edit = hand;
        self.editors.away = false;
    }
    /// Keys that mean chosen notes and not clips. Returns whether one did.
    pub(super) fn edit_window_notes(&mut self, ctx: &egui::Context) -> bool {
        // Before the first frame of a new session nothing is drawn of it yet.
        if self.doc.is_none() || self.ranged() || self.selection.is_some() {
            return false;
        }
        let every = self.instruments();
        let Some(doc) = &self.doc else { return false };
        let hand = &mut self.editors.edit;
        hand.watch(doc);
        hand.fill(doc, &self.score, &every);
        // Pasting is one action, whoever asks for it.
        if hand.chosen.is_empty() && hand.span.is_none() {
            return false;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            if !hand.cancel() {
                hand.let_go();
            }
            return true;
        }
        let act = ctx.input(|i| key_command(i, true));
        let Some(act) = act.filter(|a| *a != Do::Paste) else {
            return false;
        };
        let tracks = self.note_tracks();
        let keys: Vec<u8> = (0..128).rev().collect();
        let reach = Reach {
            tracks: &tracks,
            pencil: &tracks,
            grid: value(self.grid),
            keys: &keys,
        };
        let mut hand = std::mem::take(&mut self.editors.edit);
        self.editors.away = true;
        let done = self.note_command(&mut hand, &reach, act);
        self.editors.edit = hand;
        self.editors.away = false;
        if done && matches!(act, Do::Copy | Do::Cut) {
            ctx.copy_text("Bro Tools notes".into());
        }
        true
    }
    /// The tracks of the Edit window that notes or time are chosen on.
    fn note_tracks(&self) -> Vec<usize> {
        let hand = &self.editors.edit;
        let every = self.instruments();
        if hand.span.is_some() {
            return hand.covered(&every);
        }
        let on = |t: &usize| hand.chosen.iter().any(|n| n.0 == *t);
        every.into_iter().filter(on).collect()
    }
    /// The instrument that copied notes would be pasted on, as long as nothing
    /// on the timeline is chosen and nothing else was copied since.
    fn note_target(&self) -> Option<usize> {
        if self.editors.held.is_none() || self.ranged() || self.selection.is_some() {
            return None;
        }
        let first = self.note_tracks().first().copied();
        let picked = self.paste_target.filter(|t| self.instruments().contains(t));
        first.or(picked)
    }
    pub(super) fn pastes_notes(&self) -> bool {
        self.note_target().is_some()
    }
    pub(super) fn paste_notes(&mut self) -> Result<()> {
        let lane = self
            .note_target()
            .ok_or("click an instrument track first")?;
        let every = self.instruments();
        let keys: Vec<u8> = (0..128).rev().collect();
        let reach = Reach {
            tracks: &every,
            pencil: &[lane],
            grid: value(self.grid),
            keys: &keys,
        };
        let mut hand = std::mem::take(&mut self.editors.edit);
        self.editors.away = true;
        let done = self.try_note_command(&mut hand, &reach, Do::Paste);
        self.editors.edit = hand;
        self.editors.away = false;
        done
    }
    /// Every track that can hold notes.
    pub(super) fn instruments(&self) -> Vec<usize> {
        let tracks = self.doc.iter().flat_map(|d| d.tracks.iter().enumerate());
        let own = tracks.filter(|(_, t)| t.midi.is_some());
        own.map(|(i, _)| i).collect()
    }
}
