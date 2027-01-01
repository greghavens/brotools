//! The Tab key: from edit to edit, or with Tab to Transients from one sound to
//! the next. Recordings are searched on a thread of their own, once each.
use super::*;
use brotools_engine::{Clips, Kind, Recorded, Transient};
use egui::{Key, Modifiers};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    sync::Weak,
    thread,
};

pub(super) const NAME: &str = "Tab to Transients";
pub(super) const SEARCH: &str = "Looking for transients…";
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

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Step {
    pub back: bool,
    /// Moves the end of the selection instead of the cursor.
    pub extend: bool,
}
enum Press {
    Step(Step),
    /// The keys for the button, unless they were only held on.
    Toggle(bool),
    /// Select the next clip or the one before.
    Clip(Step),
}
/// A recording by its place in memory, and which side of it.
type Recording = (usize, Option<usize>);
type Alive = Weak<()>;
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
/// Where a clip or its clip group starts and ends, which group, and which clip otherwise.
type Place = (u64, u64, Option<u32>, (usize, usize));
fn place(clip: &brotools_engine::Clip, at: (usize, usize)) -> Place {
    let (span, group) = (clip.span(), clip.props.groups.first().map(|g| g.id));
    (span.start, span.end, group, group.map_or(at, |_| (0, 0)))
}
#[derive(Default)]
pub(super) struct Tabbing {
    pub on: bool,
    /// While this keeps the place of a recording, no other can get it.
    known: HashMap<Recording, (Alive, Arc<Vec<Transient>>)>,
    work: Option<thread::JoinHandle<std::result::Result<Found, String>>>,
    /// Keys that came before the transients were known, each with whether the
    /// button was on.
    waiting: Vec<(Step, bool)>,
    from: Option<Spot>,
    /// The clip that was selected last from here, by its place.
    last: Option<((Spot, u64), Place)>,
    /// Clips to separate once they are known.
    pub cut: Option<at_transients::Cut>,
}
#[cfg(test)]
impl Tabbing {
    pub fn searched(&self) -> bool {
        self.work.as_ref().is_none_or(|w| w.is_finished())
    }
}
fn key(of: &Recorded) -> Recording {
    (Arc::as_ptr(of.audio()) as usize, of.side())
}

