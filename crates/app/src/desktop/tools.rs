//! What the mouse does in the timeline: the edit modes, the edit tools and
//! the rules for each part of a clip. No drawing here.
use super::*;
use brotools_engine::{Clip, FadeShape, Fades};
use egui::Pos2;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Mode {
    /// Deleting closes the gap behind it.
    Shuffle,
    #[default]
    Slip,
    /// Clicking a clip asks for its position.
    Spot,
    Grid,
}
impl Mode {
    pub const ALL: [(Self, &str, &str, egui::Key); 4] = [
        (
            Self::Shuffle,
            "Shuffle",
            "F1 · Deleting closes the gap",
            egui::Key::F1,
        ),
        (Self::Slip, "Slip", "F2 · Move clips freely", egui::Key::F2),
        (
            Self::Spot,
            "Spot",
            "F3 · Click a clip to type its position",
            egui::Key::F3,
        ),
        (Self::Grid, "Grid", "F4 · Snap to the grid", egui::Key::F4),
    ];
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Tool {
    /// Picks the tool by where you point.
    #[default]
    Smart,
    Zoom,
    Trim,
    Select,
    Grab,
    /// Plays what it is dragged over.
    Scrub,
    /// Draws notes. Clips have nothing for it.
    Pencil,
}
impl Tool {
    pub const ALL: [(Self, &str, &str, Option<egui::Key>); 7] = [
        (
            Self::Zoom,
            "Zoom",
            "F5 · Click to zoom in, Alt-click to zoom out",
            Some(egui::Key::F5),
        ),
        (
            Self::Trim,
            "Trim",
            "F6 · Drag the nearer end of a clip",
            Some(egui::Key::F6),
        ),
        (
            Self::Select,
            "Select",
            "F7 · Drag across time and tracks",
            Some(egui::Key::F7),
        ),
        (
            Self::Grab,
            "Grab",
            "F8 · Select and move clips",
            Some(egui::Key::F8),
        ),
        (
            Self::Smart,
            "Smart Tool",
            "F6+F7 · Top half selects, bottom half grabs, ends trim, top corners fade",
            None,
        ),
        (
            Self::Scrub,
            "Scrubber",
            "F9 · Drag to hear a track under the mouse, between two tracks for both",
            Some(egui::Key::F9),
        ),
        (
            Self::Pencil,
            "Pencil",
            "F10 · Draw notes, Alt-click to erase · again or right-click for shapes",
            Some(egui::Key::F10),
        ),
    ];
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Zone {
    TrimStart,
    TrimEnd,
    FadeIn,
    FadeOut,
    Select,
    Grab,
    Zoom,
    Scrub,
    Nothing,
}
impl Zone {
    pub fn cursor(self) -> egui::CursorIcon {
        match self {
            Self::TrimStart => egui::CursorIcon::ResizeEast,
            Self::TrimEnd => egui::CursorIcon::ResizeWest,
            Self::FadeIn => egui::CursorIcon::ResizeNwSe,
            Self::FadeOut => egui::CursorIcon::ResizeNeSw,
            Self::Select => egui::CursorIcon::Text,
            Self::Grab => egui::CursorIcon::Grab,
            Self::Zoom => egui::CursorIcon::ZoomIn,
            Self::Scrub => egui::CursorIcon::ResizeHorizontal,
            Self::Nothing => egui::CursorIcon::NotAllowed,
        }
    }
}
/// What a tool does at a point of a clip, or beside any clip.
pub(super) fn zone(tool: Tool, clip: Option<Rect>, at: Pos2) -> Zone {
    match (tool, clip) {
        (Tool::Zoom, _) => Zone::Zoom,
        (Tool::Pencil, _) => Zone::Nothing,
        (Tool::Scrub, _) => Zone::Scrub,
        (Tool::Select, _) | (_, None) => Zone::Select,
        (Tool::Grab, _) => Zone::Grab,
        (Tool::Trim, Some(r)) if at.x < r.center().x => Zone::TrimStart,
        (Tool::Trim, _) => Zone::TrimEnd,
        (Tool::Smart, Some(r)) => {
            // Short clips keep a middle that can still be grabbed.
            let edge = (r.width() / 4.).min(9.);
            let corner = at.y < r.top() + r.height() / 4.;
            if at.x < r.left() + edge {
                if corner {
                    Zone::FadeIn
                } else {
                    Zone::TrimStart
                }
            } else if at.x > r.right() - edge {
                if corner { Zone::FadeOut } else { Zone::TrimEnd }
            } else if at.y < r.center().y {
                Zone::Select
            } else {
                Zone::Grab
            }
        }
    }
}

/// A clip that fades from its start to this place, or from there to its end.
/// A ramp left from before a split moves to the edge the clip has now.
pub(super) fn fade_to(clip: &Clip, zone: Zone, to: u64) -> Result<Clip> {
    let mut new = drag_edge(clip, zone, to, None)?;
    let ahead = zone == Zone::FadeIn;
    let length = new.fades.map_or(0, |f| match ahead {
        true => f.fade_in,
        false => f.fade_out,
    });
    let Some(fades) = new.fades.as_mut().filter(|_| length > 0) else {
        return Err("the other fade takes up the whole clip".into());
    };
    match ahead {
        true => fades.first = clip.offset,
        false => fades.end = clip.offset + clip.frames,
    }
    let room = fades.end.checked_sub(fades.first);
    if room.is_none_or(|r| r < fades.fade_in.max(fades.fade_out)) {
        return Err("the other fade goes on past a cut. Remove it first.".into());
    }
    Ok(new)
}

/// A clip with one end or fade dragged to a new place.
/// `media` is the length of its recording, as far as it is known.
pub(super) fn drag_edge(clip: &Clip, zone: Zone, to: u64, media: Option<u64>) -> Result<Clip> {
    let end = clip.start + clip.frames;
    let fades = clip.fades.unwrap_or(Fades {
        in_shape: FadeShape::Linear,
        out_shape: FadeShape::Linear,
        first: clip.offset,
        end: clip.offset + clip.frames,
        fade_in: 0,
        fade_out: 0,
    });
    let mut edit = ClipEdit {
        original_bounds: (clip.offset, clip.frames),
        clip: clip.clone(),
        fade_in: fades.fade_in,
        fade_out: fades.fade_out,
    };
    match zone {
        Zone::TrimStart => {
            // Neither before the recording, the session, nor past the end.
            let first = clip.start.saturating_sub(clip.offset);
            let start = to.clamp(first, end - 1);
            edit.clip.start = start;
            edit.clip.offset = clip.offset + start - clip.start;
            edit.clip.frames = end - start;
        }
        Zone::TrimEnd => {
            let most = media.map_or(u64::MAX, |m| m.saturating_sub(clip.offset));
            let last = clip.start.saturating_add(most.max(clip.frames));
            edit.clip.frames = to.clamp(clip.start + 1, last) - clip.start;
        }
        Zone::FadeIn => {
            // The other ramp can lie behind a cut, wholly or in part.
            let ramp = fades.end.saturating_sub(fades.fade_out);
            let room = ramp.saturating_sub(clip.offset).min(clip.frames);
            edit.fade_in = to.saturating_sub(clip.start).min(room);
        }
        Zone::FadeOut => {
            let ramp = fades.first.saturating_add(fades.fade_in);
            let room = (clip.offset + clip.frames)
                .saturating_sub(ramp)
                .min(clip.frames);
            edit.fade_out = end.saturating_sub(to).min(room);
        }
        _ => return Ok(clip.clone()),
    }
    edit.finish()
}

/// Time selected across neighbouring tracks.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Span {
    /// Where the drag began. The other end moves with the mouse.
    anchor: (usize, u64),
    head: (usize, u64),
    /// The lane of automation it was made in. It belongs to the selection, so
    /// that nothing can bring back one without the other.
    lane: Option<u64>,
}
impl Span {
    pub fn new(track: usize, at: u64) -> Self {
        Self {
            anchor: (track, at),
            head: (track, at),
            lane: None,
        }
    }
    pub fn over(tracks: std::ops::RangeInclusive<usize>, range: &std::ops::Range<u64>) -> Self {
        Self {
            anchor: (*tracks.start(), range.start),
            head: (*tracks.end(), range.end),
            lane: None,
        }
    }
    pub fn in_lane(self, lane: Option<u64>) -> Self {
        Self { lane, ..self }
    }
    /// One of the track itself from now on. In a lane it could go on behind the
    /// end of the session.
    pub fn leave_lane(self, end: u64) -> Self {
        let within = |(track, at): (usize, u64)| (track, at.min(end));
        match self.lane {
            Some(_) => Self {
                anchor: within(self.anchor),
                head: within(self.head),
                lane: None,
            },
            None => self,
        }
    }
    /// The lane whose points it selects, or in which the insertion point is.
    /// Over more than one track there is none.
    pub fn lane(&self) -> Option<u64> {
        self.lane.filter(|_| self.anchor.0 == self.head.0)
    }
    pub fn extend(&mut self, track: usize, at: u64) {
        self.head = (track, at);
    }
    /// The end that moves.
    pub fn head(&self) -> (usize, u64) {
        self.head
    }
    pub fn range(&self) -> std::ops::Range<u64> {
        self.anchor.1.min(self.head.1)..self.anchor.1.max(self.head.1)
    }
    pub fn tracks(&self) -> std::ops::RangeInclusive<usize> {
        self.anchor.0.min(self.head.0)..=self.anchor.0.max(self.head.0)
    }
    /// The part from the first to the last of its tracks that are in view.
    pub fn within(&self, seen: impl Fn(usize) -> bool) -> Option<Self> {
        let first = self.tracks().find(|t| seen(*t))?;
        let last = self.tracks().rev().find(|t| seen(*t))?;
        let fit = |(track, at): (usize, u64)| (track.clamp(first, last), at);
        Some(Self {
            anchor: fit(self.anchor),
            head: fit(self.head),
            lane: self.lane,
        })
    }
    /// The same selection once tracks have other places, or none. Which end moves
    /// stays as it is.
    pub fn moved(
        &self,
        place: impl Fn(usize) -> Option<usize>,
        seen: impl Fn(usize) -> bool,
    ) -> Option<Self> {
        let own = self.within(&seen)?;
        Some(Self {
            anchor: (place(own.anchor.0)?, own.anchor.1),
            head: (place(own.head.0)?, own.head.1),
            lane: own.lane,
        })
    }
}
/// The Smart Tool: two neighbouring function keys at once, or Command and 7.
pub(super) fn smart(ctx: &egui::Context) -> bool {
    use egui::{Key, Modifiers};
    let both = ctx.input(|i| {
        let hit = |a, b| window::presses(i, a) > 0 && i.key_down(b);
        let pairs = [(Key::F6, Key::F7), (Key::F7, Key::F8)];
        pairs.into_iter().any(|(a, b)| hit(a, b) || hit(b, a))
    });
    both || ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Num7))
}
/// Whether the mouse holds something, or let go of it just now. Escape gives
/// that up then, and leaves alone what is chosen. Some controls can be dragged
/// with any button.
pub(super) fn held(i: &egui::InputState) -> bool {
    i.pointer.any_down() || i.pointer.any_released()
}

