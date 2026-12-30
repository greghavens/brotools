//! The Tab key: from edit to edit, or with Tab to Transients from one sound to
//! the next. Recordings are searched on a thread of their own, once each.
use super::*;
use brotools_engine::{Recorded, Transient};
use egui::{Key, Modifiers};
use std::{
    collections::{HashMap, VecDeque},
    sync::Weak,
    thread,
};

pub(super) const NAME: &str = "Tab to Transients";
const SEARCH: &str = "Looking for transients…";
/// Held with Tab it goes back.
const BACK: Modifiers = if cfg!(target_os = "macos") {
    Modifiers::ALT
} else {
    Modifiers::COMMAND
};
const TOGGLE: Key = if cfg!(target_os = "macos") {
    Key::Tab
} else {
    Key::T
};
/// Transients of several tracks this close together, in parts of a second, are
/// one. The first of them counts.
const ALIGNED: u64 = 50;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Step {
    pub back: bool,
    /// Moves the end of the selection instead of the cursor.
    pub extend: bool,
}
/// A recording by its place in memory, and which side of it.
type Recording = (usize, Option<usize>);
type Alive = Weak<Vec<[f32; 2]>>;
type Found = Vec<(Recorded, Arc<Vec<Transient>>)>;
/// Where the cursor and the selection were.
#[derive(Clone, PartialEq)]
struct Spot {
    path: PathBuf,
    span: Option<tools::Span>,
    selection: Option<(usize, usize)>,
    track: Option<usize>,
    /// Not while it moves with the playback.
    cursor: Option<u64>,
}
#[derive(Default)]
pub(super) struct Tabbing {
    pub on: bool,
    /// While this keeps the place of a recording, no other can get it.
    known: HashMap<Recording, (Alive, Arc<Vec<Transient>>)>,
    work: Option<thread::JoinHandle<Found>>,
    /// Keys that came before the transients were known.
    waiting: VecDeque<Step>,
    from: Option<Spot>,
}
fn key(of: &Recorded) -> Recording {
    (Arc::as_ptr(of.audio()) as usize, of.side())
}

