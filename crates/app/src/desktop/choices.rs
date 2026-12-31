//! Undo and Redo bring back what was selected around each edit.
use super::*;
use roll::Hand;
use std::collections::{BTreeSet, VecDeque};

/// What was selected at one moment.
#[derive(Default)]
struct Choice {
    key: Key,
    edit: Arc<Hand>,
    windows: Vec<(u64, Arc<Hand>)>,
    /// Lines of the MIDI Event List that are no notes.
    events: Option<Arc<event_list::Picked>>,
}
/// Tells two of them apart without going through every chosen note. A hand
/// counts its turns, and its notes only become fewer without one.
#[derive(Clone, Default, PartialEq)]
struct Key {
    selection: Option<(usize, usize)>,
    span: Option<tools::Span>,
    /// The lane in use was taken away, and nothing was chosen since.
    lost: bool,
    made: Option<tools::Span>,
    target: Option<usize>,
    /// The insertion point, unless the session plays.
    cursor: Option<u64>,
    edit: (u64, usize),
    windows: Vec<(u64, u64, usize)>,
    /// The MIDI Editor notes were chosen in last, and whether nothing was
    /// chosen in the Edit window since.
    recent: Option<(u64, bool)>,
    events: event_list::Turn,
}
pub(super) struct Recalled(Arc<Choice>);
#[derive(Default)]
pub(super) struct Choices {
    now: Arc<Choice>,
    /// Before and after every step of the history.
    steps: VecDeque<[Arc<Choice>; 2]>,
    done: usize,
    revision: u64,
}