/// The pass in which Escape closed a menu beside a drag, and all that came in
/// then, with the key.
type Taken = (u64, std::sync::Arc<Vec<egui::Event>>);
/// Where a window keeps that. Each window counts its own passes.
fn mark(ctx: &egui::Context) -> egui::Id {
    egui::Id::new(("escape beside a menu", ctx.viewport_id()))
}
/// Escape closes an open menu and does nothing else, in every window and
/// dialog. The key is gone before anything there asks for it: by the time some
/// do, the menu would have closed itself. Only what the mouse holds still
/// hears of it, through `escaped`.
pub(super) fn menus_first(ctx: &egui::Context) {
    let close = |ctx: &egui::Context| {
        if !egui::Popup::is_any_open(ctx) || !ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            return;
        }
        if ctx.input(held) {
            // The menu may hold it, and is drawn once more to hear of it.
            let all = ctx.input(|i| i.events.clone());
            let taken: Taken = (ctx.cumulative_pass_nr(), all.into());
            // The key is found first: the closure holds the lock.
            let mark = mark(ctx);
            ctx.data_mut(|d| d.insert_temp(mark, taken));
        } else {
            egui::Popup::close_all(ctx);
        }
        let escape = |e: &egui::Event| {
            matches!(
                e,
                egui::Event::Key {
                    key: egui::Key::Escape,
                    pressed: true,
                    ..
                }
            )
        };
        ctx.input_mut(|i| i.events.retain(|e| !escape(e)));
    };
    ctx.on_begin_pass("menus first", std::sync::Arc::new(close));
    let after = |ctx: &egui::Context| {
        if beside(ctx) {
            egui::Popup::close_all(ctx);
            let mark = mark(ctx);
            ctx.data_mut(|d| d.remove::<Taken>(mark));
        }
    };
    ctx.on_end_pass("menus after", std::sync::Arc::new(after));
}
fn taken(ctx: &egui::Context) -> Option<Taken> {
    let mark = mark(ctx);
    let taken = ctx.data(|d| d.get_temp::<Taken>(mark));
    taken.filter(|t| t.0 == ctx.cumulative_pass_nr())
}
/// Whether an open menu took Escape in this pass from what the mouse holds.
fn beside(ctx: &egui::Context) -> bool {
    taken(ctx).is_some()
}
/// What came in, for a drag that goes by the order: also an Escape that an open
/// menu took.
pub(super) fn drag_events(ctx: &egui::Context) -> Vec<egui::Event> {
    match taken(ctx) {
        Some((_, all)) => all.to_vec(),
        None => ctx.input(|i| i.events.clone()),
    }
}
/// What Escape gave up in this pass, gone through in the order it came in.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct GivenUp {
    /// The drag that was there before this pass.
    pub old: bool,
    /// One that began in it, after the last one had ended. Its button may still be
    /// down.
    pub new: bool,
}
pub(super) fn gives_up(ctx: &egui::Context) -> GivenUp {
    use egui::PointerButton as Button;
    let events = drag_events(ctx);
    // Whether a button was down before all of that.
    let was_down = |button: Button| {
        let first = events.iter().find_map(|event| match event {
            egui::Event::PointerButton {
                button: own,
                pressed,
                ..
            } if *own == button => Some(!pressed),
            _ => None,
        });
        first.unwrap_or_else(|| ctx.input(|i| i.pointer.button_down(button)))
    };
    let mut drags = [
        Button::Primary,
        Button::Secondary,
        Button::Middle,
        Button::Extra1,
        Button::Extra2,
    ]
    .into_iter()
    .any(was_down);
    let (mut given, mut first) = (GivenUp::default(), drags);
    for event in &events {
        match event {
            egui::Event::PointerButton { pressed: true, .. } => drags = true,
            // Any release ends the drag, whatever else is down.
            egui::Event::PointerButton { pressed: false, .. } => {
                (drags, first, given.new) = (false, false, false);
            }
            egui::Event::Key {
                key: egui::Key::Escape,
                pressed: true,
                ..
            } if drags => match first {
                true => given.old = true,
                false => given.new = true,
            },
            _ => {}
        }
    }
    given
}
/// The mouse drags nothing any more. Any button drags, and the toolkit ends that
/// when any is let go, even if others stay down.
pub(super) fn let_go(ctx: &egui::Context) -> bool {
    ctx.input(|i| !i.pointer.any_down() || i.pointer.any_released())
}
/// Whether Escape gives up what the mouse holds. Drags ask this and not for
/// the key, which an open menu takes.
pub(super) fn escaped(ctx: &egui::Context) -> bool {
    beside(ctx) || ctx.input(|i| i.key_pressed(egui::Key::Escape))
}

