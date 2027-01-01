//! The Step Input page of the MIDI Operations window: notes from a keyboard,
//! one step at a time.
use super::*;
use brotools_engine::{
    Shape,
    midi::NoteEdit,
    midi_heard::{Listen, Played},
    stepping::{Change, Entered, Step, Stepper, TUPLET},
};
use brotools_surface::keys::Message;
use egui::Key;
use midi_ops::{switched, typed, upto, velocity, whole};
use std::collections::{BTreeMap, BTreeSet};

const STEPS: [&str; 3] = ["Undo Step", "Next Step", "Redo Step"];
const NOTES: [u8; 7] = [1, 2, 4, 8, 16, 32, 64];
/// The keys of the keypad, in the order of `NOTES`.
const DIGITS: [Key; 7] = [
    Key::Num1,
    Key::Num2,
    Key::Num4,
    Key::Num5,
    Key::Num6,
    Key::Num7,
    Key::Num8,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Press {
    Undo,
    Next,
    Redo,
}
const PRESSES: [Press; 3] = [Press::Undo, Press::Next, Press::Redo];

/// Where the steps are, for as long as nobody goes elsewhere.
struct Walk {
    steps: Stepper,
    /// The number that stays with the track, and its place. The walk ends when
    /// that changes.
    track: u64,
    at: usize,
    cursor: u64,
    /// Beginnings of the notes that were entered and have been there since.
    own: BTreeSet<Begin>,
    /// The tick it began at, and the frame, which can lie beside it.
    from: (u64, u64),
}
/// Tick, channel, key and velocity.
type Begin = (u64, u8, u8, u8);
fn begin(n: &Entered) -> Begin {
    (n.tick, n.channel, n.key, n.velocity)
}
pub(super) struct StepInput {
    on: bool,
    /// The number of the track that stays with it.
    to: Option<u64>,
    note: u8,
    dotted: bool,
    tuplet: (bool, (u8, u8)),
    length: u8,
    /// Use this velocity instead of the one that is played.
    fixed: bool,
    velocity: u8,
    keypad: bool,
    triggers: [Option<Vec<u8>>; 3],
    /// The trigger that waits for a message, and what came.
    learning: Option<(usize, Option<Vec<u8>>)>,
    walk: Option<Walk>,
    /// What came since the last frame.
    played: Vec<Message>,
    /// When waits for a note began that nothing later has been heard of yet.
    /// The keys that were down then can still turn out to have gone up before.
    parted: Vec<Instant>,
    /// The last of them that something later was heard of. A key from before
    /// it that comes even later is not entered.
    cut: Option<Instant>,
    /// When it took the keyboard from tracks that had it, and what those heard. That is
    /// not entered as well.
    taken: Option<(Instant, Vec<Listen>)>,
    /// The keys that are down, by keyboard, channel and key, with every press in turn
    /// and whether that was entered.
    down: BTreeMap<(Arc<str>, u8, u8), Vec<bool>>,
    /// When the last of what came since the last frame was played, also if the
    /// wait has kept it.
    reached: Option<Instant>,
    /// The page took part in this frame. Behind a dialog it does not.
    seen: bool,
    /// The page was there in the last frame.
    shown: bool,
    /// Whether it was on when the keyboards were last given out.
    had: bool,
}
impl Default for StepInput {
    fn default() -> Self {
        Self {
            on: false,
            to: None,
            note: 8,
            dotted: false,
            tuplet: (false, (3, 2)),
            length: 100,
            fixed: false,
            velocity: 80,
            keypad: false,
            triggers: [None, None, None],
            learning: None,
            walk: None,
            played: vec![],
            parted: vec![],
            cut: None,
            taken: None,
            down: BTreeMap::new(),
            reached: None,
            seen: false,
            shown: false,
            had: false,
        }
    }
}
/// A message that can trigger a step, without the ends of notes.
fn trigger(bytes: &[u8]) -> Option<Vec<u8>> {
    match (bytes[0] >> 4, bytes) {
        (9, [status, key, 1..=127]) => Some(vec![*status, *key]),
        (0xa..=0xe, _) => Some(bytes.to_vec()),
        _ => None,
    }
}
fn told(trigger: &[u8]) -> String {
    let channel = (trigger[0] & 15) + 1;
    let what = match (trigger[0] >> 4, trigger) {
        (9, [_, key]) => midi_ops::key_name(*key),
        (0xa, [_, key, value]) => format!("{} pressure {value}", midi_ops::key_name(*key)),
        (0xb, [_, number, value]) => format!("CC {number} = {value}"),
        (0xc, [_, number]) => format!("Program {}", number + 1),
        (0xd, [_, value]) => format!("Pressure {value}"),
        (_, [_, low, high]) => format!("Bend {}", i32::from(*high) * 128 + i32::from(*low) - 8192),
        _ => return String::new(),
    };
    format!("{what}, ch {channel}")
}
impl StepInput {
    /// A wait for a note has begun, which keeps what is played from then on.
    pub fn part(&mut self, begun: Instant) {
        self.parted.push(begun);
    }
    pub fn reach(&mut self, latest: Option<Instant>) {
        self.reached = self.reached.max(latest);
    }
    /// Lets go of the keys that were down as a wait began, now that something
    /// from this time was heard.
    fn cross(&mut self, at: Instant) {
        let over = self.parted.iter().filter(|b| **b <= at).max().copied();
        if over.is_some() {
            self.parted.retain(|b| *b > at);
            self.cut = self.cut.max(over);
            self.let_go();
        }
    }
    #[cfg(test)]
    pub fn pretend_on(&mut self, on: bool) {
        self.on = on;
    }
    #[cfg(test)]
    pub fn pretend_to(&mut self, track: u64) {
        self.to = Some(track);
    }
    #[cfg(test)]
    pub fn pretend_shown(&mut self, shown: bool) {
        (self.on, self.shown) = (true, shown);
    }
    /// Whether what is played is entered. That takes the page as well.
    pub fn enters(&self) -> bool {
        self.on && self.shown
    }
    /// Takes what was played since the last frame.
    pub fn hear(&mut self, played: Vec<Message>) {
        self.played = played;
        self.shown = std::mem::take(&mut self.seen);
        if !self.shown {
            self.let_go();
        }
    }
    /// The tracks are others or in another order.
    pub fn forget(&mut self) {
        (self.walk, self.taken) = (None, None);
        self.down.clear();
    }
    /// Several edits were passed over, and nobody saw what came between.
    pub fn lose(&mut self) {
        if let Some(walk) = &mut self.walk {
            walk.own.clear();
        }
    }
    /// The walk ends when the destination or the cursor is somewhere else.
    fn settle(&mut self, cursor: u64) {
        let to = self.to;
        self.walk
            .take_if(|w| Some(w.track) != to || w.cursor != cursor);
    }
    /// The session has changed. A note that has gone is not ours any more, even
    /// if one like it comes later. Of two that begin alike neither is.
    pub fn follow(&mut self, old: &Session, doc: &Session) {
        let Some(walk) = &mut self.walk else { return };
        let events = |d: &Session| Some(d.tracks.get(walk.at)?.midi.as_ref()?.events.clone());
        let (Some(old), Some(new)) = (events(old), events(doc)) else {
            self.walk = None;
            return;
        };
        if !Arc::ptr_eq(&old, &new) && !walk.own.is_empty() {
            let on = new
                .iter()
                .filter_map(|e| match (e.status >> 4, &e.data[..]) {
                    (9, &[key, hard]) if hard > 0 => Some((e.tick, e.status & 15, key, hard)),
                    _ => None,
                });
            let (mut there, mut twice) = (BTreeSet::new(), BTreeSet::new());
            for begin in on.filter(|b| walk.own.contains(b)) {
                if !there.insert(begin) {
                    twice.insert(begin);
                }
            }
            walk.own = &there - &twice;
        }
    }
    fn step(&self) -> Step {
        Step {
            note: self.note,
            shape: match self.dotted {
                true => Shape::Dotted,
                false => Shape::Straight,
            },
            tuplet: self.tuplet.0.then_some(self.tuplet.1),
            length: self.length,
        }
    }
    fn holds(&self) -> bool {
        self.walk.as_ref().is_some_and(|w| w.steps.holds())
    }
    /// Forgets keys that are down, for example when the page closes.
    pub fn let_go(&mut self) {
        self.down.clear();
        if let Some(walk) = &mut self.walk {
            walk.steps.let_go();
        }
    }
    /// What was entered so far has nothing to do with the steps from here on.
    fn part_keys(&mut self) {
        self.down.values_mut().flatten().for_each(|e| *e = false);
    }
    /// Whether a track sounded this before the keyboard was taken from it.
    fn was_heard(&self, message: &Message) -> bool {
        let bytes = message.bytes();
        let played = Played {
            port: message.port.clone(),
            at: message.at,
            bytes: [bytes[0], bytes[1], 0],
        };
        self.taken
            .as_ref()
            .is_some_and(|(at, all)| message.at < *at && all.iter().any(|l| l.takes(&played)))
    }
    /// Draws the page and tells which of the buttons was pressed.
    fn rows(&mut self, ui: &mut egui::Ui, tracks: &[(u64, String)]) -> Option<Press> {
        let mut press = None;
        ui.checkbox(&mut self.on, "Enable");
        egui::Grid::new("step input").num_columns(2).show(ui, |ui| {
            ui.label("Destination:");
            let name = tracks.iter().find(|t| Some(t.0) == self.to);
            egui::ComboBox::from_id_salt("step destination")
                .width(170.)
                .selected_text(name.map_or("Choose a track", |t| &t.1))
                .show_ui(ui, |ui| {
                    for (id, name) in tracks {
                        ui.selectable_value(&mut self.to, Some(*id), name);
                    }
                });
            ui.end_row();
            ui.label("Step Increment:");
            ui.horizontal(|ui| {
                for note in NOTES {
                    ui.selectable_value(&mut self.note, note, format!("1/{note}"));
                }
                ui.checkbox(&mut self.dotted, "Dotted");
            });
            ui.end_row();
            switched(ui, &mut self.tuplet, "Tuplet:", |ui, (own, of)| {
                let one = typed(ui, own, 1..=TUPLET, 0.1, |v| v.to_string(), whole);
                ui.label("in time of");
                typed(ui, of, 1..=TUPLET, 0.1, |v| v.to_string(), whole) | one
            });
            ui.label("Note Length:");
            upto(ui, &mut self.length, 1..=100);
            ui.end_row();
            skin::radio_value(ui, &mut self.fixed, false, "Use Input Velocity");
            ui.end_row();
            skin::radio_value(ui, &mut self.fixed, true, "Set Velocity To:");
            self.fixed |= velocity(ui, &mut self.velocity);
            ui.end_row();
        });
        ui.checkbox(&mut self.keypad, "Enable Numeric Keypad Shortcuts");
        ui.separator();
        let steps = self.walk.as_ref().map(|w| &w.steps);
        // A button lets go of what was held as a wait began, so it is for the
        // steps before that.
        let holds = self.holds() && self.parted.is_empty();
        let dropped = self.holds() && !holds;
        let can = [
            steps.is_some_and(Stepper::can_undo) || dropped,
            self.on && self.to.is_some(),
            steps.is_some_and(Stepper::can_redo) || dropped,
        ];
        ui.columns(3, |all| {
            for (n, ui) in all.iter_mut().enumerate() {
                let name = match (n, holds) {
                    (0, true) => "Decrement",
                    (1, true) => "Increment",
                    _ => STEPS[n],
                };
                let button = egui::Button::new(name).min_size(vec2(110., 0.));
                if ui.add_enabled(can[n] && self.on, button).clicked() {
                    press = Some(PRESSES[n]);
                }
                let waits = self.learning.as_ref().filter(|l| l.0 == n);
                let shown = match (waits, &self.triggers[n]) {
                    (Some((_, None)), _) => "Play a trigger…".into(),
                    (Some((_, Some(new))), _) | (None, Some(new)) => told(new),
                    _ => "No trigger".into(),
                };
                let field = egui::Button::new(shown).selected(waits.is_some());
                let field = ui.add(field.min_size(vec2(110., 0.)));
                let field = field.on_hover_text(
                    "Click, play a note or controller, and press Enter. Backspace removes it.",
                );
                if field.clicked() {
                    self.learning = Some((n, None));
                }
            }
        });
        press
    }
    /// The keys of a trigger that is being learned, then those of the keypad.
    fn keys(&mut self, ctx: &egui::Context) -> Vec<Press> {
        let mut presses = vec![];
        // A field that is written in has the keys. If that is not known yet, its own
        // come again, from the keypad and from the row of numbers.
        let unsure = self.learning.is_none() && keypad::is_unsure(ctx);
        if unsure && self.keypad && self.on {
            keypad::wait(ctx, |e| match e {
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    let own = [Key::Period, Key::Num0, Key::Num3];
                    modifiers.is_none() && (DIGITS.contains(key) || own.contains(key))
                }
                _ => false,
            });
        }
        if unsure || keypad::is_typed_in(ctx) && self.learning.is_none() {
            return presses;
        }
        // A button with the focus is pressed with Enter.
        let button = ctx.memory(|m| m.focused().is_some());
        let hit = |key| ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
        if let Some((n, new)) = self.learning.take() {
            if hit(Key::Enter) {
                if new.is_some() {
                    self.triggers[n] = new;
                }
            } else if hit(Key::Backspace) || hit(Key::Delete) {
                self.triggers[n] = None;
            } else if !hit(Key::Escape) {
                self.learning = Some((n, new));
            }
            return presses;
        }
        if !self.keypad || !self.on {
            return presses;
        }
        keypad::untype(ctx);
        for (note, key) in NOTES.into_iter().zip(DIGITS) {
            if hit(key) {
                self.note = note;
            }
        }
        self.dotted ^= hit(Key::Period);
        self.tuplet.0 ^= hit(Key::Num3);
        while !button && hit(Key::Enter) {
            presses.push(Press::Next);
        }
        while hit(Key::Num0) {
            presses.push(Press::Undo);
        }
        presses
    }
}
fn edit(n: &Entered) -> NoteEdit {
    NoteEdit {
        channel: n.channel,
        key: n.key,
        velocity: n.velocity,
        tick: n.tick,
        length: n.length,
    }
}