impl Studio {
    /// Takes Tab out of the input while the cursor is in a track. Otherwise it
    /// goes from control to control, as it does in dialogs. The keys for the
    /// button work without a track as well. Returns whether any was struck.
    pub(super) fn tab_keys(&mut self, ctx: &egui::Context) -> bool {
        let front = |l: &egui::LayerId| l.order == egui::Order::Middle;
        let elsewhere = ctx
            .memory(|m| m.focused().is_some() || m.areas().visible_layer_ids().iter().any(front));
        if self.doc.is_none()
            || self.view != mix::View::Edit
            || elsewhere
            || egui::Popup::is_any_open(ctx)
            || self.dialog_open()
        {
            return false;
        }
        let track = self.tab_rows().is_ok();
        let press = |e: &egui::Event| {
            let egui::Event::Key {
                key,
                pressed: true,
                repeat,
                modifiers,
                ..
            } = e
            else {
                return None;
            };
            if *key == TOGGLE && start::exact(*modifiers, Modifiers::COMMAND | Modifiers::ALT) {
                return Some(Press::Toggle(!repeat));
            }
            let both = [false, true];
            let all = both
                .into_iter()
                .flat_map(|back| both.map(|extend| Step { back, extend }));
            let all = all.collect::<Vec<_>>();
            let held = |s: &Step| {
                let back = if s.back { BACK } else { Modifiers::NONE };
                let shift = if s.extend {
                    Modifiers::SHIFT
                } else {
                    Modifiers::NONE
                };
                back | shift
            };
            let with = |more| {
                all.iter()
                    .find(|s| start::exact(*modifiers, held(s) | more))
            };
            let step = with(Modifiers::NONE).map(|s| Press::Step(*s));
            let clip = || with(start::START).map(|s| Press::Clip(*s));
            if *key == Key::Tab {
                return step.or_else(clip).filter(|_| track);
            }
            // The other keys of the list for the same.
            let shift = modifiers.shift;
            let plain = Modifiers {
                shift: false,
                ..*modifiers
            };
            let back = match key {
                Key::L => true,
                Key::Quote => false,
                _ => return None,
            };
            let ours = track && start::exact(plain, Modifiers::COMMAND | start::START);
            ours.then_some(Press::Clip(Step {
                back,
                extend: shift,
            }))
        };
        let all = ctx.input_mut(|i| {
            let all = i.events.iter().filter_map(press).collect::<Vec<_>>();
            i.events.retain(|e| press(e).is_none());
            all
        });
        if all.is_empty() {
            return false;
        }
        ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        // In the order they were struck, and those in a row at once.
        let mut steps = vec![];
        for press in all {
            match press {
                Press::Step(step) => steps.push(step),
                Press::Clip(step) => {
                    self.tab(&std::mem::take(&mut steps));
                    self.tab_to_clip(step);
                }
                Press::Toggle(first) => {
                    self.tab(&std::mem::take(&mut steps));
                    if first {
                        self.tab_to_transients(!self.tabbing.on);
                    }
                }
            }
        }
        self.tab(&steps);
        true
    }
    /// Selects the next clip on the tracks of the cursor, or the one before, or takes it
    /// into the selection as well.
    pub(super) fn tab_to_clip(&mut self, step: Step) {
        if let Err(e) = self.select_beside(step) {
            self.status = format!("Error · {e}");
        }
    }
    /// The clips on these tracks in their order, each clip group once, with a clip of each.
    fn row_of_clips(&self, rows: &BTreeSet<usize>) -> BTreeMap<Place, (usize, usize)> {
        let mut all = BTreeMap::new();
        let Some(doc) = &self.doc else { return all };
        for &t in rows {
            // Both sides of a pair are one.
            let upper = doc.linked([t]).first().copied().unwrap_or(t);
            for (c, clip) in doc.tracks[t].clips.iter().enumerate() {
                all.entry(place(clip, (upper, c))).or_insert((t, c));
            }
        }
        all
    }
    fn select_beside(&mut self, step: Step) -> Result<()> {
        let span = self.chosen_span()?;
        let now = span.range();
        let all = self.row_of_clips(&self.tab_rows()?);
        let doc = self.doc.as_ref().ok_or("open a session")?;
        // The clip that was reached last, or the one that is selected.
        let here = (self.spot(), self.history.revision());
        let last = self.tabbing.last.as_ref().filter(|l| l.0 == here);
        let own = |(t, c): (usize, usize)| {
            let upper = doc.linked([t]).first().copied().unwrap_or(t);
            let clip = doc.tracks.get(upper)?.clips.get(c)?;
            Some(place(clip, (upper, c)))
        };
        let same = || {
            all.keys()
                .copied()
                .find(|p| (p.0, p.1) == (now.start, now.end))
        };
        let from = last
            .map(|l| l.1)
            .or(self.selection.and_then(own))
            .or_else(same);
        // What the tracks of an edit group have alike was selected at once.
        let other = |p: &Place| {
            from.is_none_or(|f| (p.0, p.1) != (f.0, f.1) || p.3.0 == f.3.0 || p.2 != f.2)
        };
        let beside = |p: &Place| match (from, now.is_empty(), step.back) {
            (Some(f), _, false) => *p > f,
            (Some(f), _, true) => *p < f,
            (None, true, false) => p.0 >= now.start,
            (None, true, true) => p.1 <= now.start,
            (None, false, false) => p.0 > now.start && p.1 > now.end,
            (None, false, true) => p.0 < now.start && p.1 < now.end,
        };
        let mut found = all.iter().filter(|(p, _)| other(p) && beside(p));
        let found = match step.back {
            true => found.next_back(),
            false => found.next(),
        };
        let (&to, &(t, c)) = found.ok_or(match step.back {
            true => "there is no clip before this",
            false => "there is no clip after this",
        })?;
        if edits::hidden(doc, &Clips::from([(t, c)]))? {
            return Err(edits::HIDDEN.into());
        }
        if step.extend {
            let range = now.start.min(to.0)..now.end.max(to.1);
            self.mark(tools::Span::over(span.tracks(), &range))?;
        } else {
            self.pick_clip(t, c);
            if self.stands() {
                self.run(Action::Place(to.0))?;
            }
        }
        self.picked();
        self.tabbing.last = Some(((self.spot(), self.history.revision()), to));
        Ok(())
    }
    /// The selection goes on to the song start.
    pub(super) fn extend_to_song_start(&mut self) {
        let song = self.doc.as_ref().and_then(|d| d.song.as_ref());
        let at = song.map_or(0, |s| s.start);
        let lane = self.chosen_lane().map(|l| l.1);
        let done = self.chosen_span().and_then(|mut span| {
            span.extend(span.head().0, at);
            self.mark(span.in_lane(lane))
        });
        match done {
            Ok(()) => self.picked(),
            Err(e) => self.status = format!("Error · {e}"),
        }
    }
    pub(super) fn tab_to_transients(&mut self, on: bool) {
        self.tabbing.on = on;
        self.status = format!("{NAME} {}", if on { "on" } else { "off" });
    }
    pub(super) fn tab(&mut self, steps: &[Step]) {
        if steps.is_empty() {
            return;
        }
        // Whoever put the cursor elsewhere wants no more of the earlier ones,
        // but these begin from here.
        let from = self.tabbing.from.as_ref();
        let same = from.map(|from| *from == self.spot());
        if same == Some(false) {
            self.forget_tabs();
        }
        let on = self.tabbing.on;
        self.tabbing.waiting.extend(steps.iter().map(|s| (*s, on)));
        if self.tabbing.cut.is_some() {
            // Cuts that were asked for before come first.
            self.tabbing.from = Some(self.spot());
            return;
        }
        if same != Some(true) || self.tabbing.work.is_none() {
            self.run_tabs();
        }
    }
    /// Another session takes the place of this one.
    pub(super) fn forget_searches(&mut self) {
        self.tabbing.cut = None;
        self.forget_tabs();
    }
    fn forget_tabs(&mut self) {
        self.tabbing.waiting.clear();
        self.tabbing.from = None;
        if self.status == SEARCH && self.tabbing.cut.is_none() {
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
        let from = self.tabbing.from.as_ref();
        if from.is_some_and(|from| *from != self.spot()) {
            return self.forget_tabs();
        }
        if self.tabbing.waiting.is_empty() {
            return;
        }
        let sounds = match self.tabbing.waiting.iter().any(|(_, on)| *on) {
            true => self.sounds_begin(),
            false => Ok(Ok(vec![])),
        };
        let done = match sounds {
            Ok(Ok(marks)) => {
                let waiting = std::mem::take(&mut self.tabbing.waiting);
                // Those struck with the button on or off in a row at once.
                let mut rows = waiting.chunk_by(|a, b| a.1 == b.1);
                rows.try_for_each(|row| {
                    let steps = row.iter().map(|(step, _)| *step).collect::<Vec<_>>();
                    let marks = match row[0].1 {
                        true => marks.clone(),
                        false => self.edits()?,
                    };
                    self.go_to(&steps, marks)
                })
            }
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
        self.forget_tabs();
        if let Err(e) = done {
            self.status = format!("Error · {e}");
        }
    }
    /// Nothing is under way that goes by the clips or the selection as they are.
    fn at_rest(&self, ctx: &egui::Context) -> bool {
        !self.dialog_open()
            && !egui::Popup::is_any_open(ctx)
            && !ctx.wants_keyboard_input()
            // The timeline takes a drag in the frame that lets go of it.
            && !ctx.input(tools::held)
    }
    /// Carries out what waits for a search, once that has ended and nothing
    /// else is under way.
    pub(super) fn poll_tabs(&mut self, ctx: &egui::Context) {
        if let Some(work) = self.tabbing.work.take_if(|w| w.is_finished()) {
            let failed = |_| Err("the search for transients failed".into());
            let found = match work.join().unwrap_or_else(failed) {
                Ok(found) => found,
                Err(e) => {
                    self.forget_searches();
                    self.status = format!("Error · {e}");
                    return;
                }
            };
            let known = &mut self.tabbing.known;
            known.retain(|_, (audio, _)| audio.strong_count() > 0);
            for (of, all) in found {
                known.insert(key(&of), (Arc::downgrade(of.audio()), all));
            }
        }
        if self.tabbing.work.is_none() && self.at_rest(ctx) {
            // Steps would move the selection that is to be separated. They
            // also wait for the answer when a locked clip is in the way.
            self.run_cut();
            if self.tabbing.cut.is_none() && !self.dialog_open() {
                self.run_tabs();
            }
        }
        let waits = self.tabbing.cut.is_some() || !self.tabbing.waiting.is_empty();
        if self.tabbing.work.is_some() || waits {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
    }
    pub(super) fn is_searching(&self) -> bool {
        self.tabbing.work.is_some()
    }
    /// Begins to look through these recordings, if nothing is looked through yet.
    pub(super) fn look_through(&mut self, all: Vec<Recorded>) -> Result<()> {
        if self.tabbing.work.is_none() {
            let rate = self.doc.as_ref().ok_or("open a session")?.sample_rate;
            let look = move || {
                let found = all.into_iter().map(|r| {
                    let at = r.transients(rate).map_err(|e| e.to_string())?;
                    Ok((r, Arc::new(at)))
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
        let rows = self.tab_rows()?;
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let clips = rows.iter().flat_map(|&t| &doc.tracks[t].clips);
        let marks = clips.flat_map(|c| [Some(c.start), Some(c.start + c.frames), c.sync_point()]);
        Ok(marks.flatten().collect())
    }
    /// Where a sound, a note or a clip begins or ends on those tracks, or the
    /// recordings that have to be looked through first.
    fn sounds_begin(&self) -> Result<std::result::Result<Vec<u64>, Vec<Recorded>>> {
        let rows = self.tab_rows()?;
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let hits = match self.hits(&rows) {
            Ok(hits) => hits,
            Err(missing) => return Ok(Err(missing)),
        };
        let all = hits
            .iter()
            .flat_map(|(&t, own)| doc.tracks[t].transients(own));
        let mut found = all.map(|t| t.at).collect::<Vec<_>>();
        found.sort_unstable();
        brotools_engine::apart(&mut found, doc.sample_rate, |at| *at);
        for &t in &rows {
            let clips = doc.tracks[t].clips.iter();
            found.extend(clips.flat_map(|c| [c.start, c.start + c.frames]));
            let notes = self.score.notes.get(t).into_iter().flatten();
            found.extend(notes.flat_map(|n| [n.start, n.stop]));
        }
        Ok(Ok(found))
    }
    /// The transients of the recordings of each clip on these tracks, or the
    /// recordings that have to be looked through first.
    pub(super) fn hits(&self, rows: &BTreeSet<usize>) -> std::result::Result<Hits, Vec<Recorded>> {
        let (mut found, mut missing) = (Hits::new(), vec![]);
        let mut asked = HashSet::new();
        for &t in rows {
            let sides = self.peaks.get(t).into_iter().flatten().map(|clip| {
                let sides = clip.iter().map(|sound| {
                    let of = sound.source();
                    let known = self.tabbing.known.get(&key(&of));
                    let known = known.map(|(_, all)| all.clone());
                    if known.is_none() && asked.insert(key(&of)) {
                        missing.push(of);
                    }
                    known.unwrap_or_default()
                });
                sides.map(Known).collect::<Vec<_>>()
            });
            found.insert(t, sides.collect());
        }
        match missing.is_empty() {
            true => Ok(found),
            false => Err(missing),
        }
    }
    /// What is selected, or the cursor.
    fn chosen_span(&self) -> Result<tools::Span> {
        Ok(match (&self.span, self.selection) {
            (Some(span), _) if !span.range().is_empty() => span.clone(),
            (None, Some(_)) => self.area()?.span(),
            // While it plays, the cursor is not the insertion point.
            (Some(span), _) if !self.stands() => span.clone(),
            _ => tools::Span::over(self.tab_tracks()?, &(self.cursor..self.cursor)),
        })
    }
    /// Goes from mark to mark, and puts the cursor or the selection where that
    /// ends.
    pub(super) fn go_to(&mut self, steps: &[Step], mut marks: Vec<u64>) -> Result<()> {
        marks.sort_unstable();
        // On the same track it stays in its lane.
        let lane = self.chosen_lane().map(|l| l.1);
        let mut span = self.chosen_span()?;
        for step in steps {
            let (track, head) = span.head();
            let range = span.range();
            let from = match (step.extend, step.back) {
                (true, _) => head,
                (false, true) => range.start,
                (false, false) => range.end,
            };
            let to = if step.back {
                let ahead = marks.partition_point(|m| *m < from);
                ahead.checked_sub(1).map_or(0, |n| marks[n])
            } else {
                let next = marks.partition_point(|m| *m <= from);
                marks.get(next).copied().unwrap_or(from)
            };
            if step.extend {
                span.extend(track, to);
            } else {
                span = tools::Span::over(span.tracks(), &(to..to));
            }
        }
        self.mark(span.in_lane(lane))?;
        self.picked();
        Ok(())
    }
    /// The tracks with audio or notes that the cursor stands on.
    fn tab_rows(&self) -> Result<BTreeSet<usize>> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let own = self.tab_tracks()?.filter(|&i| board::seen(doc, i));
        let own = own.collect::<BTreeSet<_>>();
        let mut rows = board::reach(doc, own.iter().copied());
        let notes = |&i: &usize| {
            let track = doc.tracks.get(i);
            track.is_some_and(|t| t.kind() == Kind::Instrument) && doc.is_shown(i)
        };
        rows.extend(doc.edit_tracks(&own).into_iter().filter(notes));
        match rows.is_empty() {
            true => Err("click in an audio track first".into()),
            false => Ok(rows),
        }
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
/// For each track, its clips and the recordings of each.
pub(super) type Hits = BTreeMap<usize, Vec<Vec<Known>>>;
/// What is known of one recording.
pub(super) struct Known(Arc<Vec<Transient>>);
impl AsRef<[Transient]> for Known {
    fn as_ref(&self) -> &[Transient] {
        &self.0
    }
}

#[cfg(test)]
#[path = "tabbing_tests.rs"]
pub(super) mod tests;