/// How long the left button has been down since it was pressed on a control. egui itself forgets after 0.8 s
/// what a press began on, unless the control can be dragged.
pub(super) fn held_on(press: &egui::Response) -> Option<f64> {
    let id = press.id.with("held since");
    let (down, fresh, now) = press.ctx.input(|i| {
        // The other buttons neither begin nor end it.
        let fresh = i.events.iter().any(|e| {
            matches!(
                e,
                egui::Event::PointerButton {
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    ..
                }
            )
        });
        (i.pointer.primary_down(), fresh, i.time)
    });
    let ours = down && fresh && press.is_pointer_button_down_on();
    let pass = press.ctx.cumulative_pass_nr();
    press.ctx.data_mut(|d| {
        // A control that was away has missed what the button did meanwhile.
        let kept = d.get_temp::<(f64, u64)>(id);
        let kept = kept.filter(|k| down && !fresh && pass <= k.1 + 1);
        let began = if ours { Some(now) } else { kept.map(|k| k.0) };
        match began {
            Some(began) => d.insert_temp(id, (began, pass)),
            None => d.remove::<(f64, u64)>(id),
        }
        began.map(|began| now - began)
    })
}

/// A drag in progress.
#[derive(Clone, Debug)]
pub(super) enum Drag {
    Move {
        track: usize,
        clip: usize,
        /// Where the clip was, and the time at which the mouse took hold of it.
        from: u64,
        hold: f64,
    },
    Edge {
        track: usize,
        clip: usize,
        zone: Zone,
    },
    Select,
    Scrub,
    SongStart,
    /// The flag of the pre-roll or the post-roll, and both amounts before.
    Roll(usize, [u64; 2]),
    /// The Timeline selection while it is not linked, and what it was before.
    Time(linking::Pull, std::ops::Range<u64>),
    /// The same of the Edit selection, by a bracket in the ruler.
    Edit(linking::Pull),
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    fn clip() -> Clip {
        Clip {
            muted: false,
            sha256: None,
            media: "a.wav".into(),
            right: None,
            start: 1_000,
            offset: 300,
            frames: 500,
            gain: 1.,
            fades: None,
            props: Default::default(),
        }
    }
    #[test]
    fn the_smart_tool_follows_the_part_of_the_clip() {
        let r = Rect::from_min_size(pos2(100., 0.), vec2(200., 80.));
        let at = |x, y| zone(Tool::Smart, Some(r), pos2(x, y));
        assert_eq!(at(102., 5.), Zone::FadeIn);
        assert_eq!(at(298., 5.), Zone::FadeOut);
        assert_eq!(at(102., 60.), Zone::TrimStart);
        assert_eq!(at(298., 30.), Zone::TrimEnd);
        assert_eq!(at(200., 20.), Zone::Select);
        assert_eq!(at(200., 60.), Zone::Grab);
        assert_eq!(zone(Tool::Smart, None, pos2(0., 0.)), Zone::Select);
        let small = Rect::from_min_size(pos2(0., 0.), vec2(4., 80.));
        assert_eq!(zone(Tool::Smart, Some(small), pos2(2., 60.)), Zone::Grab);
    }
    #[test]
    fn single_tools_do_one_thing_everywhere() {
        let r = Rect::from_min_size(pos2(100., 0.), vec2(200., 80.));
        for p in [pos2(101., 1.), pos2(200., 70.)] {
            assert_eq!(zone(Tool::Select, Some(r), p), Zone::Select);
            assert_eq!(zone(Tool::Grab, Some(r), p), Zone::Grab);
            assert_eq!(zone(Tool::Zoom, Some(r), p), Zone::Zoom);
            assert_eq!(zone(Tool::Pencil, Some(r), p), Zone::Nothing);
            assert_eq!(zone(Tool::Pencil, None, p), Zone::Nothing);
        }
        assert_eq!(zone(Tool::Trim, Some(r), pos2(190., 5.)), Zone::TrimStart);
        assert_eq!(zone(Tool::Trim, Some(r), pos2(210., 5.)), Zone::TrimEnd);
    }
    #[test]
    fn trims_stop_at_the_ends_of_the_recording() {
        let edit = |zone, to| {
            let c = drag_edge(&clip(), zone, to, Some(1_000)).unwrap();
            (c.start, c.offset, c.frames)
        };
        assert_eq!(edit(Zone::TrimStart, 1_100), (1_100, 400, 400));
        assert_eq!(edit(Zone::TrimStart, 0), (700, 0, 800));
        assert_eq!(edit(Zone::TrimStart, 9_999), (1_499, 799, 1));
        assert_eq!(edit(Zone::TrimEnd, 1_200), (1_000, 300, 200));
        assert_eq!(edit(Zone::TrimEnd, 9_999), (1_000, 300, 700));
        assert_eq!(edit(Zone::TrimEnd, 0), (1_000, 300, 1));
    }
    #[test]
    fn dragged_fades_never_overlap() {
        let one = drag_edge(&clip(), Zone::FadeIn, 1_200, None).unwrap();
        let both = drag_edge(&one, Zone::FadeOut, 1_100, None).unwrap();
        let fades = both.fades.unwrap();
        assert_eq!((fades.fade_in, fades.fade_out), (200, 300));
        // Dragging a fade back to its corner removes it.
        let none = drag_edge(&one, Zone::FadeIn, 900, None).unwrap();
        assert_eq!(none.fades, None);
    }
    #[test]
    fn a_piece_of_a_faded_clip_takes_fades_of_its_own() {
        // The middle of a clip whose ramps both lie outside of it.
        let mut middle = clip();
        middle.fades = Some(Fades {
            in_shape: FadeShape::Linear,
            out_shape: FadeShape::Linear,
            first: 0,
            end: 1_000,
            fade_in: 200,
            fade_out: 150,
        });
        let edit = |zone, to| drag_edge(&middle, zone, to, None).unwrap();
        let one = edit(Zone::FadeIn, 1_020);
        let level = |c: &Clip, at: u64| c.fades.unwrap().level(at);
        assert!(level(&one, 300) < 0.1 && level(&one, 320) == 1.);
        let two = edit(Zone::FadeOut, 1_480);
        assert!(level(&two, 779) == 1. && level(&two, 799) < 0.1);
        // A ramp that shows in part leaves the rest of the clip as room.
        middle.fades.as_mut().unwrap().fade_out = 300;
        let most = drag_edge(&middle, Zone::FadeIn, 9_999, None).unwrap();
        assert_eq!(most.fades.unwrap().fade_in, 400);
    }
    #[test]
    fn a_selection_can_be_dragged_either_way() {
        let mut span = Span::new(3, 500);
        span.extend(1, 200);
        assert_eq!((span.range(), span.tracks()), (200..500, 1..=3));
    }

