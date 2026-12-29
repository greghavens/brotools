//! Undo and Redo bring back what was selected around each edit.
use super::*;
use roll::Hand;
use std::{
    collections::{BTreeSet, VecDeque},
    sync::Arc,
};

/// What was selected at one moment.
#[derive(Default)]
struct Choice {
    key: Key,
    edit: Hand,
    windows: Vec<(u64, Hand)>,
}
/// Tells two of them apart without going through every chosen note. A hand
/// counts its turns, and its notes only become fewer without one.
#[derive(Clone, Default, PartialEq)]
struct Key {
    selection: Option<(usize, usize)>,
    span: Option<tools::Span>,
    made: Option<tools::Span>,
    target: Option<usize>,
    /// The insertion point, unless the session plays.
    cursor: Option<u64>,
    edit: (u64, usize),
    windows: Vec<(u64, u64, usize)>,
    /// The MIDI Editor whose notes were chosen last of all.
    last: Option<u64>,
}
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
            made: self.editing.made.clone(),
            target: self.paste_target,
            cursor: still.then_some(self.cursor),
            edit: count(&self.editors.edit),
            windows: windows
                .map(|e| (e.id, e.hand.turn, e.hand.chosen.len()))
                .collect(),
            last: self.last_window(),
        }
    }
    /// Look at the selection, and keep it with the steps made since last time.
    pub(super) fn note_choice(&mut self) {
        let key = self.choice_key();
        let before = self.choices.now.clone();
        if key != before.key {
            let windows = self.editors.open.iter();
            self.choices.now = Arc::new(Choice {
                key,
                edit: self.editors.edit.clone(),
                windows: windows.map(|e| (e.id, e.hand.clone())).collect(),
            });
        }
        let (done, revision) = (self.history.done(), self.history.revision());
        let all = &mut self.choices;
        if revision < all.revision || done == 0 {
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
    /// The history went from one step to another, away from this session.
    pub(super) fn recall_choice(&mut self, from: usize, old: &Session) {
        let done = self.history.done();
        let all = &mut self.choices;
        (all.done, all.revision) = (done, self.history.revision());
        let Some(doc) = self.doc.clone() else {
            return;
        };
        // An edit of levels or names has nothing to do with the selection.
        let events = |t: &brotools_engine::Track| t.midi.as_ref().map(|m| m.events.clone());
        let mut pairs = old.tracks.iter().zip(&doc.tracks);
        let apart = !edits::same_tracks(old, &doc)
            || pairs.any(|(a, b)| a.clips != b.clips || events(a) != events(b));
        let step = if done < from {
            all.steps.get(done).map(|s| &s[0])
        } else {
            done.checked_sub(1)
                .and_then(|i| all.steps.get(i))
                .map(|s| &s[1])
        };
        let Some(to) = (if apart { step } else { Some(&all.now) }).cloned() else {
            return;
        };
        let key = &to.key;
        let tracks = doc.tracks.len();
        let there = |(t, c): &(usize, usize)| {
            let track = doc.tracks.get(*t).filter(|_| board::seen(&doc, *t));
            track.is_some_and(|t| *c < t.clips.len())
        };
        let inside = |s: &tools::Span| *s.tracks().end() < tracks;
        self.selection = key.selection.filter(there);
        self.span = key.span.clone().filter(inside);
        self.editing.made = key.made.clone().filter(inside);
        self.paste_target = key.target.filter(|t| *t < tracks);
        if let Some(first) = self.span.as_ref().map(|s| *s.tracks().start()) {
            self.board.pick(first);
        }
        let still = self.playback.is_none() || self.paused;
        if let Some(cursor) = key.cursor.filter(|_| still) {
            self.cursor = cursor.min(self.end);
        }
        self.settle_point();
        self.editors.edit.again(&to.edit, &doc, |_| true);
        for ed in &mut self.editors.open {
            if let Some((_, hand)) = to.windows.iter().find(|w| w.0 == ed.id) {
                let shown: &BTreeSet<usize> = &ed.shown;
                ed.hand.again(hand, &doc, |t| shown.contains(&t));
            }
        }
        self.recall_window(key.last);
        self.note_choice();
    }
}
#[cfg(test)]
#[path = "choices_tests.rs"]
mod tests;