impl Studio {
    /// The page, and what is played while it is open.
    pub(super) fn step_page(&mut self, ui: &mut egui::Ui) -> Option<usize> {
        self.catch_up();
        let doc = self.doc.as_ref()?;
        let ids = self.surfaces.ids.iter().copied();
        let all = ids.zip(&doc.tracks).filter(|(_, t)| t.midi.is_some());
        let tracks: Vec<_> = all.map(|(id, t)| (id, t.name.clone())).collect();
        let cursor = self.insertion();
        let steps = &mut self.editing.steps;
        steps.to = steps.to.filter(|to| tracks.iter().any(|t| t.0 == *to));
        if steps.to.is_none() {
            // The track that was clicked is the likely one.
            let chosen = self.chosen();
            let own = chosen.iter().filter_map(|&t| self.surfaces.ids.get(t));
            let mut own = own.filter(|id| tracks.iter().any(|t| t.0 == **id));
            let first = own.next().copied().or(tracks.first().map(|t| t.0));
            self.editing.steps.to = first;
        }
        // Somewhere else the steps begin anew, also for Undo Step.
        self.editing.steps.settle(cursor);
        let press = self.editing.steps.rows(ui, &tracks)?;
        PRESSES.iter().position(|p| *p == press)
    }
    /// Enters what came from the keyboards, the buttons and the keypad. The
    /// page shows a value that cannot be read if `wrong`.
    pub(super) fn step_input(&mut self, ctx: &egui::Context, press: Option<usize>, wrong: bool) {
        self.editing.steps.seen = true;
        self.catch_up();
        // It has the keyboard for itself from the moment it is there.
        let steps = &mut self.editing.steps;
        if !std::mem::replace(&mut steps.shown, true) || steps.on != steps.had {
            steps.had = steps.on;
            let gone = self.turn_keys();
            let steps = &mut self.editing.steps;
            steps.taken = steps.on.then_some(gone);
        }
        // The page may have chosen another destination just now.
        self.editing.steps.settle(self.insertion());
        // What is held then is not entered later either.
        if !self.editing.steps.on || wrong || !self.stopped() {
            self.editing.steps.let_go();
        }
        let mut presses = self.editing.steps.keys(ctx);
        presses.extend(press.map(|n| PRESSES[n]));
        let played = std::mem::take(&mut self.editing.steps.played);
        let begun = self.editing.steps.parted.iter().max().copied();
        // A button comes after a wait that has begun, so what was played before
        // that goes first.
        let begun = begun.filter(|_| !presses.is_empty());
        let (before, rest): (Vec<_>, Vec<_>) = played
            .into_iter()
            .partition(|m| begun.is_some_and(|b| m.at < b));
        for message in before {
            self.before_wait(|s| s.step_heard(&message, wrong));
        }
        if !presses.is_empty() {
            self.editing.steps.cross(Instant::now());
        }
        for press in presses {
            self.step_said(wrong, |s| s.step_press(press));
        }
        for message in rest {
            self.before_wait(|s| s.step_heard(&message, wrong));
        }
        if let Some(at) = self.editing.steps.reached.take() {
            self.editing.steps.cross(at);
        }
    }
    fn step_heard(&mut self, message: &Message, wrong: bool) {
        let steps = &mut self.editing.steps;
        steps.cross(message.at);
        // Neither a key nor a trigger may change what came after it.
        if steps.cut.is_some_and(|cut| message.at < cut) {
            return;
        }
        let bytes = message.bytes();
        let new = trigger(bytes);
        let (channel, status) = (bytes[0] & 15, bytes[0] >> 4);
        // A key can come up at any time, also while a trigger is chosen.
        if let (8 | 9, &[_, key, hard]) = (status, bytes)
            && (status == 8 || hard == 0)
        {
            // It belongs to the press of its own keyboard.
            let own = (message.port.clone(), channel, key);
            let presses = steps.down.get_mut(&own).filter(|all| !all.is_empty());
            let entered = presses.is_some_and(|all| all.remove(0));
            if entered && steps.holds() {
                self.step_said(false, |s| s.step_walk(|w, _| w.release(channel, key)));
            }
            return;
        }
        let own = (message.port.clone(), channel, bytes[1]);
        if status == 9 {
            steps.down.entry(own.clone()).or_default().push(false);
        }
        if steps.was_heard(message) {
            return;
        }
        if let Some((_, waiting)) = &mut steps.learning {
            if new.is_some() {
                *waiting = new;
            }
            return;
        }
        if !steps.on {
            return;
        }
        let pulled = steps.triggers.iter().position(|t| t.is_some() && *t == new);
        if let Some(n) = pulled {
            self.step_said(wrong, |s| s.step_press(PRESSES[n]));
            return;
        }
        if let (9, &[_, key, hard]) = (status, bytes) {
            self.step_said(wrong, |s| {
                s.step_key(channel, key, hard)?;
                let presses = s.editing.steps.down.get_mut(&own);
                if let Some(last) = presses.and_then(|all| all.last_mut()) {
                    *last = true;
                }
                Ok(())
            });
        }
    }
    /// The page is not shown, so nothing is entered.
    pub(super) fn step_rest(&mut self) {
        let steps = &mut self.editing.steps;
        steps.played.clear();
        steps.cross(Instant::now());
        steps.learning = None;
        steps.let_go();
    }
    fn step_said(&mut self, wrong: bool, act: impl FnOnce(&mut Self) -> Result<()>) {
        let done = match wrong {
            true => Err("correct the value that is marked first".into()),
            false if !self.stopped() => Err("stop playback to enter steps".into()),
            false => act(self),
        };
        if let Err(e) = done {
            self.status = format!("Error · {e}");
        }
    }
    fn step_key(&mut self, channel: u8, key: u8, hard: u8) -> Result<()> {
        let steps = &self.editing.steps;
        let hard = if steps.fixed { steps.velocity } else { hard };
        self.step_start()?;
        self.step_walk(|w, step| w.press(channel, key, hard, step).map(|()| None))
    }
    fn step_press(&mut self, press: Press) -> Result<()> {
        if press == Press::Next {
            self.step_start()?;
        }
        self.step_walk(|w, step| {
            Ok(match press {
                Press::Undo => w.undo(),
                Press::Redo => w.redo(),
                Press::Next => w.next(step).map(|()| None)?,
            })
        })
    }
    /// Begins at the cursor, unless the steps have left it there.
    fn step_start(&mut self) -> Result<()> {
        let track = self.editing.steps.to.ok_or("choose a destination first")?;
        let at = self.surfaces.ids.iter().position(|id| *id == track);
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let midi = at.and_then(|t| doc.tracks.get(t)?.midi.as_ref());
        let ppq = midi.ok_or("choose a destination first")?.ppq;
        let same = |w: &Walk| w.track == track && w.cursor == self.insertion();
        if !self.editing.steps.walk.as_ref().is_some_and(same) {
            let tick = self.score.tick_at_frame(self.insertion())?;
            self.editing.steps.part_keys();
            self.editing.steps.walk = Some(Walk {
                steps: Stepper::new(ppq, tick)?,
                track,
                at: at.unwrap_or_default(),
                cursor: self.insertion(),
                own: BTreeSet::new(),
                from: (tick, self.insertion()),
            });
        }
        Ok(())
    }
    /// Takes a step and writes what comes of it. One that cannot be written
    /// was never taken.
    fn step_walk(
        &mut self,
        go: impl FnOnce(&mut Stepper, &Step) -> Result<Option<Change>>,
    ) -> Result<()> {
        let step = self.editing.steps.step();
        let Some(walk) = &mut self.editing.steps.walk else {
            return Ok(());
        };
        let before = walk.steps.place()?;
        let change = go(&mut walk.steps, &step)?;
        let after = walk.steps.place()?;
        let start = walk.from;
        let frame = match after == before {
            true => self.insertion(),
            false if after == start.0 => start.1,
            false => self.score.frame_at_tick(after)?,
        };
        if (change.is_some() || after != before)
            && let Err(e) = self.step_write(change, frame)
        {
            if let Some(walk) = &mut self.editing.steps.walk {
                walk.steps.cancel();
                walk.steps.let_go();
            }
            self.editing.steps.part_keys();
            return Err(e);
        }
        if after != before {
            // A paused player would put the cursor back.
            self.lend_output();
            // Redo comes back here too.
            self.put_insertion(frame.min(self.end));
            self.action(Action::Place(frame));
            let cursor = self.insertion();
            if let Some(walk) = &mut self.editing.steps.walk {
                walk.cursor = cursor;
            }
        }
        Ok(())
    }
    /// Writes or removes notes and makes the session last up to the cursor, so
    /// that a rest at the end is part of it. Only the history makes it shorter
    /// again, as others may count on its length since.
    fn step_write(&mut self, change: Option<Change>, until: u64) -> Result<()> {
        let walk = self.editing.steps.walk.as_ref().ok_or("no step")?;
        let (track, own) = (walk.at, &walk.own);
        let mut begun = vec![];
        let edits = match change {
            None => vec![],
            Some(Change::Write(notes)) => {
                begun.extend(notes.iter().map(begin));
                let new = notes.iter().map(|n| (track, (None, Some(edit(n)))));
                new.collect()
            }
            Some(Change::Remove(notes)) => {
                let doc = self.doc.as_ref().ok_or("open a session")?;
                let all = self.score.notes.get(track).ok_or("unknown track")?;
                let find = |n: &Entered| {
                    let own =
                        |on: &usize| roll::read(doc, &self.score, (track, *on)) == Some(edit(n));
                    let on = all.iter().map(|n| n.on).find(own);
                    on.map(|on| (track, (Some(on), None)))
                };
                // Notes that were changed or taken back since are left alone.
                let ours = notes.iter().filter(|n| own.contains(&begin(n)));
                ours.filter_map(find).collect()
            }
        };
        self.edit_midi(|doc| {
            let written = match edits.is_empty() {
                true => BTreeSet::new(),
                false => midi_edit::write(doc, edits)?,
            };
            if doc.end()? < until {
                doc.minimum_frames = Some(until);
            }
            Ok(written)
        })?;
        // One that begins like another cannot be told from it later.
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let events = doc.tracks.get(track).and_then(|t| t.midi.as_ref());
        let events = &events.ok_or("unknown track")?.events;
        begun.retain(|b| {
            let same = |e: &&brotools_engine::midi::Event| {
                (e.tick, e.status) == (b.0, 0x90 | b.1) && e.data == [b.2, b.3]
            };
            events.iter().filter(same).count() == 1
        });
        if let Some(walk) = &mut self.editing.steps.walk {
            walk.own.extend(begun);
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "step_input_tests.rs"]
mod tests;
