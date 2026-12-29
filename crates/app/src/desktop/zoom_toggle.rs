//! Zoom Toggle: a second view of the Edit window, and the way back from it.
//! What it does is set on the Editing page of the Preferences.
use super::*;
use brotools_engine::midi::Grid;
use skin::*;
use std::collections::{BTreeMap, BTreeSet};
use zooming::View;

pub(super) const SIZE: egui::Vec2 = vec2(560., 330.);
/// The lowest that a track is when many share the window.
const LEAST: f32 = tracks::HEIGHTS[0].1;

/// How closely the timeline is looked at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Across {
    Selection,
    LastUsed,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum High {
    LastUsed,
    /// One of the usual heights.
    Fixed(&'static str, f32),
    Window,
}
impl High {
    fn all() -> Vec<Self> {
        let usual = tracks::HEIGHTS.iter().skip(3);
        let usual = usual.map(|&(name, high)| Self::Fixed(name, high));
        let first = std::iter::once(Self::LastUsed);
        first.chain(usual).chain([Self::Window]).collect()
    }
    fn name(self) -> &'static str {
        match self {
            Self::LastUsed => "Last Used",
            Self::Fixed(name, _) => name,
            Self::Window => "Fit To Window",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Choices {
    pub across: Across,
    pub high: High,
    /// The selection becomes an insertion point.
    pub collapse: bool,
    pub own_grid: bool,
    pub follow: bool,
}
impl Default for Choices {
    /// What the guide advises for audio.
    fn default() -> Self {
        Self {
            across: Across::Selection,
            high: High::Window,
            collapse: false,
            own_grid: true,
            follow: true,
        }
    }
}

/// The view that was last toggled out of.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Kept {
    visible: f64,
    high: Option<f32>,
    grid: Grid,
}
/// What to go back to.
#[derive(Debug)]
struct Inside {
    view: View,
    grid: Grid,
    /// The tracks that were made higher, with the heights they had.
    rows: BTreeMap<usize, Option<f32>>,
    /// The selection that was taken away, and what took its place.
    span: Option<(tools::Span, u64)>,
}
#[derive(Default)]
pub(super) struct Toggle {
    pub choices: Choices,
    /// The Preferences, as they are being changed.
    pub draft: Option<Choices>,
    kept: Option<Kept>,
    inside: Option<Inside>,
}
impl Toggle {
    pub fn on(&self) -> bool {
        self.inside.is_some()
    }
    /// Another session has its own views. The choices stay.
    pub fn reset(&mut self) {
        (self.kept, self.inside) = (None, None);
    }
    /// The heights of the tracks are gone, and what they were with them.
    pub fn forget_rows(&mut self) {
        if let Some(inside) = &mut self.inside {
            inside.rows.clear();
            inside.span = None;
        }
    }
    /// The tracks to go back to, for when they move to other places.
    pub fn rows(&self) -> BTreeMap<usize, Option<f32>> {
        self.inside
            .as_ref()
            .map(|i| i.rows.clone())
            .unwrap_or_default()
    }
    pub fn set_rows(&mut self, rows: BTreeMap<usize, Option<f32>>) {
        if let Some(inside) = &mut self.inside {
            inside.rows = rows;
        }
    }
}

impl Studio {
    /// The tracks with the selection or the insertion point that are shown.
    fn selected_rows(&self) -> BTreeSet<usize> {
        let Some(doc) = &self.doc else {
            return BTreeSet::new();
        };
        let own = match (&self.span, self.selection) {
            (Some(span), _) => span.tracks(),
            (None, Some((track, _))) => track..=track,
            _ => return BTreeSet::new(),
        };
        own.filter(|&t| t < doc.tracks.len() && board::seen(doc, t))
            .collect()
    }
    fn set_height(&mut self, track: usize, high: Option<f32>) {
        match high {
            Some(high) => self.heights.insert(track, high),
            None => self.heights.remove(&track),
        };
    }
    fn toggled_height(&self, tracks: usize) -> Option<f32> {
        match self.zooming.toggle.choices.high {
            High::LastUsed => self.zooming.toggle.kept.and_then(|k| k.high),
            High::Fixed(_, high) => Some(high),
            High::Window => Some((self.zooming.deep / tracks.max(1) as f32).max(LEAST)),
        }
    }
    /// To the other view, or back from it.
    pub(super) fn toggle_zoom(&mut self) {
        match self.zooming.toggle.on() {
            true => self.toggle_out(true),
            false => self.toggle_in(),
        }
    }
    fn toggle_in(&mut self) {
        let choices = self.zooming.toggle.choices;
        let kept = self.zooming.toggle.kept;
        let range = self.span.as_ref().map(tools::Span::range);
        let range = range.filter(|r| !r.is_empty());
        let range = range.or_else(|| Some(self.area().ok()?.span().range()));
        let rows = self.selected_rows();
        if rows.is_empty() {
            self.status = "Select a range or a clip to zoom to".into();
            return;
        }
        let mut inside = Inside {
            view: self.sight(),
            grid: self.grid,
            rows: BTreeMap::new(),
            span: None,
        };
        match (choices.across, &range, kept) {
            (Across::Selection, Some(range), _) => {
                self.show_from(range.start as f64, (range.end - range.start) as f64);
                self.scrolling.hold();
            }
            (Across::LastUsed, _, Some(kept)) if kept.visible > 0. => {
                let middle = range.as_ref().map_or(self.cursor as f64, |r| {
                    r.start as f64 + (r.end - r.start) as f64 / 2.
                });
                self.show_from(middle - kept.visible / 2., kept.visible);
                self.scrolling.hold();
            }
            _ => {}
        }
        let high = self.toggled_height(rows.len());
        for &track in &rows {
            inside.rows.insert(track, self.heights.get(&track).copied());
            if high.is_some() {
                self.set_height(track, high);
            }
        }
        self.reveal = rows.first().copied();
        if choices.own_grid
            && let Some(kept) = kept
        {
            self.grid = kept.grid;
        }
        if choices.collapse
            && let (Some(span), Some(range)) = (self.span.clone(), range)
        {
            let at = range.start;
            let own = span.tracks();
            self.span = Some(tools::Span::over(own, &(at..at)));
            inside.span = Some((span, at));
        }
        self.zooming.toggle.inside = Some(inside);
    }
    /// Back to the view from before. What was changed since is kept for the
    /// next time, unless it is to be cleared.
    fn toggle_out(&mut self, keep: bool) {
        let now = self.sight();
        let Some(inside) = self.zooming.toggle.inside.take() else {
            return;
        };
        let high = inside.rows.keys().next();
        let high = high.map(|t| self.heights.get(t).copied().unwrap_or(tracks::MEDIUM));
        self.zooming.toggle.kept = keep.then_some(Kept {
            visible: now.visible(),
            high,
            grid: self.grid,
        });
        if self.zooming.toggle.choices.own_grid {
            self.grid = inside.grid;
        }
        for (track, high) in inside.rows {
            self.set_height(track, high);
        }
        self.show_view(inside.view);
        self.reveal = self.selected_rows().first().copied();
        // Only if nothing else has been selected since.
        if let Some((span, at)) = inside.span
            && self.selection.is_none()
            && self
                .span
                .as_ref()
                .is_some_and(|s| s.range() == (at..at) && s.tracks() == span.tracks())
        {
            self.span = Some(span);
        }
    }
    /// Stay in this view and forget the other one.
    pub(super) fn settle_zoom(&mut self) {
        self.zooming.toggle.inside = None;
    }
    /// Another session has its own view and keeps the usual grid.
    pub(super) fn forget_zoom(&mut self) {
        if let Some(inside) = self.zooming.toggle.inside.take()
            && self.zooming.toggle.choices.own_grid
        {
            self.grid = inside.grid;
        }
        self.zooming.reset();
    }
    /// The heights go along when another track is selected.
    pub(super) fn follow_zoom(&mut self) {
        let Toggle {
            choices, inside, ..
        } = &self.zooming.toggle;
        let Some(inside) = inside.as_ref().filter(|_| choices.follow) else {
            return;
        };
        let rows = self.selected_rows();
        let before = inside.rows.keys().copied().collect::<BTreeSet<_>>();
        // Tracks that share the window stay as they are.
        let shared = choices.high == High::Window && (rows.len() > 1 || before.len() > 1);
        // A selection is still being made while the mouse is down.
        if rows.is_empty() || rows == before || shared || self.drag.is_some() {
            return;
        }
        let old = inside.rows.clone();
        let own = old.keys().next();
        let high = own.map(|t| self.heights.get(t).copied().unwrap_or(tracks::MEDIUM));
        let high = high.or_else(|| self.toggled_height(rows.len()));
        for (&track, &high) in old.iter().filter(|r| !rows.contains(r.0)) {
            self.set_height(track, high);
        }
        let mut next = BTreeMap::new();
        for &track in &rows {
            let was = match old.get(&track) {
                Some(was) => *was,
                None => self.heights.get(&track).copied(),
            };
            next.insert(track, was);
            self.set_height(track, high);
        }
        self.zooming.toggle.set_rows(next);
        self.reveal = rows.first().copied();
    }
    pub(super) fn toggle_button(&mut self, ui: &mut egui::Ui, place: Rect) {
        let on = self.zooming.toggle.on();
        let help = "Zoom Toggle · E with Keyboard Focus, Alt-click to clear";
        let press = key(
            ui,
            place,
            Key::new("Zoom Toggle", help).lit(on, toolbar::BLUE),
        );
        icons::mark(ui, place, "zoom-toggle", if on { C::WHITE } else { LABEL });
        if press.clicked() && self.doc.is_some() {
            if zooming::clicked_with(ui.ctx()).alt {
                self.toggle_out(false);
            } else {
                self.look(zooming::Look::Toggle);
            }
        }
    }
    /// The Preferences window. Returns a key meant for the session.
    pub(super) fn preferences_window(&mut self, ctx: &egui::Context) -> Option<Action> {
        let mut draft = self.zooming.toggle.draft?;
        let shell = window::Shell {
            id: egui::Id::new("Preferences"),
            title: "Preferences",
            size: SIZE,
            least: SIZE,
        };
        let mut answer = None;
        let (open, key) = window::show(ctx, &shell, |ui| {
            answer = preferences_face(ui, &mut draft).or(answer);
        });
        if answer == Some(true) {
            self.zooming.toggle.choices = draft;
        }
        self.zooming.toggle.draft = (open && answer.is_none()).then_some(draft);
        key
    }
}

/// Returns true for OK and false for Cancel.
fn preferences_face(ui: &mut egui::Ui, draft: &mut Choices) -> Option<bool> {
    let (all, _) = ui.allocate_exact_size(SIZE, egui::Sense::hover());
    let at = |top: f32, left: f32, h: f32, w: f32| {
        Rect::from_min_size(all.min + vec2(left, top), vec2(w, h))
    };
    ui.painter().rect_filled(all, 0., FACE);
    ui.painter().rect_filled(at(0., 0., 28., SIZE.x), 0., BAR);
    let pages = [
        "Display",
        "Operation",
        "Editing",
        "Mixing",
        "Metering",
        "Processing",
        "MIDI",
    ];
    for (n, name) in pages.into_iter().enumerate() {
        let place = at(5., 8. + n as f32 * 78., 18., 76.);
        let own = name == "Editing";
        let face = Key::new(name, name).lit(own, toolbar::BLUE).enabled(own);
        window::plate(ui, place, face, name);
    }
    let head = at(40., 14., 16., 200.).left_center();
    text(ui, head, Align2::LEFT_CENTER, 11., HEAD, "Zoom Toggle");
    let row = |ui: &mut egui::Ui, n: usize, word: &str, value: &str, on: bool| {
        let top = 64. + n as f32 * 25.;
        let ink = LABEL.gamma_multiply(if on { 1. } else { 0.45 });
        let place = at(top, 14., 18., 130.).right_center();
        let name = format!("{word}:");
        text(ui, place, Align2::RIGHT_CENTER, 10., ink, &name);
        let place = at(top, 152., 18., 150.);
        let press = ui.add_enabled_ui(on, |ui| tracks::field(ui, place, word, value, on));
        let arrow = Rect::from_min_max(pos2(place.right() - 16., place.top()), place.max);
        icons::mark(ui, arrow, "dropdown", ink);
        press.inner
    };
    // There are no notes in the tracks yet, and one view of each track.
    row(ui, 0, "Vertical Zoom", "Last Used", false);
    let name = |a: Across| match a {
        Across::Selection => "Selection",
        Across::LastUsed => "Last Used",
    };
    let press = row(ui, 1, "Horizontal Zoom", name(draft.across), true);
    window::choices(&press, |ui| {
        for a in [Across::Selection, Across::LastUsed] {
            ui.selectable_value(&mut draft.across, a, name(a));
        }
    });
    let press = row(ui, 2, "Track Height", draft.high.name(), true);
    window::choices(&press, |ui| {
        for high in High::all() {
            ui.selectable_value(&mut draft.high, high, high.name());
        }
    });
    row(ui, 3, "Track View", "No Change", false);
    for (n, (on, word)) in [
        (
            &mut draft.collapse,
            "Remove Range Selection After Zooming In",
        ),
        (&mut draft.own_grid, "Separate Grid Settings When Zoomed In"),
        (&mut draft.follow, "Zoom Toggle Follows Edit Selection"),
    ]
    .into_iter()
    .enumerate()
    {
        let place = at(172. + n as f32 * 25., 152., 20., 380.);
        ui.put(place, |ui: &mut egui::Ui| {
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                // The box would have the color of the window.
                let seen = &mut ui.visuals_mut().widgets;
                for state in [&mut seen.inactive, &mut seen.hovered, &mut seen.active] {
                    state.bg_fill = WELL;
                    state.bg_stroke = Stroke::new(1_f32, LABEL.gamma_multiply(0.6));
                }
                ui.checkbox(on, word)
            })
            .inner
        });
    }
    let mut answer = None;
    for (left, word, yes) in [(376., "Cancel", false), (462., "OK", true)] {
        let place = at(SIZE.y - 34., left, 22., 80.);
        if window::plate(ui, place, Key::new(word, word), word).clicked() {
            answer = Some(yes);
        }
    }
    answer
}

#[cfg(test)]
#[path = "zoom_toggle_tests.rs"]
mod tests;
