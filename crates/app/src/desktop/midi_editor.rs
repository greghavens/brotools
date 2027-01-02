//! The MIDI Editor: notes of several tracks over a keyboard, with lanes for
//! velocities and controllers below. Any number of these windows can be open.
use super::*;
use lanes::{Lane, LaneDid, What};
use midi_edit::{Do, Held, Reach, Spot};
use roll::{Did, Hand, Kit, Pane, Rows, Shape, Value};
use rulers::Bars;
use skin::*;
use std::{collections::BTreeSet, ops::Range};
use tools::Mode;

const LIST_WIDE: f32 = 150.;
const RULER: f32 = tracks::RULER;

/// Everything about MIDI editing that outlives a window.
#[derive(Default)]
pub(super) struct Editors {
    pub open: Vec<Editor>,
    last_dock: BTreeSet<usize>,
    pub properties: Option<usize>,
    pub preview: Option<midi_projection::Preview>,
    next: u64,
    /// What is chosen on the tracks of the Edit window.
    pub edit: Hand,
    /// What the Pencil of the Edit window draws.
    pub shape: Shape,
    /// How long and how loud its notes are.
    pub entry: entry::Entry,
    pub held: Option<Held>,
    pub spot: Option<Spot>,
    /// The insertion point as a tick, and the cursor that stands for it. The
    /// cursor itself cannot leave the session, but new notes may.
    pub mark: Option<(u64, u64)>,
    /// A score that is on its way to a file or a printer.
    pub printing: Option<score_editor::print::Job>,
    /// Notes stay quiet while they are edited, in every window.
    pub silent: bool,
    /// Sounding notes and when they began.
    pub ringing: Vec<(Playback, Instant)>,
    /// What a window asked of the whole session, for when it is back in the
    /// list and follows its tracks.
    pub pending: Option<Action>,
    /// How many notes were sounded.
    pub heard: usize,
    /// How often the user chose tracks, clips or time in the Edit window.
    pub picks: u64,
    /// The window that notes were chosen in last, and how often anything had
    /// been chosen in the Edit window then.
    recent: Option<(u64, Elsewhere)>,
    /// The hand of the Edit window or a whole MIDI Editor is taken out, to work
    /// with it and the session at once.
    pub away: bool,
    /// Where the notes are that an operation changed.
    pub changed: std::cell::RefCell<Option<BTreeSet<roll::Id>>>,
}
/// How often the user chose something in the Edit window: anything but notes,
/// and notes. The program selects a lot by itself, which counts for nothing.
type Elsewhere = (u64, u64);
/// Where the notes of an operation were chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Source {
    Timeline,
    Tracks,
    Window(u64),
}
impl Editors {
    pub fn fresh_id(&mut self) -> u64 {
        self.next += 1;
        self.next - 1
    }
    /// Fade out what still sounds and forget what is over.
    pub fn hush(&mut self) {
        self.sweep();
        for (p, _) in &self.ringing {
            p.ctrl.retire.store(true, Relaxed);
        }
    }
    /// Close the outputs of notes that are over, or that a device never ended.
    pub fn sweep(&mut self) {
        self.ringing.retain(|(p, since)| {
            let over = p.ctrl.done.load(Relaxed) || p.failed();
            !over
                && if p.looping_preview {
                    !p.ctrl.retire.load(Relaxed)
                } else {
                    since.elapsed() < Duration::from_secs(8)
                }
        });
    }
    /// Another session has other tracks.
    pub fn reset(&mut self) {
        self.open.clear();
        self.last_dock.clear();
        self.properties = None;
        self.edit.let_go();
        self.recent = None;
        self.changed.take();
        self.held = None;
        self.spot = None;
        self.mark = None;
        self.hush();
    }
    /// Where new material goes.
    pub fn insertion(&self, cursor: u64, bars: &Bars) -> u64 {
        self.exact(cursor, bars)
            .unwrap_or_else(|| bars.tick(cursor))
    }
    /// The tick the cursor was sent to, if it still stands for that. It can be
    /// behind the end of the session, where the cursor cannot go.
    pub fn exact(&self, cursor: u64, bars: &Bars) -> Option<u64> {
        let (tick, at) = self.mark?;
        (at == cursor && bars.frame(tick) >= cursor).then_some(tick)
    }
    /// The exact tick is lost with any other move of the cursor, even if that
    /// comes back later.
    pub fn leave_mark(&mut self, cursor: u64) {
        self.mark = self.mark.filter(|m| m.1 == cursor);
    }
    /// Tracks went to other places.
    pub fn follow(&mut self, places: &[Option<usize>]) {
        if places.iter().enumerate().all(|(i, p)| *p == Some(i)) {
            return;
        }
        let to = |i: &usize| places.get(*i).copied().flatten();
        self.last_dock = self.last_dock.iter().filter_map(to).collect();
        self.properties = self.properties.as_ref().and_then(to);
        for ed in &mut self.open {
            ed.shown = ed.shown.iter().filter_map(to).collect();
            ed.pencil = ed.pencil.iter().filter_map(to).collect();
            ed.lanes.retain_mut(|lane| match &mut lane.what {
                What::Velocity => true,
                What::Values(t, ..) => to(t).map(|n| *t = n).is_some(),
            });
            ed.hand.let_go();
        }
        self.edit.let_go();
        self.held = None;
        self.spot = None;
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Tint {
    #[default]
    None,
    Velocity,
    Track,
}
#[derive(Clone, Copy, Default, PartialEq)]
enum Scrolling {
    No,
    After,
    #[default]
    Page,
    Continuous,
    Center,
    Follow,
}
impl Scrolling {
    fn resolve(self, mode: scrolling::Mode) -> Self {
        use scrolling::Mode;
        if self != Self::Follow {
            return self;
        }
        match mode {
            Mode::Still => Self::No,
            Mode::After => Self::After,
            Mode::Page => Self::Page,
            Mode::Continuous => Self::Continuous,
            Mode::Center => Self::Center,
        }
    }
}

/// One group of controls in its toolbar.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Part {
    Switches,
    Notation,
    Tools,
    Modes,
    Grid,
    Quantize,
    Cursor,
    Selection,
    Input,
}
const fn group(
    part: Part,
    id: &'static str,
    choice: Option<(&'static str, bool)>,
) -> arrange::Group<Part> {
    arrange::Group { part, id, choice }
}
pub(super) const GROUPS: &[arrange::Group<Part>] = &[
    group(Part::Switches, "switches", None),
    group(Part::Notation, "notation", None),
    group(Part::Tools, "tools", None),
    group(Part::Modes, "modes", None),
    group(Part::Grid, "grid", None),
    group(
        Part::Quantize,
        "quantize",
        Some(("Quantize Controls", false)),
    ),
    group(Part::Cursor, "cursor", None),
    group(
        Part::Selection,
        "selection",
        Some(("Selection Display", false)),
    ),
    group(Part::Input, "input", Some(("MIDI Input Display", false))),
];
type Layout = arrange::Arrangement<Part>;
/// The height of a row of the toolbar.
const HIGH: f32 = 37.;
/// Where the groups go in a window of this width.
pub(super) fn places(layout: &Layout, wide: f32, expanded: bool) -> arrange::Places {
    let size = |part| match part {
        Part::Switches => 106.,
        Part::Notation => 46.,
        Part::Tools if expanded => 457.,
        Part::Tools => 286.,
        Part::Modes => 117.,
        Part::Grid => 165.,
        Part::Quantize => quantize_bar::LONG,
        Part::Cursor => 156.,
        Part::Selection => 258.,
        Part::Input => 185.,
    };
    // The last two buttons keep their corner.
    layout.places(wide - 44., HIGH, |p| (size(p), 0.))
}
pub(super) struct Editor {
    pub id: u64,
    docked: bool,
    dock_focus: bool,
    /// Follows the Edit window. Only one window does.
    pub target: bool,
    pub shown: BTreeSet<usize>,
    pub pencil: BTreeSet<usize>,
    pub hand: Hand,
    pub kit: Kit,
    scrub: Option<Vec<roll::Id>>,
    pub shape: Shape,
    pub mode: Mode,
    pub grid: Value,
    pub entry: entry::Entry,
    /// The first tick in view, and the width of a quarter note.
    from: f64,
    wide: f32,
    /// Rows above the view, and the height of one.
    top: f32,
    high: f32,
    pub focus: bool,
    tint: Tint,
    flats: bool,
    lines: bool,
    pub lanes: Vec<Lane>,
    show_lanes: bool,
    list: bool,
    expanded: bool,
    both_steps: bool,
    show_nudge: bool,
    grip: arrange::Grip,
    pitch_names: bool,
    key_names: bool,
    velocities: bool,
    above: bool,
    scrolling: Scrolling,
    /// Bring the first notes into view.
    fresh: bool,
    /// The Edit window's view when it was last followed.
    seen: Option<(f32, f64)>,
    played: bool,
    /// The last turn of the hand that was noted.
    turned: u64,
    /// Where time was taken hold of on the ruler.
    ruled: Option<u64>,
    /// The Timeline selection as that began.
    timed: Range<u64>,
    pub hover: Option<(u64, u8)>,
    /// Preserve the roll zoom while the MIDI window displays notation.
    roll_width: Option<f32>,
    /// Whether this is the dedicated Score Editor window.
    pub score: bool,
    /// Those pages, unless they are being drawn.
    pub sheet: Option<Box<score_editor::Sheet>>,
}
impl Editor {
    /// How large the pages of a score are.
    pub fn scale(&self) -> f32 {
        (self.wide / 45.).clamp(0.4, 5.)
    }
    pub fn magnify(&mut self, by: f32) {
        self.wide = (self.scale() * by).clamp(0.4, 5.) * 45.;
    }
    /// Whether the view goes along with playback.
    pub fn follows(&self) -> bool {
        matches!(self.scrolling, Scrolling::Page | Scrolling::Continuous)
    }
    pub(super) fn new(id: u64, track: usize) -> Self {
        Self {
            id,
            docked: false,
            dock_focus: false,
            target: true,
            shown: BTreeSet::from([track]),
            pencil: BTreeSet::from([track]),
            hand: Hand::default(),
            kit: Kit::Smart,
            scrub: None,
            shape: Shape::Free,
            mode: Mode::Grid,
            grid: Value::new(16),
            entry: entry::Entry::default(),
            from: 0.,
            wide: 60.,
            top: 0.,
            high: 12.,
            focus: false,
            tint: Tint::None,
            flats: false,
            lines: true,
            lanes: vec![Lane::new(What::Velocity)],
            show_lanes: true,
            list: true,
            expanded: true,
            both_steps: false,
            show_nudge: false,
            grip: arrange::Grip::default(),
            pitch_names: false,
            key_names: false,
            velocities: false,
            above: false,
            scrolling: Scrolling::Page,
            fresh: true,
            seen: None,
            played: false,
            turned: 0,
            ruled: None,
            timed: 0..0,
            hover: None,
            score: false,
            roll_width: None,
            sheet: None,
        }
    }
    /// The pencil only writes on tracks in view.
    fn settle(&mut self) {
        self.pencil.retain(|t| self.shown.contains(t));
        if self.shown.len() == 1 {
            self.pencil.clone_from(&self.shown);
        }
    }
    /// The same view in a window of its own.
    fn twin(&self, id: u64) -> Self {
        Self {
            shown: self.shown.clone(),
            pencil: self.pencil.clone(),
            lanes: self.lanes.clone(),
            from: self.from,
            wide: self.wide,
            top: self.top,
            high: self.high,
            target: false,
            fresh: false,
            ..Self::new(id, 0)
        }
    }
}

/// What a window asks of the program around it.
#[derive(Clone, Copy)]
enum Insert {
    Key,
    Meter,
    Chord,
    Ruler,
    Track,
}
enum Ask {
    Insert(Insert),
    Operations,
    Properties,
    PlaybackValues,
    Events,
    Score,
    Notation,
    Dock,
    Twin,
    Target,
    Command(Do),
    Arm,
    Solo,
    Mute,
}

impl Studio {
    /// Show a track in the window that follows the Edit window.
    /// Opens the window that follows the Edit window, or closes it, or the same with
    /// the Score Editor.
    pub(super) fn turn_midi_editor(&mut self, score: bool) {
        let own = |e: &Editor| if score { e.score } else { e.target };
        if let Some(at) = self.editors.open.iter().position(own) {
            self.editors.open.remove(at);
        } else if let Some(track) = self.midi_track() {
            match score {
                true => self.open_score_editor(track),
                false => self.open_midi_editor(track),
            }
        } else {
            self.status = "Error · Choose a MIDI or instrument track first.".into();
        }
    }
    pub(super) fn toggle_dock(&mut self) {
        if let Some(n) = self.editors.open.iter().position(|ed| ed.docked) {
            let ed = self.editors.open.remove(n);
            self.editors.last_dock = ed.shown;
            if self
                .editors
                .spot
                .as_ref()
                .is_some_and(|s| s.owner == Some(ed.id))
            {
                self.editors.spot = None;
            }
        } else if let Some(t) = self.midi_track() {
            let shown = std::mem::take(&mut self.editors.last_dock);
            self.dock_midi(shown);
            if !self.dock_open() {
                self.dock_midi([t].into());
            }
        }
    }
    pub(super) fn dock_open(&self) -> bool {
        self.editors.open.iter().any(|e| e.docked)
    }
    pub(super) fn dock_midi(&mut self, shown: BTreeSet<usize>) {
        let Some(doc) = &self.doc else { return };
        let shown = shown
            .into_iter()
            .filter(|&t| doc.tracks.get(t).is_some_and(|t| t.midi.is_some()))
            .collect::<BTreeSet<_>>();
        let Some(&first) = shown.first() else { return };
        self.view = mix::View::Edit;
        if let Some(ed) = self.editors.open.iter_mut().find(|e| e.docked) {
            if ed.shown != shown {
                ed.hand.let_go();
                ed.shown = shown;
                ed.pencil = [first].into();
                ed.fresh = true;
            }
            return;
        }
        let mut ed = Editor::new(self.editors.fresh_id(), first);
        ed.docked = true;
        ed.target = false;
        ed.shown = shown;
        self.editors.open.push(ed);
    }
    pub(super) fn dock_focused(&self) -> bool {
        self.view == mix::View::Edit
            && self
                .editors
                .open
                .iter()
                .any(|ed| ed.docked && ed.dock_focus)
    }
    pub(super) fn dock_panel(&mut self, ctx: &egui::Context, free: bool) {
        let Some(n) = self.editors.open.iter().position(|e| e.docked) else {
            return;
        };
        let mut ed = self.editors.open.remove(n);
        let mut close = false;
        let mut visible = false;
        self.editors.away = true;
        let max = (ctx.available_rect().height() * 0.75).max(50.);
        let panel = egui::TopBottomPanel::bottom("docked MIDI editor")
            .frame(egui::Frame::NONE.fill(LIST))
            .resizable(true)
            .default_height(300_f32.min(max))
            .height_range(150_f32.min(max)..=max)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.strong("MIDI Editor");
                    close = ui.small_button("Close").clicked();
                });
                if ui.available_height() >= 140. && ui.available_width() >= 340. {
                    visible = true;
                    ui.add_enabled_ui(free, |ui| self.midi_editor(ui, &mut ed));
                } else {
                    ui.label("Enlarge this panel to edit notes.");
                    ed.dock_focus = false;
                }
            });
        ed.dock_focus = visible
            && free
            && ctx.input(|i| {
                if !i.focused || i.key_pressed(egui::Key::Tab) {
                    return false;
                }
                if i.pointer.any_pressed() {
                    return i
                        .pointer
                        .interact_pos()
                        .is_some_and(|p| panel.response.rect.contains(p));
                }
                ed.dock_focus
            });
        if ctx.wants_keyboard_input() {
            ed.dock_focus = false;
        }
        if free && ed.dock_focus && !ctx.wants_keyboard_input() {
            if let Some(action) = ctx.input_mut(window::tape_key) {
                self.editors.pending = Some(action);
            } else if ctx.input(|i| {
                window::struck(i, egui::Key::Equals).is_some_and(|m| start::exact(m, start::START))
            }) {
                close = true;
            } else {
                self.midi_editor_keys(ctx, &mut ed);
            }
        }
        self.editors.away = false;
        self.note_turn(&mut ed);
        if close {
            self.editors.last_dock = ed.shown;
            if self
                .editors
                .spot
                .as_ref()
                .is_some_and(|s| s.owner == Some(ed.id))
            {
                self.editors.spot = None;
            }
        } else if self.doc.is_some() {
            self.editors.open.insert(n.min(self.editors.open.len()), ed);
        }
        if let Some(action) = self.editors.pending.take() {
            self.window_key(action, free);
        }
    }
    pub(super) fn open_midi_editor(&mut self, track: usize) {
        let known = |d: &Session| d.tracks.get(track).is_some_and(|t| t.midi.is_some());
        if !self.doc.as_ref().is_some_and(known) {
            self.status = "Error · Choose a MIDI or instrument track first.".into();
            return;
        }
        if let Some(ed) = self.editors.open.iter_mut().find(|e| e.target) {
            if !ed.shown.contains(&track) {
                ed.shown = BTreeSet::from([track]);
                ed.pencil = ed.shown.clone();
                ed.lanes = vec![Lane::new(What::Velocity)];
                ed.hand.let_go();
                ed.fresh = true;
            }
            return;
        }
        let id = self.editors.next;
        self.editors.next += 1;
        let ed = Editor::new(id, track);
        self.editors.open.push(ed);
    }
    fn elsewhere(&self) -> Elsewhere {
        (self.editors.picks, self.editors.edit.turn)
    }
    /// Notes that came back in the windows are no new choice there. Those of
    /// this window were the last one.
    pub(super) fn recall_window(&mut self, recent: Option<(u64, bool)>) {
        for ed in &mut self.editors.open {
            ed.turned = ed.hand.turn;
        }
        self.editors.recent = recent.map(|(id, _)| (id, self.elsewhere()));
        if recent.is_some_and(|(_, last)| !last) {
            self.picked();
        }
    }
    /// The window that notes were chosen in last, and whether that was after
    /// anything else.
    pub(super) fn recent_window(&self) -> Option<(u64, bool)> {
        let (id, then) = self.editors.recent.as_ref()?;
        Some((*id, *then == self.elsewhere()))
    }
    /// The user chose tracks, clips or time in the Edit window, the same ones
    /// again included.
    pub(super) fn picked(&mut self) {
        self.editors.picks += 1;
        self.board.sought = None;
        self.clip_list.chosen.clear();
    }
    /// Remember the window that notes were chosen in last.
    pub(super) fn note_turn(&mut self, ed: &mut Editor) {
        let turned = std::mem::replace(&mut ed.turned, ed.hand.turn) != ed.hand.turn;
        if turned && (ed.hand.span.is_some() || !ed.hand.chosen.is_empty()) {
            self.editors.recent = Some((ed.id, self.elsewhere()));
        }
    }
    /// The notes chosen last, in the Edit window or in a MIDI Editor. A range
    /// of the timeline comes without them, and so does time in a MIDI Editor
    /// where no note begins.
    pub(super) fn chosen_notes(&self) -> Option<(Source, BTreeSet<roll::Id>)> {
        let doc = self.doc.as_ref()?;
        let window = self.editors.recent.as_ref().and_then(|(id, then)| {
            let ed = self.editors.open.iter().find(|e| e.id == *id)?;
            let notes = ed.hand.current(doc, &self.score, &list(&ed.shown));
            let last = *then == self.elsewhere();
            let counts = !notes.is_empty() || last && ed.hand.span.is_some();
            counts.then_some((last, Source::Window(*id), notes))
        });
        if let Some((true, source, notes)) = window {
            return Some((source, notes));
        }
        if self.ranged() {
            return Some((Source::Timeline, BTreeSet::new()));
        }
        let hand = &self.editors.edit;
        let notes = hand.current(doc, &self.score, &self.instruments());
        if !notes.is_empty() {
            return Some((Source::Tracks, notes));
        }
        window.map(|(_, source, notes)| (source, notes))
    }
    /// Whether notes were chosen one by one, or in a MIDI Editor, after
    /// anything else in the Edit window.
    pub(super) fn by_hand(&self) -> bool {
        match self.chosen_notes() {
            Some((Source::Tracks, _)) => true,
            Some((Source::Window(_), _)) => {
                let then = self.editors.recent.as_ref().map(|r| &r.1);
                then == Some(&self.elsewhere())
            }
            _ => false,
        }
    }
    /// An operation may move its notes to other places in their tracks. They
    /// stay chosen where they were.
    pub(super) fn keep_chosen(&mut self, source: Source) {
        let Some((notes, doc)) = self.editors.changed.take().zip(self.doc.as_ref()) else {
            return;
        };
        match source {
            Source::Timeline => {}
            Source::Tracks => {
                let tracks = self.instruments();
                self.editors.edit.keep(doc, &self.score, &tracks, notes);
            }
            Source::Window(id) => {
                let mut open = self.editors.open.iter_mut();
                let Some(ed) = open.find(|e| e.id == id) else {
                    return;
                };
                ed.hand.keep(doc, &self.score, &list(&ed.shown), notes);
                ed.turned = ed.hand.turn;
                self.editors.recent = Some((id, self.elsewhere()));
            }
        }
    }
    /// The MIDI Operations window belongs to the Edit window.
    pub(super) fn operations(&mut self, ctx: &egui::Context, page: Option<midi_ops::Page>) {
        self.open_midi_ops(page);
        let root = egui::ViewportId::ROOT;
        ctx.send_viewport_cmd_to(root, egui::ViewportCommand::Focus);
        ctx.request_repaint_of(root);
    }
    /// The chosen track, or the first one with notes.
    pub(super) fn midi_track(&self) -> Option<usize> {
        let doc = self.doc.as_ref()?;
        let midi = |i: &usize| doc.tracks.get(*i).is_some_and(|t| t.midi.is_some());
        let first = (0..doc.tracks.len()).find(midi);
        self.paste_target.filter(midi).or(first)
    }
    /// Every open window. `free` is false while a dialog or a recording holds
    /// the session. Returns whether Space was pressed in one of them then.
    pub(super) fn midi_editors(&mut self, ctx: &egui::Context, free: bool) -> bool {
        let mut space = false;
        if free {
            let mut hand = std::mem::take(&mut self.editors.edit);
            self.editors.away = true;
            self.spot_note(ctx, None, &mut hand);
            self.editors.edit = hand;
            self.editors.away = false;
        }
        // The keys of the Edit window work beside the mixer too.
        self.note_choice();
        let mut n = 0;
        while n < self.editors.open.len() {
            if self.editors.open[n].docked {
                n += 1;
                continue;
            }
            let mut ed = self.editors.open.remove(n);
            let id = ed.id;
            self.editors.away = true;
            let stays = self.midi_window(ctx, &mut ed, free, &mut space);
            self.editors.away = false;
            self.note_turn(&mut ed);
            // Opening another session closes every window at once.
            if stays && self.doc.is_some() {
                self.editors.open.insert(n, ed);
                n += 1;
            }
            // Its edits are steps of their own, whatever the main window shows.
            self.note_choice();
            if self
                .editors
                .spot
                .as_ref()
                .is_some_and(|s| !stays && s.owner == Some(id))
            {
                self.editors.spot = None;
            }
            // Undo can move tracks, which only listed windows hear about.
            if let Some(action) = self.editors.pending.take() {
                space |= self.window_key(action, free);
            }
        }
        if space {
            self.refuse_take(&Action::Play);
        }
        space
    }
    fn midi_window(
        &mut self,
        ctx: &egui::Context,
        ed: &mut Editor,
        free: bool,
        space: &mut bool,
    ) -> bool {
        let name = match self.editors.next {
            0 | 1 => "MIDI Editor".to_owned(),
            _ => format!("MIDI Editor {}", ed.id + 1),
        };
        let name = if ed.score {
            "Score Editor".into()
        } else {
            name
        };
        let mut builder = egui::ViewportBuilder::default()
            .with_title(&name)
            .with_app_id("brotools")
            .with_inner_size([1130., 640.])
            .with_min_inner_size([520., 300.]);
        let level = match ed.above {
            true => egui::WindowLevel::AlwaysOnTop,
            false => egui::WindowLevel::Normal,
        };
        builder = builder.with_window_level(level);
        let id = egui::ViewportId::from_hash_of(("midi editor", ed.id));
        ctx.show_viewport_immediate(id, builder, |ctx, class| {
            if class == egui::ViewportClass::Embedded {
                let mut open = true;
                egui::Window::new(&name)
                    .open(&mut open)
                    .default_size([1130., 640.])
                    .min_size([520., 300.])
                    .show(ctx, |ui| {
                        ui.add_enabled_ui(free, |ui| self.midi_editor(ui, ed));
                    });
                return open;
            }
            start::tell_window(ctx);
            window::float_keys(ctx);
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.fill(LIST))
                .show(ctx, |ui| {
                    ui.add_enabled_ui(free, |ui| self.midi_editor(ui, ed));
                });
            keypad::claim(ctx);
            let key = ctx.input_mut(window::tape_key);
            if key.is_some() {
                self.editors.pending = key;
            } else if free {
                self.midi_editor_keys(ctx, ed);
            } else {
                *space |= ctx.input(|i| i.key_pressed(egui::Key::Space));
            }
            !ctx.input(|i| i.viewport().close_requested())
        })
    }
    /// Keys of a window that has the focus.
    pub(super) fn midi_editor_keys(&mut self, ctx: &egui::Context, ed: &mut Editor) {
        if ctx.wants_keyboard_input() || self.editors.spot.is_some() {
            return;
        }
        use egui::Key;
        if tools::escaped(ctx) {
            let busy = ed.hand.cancel() | ed.lanes.iter_mut().any(Lane::cancel);
            if !busy && !ctx.input(tools::held) {
                ed.hand.let_go();
            }
            return;
        }
        let all = ctx.input(|i| window::struck(i, Key::A));
        let all = all.is_some_and(|m| m.command && !start::is_held(m));
        let any = !ed.hand.chosen.is_empty() || ed.hand.span.is_some();
        if any {
            let moves = ctx.input(|i| {
                i.events
                    .iter()
                    .filter_map(|e| match e {
                        egui::Event::Key {
                            key: key @ (Key::Plus | Key::Minus),
                            physical_key,
                            pressed: true,
                            modifiers,
                            ..
                        } if modifiers.is_none()
                            && (*key == Key::Minus
                                || physical_key.is_none_or(|k| k == Key::Plus)) =>
                        {
                            Some(*key == Key::Plus)
                        }
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            });
            if !moves.is_empty() {
                for later in moves {
                    if !self.midi_command(ed, Do::Nudge(later)) {
                        break;
                    }
                }
                return;
            }
        }
        let act = ctx.input(|i| midi_edit::key_command(i, any));
        if let Some(act) = act.or(all.then_some(Do::All)) {
            if self.midi_command(ed, act) && matches!(act, Do::Copy | Do::Cut) {
                // Paste only arrives while the system's clipboard holds text.
                ctx.copy_text("Bro Tools notes".into());
            }
            return;
        }
        let closes = match ed.score {
            true => start::START | egui::Modifiers::ALT,
            false => start::START,
        };
        let struck = ctx.input(|i| window::struck(i, Key::Equals));
        if struck.is_some_and(|m| start::exact(m, closes)) {
            if !ed.docked {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            return;
        }
        // Save As, as in the main window.
        let saves = |e: &egui::Event| {
            matches!(e, egui::Event::Key { key: Key::S, pressed: true, repeat: false, modifiers, .. }
                if start::exact(*modifiers, egui::Modifiers::COMMAND | start::START))
        };
        if ctx.input(|i| i.events.iter().any(saves)) {
            self.editors.pending = Some(Action::Save(true));
            return;
        }
        ctx.input_mut(start::drop_rest);
        // What counts is what was held with the key, as in the Edit window.
        let (alt, both) = (
            egui::Modifiers::ALT,
            egui::Modifiers::ALT | egui::Modifiers::COMMAND,
        );
        let pressed = |held: egui::Modifiers, own: Key| {
            let hit = |e: &egui::Event| {
                matches!(e, egui::Event::Key { key, pressed: true, modifiers, .. }
                    if *key == own && start::exact(*modifiers, held))
            };
            ctx.input(|i| i.events.iter().any(hit))
        };
        if pressed(both, Key::Num0) {
            self.quantize_now();
            ctx.request_repaint_of(egui::ViewportId::ROOT);
            return;
        }
        if let Some(sheet) = &mut ed.sheet
            && pressed(egui::Modifiers::COMMAND, Key::P)
        {
            sheet.asks[1] = true;
            return;
        }
        let page = [
            (Key::Num0, midi_ops::Page::Quantize),
            (Key::P, midi_ops::Page::Duration),
            (Key::T, midi_ops::Page::Transpose),
        ];
        let page = page.into_iter().find(|p| pressed(alt, p.0)).map(|p| p.1);
        if page.is_some() {
            self.operations(ctx, page);
            return;
        }
        let place = window::place_key(ctx);
        let action = ctx.input(|i| {
            let with = |key| window::struck(i, key).filter(|m| m.command);
            if i.key_pressed(Key::Space) {
                Some(Action::Play)
            } else if let Some(held) = with(Key::Z) {
                Some(Action::Undo(held.shift))
            } else if let Some(held) = with(Key::S) {
                Some(Action::Save(held.shift))
            } else {
                place
            }
        });
        if action.is_some() {
            self.editors.pending = action;
            return;
        }
        let smart = tools::smart(ctx);
        ctx.input(|i| {
            for (key, by) in [(Key::OpenBracket, 0.5), (Key::CloseBracket, 2.)] {
                if window::struck(i, key).is_some_and(|m| m.command) {
                    ed.wide = (ed.wide * by).clamp(0.5, 20_000.);
                }
            }
            for (kit, key) in [
                (Kit::Zoom, Key::F5),
                (Kit::Trim, Key::F6),
                (Kit::Select, Key::F7),
                (Kit::Grab, Key::F8),
                (Kit::Scrub, Key::F9),
                (Kit::Pencil, Key::F10),
            ] {
                // The same key goes through the shapes.
                for _ in 0..window::presses(i, key) {
                    if kit == Kit::Pencil && ed.kit == kit && !self.preferences.tool_lock {
                        ed.shape = ed.shape.next();
                    }
                    ed.kit = kit;
                }
            }
            if smart {
                ed.kit = Kit::Smart;
            }
            for (mode, .., key) in Mode::ALL {
                if window::struck(i, key).is_some_and(|m| m.is_none()) {
                    ed.mode = mode;
                }
            }
        });
    }
    fn midi_command(&mut self, ed: &mut Editor, act: Do) -> bool {
        // The track list may have changed in this very frame.
        ed.settle();
        let (tracks, pencil) = (list(&ed.shown), list(&ed.pencil));
        let keys = self.keys(ed);
        let reach = Reach {
            tracks: &tracks,
            pencil: &pencil,
            grid: ed.grid,
            keys: &keys,
        };
        self.note_command(&mut ed.hand, &reach, act)
    }
    /// The rows of a window, highest first.
    fn keys(&self, ed: &Editor) -> Vec<u8> {
        if ed.focus {
            let notes = ed.shown.iter().filter_map(|t| self.score.notes.get(*t));
            let used: BTreeSet<u8> = notes.flatten().map(|n| n.key).collect();
            if !used.is_empty() {
                return used.into_iter().rev().collect();
            }
        }
        (0..128).rev().collect()
    }

    /// The whole window.
    pub(super) fn midi_editor(&mut self, ui: &mut egui::Ui, ed: &mut Editor) {
        let Some(doc) = &self.doc else { return };
        ed.shown
            .retain(|t| doc.tracks.get(*t).is_some_and(|t| t.midi.is_some()));
        ed.settle();
        // Lanes of hidden tracks come back with them.
        for lane in ed.lanes.iter_mut().filter(|l| !l.shown(&ed.shown)) {
            lane.cancel();
        }
        ed.hand.watch(doc);
        ed.hand.fill(doc, &self.score, &list(&ed.shown));
        let (all, _) = ui.allocate_exact_size(ui.available_size(), egui::Sense::hover());
        ui.painter().rect_filled(all, 0., BG);
        let mut asked = None;
        let bar = self.midi_toolbar(ui, all, ed, &mut asked);
        let message = self
            .status
            .starts_with("Error")
            .then(|| self.status.clone());
        let foot = if message.is_some() { 18. } else { 0. };
        let all = Rect::from_min_max(pos2(all.left(), bar), all.max - vec2(0., foot));
        if let Some(words) = message {
            let place = Rect::from_min_size(all.left_bottom(), vec2(all.width(), foot));
            ui.painter().rect_filled(place, 0., PANEL);
            let at = place.left_center() + vec2(6., 0.);
            let p = ui.painter_at(place);
            p.text(
                at,
                Align2::LEFT_CENTER,
                words,
                FontId::proportional(11.),
                RED,
            );
        }
        let mut body = all;
        if ed.list {
            let place = all.with_max_x(all.left() + LIST_WIDE);
            self.midi_tracks(ui, place, ed);
            body.min.x = place.right() + 4.;
        }
        if ed.sheet.is_some() {
            let any = !ed.hand.chosen.is_empty();
            let holds = self.editors.held.is_some();
            let unmute = self.notes_muted(ed);
            let mut menu = |ui: &mut egui::Ui, ed: &mut Editor| {
                notes_menu(ui, ed, any, holds, unmute, &mut asked);
            };
            self.score_body(ui, body, ed, &mut menu);
        } else {
            self.midi_body(ui, body, ed, &mut asked);
        }
        let mut hand = std::mem::take(&mut ed.hand);
        self.spot_note(ui.ctx(), Some(ed.id), &mut hand);
        ed.hand = hand;
        match asked {
            Some(Ask::Insert(kind)) => self.insert_from_notes(ed, kind),
            Some(Ask::PlaybackValues) => {
                if let Some(&track) = ed.pencil.first().or(ed.shown.first()) {
                    self.preview_midi(track);
                }
            }
            Some(Ask::Properties) => {
                self.editors.properties = ed.pencil.first().or(ed.shown.first()).copied()
            }
            Some(Ask::Operations) => self.operations(ui.ctx(), None),
            Some(Ask::Events) => self.open_event_list(ed.pencil.first().copied()),
            Some(Ask::Dock) => self.dock_midi(ed.shown.clone()),
            Some(Ask::Notation) => {
                if !ed.score {
                    if let Some(wide) = ed.roll_width.take() {
                        ed.sheet = None;
                        ed.wide = wide;
                    } else {
                        ed.roll_width = Some(ed.wide);
                        ed.sheet = Some(Box::default());
                        ed.wide = 45.;
                    }
                }
            }
            Some(Ask::Twin) => {
                let id = self.editors.next;
                self.editors.next += 1;
                let mut twin = ed.twin(id);
                (twin.grid, twin.entry) = (ed.grid, ed.entry);
                self.editors.open.push(twin);
            }
            // The Score Editor shows its own tracks.
            Some(Ask::Target) if ed.docked => {}
            Some(Ask::Target | Ask::Score) if ed.score => {}
            Some(Ask::Score) => {
                let shown = ed.pencil.first().copied();
                shown.into_iter().for_each(|t| self.open_score_editor(t));
            }
            Some(Ask::Target) => {
                ed.target = !ed.target;
                ed.seen = None;
                if ed.target {
                    self.editors.open.iter_mut().for_each(|e| e.target = false);
                }
            }
            Some(Ask::Command(act)) => _ = self.midi_command(ed, act),
            Some(Ask::Arm) => {
                if let Err(err) = self.arm_editor(&ed.shown) {
                    self.status = format!("Error · {err}");
                }
            }
            Some(Ask::Solo) => self.midi_solo(&ed.shown),
            Some(Ask::Mute) => {
                let mute = !self.muted(&ed.shown).0;
                let all = |d: &mut Session| {
                    let shown = d.tracks.iter_mut().enumerate();
                    let shown = shown.filter(|(t, _)| ed.shown.contains(t));
                    shown.for_each(|(_, t)| t.mute = mute);
                    Ok(())
                };
                if let Err(e) = self.press_mutes(mute, all) {
                    self.status = format!("Error · {e}");
                }
                self.commit_pending_mix();
            }
            None => {}
        }
    }
    /// Whether all, and whether any, of the tracks are soloed.
    fn soloed(&self, shown: &BTreeSet<usize>) -> (bool, bool) {
        let mut on = shown.iter().map(|t| self.solo.has(*t));
        (!shown.is_empty() && on.clone().all(|s| s), on.any(|s| s))
    }
    fn insert_from_notes(&mut self, ed: &Editor, kind: Insert) {
        let Some(doc) = &self.doc else { return };
        let bars = Bars::new(doc, &self.score);
        let cursor = self.insertion();
        let tick = self.editors.exact(cursor, &bars);
        let frame = tick.map_or(cursor, |t| bars.frame(t));
        match kind {
            Insert::Key | Insert::Chord => self.harmony_at(matches!(kind, Insert::Chord), tick),
            Insert::Meter => self.meter_at(frame),
            Insert::Ruler => self.marker_at(frame, None),
            Insert::Track => {
                let focused = self
                    .paste_target
                    .filter(|i| ed.pencil.contains(i))
                    .or_else(|| ed.pencil.first().copied());
                let Some(track) = focused
                    .and_then(|i| doc.tracks.get(i))
                    .filter(|t| !t.props.aside)
                else {
                    self.status = "Choose a pencil track first".into();
                    return;
                };
                self.marker_at(frame, Some(track.name.clone()));
            }
        }
    }
    fn notes_muted(&self, ed: &Editor) -> bool {
        let Some(doc) = &self.doc else { return false };
        !ed.hand.chosen.is_empty()
            && ed
                .hand
                .chosen
                .iter()
                .all(|&(t, on)| roll::events(doc, t).get(on).is_some_and(|e| e.muted()))
    }
    fn muted(&self, shown: &BTreeSet<usize>) -> (bool, bool) {
        let Some(doc) = &self.doc else {
            return (false, false);
        };
        let mut on = shown.iter().map(|t| self.riding.mute(doc, *t, self.cursor));
        (!shown.is_empty() && on.clone().all(|s| s), on.any(|s| s))
    }
    fn midi_solo(&mut self, shown: &BTreeSet<usize>) {
        let Some(doc) = &self.doc else { return };
        let all = self.soloed(shown).0;
        // These belong together, so one must not cancel the other.
        let alone = std::mem::take(&mut self.solo.alone);
        if alone && !all {
            self.solo.clear();
        }
        for &t in shown {
            if self.solo.has(t) == all {
                self.solo.press(doc, t, solo::Press::Toggle);
            }
        }
        self.solo.alone = alone;
        self.mix();
    }

    fn midi_tracks(&mut self, ui: &mut egui::Ui, area: Rect, ed: &mut Editor) {
        let Some(doc) = &self.doc else { return };
        let p = ui.painter();
        p.rect_filled(area.with_max_x(area.right() + 4.), 0., BAR);
        let head = Rect::from_min_size(area.min, vec2(area.width(), 18.));
        p.rect_filled(head, 0., FACE);
        text(
            ui,
            head.left_center() + vec2(6., 0.),
            Align2::LEFT_CENTER,
            10.,
            HEAD,
            "TRACKS",
        );
        let place = Rect::from_min_size(head.min + vec2(52., 0.), vec2(98., 18.));
        let tab = ui.interact(place, ui.id().with("operations"), egui::Sense::click());
        let dim = LABEL.gamma_multiply(0.4);
        text(
            ui,
            place.center(),
            Align2::CENTER_CENTER,
            10.,
            dim,
            "MIDI OPERATIONS",
        );
        let tab = tab.on_hover_text("Open the MIDI Operations window");
        let operate = tab.clicked();
        let list_area = Rect::from_min_max(head.left_bottom(), area.max);
        let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(list_area));
        inner.set_clip_rect(list_area);
        inner.push_id("midi tracks", |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.;
                    let midi: Vec<usize> = (0..doc.tracks.len())
                        .filter(|t| doc.tracks[*t].midi.is_some())
                        .collect();
                    let m = ui.input(|i| i.modifiers);
                    for &t in &midi {
                        let size = vec2(ui.available_width(), 16.);
                        let (row, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                        let track = &doc.tracks[t];
                        let shown = ed.shown.contains(&t);
                        let dot = Rect::from_min_size(row.min, vec2(14., 16.));
                        let press =
                            ui.interact(dot, ui.id().with(("show", t)), egui::Sense::click());
                        press.widget_info(|| {
                            let name = format!("Show {}", track.name);
                            egui::WidgetInfo::selected(
                                egui::WidgetType::Checkbox,
                                true,
                                shown,
                                name,
                            )
                        });
                        icons::mark(ui, dot, if shown { "show-dot" } else { "hide-dot" }, LABEL);
                        if press.clicked() {
                            match (m.alt, shown) {
                                (true, true) => ed.shown.clear(),
                                (true, false) => ed.shown = midi.iter().copied().collect(),
                                (_, true) => _ = ed.shown.remove(&t),
                                _ => _ = ed.shown.insert(t),
                            }
                            ed.hand.let_go();
                        }
                        let strip = Rect::from_min_size(row.min + vec2(15., 2.), vec2(4., 12.));
                        ui.painter().rect_filled(strip, 0., tracks::color(doc, t));
                        let icon = Rect::from_min_size(row.min + vec2(21., 0.), vec2(14., 16.));
                        icons::mark(ui, icon, tracks::art(track), LABEL);
                        let ink = if shown {
                            C::WHITE
                        } else {
                            LABEL.gamma_multiply(0.6)
                        };
                        let name =
                            Rect::from_min_max(row.min + vec2(38., 0.), row.max - vec2(18., 0.));
                        ui.painter()
                            .with_clip_rect(name.intersect(ui.clip_rect()))
                            .text(
                                name.left_center(),
                                Align2::LEFT_CENTER,
                                &track.name,
                                FontId::proportional(11.),
                                ink,
                            );
                        let pen = Rect::from_min_max(pos2(row.right() - 18., row.top()), row.max);
                        let press =
                            ui.interact(pen, ui.id().with(("pencil", t)), egui::Sense::click());
                        let on = ed.pencil.contains(&t);
                        press.widget_info(|| {
                            let name = format!("Pencil {}", track.name);
                            egui::WidgetInfo::selected(egui::WidgetType::Checkbox, shown, on, name)
                        });
                        let faint = LABEL.gamma_multiply(0.25);
                        icons::mark(ui, pen, "tool-pencil", if on { C::WHITE } else { faint });
                        if press.clicked() && shown {
                            if m.alt {
                                ed.pencil = ed.shown.clone();
                            } else if m.shift {
                                let near = ed.pencil.iter().min_by_key(|p| p.abs_diff(t)).copied();
                                let near = near.unwrap_or(t);
                                let range = near.min(t)..=near.max(t);
                                ed.pencil.extend(ed.shown.range(range));
                            } else if m.command {
                                if !on {
                                    ed.pencil.insert(t);
                                } else if ed.pencil.len() > 1 {
                                    ed.pencil.remove(&t);
                                }
                            } else {
                                ed.pencil = BTreeSet::from([t]);
                            }
                        }
                    }
                });
        });
        if ed.pencil.is_empty() {
            ed.pencil.extend(ed.shown.first());
        }
        if operate {
            self.operations(ui.ctx(), None);
        }
    }

    pub(super) fn midi_playhead_ink(&self) -> C {
        if self
            .tape
            .live
            .as_ref()
            .is_some_and(|pass| pass.records_now())
        {
            C::from_rgb(254, 60, 60)
        } else {
            C::from_rgb(82, 150, 255)
        }
    }
    /// Rulers, keyboard, notes and lanes.
    fn midi_body(
        &mut self,
        ui: &mut egui::Ui,
        area: Rect,
        ed: &mut Editor,
        asked: &mut Option<Ask>,
    ) {
        let keys = self.keys(ed);
        let empty = blank();
        let doc = self.doc.as_ref().unwrap_or(&empty);
        let bars = Bars::new(doc, &self.score);
        let (left, right) = (area.left() + lanes::HEADER + 1., area.right() - GUTTER);
        let foot = area.bottom() - BOTTOM;
        let wide = (right - left).max(20.);
        let ruler = Rect::from_min_max(area.min, pos2(right, area.top() + 4. * RULER));
        let most = ((foot - ruler.bottom()) * 0.6).max(0.);
        let lanes_high = match ed.show_lanes {
            true => {
                let shown = ed.lanes.iter().filter(|l| l.shown(&ed.shown));
                shown.map(|l| l.high).sum::<f32>().min(most)
            }
            false => 0.,
        };
        let notes = Rect::from_min_max(pos2(left, ruler.bottom()), pos2(right, foot - lanes_high));
        // One row of a high zoom at least, and never empty space below.
        let fit = notes.height() / keys.len() as f32;
        ed.high = ed.high.clamp(fit.clamp(3., 40.), 40.);
        if std::mem::take(&mut ed.fresh) {
            let first = ed.shown.iter().filter_map(|t| {
                let n = self.score.notes.get(*t)?.first()?;
                Some((roll::events(doc, *t)[n.on].tick, n.key))
            });
            let key = first.min().map_or(60, |f| f.1);
            let row = keys.iter().position(|k| *k == key).unwrap_or(0);
            ed.top = row as f32 - notes.height() / ed.high / 2.;
        }
        let ppq = bars.ppq() as f32;
        let scrolling = ed.scrolling.resolve(self.scrolling.mode);
        let center = scrolling == Scrolling::Center;
        let live = self.tape.live.is_some();
        let movable = center && self.playback.is_none() && !live && !self.aside;
        let was = ed.from;
        // Follow the Edit window's view, once it moves.
        if ed.target && self.end > 0 {
            let now = (self.zoom, self.scroll);
            if ed.seen.is_some_and(|s| s != now) {
                let visible = self.end as f64 / f64::from(self.zoom);
                let first = (self.end as f64 - visible).max(0.) * self.scroll;
                let ticks = [first, first + visible].map(|f| bars.tick(f as u64) as f64);
                ed.from = ticks[0];
                ed.wide = (f64::from(wide) / (ticks[1] - ticks[0]).max(1.)) as f32 * ppq;
            }
            ed.seen = Some(now);
        }
        let mut led = ed.from - was;
        let pointer = ui.input(|i| i.pointer.latest_pos());
        let over = |r: Rect| pointer.is_some_and(|p| r.contains(p)) && ui.is_enabled();
        if over(area) && ui.ctx().rect_contains_pointer(ui.layer_id(), area) {
            let (scroll, pinch, m) =
                ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta(), i.modifiers));
            let by = match m.alt {
                true => pinch * (scroll.y / 200.).exp(),
                false => pinch,
            };
            if by != 1. {
                let at = pointer.map_or(left, |p| p.x.clamp(left, right)) - left;
                let tick = ed.from + f64::from(at / ed.wide * ppq);
                ed.wide = (ed.wide * by).clamp(0.5, 20_000.);
                ed.from = tick - f64::from(at / ed.wide * ppq);
            } else if !m.alt {
                let by = f64::from(scroll.x / ed.wide * ppq);
                if movable && by != 0. {
                    self.cursor = bars
                        .frame((bars.tick(self.cursor) as f64 - by).round() as u64)
                        .min(self.end);
                } else if !center {
                    ed.from -= by;
                }
                if over(notes.with_min_x(area.left())) {
                    ed.top -= scroll.y / ed.high;
                }
            }
        }
        ed.wide = ed.wide.clamp(0.5, 20_000.);
        let ends = ed.shown.iter().filter_map(|t| roll::events(doc, *t).last());
        let end = ends.map(|e| e.tick).max().unwrap_or(0);
        let span = f64::from(wide / ed.wide * ppq);
        // There is always room behind the last note to write more.
        let whole = if center {
            bars.tick(self.end) as f64 + span
        } else {
            (end as f64 + span * 0.75).max(ed.from + span).max(span)
        };
        let playing = self.playback.is_some() && !self.paused;
        let now = bars.tick(self.cursor) as f64;
        let was = ed.from;
        let mut jumps = false;
        match scrolling {
            Scrolling::Center => ed.from = now - span / 2.,
            Scrolling::Page if playing && !(ed.from..ed.from + span).contains(&now) => {
                ed.from = now;
                jumps = true;
            }
            Scrolling::Continuous if playing => ed.from = now - span / 2.,
            Scrolling::After
                if ed.played && !playing && !(ed.from..ed.from + span).contains(&now) =>
            {
                ed.from = now - span / 2.;
                jumps = true;
            }
            _ => {}
        }
        led += ed.from - was;
        if jumps || led.abs() > span / 2. {
            // A stroke would go on to where the view is now, across all between.
            ed.lanes.iter_mut().for_each(|lane| _ = lane.cancel());
        }
        ed.played = playing;
        if !center {
            ed.from = ed.from.max(0.);
        }
        let rows_in = notes.height() / ed.high;
        ed.top = ed.top.clamp(0., (keys.len() as f32 - rows_in).max(0.));

        let (from, scale) = (ed.from, f64::from(ed.wide / ppq));
        let x = |tick: u64| left + ((tick as f64 - from) * scale).clamp(-1e6, 1e6) as f32;
        let tick = |x: f32| (from + f64::from(x - left) / scale).max(0.).round() as u64;
        let view = tick(left)..tick(right);
        let grid = ed.grid;
        let nearest = |t: u64| grid.snap(t, &bars);
        let gridded = ed.mode == Mode::Grid;
        let free = ui.input(|i| i.modifiers.command);
        let snap = |t: u64| if gridded && !free { nearest(t) } else { t };
        let rows = Rows {
            top: notes.top() - ed.top * ed.high,
            high: ed.high,
            staff: None,
            keys,
        };
        let p = ui.painter_at(notes);
        p.rect_filled(notes, 0., C::from_gray(24));
        for key in &rows.keys {
            let y = rows.y(*key).unwrap_or(0.);
            if y + rows.high < notes.top() || y > notes.bottom() {
                continue;
            }
            let row = Rect::from_x_y_ranges(notes.x_range(), y..=y + rows.high);
            if !roll::black(*key) {
                p.rect_filled(row, 0., C::from_gray(34));
            }
            let line = if key % 12 == 0 { 62 } else { 27 };
            p.hline(row.x_range(), row.bottom(), (1., C::from_gray(line)));
        }
        let least = (7. / scale).ceil().max(1.) as u64;
        let below = Rect::from_min_max(pos2(left, notes.top()), pos2(right, foot));
        let mut lines = Vec::new();
        if ed.lines {
            for (value, gray) in [(grid, 44), (Value::new(4), 58), (Value::new(0), 90)] {
                let every = if value.part == 0 { least * 2 } else { least };
                let all = value.lines(view.clone(), every, &bars);
                lines.extend(all.into_iter().map(|t| (t, C::from_gray(gray))));
            }
            for (at, color) in &lines {
                p.vline(x(*at), notes.y_range(), (1., *color));
            }
        }
        if let Some(span) = &ed.hand.span {
            let place = Rect::from_x_y_ranges(x(span.start)..=x(span.end), notes.y_range());
            p.rect_filled(place, 0., C::from_white_alpha(40));
        }

        let mut did = Vec::new();
        let mut ruled = None;
        let mut timed = None;
        self.midi_rulers(
            ui,
            ruler,
            left,
            view.clone(),
            &x,
            &bars,
            ed,
            |at, stopped, start| {
                ruled = Some((snap(tick(at)), stopped, start));
            },
        );
        // The keyboard sounds its keys.
        let keyboard = Rect::from_min_max(
            pos2(area.left(), notes.top()),
            pos2(left - 1., notes.bottom()),
        );
        self.keyboard(ui, keyboard, &rows, ed, &mut did);

        let shown = list(&ed.shown);
        let pencil = list(&ed.pencil);
        let (tinted, flats) = (ed.tint, ed.flats);
        let order = shown.clone();
        let tint = move |t: usize, v: u8| match tinted {
            Tint::None => {
                let own = tracks::color(doc, t);
                own.gamma_multiply(0.5 + f32::from(v) / 254.).to_opaque()
            }
            Tint::Velocity => {
                let depth = f32::from(v) / 127.;
                let mix = |light: f32, dark: f32| (light + (dark - light) * depth) as u8;
                C::from_rgb(mix(250., 176.), mix(196., 12.), mix(196., 16.))
            }
            Tint::Track => {
                // Sixteen fixed hues, in the order of the track list.
                let n = order.iter().position(|o| *o == t).unwrap_or(0) % 16;
                let hue = (n * 7 % 16) as f32 / 16.;
                egui::ecolor::Hsva::new(hue, 0.62, 0.9, 1.).into()
            }
        };
        let (names, loud) = (ed.pitch_names, ed.velocities);
        let label = |key: u8, velocity: u8| match (names, loud) {
            (true, true) => format!("{} {velocity}", roll::key_name(key, flats)),
            (true, _) => roll::key_name(key, flats),
            (_, true) => velocity.to_string(),
            _ => String::new(),
        };
        let pane = Pane {
            doc,
            score: &self.score,
            bars: &bars,
            area: notes,
            rows: &rows,
            x: &x,
            tick: &tick,
            tracks: &shown,
            pencil: &pencil,
            kit: ed.kit,
            shape: ed.shape,
            snap: gridded.then_some(&nearest),
            room: None,
            line: &|t| {
                let edges = grid.edges(&(t..=t), &bars).unwrap_or_default();
                edges.get(1).map_or(u64::MAX, |l| *l)
            },
            length: ed.entry.length(Some(ed.grid)),
            velocity: ed.entry.velocity,
        };
        let editable = notes.with_min_x(left.max(x(0)));
        let press = ui.interact(
            editable,
            ui.id().with("notes"),
            egui::Sense::click_and_drag(),
        );
        pane.paint(&p, &ed.hand, &tint, &label);
        let mut audition = None;
        if ed.kit == Kit::Scrub {
            if press.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
            }
            if press.is_pointer_button_down_on()
                && ui.input(|i| i.pointer.primary_down() && i.focused)
                && !tools::escaped(ui.ctx())
                && let Some(pos) = press
                    .interact_pointer_pos()
                    .filter(|pos| notes.contains(*pos))
            {
                let at = tick(pos.x);
                let mut active = Vec::new();
                for &t in &shown {
                    if doc.tracks[t].mute || !doc.is_active(t) {
                        continue;
                    }
                    let events = roll::events(doc, t);
                    let sounding = self.score.notes.get(t).into_iter().flatten().filter(|n| {
                        !events[n.on].muted()
                            && events[n.on].tick <= at
                            && n.off.is_some_and(|end| at < events[end].tick)
                    });
                    active.extend(sounding.map(|n| (t, n.on)).take(64 - active.len()));
                    if active.len() == 64 {
                        break;
                    }
                }
                if ed.scrub.as_ref() != Some(&active) {
                    ed.scrub = Some(active.clone());
                    audition = Some(active);
                }
                let line = Stroke::new(1_f32, C::from_rgb(254, 60, 60));
                ui.painter_at(notes).vline(pos.x, notes.y_range(), line);
            } else if ed.scrub.take().is_some() {
                audition = Some(vec![]);
            }
        } else {
            if ed.scrub.take().is_some() {
                audition = Some(vec![]);
            }
            did.extend(ed.hand.touch(ui, &press, &pane, ed.mode == Mode::Spot));
        }
        let (play, line) = if center {
            (
                x(bars.tick(self.cursor)),
                Stroke::new(1_f32, self.midi_playhead_ink()),
            )
        } else {
            (
                x(self.editors.insertion(self.shown_place(), &bars)),
                Stroke::new(1_f32, C::WHITE),
            )
        };
        ui.painter_at(below).vline(play, below.y_range(), line);
        ed.hover = pointer
            .filter(|p| notes.contains(*p))
            .map(|p| (tick(p.x), rows.key(p.y)));
        if shown.is_empty() {
            let words = "Show a track in the list to edit its notes.";
            text(ui, notes.center(), Align2::CENTER_CENTER, 12., LABEL, words);
        }
        let any = !ed.hand.chosen.is_empty() || ed.hand.span.is_some();
        let holds = self.editors.held.is_some();
        egui::Popup::context_menu(&press).show(|ui| {
            notes_menu(ui, ed, any, holds, self.notes_muted(ed), asked);
        });

        // Lanes, one below the other.
        let mut lane_did: Vec<(usize, LaneDid)> = Vec::new();
        if lanes_high > 0. {
            let place = Rect::from_min_max(pos2(area.left(), notes.bottom()), pos2(right, foot));
            let sight = lanes::Sight {
                doc,
                score: &self.score,
                tracks: &shown,
                x: &x,
                tick: &tick,
                snap: &snap,
                grid,
                bars: &bars,
                kit: ed.kit,
                shape: ed.shape,
                hand: &ed.hand,
                tint: &tint,
            };
            let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(place));
            inner.set_clip_rect(place.intersect(ui.clip_rect()));
            inner.spacing_mut().item_spacing = egui::Vec2::ZERO;
            let scroll = egui::ScrollArea::vertical()
                .id_salt("lanes")
                .auto_shrink(false);
            let scroll = scroll.scroll_source(egui::scroll_area::ScrollSource {
                drag: false,
                ..Default::default()
            });
            scroll.show(&mut inner, |ui| {
                let lanes = ed.lanes.iter_mut().enumerate();
                for (n, lane) in lanes.filter(|(_, l)| l.shown(&ed.shown)) {
                    let size = vec2(place.width(), lane.high);
                    let (row, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                    ui.push_id(("lane", n), |ui| {
                        let all = lanes::show(ui, row, lane, &sight);
                        lane_did.extend(all.into_iter().map(|d| (n, d)));
                        let edge = Rect::from_min_max(
                            pos2(row.left(), row.bottom() - 4.),
                            pos2(left, row.bottom()),
                        );
                        let grip = ui.interact(edge, ui.id().with("edge"), egui::Sense::drag());
                        if grip.hovered() || grip.dragged() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
                        }
                        if grip.dragged()
                            && let Some(at) = grip.interact_pointer_pos()
                        {
                            lane.high = (at.y - row.top()).clamp(23., 385.);
                        }
                    });
                }
            });
            for (at, color) in &lines {
                let faint = color.gamma_multiply(0.45);
                ui.painter_at(place.with_min_x(left))
                    .vline(x(*at), place.y_range(), (1., faint));
            }
            ui.painter_at(place.with_min_x(left))
                .vline(play, place.y_range(), line);
        }

        // Bars and buttons at the edges.
        let side = Rect::from_min_max(pos2(right, notes.top()), pos2(area.right(), foot));
        ui.painter()
            .rect_filled(side.with_min_y(area.top()), 0., PANEL);
        for (n, (name, help, by)) in [("+", "Zoom notes in", 1.25), ("−", "Zoom notes out", 0.8)]
            .into_iter()
            .enumerate()
        {
            let at = pos2(right + 1., ruler.bottom() - 28. + 14. * n as f32);
            let place = Rect::from_min_size(at, vec2(12., 13.));
            let press = key(ui, place, Key::new(help, help));
            text(ui, place.center(), Align2::CENTER_CENTER, 11., LABEL, name);
            if press.clicked() {
                let middle = ed.top + rows_in / 2.;
                ed.high = (ed.high * by).clamp(3., 40.);
                ed.top = middle - notes.height() / ed.high / 2.;
            }
        }
        let count = rows.keys.len() as f32;
        let upright = side.with_max_y(notes.bottom());
        if let Some(to) = slider(ui, upright, "rows", ed.top / count, rows_in / count) {
            ed.top = to * count;
        }
        let low = Rect::from_min_max(pos2(area.left(), foot), area.max);
        ui.painter().rect_filled(low, 0., PANEL);
        for (n, (sign, help, by)) in [("−", "Zoom out", 0.5), ("+", "Zoom in", 2.)]
            .into_iter()
            .enumerate()
        {
            let at = pos2(right - 28. + 14. * n as f32, foot + 1.);
            let place = Rect::from_min_size(at, vec2(13., 12.));
            let press = key(ui, place, Key::new(help, help));
            text(ui, place.center(), Align2::CENTER_CENTER, 11., LABEL, sign);
            if press.clicked() {
                let middle = ed.from + span / 2.;
                ed.wide = (ed.wide * by).clamp(0.5, 20_000.);
                ed.from = middle - f64::from(wide / ed.wide * ppq) / 2.;
            }
        }
        let place = Rect::from_min_size(low.min + vec2(2., 1.), vec2(20., 12.));
        let help = "Show or hide the lanes";
        let press = key(
            ui,
            place,
            Key::new("Show Lanes", help).lit(ed.show_lanes, PICKED),
        );
        let art = if ed.show_lanes {
            "disclose-open"
        } else {
            "disclose-closed"
        };
        icons::mark(ui, place, art, LABEL);
        if press.clicked() {
            ed.show_lanes = !ed.show_lanes;
            if ed.show_lanes && ed.lanes.is_empty() {
                ed.lanes.push(Lane::new(What::Velocity));
            }
        }
        let level = Rect::from_min_max(pos2(left, foot), pos2(right - 30., area.bottom()));
        let part = (span / whole) as f32;
        let start = if center { now } else { ed.from };
        if let Some(to) = slider(ui, level, "time", (start / whole) as f32, part) {
            let tick = f64::from(to) * whole;
            if movable {
                self.cursor = bars.frame(tick.round() as u64).min(self.end);
            } else if !center {
                ed.from = tick;
            }
        }

        // The toolkit ends a drag on Escape as if the button had been let go.
        if tools::escaped(ui.ctx()) {
            if ed.ruled.take().is_some() {
                match &mut self.split {
                    Some(split) => split.range = ed.timed.clone(),
                    None => ed.hand.let_go(),
                }
            }
        } else if let (Some((at, stopped, start)), Some(split)) = (ruled, &mut self.split) {
            // Apart from the notes this is the Timeline selection.
            if start {
                ed.timed = split.range.clone();
                ed.ruled = Some(at);
            }
            let first = ed.ruled.unwrap_or(at);
            split.range = bars.frame(first.min(at))..bars.frame(first.max(at));
            if stopped {
                ed.ruled = None;
                timed = Some(split.range.clone());
            }
        } else if let Some((at, stopped, start)) = ruled {
            let first = if start { at } else { ed.ruled.unwrap_or(at) };
            ed.ruled = (!stopped).then_some(first);
            let range = first.min(at)..first.max(at);
            let begun = roll::begun(doc, &self.score, &shown, &range);
            ed.hand.choose(doc, begun);
            if stopped {
                did.push(Did::Seek(range.start));
            }
            ed.hand.time(Some(range));
        }
        if let Some(range) = timed {
            self.set_time(range, true);
        }
        if let Some(ids) = audition {
            self.scrub_notes(&ids);
        }
        let back = self.obey(&mut ed.hand, Some(ed.id), did);
        for did in back {
            match did {
                Did::Magnify(at, closer) => {
                    ed.wide = (ed.wide * if closer { 2. } else { 0.5 }).clamp(0.5, 20_000.);
                    ed.from = at as f64 - f64::from(wide / ed.wide * ppq) / 2.;
                }
                Did::Frame(ticks, y) => {
                    let long = (ticks.end - ticks.start).max(1) as f32;
                    ed.wide = (wide / long * ppq).clamp(0.5, 20_000.);
                    ed.from = ticks.start as f64;
                    let first = (y.start - rows.top) / rows.high;
                    let part = ((y.end - y.start) / notes.height()).clamp(0.05, 1.);
                    ed.high = (ed.high / part).clamp(3., 40.);
                    ed.top = first;
                }
                _ => {}
            }
        }
        for (n, did) in lane_did {
            self.lane_did(ed, n, did);
        }
    }
    fn lane_did(&mut self, ed: &mut Editor, n: usize, did: LaneDid) {
        let Some(lane) = ed.lanes.get_mut(n) else {
            return;
        };
        match did {
            LaneDid::Edit(edits) => {
                let time = (ed.hand.span.clone(), ed.hand.scope.clone());
                self.obey(&mut ed.hand, Some(ed.id), vec![Did::Edit(edits)]);
                (ed.hand.span, ed.hand.scope) = time;
            }
            LaneDid::TooLong => {
                self.status = "Error · This stroke is too long for the grid".into();
            }
            LaneDid::Seek(tick) => {
                self.obey(&mut ed.hand, Some(ed.id), vec![Did::Seek(tick)]);
            }
            LaneDid::Values(range, points) => {
                let What::Values(track, kind, channel) = lane.what else {
                    return;
                };
                let done = self.edit_midi(|doc| {
                    doc.set_controller(track, kind, channel, range, &points)?;
                    Ok(BTreeSet::new())
                });
                if let Err(e) = done {
                    self.status = format!("Error · {e}");
                }
            }
            LaneDid::Point(at, to) => {
                let What::Values(track, ..) = lane.what else {
                    return;
                };
                let done = self.edit_midi(|doc| {
                    doc.change_point(track, at, to)?;
                    Ok(BTreeSet::new())
                });
                if let Err(e) = done {
                    self.status = format!("Error · {e}");
                }
            }
            LaneDid::Choose(chosen, span) => {
                if let Some(doc) = &self.doc {
                    ed.hand.choose(doc, chosen);
                }
                ed.hand.time(span);
            }
            LaneDid::Remove => {
                ed.lanes.remove(n);
                ed.show_lanes &= !ed.lanes.is_empty();
            }
            LaneDid::Add => {
                let Some(doc) = &self.doc else { return };
                let own = match lane.what {
                    What::Values(track, ..) => Some(track),
                    What::Velocity => ed.pencil.first().copied(),
                };
                let new = own.and_then(|track| {
                    let voice = roll::voice(doc, &self.score, track);
                    // Something that is not in view yet.
                    let mut all = lanes::USUAL.map(|kind| What::Values(track, kind, voice));
                    // The mod wheel is what most lanes are for.
                    all.rotate_left(4);
                    all.into_iter()
                        .find(|w| ed.lanes.iter().all(|l| l.what != *w))
                });
                let new = new.unwrap_or(What::Velocity);
                ed.lanes.insert(n + 1, Lane::new(new));
            }
            LaneDid::Show(what) => {
                let high = lane.high;
                *lane = Lane::new(what);
                lane.high = high;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn midi_rulers(
        &self,
        ui: &mut egui::Ui,
        area: Rect,
        left: f32,
        view: Range<u64>,
        x: &dyn Fn(u64) -> f32,
        bars: &Bars,
        ed: &Editor,
        mut held: impl FnMut(f32, bool, bool),
    ) {
        let plain = (C::from_gray(45), C::from_gray(208));
        let most = ((area.right() - left) / 60.) as usize;
        let frames = bars.frame(view.start)..bars.frame(view.end);
        let counted = bars.lines(frames.clone(), most).into_iter();
        let counted = counted.map(|(bar, at)| (at, bar.to_string())).collect();
        let tempos = self.score.tempos().into_iter();
        let tempos = tempos.map(|(at, m)| (at, format!("♩{:.2}", 60e6 / f64::from(m))));
        let meters = bars.meters.iter();
        let meters = meters.map(|m| (bars.start(m), format!("{}/{}", m.beats, m.unit)));
        let markers = self.doc.iter().flat_map(|d| &d.locations);
        let markers = markers.filter(|l| !l.general.timeless);
        let cues = self.score.cues.iter().map(|c| (c.frame, c.name.clone()));
        let markers = cues.chain(markers.map(|l| (l.start, l.name.clone())));
        type Marks = Vec<(u64, String)>;
        let rows: [(&str, C, C, Marks); 4] = [
            ("Bars|Beats", plain.0, plain.1, counted),
            (
                "Tempo",
                C::from_rgb(0, 100, 68),
                C::from_rgb(94, 177, 142),
                tempos.collect(),
            ),
            (
                "Meter",
                C::from_rgb(0, 96, 116),
                C::from_rgb(120, 186, 202),
                meters.collect(),
            ),
            (
                "Markers",
                C::from_gray(38),
                C::from_rgb(232, 196, 60),
                markers.collect(),
            ),
        ];
        for (n, (name, back, ink, marks)) in rows.into_iter().enumerate() {
            let top = area.top() + n as f32 * RULER;
            let row = Rect::from_min_size(pos2(area.left(), top), vec2(area.width(), RULER));
            let p = ui.painter();
            p.rect_filled(row, 0., back);
            p.rect_filled(row.with_max_x(left), 0., LIST);
            p.hline(row.x_range(), top + 0.5, (1., RIM));
            let at = row.left_center() + vec2(18., 0.);
            text(ui, at, Align2::LEFT_CENTER, 10., plain.1, name);
            let p = ui.painter_at(row.with_min_x(left));
            for (frame, words) in marks {
                if frame > frames.end {
                    break;
                }
                let at = x(bars.tick(frame));
                p.vline(at, row.y_range(), (1., ink));
                let place = pos2(at + 3., row.center().y);
                p.text(
                    place,
                    Align2::LEFT_CENTER,
                    words,
                    FontId::proportional(10.),
                    ink,
                );
            }
        }
        let field = area.with_min_x(left.max(x(0)));
        // Of the Timeline, which notes have for themselves while it is linked.
        let (span, now) = match &self.split {
            Some(split) => {
                let ticks = bars.tick(split.range.start)..bars.tick(split.range.end);
                (Some(ticks), bars.tick(self.cursor))
            }
            None => (
                ed.hand.span.clone(),
                self.editors.insertion(self.shown_place(), bars),
            ),
        };
        if let Some(span) = span {
            let place = Rect::from_x_y_ranges(x(span.start)..=x(span.end), field.y_range());
            ui.painter_at(field)
                .rect_filled(place, 0., C::from_white_alpha(40));
        }
        let center = ed.scrolling.resolve(self.scrolling.mode) == Scrolling::Center;
        let ink = if center {
            self.midi_playhead_ink()
        } else {
            C::from_rgb(254, 60, 60)
        };
        let at = if center { bars.tick(self.cursor) } else { now };
        ui.painter_at(field)
            .vline(x(at), field.y_range(), (1., ink));
        let press = ui.interact(field, ui.id().with("ruler"), egui::Sense::click_and_drag());
        let (origin, now) = ui.input(|i| (i.pointer.press_origin(), i.pointer.latest_pos()));
        let now = now.map(|p| p.x.clamp(field.left(), field.right()));
        if press.clicked()
            && let Some(at) = press.interact_pointer_pos()
        {
            held(at.x, false, true);
            held(at.x, true, true);
        } else if press.drag_started() {
            if let Some(from) = origin {
                held(from.x, false, true);
            }
        } else if let (true, Some(at)) = (press.dragged() || press.drag_stopped(), now) {
            held(at, press.drag_stopped(), false);
        }
    }

    fn keyboard(
        &self,
        ui: &mut egui::Ui,
        area: Rect,
        rows: &Rows,
        ed: &mut Editor,
        did: &mut Vec<Did>,
    ) {
        let p = ui.painter_at(area);
        p.rect_filled(area, 0., C::from_gray(73));
        let strip = area.with_max_x(area.left() + 13.);
        let shade = match (&self.doc, ed.pencil.first()) {
            (Some(doc), Some(t)) => tracks::color(doc, *t),
            _ => FACE,
        };
        p.rect_filled(strip, 0., shade.gamma_multiply(0.8));
        let piano = area.with_min_x(area.left() + 41.);
        let press = ui.interact(piano, ui.id().with("piano"), egui::Sense::click_and_drag());
        let held = press.is_pointer_button_down_on();
        let at = ui.input(|i| i.pointer.latest_pos());
        let down = at
            .filter(|p| held && piano.contains(*p))
            .map(|p| rows.key(p.y));
        for key in &rows.keys {
            let y = rows.y(*key).unwrap_or(0.);
            if y + rows.high < area.top() || y > area.bottom() {
                continue;
            }
            let row = Rect::from_x_y_ranges(piano.x_range(), y..=y + rows.high);
            let black = roll::black(*key);
            p.rect_filled(row, 0., C::from_gray(214));
            // Only E and F, and B and C, meet along their whole length.
            if matches!(key % 12, 0 | 5) {
                p.hline(row.x_range(), row.bottom(), (1., C::from_gray(90)));
            }
            let mut face = row;
            if black {
                face = row.with_max_x(row.left() + row.width() * 0.6);
                p.hline(row.x_range(), row.center().y, (1., C::from_gray(130)));
                p.rect_filled(face, 0., C::from_gray(28));
            }
            let lit = down == Some(*key) || ed.hover.is_some_and(|h| h.1 == *key);
            if lit {
                p.rect_filled(face, 0., if down == Some(*key) { PICKED } else { RIM });
            }
            if rows.high >= 8. && (key % 12 == 0 || ed.key_names || ed.focus) {
                let ink = if black || lit { C::WHITE } else { C::BLACK };
                p.text(
                    pos2(
                        if black {
                            face.right() - 4.
                        } else {
                            row.right() - 4.
                        },
                        row.center().y,
                    ),
                    Align2::RIGHT_CENTER,
                    roll::key_name(*key, ed.flats),
                    FontId::proportional((rows.high - 2.).min(10.)),
                    ink,
                );
            }
        }
        let last = ui.id().with("sounded");
        let old: Option<u8> = ui.data(|d| d.get_temp(last)).flatten();
        if down != old {
            ui.data_mut(|d| d.insert_temp(last, down));
            if let (Some(key), Some(t)) = (down, ed.pencil.first()) {
                did.push(Did::Sound(*t, key, ed.entry.velocity));
            }
        }
        // Three small switches above the keys.
        let at = |top: f32| Rect::from_min_size(area.min + vec2(17., top), vec2(20., 17.));
        let place = at(6.);
        let press = key(
            ui,
            place,
            Key::new("Note rows", "Which rows are shown").lit(ed.focus, PICKED),
        );
        icons::mark(ui, place, "view-selector", LABEL);
        egui::Popup::menu(&press).show(|ui| {
            for (name, value) in [("Notes", false), ("Focus", true)] {
                if ui.selectable_label(ed.focus == value, name).clicked() {
                    ed.focus = value;
                    ed.fresh = true;
                    ui.close();
                }
            }
            ui.add_enabled(false, egui::Button::new("Note Labels"));
        });
        let place = at(26.);
        let press = key(
            ui,
            place,
            Key::new("Note colors", "Color notes by track or velocity")
                .lit(ed.tint != Tint::None, PICKED),
        );
        let ramp = [
            C::from_rgb(222, 84, 84),
            C::from_rgb(224, 190, 70),
            C::from_rgb(90, 180, 220),
        ];
        for (n, color) in ramp.into_iter().enumerate() {
            let o = place.min + vec2(4. + 4. * n as f32, 5.);
            ui.painter()
                .rect_filled(Rect::from_min_size(o, vec2(4., 7.)), 0., color);
        }
        egui::Popup::menu(&press).show(|ui| {
            for (value, name) in [
                (Tint::None, "No Color Coding"),
                (Tint::Velocity, "Color Code MIDI Notes By Velocity"),
                (Tint::Track, "Color Code MIDI Notes By Track"),
            ] {
                if ui.selectable_label(ed.tint == value, name).clicked() {
                    ed.tint = value;
                    ui.close();
                }
            }
        });
        let place = at(46.);
        let press = key(
            ui,
            place,
            Key::new("Show Flats", "Show flats instead of sharps").lit(ed.flats, PICKED),
        );
        text(
            ui,
            place.center(),
            Align2::CENTER_CENTER,
            11.,
            C::WHITE,
            "b",
        );
        if press.clicked() {
            ed.flats = !ed.flats;
        }
    }

    /// Returns where the toolbar ends.
    fn midi_toolbar(
        &mut self,
        ui: &mut egui::Ui,
        all: Rect,
        ed: &mut Editor,
        asked: &mut Option<Ask>,
    ) -> f32 {
        let places = places(&self.toolbars.midi, all.width(), ed.expanded);
        let bar = all.with_max_y(all.top() + places.high);
        ui.painter().rect_filled(bar, 0., BAR);
        let layout = &mut self.toolbars.midi;
        let mut changed = layout.follow(&mut ed.grip, ui, bar, &places);
        let back = ui.interact(bar, ui.id().with("toolbar"), egui::Sense::click());
        egui::Popup::context_menu(&back).show(|ui| changed |= display_menu(ui, ed, layout));
        for (n, place) in &places.list {
            let o = bar.min + place.min.to_vec2();
            match self.toolbars.midi.part(*n) {
                Part::Switches => self.midi_switches(ui, o, ed, asked),
                Part::Notation => {
                    let place = at(o, 9., 7., 20., 31.);
                    let help = if ed.sheet.is_some() {
                        "Show piano roll"
                    } else {
                        "Display notation"
                    };
                    let toggle = Key::new("Notation", help)
                        .lit(ed.sheet.is_some(), PICKED)
                        .enabled(!ed.score);
                    if key(ui, place, toggle).clicked() {
                        *asked = Some(Ask::Notation);
                    }
                    icons::mark(ui, place, "note-eighth", LABEL);
                }
                Part::Tools => self.midi_tools(ui, o, ed),
                Part::Modes => midi_modes(ui, o, ed),
                Part::Grid => midi_grid(self, ui, o, ed),
                Part::Quantize => self.midi_quantize(ui, o),
                Part::Cursor => self.midi_cursor(ui, o, ed),
                Part::Selection => self.midi_selection(ui, o, ed),
                Part::Input => {
                    let tracks = ed
                        .shown
                        .iter()
                        .filter_map(|i| self.doc.as_ref()?.tracks.get(*i));
                    let names = self.inputs.pitches(tracks, ed.flats);
                    let place = at(o, 3., 6., 31., 171.);
                    well(ui, place);
                    let face = place.shrink(3.);
                    let paint = ui.painter_at(face);
                    paint.text(
                        face.left_top(),
                        Align2::LEFT_TOP,
                        "MIDI Input",
                        FontId::proportional(9.),
                        LABEL,
                    );
                    paint.text(
                        face.left_bottom(),
                        Align2::LEFT_BOTTOM,
                        &names,
                        FontId::proportional(12.),
                        NUMBER,
                    );
                    ui.interact(place, ui.id().with("held pitches"), egui::Sense::hover())
                        .on_hover_text(names);
                }
            }
            divider(ui, o.x + place.width() - 2., o.y + 2.0..=o.y + HIGH - 2.);
        }
        self.toolbars.midi.mark(&ed.grip, ui, bar, &places);
        let place = Rect::from_min_size(pos2(all.right() - 40., all.top() + 10.), vec2(17., 17.));
        let help = "Target · Follow the Edit window";
        let press = key(
            ui,
            place,
            Key::new("Target", help)
                .lit(ed.target, RED.gamma_multiply(0.75))
                .enabled(!ed.score && !ed.docked),
        );
        for size in [6., 3.] {
            let line = Stroke::new(1.2_f32, C::WHITE);
            ui.painter().circle_stroke(place.center(), size, line);
        }
        if press.clicked() {
            *asked = Some(Ask::Target);
        }
        let place = place.translate(vec2(20., 0.));
        let press = key(ui, place, Key::new("MIDI Editor menu", "Window options"));
        icons::mark(ui, place, "menu-round", LABEL);
        egui::Popup::menu(&press)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| changed |= window_menu(ui, ed, &mut self.toolbars.midi));
        if changed {
            self.keep_toolbar(arrange::Window::Midi);
        }
        bar.bottom()
    }
    fn recordable_in_editor(&self, shown: &BTreeSet<usize>) -> BTreeSet<usize> {
        let Some(doc) = &self.doc else {
            return BTreeSet::new();
        };
        shown
            .iter()
            .copied()
            .filter(|&i| arm::playable(doc, i) && !self.arm.lamp(i, None).safe)
            .collect()
    }
    fn arm_editor(&mut self, shown: &BTreeSet<usize>) -> brotools_engine::Result<()> {
        if self.tape.live.is_some() {
            return Err(live::BUSY.into());
        }
        let tracks = self.recordable_in_editor(shown);
        let on = !tracks.is_subset(self.arm.keys());
        let Some(doc) = &self.doc else { return Ok(()) };
        // Stage all changes together so an over-limit request cannot arm a subset.
        let mut next = self.arm.clone();
        let single = next.single;
        next.single = false;
        for track in tracks {
            if next.keys().contains(&track) != on {
                next.press(
                    doc,
                    track,
                    &BTreeSet::new(),
                    arm::Press::Record(arm::Reach::Isolated),
                    self.stopped(),
                )?;
            }
        }
        next.single = single;
        self.arm = next;
        Ok(())
    }
    fn midi_switches(
        &self,
        ui: &mut egui::Ui,
        o: egui::Pos2,
        ed: &Editor,
        asked: &mut Option<Ask>,
    ) {
        let place = at(o, 9., 7., 20., 28.);
        let tracks = self.recordable_in_editor(&ed.shown);
        let any = !tracks.is_disjoint(self.arm.keys());
        let all = any && tracks.is_subset(self.arm.keys());
        let tint = if all {
            RED
        } else {
            RED.gamma_multiply(0.45).to_opaque()
        };
        let help = "Record enable every available track shown here";
        let button = Key::new("Record Enable", help)
            .lit(any, tint)
            .enabled(!tracks.is_empty());
        if key(ui, place, button).clicked() {
            *asked = Some(Ask::Arm);
        }
        icons::mark(ui, place, "record-enable", if any { C::WHITE } else { RED });
        let yellow = C::from_rgb(232, 196, 60);
        let orange = C::from_rgb(226, 128, 38);
        for (left, name, sign, (all, any), color, ask) in [
            (38., "Solo", "S", self.soloed(&ed.shown), yellow, Ask::Solo),
            (70., "Mute", "M", self.muted(&ed.shown), orange, Ask::Mute),
        ] {
            let place = at(o, 9., left, 20., 28.);
            let help = format!("{name} every track shown here");
            // Some of them are, so the button is lit only halfway.
            let face = if all {
                color
            } else {
                color.gamma_multiply(0.45).to_opaque()
            };
            let press = key(ui, place, Key::new(name, &help).lit(any, face));
            let ink = if all { C::BLACK } else { LABEL };
            text(ui, place.center(), Align2::CENTER_CENTER, 12., ink, sign);
            if press.clicked() {
                *asked = Some(ask);
            }
        }
    }
    fn midi_tools(&mut self, ui: &mut egui::Ui, o: egui::Pos2, ed: &mut Editor) {
        const BLUE: C = C::from_rgb(47, 121, 163);
        let all = [
            (Kit::Zoom, "Zoom", "tool-zoom", "F5 · Zoomer", 5., 31.),
            (
                Kit::Trim,
                "Trim",
                "tool-trim",
                "F6 · Drag the start or end of a note",
                45.,
                31.,
            ),
            (
                Kit::Select,
                "Select",
                "tool-selector",
                "F7 · Select time, or notes with Alt",
                76.,
                32.,
            ),
            (
                Kit::Grab,
                "Grab",
                "tool-grabber",
                "F8 · Select and move notes",
                108.,
                30.,
            ),
            (
                Kit::Scrub,
                "Scrubber",
                "tool-scrubber",
                "F9 · Drag across notes to hear chords",
                146.,
                31.,
            ),
            (
                Kit::Pencil,
                "Pencil",
                "tool-pencil",
                "F10 · Insert notes · right-click for shapes",
                177.,
                30.,
            ),
        ];
        let mut settings = 218.;
        if ed.expanded {
            let smart = ed.kit == Kit::Smart;
            let frame = at(o, 4., 36., 31., 110.);
            let help = "F6+F7 · Moves, trims and selects by where you point";
            if key(ui, frame, Key::new("Smart Tool", help).lit(smart, BLUE)).clicked() {
                ed.kit = Kit::Smart;
            }
            for (kit, name, art, help, left, wide) in all {
                let place = at(o, 8., left, 23., wide - 1.);
                let on = ed.kit == kit || smart && left > 40. && left < 110.;
                let press = key(ui, place, Key::new(name, help).lit(on, BLUE));
                let art = match (kit, ed.shape) {
                    (Kit::Pencil, Shape::Free) => art,
                    (Kit::Pencil, _) => "tool-pencil-line",
                    _ => art,
                };
                icons::mark(ui, place.shrink(1.), art, if on { C::WHITE } else { LABEL });
                if press.clicked() {
                    ed.kit = kit;
                }
                if kit == Kit::Pencil {
                    egui::Popup::context_menu(&press).show(|ui| shapes(ui, ed));
                }
            }
        } else {
            settings = 47.;
            let art = all
                .iter()
                .find(|t| t.0 == ed.kit)
                .map_or("tool-grabber", |t| t.2);
            let place = at(o, 7., 5., 23., 33.);
            let press = key(
                ui,
                place,
                Key::new("Edit Tool", "Choose an edit tool").lit(true, BLUE),
            );
            icons::mark(ui, place, art, C::WHITE);
            egui::Popup::menu(&press).show(|ui| {
                for (kit, name, ..) in
                    all.into_iter()
                        .chain([(Kit::Smart, "Smart Tool", "", "", 0., 0.)])
                {
                    if ui.selectable_label(ed.kit == kit, name).clicked() {
                        ed.kit = kit;
                        ui.close();
                    }
                }
                ui.menu_button("Pencil Tools", |ui| shapes(ui, ed));
            });
        }
        // Track, length, velocity and sound of new notes.
        let o = o + vec2(settings - 218., 0.);
        well(ui, at(o, 9., 218., 22., 158.));
        let doc = self.doc.as_ref();
        let name = |t: usize| doc.map_or("", |d| d.tracks[t].name.as_str());
        let words = match ed.pencil.len() {
            0 => "none",
            1 => ed.pencil.first().map_or("", |t| name(*t)),
            _ => "several",
        };
        let place = at(o, 13., 223., 14., 71.);
        let press = popup(
            ui,
            place,
            "Track Edit Selector",
            "The track the pencil writes on",
            words,
        );
        egui::Popup::menu(&press).show(|ui| {
            for &t in &ed.shown {
                let only = ed.pencil.len() == 1 && ed.pencil.contains(&t);
                if ui.selectable_label(only, name(t)).clicked() {
                    ed.pencil = BTreeSet::from([t]);
                    ui.close();
                }
            }
        });
        let place = at(o, 13., 296., 14., 29.);
        ed.entry.duration(ui, place, Some(ed.grid));
        ed.entry.loudness(ui, at(o, 13., 326., 14., 24.));
        let place = at(o, 12., 352., 16., 21.);
        let press = key(
            ui,
            place,
            Key::new(
                "Play MIDI Notes When Editing",
                "Play MIDI notes when editing",
            )
            .lit(!self.editors.silent, NUMBER_DIM),
        );
        icons::mark(ui, place, "tool-scrubber", LABEL);
        if press.clicked() {
            self.editors.silent = !self.editors.silent;
        }
        let place = at(o, 9., 381., 20., 31.);
        let name = "Mirrored MIDI Editing";
        let help = format!("{name} · not available yet");
        key(ui, place, Key::new(name, &help).enabled(false));
        icons::mark(ui, place, "mirrored-midi", LABEL.gamma_multiply(0.4));
        self.link_button(ui, at(o, 9., 416., 20., 31.));
    }
    fn midi_cursor(&self, ui: &mut egui::Ui, o: egui::Pos2, ed: &Editor) {
        well(ui, at(o, 9., 5., 22., 144.));
        let Some(doc) = &self.doc else { return };
        let y = 20.;
        text(
            ui,
            o + vec2(10., y),
            Align2::LEFT_CENTER,
            9.,
            C::WHITE,
            "Cursor",
        );
        let Some((tick, key)) = ed.hover else { return };
        let place = Bars::new(doc, &self.score).written_tick(tick);
        text(
            ui,
            o + vec2(104., y),
            Align2::RIGHT_CENTER,
            11.,
            NUMBER,
            &place,
        );
        let name = roll::key_name(key, ed.flats);
        text(
            ui,
            o + vec2(145., y),
            Align2::RIGHT_CENTER,
            11.,
            NUMBER,
            &name,
        );
    }
    /// Start, end, pitch and velocity of what is chosen, to type into.
    fn midi_selection(&mut self, ui: &mut egui::Ui, o: egui::Pos2, ed: &mut Editor) {
        well(ui, at(o, 9., 6., 22., 246.));
        let Some(doc) = &self.doc else { return };
        let bars = Bars::new(doc, &self.score);
        let notes: Vec<_> = ed
            .hand
            .chosen
            .iter()
            .filter_map(|id| Some((*id, roll::read(doc, &self.score, *id)?)))
            .collect();
        let start = notes.iter().map(|n| n.1.tick).min();
        let end = notes.iter().map(|n| n.1.tick + n.1.length).max();
        let (start, end) = match &ed.hand.span {
            Some(s) => (s.start, s.end),
            None => {
                let now = self.editors.insertion(self.insertion(), &bars);
                (start.unwrap_or(now), end.unwrap_or(now))
            }
        };
        let written = |v: f64, _: std::ops::RangeInclusive<usize>| bars.written_tick(v as u64);
        let read = |s: &str| bars.read(s).map(|t| t as f64);
        let mut now = [start as f64, end as f64];
        let first = notes.first().map(|n| n.1);
        let mut pitch = first.map_or(0, |n| i32::from(n.key));
        let mut velocity = first.map_or(0, |n| i32::from(n.velocity));
        let old = (now, pitch, velocity);
        ui.scope(|ui| {
            tracks::numbers(ui);
            for (n, name) in ["Start", "End"].into_iter().enumerate() {
                let left = 10. + 84. * n as f32;
                text(
                    ui,
                    o + vec2(left, 20.),
                    Align2::LEFT_CENTER,
                    9.,
                    C::WHITE,
                    name,
                );
                let field = egui::DragValue::new(&mut now[n])
                    .speed(0.)
                    .update_while_editing(false)
                    .custom_formatter(written)
                    .custom_parser(read);
                ui.put(at(o, 13., left + 24., 14., 56.), field);
            }
            ui.add_enabled_ui(!notes.is_empty(), |ui| {
                let field = egui::DragValue::new(&mut pitch)
                    .speed(0.)
                    .range(0..=127)
                    .update_while_editing(false)
                    .custom_formatter(|v, _| roll::key_name(v as u8, ed.flats))
                    .custom_parser(|s| key_number(s).map(f64::from));
                ui.put(at(o, 13., 180., 14., 32.), field)
                    .on_hover_text("Pitch");
                let field = egui::DragValue::new(&mut velocity)
                    .speed(0.)
                    .range(1..=127)
                    .update_while_editing(false);
                ui.put(at(o, 13., 216., 14., 30.), field)
                    .on_hover_text("Velocity");
            });
        });
        if (now, pitch, velocity) == old {
            return;
        }
        let single = notes.len() == 1;
        if notes.is_empty() || now != old.0 && !single {
            // Without one note, these fields select time.
            let (from, to) = (now[0] as u64, now[1] as u64);
            let range = from..to.max(from);
            let shown = list(&ed.shown);
            let inside = roll::begun(doc, &self.score, &shown, &range);
            ed.hand.choose(doc, inside);
            ed.hand.time(Some(range));
            self.obey(&mut ed.hand, Some(ed.id), vec![Did::Seek(from)]);
            return;
        }
        let mut edits = roll::Edits::new();
        for ((t, on), note) in notes {
            let mut new = note;
            new.key = (i32::from(note.key) + pitch - old.1).clamp(0, 127) as u8;
            new = roll::louder(new, velocity - old.2);
            if single {
                new.tick = now[0] as u64;
                // A new start moves the note, a new end makes it longer.
                if now[1] != old.0[1] {
                    let length = (now[1] as u64).checked_sub(note.tick).filter(|l| *l > 0);
                    let Some(length) = length else {
                        self.status = "Error · A note has to end after it begins.".into();
                        return;
                    };
                    new.length = length;
                }
            }
            edits.push((t, (Some(on), Some(new))));
        }
        self.obey(&mut ed.hand, Some(ed.id), vec![Did::Edit(edits)]);
    }
}

fn list(set: &BTreeSet<usize>) -> Vec<usize> {
    set.iter().copied().collect()
}
/// A key by its name, as in C#3, or by its number.
pub(super) fn key_number(text: &str) -> Option<u8> {
    let text = text.trim();
    if let Ok(n) = text.parse::<u8>() {
        return Some(n).filter(|n| *n < 128);
    }
    let same = |k: &u8, flats| roll::key_name(*k, flats).eq_ignore_ascii_case(text);
    (0..128).find(|k| same(k, false) || same(k, true))
}
/// A place inside the toolbar: top, left, height, width.
fn at(o: egui::Pos2, top: f32, left: f32, high: f32, wide: f32) -> Rect {
    Rect::from_min_size(o + vec2(left, top), vec2(wide, high))
}
/// Green words on black with a triangle.
pub(super) fn popup(
    ui: &mut egui::Ui,
    place: Rect,
    name: &str,
    help: &str,
    words: &str,
) -> egui::Response {
    let press = ui.interact(place, ui.id().with(name), egui::Sense::click());
    let on = ui.is_enabled();
    press.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, on, name));
    let field = place.with_max_x(place.right() - 9.);
    ui.painter_at(field).text(
        field.left_center(),
        Align2::LEFT_CENTER,
        words,
        FontId::proportional(11.),
        NUMBER,
    );
    let arrow = place.with_min_x(place.right() - 8.);
    icons::mark(ui, arrow, "dropdown-small", LABEL);
    press.on_hover_text(help)
}
/// The note values. Returns whether one was chosen.
pub(super) fn values(ui: &mut egui::Ui, value: &mut Value) -> bool {
    let mut chosen = false;
    for (part, name) in Value::PARTS {
        if ui.selectable_label(value.part == part, name).clicked() {
            (value.part, chosen) = (part, true);
            ui.close();
        }
    }
    ui.separator();
    if ui.checkbox(&mut value.dotted, "Dotted").changed() {
        (value.triplet, chosen) = (false, true);
    }
    if ui.checkbox(&mut value.triplet, "Triplet").changed() {
        (value.dotted, chosen) = (false, true);
    }
    chosen
}
fn shapes(ui: &mut egui::Ui, ed: &mut Editor) {
    if pencils(ui, &mut ed.shape) {
        ed.kit = Kit::Pencil;
    }
}
/// The shapes of the Pencil. Returns whether one was chosen.
pub(super) fn pencils(ui: &mut egui::Ui, now: &mut Shape) -> bool {
    let mut chosen = false;
    for (shape, name) in Shape::ALL {
        if ui.selectable_label(*now == shape, name).clicked() {
            (*now, chosen) = (shape, true);
            ui.close();
        }
    }
    chosen
}
fn midi_modes(ui: &mut egui::Ui, o: egui::Pos2, ed: &mut Editor) {
    well(ui, at(o, 4., 6., 31., 103.));
    for (mode, name, top, left, color) in [
        (Mode::Shuffle, "SHUFFLE", 8., 11., C::from_rgb(178, 52, 48)),
        (Mode::Spot, "SPOT", 8., 58., C::from_rgb(196, 128, 40)),
        (Mode::Slip, "SLIP", 20., 11., C::from_rgb(63, 150, 82)),
        (Mode::Grid, "GRID", 20., 58., C::from_rgb(47, 121, 163)),
    ] {
        let place = at(o, top, left, 11., 46.);
        let help = match mode {
            Mode::Shuffle => "F1 · Shuffle",
            Mode::Slip => "F2 · Move notes freely",
            Mode::Spot => "F3 · Click a note to type its position",
            Mode::Grid => "F4 · Snap to the grid · Ctrl lets go of it",
        };
        let on = ed.mode == mode;
        let press = key(ui, place, Key::new(name, help).lit(on, color));
        let ink = if on { C::WHITE } else { LABEL };
        text(ui, place.center(), Align2::CENTER_CENTER, 8., ink, name);
        if press.clicked() {
            ed.mode = mode;
        }
    }
}
fn midi_grid(studio: &mut Studio, ui: &mut egui::Ui, o: egui::Pos2, ed: &mut Editor) {
    let both = ed.both_steps;
    well(
        ui,
        at(
            o,
            if both { 2. } else { 8. },
            5.,
            if both { 33. } else { 22. },
            155.,
        ),
    );
    if !both {
        let area = at(o, 12., 6., 14., 12.);
        let press = key(
            ui,
            area,
            Key::new("Grid/Nudge Display", "Switch between Grid and Nudge"),
        );
        icons::mark(ui, area, "dropdown-small", LABEL);
        if press.clicked() {
            ed.show_nudge = !ed.show_nudge;
        }
    }
    for nudge in [false, true] {
        if !both && nudge != ed.show_nudge {
            continue;
        }
        let top = if !both {
            12.
        } else if nudge {
            20.
        } else {
            4.
        };
        let label = at(o, top, 19., 14., 35.);
        let place = at(o, top, 55., 14., 103.);
        let (name, art, value) = if nudge {
            text(
                ui,
                label.center(),
                Align2::CENTER_CENTER,
                9.,
                C::WHITE,
                "Nudge",
            );
            let v = studio.nudge_value();
            ("Nudge value", v.art(), v.name())
        } else {
            let press = key(
                ui,
                label,
                Key::new("Show Grid", "Show grid lines").lit(ed.lines, NUMBER_DIM),
            );
            text(
                ui,
                label.center(),
                Align2::CENTER_CENTER,
                8.,
                if ed.lines { C::WHITE } else { LABEL },
                "Grid",
            );
            if press.clicked() {
                ed.lines = !ed.lines;
            }
            ("Grid value", ed.grid.art(), ed.grid.name())
        };
        let mut words = place;
        if let Some(art) = art {
            icons::mark(ui, place.with_max_x(place.left() + 14.), art, NUMBER);
            words = place.with_min_x(place.left() + 16.);
        }
        let press = popup(ui, words, name, name, &value);
        egui::Popup::menu(&press)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                if nudge {
                    studio.nudge_menu(ui);
                } else {
                    values(ui, &mut ed.grid);
                }
            });
    }
}
/// Both return whether the arrangement was changed.
fn display_menu(ui: &mut egui::Ui, ed: &mut Editor, layout: &mut Layout) -> bool {
    let mut changed = layout.choice(ui, Part::Quantize);
    changed |= layout.choice(ui, Part::Selection);
    ui.checkbox(&mut ed.expanded, "Expanded Edit Tools");
    ui.checkbox(&mut ed.both_steps, "Expanded Grid/Nudge Display");
    changed |= layout.choice(ui, Part::Input);
    ui.checkbox(&mut ed.list, "Track List");
    changed
}
fn window_menu(ui: &mut egui::Ui, ed: &mut Editor, layout: &mut Layout) -> bool {
    let changed = display_menu(ui, ed, layout);
    ui.separator();
    ui.menu_button("Display Options", |ui| {
        ui.checkbox(&mut ed.pitch_names, "Pitch Label on Notes");
        ui.checkbox(&mut ed.key_names, "Pitch Label on Keyboard");
        ui.checkbox(&mut ed.velocities, "Velocity on Notes");
    });
    ui.menu_button("Scrolling", |ui| {
        for (value, name) in [
            (Scrolling::No, "No Scrolling"),
            (Scrolling::After, "After Playback"),
            (Scrolling::Page, "Page"),
            (Scrolling::Continuous, "Continuous"),
            (Scrolling::Center, "Center Playhead"),
            (Scrolling::Follow, "Follow Edit Window"),
        ] {
            skin::radio_value(ui, &mut ed.scrolling, value, name);
        }
    });
    ui.separator();
    ui.checkbox(&mut ed.above, "Keep Window On Top");
    changed
}
fn notes_menu(
    ui: &mut egui::Ui,
    ed: &mut Editor,
    any: bool,
    holds: bool,
    unmute: bool,
    asked: &mut Option<Ask>,
) {
    ui.menu_button("Tools", |ui| {
        for (kit, name) in [
            (Kit::Zoom, "Zoomer"),
            (Kit::Trim, "Trim"),
            (Kit::Select, "Selector"),
            (Kit::Grab, "Grabber"),
            (Kit::Scrub, "Scrubber"),
            (Kit::Pencil, "Pencil"),
            (Kit::Smart, "Smart"),
        ] {
            if ui.selectable_label(ed.kit == kit, name).clicked() {
                ed.kit = kit;
                ui.close();
            }
        }

        ui.menu_button("Pencil Tools", |ui| shapes(ui, ed));
    });
    ui.menu_button("Insert", |ui| {
        for (name, kind) in [
            ("Key Signature…", Insert::Key),
            ("Meter…", Insert::Meter),
            ("Chord Symbol…", Insert::Chord),
            ("Marker on Ruler", Insert::Ruler),
            ("Marker on Track", Insert::Track),
        ] {
            let enabled = !matches!(kind, Insert::Track) || !ed.pencil.is_empty();
            if ui.add_enabled(enabled, egui::Button::new(name)).clicked() {
                *asked = Some(Ask::Insert(kind));
                ui.close();
            }
        }
    });
    ui.separator();
    for (name, act, on) in [
        ("Cut", Do::Cut, any),
        ("Copy", Do::Copy, any),
        ("Paste", Do::Paste, holds),
        ("Merge", Do::Merge, holds),
        ("Clear", Do::Clear, any),
        ("Separate", Do::Separate, true),
        ("Consolidate", Do::Consolidate, any),
        (
            if unmute { "Unmute" } else { "Mute" },
            Do::Mute(!unmute),
            !ed.hand.chosen.is_empty(),
        ),
    ] {
        if ui.add_enabled(on, egui::Button::new(name)).clicked() {
            *asked = Some(Ask::Command(act));
            ui.close();
        }
    }
    if ui
        .add_enabled(
            !ed.shown.is_empty(),
            egui::Button::new("MIDI Real-Time Properties"),
        )
        .clicked()
    {
        *asked = Some(Ask::Properties);
        ui.close();
    }
    if ui
        .add_enabled(
            !ed.shown.is_empty(),
            egui::Button::new("MIDI Playback Values"),
        )
        .clicked()
    {
        *asked = Some(Ask::PlaybackValues);
        ui.close();
    }
    if ui.button("MIDI Operations").clicked() {
        *asked = Some(Ask::Operations);
        ui.close();
    }
    ui.separator();
    if ui
        .add_enabled(
            !ed.docked && !ed.shown.is_empty(),
            egui::Button::new("Open In Docked MIDI Editor"),
        )
        .clicked()
    {
        *asked = Some(Ask::Dock);
        ui.close();
    }
    if ui.button("Open In Untargeted MIDI Editor").clicked() {
        *asked = Some(Ask::Twin);
        ui.close();
    }
    let score = egui::Button::new("Open In Score Editor");
    if ui.add_enabled(!ed.score, score).clicked() {
        *asked = Some(Ask::Score);
        ui.close();
    }
    if ui.button("Open In MIDI Event List").clicked() {
        *asked = Some(Ask::Events);
        ui.close();
    }
    if !ed.score
        && ui
            .selectable_label(ed.roll_width.is_some(), "Display Notation")
            .clicked()
    {
        *asked = Some(Ask::Notation);
        ui.close();
    }
}
/// A scroll bar along the longer side of a place. Positions are parts of the
/// whole. Returns where the view begins once it was moved.
fn slider(ui: &mut egui::Ui, area: Rect, name: &str, from: f32, part: f32) -> Option<f32> {
    let upright = area.height() > area.width();
    let long = if upright { area.height() } else { area.width() };
    ui.painter().rect_filled(area, 0., BG);
    let thumb = (long * part.clamp(0., 1.)).max(24.).min(long);
    let room = long - thumb;
    let rest = 1. - part;
    let start = if rest > 0. {
        (from / rest).clamp(0., 1.) * room
    } else {
        0.
    };
    let across = |a: f32, b: f32| match upright {
        true => Rect::from_min_max(
            pos2(area.left() + 2., area.top() + a),
            pos2(area.right() - 2., area.top() + b),
        ),
        false => Rect::from_min_max(
            pos2(area.left() + a, area.top() + 2.),
            pos2(area.left() + b, area.bottom() - 2.),
        ),
    };
    let touch = ui.interact(area, ui.id().with(name), egui::Sense::click_and_drag());
    let lit = touch.hovered() || touch.dragged();
    let face = if lit { FACE_OVER } else { FACE };
    ui.painter()
        .rect_filled(across(start, start + thumb), 5., face);
    if room <= 0. {
        return None;
    }
    let delta = touch.drag_delta();
    let by = if upright { delta.y } else { delta.x };
    if touch.dragged() && by != 0. {
        return Some(((start + by) / room).clamp(0., 1.) * rest);
    }
    let at = touch.interact_pointer_pos().filter(|_| touch.clicked())?;
    let at = if upright {
        at.y - area.top()
    } else {
        at.x - area.left()
    };
    Some(((at - thumb / 2.) / room).clamp(0., 1.) * rest)
}

#[cfg(test)]
#[path = "midi_editor_tests.rs"]
mod tests;