impl Studio {
    fn choice_key(&self) -> Key {
        let count = |h: &Hand| (h.turn, h.chosen.len());
        let still = self.playback.is_none() || self.paused;
        let windows = self.editors.open.iter();
        Key {
            selection: self.selection,
            span: self.span.clone(),
            lost: self.lost_lane(),
            made: self.editing.made.clone(),
            target: self.paste_target,
            cursor: still.then_some(self.cursor),
            edit: count(&self.editors.edit),
            windows: windows
                .map(|e| (e.id, e.hand.turn, e.hand.chosen.len()))
                .collect(),
            recent: self.recent_window(),
            events: self.event_list.turn(),
        }
    }
    /// Look at the selection, and keep it with the steps made since last time.
    pub(super) fn note_choice(&mut self) {
        self.editors.leave_mark(self.cursor);
        // A window that is being drawn is not in the list.
        if self.editors.away {
            return;
        }
        self.settle_use();
        let key = self.choice_key();
        let before = self.choices.now.clone();
        if key != before.key {
            // Notes can be many, so each choice of them is kept once.
            let edit = match key.edit == before.key.edit {
                true => before.edit.clone(),
                false => Arc::new(self.editors.edit.at_rest()),
            };
            let kept = |e: &midi_editor::Editor| {
                let old = before.key.windows.iter().position(|w| w.0 == e.id);
                let same =
                    |i: &usize| before.key.windows[*i] == (e.id, e.hand.turn, e.hand.chosen.len());
                let hand = match old.filter(same) {
                    Some(i) => before.windows[i].1.clone(),
                    None => Arc::new(e.hand.at_rest()),
                };
                (e.id, hand)
            };
            let windows = self.editors.open.iter().map(kept).collect();
            let events = match key.events == before.key.events {
                true => before.events.clone(),
                false => self.event_list.picked(),
            };
            self.choices.now = Arc::new(Choice {
                key,
                edit,
                windows,
                events,
            });
        }
        let (done, revision) = (self.history.done(), self.history.revision());
        let all = &mut self.choices;
        if revision < all.revision || revision > all.revision && done == 0 {
            all.steps.clear();
        } else if revision > all.revision {
            all.steps.truncate(all.done);
            for _ in 0..(revision - all.revision).min(done as u64) {
                all.steps.push_back([before.clone(), all.now.clone()]);
            }
            let over = all.steps.len().saturating_sub(done);
            all.steps.drain(..over);
        }
        (all.done, all.revision) = (done, revision);
    }
    /// Forgets the oldest steps beyond the Levels of Undo, with their selections.
    /// That is no edit.
    pub(super) fn limit_undo(&mut self) {
        let most = self.preferences.usual.undo.into();
        let gone = self.history.limit(most);
        if gone > 0 {
            let all = &mut self.choices;
            all.steps.drain(..gone.min(all.steps.len()));
            all.done = all.done.saturating_sub(gone);
            all.revision += 1;
        }
    }
    /// The selection to come back to when the history goes one step on, or back.
    /// An edit of levels or names has nothing to do with it.
    pub(super) fn step_choice(&self, back: bool, old: &Session, new: &Session) -> Option<Recalled> {
        let events = |t: &brotools_engine::Track| t.midi.as_ref().map(|m| m.events.clone());
        let mut pairs = old.tracks.iter().zip(&new.tracks);
        let apart = !edits::same_tracks(old, new)
            || old.minimum_frames != new.minimum_frames
            || pairs.any(|(a, b)| a.clips != b.clips || events(a) != events(b));
        let done = self.history.done();
        let step = done.checked_sub(usize::from(!back));
        let step = step.and_then(|i| self.choices.steps.get(i));
        // One that took the lane in use away has to do with it, whatever it was.
        let step = step.filter(|s| apart || s[0].key.lost != s[1].key.lost);
        step.map(|s| Recalled(s[usize::from(!back)].clone()))
    }
    /// The history went to another step. Without a selection of its own, the
    /// one from before stays.
    pub(super) fn recall_choice(&mut self, to: Option<Recalled>) {
        let all = &mut self.choices;
        (all.done, all.revision) = (self.history.done(), self.history.revision());
        let to = to.map_or_else(|| all.now.clone(), |r| r.0);
        let Some(doc) = self.doc.clone() else {
            return;
        };
        let key = &to.key;
        let tracks = doc.tracks.len();
        let there = |(t, c): &(usize, usize)| {
            let track = doc.tracks.get(*t).filter(|_| board::seen(&doc, *t));
            track.is_some_and(|t| *c < t.clips.len())
        };
        let in_view = |s: &tools::Span| s.within(|t| t < tracks && board::seen(&doc, t));
        self.selection = key.selection.filter(there);
        // Without its lane, a range of points would become one of clips.
        let shown = key.span.as_ref().filter(|s| self.lane_shown(Some(s)));
        self.span = shown.and_then(in_view);
        self.editing.made = key.made.as_ref().and_then(in_view);
        // The track stays in use, as with any other edit.
        self.paste_target = key.target;
        let seen = |t: &usize| *t < tracks && board::seen(&doc, *t);
        self.paste_target = self.paste_target.filter(seen);
        let lane = key.span.as_ref().and_then(tools::Span::lane);
        if key.lost || lane.is_some() && self.span.is_none() {
            self.lose_lane();
        } else {
            self.auto_lanes.lost = false;
        }
        let still = self.playback.is_none() || self.paused;
        if let Some(cursor) = key.cursor.filter(|_| still) {
            self.cursor = cursor.min(self.end);
        }
        self.settle_point();
        let seen = |t| t < tracks && board::seen(&doc, t);
        self.editors.edit.again(&to.edit, &doc, seen);
        let every = self.instruments();
        self.editors.edit.leave_hidden(&every, seen);
        for ed in &mut self.editors.open {
            if let Some((_, hand)) = to.windows.iter().find(|w| w.0 == ed.id) {
                let shown: &BTreeSet<usize> = &ed.shown;
                ed.hand.again(hand, &doc, |t| shown.contains(&t));
            }
        }
        self.recall_window(key.recent);
        self.recall_events(to.events.as_deref());
        self.note_choice();
    }
}
#[cfg(test)]
#[path = "choices_tests.rs"]
mod tests;
