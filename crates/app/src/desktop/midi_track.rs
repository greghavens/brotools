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
    /// The curve over it has the mouse.
    pub covered: bool,
    /// Its clips show in place of the notes.
    pub clips: bool,
    pub lane: Rect,
    pub zoom: zooming::Notes,
    pub color: C,
    pub tool: tools::Tool,
    pub shape: Shape,
    pub entry: entry::Entry,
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
        let rows = fit(notes.iter().map(|n| n.key), self.lane, self.zoom);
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
            room: None,
            tracks: &[self.track],
            pencil: &[self.track],
            kit: match self.tool {
                // There is nothing to scrub here, so it only looks.
                tools::Tool::Scrub => Kit::Zoom,
                tools::Tool::Smart => Kit::Smart,
                tools::Tool::Zoom => Kit::Zoom,
                tools::Tool::Trim => Kit::Trim,
                tools::Tool::Select => Kit::Select,
                tools::Tool::Grab => Kit::Grab,
                tools::Tool::Pencil => Kit::Pencil,
            },
            shape: self.shape,
            snap: gridded.then_some(&nearest),
            line: &|tick| after(self.grid, tick, self.score, self.bars, rate),
            length: self.entry.length(note_value(self.grid)),
            velocity: self.entry.velocity,
        };
        let p = ui.painter_at(self.lane);
        if self.clips {
            // The clips draw what they hold.
            return false;
        }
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
        if self.covered || self.doc.tracks[self.track].frozen.is_some() {
            return false;
        }
        // Such a click sets the pre-roll or the post-roll, and chooses no notes.
        let rolls = self.tool == tools::Tool::Select && touch.clicked();
        if rolls && zooming::clicked_with(ui.ctx()).alt {
            return false;
        }
        let m = ui.input(window::mouse_keys);
        let origin = ui.input(|i| i.pointer.press_origin());
        let at = origin.or(touch.hover_pos());
        let busy = hand.dragging();
        let ours = at.is_some_and(|at| self.lane.contains(at) && hand.wants(&pane, at, m));
        // A drag belongs to the track it began on.
        if !ours || busy && !touch.dragged() && !touch.drag_stopped() {
            // Looking closer chooses nothing, so the notes stay chosen.
            let looks = self.tool == tools::Tool::Zoom;
            if !looks && (touch.clicked() || touch.drag_started()) {
                hand.let_go();
            }
            return false;
        }
        let drew = hand.drawing();
        let new = hand.touch(ui, touch, &pane, self.mode == tools::Mode::Spot);
        // A stroke of the pencil chooses its track once it is written.
        let stroke = drew || hand.drawing() || new.iter().any(of_a_stroke);
        did.extend(new);
        if !stroke && (touch.clicked() || touch.drag_started()) {
            // The track is chosen, whatever became of its notes.
            hand.turn += 1;
            *lane = Some(self.track);
        }
        true
    }
}
fn of_a_stroke(did: &Did) -> bool {
    matches!(did, Did::Preview(..) | Did::Crowd | Did::Draw(_))
}
/// Rows for every note in use with some room around, as large as the track
/// allows.
fn fit(keys: impl Iterator<Item = u8> + Clone, lane: Rect, zoom: zooming::Notes) -> Rows {
    let keys_min = i32::from(keys.clone().min().unwrap_or(55));
    let low = keys_min - 2;
    let keys_max = i32::from(keys.max().unwrap_or(65));
    let high = keys_max + 2;
    let want = (lane.height() / 10.) as i32;
    let extra = (want - (high - low + 1)).max(0);
    let low = (low - extra / 2).max(0);
    let high = (high + extra - extra / 2).min(127);
    let (low, high) = if zoom.tight {
        (keys_min, keys_max)
    } else {
        (low, high)
    };
    let count = (((high - low + 1) as f32 * 2_f32.powf(-0.5 * f32::from(zoom.steps))).round()
        as i32)
        .clamp(1, 128);
    let start = ((high + low + 1 - count) / 2).clamp(0, 128 - count);
    let keys: Vec<u8> = (start..start + count).rev().map(|k| k as u8).collect();
    Rows {
        high: (lane.height() - 2.) / keys.len() as f32,
        top: lane.top() + 1.,
        staff: None,
        keys,
    }
}
/// What stands in for a grid without a note value.
fn value(grid: Grid) -> Value {
    note_value(grid).unwrap_or(Value::new(16))
}
/// The note value of the Edit window's grid. One that counts time has none.
pub(super) fn note_value(grid: Grid) -> Option<Value> {
    Some(match grid {
        // Nothing picked yet shows as a quarter note.
        Grid::Quarter | Grid::Slip => Value::new(4),
        Grid::Eighth => Value::new(8),
        Grid::EighthTriplet => Value {
            triplet: true,
            ..Value::new(8)
        },
        Grid::ThirtySecond => Value::new(32),
        Grid::Sixteenth => Value::new(16),
        Grid::Samples(_) | Grid::Frame(_) | Grid::Second(_) => return None,
    })
}
/// The first tick behind a place that a line of the Edit window's grid falls
/// on. Its lines run through every bar, as `Score::snap` has them.
fn after(grid: Grid, tick: u64, score: &Score, bars: &Bars, rate: u32) -> u64 {
    // Without a grid a row has one note for each quarter.
    let lines = match grid {
        Grid::Slip => Grid::Quarter,
        _ => grid,
    };
    let parts = match lines.parts() {
        Some(parts) => parts,
        None => {
            let from = bars.frame(tick);
            // Half way to the next tick is where that one begins to count.
            let half = from.midpoint(bars.frame(tick.saturating_add(1)));
            let mut frame = half.saturating_sub(2).max(from);
            while let Some(next) = line(grid, frame, rate) {
                let there = bars.tick(next);
                if there > tick {
                    return there;
                }
                frame = next;
            }
            return u64::MAX;
        }
    };
    let ppq = u128::from(bars.ppq());
    let mut count = u64::try_from(u128::from(tick) * parts / ppq).unwrap_or(u64::MAX);
    // A stroke begins on a tick that was found by way of its sample, so the
    // lines behind it are found the same way.
    while let Some(place) = score.grid_line(count, rate, lines) {
        let there = bars.tick(place);
        if there > tick {
            return there;
        }
        let Some(next) = count.checked_add(1) else {
            break;
        };
        count = next;
    }
    u64::MAX
}
/// The first line behind a frame, of a grid that counts time.
fn line(grid: Grid, frame: u64, rate: u32) -> Option<u64> {
    match grid {
        Grid::Samples(step) => {
            let step = u64::from(step.max(1));
            (frame / step * step).checked_add(step)
        }
        Grid::Frame(code) => {
            let now = code.at(frame, rate);
            let mut next = (1..=2).filter_map(|by| code.spot(now.checked_add(by)?, rate));
            next.find(|n| *n > frame)
        }
        Grid::Second(code) => {
            let now = code.rate.second(code.at(frame, rate));
            let start = |by| code.spot(code.rate.second_starts(now.checked_add(by)?)?, rate);
            (1..=2).filter_map(start).find(|n| *n > frame)
        }
        _ => None,
    }
}