    /// A session with one second of audio on two tracks, drawn in a window.
    pub struct Window {
        pub ctx: egui::Context,
        pub studio: Studio,
        pub time: f64,
        native_scale: Option<f32>,
        /// Shows the Clip List below the tracks.
        pub list: bool,
        _dir: tempfile::TempDir,
    }
    impl Window {
        pub const WIDTH: f32 = 1_200.;
        pub fn new() -> Result<Self> {
            let dir = tempfile::tempdir()?;
            let mut files = Vec::new();
            for name in ["one.wav", "two.wav"] {
                let file = dir.path().join(name);
                let spec = hound::WavSpec {
                    channels: 1,
                    sample_rate: 48_000,
                    bits_per_sample: 16,
                    sample_format: hound::SampleFormat::Int,
                };
                let mut wav = hound::WavWriter::create(&file, spec)?;
                for _ in 0..48_000 {
                    wav.write_sample(8_000i16)?;
                }
                wav.finalize()?;
                files.push(file);
            }
            let path = dir.path().join("tools.brotools");
            Session::stems(&path, &files)?.save_new(&path)?;
            let mut studio = Studio::default();
            studio.run(Action::Open(path))?;
            let mut window = Self {
                ctx: egui::Context::default(),
                studio,
                time: 0.,
                native_scale: None,
                list: false,
                _dir: dir,
            };
            menus_first(&window.ctx);
            window.frame(vec![]);
            window.frame(vec![]);
            Ok(window)
        }
        pub fn frame(&mut self, events: Vec<egui::Event>) {
            let held = events.iter().find_map(|e| match e {
                egui::Event::Key { modifiers, .. } => Some(*modifiers),
                _ => None,
            });
            self.run(events, held.unwrap_or_default());
        }
        /// What a frame with these events draws.
        pub fn shapes(&mut self, events: Vec<egui::Event>) -> Vec<egui::Shape> {
            let all = self.run(events, Default::default()).shapes;
            all.into_iter().map(|s| s.shape).collect()
        }
        /// Whether a frame puts something on the clipboard of the system.
        pub fn labels(&mut self) -> bool {
            let out = self.run(vec![], Default::default());
            let mut all = out.platform_output.commands.iter();
            all.any(|c| matches!(c, egui::OutputCommand::CopyText(_)))
        }
        /// Keys that went up again before the frame began.
        pub fn quick(&mut self, events: Vec<egui::Event>) {
            self.run(events, Default::default());
        }
        pub fn run(
            &mut self,
            events: Vec<egui::Event>,
            modifiers: egui::Modifiers,
        ) -> egui::FullOutput {
            self.time += 0.4;
            let focused = !events.contains(&egui::Event::WindowFocused(false));
            let mut input = egui::RawInput {
                focused,
                modifiers,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(Self::WIDTH, 600.))),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            if let Some(scale) = self.native_scale {
                input
                    .viewports
                    .entry(egui::ViewportId::ROOT)
                    .or_default()
                    .native_pixels_per_point = Some(scale);
            }
            let (studio, list) = (&mut self.studio, self.list);
            self.ctx.run(input, |ctx| {
                studio.poll_solo(ctx);
                studio.heed_escape(ctx);
                // As the window does, with one dialog at a time.
                if studio.dialog.is_some() {
                    studio.dialog_window(ctx);
                } else if studio.freezer.busy() {
                    studio.freezer_window(ctx);
                } else if studio.search.is_some() {
                    studio.show_search(ctx);
                } else if studio.board.dialog.is_some() {
                    studio.track_dialog(ctx);
                } else if studio.editing.dialog.is_some() {
                    studio.edit_dialog(ctx);
                } else if studio.clip_list.dialog.is_some() {
                    studio.clip_list_dialog(ctx);
                } else {
                    studio.times_window(ctx);
                    studio.midi_ops_window(ctx);
                    if !studio.strip_window(ctx) {
                        studio.shortcuts(ctx);
                    }
                }
                studio.send_windows(ctx, studio.dialog.is_none());
                let frame = egui::Frame::NONE;
                if list {
                    let panel = egui::TopBottomPanel::bottom("clip list").frame(frame);
                    panel
                        .exact_height(150.)
                        .show(ctx, |ui| studio.clip_list(ui));
                }
                let panel = egui::CentralPanel::default().frame(frame);
                panel.show(ctx, |ui| match studio.view {
                    mix::View::Edit => studio.timeline(ui),
                    mix::View::Mix => studio.mix_window(ui),
                });
                studio.settle_drag(ctx);
            })
        }
        /// Where a moment of a track is, `down` being a part of its height.
        pub fn at(&self, second: f32, track: usize, down: f32) -> Pos2 {
            let show = tracks::Show::default();
            let head = show.header();
            let width = Self::WIDTH - head - GUTTER;
            let top = show.rulers() + track as f32 * tracks::MEDIUM;
            pos2(
                head + second * width,
                top + 1. + down * (tracks::MEDIUM - 2.),
            )
        }
        pub fn drag(&mut self, from: Pos2, to: Pos2) {
            let button = |pos, pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            self.frame(vec![egui::Event::PointerMoved(from)]);
            self.frame(vec![button(from, true)]);
            self.frame(vec![egui::Event::PointerMoved(from.lerp(to, 0.5))]);
            self.frame(vec![egui::Event::PointerMoved(to)]);
            self.frame(vec![button(to, false)]);
            self.frame(vec![]);
            self.frame(vec![]);
        }
        pub fn clips(&self, track: usize) -> Vec<(u64, u64, u64)> {
            let doc = self.studio.doc.as_ref().unwrap();
            let clips = doc.tracks[track].clips.iter();
            clips.map(|c| (c.start, c.offset, c.frames)).collect()
        }
    }
    pub fn near(a: u64, b: u64) {
        assert!(a.abs_diff(b) < 150, "{a} is not near {b}");
    }

    #[test]
    fn dragging_the_ends_of_a_clip_trims_it() -> Result<()> {
        let mut window = Window::new()?;
        window.drag(window.at(0.998, 0, 0.7), window.at(0.75, 0, 0.7));
        near(window.clips(0)[0].2, 36_000);
        window.drag(window.at(0.002, 0, 0.7), window.at(0.25, 0, 0.7));
        let (start, offset, frames) = window.clips(0)[0];
        near(start, 12_000);
        assert_eq!((start, start + frames), (offset, 36_000));
        assert_eq!(window.clips(1), [(0, 0, 48_000)]);
        Ok(())
    }
    #[test]
    fn dragging_a_top_corner_fades() -> Result<()> {
        let mut window = Window::new()?;
        window.drag(window.at(0.002, 1, 0.1), window.at(0.25, 1, 0.1));
        let doc = window.studio.doc.as_ref().unwrap();
        near(doc.tracks[1].clips[0].fades.unwrap().fade_in, 12_000);
        Ok(())
    }
    #[test]
    fn a_range_across_tracks_is_cleared_and_restored() -> Result<()> {
        let mut window = Window::new()?;
        window.drag(window.at(0.25, 0, 0.2), window.at(0.5, 1, 0.2));
        let range = window.studio.span.as_ref().unwrap().range();
        near(range.start, 12_000);
        near(range.end, 24_000);
        window.studio.run(window.studio.separation())?;
        assert_eq!((window.clips(0).len(), window.clips(1).len()), (3, 3));
        window.studio.run(window.studio.deletion())?;
        for track in 0..2 {
            let clips = window.clips(track);
            assert_eq!((clips.len(), clips[1].0), (2, range.end));
        }
        window.studio.run(Action::Undo(false))?;
        window.studio.run(Action::Undo(false))?;
        assert_eq!(window.clips(0), [(0, 0, 48_000)]);
        // Shuffle closes the gap.
        window.studio.mode = Mode::Shuffle;
        window.drag(window.at(0.25, 0, 0.2), window.at(0.5, 0, 0.2));
        window.studio.run(window.studio.deletion())?;
        assert_eq!(window.clips(0)[1].0, window.clips(0)[0].2);
        assert_eq!(window.clips(1).len(), 1);
        Ok(())
    }
    #[test]
    fn a_range_is_cut_and_pasted_across_tracks() -> Result<()> {
        let mut window = Window::new()?;
        // A clip chosen earlier has no say once a range is selected.
        window.studio.selection = Some((0, 0));
        window.drag(window.at(0.25, 0, 0.2), window.at(0.5, 1, 0.2));
        assert_eq!(window.studio.selection, None);
        let range = window.studio.span.as_ref().unwrap().range();
        let length = range.end - range.start;
        window.studio.run(Action::Copy(true))?;
        assert_eq!(window.clips(0).len(), 2);
        assert_eq!(window.studio.cursor, range.start);
        window.studio.run(Action::Paste)?;
        for track in 0..2 {
            let mut clips = window.clips(track);
            clips.sort_unstable();
            assert_eq!(clips[1], (range.start, range.start, length));
        }
        // It replaces what it lands on, and repeats right behind itself.
        window.studio.run(Action::Duplicate)?;
        let mut clips = window.clips(1);
        clips.sort_unstable();
        assert_eq!(clips[2], (range.end, range.start, length));
        assert_eq!(clips[3].0, range.end + length);
        // The lowest track has no room for two.
        window.studio.span = None;
        window.studio.paste_target = Some(1);
        assert!(window.studio.run(Action::Paste).is_err());
        for _ in 0..3 {
            window.studio.run(Action::Undo(false))?;
        }
        assert_eq!(window.clips(0), [(0, 0, 48_000)]);
        Ok(())
    }
    #[test]
    fn a_range_that_starts_on_an_instrument_still_duplicates_and_pastes() -> Result<()> {
        let mut window = Window::new()?;
        window.studio.add_midi(None)?;
        let mut doc = window.studio.doc.clone().unwrap();
        let midi = doc.tracks.pop().unwrap();
        assert!(midi.midi.is_some());
        doc.tracks.insert(0, midi);
        let (path, pool) = (window.studio.path.clone(), window.studio.pool.clone());
        window.studio.refresh(doc, path, pool)?;
        let span = || {
            let mut span = Span::new(0, 12_000);
            span.extend(2, 24_000);
            Some(span)
        };
        window.studio.span = span();
        window.studio.run(Action::Duplicate)?;
        assert!(
            window
                .clips(1)
                .iter()
                .any(|c| c.0 == 24_000 && c.2 == 12_000)
        );
        window.studio.run(Action::Undo(false))?;
        let before = window.clips(1);
        window.studio.span = span();
        window.studio.run(Action::Copy(true))?;
        window.studio.run(Action::Paste)?;
        let total = |clips: &[(u64, u64, u64)]| clips.iter().map(|c| c.2).sum::<u64>();
        assert_eq!(total(&window.clips(1)), total(&before));
        Ok(())
    }
    #[test]
    fn choosing_a_track_or_clip_lets_go_of_the_old_target() -> Result<()> {
        let mut window = Window::new()?;
        let studio = &mut window.studio;
        studio.span = Some(Span::new(0, 12_000));
        studio.span.as_mut().unwrap().extend(1, 24_000);
        studio.run(Action::Copy(false))?;
        studio.pick_clip(1, 0);
        assert!(studio.span.is_none() && !studio.ranged());
        assert_eq!(studio.selection, Some((1, 0)));
        studio.pick(0);
        assert_eq!((studio.selection, studio.paste_target), (None, Some(0)));
        studio.pick_clip(0, 0);
        studio.pick(0);
        assert_eq!(studio.selection, Some((0, 0)));
        Ok(())
    }
    #[test]
    fn a_refused_open_keeps_the_meters_and_a_missing_clock_is_no_obstacle() -> Result<()> {
        let mut window = Window::new()?;
        let studio = &mut window.studio;
        studio.meters.strips.resize(2, Default::default());
        studio.doc.as_mut().unwrap().tracks[0].gain = 0.5;
        assert!(studio.run(Action::Open("Other.brotools".into())).is_err());
        assert_eq!(studio.meters.strips.len(), 2);
        studio.open_tempo();
        assert!(studio.tempo.is_some());
        Ok(())
    }
    #[test]
    fn a_selection_never_loops_past_the_end() -> Result<()> {
        let mut window = Window::new()?;
        window.studio.span = Some(Span::new(0, 40_000));
        window.studio.span.as_mut().unwrap().extend(1, 60_000);
        assert_eq!(window.studio.loopable(), Some(40_000..48_000));
        // Clearing the end shortens the session under the selection.
        window.studio.run(Action::ClearRange)?;
        assert_eq!(window.studio.end, 40_000);
        assert_eq!(window.studio.loopable(), None);
        Ok(())
    }
    fn escape() -> Vec<egui::Event> {
        vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        }]
    }
    impl Window {
        pub fn hit(&mut self, pos: Pos2, button: egui::PointerButton) {
            self.frame(vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                self.frame(vec![egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: Default::default(),
                }]);
            }
            self.frame(vec![]);
        }
        fn menu(&self) -> bool {
            egui::Popup::is_any_open(&self.ctx)
        }
        /// Where the last such word is drawn.
        pub fn word(&mut self, word: &str) -> Option<Pos2> {
            fn find(shape: &egui::Shape, word: &str) -> Option<Pos2> {
                match shape {
                    egui::Shape::Text(t) if t.galley.text() == word => Some(t.pos),
                    egui::Shape::Vec(all) => all.iter().rev().find_map(|s| find(s, word)),
                    _ => None,
                }
            }
            let shapes = self.shapes(vec![]);
            shapes.iter().rev().find_map(|s| find(s, word))
        }
        /// Opens the window of the first send, unless one is open.
        pub fn send(&mut self) {
            if !self.studio.sends.any() {
                // The names are 142 points wide, and each rack 75.
                let cell = pos2(142. + 75. + 30., tracks::Show::default().rulers() + 10.);
                self.hit(cell, egui::PointerButton::Primary);
            }
            self.frame(vec![]);
            self.frame(vec![]);
        }
        fn face(&self) -> Pos2 {
            self.studio.sends.area.expect("a window").min
        }
        /// On its fader, at this part of the way.
        pub fn cap(&self, part: f32) -> Pos2 {
            self.face() + vec2(181., 335. - part * 244.)
        }
        /// On the only pan knob, and on the left and right one.
        pub fn knob(&self) -> Pos2 {
            self.face() + vec2(65., 98.)
        }
        pub fn knobs(&self) -> [Pos2; 2] {
            [36., 94.].map(|x| self.face() + vec2(x, 98.))
        }
        /// On a button or field of the window.
        pub fn spot(&self, x: f32, y: f32) -> Pos2 {
            self.face() + vec2(x, y)
        }
        pub fn button(&mut self, pos: Pos2, pressed: bool) {
            self.frame(vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            }]);
        }
    }
    /// Each Escape goes to the drag that was under way when it came.
    #[test]
    fn escape_is_taken_in_its_order() {
        let (up, down) = (|| primary(Pos2::ZERO, false), || primary(Pos2::ZERO, true));
        let esc = || escape().remove(0);
        for (held, events, old, new) in [
            (true, vec![esc()], true, false),
            (true, vec![up(), esc()], false, false),
            (true, vec![esc(), up()], true, false),
            (true, vec![up(), down(), esc()], false, true),
            (true, vec![esc(), up(), down()], true, false),
            (true, vec![up(), esc(), down()], false, false),
            (true, vec![esc(), up(), down(), esc()], true, true),
            (true, vec![up(), down(), esc(), up()], false, false),
            (true, vec![up(), down(), esc(), up(), down()], false, false),
            (false, vec![esc()], false, false),
            (false, vec![down(), esc()], false, true),
            (false, vec![esc(), down()], false, false),
        ] {
            let ctx = egui::Context::default();
            let mut given = GivenUp::default();
            let first = if held { vec![down()] } else { vec![] };
            for events in [first, events.clone()] {
                let input = egui::RawInput {
                    events,
                    ..Default::default()
                };
                let _ = ctx.run(input, |ctx| given = gives_up(ctx));
            }
            assert_eq!(given, GivenUp { old, new }, "{held} {events:?}");
        }
    }
    #[test]
    fn escape_closes_a_menu_and_keeps_the_range() -> Result<()> {
        let mut window = Window::new()?;
        window.drag(window.at(0.3, 0, 0.2), window.at(0.6, 0, 0.2));
        let chosen = window.studio.span.clone();
        assert!(chosen.is_some());
        let name = pos2(40., tracks::Show::default().rulers() + 12.);
        window.hit(name, egui::PointerButton::Secondary);
        assert!(window.menu());
        assert_eq!(window.studio.span, chosen);
        window.frame(escape());
        assert!(!window.menu());
        assert_eq!(window.studio.span, chosen);
        // The next one is for the range.
        window.frame(escape());
        assert!(window.studio.span.is_none());
        Ok(())
    }
    #[test]
    fn escape_belongs_to_a_drag_beside_an_open_menu() -> Result<()> {
        for (from, to) in [(0.3, 0.6), (0.998, 0.75)] {
            let mut window = Window::new()?;
            let (before, steps) = (window.clips(0), window.studio.history.done());
            let name = pos2(40., tracks::Show::default().rulers() + 12.);
            window.hit(name, egui::PointerButton::Secondary);
            assert!(window.menu());
            let (from, to) = (window.at(from, 0, 0.7), window.at(to, 0, 0.7));
            window.frame(vec![egui::Event::PointerMoved(from)]);
            window.button(from, true);
            window.frame(vec![egui::Event::PointerMoved(from.lerp(to, 0.5))]);
            window.frame(vec![egui::Event::PointerMoved(to)]);
            assert!(window.studio.drag.is_some() && window.menu());
            window.frame(escape());
            assert!(window.studio.drag.is_none());
            window.button(to, false);
            window.frame(vec![]);
            assert_eq!(window.clips(0), before);
            assert_eq!(window.studio.history.done(), steps);
        }
        Ok(())
    }
    #[test]
    fn escape_gives_up_the_level_of_a_send() -> Result<()> {
        let mut window = Window::new()?;
        window.studio.rewire(mix::Wire::Bus(0))?;
        window.frame(vec![]);
        let before = window.studio.doc.clone();
        let steps = window.studio.history.done();
        let send = |w: &Window| w.studio.doc.as_ref().unwrap().tracks[0].routing.sends[0].gain;
        let quiet = send(&window);
        for escapes in [true, false] {
            window.send();
            let from = window.cap(0.3);
            window.frame(vec![egui::Event::PointerMoved(from)]);
            window.button(from, true);
            let to = window.cap(0.5);
            window.frame(vec![egui::Event::PointerMoved(to)]);
            window.frame(vec![]);
            // It is heard while the hand is still on it.
            assert!(send(&window) > quiet);
            assert_eq!(window.studio.history.done(), steps);
            if escapes {
                window.frame(escape());
                assert_eq!(send(&window), quiet);
            }
            window.button(to, false);
            window.frame(vec![]);
            assert_eq!(window.studio.history.done(), steps + usize::from(!escapes));
            // Its window stays, and does not set it again.
            assert!(window.studio.sends.any());
            assert_eq!(window.studio.doc == before, escapes);
        }
        Ok(())
    }
    #[test]
    fn the_pan_field_is_free_while_automation_is_off() -> Result<()> {
        use brotools_engine::AutomationMode;
        let mut window = Window::new()?;
        mix::tests::automate(&mut window.studio)?;
        let pan = |w: &Window| groups::shown(w.studio.doc.as_ref().unwrap(), 0).pan;
        for off in [false, true] {
            if off {
                window.studio.set_automation(0, AutomationMode::Off)?;
            }
            window.frame(vec![]);
            let before = pan(&window);
            // The text is all there is to see while automation is off.
            let shown = tracks::pan_text(before.unwrap().left);
            let from = window.word(&shown).unwrap() + vec2(4., 5.);
            window.frame(vec![egui::Event::PointerMoved(from)]);
            window.button(from, true);
            for n in [10., 20., 30.] {
                window.frame(vec![egui::Event::PointerMoved(from + vec2(n, 0.))]);
            }
            window.button(from + vec2(30., 0.), false);
            window.frame(vec![]);
            assert_eq!(pan(&window) != before, off);
        }
        Ok(())
    }
    #[test]
    fn escape_gives_up_only_the_last_drag_of_a_send() -> Result<()> {
        let mut window = Window::new()?;
        window.studio.rewire(mix::Wire::Bus(0))?;
        let own = brotools_engine::Pan {
            left: 0.,
            right: None,
            center: 0.,
        };
        window.studio.doc.as_mut().unwrap().tracks[0].routing.sends[0].pan = Some(own);
        window.frame(vec![]);
        // A hand rests on a fader of a control surface all the time.
        let id = window.studio.surfaces.ids[0];
        let on = brotools_surface::Target::Track(id);
        let touch = brotools_surface::Event::Touch { on, held: true };
        window.studio.heed(0, touch, true);
        assert!(window.studio.surfaces.holding());
        let pan = |w: &Window| {
            let send = &w.studio.doc.as_ref().unwrap().tracks[0].routing.sends[0];
            send.pan.unwrap().left
        };
        window.send();
        let from = window.knob();
        let mut kept = 0.;
        for escapes in [false, true] {
            window.frame(vec![egui::Event::PointerMoved(from)]);
            window.button(from, true);
            for n in [10., 20., 30.] {
                window.frame(vec![egui::Event::PointerMoved(from + vec2(n, 0.))]);
            }
            window.frame(vec![]);
            assert!(pan(&window) > kept + 0.05, "{}", pan(&window));
            if escapes {
                window.frame(escape());
                assert_eq!(pan(&window), kept);
            }
            window.button(from + vec2(30., 0.), false);
            window.frame(vec![]);
            assert_eq!(pan(&window) == kept, escapes);
            kept = pan(&window);
        }
        Ok(())
    }
    #[test]
    fn a_send_is_given_up_whatever_button_drags_it() -> Result<()> {
        let mut window = Window::new()?;
        window.studio.rewire(mix::Wire::Bus(0))?;
        let own = brotools_engine::Pan {
            left: 0.,
            right: None,
            center: 0.,
        };
        window.studio.doc.as_mut().unwrap().tracks[0].routing.sends[0].pan = Some(own);
        window.frame(vec![]);
        let steps = window.studio.history.done();
        let pan = |w: &Window| {
            let send = &w.studio.doc.as_ref().unwrap().tracks[0].routing.sends[0];
            send.pan.unwrap().left
        };
        let button = |from, pressed| egui::Event::PointerButton {
            pos: from,
            button: egui::PointerButton::Middle,
            pressed,
            modifiers: Default::default(),
        };
        for escapes in [true, false] {
            window.send();
            let from = window.knob();
            window.frame(vec![egui::Event::PointerMoved(from)]);
            window.frame(vec![button(from, true)]);
            for n in [10., 20., 30.] {
                window.frame(vec![egui::Event::PointerMoved(from + vec2(n, 0.))]);
                window.frame(vec![]);
            }
            assert!(pan(&window) > 0.05, "{}", pan(&window));
            assert_eq!(window.studio.history.done(), steps);
            if escapes {
                window.frame(escape());
                assert_eq!(pan(&window), 0.);
            }
            window.frame(vec![button(from, false)]);
            window.frame(vec![]);
        }
        assert_eq!(window.studio.history.done(), steps + 1);
        Ok(())
    }
    #[test]
    fn a_drag_is_over_though_another_button_stays_down() -> Result<()> {
        use egui::PointerButton::{Middle, Primary};
        let mut window = Window::new()?;
        window.studio.rewire(mix::Wire::Bus(0))?;
        let own = brotools_engine::Pan {
            left: 0.,
            right: None,
            center: 0.,
        };
        window.studio.doc.as_mut().unwrap().tracks[0].routing.sends[0].pan = Some(own);
        window.frame(vec![]);
        let steps = window.studio.history.done();
        let pan = |w: &Window| {
            let send = &w.studio.doc.as_ref().unwrap().tracks[0].routing.sends[0];
            send.pan.unwrap().left
        };
        window.send();
        let from = window.knob();
        let press = |pos, button, pressed| {
            vec![egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: Default::default(),
            }]
        };
        let to = from + vec2(30., 0.);
        let mut places = vec![];
        for step in 1..=2 {
            window.frame(vec![egui::Event::PointerMoved(from)]);
            window.frame(press(from, Primary, true));
            for n in [10., 20., 30.] {
                window.frame(vec![egui::Event::PointerMoved(from + vec2(n, 0.))]);
            }
            if step == 1 {
                window.frame(press(to, Middle, true));
            }
            window.frame(press(to, Primary, false));
            window.frame(vec![]);
            assert_eq!(window.studio.history.done(), steps + step);
            places.push(pan(&window));
        }
        assert!(
            0.05 < places[0] && places[0] + 0.05 < places[1],
            "{places:?}"
        );
        window.studio.run(Action::Undo(false))?;
        assert_eq!(pan(&window), places[0]);
        Ok(())
    }
    /// The window of a send on the first track, and the place on its level where
    /// this part of the way is.
    fn send_menu() -> Result<(Window, impl Fn(f32) -> Pos2)> {
        let mut window = Window::new()?;
        window.studio.rewire(mix::Wire::Bus(0))?;
        window.frame(vec![]);
        window.send();
        let (low, high) = (window.cap(0.), window.cap(1.));
        Ok((window, move |part| low.lerp(high, part)))
    }
    fn level(window: &Window) -> f32 {
        let doc = window.studio.doc.as_ref().unwrap();
        doc.tracks[0].routing.sends[0].gain
    }
    fn primary(pos: Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        }
    }
    #[test]
    fn a_drag_may_begin_in_the_frame_in_which_the_last_one_ends() -> Result<()> {
        for escapes in [true, false] {
            let (mut window, at) = send_menu()?;
            let steps = window.studio.history.done();
            let to = |part| egui::Event::PointerMoved(at(part));
            window.frame(vec![to(0.3)]);
            window.frame(vec![primary(at(0.3), true)]);
            window.frame(vec![to(0.4)]);
            let first = level(&window);
            assert_eq!(window.studio.history.done(), steps);
            window.frame(vec![
                primary(at(0.4), false),
                to(0.6),
                primary(at(0.6), true),
            ]);
            // The toolkit moves nothing with the new press yet.
            assert_eq!(level(&window), first);
            assert_eq!(window.studio.history.done(), steps + 1);
            window.frame(vec![to(0.8)]);
            assert!(level(&window) > first);
            assert_eq!(window.studio.history.done(), steps + 1);
            if escapes {
                window.frame(escape());
                assert_eq!(level(&window), first);
            }
            window.frame(vec![primary(at(0.8), false)]);
            window.frame(vec![]);
            let more = usize::from(!escapes);
            assert_eq!(window.studio.history.done(), steps + 1 + more);
        }
        Ok(())
    }
    #[test]
    fn escape_after_a_drag_leaves_the_send() -> Result<()> {
        let (mut window, at) = send_menu()?;
        let steps = window.studio.history.done();
        window.frame(vec![egui::Event::PointerMoved(at(0.3))]);
        window.frame(vec![primary(at(0.3), true)]);
        window.frame(vec![egui::Event::PointerMoved(at(0.4))]);
        let moved = level(&window);
        let mut both = vec![primary(at(0.4), false)];
        both.extend(escape());
        window.frame(both);
        window.frame(vec![]);
        assert_eq!(level(&window), moved);
        assert_eq!(window.studio.history.done(), steps + 1);
        Ok(())
    }
    #[test]
    fn a_held_send_does_not_set_again_what_undo_took_back() -> Result<()> {
        for key in [false, true] {
            let (mut window, at) = send_menu()?;
            let was = level(&window);
            let to = |part| egui::Event::PointerMoved(at(part));
            window.frame(vec![to(0.3)]);
            window.frame(vec![primary(at(0.3), true)]);
            window.frame(vec![to(0.4)]);
            let moved = level(&window);
            assert_ne!(moved, was);
            if key {
                window.frame(vec![egui::Event::Key {
                    key: egui::Key::Z,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::COMMAND,
                }]);
            } else {
                window.studio.run(Action::Undo(false))?;
            }
            for part in [0.4, 0.5, 0.6] {
                window.frame(vec![to(part)]);
                assert_eq!(level(&window), was, "{key} {part}");
            }
            window.frame(escape());
            window.frame(vec![primary(at(0.6), false)]);
            window.frame(vec![]);
            assert_eq!(level(&window), was);
            window.studio.run(Action::Undo(true))?;
            assert_eq!(level(&window), moved);
        }
        Ok(())
    }
    #[test]
    fn undo_holds_back_only_what_the_mouse_drags() -> Result<()> {
        let (mut window, at) = send_menu()?;
        let to = |part| egui::Event::PointerMoved(at(part));
        window.frame(vec![to(0.3)]);
        window.frame(vec![primary(at(0.3), true)]);
        window.frame(vec![to(0.4)]);
        window.studio.run(Action::Undo(false))?;
        // A control surface goes on in the same moment.
        let mut other = window.studio.doc.as_ref().unwrap().tracks[1].clone();
        other.mute = true;
        window.studio.answer(1, tracks::Ask::Mix(Box::new(other)));
        window.frame(vec![primary(at(0.4), false)]);
        window.frame(vec![]);
        assert!(window.studio.doc.as_ref().unwrap().tracks[1].mute);
        // Without a drag, the mouse goes on at once too.
        for part in [0.3, 0.5] {
            window.frame(vec![to(part)]);
            window.frame(vec![primary(at(part), true)]);
            window.frame(vec![to(part + 0.1)]);
            window.frame(vec![primary(at(part + 0.1), false)]);
            window.frame(vec![]);
        }
        let unity = at(0.1);
        let alt = |w: &mut Window, events| {
            w.run(events, egui::Modifiers::ALT);
        };
        window.frame(vec![egui::Event::PointerMoved(unity)]);
        window.studio.run(Action::Undo(false))?;
        assert_ne!(level(&window), 1.);
        let both = [true, false].map(|pressed| egui::Event::PointerButton {
            pos: unity,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::ALT,
        });
        alt(&mut window, both.into());
        window.frame(vec![]);
        assert_eq!(level(&window), 1.);
        Ok(())
    }
    #[test]
    fn escape_gives_up_a_send_whose_window_is_gone() -> Result<()> {
        let (mut window, at) = send_menu()?;
        let (steps, was) = (window.studio.history.done(), level(&window));
        window.frame(vec![egui::Event::PointerMoved(at(0.3))]);
        window.frame(vec![primary(at(0.3), true)]);
        window.frame(vec![egui::Event::PointerMoved(at(0.4))]);
        assert_ne!(level(&window), was);
        window.studio.sends.clear();
        window.frame(vec![]);
        window.frame(vec![]);
        assert_ne!(level(&window), was);
        assert_eq!(window.studio.history.done(), steps);
        window.frame(escape());
        assert_eq!(level(&window), was);
        window.frame(vec![primary(at(0.4), false)]);
        window.frame(vec![]);
        assert_eq!((window.studio.history.done(), level(&window)), (steps, was));
        Ok(())
    }
    #[test]
    fn the_pan_of_a_send_is_turned_in_its_window() -> Result<()> {
        let mut window = Window::new()?;
        window.studio.rewire(mix::Wire::Bus(0))?;
        let own = brotools_engine::Pan {
            left: 0.,
            right: None,
            center: 0.,
        };
        window.studio.doc.as_mut().unwrap().tracks[0].routing.sends[0].pan = Some(own);
        window.frame(vec![]);
        let steps = window.studio.history.done();
        let pan = |w: &Window| {
            let send = &w.studio.doc.as_ref().unwrap().tracks[0].routing.sends[0];
            send.pan.unwrap().left
        };
        for escapes in [true, false] {
            window.send();
            let from = window.knob();
            window.frame(vec![egui::Event::PointerMoved(from)]);
            window.button(from, true);
            for n in [10., 20., 30.] {
                window.frame(vec![egui::Event::PointerMoved(from + vec2(n, 0.))]);
            }
            window.frame(vec![]);
            assert!(pan(&window) > 0.05, "{}", pan(&window));
            assert_eq!(window.studio.history.done(), steps);
            if escapes {
                window.frame(escape());
                assert_eq!(pan(&window), 0.);
            }
            window.button(from + vec2(30., 0.), false);
            window.frame(vec![]);
            assert_eq!(pan(&window) == 0., escapes);
        }
        assert_eq!(window.studio.history.done(), steps + 1);
        // Its automation holds the dial, but not while that is off.
        use brotools_engine::{AutomationMode, PanPoint, Send};
        let point = |frame, left| PanPoint {
            frame,
            left,
            right: None,
            step: false,
        };
        let points = vec![point(0, 0.), point(40_000, 1.)];
        let set = |w: &mut Window| -> Result<()> {
            let mut doc = w.studio.doc.clone().unwrap();
            let send = &mut doc.tracks[0].routing.sends[0];
            (send.pan, send.pan_points) = (Some(own), points.clone().into());
            w.studio
                .refresh(doc, w.studio.path.clone(), w.studio.pool.clone())
        };
        set(&mut window)?;
        let send = |w: &Window| -> Send {
            w.studio.doc.as_ref().unwrap().tracks[0].routing.sends[0].clone()
        };
        for off in [false, true] {
            let mode = match off {
                true => AutomationMode::Off,
                false => AutomationMode::Read,
            };
            window.studio.set_automation(0, mode)?;
            for escapes in [true, false] {
                let before = send(&window);
                window.frame(escape());
                window.send();
                let from = window.knob();
                window.frame(vec![egui::Event::PointerMoved(from)]);
                window.button(from, true);
                for n in [10., 20., 30.] {
                    window.frame(vec![egui::Event::PointerMoved(from + vec2(n, 0.))]);
                }
                window.frame(vec![]);
                let now = send(&window);
                let held = now.still.and_then(|s| s.pan).map(|p| p.left);
                assert_eq!(held.is_some_and(|left| left > 0.05), off);
                if escapes {
                    window.frame(escape());
                    assert_eq!(send(&window), before);
                }
                window.button(from + vec2(30., 0.), false);
                window.frame(vec![]);
                assert_eq!(send(&window) == before, escapes || !off);
            }
        }
        window.studio.set_automation(0, AutomationMode::Read)?;
        let now = send(&window);
        assert!(now.still.is_none() && *now.pan_points == *points);
        Ok(())
    }
    #[test]
    fn escape_in_one_window_is_none_in_another() {
        let ctx = egui::Context::default();
        menus_first(&ctx);
        let id = egui::Id::new("menu");
        let input = |viewport_id, events| egui::RawInput {
            viewport_id,
            viewports: [(viewport_id, Default::default())].into_iter().collect(),
            events,
            ..Default::default()
        };
        let other = || {
            let mut seen = (0, false);
            let from = input(egui::ViewportId::from_hash_of("other"), vec![]);
            let _ = ctx.run(from, |ctx| {
                seen = (ctx.cumulative_pass_nr(), escaped(ctx));
            });
            seen
        };
        // The other window is drawn within this one, as the app does it.
        let show = |events: Vec<egui::Event>, both: bool| {
            let mut seen = ((0, false), (0, false));
            let _ = ctx.run(input(egui::ViewportId::ROOT, events), |ctx| {
                let own = (ctx.cumulative_pass_nr(), escaped(ctx));
                if both {
                    seen.1 = other();
                }
                assert_eq!(escaped(ctx), own.1);
                seen.0 = own;
                let layer = egui::LayerId::background();
                let popup = egui::Popup::new(id, ctx.clone(), Pos2::ZERO, layer);
                popup.open_memory(None).show(|ui| ui.label("Entry"));
            });
            seen
        };
        show(vec![], false);
        egui::Popup::open_id(&ctx, id);
        show(vec![], false);
        let pos = pos2(300., 300.);
        let down = egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        };
        let (own, _) = show(vec![egui::Event::PointerMoved(pos), down], false);
        // Both come to a pass of the same number.
        while other().0 < own.0 {}
        egui::Popup::open_id(&ctx, id);
        let (own, next) = show(escape(), true);
        assert_eq!(own.0, next.0);
        assert!(own.1);
        assert!(!next.1);
        let mark = mark(&ctx);
        assert!(ctx.data(|d| d.get_temp::<Taken>(mark)).is_none());
        let (own, next) = show(vec![], true);
        assert!(!own.1 && !next.1);
    }
    #[test]
    fn escape_closes_a_list_and_keeps_its_dialog() -> Result<()> {
        let mut window = Window::new()?;
        window.studio.choose([0, 1].into());
        window.studio.group_act(groups::Act::New)?;
        window.frame(vec![]);
        let label = window.word("ID:").unwrap();
        window.hit(label + vec2(60., 8.), egui::PointerButton::Primary);
        assert!(window.menu());
        window.frame(escape());
        assert!(!window.menu());
        assert!(window.studio.board.dialog.is_some());
        window.frame(escape());
        assert!(window.studio.board.dialog.is_none());
        // Nor does the dialog go while a mouse button is held on the list, or
        // comes up in the same pass.
        for together in [false, true] {
            window.studio.group_act(groups::Act::New)?;
            window.frame(vec![]);
            let list = window.word("ID:").unwrap() + vec2(60., 8.);
            window.hit(list, egui::PointerButton::Primary);
            assert!(window.menu());
            let entry = list + vec2(0., 30.);
            window.frame(vec![egui::Event::PointerMoved(entry)]);
            window.button(entry, true);
            let mut events = escape();
            if together {
                events.push(egui::Event::PointerButton {
                    pos: entry,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Default::default(),
                });
            }
            window.frame(events);
            assert!(!window.menu());
            assert!(window.studio.board.dialog.is_some());
            if !together {
                window.button(entry, false);
            }
            window.frame(vec![]);
            assert!(window.studio.board.dialog.is_some());
            window.frame(escape());
            assert!(window.studio.board.dialog.is_none());
        }
        Ok(())
    }
    #[test]
    fn escape_gives_up_a_move_or_a_trim() -> Result<()> {
        for (from, to) in [(0.3, 0.6), (0.998, 0.75), (0.002, 0.25)] {
            let mut window = Window::new()?;
            let before = window.clips(0);
            let (from, to) = (window.at(from, 0, 0.7), window.at(to, 0, 0.7));
            let button = |pressed| egui::Event::PointerButton {
                pos: if pressed { from } else { to },
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            window.frame(vec![egui::Event::PointerMoved(from)]);
            window.frame(vec![button(true)]);
            window.frame(vec![egui::Event::PointerMoved(from.lerp(to, 0.5))]);
            window.frame(vec![egui::Event::PointerMoved(to)]);
            assert!(window.studio.drag.is_some());
            window.frame(vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
            }]);
            assert!(window.studio.drag.is_none());
            assert_eq!(window.clips(0), before);
            window.frame(vec![button(false)]);
            window.frame(vec![]);
            assert_eq!(window.clips(0), before);
        }
        Ok(())
    }
    #[test]
    fn clip_hits_follow_native_display_scale_changes() -> Result<()> {
        let mut window = Window::new()?;
        for (scale, track) in [(3., 1), (1., 0), (3., 1)] {
            window.native_scale = Some(scale);
            window.frame(vec![]);
            assert_eq!(window.ctx.pixels_per_point(), scale);
            let at = window.at(0.3, track, 0.7);
            window.hit(at, egui::PointerButton::Primary);
            assert_eq!(window.studio.selection, Some((track, 0)));
        }
        window.studio.mode = Mode::Grid;
        window.studio.grid = brotools_engine::midi::Grid::Eighth;
        window.drag(window.at(0.3, 1, 0.7), window.at(0.53, 1, 0.7));
        assert_eq!(window.clips(1)[0].0, 12_000);
        assert_eq!(window.clips(0)[0].0, 0);
        Ok(())
    }
    #[test]
    fn grabbing_moves_and_the_grid_snaps() -> Result<()> {
        let mut window = Window::new()?;
        window.studio.mode = Mode::Grid;
        window.studio.grid = brotools_engine::midi::Grid::Eighth;
        window.drag(window.at(0.3, 0, 0.7), window.at(0.53, 0, 0.7));
        // An eighth is a quarter of a second at 120 BPM.
        assert_eq!(window.clips(0)[0].0, 12_000);
        Ok(())
    }
}