impl Studio {
    /// Takes Tab out of the input while the cursor is in a track. Otherwise it
    /// goes from control to control, as it does in dialogs. Returns whether it
    /// was struck.
    pub(super) fn tab_keys(&mut self, ctx: &egui::Context) -> bool {
        let toggle = egui::KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::ALT, TOGGLE);
        if self.doc.is_some() && ctx.input_mut(|i| i.consume_shortcut(&toggle)) {
            ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
            self.tab_to_transients(!self.tabbing.on);
            return true;
        }
        let front = |l: &egui::LayerId| l.order == egui::Order::Middle;
        let elsewhere = ctx
            .memory(|m| m.focused().is_some() || m.areas().visible_layer_ids().iter().any(front));
        let edits = self.view == mix::View::Edit;
        if !edits || elsewhere || self.dialog_open() || self.under_cursor().is_err() {
            return false;
        }
        let step = |e: &egui::Event| match e {
            egui::Event::Key {
                key: Key::Tab,
                pressed: true,
                modifiers,
                ..
            } => [false, true]
                .into_iter()
                .flat_map(|back| [false, true].map(|extend| Step { back, extend }))
                .find(|s| {
                    let back = if s.back { BACK } else { Modifiers::NONE };
                    let shift = if s.extend {
                        Modifiers::SHIFT
                    } else {
                        Modifiers::NONE
                    };
                    modifiers.matches_exact(back | shift)
                }),
            _ => None,
        };
        let steps = ctx.input_mut(|i| {
            let steps = i.events.iter().filter_map(step).collect::<Vec<_>>();
            i.events.retain(|e| step(e).is_none());
            steps
        });
        if steps.is_empty() {
            return false;
        }
        ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        for step in steps {
            self.tab(step);
        }
        true
    }
    pub(super) fn tab_to_transients(&mut self, on: bool) {
        self.tabbing.on = on;
        self.forget_tabs();
        self.status = format!("{NAME} {}", if on { "on" } else { "off" });
    }
    pub(super) fn tab(&mut self, step: Step) {
        if self.tabbing.on {
            self.tabbing.waiting.push_back(step);
            self.run_tabs();
        } else if let Err(e) = self.edits().and_then(|at| self.go_to(step, &at)) {
            self.status = format!("Error · {e}");
        }
    }
    fn forget_tabs(&mut self) {
        self.tabbing.waiting.clear();
        self.tabbing.from = None;
        if self.status == SEARCH {
            self.status.clear();
        }
    }
    fn spot(&self) -> Spot {
        Spot {
            path: self.path.clone(),
            span: self.span.clone(),
            selection: self.selection,
            track: self.paste_target,
            cursor: self.stands().then_some(self.cursor),
        }
    }
    /// The cursor stays where it is put, rather than going with the playback.
    fn stands(&self) -> bool {
        self.playback.is_none() || self.paused
    }
    /// Takes the steps that were asked for, once all transients are known.
    fn run_tabs(&mut self) {
        // Whoever puts the cursor elsewhere wants no more of them.
        let here = self.spot();
        if self.tabbing.from.as_ref().is_some_and(|from| *from != here) {
            return self.forget_tabs();
        }
        while let Some(step) = self.tabbing.waiting.front().copied() {
            let done = match self.sounds_begin() {
                Ok(Ok(at)) => self.go_to(step, &at),
                Ok(Err(missing)) => match self.look_through(missing) {
                    Ok(()) => {
                        self.tabbing.from = Some(self.spot());
                        self.status = SEARCH.into();
                        return;
                    }
                    Err(e) => Err(e),
                },
                Err(e) => Err(e),
            };
            if let Err(e) = done {
                self.forget_tabs();
                self.status = format!("Error · {e}");
                return;
            }
            self.tabbing.waiting.pop_front();
        }
        self.forget_tabs();
    }
    pub(super) fn poll_tabs(&mut self, ctx: &egui::Context) {
        let Some(work) = &self.tabbing.work else {
            return;
        };
        if !work.is_finished() {
            ctx.request_repaint_after(Duration::from_millis(16));
            return;
        }
        let Some(Ok(found)) = self.tabbing.work.take().map(thread::JoinHandle::join) else {
            self.forget_tabs();
            self.status = "Error · the search for transients failed".into();
            return;
        };
        let known = &mut self.tabbing.known;
        known.retain(|_, (audio, _)| audio.strong_count() > 0);
        for (of, all) in found {
            known.insert(key(&of), (Arc::downgrade(of.audio()), all));
        }
        self.run_tabs();
    }
    /// Begins to look through these recordings, if nothing is looked through yet.
    fn look_through(&mut self, all: Vec<Recorded>) -> Result<()> {
        if self.tabbing.work.is_none() {
            let rate = self.doc.as_ref().ok_or("open a session")?.sample_rate;
            let look = move || {
                let found = all.into_iter().map(|r| {
                    let at = Arc::new(r.transients(rate));
                    (r, at)
                });
                found.collect()
            };
            let thread = thread::Builder::new().name("transients".into());
            self.tabbing.work = Some(thread.spawn(look)?);
        }
        Ok(())
    }
    /// Starts, ends and sync points of the clips on the tracks of the cursor.
    pub(super) fn edits(&self) -> Result<Vec<u64>> {
        let rows = self.under_cursor()?;
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let clips = rows.iter().flat_map(|&t| &doc.tracks[t].clips);
        let marks = clips.flat_map(|c| [Some(c.start), Some(c.start + c.frames), c.sync_point()]);
        Ok(marks.flatten().collect())
    }
    /// Where a sound, a note or a clip begins or ends on those tracks, or the
    /// recordings that have to be looked through first.
    fn sounds_begin(&self) -> Result<std::result::Result<Vec<u64>, Vec<Recorded>>> {
        let rows = self.under_cursor()?;
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let (mut found, mut missing) = (vec![], vec![]);
        for &t in &rows {
            let sides = self.peaks.get(t).into_iter().flatten().map(|clip| {
                let sides = clip.iter().map(|sound| {
                    let of = sound.source();
                    let known = self.tabbing.known.get(&key(&of));
                    let known = known.map(|(_, all)| all.clone());
                    if known.is_none() && missing.iter().all(|m| key(m) != key(&of)) {
                        missing.push(of);
                    }
                    known.unwrap_or_default()
                });
                sides.map(Known).collect::<Vec<_>>()
            });
            let sides = sides.collect::<Vec<_>>();
            found.extend(doc.tracks[t].transients(&sides).iter().map(|t| t.at));
        }
        if !missing.is_empty() {
            return Ok(Err(missing));
        }
        found.sort_unstable();
        let near = u64::from(doc.sample_rate) / ALIGNED;
        let mut last = None;
        found.retain(|&at| {
            let own = last.is_none_or(|l| at - l > near);
            if own {
                last = Some(at);
            }
            own
        });
        for &t in &rows {
            let clips = doc.tracks[t].clips.iter();
            found.extend(clips.flat_map(|c| [c.start, c.start + c.frames]));
            let notes = self.score.notes.get(t).into_iter().flatten();
            found.extend(notes.flat_map(|n| [n.start, n.stop]));
        }
        Ok(Ok(found))
    }
    /// Go to the nearest of these marks.
    pub(super) fn go_to(&mut self, step: Step, marks: &[u64]) -> Result<()> {
        let next = |from: u64| match step.back {
            true => marks.iter().filter(|&&m| m < from).max().map_or(0, |m| *m),
            false => marks
                .iter()
                .filter(|&&m| m > from)
                .min()
                .map_or(from, |m| *m),
        };
        let point = match &self.span {
            Some(span) if !self.stands() => span.range().start,
            _ => self.cursor,
        };
        if step.extend {
            let span = match (&self.span, self.selection) {
                (Some(span), _) if !span.range().is_empty() => Some(span.clone()),
                (None, Some(_)) => Some(self.area()?.span()),
                _ => None,
            };
            let mut span = match span {
                Some(span) => span,
                None => tools::Span::over(self.tab_tracks()?, &(point..point)),
            };
            let (track, at) = span.head();
            span.extend(track, next(at));
            self.mark(span)?;
        } else {
            let own = self.tab_tracks()?;
            let range = self.span.as_ref().map(tools::Span::range);
            let to = next(match range.filter(|r| !r.is_empty()) {
                Some(range) if !step.back => range.end,
                Some(range) => range.start,
                None => point,
            });
            self.mark(tools::Span::over(own, &(to..to)))?;
        }
        self.picked();
        Ok(())
    }
    fn tab_tracks(&self) -> Result<std::ops::RangeInclusive<usize>> {
        if let Some(span) = &self.span {
            return Ok(span.tracks());
        }
        let one = self.selection.map(|s| s.0).or(self.paste_target);
        let one = one.ok_or("click in an audio track first")?;
        Ok(one..=one)
    }
}
/// What is known of one recording.
struct Known(Arc<Vec<Transient>>);
impl AsRef<[Transient]> for Known {
    fn as_ref(&self) -> &[Transient] {
        &self.0
    }
}

#[cfg(test)]
#[path = "tabbing_tests.rs"]
mod tests;
