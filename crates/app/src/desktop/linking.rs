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
    fresh: bool,
}
pub(super) const FIELDS: [&str; 3] = ["Start", "End", "Length"];
/// What there is besides while they are not linked.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Split {
    /// The Timeline selection. Empty it is no selection, and the cursor counts.
    pub range: Range<u64>,
    /// Where edits are made while nothing is selected.
    pub edit: u64,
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
    pub fn to(&self, at: u64, end: u64) -> Range<u64> {
        let at = at.min(end);
        match self {
            Self::New(from) | Self::End(from) => at.min(*from)..at.max(*from),
            Self::Both(old, from) => {
                let length = old.end - old.start;
                let start = (old.start + at).saturating_sub(*from);
                let start = start.min(end.saturating_sub(length));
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
    /// if somebody `goes` there by the mouse.
    pub(super) fn set_time(&mut self, range: Range<u64>, goes: bool) {
        let end = self.end;
        let range = range.start.min(end)..range.end.min(end);
        let Some(split) = &mut self.split else { return };
        split.range = range.clone();
        let still = self.playback.is_none() || self.paused;
        if (goes || still)
            && let Err(e) = self.place_time(range.start)
        {
            self.status = format!("Error · {e}");
        }
        // Dynamic Transport takes the loop along by itself.
        if !self.dynamic.on && self.cycle.enabled && !range.is_empty() && self.tape.live.is_none() {
            self.cycle.recall(Some(range));
            self.take_loop();
        }
    }
    /// The Timeline selection by hand or by its fields. Linked, that is the Edit selection on
    /// the tracks that it has, or on all.
    pub(super) fn select_time(&mut self, range: Range<u64>) {
        if self.split.is_some() {
            return self.set_time(range, false);
        }
        let Some(doc) = &self.doc else { return };
        let all = 0..=doc.tracks.len().saturating_sub(1);
        let tracks = self.span.as_ref().map(tools::Span::tracks);
        let one = self.selection.map(|s| s.0).or(self.paste_target);
        let tracks = tracks.or(one.map(|t| t..=t)).unwrap_or(all);
        self.picked();
        if let Err(e) = self.mark(tools::Span::over(tracks, &range)) {
            self.status = format!("Error · {e}");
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
        if self.split.is_none() || self.doc.is_none() {
            return;
        }
        let range = ends.of(self.rolled(), self.meant());
        let tracks = match self.area() {
            Ok(area) => area.span().tracks(),
            Err(_) => match (&self.span, self.paste_target) {
                (Some(span), _) => span.tracks(),
                (_, one) => one.unwrap_or(0)..=one.unwrap_or(0),
            },
        };
        self.picked();
        if let Err(e) = self.mark(tools::Span::over(tracks, &range)) {
            self.status = format!("Error · {e}");
        }
    }
    /// Plays the Timeline selection, or from the cursor without one.
    pub(super) fn play_timeline(&mut self) {
        let from = self.timeline_range().map_or(self.cursor, |r| r.start);
        self.play_from(from, None);
    }
    /// Plays the Edit selection, or from the insertion, and leaves the Timeline selection as
    /// it is.
    pub(super) fn play_edit(&mut self) {
        let range = self.meant();
        let alone = Some(range.clone()).filter(|r| !r.is_empty());
        self.play_from(range.start, Some(alone.unwrap_or(range.start..self.end)));
    }
    fn play_from(&mut self, from: u64, alone: Option<Range<u64>>) {
        if self.tape.live.is_some() {
            self.status = format!("Error · {}", live::BUSY);
            return;
        }
        if self.playback.is_some() || self.aside {
            self.action(Action::Stop);
        }
        let rest = self.cursor;
        let done = match alone {
            Some(range) if self.split.is_some() => {
                self.set_out_from(from);
                self.alone = Some(range);
                let done = self.play_or_stop(false, false);
                self.began = self.began.map(|_| rest);
                done
            }
            _ => {
                self.set_out_from(from);
                if self.dynamic.on {
                    self.dynamic.at = from;
                }
                self.run(Action::Play)
            }
        };
        if self.playback.is_none() {
            (self.alone, self.cursor) = (None, rest);
        }
        if let Err(e) = done {
            self.status = format!("Error · {e}");
        }
    }
    /// The session ends there now.
    pub(super) fn clamp_split(&mut self, end: u64) {
        if let Some(split) = &mut self.split {
            split.range = split.range.start.min(end)..split.range.end.min(end);
            split.edit = split.edit.min(end);
        }
    }
    /// One of the fields of the Timeline selection in the transport, which shows this.
    pub(super) fn time_field(&mut self, ui: &mut egui::Ui, n: usize, place: Rect) {
        let shown = self.time_shown(n);
        let name = format!("Timeline selection {}", FIELDS[n]);
        let id = ui.id().with(&name);
        let font = egui::FontId::proportional(11.);
        let Some(mut typed) = self.timing.take_if(|t| (t.n, t.at) == (n, ui.id())) else {
            let press = ui.interact(place, id, egui::Sense::click());
            press.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &name));
            let at = place.right_center() - vec2(2., 0.);
            let right = egui::Align2::RIGHT_CENTER;
            ui.painter().text(at, right, &shown, font, skin::NUMBER);
            if press.clicked() && self.doc.is_some() && self.tape.live.is_none() {
                self.timing = Some(Typed {
                    n,
                    at: ui.id(),
                    units: self.units,
                    was: shown.clone(),
                    text: shown,
                    fresh: true,
                });
            }
            press.on_hover_text("Click to type");
            return;
        };
        let edit = egui::TextEdit::singleline(&mut typed.text)
            .id(id.with("typed"))
            .frame(false)
            .margin(egui::Margin::ZERO)
            .horizontal_align(egui::Align::RIGHT)
            .font(font)
            .text_color(skin::NUMBER);
        let edit = ui.put(place, edit);
        if std::mem::take(&mut typed.fresh) {
            edit.request_focus();
            event_typing::select_all(ui.ctx(), edit.id, &typed.text);
        }
        // As the guide has it, a slash goes on to the next field.
        let slash = typed.text.contains('/');
        if !slash && !edit.lost_focus() {
            self.timing = Some(typed);
            return;
        }
        let escaped = ui.input(|i| i.key_pressed(egui::Key::Escape));
        ui.input_mut(|i| {
            i.events
                .retain(|e| !matches!(e, egui::Event::Key { .. } | egui::Event::Text(_)));
        });
        if escaped {
            return;
        }
        let text = typed.text.replace('/', "");
        if text != typed.was {
            self.type_time(n, typed.units, &text);
        }
        if slash {
            let next = (n + 1) % FIELDS.len();
            let shown = self.time_shown(next);
            self.timing = Some(Typed {
                n: next,
                was: shown.clone(),
                text: shown,
                fresh: true,
                ..typed
            });
        }
    }
    /// What a field of the Timeline selection shows.
    pub(super) fn time_shown(&self, n: usize) -> String {
        let empty = blank();
        let bars = rulers::Bars::new(self.doc.as_ref().unwrap_or(&empty), &self.score);
        let range = self.rolled();
        match n {
            0 => rulers::show(self.units, range.start, &bars),
            1 => rulers::show(self.units, range.end, &bars),
            _ => rulers::show_length(self.units, range.start, range.end, &bars),
        }
    }
    fn type_time(&mut self, n: usize, units: rulers::Units, text: &str) {
        let Some(doc) = &self.doc else { return };
        let bars = rulers::Bars::new(doc, &self.score);
        let range = self.rolled();
        let found = match n {
            2 => edit_dialogs::read_length(units, text, range.start, true, &bars)
                .and_then(|l| range.start.checked_add(l)),
            _ => rulers::read(units, text.trim(), &bars),
        };
        let range = match (found, n) {
            (Some(at), 0) => at..range.end.max(at),
            (Some(at), _) => range.start.min(at)..at,
            (None, _) => {
                self.status = format!("Error · {text} is no time");
                return;
            }
        };
        self.select_time(range);
    }
}
