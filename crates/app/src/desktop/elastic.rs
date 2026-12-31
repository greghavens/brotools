//! The Warp view of Elastic Audio tracks: what the mouse does to warp markers, and
//! the work on the new files beside the window.
use super::*;
use brotools_engine::{Committed, Elastic, WarpEdit};
use std::collections::{BTreeMap, BTreeSet};

pub(super) const NAME: &str = "Elastic Audio";
/// Pixels beside a line that count as on it.
const NEAR: f32 = 5.;

/// Where a sound begins, by the sessions' tracks, and the state that it is for.
type Events = (Option<Sight>, BTreeMap<usize, Vec<u64>>);
/// The edits of the session, and the tracks that show them.
type Sight = (u64, BTreeSet<usize>);
/// A line that is being dragged: its clip, from where, and to where.
type Drag = ((usize, usize), u64, u64);
/// What it comes to, for a clip.
pub(super) type Edit = ((usize, usize), WarpEdit);
#[derive(Default)]
pub(super) struct Warps {
    /// The tracks that show their warp markers.
    shown: BTreeSet<u64>,
    events: Events,
    drag: Option<Drag>,
    /// The Trim tool stretches clips.
    pub tce: bool,
}
/// Those of a clip that can be seen, on the timeline.
fn marks(clip: &brotools_engine::Clip) -> Vec<u64> {
    let all = clip.props.warp.iter().flat_map(|w| &w.marks);
    let inside = all.filter(|m| (clip.offset..=clip.offset + clip.frames).contains(&m.at));
    inside.map(|m| m.at - clip.offset + clip.start).collect()
}
impl Warps {
    pub fn shows(&self, doc: &Session, track: usize) -> bool {
        let props = &doc.tracks[track].props;
        let id = props.mark.id();
        props.elastic.is_some() && id.is_some_and(|id| self.shown.contains(&id))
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
    ) -> (bool, Option<Edit>) {
        if !self.shows(doc, track) {
            return (false, None);
        }
        let touch = hand.touch;
        if let Some((own, from, _)) = self.drag.filter(|d| d.0.0 == track) {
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
                self.drag = Some((own, from, to));
            }
            if touch.drag_stopped() {
                let done = self.drag.take().filter(|d| d.1 != d.2);
                return (true, done.map(|d| (d.0, WarpEdit::Move(d.1, d.2))));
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
        let mark = near(&mut marks(own).into_iter());
        let inside = |at: &u64| own.start < *at && *at < own.start + own.frames;
        let events = self.events.1.get(&track).into_iter().flatten().copied();
        let event = near(&mut events.filter(inside));
        if touch.drag_started() {
            // An end of the clip holds still.
            let from = mark.or(event).filter(inside);
            self.drag = from.map(|from| ((track, c), from, from));
            return (true, None);
        }
        let alt = zooming::clicked_with(&touch.ctx).alt;
        let edit = match mark {
            Some(mark) if touch.clicked() && alt && inside(&mark) => Some(WarpEdit::Remove(mark)),
            None if touch.double_clicked() => {
                let to = event.unwrap_or((hand.frame)(at.x));
                inside(&to).then_some(WarpEdit::Add(to))
            }
            _ => None,
        };
        (true, edit.map(|edit| ((track, c), edit)))
    }
    pub fn show(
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
        if let Some((_, _, to)) = held {
            line(to, C::WHITE);
        }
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
        let Some(doc) = &self.doc else { return };
        for t in doc.linked([i]) {
            if let Some(id) = doc.tracks[t].props.mark.id() {
                match on {
                    true => self.warps.shown.insert(id),
                    false => self.warps.shown.remove(&id),
                };
            }
        }
    }
    /// Looks for where sounds begin on the tracks that show it.
    pub(super) fn follow_warps(&mut self, ctx: &egui::Context) {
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
        self.render(NAME, move |doc, path, pool, reserved, watch| {
            let files = doc.warp_clips(path, pool, &edits, reserved, watch)?;
            Ok(Committed {
                files,
                ..Default::default()
            })
        })
    }
    /// Another kind of Elastic Audio for a track, or none.
    pub(super) fn choose_elastic(&mut self, i: usize, how: Option<Elastic>) -> Result<()> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let clips = doc.tracks[i].clips.iter().enumerate();
        let warped = clips.filter(|(_, c)| c.props.warp.is_some());
        let warped = warped.map(|(c, _)| (i, c)).collect::<Vec<_>>();
        let tracks = BTreeSet::from([i]);
        self.warps.events.0 = None;
        if let Some(how) = how.filter(|_| !warped.is_empty()) {
            let edits = warped.into_iter().map(|c| (c, WarpEdit::How(how)));
            let edits = edits.collect::<Vec<_>>();
            return self.render(NAME, move |doc, path, pool, reserved, watch| {
                doc.set_elastic(&tracks, Some(how))?;
                let files = doc.warp_clips(path, pool, &edits, reserved, watch)?;
                Ok(Committed {
                    files,
                    ..Default::default()
                })
            });
        }
        let done = if how.is_some() { "on" } else { "off" };
        self.arrange(&format!("{NAME} is {done}"), |doc| {
            doc.set_elastic(&tracks, how)
        })?;
        self.view_warps(i, how.is_some());
        Ok(())
    }
}
