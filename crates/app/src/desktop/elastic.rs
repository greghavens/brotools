//! The Warp view of Elastic Audio tracks: what the mouse does to warp markers, and
//! the work on the new files beside the window.
use super::*;
use brotools_engine::{
    Clips, Committed, Elastic, MediaPool, NewFile, Reserved, Warp, WarpEdit, WarpMoves, Watch,
};
use std::collections::{BTreeMap, BTreeSet};

pub(super) const NAME: &str = "Elastic Audio";
/// The same for clips that sound that way already.
pub(super) const FILES: &str = "Elastic Audio Files";
/// Pixels beside a line that count as on it.
const NEAR: f32 = 5.;

/// Where a sound begins, by the sessions' tracks, and the state that it is for.
type Events = (Option<Sight>, BTreeMap<usize, Vec<u64>>);
/// The edits of the session, and the tracks that show them.
type Sight = (u64, BTreeSet<usize>);
/// A line that is being dragged: its clip, from where, and to where.
type Drag = ((usize, usize), u64, u64, bool);
/// What it comes to, for a clip.
pub(super) type Edit = ((usize, usize), WarpEdit);
/// What to quantize, as it was selected when that was asked for.
struct Asked {
    how: midi_ops::Quantizing,
    clips: Clips,
    /// Where, if clips can be meant at all.
    range: Result<std::ops::Range<u64>>,
    notes: Option<brotools_engine::Notes>,
    /// The state of the session, and how often sounds can still be looked for.
    edits: u64,
    left: u8,
}
/// A recording, and how it is stretched.
type Voice = (PathBuf, Option<brotools_engine::Stretched>);
/// Clips that are made while they play until their files are written.
fn voices(doc: &Session) -> BTreeMap<(usize, usize), Voice> {
    let own = doc.to_render().into_iter().map(|(t, c)| {
        let clip = &doc.tracks[t].clips[c];
        ((t, c), (clip.media.clone(), clip.stretched()))
    });
    own.collect()
}
/// Reads and searches recordings beside the window. Without anyone to wait for it, it ends.
struct Search {
    path: PathBuf,
    gone: Arc<std::sync::atomic::AtomicBool>,
    work: Option<thread::JoinHandle<std::result::Result<MediaPool, String>>>,
    /// The change of tempo that waits for it, and the state of the session that it is for.
    edit: Option<(Session, u64)>,
}
impl Drop for Search {
    fn drop(&mut self) {
        self.gone.store(true, Relaxed);
    }
}
/// An edit is not refused, but follows once recordings have been searched.
#[derive(Debug)]
pub(super) struct Later;
impl std::fmt::Display for Later {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("the tempo changes once the recordings have been searched for sounds")
    }
}
impl std::error::Error for Later {}
#[derive(Default)]
pub(super) struct Warps {
    /// The tracks that show their warp markers.
    shown: BTreeSet<u64>,
    analysis: BTreeSet<u64>,
    events: Events,
    drag: Option<Drag>,
    /// Sounds to quantize once they are found.
    waits: Option<Asked>,
    /// Recordings that are read and searched before the tempo can change.
    search: Option<Search>,
    /// The state of the session that was last looked at for that.
    looked: Option<u64>,
    /// The change of tempo that is laid now has all that it needs.
    pub searched: bool,
    /// What the clips sound like that went along with the tempo and wait for their files,
    /// wherever in the history of this session they are.
    due: BTreeSet<Voice>,
    /// The state of the session that was last looked at for those.
    sought: Option<u64>,
    /// What the render under way has to say beside what it does.
    pub said: Option<String>,
    /// The Trim tool stretches clips.
    pub tce: bool,
    /// Audition the proposed trim point while dragging.
    pub scrub_trim: bool,
}
/// Those of a clip that can be seen, on the timeline.
fn marks(clip: &brotools_engine::Clip) -> Vec<u64> {
    let all = clip.props.warp.iter().flat_map(|w| w.handles());
    let inside = all.filter(|m| (clip.offset..=clip.offset + clip.frames).contains(&m.at));
    inside.map(|m| m.at - clip.offset + clip.start).collect()
}
impl Warps {
    pub fn analysing(&self, doc: &Session, track: usize) -> bool {
        self.shows(doc, track)
            && doc.tracks[track]
                .props
                .mark
                .id()
                .is_some_and(|id| self.analysis.contains(&id))
    }
    pub fn shows(&self, doc: &Session, track: usize) -> bool {
        let props = &doc.tracks[track].props;
        let id = props.mark.id();
        props.elastic.is_some() && id.is_some_and(|id| self.shown.contains(&id))
    }
    /// Clips that have just gone along with the tempo. What plays goes on with them, and
    /// those that belong into files are written next.
    pub fn follow(&mut self, old: &Session, new: &Session, carry: &mut bool) {
        let bent = |(a, b): (&brotools_engine::Track, &brotools_engine::Track)| {
            b.props.real_time && a.clips != b.clips
        };
        let mut all = old.tracks.iter().zip(&new.tracks);
        *carry |= (old.song != new.song
            || old.manual_tempo() != new.manual_tempo()
            || old.grouping.tempo_links != new.grouping.tempo_links)
            && all.any(bent);
        if !old.says_tempo(new) {
            let known = voices(old).into_values().collect::<BTreeSet<_>>();
            let new = voices(new).into_values().filter(|v| !known.contains(v));
            self.due.extend(new);
            self.sought = None;
        }
    }
    /// Another session has other clips.
    pub fn forget(&mut self) {
        (self.search, self.waits, self.looked) = (None, None, None);
        self.due.clear();
    }
    pub fn let_go(&mut self) {
        self.drag = None;
    }
    /// The mouse on a track. In this view the hand has hold of the lines and not of the
    /// clips. Returns whether it was meant, and what it did.
    pub fn touch(
        &mut self,
        doc: &Session,
        track: usize,
        clip: impl Fn(egui::Pos2) -> Option<usize>,
        hand: &detective::Hand,
        pencil: bool,
    ) -> (bool, Option<Edit>) {
        if !self.shows(doc, track) {
            return (false, None);
        }
        let touch = hand.touch;
        if let Some((own, from, _, only)) = self.drag.filter(|d| d.0.0 == track) {
            let Some(clip) = doc.tracks[track].clips.get(own.1) else {
                self.drag = None;
                return (true, None);
            };
            let mut ends = marks(clip);
            ends.extend([clip.start, clip.start + clip.frames]);
            let least = ends.iter().filter(|m| **m < from).max();
            let most = ends.iter().filter(|m| **m > from).min();
            if let (Some(least), Some(most), Some(at)) = (least, most, touch.interact_pointer_pos())
                && least + 1 < *most
            {
                let to = (hand.frame)(at.x).clamp(least + 1, most - 1);
                self.drag = Some((own, from, to, only));
            }
            if touch.drag_stopped() {
                let done = self.drag.take().filter(|d| d.1 != d.2);
                let edit = if only {
                    WarpEdit::Relocate
                } else {
                    WarpEdit::Move
                };
                return (true, done.map(|d| (d.0, edit(d.1, d.2))));
            }
            return (true, None);
        }
        let at = match touch.drag_started() {
            true => touch.ctx.input(|i| i.pointer.press_origin()),
            false => touch.interact_pointer_pos().or(touch.hover_pos()),
        };
        let Some(at) = at.filter(|at| (hand.grabs)(*at)) else {
            return (false, None);
        };
        let Some(c) = clip(at) else {
            return (false, None);
        };
        let own = &doc.tracks[track].clips[c];
        let near = |all: &mut dyn Iterator<Item = u64>| {
            let all = all.map(|m| (((hand.x)(m) - at.x).abs(), m));
            let best = all
                .filter(|m| m.0 <= NEAR)
                .min_by(|a, b| a.0.total_cmp(&b.0));
            best.map(|b| b.1)
        };
        if self.analysing(doc, track) {
            let keys = zooming::clicked_with(&touch.ctx);
            if !touch.clicked() {
                return (true, None);
            }
            if keys.alt {
                let events = own.props.events.range(own.offset..own.offset + own.frames);
                let mut events = events.map(|&n| (n - own.offset) + own.start);
                return (
                    true,
                    near(&mut events).map(|n| ((track, c), WarpEdit::Event(n, false))),
                );
            }
            let add = pencil || touch.double_clicked() || start::exact(keys, start::START);
            let frame = (hand.frame)(at.x);
            let valid = (own.start..own.start + own.frames).contains(&frame);
            return (
                true,
                (add && valid).then_some(((track, c), WarpEdit::Event(frame, true))),
            );
        }
        let mark = near(&mut marks(own).into_iter());
        let inside = |at: &u64| own.start < *at && *at < own.start + own.frames;
        let events = self.events.1.get(&track).into_iter().flatten().copied();
        let event = near(&mut events.filter(inside));
        if touch.drag_started() {
            // An end of the clip holds still.
            let only = start::exact(start::pressed_with(&touch.ctx), start::START);
            let from = if only { mark } else { mark.or(event) };
            self.drag = from
                .filter(inside)
                .map(|from| ((track, c), from, from, only));
            return (true, None);
        }
        let held = zooming::clicked_with(&touch.ctx);
        let (alt, start) = (held.alt, start::exact(held, start::START));
        let edit = match mark {
            Some(mark) if touch.clicked() && alt && inside(&mark) => Some(WarpEdit::Remove(mark)),
            None if touch.double_clicked() || touch.clicked() && start && (hand.grabs)(at) => {
                let to = event.unwrap_or((hand.frame)(at.x));
                inside(&to).then_some(WarpEdit::Add(to))
            }
            _ => None,
        };
        (true, edit.map(|edit| ((track, c), edit)))
    }
    /// Where sounds begin. These lines stand behind the names of the clips.
    pub fn show_events(
        &self,
        p: &egui::Painter,
        doc: &Session,
        track: usize,
        lane: Rect,
        x: impl Fn(u64) -> f32,
    ) {
        if !self.shows(doc, track) {
            return;
        }
        let events = self.events.1.get(&track).into_iter().flatten();
        for at in events
            .map(|at| x(*at))
            .filter(|x| lane.x_range().contains(*x))
        {
            p.vline(at, lane.y_range(), Stroke::new(1_f32, C::from_gray(150)));
        }
    }
    pub fn show(
        &self,
        p: &egui::Painter,
        doc: &Session,
        track: usize,
        lane: Rect,
        x: impl Fn(u64) -> f32,
    ) {
        if !self.shows(doc, track) || self.analysing(doc, track) {
            return;
        }
        let line = |at: u64, ink: C| {
            let at = x(at);
            if lane.x_range().contains(at) {
                p.vline(at, lane.y_range(), Stroke::new(2_f32, ink));
                let foot = pos2(at, lane.bottom() - 7.);
                let points = vec![foot, foot + vec2(-5., 7.), foot + vec2(5., 7.)];
                p.add(egui::Shape::convex_polygon(points, ink, Stroke::NONE));
            }
        };
        let held = self.drag.filter(|d| d.0.0 == track);
        for (c, clip) in doc.tracks[track].clips.iter().enumerate() {
            for mark in marks(clip) {
                if held.is_none_or(|h| h.0.1 != c || h.1 != mark) {
                    line(mark, ACCENT);
                }
            }
        }
        if let Some((_, _, to, _)) = held {
            line(to, C::WHITE);
        }
    }
}

