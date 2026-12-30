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

/// So near to a point or to the line the mouse is on it.
const NEAR: f32 = 6.;
/// Holding the keys for it, a control moves by this much of the way.
const FINE: f32 = 0.1;
pub(super) const TAKEN: &str = "This automation is being written";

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
    /// Begins a selection here.
    Select(u64),
    Seek(u64),
    Zoom(u64, f32),
    Say(&'static str),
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
        // Control on a Mac. The toolkit does not tell of the Windows key.
        self.alone = held.ctrl && !held.command;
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
                        (sight.snap)((sight.frame)(x))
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
                self.reads = self.what.reads(at);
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
                    false => self.what.reads(now),
                };
                self.edits.push(PointEdit::Trim {
                    range: range.clone(),
                    by,
                    anchors: !held.alt,
                });
            }
        }
    }
    /// The session with what it does so far.
    pub fn applied(&self, doc: &Session) -> Result<Session> {
        let mut next = doc.clone();
        let others = match self.alone {
            true => BTreeSet::new(),
            false => next.point_followers(self.track, self.what.attribute()),
        };
        let others = others.into_iter();
        let others = others.filter(|&i| next.tracks[i].frozen.is_none());
        let others = others.collect::<BTreeSet<_>>();
        for edit in &self.edits {
            next.edit_points(self.track, &others, self.what.knob(), edit)?;
        }
        Ok(next)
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
    let held = ui.input(|i| i.modifiers);
    if let Some(hand) = hand.filter(|h| (h.track, h.lane) == (i, id)) {
        let at = touch.interact_pointer_pos()?;
        let mut hand = hand.clone();
        // As a letting go tells, its own keys count and not later ones.
        hand.follow(sight, lane, at, held, smart);
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        return Some(match touch.drag_stopped() {
            true => Ask::Done(hand),
            false => Ask::Hold(hand),
        });
    }
    let find = |at, held| zone(sight.tool, trace, lane, sight, at, held);
    if let Some(at) = touch.hover_pos() {
        ui.ctx().set_cursor_icon(find(at, held).cursor());
    }
    let clicked = touch.clicked();
    let at = match clicked {
        true => touch.interact_pointer_pos()?,
        // Any button drags, and only the first one edits.
        false if touch.drag_started_by(egui::PointerButton::Primary) => {
            ui.input(|i| i.pointer.press_origin())?
        }
        false => return None,
    };
    let held = match clicked {
        true => zooming::clicked_with(ui.ctx()),
        false => held,
    };
    let frame = (sight.frame)(at.x);
    let zone = find(at, held);
    match zone {
        Zone::Zoom if clicked => {
            return Some(Ask::Zoom(frame, if held.alt { 0.5 } else { 2. }));
        }
        Zone::Zoom | Zone::Nothing => return None,
        Zone::Select if clicked => return Some(Ask::Seek((sight.snap)(frame))),
        Zone::Select => return Some(Ask::Select((sight.snap)(frame))),
        Zone::Trim if clicked => return None,
        _ => {}
    }
    if let Some(why) = refusal(sight, i, what) {
        return Some(Ask::Say(why));
    }
    let start = |kind| Hand::new(sight, own, at, kind);
    match zone {
        Zone::Point(n) => {
            let (frame, part) = trace.point(n);
            let mut hand = start(Kind::Point { frame, part });
            hand.alone = held.ctrl && !held.command;
            match clicked {
                true if held.alt && !held.shift && !held.command => {
                    hand.edits = vec![PointEdit::Remove { frame }];
                    Some(Ask::Done(hand))
                }
                true => None,
                false => Some(Ask::Hold(hand)),
            }
        }
        Zone::Line => {
            // The keys for the value of the next or the last point.
            let n = trace.before(frame);
            let beside = match (smart, held.alt, held.shift, held.command) {
                (false, true, true, false) => Some(n),
                (false, true, false, true) => Some(n.wrapping_sub(1)),
                (_, true, ..) => return None,
                _ => None,
            };
            let last = trace.before(u64::MAX);
            let beside = beside.filter(|&n| n < last).map(|n| trace.point(n).0);
            let value = |f| sight.riding.value(sight.doc, i, what, f);
            let level = beside.and_then(value);
            let frame = (sight.snap)(frame);
            let part = beside.map_or_else(|| trace.at(frame), |f| trace.at(f));
            let mut hand = start(Kind::Point { frame, part });
            hand.alone = held.ctrl && !held.command;
            hand.edits = vec![PointEdit::Add { frame, at: level }];
            Some(match clicked {
                true => Ask::Done(hand),
                false => Ask::Hold(hand),
            })
        }
        Zone::Trim => {
            // What is selected, or the clip under the mouse.
            let chosen = marked.filter(|r| r.contains(&frame)).cloned();
            let clips = sight.doc.tracks[i].clips.iter().map(|c| c.span());
            let clip = || clips.rev().find(|s| s.contains(&frame));
            let Some(range) = chosen.or_else(clip) else {
                return Some(Ask::Say("Select a range to trim its automation"));
            };
            let part = trace.at(frame);
            if what.is_level() && what.value_at(part) <= 0. {
                return Some(Ask::Say("The automation is all the way down here"));
            }
            Some(Ask::Hold(start(Kind::Trim { range, part })))
        }
        _ => None,
    }
}
fn refusal(sight: &Sight, i: usize, what: What) -> Option<&'static str> {
    if sight.records {
        return Some(live::BUSY);
    }
    if sight.doc.tracks[i].frozen.is_some() {
        return Some("Unfreeze the track to edit its automation");
    }
    is_taken(sight.doc, sight.riding, i, what).then_some(TAKEN)
}
/// A fader or knob writes this control, here or on a track that goes along.
fn is_taken(doc: &Session, riding: &riding::Riding, i: usize, what: What) -> bool {
    let group = doc.point_followers(i, what.attribute());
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
        let next = hand.applied(&before)?;
        if next == before {
            return Ok(());
        }
        // Playback goes on, and what is chosen stays.
        let choice = (self.selection, self.span.clone(), self.paste_target);
        self.editing.carry = true;
        let done = self.refresh(next, self.path.clone(), self.pool.clone());
        self.editing.carry = false;
        done?;
        (self.selection, self.span, self.paste_target) = choice;
        if let Some(track) = self.selection.map(|s| s.0).or(self.paste_target) {
            self.board.pick(track);
        }
        self.history.record(before);
        let name = self.doc.as_ref().and_then(|d| d.tracks.get(hand.track));
        let name = name.map_or_else(String::new, |t| hand.what.name(t));
        self.status = match hand.edits[..] {
            [PointEdit::Remove { .. }] => format!("Automation point removed · {name}"),
            _ => format!("Automation · {name} · {}", hand.reads),
        };
        Ok(())
    }
}

#[cfg(test)]
#[path = "lane_edit_tests.rs"]
mod tests;