impl Studio {
    pub(super) fn track_notes_did(&mut self, did: Vec<Did>) {
        if did.is_empty() {
            return;
        }
        // Notes were taken hold of, so nothing else is.
        if !did.iter().all(of_a_stroke) {
            self.selection = None;
            self.span = None;
        }
        let drawn = did.iter().find_map(|d| match d {
            Did::Draw(edits) => edits.first().map(|e| e.0),
            _ => None,
        });
        let mut hand = std::mem::take(&mut self.editors.edit);
        let turn = hand.turn;
        self.editors.away = true;
        self.obey(&mut hand, None, did);
        // The hand chooses the notes of a stroke once they are written. One that
        // was refused leaves everything as it was.
        if drawn.is_some() && hand.turn != turn {
            self.selection = None;
            self.span = None;
            self.paste_target = drawn;
        }
        self.editors.edit = hand;
        self.editors.away = false;
    }
    /// Keys that mean chosen notes and not clips. Returns whether one did.
    pub(super) fn edit_window_notes(&mut self, ctx: &egui::Context) -> bool {
        // A drag comes first, whatever else is chosen.
        if self.editors.edit.dragging() && tools::escaped(ctx) {
            return self.editors.edit.cancel();
        }
        // Before the first frame of a new session nothing is drawn of it yet.
        if self.doc.is_none() || self.ranged() || self.selection.is_some() {
            return false;
        }
        let every = self.note_lanes();
        let Some(doc) = &self.doc else { return false };
        let hand = &mut self.editors.edit;
        hand.watch(doc);
        hand.fill(doc, &self.score, &every);
        // Pasting is one action, whoever asks for it.
        if hand.chosen.is_empty() && hand.span.is_none() {
            return false;
        }
        if tools::escaped(ctx) {
            if ctx.input(tools::held) {
                // Another drag is given up.
                return false;
            }
            hand.let_go();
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
        let every = self.note_lanes();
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
        let picked = self.paste_target.filter(|t| self.note_lanes().contains(t));
        first.or(picked)
    }
    pub(super) fn pastes_notes(&self) -> bool {
        self.note_target().is_some()
    }
    pub(super) fn paste_notes(&mut self) -> Result<()> {
        let lane = self
            .note_target()
            .ok_or("click an instrument track first")?;
        let every = self.note_lanes();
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
    /// Those whose lanes show the notes, and not the clips they lie in.
    fn note_lanes(&self) -> Vec<usize> {
        let mut all = self.instruments();
        let tracks = self.doc.as_ref().map_or(&[][..], |d| &d.tracks);
        all.retain(|&i| !tracks[i].shows_note_clips());
        all
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use brotools_engine::midi::Event;
    use std::sync::Arc;

    #[test]
    fn a_row_goes_on_from_the_tick_its_first_note_was_given() {
        let lane = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(100., 100.));
        for keys in [[0, 127], [0, 0], [127, 127], [60, 65]] {
            let rows = |steps| {
                fit(
                    keys.into_iter(),
                    lane,
                    zooming::Notes { tight: true, steps },
                )
            };
            let fitted = rows(0);
            for key in keys {
                assert_eq!(fitted.key(fitted.y(key).unwrap() + fitted.high / 2.), key);
            }
            assert_eq!(rows(-14).keys.len(), 128);
            assert_eq!(rows(14).keys.len(), 1);
        }

        let mut studio = Studio::default();
        studio.add_midi(None).unwrap();
        let mut doc = studio.doc.take().unwrap();
        doc.sample_rate = 48_000;
        let song = doc.tracks[0].midi.as_mut().unwrap();
        song.ppq = 481;
        // 666,667 microseconds put the first eighth between two ticks.
        let tempo = Event {
            tick: 0,
            status: 0xff,
            meta: Some(0x51),
            data: vec![0x0a, 0x2c, 0x2b],
            was: None,
        };
        Arc::make_mut(&mut song.events).insert(0, tempo);
        let score = Score::compile(&doc).unwrap();
        let bars = Bars::new(&doc, &score);
        let grid = Grid::Eighth;
        let first = bars.tick(score.snap(bars.frame(241), 48_000, grid));
        assert_eq!(first, 240);
        assert_eq!(after(grid, 0, &score, &bars, 48_000), first);
        assert_eq!(after(grid, first, &score, &bars, 48_000), 481);
    }
    #[test]
    fn a_row_keeps_every_line_across_a_change_of_tempo() {
        let mut studio = Studio::default();
        studio.add_midi(None).unwrap();
        let mut doc = studio.doc.take().unwrap();
        doc.sample_rate = 48_000;
        let song = doc.tracks[0].midi.as_mut().unwrap();
        song.ppq = 3;
        // 300 BPM from the second of three ticks on.
        let faster = Event {
            tick: 2,
            status: 0xff,
            meta: Some(0x51),
            data: vec![0x03, 0x0d, 0x40],
            was: None,
        };
        let events = Arc::make_mut(&mut song.events);
        // The end of the track stays last.
        let mut end = events.pop().unwrap();
        end.tick = end.tick.max(3);
        events.extend([faster, end]);
        let score = Score::compile(&doc).unwrap();
        let bars = Bars::new(&doc, &score);
        let next = |tick| after(Grid::Eighth, tick, &score, &bars, 48_000);
        assert_eq!((next(0), next(2)), (2, 3));
    }
}