/// What the Elastic Properties window shows, and what it opened with.
pub(super) struct Properties {
    clips: Vec<(usize, usize)>,
    /// Hundredths of a semitone, and the length in percent of what was recorded. Those
    /// of the first clip, and nothing else until they are changed.
    was: (i32, f64),
    now: (i32, f64),
    /// Optional target, relative to the original recording.
    formants: Option<i32>,
    envelope_changed: bool,
    /// The length was edited.
    long: bool,
    /// The pitch follows the length.
    tape: bool,
}
impl Properties {
    pub fn show(&mut self, ui: &mut egui::Ui) {
        let grid = egui::Grid::new("elastic properties").num_columns(2);
        grid.spacing([10., 6.]).show(ui, |ui| {
            let (mut whole, mut cents) = (self.now.0 / 100, self.now.0 % 100);
            for (name, value, most, unit) in [
                ("Pitch Shift", &mut whole, 24, " semitones"),
                ("", &mut cents, 99, " cents"),
            ] {
                let label = ui.label(name);
                let edit = egui::DragValue::new(value).range(-most..=most).suffix(unit);
                let edit = ui.add_enabled(!self.tape, edit);
                edit.labelled_by(label.id)
                    .on_disabled_hover_text("With Varispeed the pitch follows the length");
                ui.end_row();
            }
            let most = brotools_engine::MOST_CENTS;
            self.now.0 = (whole * 100 + cents).clamp(-most, most);
            let mut hold = self.formants.is_some();
            let check = egui::Checkbox::new(&mut hold, "Preserve Formants");
            if ui.add_enabled(!self.tape, check).changed() {
                self.formants = hold.then_some(0);
                self.envelope_changed = true;
            }
            let mut shift = f64::from(self.formants.unwrap_or_default()) / 100.;
            let control = egui::DragValue::new(&mut shift)
                .range(-24.0..=24.0)
                .speed(0.01)
                .max_decimals(2)
                .suffix(" semitones");
            if ui
                .add_enabled(hold && !self.tape, control)
                .on_hover_text(
                    "Zero keeps the original vocal resonances. Offset them independently of pitch.",
                )
                .changed()
            {
                self.formants = Some((shift * 100.).round() as i32);
                self.envelope_changed = true;
            }
            ui.end_row();
            let label = ui.label("TCE Factor");
            let edit = egui::DragValue::new(&mut self.now.1).range(12.5..=800.);
            // One that is there already can be further than what is offered.
            let edit = edit.clamp_existing_to_range(false);
            let edit = edit.speed(0.1).max_decimals(2).suffix(" %");
            self.long |= ui.add(edit).labelled_by(label.id).changed();
            ui.end_row();
        });
    }
}
/// The outline of a clip with an end that is dragged.
pub(super) fn stretched(
    clip: &brotools_engine::Clip,
    place: (usize, usize),
    zone: tools::Zone,
    to: u64,
) -> Vec<((usize, usize), brotools_engine::Clip)> {
    let (mut new, end) = (clip.clone(), clip.start + clip.frames);
    match zone {
        tools::Zone::TrimStart => {
            new.start = to.min(end - 1);
            new.frames = end - new.start;
        }
        _ => new.frames = to.max(clip.start + 1) - clip.start,
    }
    vec![(place, new)]
}
impl Studio {
    /// Whether the Trim tool stretches clips now.
    pub(super) fn stretches(&self) -> bool {
        self.warps.tce && self.tool == tools::Tool::Trim
    }
    pub(super) fn view_warps(&mut self, i: usize, on: bool) {
        self.marker_view(i, on, false);
    }
    pub(super) fn marker_view(&mut self, i: usize, on: bool, analysis: bool) {
        self.warps.let_go();
        let Some(doc) = &self.doc else { return };
        for t in doc.linked([i]) {
            if let Some(id) = doc.tracks[t].props.mark.id() {
                if on && analysis {
                    self.warps.analysis.insert(id);
                } else {
                    self.warps.analysis.remove(&id);
                }
                match on {
                    true => self.warps.shown.insert(id),
                    false => self.warps.shown.remove(&id),
                };
            }
        }
    }
    /// Looks for where sounds begin on the tracks that show it.
    pub(super) fn follow_warps(&mut self, ctx: &egui::Context) {
        if self.warps.waits.is_some() {
            if !self.is_searching()
                && let Some(asked) = self.warps.waits.take()
            {
                if asked.edits != self.edits {
                    self.status = "Not quantized, as the session has changed".into();
                } else if let Err(e) = self.quantize_sounds(asked) {
                    self.status = format!("Error · {e}");
                }
            }
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        self.follow_search(ctx);
        if !self.freezer.busy()
            && !self.warps.due.is_empty()
            && self.warps.sought.replace(self.edits) != Some(self.edits)
            && let Err(e) = self.render_bent()
        {
            self.status = format!("Error · {e}");
        }
        let Some(doc) = &self.doc else { return };
        let rows = (0..doc.tracks.len()).filter(|&t| self.warps.shows(doc, t));
        let sight = (self.edits, rows.collect::<BTreeSet<_>>());
        if self.warps.events.0.as_ref() == Some(&sight) {
            return;
        }
        // Those of another state would stand in wrong places.
        self.warps.events = Default::default();
        let rows = &sight.1;
        let drawn = |t: &usize| self.peaks.get(*t).map(Vec::len);
        let ready = |t: &usize| drawn(t).is_some_and(|n| n >= doc.tracks[*t].clips.len());
        if rows.is_empty() || !rows.iter().all(ready) {
            return;
        }
        match self.hits(rows) {
            Ok(hits) => {
                let own = |(t, own): (&usize, &Vec<Vec<tabbing::Known>>)| {
                    let all = doc.tracks[*t].transients(own);
                    (*t, all.into_iter().map(|e| e.at).collect())
                };
                self.warps.events = (Some(sight), hits.iter().map(own).collect());
            }
            Err(missing) => {
                if let Err(e) = self.look_through(missing) {
                    self.status = format!("Error · {e}");
                }
                ctx.request_repaint_after(Duration::from_millis(50));
            }
        }
    }
    pub(super) fn warp(&mut self, edits: Vec<Edit>) -> Result<()> {
        let tracks = edits.iter().map(|e| e.0.0).collect();
        let now = edits
            .iter()
            .all(|(_, e)| matches!(e, WarpEdit::Relocate(..) | WarpEdit::Event(..)))
            || self.stretch_live(&tracks);
        self.stretch_by(now, move |doc, path, pool, reserved, watch| {
            doc.warp_clips(path, pool, &edits, reserved, watch)
        })
    }
    /// Stretches the Edit selection until it is as long as the Timeline selection.
    pub(super) fn fit_to_timeline(&mut self) {
        if let Err(e) = self.try_fit() {
            self.status = format!("Error · {e}");
        }
    }
    fn try_fit(&mut self) -> Result<()> {
        self.settle_use();
        if self.in_lane() {
            return Err(lane_edit::CLIPS.into());
        }
        let to = self.timeline_range().filter(|_| self.split.is_some());
        let to = to.ok_or("unlink the selections and select a range in a ruler first")?;
        let area = self.work()?;
        let (tracks, range, frames) = (area.tracks.clone(), area.range.clone(), to.end - to.start);
        let last = range.start.checked_add(frames);
        let last = last.ok_or("the selection would leave the session")?;
        let span = tools::Span::over(area.span().tracks(), &(range.start..last));
        self.stretch_by(false, move |doc, path, pool, reserved, watch| {
            doc.fit_range(path, pool, (&tracks, range, frames), reserved, watch)
        })?;
        self.select_after(span);
        Ok(())
    }
    fn search_for(
        &self,
        doc: &Session,
        mut pool: MediaPool,
        edit: Option<(Session, u64)>,
    ) -> Result<Search> {
        let gone = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (doc, path, stop) = (doc.clone(), self.path.clone(), gone.clone());
        let look = move || {
            let done = doc.prepare_stretch(&path, &mut pool, &stop);
            done.map(|()| pool).map_err(|e| e.to_string())
        };
        let work = thread::Builder::new().name("stretch".into()).spawn(look)?;
        Ok(Search {
            path: self.path.clone(),
            gone,
            work: Some(work),
            edit,
        })
    }
    /// A change of tempo waits until the recordings of its clips have been searched.
    pub(super) fn lay_later(&mut self, next: Session, pool: MediaPool) -> Result<Later> {
        let edit = Some((next.clone(), self.edits));
        self.warps.search = Some(self.search_for(&next, pool, edit)?);
        Ok(Later)
    }
    /// Searches what a change of tempo will need ahead of it, and lays one that waits on
    /// the very session that it was made for.
    fn follow_search(&mut self, ctx: &egui::Context) {
        if let Some(search) = &self.warps.search {
            let mut stop = false;
            if search.edit.is_some() {
                stop = ctx.input(|i| i.key_pressed(egui::Key::Escape));
                egui::Modal::new("tempo waits".into()).show(ctx, |ui| {
                    ui.set_width(320.);
                    ui.heading(NAME);
                    ui.label("Looking for where sounds begin…");
                    stop |= ui.button("Cancel").clicked();
                });
            }
            if stop {
                self.warps.search = None;
                self.status = "The tempo stays as it was".into();
                return;
            }
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        let over = |s: &mut Search| s.work.as_ref().is_none_or(|w| w.is_finished());
        if let Some(mut search) = self.warps.search.take_if(over) {
            let failed = |_| Err("the search for sounds failed".into());
            let work = search.work.take().map(|w| w.join().unwrap_or_else(failed));
            match (work, search.edit.take()) {
                (Some(Ok(pool)), edit) if search.path == self.path => {
                    self.pool.learn(pool);
                    if let Some((next, edits)) = edit
                        && let Err(e) = self.lay(next, edits)
                    {
                        self.status = format!("Error · {e}");
                    }
                }
                (Some(Err(e)), Some(_)) => self.status = format!("Error · {e}"),
                _ => {}
            }
        } else if self.warps.search.is_none()
            && self.warps.looked != Some(self.edits)
            && let Some(doc) = &self.doc
        {
            self.warps.looked = Some(self.edits);
            if !doc.stretch_ready(&self.path, &self.pool) {
                self.warps.search = self.search_for(doc, self.pool.clone(), None).ok();
            }
        }
    }
    fn lay(&mut self, next: Session, edits: u64) -> Result<()> {
        let before = self.doc.clone().filter(|_| edits == self.edits);
        let before = before.ok_or("the session has changed, so the tempo stays as it was")?;
        self.warps.searched = true;
        let done = self.refresh(next, self.path.clone(), self.pool.clone());
        self.warps.searched = false;
        done?;
        self.history.record(before);
        self.status = "The tempo has changed".into();
        Ok(())
    }
    /// Writes the files of clips that went along with the tempo. Until then they are made
    /// while they play.
    fn render_bent(&mut self) -> Result<()> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let mut clips = voices(doc);
        // Each is tried once. After that only the user asks for it, or another tempo.
        clips.retain(|_, voice| self.warps.due.contains(voice));
        if clips.is_empty() {
            return Ok(());
        }
        let (clips, tried): (Vec<_>, Vec<_>) = clips.into_iter().unzip();
        self.render(FILES, move |doc, path, pool, reserved, watch| {
            Ok(Committed {
                files: doc.process_clips(path, pool, &clips, reserved, watch)?,
                ..Default::default()
            })
        })?;
        for voice in &tried {
            self.warps.due.remove(voice);
        }
        Ok(())
    }
    /// All of these tracks stretch in real time.
    fn stretch_live(&self, tracks: &BTreeSet<usize>) -> bool {
        let live = |t: &usize| {
            let track = self.doc.as_ref().and_then(|d| d.tracks.get(*t));
            track.is_some_and(|t| t.props.real_time)
        };
        tracks.iter().all(live)
    }
    /// Changes what is stretched. What writes files is done beside the window. `now`,
    /// where nothing is written, what plays goes on with the change.
    fn stretch_by(
        &mut self,
        now: bool,
        work: impl FnOnce(
            &mut Session,
            &std::path::Path,
            &mut MediaPool,
            &Reserved,
            &Watch,
        ) -> Result<Vec<NewFile>>
        + Send
        + 'static,
    ) -> Result<()> {
        if !now {
            self.warps.said = None;
            return self.render(NAME, move |doc, path, pool, reserved, watch| {
                let files = work(doc, path, pool, reserved, watch)?;
                Ok(Committed {
                    files,
                    ..Default::default()
                })
            });
        }
        self.may_render()?;
        self.warps.said = None;
        let before = self.doc.clone().ok_or("open a session")?;
        let (mut next, mut pool) = (before.clone(), self.pool.clone());
        let reserved = self.history.reserved(&self.path, &before);
        work(
            &mut next,
            &self.path,
            &mut pool,
            &reserved,
            &Watch::default(),
        )?;
        self.editing.carry = true;
        let done = self.rendered(before, next, pool, (BTreeSet::new(), "Warped"));
        self.editing.carry = false;
        done
    }
    /// Moves the sounds and warp markers within the selected clips to a grid or a
    /// groove, and the selected notes with them where there are any.
    pub(super) fn quantize_events(&mut self, how: midi_ops::Quantizing) -> Result<()> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let notes = how.notes().then(|| self.picked_notes().ok()).flatten();
        let mut clips = Clips::new();
        let range = self.work().map(|area| {
            let (from, to) = (area.range.start, area.range.end);
            clips = match self.ranged() {
                false => area.clips,
                // Also those that are only in part within it.
                true => doc
                    .linked(area.tracks)
                    .into_iter()
                    .flat_map(|t| {
                        let all = doc.tracks[t].clips.iter().enumerate();
                        let all = all.filter(|(_, c)| c.start < to && from < c.start + c.frames);
                        all.map(move |(c, _)| (t, c))
                    })
                    .collect(),
            };
            from..to
        });
        self.quantize_sounds(Asked {
            how,
            clips,
            range,
            notes,
            edits: self.edits,
            left: 3,
        })
    }
    fn quantize_sounds(&mut self, mut asked: Asked) -> Result<()> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let (mut moves, mut stay) = (WarpMoves::new(), 0);
        if let Ok(range) = &asked.range {
            let elastic = |t: &usize| doc.tracks[*t].props.elastic.is_some();
            let rows = doc.linked(asked.clips.iter().map(|c| c.0)).into_iter();
            let hits = match self.hits(&rows.filter(elastic).collect()) {
                Ok(hits) => hits,
                Err(missing) => {
                    let left = asked.left.checked_sub(1);
                    asked.left = left.ok_or("the search for transients failed")?;
                    self.look_through(missing)?;
                    self.warps.waits = Some(asked);
                    self.status = "Looking for where sounds begin…".into();
                    return Ok(());
                }
            };
            let (area, how) = ((&asked.clips, range), &asked.how);
            let found = match &how.groove {
                Some((groove, feel)) => doc.groove_events(area, &hits, groove, feel),
                None => doc.quantize_events(area, &hits, &how.to, how.seed),
            };
            match found {
                Ok(found) => (moves, stay) = found,
                Err(e) if asked.notes.is_none() => return Err(e),
                Err(_) => {}
            }
        }
        let Asked {
            how, range, notes, ..
        } = asked;
        if notes.is_none() {
            range?;
        }
        let count = moves.values().map(Vec::len).sum::<usize>();
        let stays = match stay {
            0 => String::new(),
            n => format!(" · {n} stay, as they cannot be stretched that far"),
        };
        if moves.is_empty() && notes.is_none() {
            self.status = format!("No sound here has a line of the grid to go to{stays}");
            return Ok(());
        }
        let now = self.stretch_live(&moves.keys().map(|m| m.0).collect());
        self.stretch_by(now, move |doc, path, pool, reserved, watch| {
            let files = doc.move_warps(path, pool, &moves, reserved, watch)?;
            if let Some(notes) = notes {
                midi_ops::Change::Quantize(how).apply(doc, &notes)?;
            }
            Ok(files)
        })?;
        if !now && stay > 0 {
            self.warps.said = Some(stays);
        } else if now {
            let sounds = if count == 1 { "sound" } else { "sounds" };
            self.status = format!("Quantized {count} {sounds}{stays}");
        }
        Ok(())
    }
    /// The selected clips, one for both sides of a pair.
    fn elastic_clips(&self) -> Result<Vec<(usize, usize)>> {
        if self.in_lane() {
            return Err(lane_edit::CLIPS.into());
        }
        let area = self.area()?;
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let ahead = |t: usize| {
            let mut sides = doc.linked([t]).into_iter().filter(|s| *s < t);
            sides.any(|s| area.clips.iter().any(|c| c.0 == s))
        };
        let own = area.clips.iter().filter(|c| !ahead(c.0));
        Ok(own.copied().collect())
    }
    /// Asks for the pitch and the length of the selected clips.
    pub(super) fn ask_elastic(&mut self) {
        let list = || -> Result<Properties> {
            let clips = self.elastic_clips()?;
            let doc = self.doc.as_ref().ok_or("open a session")?;
            let (t, c) = *clips.first().ok_or("select audio clips first")?;
            let clip = &doc.tracks[t].clips[c];
            let long = clip.frames as f64 / clip.recorded().max(1.) * 100.;
            let was = (clip.cents(), long);
            let tape =
                |c: &(usize, usize)| doc.tracks[c.0].props.elastic == Some(Elastic::Varispeed);
            let tape = clips.iter().any(tape);
            Ok(Properties {
                clips,
                was,
                now: was,
                formants: clip.formants(),
                envelope_changed: false,
                long: false,
                tape,
            })
        };
        match list() {
            Ok(own) => self.editing.dialog = Some(edit_dialogs::Dialog::Elastic(own)),
            Err(e) => self.status = format!("Error · {e}"),
        }
    }
    /// Shifts the pitch of the selected clips by so many semitones.
    pub(super) fn transpose_clips(&mut self, by: i16) -> Result<()> {
        let clips = self.elastic_clips()?;
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let edit = |own: (usize, usize)| {
            let clip = &doc.tracks[own.0].clips[own.1];
            let cents = clip.cents().checked_add(i32::from(by) * 100)?;
            Some((own, WarpEdit::Tune(cents, clip.frames)))
        };
        let edits = clips.into_iter().map(edit).collect::<Option<Vec<_>>>();
        let edits = edits.ok_or("this pitch is out of all bounds")?;
        match edits.is_empty() || by == 0 {
            true => Err("select notes or audio clips first".into()),
            false => self.warp(edits),
        }
    }
    pub(super) fn set_properties(&mut self, own: &Properties) {
        let Some(doc) = &self.doc else { return };
        let mut edits = Vec::new();
        for &(t, c) in &own.clips {
            let Some(clip) = doc.tracks.get(t).and_then(|t| t.clips.get(c)) else {
                continue;
            };
            let cents = match own.now.0 == own.was.0 {
                true => clip.cents(),
                false => own.now.0,
            };
            let frames = match own.long {
                false => clip.frames,
                true => (clip.recorded() * own.now.1 / 100.).round().max(1.) as u64,
            };
            let formants = if own.envelope_changed {
                own.formants
            } else {
                clip.formants()
            };
            let formants = formants.filter(|&target| cents != 0 || target != 0);
            if (cents, frames, formants) != (clip.cents(), clip.frames, clip.formants()) {
                edits.push(((t, c), WarpEdit::Envelope(cents, frames, formants)));
            }
        }
        if edits.is_empty() {
            self.status = "Nothing to change".into();
        } else if let Err(e) = self.warp(edits) {
            self.status = format!("Error · {e}");
        }
    }
    /// Another kind of Elastic Audio for a track, or none.
    pub(super) fn choose_elastic(&mut self, i: usize, how: Option<Elastic>) -> Result<()> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let warped = doc.elastic_clips(i);
        let live = |w: &Warp| w.live.is_some();
        let lives = warped.iter().any(|(t, c)| {
            let warp = &doc.tracks[*t].clips[*c].props.warp;
            warp.as_deref().is_some_and(live)
        });
        let tracks = BTreeSet::from([i]);
        self.warps.events.0 = None;
        if let Some(how) = how.filter(|_| !warped.is_empty()) {
            let edits = warped.into_iter().map(|c| (c, WarpEdit::How(how)));
            let edits = edits.collect::<Vec<_>>();
            let now = self.stretch_live(&tracks);
            return self.stretch_by(now, move |doc, path, pool, reserved, watch| {
                doc.set_elastic(&tracks, Some(how))?;
                doc.warp_clips(path, pool, &edits, reserved, watch)
            });
        }
        if lives {
            // What is heard now has to be somewhere first.
            return self.stretch_by(false, move |doc, path, pool, reserved, watch| {
                doc.stretch_live(&tracks, false)?;
                let files = doc.process_clips(path, pool, &warped, reserved, watch)?;
                match doc.set_elastic(&tracks, None) {
                    Ok(()) => Ok(files),
                    Err(e) => Err(brotools_engine::discard(&files, e)),
                }
            });
        }
        let done = if how.is_some() { "on" } else { "off" };
        self.arrange(&format!("{NAME} is {done}"), |doc| {
            doc.set_elastic(&tracks, how)
        })?;
        self.view_warps(i, how.is_some());
        Ok(())
    }
    /// Has a track stretched in real time, or into files.
    pub(super) fn process_elastic(&mut self, i: usize, live: bool) -> Result<()> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let mut warped = doc.elastic_clips(i);
        // Also those that were left when their files were to be written.
        warped.retain(|(t, c)| doc.tracks[*t].clips[*c].stretched().is_some() != live);
        if doc.tracks[i].props.real_time == live && warped.is_empty() {
            return Ok(());
        }
        let tracks = BTreeSet::from([i]);
        let now = live || warped.is_empty();
        self.stretch_by(now, move |doc, path, pool, reserved, watch| {
            doc.stretch_live(&tracks, live)?;
            doc.process_clips(path, pool, &warped, reserved, watch)
        })?;
        if now {
            let how = if live { "in real time" } else { "into files" };
            self.status = format!("{NAME} is processed {how}");
        }
        Ok(())
    }
}
