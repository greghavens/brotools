//! Editing the points of a curve in its automation lane with the edit tools.
//! While the mouse holds something the lanes show the session as it would be.
//! The session itself changes when it is let go, in one step.
use super::*;
use auto_lanes::{Sight, height, part_at};
use brotools_engine::PointEdit;
use egui::Pos2;
use riding::{Trace, What};
use std::{collections::BTreeSet, ops::Range};
use tools::Tool;

/// Why a command for clips does nothing.
pub(super) const CLIPS: &str =
    "the selection is in an automation lane. Select on the track to edit its clips.";
/// So near to a point or to the line the mouse is on it.
const NEAR: f32 = 6.;
/// Holding the keys for it, a control moves by this much of the way.
const FINE: f32 = 0.1;
/// Mutes are written with their buttons.
pub(super) const MUTES: &str = "Press Mute in touch, latch or write mode to change this automation";
pub(super) const FROZEN: &str = "Unfreeze the track to edit its automation";
pub(super) const TAKEN: &str = "This automation is being written";
const THERE: &str = "There is an automation point here already";
const THERE_TOO: &str = "Another track of the group has a point here already";

/// What the mouse holds in a lane.
#[derive(Clone, Debug)]
pub(super) struct Hand {
    pub track: usize,
    pub lane: u64,
    pub what: What,
    /// Only this track and not its edit group.
    alone: bool,
    from: Pos2,
    kind: Kind,
    /// What it does so far.
    pub edits: Vec<PointEdit>,
    /// Where the control is, for the text beside the mouse.
    pub reads: String,
}
#[derive(Clone, Debug)]
enum Kind {
    /// The point that was here, at this height of the lane.
    Point { frame: u64, part: f32 },
    /// Points in this range. The curve was at this height under the mouse.
    Trim { range: Range<u64>, part: f32 },
}
#[derive(Clone, Debug)]
pub(super) enum Ask {
    Hold(Hand),
    Done(Hand),
    /// Begins a selection in this lane here.
    Select(u64, u64),
    /// From one point to the next one, or to the end of the session.
    Between(u64, u64, Option<u64>),
    /// Puts the insertion point into this lane here.
    Seek(u64, u64),
    /// Looks closer, or from further away, in this lane here.
    Zoom(u64, u64, f32),
    /// A press in this lane that only looks at it.
    Look(u64),
    /// A press in this lane that edits nothing, and why if that has a reason.
    Touch(u64, Option<String>),
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Zone {
    /// This point, by its number.
    Point(usize),
    /// A new point on the line.
    Line,
    Trim,
    Select,
    Zoom,
    Nothing,
}
impl Zone {
    fn cursor(self) -> egui::CursorIcon {
        match self {
            Self::Point(_) => egui::CursorIcon::Grab,
            Self::Line => egui::CursorIcon::PointingHand,
            Self::Trim => egui::CursorIcon::ResizeVertical,
            Self::Select => egui::CursorIcon::Text,
            Self::Zoom => egui::CursorIcon::ZoomIn,
            Self::Nothing => egui::CursorIcon::Default,
        }
    }
}
/// The point under the mouse. It looks at no more of them than fit there.
fn point_at(trace: &Trace, lane: Rect, sight: &Sight, at: Pos2) -> Option<usize> {
    let middle = trace.before((sight.frame)(at.x));
    let far = |n: usize| {
        let (frame, part) = trace.point(n);
        pos2((sight.x)(frame), height(lane, part)).distance(at)
    };
    let all = middle.saturating_sub(32)..trace.before(u64::MAX).min(middle + 32);
    all.map(|n| (n, far(n)))
        .filter(|(_, far)| *far <= NEAR)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(n, _)| n)
}
fn is_on_line(trace: &Trace, lane: Rect, sight: &Sight, at: Pos2) -> bool {
    let frame = (sight.frame)(at.x);
    let y = |frame| height(lane, trace.at(frame));
    let (a, b) = (y((sight.frame)(at.x - 2.)), y((sight.frame)(at.x + 2.)));
    // Also on the upright line of a jump.
    let (low, high) = (a.min(b).min(y(frame)), a.max(b).max(y(frame)));
    (low - NEAR..=high + NEAR).contains(&at.y)
}
fn zone(
    tool: Tool,
    trace: &Trace,
    lane: Rect,
    sight: &Sight,
    at: Pos2,
    held: egui::Modifiers,
) -> Zone {
    let point = || point_at(trace, lane, sight, at).map(Zone::Point);
    let line = || is_on_line(trace, lane, sight, at).then_some(Zone::Line);
    match tool {
        Tool::Zoom => Zone::Zoom,
        Tool::Scrub => Zone::Nothing,
        Tool::Select => Zone::Select,
        Tool::Trim => Zone::Trim,
        Tool::Grab | Tool::Pencil => point().or_else(line).unwrap_or(Zone::Nothing),
        Tool::Smart => point()
            .or_else(|| held.command.then(line).flatten())
            .unwrap_or(match at.y < lane.top() + lane.height() / 4. {
                true => Zone::Trim,
                false => Zone::Select,
            }),
    }
}
impl Hand {
    fn new(sight: &Sight, own: (usize, u64, What), from: Pos2, kind: Kind) -> Self {
        let (track, lane, what) = own;
        Self {
            track,
            lane,
            what,
            alone: false,
            from,
            kind,
            edits: Vec::new(),
            reads: sight
                .riding
                .reads(sight.doc, track, what, (sight.frame)(from.x))
                .unwrap_or_default(),
        }
    }
    /// The mouse is here now.
    fn follow(&mut self, sight: &Sight, lane: Rect, at: Pos2, held: egui::Modifiers, smart: bool) {
        self.alone = start::is_held(held) && !held.command;
        let fine = held.command && held.shift;
        let by = part_at(lane, at.y) - part_at(lane, self.from.y);
        let by = if fine { by * FINE } else { by };
        let is_new = matches!(self.edits.first(), Some(PointEdit::Add { .. }));
        self.edits.truncate(usize::from(is_new));
        match &self.kind {
            &Kind::Point { frame, part } => {
                let upright = fine || smart && held.shift;
                // A hand that only goes up or down does not leave its place.
                let to = match upright || (at.x - self.from.x).abs() < 3. {
                    true => frame,
                    false => {
                        let x = (sight.x)(frame) + at.x - self.from.x;
                        (sight.snap)((sight.frame)(x), held)
                    }
                };
                // What is not moved keeps its value to the last digit.
                let level = match by == 0. {
                    true => None,
                    false => Some(self.what.value_at((part + by).clamp(0., 1.))),
                };
                if level.is_none() && to == frame {
                    return;
                }
                let old = sight.riding.value(sight.doc, self.track, self.what, frame);
                let Some(at) = level.or(old) else { return };
                self.reads = self.what.reads(&sight.doc.tracks[self.track], at);
                let from = frame;
                self.edits.push(PointEdit::Move { from, to, at });
            }
            Kind::Trim { range, part } => {
                let was = self.what.value_at(*part);
                let now = self.what.value_at((part + by).clamp(0., 1.));
                if was == now {
                    return;
                }
                let is_level = self.what.is_level();
                let by = if is_level { now / was } else { now - was };
                self.reads = match is_level {
                    true if now <= 0. => "-∞ dB".into(),
                    true => format!("{:+.1} dB", 20. * by.log10()),
                    false => self.what.reads(&sight.doc.tracks[self.track], now),
                };
                self.edits.push(PointEdit::Trim {
                    range: range.clone(),
                    by,
                    anchors: !held.alt,
                });
            }
        }
    }
    /// The range that it trims.
    pub fn trims(&self) -> Option<&Range<u64>> {
        match &self.kind {
            Kind::Trim { range, .. } => Some(range),
            Kind::Point { .. } => None,
        }
    }
    /// The tracks that go along, and how many of the group stay as they are.
    fn others(&self, doc: &Session) -> (BTreeSet<usize>, usize) {
        others(doc, self.track, self.what, self.alone)
    }
    /// A new point that is given a value would move one that another track of
    /// the group has at the same place.
    fn meets(&self, doc: &Session) -> bool {
        let Some(&PointEdit::Add { frame, .. }) = self.edits.first() else {
            return false;
        };
        let mut others = self.others(doc).0.into_iter();
        if self.what.is_spot() {
            let lead = &doc.tracks[self.track];
            return others.any(|i| {
                let own = self.what.on(lead, &doc.tracks[i]);
                own.is_some_and(|what| what.has_plug_point(&doc.tracks[i], frame))
            });
        }
        let Some(knob) = self.what.knob() else {
            return false;
        };
        others.any(|i| doc.has_point(i, knob, frame))
    }
    /// The session with what it does so far, and how many tracks of the group
    /// had no part in it.
    pub fn applied(&self, doc: &Session) -> Result<(Session, usize)> {
        if self.edits.len() > 1 && self.meets(doc) {
            return Err(THERE_TOO.into());
        }
        let mut next = doc.clone();
        let (others, frozen) = self.others(doc);
        let mut apart = 0;
        if self.what.is_spot() {
            for edit in &self.edits {
                apart = self.what.edit_plugs(&mut next, self.track, &others, edit)?;
            }
            return Ok((next, apart + frozen));
        }
        let knob = self.what.knob().ok_or(MUTES)?;
        for edit in &self.edits {
            apart = next.edit_points(self.track, &others, knob, edit)?;
        }
        Ok((next, apart + frozen))
    }
}
/// The tracks whose curve is edited with this one. The others of the group stay
/// as they are, for they are frozen or have no such lane, and are counted.
pub(super) fn others(
    doc: &Session,
    track: usize,
    what: What,
    alone: bool,
) -> (BTreeSet<usize>, usize) {
    let all = doc.point_followers(track, what.attribute(), alone);
    let (count, lead) = (all.len(), &doc.tracks[track]);
    let free = |&i: &usize| {
        let track = &doc.tracks[i];
        let own = what.on(lead, track);
        track.frozen.is_none() && own.is_some_and(|what| what.has_lane(track))
    };
    let free = all.into_iter().filter(free).collect::<BTreeSet<_>>();
    let left = count - free.len();
    (free, left)
}
/// Tells of tracks that had no part in an edit of their group.
pub(super) fn apart(count: usize) -> String {
    match count {
        0 => String::new(),
        1 => " · 1 track of the group stays as it was".into(),
        n => format!(" · {n} tracks of the group stay as they were"),
    }
}
/// What the mouse does in the part of a lane that shows the curve.
pub(super) fn show(
    ui: &egui::Ui,
    lane: Rect,
    sight: &Sight,
    own: (usize, u64, What),
    trace: &Trace,
    marked: Option<&Range<u64>>,
    hand: Option<&Hand>,
) -> Option<Ask> {
    let (i, id, what) = own;
    // The lower edge belongs to the height of the lane.
    let sense = egui::Sense::click_and_drag();
    let touch = ui.interact(lane, ui.id().with(("curve", i, id)), sense);
    let smart = sight.tool == Tool::Smart;
    let held = ui.input(window::mouse_keys);
    if let Some(hand) = hand.filter(|h| (h.track, h.lane) == (i, id)) {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        return pulled(ui, lane, sight, hand.clone());
    }
    let find = |at, held| zone(sight.tool, trace, lane, sight, at, held);
    if let Some(at) = touch.hover_pos() {
        ui.ctx().set_cursor_icon(find(at, held).cursor());
    }
    let clicked = touch.clicked();
    let up = ui.input(zooming::released);
    let at = match clicked {
        true => up.map(|u| u.0).or_else(|| touch.interact_pointer_pos())?,
        // Any button drags, and only the first one edits.
        false if touch.drag_started_by(egui::PointerButton::Primary) => {
            ui.input(|i| i.pointer.press_origin())?
        }
        false => return None,
    };
    // A quick drag can begin and end in one frame.
    let held = up.map_or(held, |u| u.1);
    let frame = (sight.frame)(at.x);
    let zone = find(at, held);
    match zone {
        Zone::Zoom if clicked => {
            return Some(Ask::Zoom(id, frame, if held.alt { 0.5 } else { 2. }));
        }
        Zone::Zoom => return Some(Ask::Look(id)),
        Zone::Nothing => return Some(Ask::Touch(id, None)),
        Zone::Select if touch.double_clicked() => {
            return Some(match between(sight, i, trace, frame) {
                Some((from, to)) => Ask::Between(id, from, to),
                None => Ask::Seek(id, (sight.snap)(frame, held)),
            });
        }
        Zone::Select if clicked => return Some(Ask::Seek(id, (sight.snap)(frame, held))),
        Zone::Select => return Some(Ask::Select(id, (sight.snap)(frame, held))),
        Zone::Trim if clicked => return Some(Ask::Touch(id, None)),
        _ => {}
    }
    let say = |why: &str| Some(Ask::Touch(id, Some(why.into())));
    if let Some(why) = refusal(sight, i, what) {
        return say(why);
    }
    let start = |kind| Hand::new(sight, own, at, kind);
    let hold = |hand| pulled(ui, lane, sight, hand);
    match zone {
        Zone::Point(n) => {
            let (frame, part) = trace.point(n);
            let mut hand = start(Kind::Point { frame, part });
            hand.alone = start::is_held(held) && !held.command;
            match clicked {
                true if held.alt && !held.shift && !held.command => {
                    hand.edits = vec![PointEdit::Remove { frame }];
                    Some(Ask::Done(hand))
                }
                true => Some(Ask::Touch(id, None)),
                false => hold(hand),
            }
        }
        Zone::Line => {
            // The keys for the value of the next or the last point.
            let n = trace.before(frame);
            let beside = match (smart, held.alt, held.shift, held.command) {
                (false, true, true, false) => Some(n),
                (false, true, false, true) => Some(n.wrapping_sub(1)),
                (_, true, ..) => return Some(Ask::Touch(id, None)),
                _ => None,
            };
            let last = trace.before(u64::MAX);
            let beside = beside.filter(|&n| n < last).map(|n| trace.point(n).0);
            let value = |f| sight.riding.value(sight.doc, i, what, f);
            let level = beside.and_then(value);
            // The grid can be where a point is that the mouse is not near to.
            let frame = (sight.snap)(frame, held);
            let knob = what.knob();
            let plug = what.has_plug_point(&sight.doc.tracks[i], frame);
            if plug || knob.is_some_and(|knob| sight.doc.has_point(i, knob, frame)) {
                return say(THERE);
            }
            let part = beside.map_or_else(|| trace.at(frame), |f| trace.at(f));
            let mut hand = start(Kind::Point { frame, part });
            hand.alone = start::is_held(held) && !held.command;
            // From where the grid took it, it goes where the mouse goes.
            hand.from.x = (sight.x)(frame);
            hand.edits = vec![PointEdit::Add { frame, at: level }];
            if (!clicked || level.is_some()) && hand.meets(sight.doc) {
                return say(THERE_TOO);
            }
            match clicked {
                true => Some(Ask::Done(hand)),
                false => hold(hand),
            }
        }
        Zone::Trim => {
            // What is selected, or the clip under the mouse.
            let chosen = marked.filter(|r| r.contains(&frame)).cloned();
            let clips = sight.doc.tracks[i].clips.iter().map(|c| c.span());
            let clip = || clips.rev().find(|s| s.contains(&frame));
            let Some(range) = chosen.or_else(clip) else {
                return say("Select a range to trim its automation");
            };
            let part = trace.at(frame);
            if what.is_level() && what.value_at(part) <= 0. {
                return say("The automation is all the way down here");
            }
            hold(start(Kind::Trim { range, part }))
        }
        _ => None,
    }
}
/// The mouse with what it holds. Where the left button comes up, and with which
/// keys, is what counts, and not what follows in the same frame. The toolkit
/// ends a drag when any button comes up, so it is not asked.
fn pulled(ui: &egui::Ui, lane: Rect, sight: &Sight, mut hand: Hand) -> Option<Ask> {
    let smart = sight.tool == Tool::Smart;
    let (up, down, at, held) = ui.input(|i| {
        let p = &i.pointer;
        let up = zooming::released(i);
        (up, p.primary_down(), p.latest_pos(), i.modifiers)
    });
    if let Some((at, held)) = up {
        hand.follow(sight, lane, at, held, smart);
        return Some(Ask::Done(hand));
    }
    if !down {
        return None;
    }
    if let Some(at) = at {
        hand.follow(sight, lane, at, held, smart);
    }
    Some(Ask::Hold(hand))
}
/// What a double-click selects: from the point before the mouse to the next one,
/// or the clip under it.
fn between(sight: &Sight, i: usize, trace: &Trace, at: u64) -> Option<(u64, Option<u64>)> {
    // A point right at the mouse begins what comes behind it.
    let next = trace.before(at.saturating_add(1));
    let last = trace.before(u64::MAX);
    if sight.by_points && last > 0 {
        let from = next.checked_sub(1).map_or(0, |n| trace.point(n).0);
        return Some((from, (next < last).then(|| trace.point(next).0)));
    }
    let clips = &sight.doc.tracks[i].clips;
    let span = clips[edits::top(clips, at)?].span();
    Some((span.start, Some(span.end)))
}
fn refusal(sight: &Sight, i: usize, what: What) -> Option<&'static str> {
    refused(sight.doc, sight.riding, sight.records, i, what)
}
fn refused(
    doc: &Session,
    riding: &riding::Riding,
    records: bool,
    i: usize,
    what: What,
) -> Option<&'static str> {
    if what.knob().is_none() && !what.is_spot() && !records {
        return Some(MUTES);
    }
    held_by(doc, riding, records, i, what)
}
/// Why nothing can change this curve now.
pub(super) fn held_by(
    doc: &Session,
    riding: &riding::Riding,
    records: bool,
    i: usize,
    what: What,
) -> Option<&'static str> {
    if records {
        return Some(live::BUSY);
    }
    if doc.tracks[i].frozen.is_some() {
        return Some(FROZEN);
    }
    is_taken(doc, riding, i, what).then_some(TAKEN)
}
/// A fader or knob writes this control, here or on a track that goes along.
fn is_taken(doc: &Session, riding: &riding::Riding, i: usize, what: What) -> bool {
    let group = doc.point_followers(i, what.attribute(), false);
    let mut all = group.into_iter().chain([i]);
    all.any(|i| riding.is_written_by_hand(i, what))
}
/// What the mouse holds, beside it.
pub(super) fn tell(ui: &egui::Ui, reads: &str) {
    let Some(at) = ui.input(|i| i.pointer.latest_pos()) else {
        return;
    };
    let p = ui.painter();
    let ink = C::WHITE;
    let text = p.layout_no_wrap(reads.into(), FontId::proportional(11.), ink);
    let place = Rect::from_min_size(at + vec2(12., -20.), text.size() + vec2(8., 4.));
    p.rect_filled(place, 2., C::from_black_alpha(210));
    p.galley(place.min + vec2(4., 2.), text, ink);
}
impl Studio {
    /// The lane in which the selection was made or that was clicked last, while
    /// it is still that one.
    pub(super) fn chosen_lane(&self) -> Option<(usize, u64, What)> {
        let span = self.span.as_ref().filter(|_| self.selection.is_none())?;
        let (track, lane) = (*span.tracks().start(), span.lane()?);
        let what = self.lane_at(self.doc.as_ref()?, track, lane)?;
        Some((track, lane, what))
    }
    /// What this lane shows, if it can be seen: it is open, and its track is
    /// neither hidden nor in a closed folder. No other lane is ever in use.
    pub(super) fn lane_at(&self, doc: &Session, track: usize, lane: u64) -> Option<What> {
        let own = doc.tracks.get(track).filter(|_| board::seen(doc, track))?;
        let what = self.auto_lanes.what(track, lane)?;
        what.is_there(own).then_some(what)
    }
    /// Decides what is in use, after everything that can change it and ahead of
    /// every command: a clip that is picked, or a range or a point, which can be
    /// one in a lane. A lane that cannot be seen is lost.
    pub(super) fn settle_use(&mut self) {
        let in_lane = self.span.as_ref().is_some_and(|s| s.lane().is_some());
        if in_lane && self.selection.is_some() {
            self.span = None;
        } else if in_lane && self.chosen_lane().is_none() {
            self.lose_lane();
        }
        self.auto_lanes.lost = self.lost_lane();
    }
    /// A press in this lane, whatever it does there. The insertion point stays
    /// where the cursor is. If `keeps` is the range that is selected it goes on to
    /// be the selection.
    pub(super) fn work_in_lane(&mut self, i: usize, lane: u64, keeps: Option<&Range<u64>>) {
        if self.chosen_lane().is_some_and(|l| (l.0, l.1) == (i, lane)) {
            return;
        }
        let range = self.span.as_ref().map(tools::Span::range);
        let range = range.filter(|r| keeps == Some(r));
        let range = range.unwrap_or(self.insertion()..self.insertion());
        self.choose_lane(i);
        self.span = Some(tools::Span::over(i..=i, &range).in_lane(Some(lane)));
    }
    /// Whether the selection or the insertion point is in a lane, so that no clip
    /// is meant.
    pub(super) fn in_lane(&self) -> bool {
        let span = self.span.as_ref().filter(|_| self.selection.is_none());
        span.is_some_and(|s| s.lane().is_some())
    }
    /// Whether this would change or copy the clips or notes that are selected.
    /// Every action and command is named, so that a new one has to decide. Those
    /// that `is_for_points` tells of are done with the points instead.
    pub(super) fn is_for_clips(&self, a: &Action) -> bool {
        use edits::{Command, Paint};
        use special::Special;
        let in_editor = || {
            let notes = self.chosen_notes();
            matches!(notes, Some((midi_editor::Source::Window(_), _)))
        };
        match a {
            Action::Edit(_) | Action::Split | Action::Crossfade { .. } => true,
            Action::Delete | Action::ClearRange | Action::SeparateRange => true,
            Action::ToggleClipMute | Action::Copy(_) => true,
            // Automation that was copied without its clips goes to the track.
            Action::Paste => !self.holds_curves(),
            Action::Duplicate | Action::Extend | Action::CompTake(_) => true,
            Action::AudioSuite(_) => true,
            Action::Pick(..) => !in_editor(),
            // These name their clip or track, or are about none.
            Action::Move(..) | Action::Carry(..) | Action::Edge(..) | Action::ScrubTrim(..) => {
                false
            }
            Action::DuplicateTake(_) | Action::ChooseTake(_) => false,
            Action::Open(_) | Action::Import(..) | Action::Save(_) => false,
            Action::RecoveryCopy | Action::Bounce => false,
            Action::Play | Action::Pause | Action::Stop | Action::Home => false,
            Action::Record | Action::Online(_) | Action::Wait | Action::Cancel => false,
            Action::Undo(_) | Action::Recall(_) => false,
            Action::Seek(_) | Action::Place(_) | Action::Select(_) => false,
            Action::Command(command) => match command {
                Command::EditLock | Command::TimeLock | Command::Front(_) => true,
                Command::Mute | Command::Color(Paint::Clips, _) => true,
                Command::Delete | Command::Split | Command::SeparateOnGrid(_) => true,
                Command::Heal | Command::Consolidate | Command::Trim(_) => true,
                Command::Fade(_) | Command::Crossfade | Command::Space(_) | Command::Snap(_) => {
                    true
                }
                Command::Shift(_) | Command::Nudge(..) | Command::NudgeEnd(..) => true,
                Command::Slip(..) => true,
                Command::Repeat(_) | Command::Silence | Command::Strip(..) => true,
                Command::Group | Command::Ungroup { .. } | Command::Regroup => true,
                Command::Loop(..) | Command::Unloop(_) | Command::Rename(_) => true,
                Command::ClearGain | Command::Gain(_) => true,
                // It names its clip.
                Command::GainOf(..) => false,
                Command::Sync | Command::Unsync => true,
                Command::Quantize | Command::ToMain => true,
                Command::SeparateAt(_) | Command::SeparateBeats(..) => true,
                Command::Conform(_) | Command::Smooth(_) => true,
                Command::MarkBeats(..) => false,
                // Of what a MIDI Editor has, only its notes are meant.
                Command::Notes(change) => {
                    !in_editor() || change.both().is_some_and(|(own, sound, _)| sound && !own)
                }
                Command::Special(Special::Merge) => true,
                Command::Special(Special::Markers) => false,
                Command::Special(Special::Paste { .. }) => !self.holds_curves(),
                Command::Special(Special::Clear(_) | Special::Thin | Special::ToCurrent) => false,
                Command::Color(Paint::Tracks, _) | Command::Move(..) => false,
                Command::Clock(..) | Command::Reclock(_) | Command::Depth(_) | Command::Bits(_) => {
                    false
                }
                Command::Interleaved(_) | Command::Container(_) => false,
                Command::Compensate(_) | Command::Delay(..) | Command::Video(_) => false,
                Command::Coding(_) | Command::Saturation(_) | Command::StripSaturation(..) => false,
                Command::Meter(..) | Command::SongStart(..) | Command::Renumber(..) => false,
                Command::InsertTime(..) | Command::CutTime(..) => false,
                Command::InsertFrames(..) | Command::CutFrames(..) => false,
            },
        }
    }
    /// Moves the points that are selected in a lane. Returns whether it was
    /// theirs to move.
    pub(super) fn nudge_points(&mut self, later: bool, by: nudge::Value) -> Result<bool> {
        let Some((track, lane, what)) = self.chosen_lane() else {
            return Ok(false);
        };
        let (Some(doc), Some(span)) = (&self.doc, &self.span) else {
            return Ok(false);
        };
        let range = span.range();
        if range.is_empty() {
            // The insertion point goes, and stays in its lane.
            return Ok(false);
        }
        let records = self.tape.live.is_some();
        if let Some(why) = refused(doc, &self.riding, records, track, what) {
            return Err(why.into());
        }
        let moved = self.nudge_by(doc, range.start, by, later)?;
        let to = |f: u64| {
            f.checked_add_signed(moved)
                .ok_or("the nudge leaves the session")
        };
        let new = to(range.start)?..to(range.end)?;
        if later && new.end > self.end {
            return Err("the nudge leaves the session".into());
        }
        let hand = Hand {
            track,
            lane,
            what,
            alone: false,
            from: Pos2::ZERO,
            kind: Kind::Trim {
                range: range.clone(),
                part: 0.,
            },
            edits: vec![PointEdit::Nudge {
                from: range.start,
                to: range.end,
                by: moved,
            }],
            reads: format!("{} {}", by.name(), if later { "later" } else { "earlier" }),
        };
        self.edit_lane(&hand)?;
        let told = std::mem::take(&mut self.status);
        self.mark(tools::Span::over(track..=track, &new).in_lane(Some(lane)))?;
        self.status = told;
        Ok(true)
    }
    /// A press that looks closer. A range that is marked on this track stays, and
    /// is one of points from then on.
    pub(super) fn look_in_lane(&mut self, i: usize, lane: u64) {
        let own = self.span.as_ref().filter(|s| s.tracks().contains(&i));
        let range = own.map(tools::Span::range).filter(|r| !r.is_empty());
        self.work_in_lane(i, lane, range.as_ref());
    }
    pub(super) fn edit_lane(&mut self, hand: &Hand) -> Result<()> {
        if hand.edits.is_empty() {
            return Ok(());
        }
        self.advance();
        self.commit_pending_mix();
        let before = self.doc.clone().ok_or("open a session")?;
        // A fader can have begun to write it while the mouse was down.
        if is_taken(&before, &self.riding, hand.track, hand.what) {
            return Err(TAKEN.into());
        }
        let (next, apart) = hand.applied(&before)?;
        if !self.put_curves(next)? {
            return Ok(());
        }
        let name = self.doc.as_ref().and_then(|d| d.tracks.get(hand.track));
        let name = name.map_or_else(String::new, |t| hand.what.name(t));
        self.status = match hand.edits[..] {
            [PointEdit::Remove { .. }] => format!("Automation point removed · {name}"),
            _ => format!("Automation · {name} · {}", hand.reads),
        };
        self.status += &self::apart(apart);
        Ok(())
    }
    /// Takes over an edit of points in one step, unless it changes nothing.
    /// Playback goes on, and what is chosen stays.
    pub(super) fn put_curves(&mut self, next: Session) -> Result<bool> {
        let before = self.doc.clone().ok_or("open a session")?;
        if next == before {
            return Ok(false);
        }
        let choice = self.choice();
        self.editing.carry = true;
        let done = self.refresh(next, self.path.clone(), self.pool.clone());
        self.editing.carry = false;
        done?;
        self.choose_back(choice);
        self.history.record(before);
        Ok(true)
    }
}

#[cfg(test)]
#[path = "lane_edit_tests.rs"]
mod tests;
