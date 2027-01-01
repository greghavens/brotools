//! The Timeline selection, which plays and records, and the Edit selection, which is edited.
//! Linked they are one: `span` or `selection`, and the cursor. Unlinked, the cursor is the
//! transport's alone, and the Timeline selection and the Edit insertion are kept here.
use super::*;
use std::ops::Range;

pub(super) const NAME: &str = "Link Timeline and Edit Selection";

/// A field of the transport with the keyboard: the start, the end or the length.
pub(super) struct Typed {
    n: usize,
    /// The transport that it is in.
    at: egui::Id,
    units: rulers::Units,
    was: String,
    text: String,
    /// What was typed before the field was there to take it.
    early: Vec<egui::Event>,
}
/// Whether an event is for a field.
fn types(e: &egui::Event) -> bool {
    use egui::Event::{Copy, Cut, Key, Paste, Text};
    matches!(e, Copy | Cut | Key { .. } | Paste(_) | Text(_))
}
/// Leaves what comes ahead of the first slash, in a text or between events, and returns all
/// that comes behind it, in order.
fn cut_at_slash(events: &mut Vec<egui::Event>) -> Option<Vec<egui::Event>> {
    use egui::Event::{Paste, Text};
    let at = events
        .iter()
        .position(|e| matches!(e, Text(t) | Paste(t) if t.contains('/')))?;
    let mut rest = events.split_off(at);
    let (Text(text) | Paste(text)) = &mut rest[0] else {
        return None;
    };
    let (own, behind) = text.split_once('/')?;
    let (own, behind) = (own.to_owned(), behind.to_owned());
    *text = behind;
    if !own.is_empty() {
        events.push(Text(own));
    }
    if matches!(&rest[0], Text(t) | Paste(t) if t.is_empty()) {
        rest.remove(0);
    }
    Some(rest)
}
pub(super) const FIELDS: [&str; 3] = ["Start", "End", "Length"];
/// A field by its name. Those of the Edit selection come behind those of the Timeline.
fn field_name(n: usize) -> String {
    let whose = if n < FIELDS.len() { "Timeline" } else { "Edit" };
    format!("{whose} selection {}", FIELDS[n % FIELDS.len()])
}
/// What there is besides while they are not linked.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Split {
    /// The Timeline selection. Empty it is no selection, and the cursor counts.
    pub range: Range<u64>,
    /// Where edits are made while nothing is selected.
    pub edit: u64,
}
/// What one of the selections plays by itself. It records nothing and leads no machine.
#[derive(Clone, Debug)]
pub(super) struct Alone {
    /// As it was asked for. Of this each player gets what the session has by then.
    range: Range<u64>,
    /// Again and again, as Loop Playback is on.
    loops: bool,
    /// The transport goes back to where it was, and not where the preference says.
    pub back: bool,
}
impl Alone {
    /// As much of it as there is in a session that ends there.
    pub fn part(&self, end: u64) -> Option<Range<u64>> {
        let range = self.range.start..self.range.end.min(end);
        (!range.is_empty()).then_some(range)
    }
    /// The loop that it has, in place of any other.
    pub fn looped(&self, end: u64) -> Option<Range<u64>> {
        self.part(end).filter(|_| self.loops)
    }
}
/// A drag of the Timeline selection along a ruler.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Pull {
    /// A new one from here.
    New(u64),
    /// One of its ends, with the other.
    End(u64),
    /// Both, as they were, and where the mouse took hold of them.
    Both(Range<u64>, u64),
}
impl Pull {
    /// What is selected with the mouse there.
    pub fn to(&self, at: u64) -> Range<u64> {
        match self {
            Self::New(from) | Self::End(from) => at.min(*from)..at.max(*from),
            Self::Both(old, from) => {
                let length = old.end - old.start;
                let start = (old.start + at).saturating_sub(*from);
                start..start + length
            }
        }
    }
}
/// Which ends of a selection are copied to the other one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Ends {
    Both,
    Start,
    End,
}
impl Ends {
    /// The ends of `from` in place of those of `old`. One that passes the other takes it
    /// along.
    fn of(self, from: Range<u64>, old: Range<u64>) -> Range<u64> {
        match self {
            Self::Both => from,
            Self::Start => from.start..old.end.max(from.start),
            Self::End => old.start.min(from.end)..from.end,
        }
    }
}

impl Studio {
    /// The Edit insertion.
    pub(super) fn insertion(&self) -> u64 {
        self.split.as_ref().map_or(self.cursor, |s| s.edit)
    }
    /// The insertion goes there without the transport, unless they are linked.
    pub(super) fn put_insertion(&mut self, at: u64) {
        match &mut self.split {
            Some(split) => split.edit = at,
            None => self.cursor = at,
        }
    }
    /// Where editors show a line: what plays, or the insertion.
    pub(super) fn shown_place(&self) -> u64 {
        match self.playback.is_some() && !self.paused {
            true => self.cursor,
            false => self.insertion(),
        }
    }
    /// The insertion is where it was put, and not where the session plays.
    pub(super) fn rests(&self) -> bool {
        self.split.is_some() || self.playback.is_none() || self.paused
    }
    /// The Timeline selection, for all that plays, records or renders by it.
    pub(super) fn timeline_range(&self) -> Option<Range<u64>> {
        match &self.split {
            Some(split) => Some(split.range.clone()).filter(|r| !r.is_empty()),
            None => self.time_range(),
        }
    }
    /// The Edit selection as time, or the insertion by itself.
    pub(super) fn edited(&self) -> Range<u64> {
        let at = self.insertion();
        self.time_range().unwrap_or(at..at)
    }
    /// What is selected to be edited, a clip as well, or the insertion.
    fn meant(&self) -> Range<u64> {
        let clip = || Some(self.area().ok()?.range);
        let clip = clip().filter(|_| !self.ranged());
        clip.unwrap_or_else(|| self.edited())
    }
    pub(super) fn turn_link(&mut self) {
        if self.tape.live.is_some() {
            self.status = format!("Error · {}", live::BUSY);
            return;
        }
        self.dynamic.links = false;
        match self.split.take() {
            None => self.unlink(),
            Some(split) => {
                // The Edit selection is the one that stays.
                let at = self.time_range().map_or(split.edit, |r| r.start);
                match self.playback.is_some() && !self.paused {
                    true => self.began = self.began.map(|_| at),
                    false => self.action(Action::Place(at)),
                }
            }
        }
    }
    /// Both are as they are now, and go their own ways from here.
    pub(super) fn unlink(&mut self) {
        if self.split.is_none() {
            let at = self.began.filter(|_| !self.rests()).unwrap_or(self.cursor);
            self.split = Some(Split {
                range: self.rolled(),
                edit: self.time_range().map_or(at, |r| r.start),
            });
        }
    }
    /// Puts the transport and the marker there as a click does when they are linked, and
    /// leaves the Edit selection alone.
    pub(super) fn place_time(&mut self, at: u64) -> Result<()> {
        if self.split.is_none() {
            return self.run(Action::Place(at));
        }
        let kept = (self.split.take(), self.span.clone(), self.editors.mark);
        let done = self.carry_out(Action::Place(at));
        (self.split, self.span, self.editors.mark) = kept;
        done
    }
    /// A new Timeline selection, with the transport at its start. What plays goes there only
    /// if somebody `goes` there by the mouse, and else comes back to it. It is kept as it was
    /// asked for, also where the session has ended.
    pub(super) fn set_time(&mut self, range: Range<u64>, goes: bool) {
        let latest = brotools_engine::LATEST;
        if range.end > self.end.max(latest) {
            self.status = format!("Error · there is nothing beyond {latest} samples to select");
            return;
        }
        let Some(split) = &mut self.split else { return };
        split.range = range.clone();
        let still = self.playback.is_none() || self.paused;
        if self.alone.is_some() || !(goes || still || self.dynamic.on) {
            self.began = self.began.map(|_| range.start);
        } else if let Err(e) = self.place_time(range.start) {
            self.status = format!("Error · {e}");
        }
        // Dynamic Transport takes the loop along by itself.
        if !self.dynamic.on
            && self.cycle.enabled
            && self.tape.live.is_none()
            && let Some(range) = self.loopable()
        {
            self.cycle.recall(Some(range));
            self.take_loop();
        }
    }
    /// The Timeline selection by its fields. Linked, that is the Edit selection.
    pub(super) fn select_time(&mut self, range: Range<u64>) {
        match self.split.is_some() {
            true => self.set_time(range, false),
            false => self.retime(range),
        }
    }
    /// The Edit selection with another time. All else of it stays: its tracks, its lane, and
    /// whose turn the next edit is.
    pub(super) fn retime(&mut self, range: Range<u64>) {
        let Some(doc) = &self.doc else { return };
        let last = doc.tracks.len().saturating_sub(1);
        self.settle_use();
        if self.lost_lane() {
            self.status =
                "Error · the automation lane in use is gone. Click in a track first.".into();
            return;
        }
        let own = match &self.span {
            Some(span) => Some((span.tracks(), span.lane())),
            None => self.area().ok().map(|a| (a.span().tracks(), None)),
        };
        let kept = (self.paste_target, self.board.chosen.clone());
        let fresh = || (kept.0.map_or(0..=last, |t| t..=t), None);
        let (tracks, lane) = own.clone().unwrap_or_else(fresh);
        match self.mark(tools::Span::over(tracks, &range).in_lane(lane)) {
            Ok(()) if own.is_some() => (self.paste_target, self.board.chosen) = kept,
            Ok(()) => {}
            Err(e) => self.status = format!("Error · {e}"),
        }
    }
    /// The Timeline selection is to be the same as the Edit selection.
    pub(super) fn time_to_edit(&mut self, ends: Ends) {
        if self.split.is_some() {
            let range = ends.of(self.meant(), self.rolled());
            self.set_time(range, false);
        }
    }
    /// The Edit selection is to be the same as the Timeline selection.
    pub(super) fn edit_to_time(&mut self, ends: Ends) {
        if self.split.is_some() {
            self.retime(ends.of(self.rolled(), self.meant()));
        }
    }
    /// Plays the Timeline selection, or from its point to the end.
    pub(super) fn play_timeline(&mut self) {
        self.play_selection(self.rolled(), false);
    }
    /// Plays the Edit selection, or from the insertion, and leaves the Timeline as it is.
    pub(super) fn play_edit(&mut self) {
        self.play_selection(self.meant(), self.split.is_some());
    }
    fn play_selection(&mut self, range: Range<u64>, back: bool) {
        if self.tape.live.is_some() || self.recording.is_some() {
            self.status = format!("Error · {}", live::BUSY);
            return;
        }
        let alone = Alone {
            range: match range.is_empty() {
                true => range.start..u64::MAX,
                false => range.clone(),
            },
            loops: self.cycle.enabled && !range.is_empty(),
            back,
        };
        if alone.part(self.end).is_none() {
            self.status = "Error · the session has nothing to play there".into();
            return;
        }
        // A hand on the transport, and no take or machine waits for it.
        self.sync.hand();
        self.tape.ready = false;
        self.drop_wait();
        if self.playback.is_some() || self.aside {
            self.leave_off("Stopped");
        }
        let rest = self.cursor;
        self.set_out_from(range.start);
        self.alone = Some(alone);
        let done = self.play_or_stop(false, false);
        if self.playback.is_none() {
            (self.alone, self.cursor) = (None, rest);
        } else if back {
            self.began = Some(rest);
        }
        if let Err(e) = done {
            self.status = format!("Error · {e}");
        }
    }
    /// Whether a selection plays by itself of which the session has nothing any more.
    pub(super) fn alone_is_over(&self) -> bool {
        let alone = self.alone.as_ref();
        alone.is_some_and(|a| a.part(self.end).is_none())
    }
    /// The session ends there now. That limits the insertion, and no selection.
    pub(super) fn clamp_split(&mut self, end: u64) {
        if let Some(split) = &mut self.split {
            split.edit = split.edit.min(end);
        }
    }
    /// One of the fields of the Timeline selection in the transport, or of the Edit selection
    /// beside the main counter.
    pub(super) fn time_field(&mut self, ui: &mut egui::Ui, n: usize, place: Rect) {
        let shown = self.time_shown(n);
        let name = field_name(n);
        let id = ui.id().with(&name);
        let font = egui::FontId::proportional(11.);
        let Some(mut typed) = self.timing.take_if(|t| (t.n, t.at) == (n, ui.id())) else {
            let press = ui.interact(place, id, egui::Sense::click());
            press.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &name));
            let at = place.right_center() - vec2(2., 0.);
            let right = egui::Align2::RIGHT_CENTER;
            ui.painter().text(at, right, &shown, font, skin::NUMBER);
            if press.clicked() && self.doc.is_some() && self.tape.live.is_none() {
                self.type_field(ui, n, vec![]);
            }
            press.on_hover_text("Click to type");
            return;
        };
        // In its first picture the field could not tell that a key ended it.
        let ready = ui.memory(|m| m.had_focus_last_frame(id.with("typed")));
        let mut next = None;
        ui.input_mut(|i| {
            typed.early.extend(i.events.extract_if(.., |e| types(e)));
            if ready {
                next = cut_at_slash(&mut typed.early);
                i.events.append(&mut typed.early);
            }
        });
        if next.is_some() {
            // A key behind the slash can have taken the focus by now.
            ui.memory_mut(|m| {
                m.move_focus(egui::FocusDirection::None);
                m.request_focus(id.with("typed"));
            });
        }
        let edit = egui::TextEdit::singleline(&mut typed.text)
            .id(id.with("typed"))
            .frame(false)
            .margin(egui::Margin::ZERO)
            .horizontal_align(egui::Align::RIGHT)
            .font(font)
            .text_color(skin::NUMBER);
        let edit = ui.put(place, edit);
        // An Escape that waited for the field did not take the focus from it.
        let left = || ui.input(|i| i.key_pressed(egui::Key::Escape));
        if next.is_none() && !edit.lost_focus() && !left() {
            self.timing = Some(typed);
            return;
        }
        let hit = |key| ui.input(|i| i.key_pressed(key));
        let (escaped, entered) = (hit(egui::Key::Escape), hit(egui::Key::Enter));
        // None of these keys may do anything else as well.
        ui.input_mut(|i| i.events.retain(|e| !types(e)));
        if escaped {
            return;
        }
        if typed.text != typed.was {
            self.type_time(n, typed.units, &typed.text);
        }
        // As the guide has it, a slash goes on to the next field, and so does what follows.
        if let Some(early) = next.filter(|_| !entered) {
            let first = n - n % FIELDS.len();
            self.type_field(ui, first + (n + 1) % FIELDS.len(), early);
        }
    }
    /// Starts typing over what a field shows, with what was typed already.
    fn type_field(&mut self, ui: &egui::Ui, n: usize, early: Vec<egui::Event>) {
        let was = self.time_shown(n);
        let id = ui.id().with(field_name(n)).with("typed");
        event_typing::select_all(ui.ctx(), id, &was);
        ui.memory_mut(|m| m.request_focus(id));
        self.timing = Some(Typed {
            n,
            at: ui.id(),
            units: self.units,
            text: was.clone(),
            was,
            early,
        });
        ui.ctx().request_repaint();
    }
    /// The selection that a field is about.
    fn range_of(&self, n: usize) -> Range<u64> {
        match n < FIELDS.len() {
            true => self.rolled(),
            false => self.edited(),
        }
    }
    /// What a field shows.
    pub(super) fn time_shown(&self, n: usize) -> String {
        let empty = blank();
        let bars = rulers::Bars::new(self.doc.as_ref().unwrap_or(&empty), &self.score);
        let range = self.range_of(n);
        match n % FIELDS.len() {
            0 => rulers::show(self.units, range.start, &bars),
            1 => rulers::show(self.units, range.end, &bars),
            _ => rulers::show_length(self.units, range.start, range.end, &bars),
        }
    }
    fn type_time(&mut self, n: usize, units: rulers::Units, text: &str) {
        let Some(doc) = &self.doc else { return };
        let bars = rulers::Bars::new(doc, &self.score);
        let range = self.range_of(n);
        let found = match n % FIELDS.len() {
            2 => edit_dialogs::read_length(units, text, range.start, true, &bars)
                .and_then(|l| range.start.checked_add(l)),
            _ => rulers::read(units, text.trim(), &bars),
        };
        let range = match (found, n % FIELDS.len()) {
            (Some(at), 0) => at..range.end.max(at),
            (Some(at), _) => range.start.min(at)..at,
            (None, _) => {
                self.status = format!("Error · {text} is no time");
                return;
            }
        };
        match n < FIELDS.len() {
            true => self.select_time(range),
            false => self.retime(range),
        }
    }
}
