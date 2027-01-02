//! Choosing tracks, and the commands of the Track menu and of the menu behind
//! a track's name. Each one is a single undo step.
use super::*;
use brotools_engine::{BatchRename, Clips, Committed, Duplicate, Extraction, Kind, SortBy, Track};
pub(super) const EXTRACT: &str = "Extract MIDI to New Track";
pub(super) const COPY_MIDI: &str = "Copy Audio as MIDI";
use egui::{Key, Modifiers};
use skin::*;
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Board {
    /// Counts only while it holds the track that was picked last.
    pub chosen: BTreeSet<usize>,
    pub dialog: Option<Dialog>,
    /// The tracks that were hidden before the last change to that.
    pub hidden: Option<BTreeSet<Option<u64>>>,
    /// The selection from before a dialog, for when nothing comes of it.
    pub before: Option<Choice>,
    pub kept: groups::Kept,
    /// What takes the letters.
    pub focus: focus::Focus,
    /// The start of a name or of a group's letters as typed, and when.
    pub typed: (String, f64),
    /// The clip without a track that was chosen in the Clip List, and whether
    /// the list still has to show it.
    pub sought: Option<(brotools_engine::Row, bool)>,
    /// A track name that is being dragged.
    pub drag: Option<usize>,
}
impl Board {
    pub fn pick(&mut self, track: usize) {
        self.chosen = BTreeSet::from([track]);
    }
    /// What was typed ends after a pause.
    pub fn forget_typed(&mut self, now: f64) {
        if now - self.typed.1 > 1. {
            self.typed.0.clear();
        }
    }
    /// Give the letters to this part, which ends what was typed.
    pub fn focus_on(&mut self, to: focus::Focus) {
        self.focus = to;
        self.typed.0.clear();
    }
    /// A click on an a–z button.
    pub fn press_focus(&mut self, own: focus::Focus) {
        self.focus_on(match self.focus == own {
            true => focus::Focus::Off,
            false => own,
        });
    }
}
/// What an edit of the session leaves in use.
#[derive(Default)]
pub(super) struct InUse {
    target: Option<usize>,
    chosen: BTreeSet<usize>,
    /// The selection or the insertion point in a lane.
    span: Option<tools::Span>,
    /// There was one, and its lane or its track is gone or out of sight.
    lost: bool,
}
/// Everything that says what is selected.
pub(super) struct Choice {
    span: Option<tools::Span>,
    clip: Option<(usize, usize)>,
    target: Option<usize>,
    chosen: BTreeSet<usize>,
    /// The lane in use was gone, and nothing was chosen since.
    lost: bool,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Do {
    New,
    Click,
    Group(groups::Act),
    Rename,
    Batch,
    Sort(SortBy),
    Duplicate,
    SwitchInstrument,
    Extract,
    Split,
    Active(bool),
    Delete,
    Hide(bool),
    HideOff,
    ShowOnly,
    ShowAll,
    HideAll,
    /// Hide or show the tracks of one kind.
    Kind(Kind, bool),
    Render(freeze::Press),
    Restore,
    Scroll,
    /// Show the clips of MIDI tracks, or their notes.
    NoteClips(bool),
    /// Show the events of a MIDI track as a list.
    Events,
    NewFolder,
    /// Into the folder with this number, or out of all of them.
    Into(Option<u32>),
    /// Open or close folders. A track in one closes that.
    Fold,
    FoldThis(usize),
    /// Show a hidden track or hide a shown one.
    Eye(usize),
    Convert,
    Coalesce,
    CoalesceTrim,
    /// Mute these sends, or have all of them back.
    MuteSends(Bank),
    ClearClips,
    Playlist(playlists::Act),
}
/// Which sends of a track, by their columns.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Bank {
    All,
    First,
    Second,
}
impl Bank {
    fn slots(self) -> std::ops::Range<usize> {
        match self {
            Self::All => 0..usize::MAX,
            Self::First => 0..5,
            Self::Second => 5..10,
        }
    }
}
pub(super) enum Dialog {
    Duplicate(Duplicate),
    Extract(Extraction),
    CopyMidi(Extraction, Vec<brotools_engine::Clip>),
    /// Some of the tracks to delete are folders with tracks in them.
    Delete {
        folders: bool,
    },
    Folder {
        name: String,
        routing: bool,
        route: bool,
    },
    Group(Box<groups::Draft>),
    Name(names::Naming),
    Batch(Box<BatchRename>),
    Playlist(playlists::Naming),
    Unused(playlists::Unused),
    Instrument {
        before: Box<Session>,
        at: usize,
        rows: Vec<usize>,
        pick: Option<usize>,
    },
    Either(Box<Either>),
}
/// The session with the level of a VCA master kept in its members, and without.
pub(super) struct Either {
    before: Session,
    /// Or why it cannot be done.
    kept: std::result::Result<Session, String>,
    lost: std::result::Result<Session, String>,
    done: &'static str,
}

/// Which tracks have a place in the windows.
pub(super) fn seen(doc: &Session, i: usize) -> bool {
    doc.is_shown(i) && !doc.is_folded(i)
}
/// The audio tracks that a selection on these reaches: not the hidden ones,
/// but the other tracks of edit groups and whatever is in folders.
pub(super) fn reach(doc: &Session, tracks: impl IntoIterator<Item = usize>) -> BTreeSet<usize> {
    let known = tracks.into_iter().filter(|&i| i < doc.tracks.len());
    let own = known.filter(|&i| seen(doc, i)).collect();
    let mut all = doc.linked(doc.edit_tracks(&own));
    // Both sides of a pair, or neither.
    all.retain(|&i| doc.linked([i]).iter().all(|&n| doc.is_shown(n)));
    all
}
/// The folder that a track is in.
fn folder_of(doc: &Session, i: usize) -> Option<usize> {
    let id = doc.tracks.get(i)?.props.within?;
    let mut all = doc.tracks.iter();
    all.position(|t| t.props.folder.is_some_and(|f| f.id == id))
}
/// Where a dragged track lands: ahead of a place in the order, in a folder or
/// at the top level.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Landing {
    to: usize,
    into: Option<usize>,
    /// The row that the mark goes to, and whether all of it lights up.
    row: usize,
    whole: bool,
    after: bool,
}
fn landing(doc: &Session, row: usize, part: f32) -> Landing {
    let track = &doc.tracks[row];
    let into = folder_of(doc, row);
    let pair = doc.linked([row]);
    let first = pair.first().map_or(row, |&i| i.min(row));
    let last = pair.last().map_or(row, |&i| i.max(row));
    let spot = Landing {
        to: first,
        into,
        row,
        whole: false,
        after: false,
    };
    match track.props.folder {
        Some(folder) if part >= 0.25 => {
            let whole = part < 0.75;
            let below = !whole && folder.closed;
            let end = doc.members(row).last().map_or(row, |&i| i);
            Landing {
                // On the folder is behind what it holds, below it ahead.
                to: if whole || below { end } else { row } + 1,
                into: if below { into } else { Some(row) },
                whole,
                after: true,
                ..spot
            }
        }
        Some(_) => spot,
        None if part < 0.5 => spot,
        None => Landing {
            to: last + 1,
            after: true,
            ..spot
        },
    }
}

/// The keys for tracks, and whether they go on while they are held.
pub(super) fn track_keys() -> Vec<(Modifiers, Key, Do, bool)> {
    let (all, alt, shift) = (Modifiers::COMMAND, Modifiers::ALT, Modifiers::SHIFT);
    let mut keys = playlists::keys();
    keys.extend([
        (all | alt | shift, Key::N, Do::NewFolder, false),
        (all, Key::G, Do::Group(groups::Act::New), false),
        (alt | shift, Key::D, Do::Duplicate, false),
        (alt | shift, Key::R, Do::Batch, false),
        (shift, Key::F, Do::Fold, false),
        (shift, Key::Q, Do::MuteSends(Bank::All), false),
        (shift, Key::Num4, Do::MuteSends(Bank::First), false),
        (shift, Key::Num5, Do::MuteSends(Bank::Second), false),
        (alt, Key::C, Do::ClearClips, false),
    ]);
    keys
}
/// What the menu behind a track's name needs to know of the session.
pub(super) struct Folders(Vec<(u32, String)>);
impl Folders {
    pub fn new(doc: &Session) -> Self {
        let folder = |t: &Track| Some((t.props.folder?.id, t.name.clone()));
        Self(doc.tracks.iter().filter_map(folder).collect())
    }
}
struct Picked(Option<Do>);
impl Picked {
    fn item(&mut self, ui: &mut egui::Ui, on: bool, name: &str, keys: &str, what: Do) {
        let button = key_table::button(ui, name, keys);
        if ui.add_enabled(on, button).clicked() {
            self.0 = Some(what);
            ui.close();
        }
    }
}
fn later(ui: &mut egui::Ui, names: &[&str]) {
    for name in names {
        ui.add_enabled(false, egui::Button::new(*name));
    }
}
/// The menu behind a track's name.
pub(super) fn menu(ui: &mut egui::Ui, track: &Track, folders: &Folders) -> Option<Do> {
    let mut p = Picked(None);
    let (props, kind) = (&track.props, track.kind());
    let hide = if props.hidden { "Show" } else { "Hide" };
    p.item(ui, true, hide, "", Do::Hide(!props.hidden));
    p.item(ui, true, "Hide and Make Inactive", "", Do::HideOff);
    let active = match props.inactive {
        true => "Make Active",
        false => "Make Inactive",
    };
    p.item(ui, true, active, "", Do::Active(props.inactive));
    p.item(ui, true, "Scroll Into View", "", Do::Scroll);
    if kind == Kind::Audio {
        p.item(ui, track.frozen.is_none(), EXTRACT, "", Do::Extract);
    }
    if track.midi.is_some() {
        p.item(ui, true, "Open in MIDI Event List", "Alt+=", Do::Events);
        let name = match props.note_clips {
            true => "Show Notes",
            false => "Show MIDI Clips",
        };
        let thawed = track.frozen.is_none();
        p.item(ui, thawed, name, "", Do::NoteClips(!props.note_clips));
    }
    ui.menu_button("Move To", |ui| {
        p.item(ui, true, "New Folder…", "", Do::NewFolder);
        let inside = props.within.is_some();
        p.item(ui, inside, "Top Level", "", Do::Into(None));
        ui.separator();
        for (id, name) in &folders.0 {
            let own = props.folder.is_some_and(|f| f.id == *id);
            let here = props.within == Some(*id);
            p.item(ui, !own && !here, name, "", Do::Into(Some(*id)));
        }
    });
    if let Some(folder) = props.folder {
        let name = if folder.closed {
            "Open Folder"
        } else {
            "Close Folder"
        };
        p.item(ui, true, name, "", Do::Fold);
    }
    ui.separator();
    p.0 = freeze::track_menu(ui, track).or(p.0);
    p.item(
        ui,
        kind != Kind::Folder,
        "Coalesce Trim Automation",
        "",
        Do::CoalesceTrim,
    );
    if kind == Kind::Vca {
        let name = "Coalesce VCA Master Automation";
        p.item(ui, true, name, "", Do::Coalesce);
    }
    ui.separator();
    p.item(ui, true, "New…", "", Do::New);
    p.item(ui, true, "Rename…", "", Do::Rename);
    p.item(ui, true, "Batch Rename…", "Alt+Shift+R", Do::Batch);
    p.item(ui, true, "Duplicate…", "", Do::Duplicate);
    if kind == Kind::Audio {
        p.item(ui, true, "Split Into Mono", "", Do::Split);
    }
    if kind == Kind::Auxiliary {
        let name = "Convert Aux to Routing Folder";
        p.item(ui, true, name, "", Do::Convert);
    }
    p.item(ui, true, "Delete…", "", Do::Delete);
    p.0
}
/// The tracks in a folder whose clips show on its lane.
pub(super) fn inside(doc: &Session, folder: usize) -> Vec<usize> {
    let mut all = Vec::from_iter(doc.members(folder));
    all.retain(|&i| doc.tracks[i].kind() == Kind::Audio && !doc.is_aside(i));
    all
}
/// Blocks for the clips of the tracks in a folder.
pub(super) fn overview(
    p: &egui::Painter,
    doc: &Session,
    folder: usize,
    lane: Rect,
    x: impl Fn(u64) -> f32,
) {
    let tracks = inside(doc, folder);
    let tall = (lane.height() - 4.) / tracks.len().max(1) as f32;
    for (n, &i) in tracks.iter().enumerate() {
        let top = lane.top() + 2. + n as f32 * tall;
        let ink = tracks::color(doc, i).gamma_multiply(0.7);
        for clip in doc.tracks[i].sounding() {
            let across = x(clip.start)..=x(clip.start + clip.frames);
            let place = Rect::from_x_y_ranges(across, top..=top + (tall - 1.).max(1.));
            if place.intersects(lane) {
                p.rect_filled(place, 0., ink);
            }
        }
    }
}

impl Studio {
    /// The chosen tracks, or the one that was picked by a click in its lane.
    pub(super) fn chosen(&self) -> BTreeSet<usize> {
        let Some(doc) = &self.doc else {
            return BTreeSet::new();
        };
        let own = |i: &usize| *i < doc.tracks.len() && !doc.is_aside(*i);
        let one = self.paste_target.or(self.selection.map(|s| s.0));
        match one.filter(own) {
            Some(i) if self.board.chosen.contains(&i) => {
                self.board.chosen.iter().copied().filter(own).collect()
            }
            one => one.into_iter().collect(),
        }
    }
    /// Select clips that an edit made, unless that would take in others.
    pub(super) fn pick_made(&mut self, clips: &Clips) {
        self.selection = clips.first().copied();
        if !self.area().is_ok_and(|a| a.clips == *clips) {
            self.selection = None;
        }
    }
    /// The track, the chosen ones and the lane in use, as they are in this
    /// session. The lanes have gone along with their tracks already.
    pub(super) fn in_use(&self, doc: &Session, places: &[Option<usize>]) -> InUse {
        let place = |i: usize| places.get(i).copied().flatten();
        let target = self.paste_target.or(self.selection.map(|s| s.0));
        let own = self.span.as_ref().filter(|_| self.selection.is_none());
        let lane = own.and_then(|s| Some((s, s.lane()?)));
        let span = lane.and_then(|(span, lane)| {
            let i = place(*span.tracks().start())?;
            self.lane_at(doc, i, lane)?;
            Some(tools::Span::over(i..=i, &span.range()).in_lane(Some(lane)))
        });
        InUse {
            target: target.and_then(place),
            chosen: self
                .board
                .chosen
                .iter()
                .copied()
                .filter_map(place)
                .collect(),
            lost: lane.is_some() && span.is_none(),
            span,
        }
    }
    pub(super) fn use_again(&mut self, own: InUse) {
        if own.lost {
            return self.lose_lane();
        }
        self.paste_target = own.target;
        self.board.chosen = own.chosen;
        self.span = own.span;
    }
    /// The lane in use is gone. Nothing takes its place, so that no command for
    /// points gets to clips. Select All waits for something to be chosen.
    pub(super) fn lose_lane(&mut self) {
        self.choose(BTreeSet::new());
        self.auto_lanes.lost = true;
    }
    /// Whether that is so, and nothing was chosen since.
    pub(super) fn lost_lane(&self) -> bool {
        let any = self.selection.is_some() || self.span.is_some() || self.paste_target.is_some();
        self.auto_lanes.lost && !any
    }
    /// The insertion point at this place in the lane in use, if one is.
    pub(super) fn point_in_lane(&self, at: u64) -> Option<tools::Span> {
        let (track, lane, _) = self.chosen_lane()?;
        Some(tools::Span::new(track, at.min(self.end)).in_lane(Some(lane)))
    }
    /// The tracks that an edit made or changed. A lane stays in use, and after
    /// one that is gone nothing is.
    pub(super) fn choose_made(&mut self, tracks: BTreeSet<usize>) {
        if self.lost_lane() {
            return;
        }
        let own = self.chosen_lane().and_then(|_| self.span.clone());
        self.choose(tracks);
        if let Some(span) = own {
            self.paste_target = Some(*span.tracks().start());
            self.span = Some(span);
        }
    }
    /// Edits can hand over all lanes they moved or made. Playlists that are not
    /// showing are never chosen.
    pub(super) fn choose(&mut self, mut tracks: BTreeSet<usize>) {
        tracks.retain(|&i| self.doc.as_ref().is_none_or(|d| !d.is_aside(i)));
        self.span = None;
        self.selection = None;
        self.paste_target = tracks.first().copied();
        self.board.chosen = tracks;
    }
    /// A click on a track's name.
    pub(super) fn click_name(&mut self, i: usize, held: Modifiers) {
        if start::is_held(held) {
            // Only shows it, with Shift.
            self.reveal = held.shift.then_some(i).or(self.reveal);
            return;
        }
        self.picked();
        let Some(doc) = &self.doc else { return };
        let mut chosen = self.chosen();
        if held.alt {
            let all = (0..doc.tracks.len()).filter(|&n| seen(doc, n));
            let all = all.collect();
            return self.choose(if chosen.contains(&i) {
                BTreeSet::new()
            } else {
                all
            });
        }
        if held.command {
            let on = !chosen.remove(&i);
            if on {
                chosen.insert(i);
            }
            self.choose(chosen);
            if on {
                self.paste_target = Some(i);
            }
            return;
        }
        let from = self
            .paste_target
            .filter(|_| held.shift && !chosen.is_empty());
        let Some(from) = from else {
            return self.pick(i);
        };
        let range = (from.min(i)..=from.max(i)).filter(|&n| seen(doc, n));
        chosen.extend(range);
        self.choose(chosen);
        // The next range starts where this one did.
        self.paste_target = Some(from);
    }

    pub(super) fn track_do(&mut self, what: Do) {
        if let Err(e) = self.track_command(what) {
            self.status = format!("Error · {e}");
        }
    }
    /// The same on a track that may not be among the chosen ones.
    pub(super) fn track_do_on(&mut self, i: usize, what: Do) {
        if what == Do::Events {
            return self.open_event_list(Some(i));
        }
        if let Do::Playlist(act) = what {
            // For this track alone, whatever is selected, and that stays selected.
            if let Err(e) = self.playlist_act(act, Some(i)) {
                self.status = format!("Error · {e}");
            }
            return;
        }
        let before = self.choice();
        if !self.chosen().contains(&i) {
            self.pick(i);
        }
        let done = self.track_command(what);
        if done.is_err() || self.board.dialog.is_some() || self.dialog.is_some() {
            self.board.before = Some(before);
        }
        if let Err(e) = done {
            self.choose_again();
            self.status = format!("Error · {e}");
        }
    }
    /// Heard at once, also while it plays or records.
    pub(super) fn mute_sends(
        &mut self,
        tracks: &BTreeSet<usize>,
        slots: std::ops::Range<usize>,
        on: bool,
    ) -> Result<()> {
        self.press_mutes(on, |d| d.mute_sends(tracks, slots.clone(), on))
            .map(drop)
    }
    /// Nothing came of a command that chose its track first.
    pub(super) fn choose_again(&mut self) {
        if let Some(old) = self.board.before.take() {
            self.choose_back(old);
        }
    }
    /// All that is chosen, to put it back after something that needs another
    /// choice for a moment, or that lets go of it.
    pub(super) fn choice(&self) -> Choice {
        Choice {
            span: self.span.clone(),
            clip: self.selection,
            target: self.paste_target,
            chosen: self.board.chosen.clone(),
            lost: self.lost_lane(),
        }
    }
    pub(super) fn choose_back(&mut self, old: Choice) {
        (self.span, self.selection) = (old.span, old.clip);
        (self.paste_target, self.board.chosen) = (old.target, old.chosen);
        self.auto_lanes.lost = old.lost;
        self.settle_use();
    }
    fn track_command(&mut self, what: Do) -> Result<()> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let chosen = self.chosen();
        let some = || match chosen.is_empty() {
            true => Err("select a track first"),
            false => Ok(chosen.clone()),
        };
        match what {
            Do::New => self.new_tracks(),
            Do::Click => self.create_click()?,
            Do::SwitchInstrument => {
                if self.tape.live.is_some() {
                    return Err("stop recording before switching playlists".into());
                }
                let original = self
                    .original
                    .clone()
                    .ok_or("open the original PTX session")?;
                let rows = chosen.iter().copied().collect::<Vec<_>>();
                let [a, b] = rows.as_slice() else {
                    return Err("choose the instrument and its alternate".into());
                };
                self.rework("Switched instrument playlists", |next, _, _| {
                    original.switch_instrument(next, *a, *b)?;
                    Ok(chosen.clone())
                })?;
            }
            Do::Extract => {
                if some()?
                    .iter()
                    .any(|&i| doc.tracks[i].kind() != Kind::Audio || doc.tracks[i].frozen.is_some())
                {
                    return Err("select unfrozen audio tracks to extract MIDI".into());
                }
                self.board.dialog = Some(Dialog::Extract(Extraction::Melodic));
            }
            Do::Group(act) => self.group_act(act)?,
            Do::Rename => {
                let own = *some()?.first().ok_or("select a track first")?;
                // The one that was clicked last, among several.
                let at = self.paste_target.filter(|i| chosen.contains(i));
                let naming = names::Naming::new(doc, at.unwrap_or(own));
                self.board.dialog = Some(Dialog::Name(naming));
            }
            Do::Batch => {
                some()?;
                self.board.dialog = Some(Dialog::Batch(Box::default()));
            }
            Do::Sort(by) => self.sort_tracks(by)?,
            Do::Duplicate => {
                some()?;
                self.board.dialog = Some(Dialog::Duplicate(Duplicate::default()));
            }
            Do::Split => {
                let tracks = some()?;
                self.rework("Split into mono tracks", |d, path, pool| {
                    d.split_to_mono(path, pool, &tracks)
                })?;
            }
            Do::MuteSends(bank) => {
                let slots = bank.slots();
                let tracks = some()?;
                // As they are heard, which automation may have changed.
                let mutes = tracks.iter().flat_map(|&i| {
                    let track = self.riding.shown(doc, i, self.cursor);
                    let own = track.routing.sends.iter();
                    let own = own.take(slots.end).skip(slots.start);
                    own.map(|s| s.mute).collect::<Vec<_>>()
                });
                let mutes = mutes.collect::<Vec<_>>();
                if mutes.is_empty() {
                    return Err("there is no send here".into());
                }
                self.mute_sends(&tracks, slots, mutes.contains(&false))?;
            }
            Do::ClearClips => self.meters.darken(),
            Do::Playlist(act) => self.playlist_act(act, None)?,
            Do::Render(press) => {
                let first = some()?.first().copied();
                self.press_render(first.ok_or("select a track first")?, press);
            }
            Do::Active(on) => {
                let tracks = some()?;
                let done = if on { "Made active" } else { "Made inactive" };
                self.rework(done, |d, _, _| {
                    d.set_active(&tracks, on)?;
                    Ok(tracks)
                })?;
            }
            Do::NoteClips(on) => {
                let mut tracks = some()?;
                tracks.retain(|&i| doc.tracks[i].midi.is_some());
                let done = if on {
                    "Showing MIDI clips"
                } else {
                    "Showing notes"
                };
                self.editors.edit.let_go();
                self.rework(done, |d, _, _| {
                    for &i in &tracks {
                        d.show_note_clips(i, on)?;
                    }
                    Ok(tracks)
                })?;
            }
            Do::HideOff => {
                let tracks = some()?;
                self.noting(|s| {
                    s.rework("Hidden and made inactive", |d, _, _| {
                        d.set_active(&tracks, false)?;
                        d.set_hidden(&tracks, true)?;
                        Ok(tracks)
                    })
                })?;
            }
            Do::Delete => {
                let folders = some()?.iter().any(|&i| !doc.members(i).is_empty());
                self.board.dialog = Some(Dialog::Delete { folders });
            }
            Do::Hide(on) => {
                let tracks = some()?;
                self.hide(|d| d.set_hidden(&tracks, on))?;
            }
            Do::ShowOnly => {
                let tracks = some()?;
                self.hide(|d| d.show_only(&tracks))?;
            }
            Do::ShowAll | Do::HideAll => {
                let all = doc.rows().collect::<BTreeSet<_>>();
                if !all.is_empty() {
                    self.hide(|d| d.set_hidden(&all, what == Do::HideAll))?;
                }
            }
            Do::Kind(kind, on) => {
                let all = doc.rows().filter(|&i| doc.tracks[i].kind() == kind);
                let all = all.collect::<BTreeSet<_>>();
                if all.is_empty() {
                    return Err("there is no track of this type".into());
                }
                self.hide(|d| d.set_hidden(&all, on))?;
            }
            Do::Restore => {
                let hidden = self.board.hidden.clone();
                let hidden = hidden.ok_or("no tracks were shown or hidden yet")?;
                self.hide(|d| {
                    for t in &mut d.tracks {
                        t.props.hidden = hidden.contains(&t.props.mark.id());
                    }
                    Ok(())
                })?;
            }
            Do::Scroll => self.reveal = some()?.first().copied(),
            Do::Events => self.open_event_list(None),
            Do::NewFolder => {
                some()?;
                let output = |n: &String| doc.outputs.iter().any(|o| o.name == *n);
                let taken = |n: &String| output(n) || doc.tracks.iter().any(|t| t.name == *n);
                let mut names = (1..).map(|n| format!("Folder {n}"));
                self.board.dialog = Some(Dialog::Folder {
                    name: names.find(|n| !taken(n)).unwrap_or_default(),
                    routing: false,
                    route: false,
                });
            }
            Do::Into(folder) => {
                let tracks = some()?;
                let mut all = doc.tracks.iter();
                let into = folder.map(|id| {
                    let at = all.position(|t| t.props.folder.is_some_and(|f| f.id == id));
                    at.ok_or("this folder is gone")
                });
                let into = into.transpose()?;
                // Behind what the folder holds, or behind all folders around.
                let to = match into {
                    Some(at) => doc.members(at).last().map_or(at, |&i| i) + 1,
                    None => {
                        let mut top = *tracks.last().ok_or("select a track first")?;
                        while let Some(up) = folder_of(doc, top) {
                            top = up;
                        }
                        doc.members(top).last().map_or(top, |&i| i) + 1
                    }
                };
                self.rework("Moved", |d, _, _| d.move_tracks(&tracks, to, into))?;
            }
            Do::Fold => {
                let own = some()?
                    .into_iter()
                    .filter_map(|i| match doc.tracks[i].props.folder {
                        Some(_) => Some(i),
                        None => folder_of(doc, i),
                    });
                let own = own.collect::<BTreeSet<_>>();
                let first = own.first().ok_or("select a folder first")?;
                let closed = doc.tracks[*first].props.folder.is_some_and(|f| f.closed);
                self.fold(&own, closed)?;
            }
            Do::FoldThis(i) => {
                let folder = doc.tracks.get(i).and_then(|t| t.props.folder);
                let closed = folder.ok_or("choose a folder")?.closed;
                self.fold(&BTreeSet::from([i]), closed)?;
            }
            Do::Eye(i) => {
                let on = doc.is_shown(i);
                self.hide(|d| d.set_hidden(&BTreeSet::from([i]), on))?;
            }
            Do::Convert => {
                let tracks = some()?;
                self.rework("Converted to a routing folder", |d, _, _| {
                    for &i in &tracks {
                        d.convert_to_folder(i)?;
                    }
                    Ok(tracks)
                })?;
            }
            Do::CoalesceTrim => self.coalesce_trim(&some()?)?,
            Do::Coalesce => {
                let tracks = some()?;
                self.rework("Coalesced the VCA master", |d, _, _| {
                    for &i in &tracks {
                        d.coalesce_vca(i)?;
                    }
                    Ok(tracks)
                })?;
            }
        }
        Ok(())
    }
    /// Prepare the session with other tracks. The edit returns those that are
    /// chosen afterwards.
    pub(super) fn rework(
        &mut self,
        done: &str,
        edit: impl FnOnce(&mut Session, &std::path::Path, &mut MediaPool) -> Result<BTreeSet<usize>>,
    ) -> Result<()> {
        self.commit_pending_mix();
        let before = self.doc.clone().ok_or("open a session")?;
        let (mut next, mut pool) = (before.clone(), self.pool.clone());
        let chosen = edit(&mut next, &self.path, &mut pool)?;
        self.adopt(before, next, pool, chosen, done)
    }
    pub(super) fn adopt(
        &mut self,
        before: Session,
        next: Session,
        pool: MediaPool,
        chosen: BTreeSet<usize>,
        done: &str,
    ) -> Result<()> {
        if next == before {
            self.status = "Nothing to change".into();
            return Ok(());
        }
        self.refresh(next, self.path.clone(), pool)?;
        self.history.record(before);
        // Playlists that do not show are not there to go to.
        let seen = |i: &&usize| self.doc.as_ref().is_none_or(|d| !d.is_aside(**i));
        self.reveal = chosen.iter().find(seen).copied();
        self.choose_made(chosen);
        self.status = done.into();
        Ok(())
    }
    /// An edit that changes no wiring, so the session goes on playing.
    pub(super) fn arrange(
        &mut self,
        done: &str,
        edit: impl FnOnce(&mut Session) -> Result<()>,
    ) -> Result<()> {
        self.commit_pending_mix();
        let before = self.doc.clone().ok_or("open a session")?;
        let mut next = before.clone();
        edit(&mut next)?;
        if next == before {
            self.status = "Nothing to change".into();
            return Ok(());
        }
        self.solo.update(&next);
        next.mark_clips();
        self.doc = Some(next);
        self.edits += 1;
        self.history.record(before);
        self.recovery.changed();
        self.mix();
        // A clip that is out of sight is no longer selected.
        let shows = |s: &(usize, usize)| self.doc.as_ref().is_some_and(|d| seen(d, s.0));
        self.selection = self.selection.filter(shows);
        self.settle_use();
        self.status = done.into();
        Ok(())
    }
    pub(super) fn hide(&mut self, edit: impl FnOnce(&mut Session) -> Result<()>) -> Result<()> {
        self.noting(|s| s.arrange("Changed which tracks show", edit))
    }
    /// Remember which tracks were hidden if this changes it.
    fn noting(&mut self, edit: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        let hidden = |s: &Self| {
            let tracks = s.doc.iter().flat_map(|d| &d.tracks);
            let hidden = tracks.filter(|t| t.props.hidden);
            hidden.map(|t| t.props.mark.id()).collect::<BTreeSet<_>>()
        };
        let before = hidden(self);
        edit(self)?;
        if hidden(self) != before {
            self.board.hidden = Some(before);
        }
        Ok(())
    }
    fn fold(&mut self, folders: &BTreeSet<usize>, open: bool) -> Result<()> {
        let done = if open {
            "Folder opened"
        } else {
            "Folder closed"
        };
        self.arrange(done, |d| d.open_folders(folders, open))
    }
    /// Run an edit that can take tracks away from a VCA master. If that shows,
    /// ask whether they keep its level.
    pub(super) fn either(
        &mut self,
        done: &'static str,
        edit: impl Fn(&mut Session, bool) -> Result<()>,
    ) -> Result<()> {
        self.commit_pending_mix();
        let before = self.doc.clone().ok_or("open a session")?;
        let run = |keep| {
            let mut next = before.clone();
            let done = edit(&mut next, keep).map_err(|e| e.to_string());
            done.map(|()| next)
        };
        let (kept, lost) = match (run(true), run(false)) {
            (Err(e), Err(_)) => return Err(e.into()),
            (Ok(kept), Ok(lost)) if kept == lost => {
                return self.adopt(before, kept, self.pool.clone(), self.chosen(), done);
            }
            both => both,
        };
        self.board.dialog = Some(Dialog::Either(Box::new(Either {
            before,
            kept,
            lost,
            done,
        })));
        Ok(())
    }

    pub(super) fn ask_copy_midi(&mut self) {
        let picked = self.work().and_then(|area| {
            let doc = self.doc.as_ref().ok_or("open a session")?;
            let clips = area
                .whole()?
                .iter()
                .map(|&(t, c)| doc.tracks[t].clips[c].clone());
            Ok(clips.collect())
        });
        match picked {
            Ok(clips) => self.ask_midi_for(clips),
            Err(e) => self.status = format!("Error · {e}"),
        }
    }

    pub(super) fn ask_midi_for(&mut self, clips: Vec<brotools_engine::Clip>) {
        if clips.is_empty() || clips.iter().any(|c| c.holds_notes()) {
            self.status = "Error · select audio clips first".into();
        } else {
            self.board.dialog = Some(Dialog::CopyMidi(Extraction::Melodic, clips));
        }
    }

    pub(super) fn track_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.board.dialog.take() else {
            return;
        };
        let mut save = None;
        let mut done = ctx.input(|i| i.key_pressed(Key::Escape));
        let mut ok = ctx.input(|i| i.key_pressed(Key::Enter));
        // The other of two answers.
        let mut other = false;
        let empty = blank();
        let doc = self.doc.as_ref().unwrap_or(&empty);
        let chosen = self.chosen();
        let copy = matches!(dialog, Dialog::CopyMidi(..));
        let id = egui::Id::new("track dialog").with(std::mem::discriminant(&dialog));
        egui::Modal::new(id).show(ctx, |ui| match &mut dialog {
            Dialog::Extract(mode) | Dialog::CopyMidi(mode,_) => {
                ui.set_width(335.);
                ui.heading("Audio to MIDI");
                ui.radio_value(mode,Extraction::Melodic,"Melodic · one pitch at a time");
                if ui.radio(matches!(mode,Extraction::Percussive(_)),"Percussive · one note per attack").clicked() {
                    *mode=Extraction::Percussive(36);
                }
                if let Extraction::Percussive(key)=mode{
                    ui.horizontal(|ui|{
                        ui.label("MIDI key");
                        ui.add(egui::DragValue::new(key).range(0..=127));
                    });
                }
                ui.label("Analyze source audio before effects, gain and fades.");
                let action=if copy{
                    ui.label("Paste the notes in the MIDI editor or on an instrument track in Notes view.");
                    COPY_MIDI
                }else{
                    ui.label("Each selected track gets a new instrument track beside it. The original audio stays in place.");
                    EXTRACT
                };
                ui.separator();
                ui.horizontal(|ui|{
                    done|=ui.button("Cancel").clicked();
                    ok|=ui.add(egui::Button::new(action).fill(PICKED)).clicked();
                });
            }
            Dialog::Duplicate(what) => {
                ui.set_width(260.);
                ui.heading("Duplicate Tracks");
                ui.horizontal(|ui| {
                    ui.label("Number of Duplicates:");
                    ui.add(egui::DragValue::new(&mut what.copies).range(1..=256));
                });
                ui.label("Data to Duplicate:");
                ui.add_enabled(false, egui::Checkbox::new(&mut true, "Active Playlist"));
                for (on, name) in [
                    (&mut what.alternates, "Alternate Playlists"),
                    (&mut what.automation, "Automation"),
                    (&mut what.inserts, "Inserts"),
                    (&mut what.sends, "Sends"),
                    (&mut what.groups, "Group Assignments"),
                    (&mut what.members, "All Member Tracks"),
                    (&mut what.after_last, "Insert after Last Selected Track"),
                ] {
                    ui.checkbox(on, name);
                }
                dialogs::buttons(ui, "OK", &mut ok, &mut done);
            }
            Dialog::Delete { folders } => {
                ui.set_width(340.);
                ui.heading("Delete Tracks");
                let clips = chosen.iter().any(|&i| !doc.tracks[i].clips.is_empty());
                ui.label(match chosen.len() {
                    1 => "Delete the selected track?".into(),
                    n => format!("Delete the {n} selected tracks?"),
                });
                if clips {
                    ui.label(
                        "Clips on them are removed from the session. No audio file is deleted.",
                    );
                }
                let own = doc.have_aside(&chosen, false);
                if own {
                    ui.label("Their alternate playlists are deleted with them.");
                }
                if *folders {
                    ui.label("Keep or delete the tracks in the selected folders?");
                    if !own && doc.have_aside(&chosen, true) {
                        ui.label("Delete Member Tracks also deletes their alternate playlists.");
                    }
                    ui.separator();
                    ui.horizontal(|ui| {
                        done |= ui.button("Cancel").clicked();
                        other = ui.button("Delete Member Tracks").clicked();
                        let main = egui::Button::new("Keep Member Tracks").fill(PICKED);
                        ok |= ui.add(main).clicked();
                    });
                } else {
                    dialogs::buttons(ui, "Delete", &mut ok, &mut done);
                }
            }
            Dialog::Folder {
                name,
                routing,
                route,
            } => {
                ui.set_width(320.);
                ui.heading("Move to New Folder");
                ui.horizontal(|ui| {
                    ui.label("Type:");
                    skin::radio_value(ui, routing, false, "Basic Folder");
                    skin::radio_value(ui, routing, true, "Routing Folder");
                });
                ui.add_enabled(
                    *routing,
                    egui::Checkbox::new(route, "Route Tracks to New Folder"),
                );
                ui.horizontal(|ui| {
                    ui.label("Name:");
                    let edit = ui.text_edit_singleline(name);
                    if ui.memory(|m| m.focused().is_none()) && !ok {
                        edit.request_focus();
                    }
                });
                dialogs::buttons(ui, "Create", &mut ok, &mut done);
            }
            Dialog::Group(draft) => draft.show(ui, doc, &mut ok, &mut done),
            Dialog::Name(naming) => naming.show(ui, doc, &mut ok, &mut done),
            Dialog::Batch(how) => names::batch(
                ui,
                how,
                None,
                &self.preferences.rename,
                &mut save,
                &mut ok,
                &mut done,
            ),
            Dialog::Playlist(naming) => naming.show(ui, &mut ok, &mut done),
            Dialog::Instrument{before,at,rows,pick} => {
                ui.heading("Instrument Playlists");
                ui.label(format!("Exchange the performance of {} with", before.title(*at)));
                egui::ScrollArea::vertical().max_height(260.).show(ui, |ui| {
                    for &i in rows.iter() {
                        ui.radio_value(pick, Some(i), format!("{} · {}", i + 1, before.title(i)));
                    }
                });
                ui.label("Track names, patches, mute settings and tempo stay in place.");
                dialogs::buttons(ui, "Exchange", &mut ok, &mut done);
                ok &= pick.is_some();
            }
            Dialog::Unused(unused) => unused.show(ui, &mut ok, &mut done),
            Dialog::Either(e) => {
                ui.set_width(360.);
                ui.heading("Coalesce VCA Master Automation");
                ui.label("Keep the level that the VCA master gave to these tracks?");
                if let Some(why) = e.kept.as_ref().err().or(e.lost.as_ref().err()) {
                    ui.label(why);
                }
                ok &= e.kept.is_ok();
                ui.separator();
                ui.horizontal(|ui| {
                    done |= ui.button("Cancel").clicked();
                    let button = egui::Button::new("Do Not Coalesce");
                    other = ui.add_enabled(e.lost.is_ok(), button).clicked();
                    let button = egui::Button::new("Coalesce").fill(PICKED);
                    ok |= ui.add_enabled(e.kept.is_ok(), button).clicked();
                });
            }
        });
        if let Some((i, rule)) = save {
            self.keep_rename(i, rule);
        }
        if done {
            self.choose_again();
            return;
        }
        if !ok && !other {
            self.board.dialog = Some(dialog);
            return;
        }
        let result = match &dialog {
            Dialog::CopyMidi(mode, clips) => self.copy_notes_from_audio(clips.clone(), *mode),
            Dialog::Extract(mode) => {
                let mode = *mode;
                self.render(EXTRACT, move |doc, path, pool, _, watch| {
                    let tracks = doc.extract_midi(path, pool, &chosen, mode, watch)?;
                    Ok(Committed {
                        tracks,
                        ..Default::default()
                    })
                })
            }
            Dialog::Duplicate(what) => {
                self.rework("Duplicated", |d, _, _| d.duplicate_tracks(&chosen, what))
            }
            Dialog::Delete { .. } => self.rework("Deleted", |d, _, _| {
                d.delete_tracks(&chosen, other)?;
                Ok(BTreeSet::new())
            }),
            Dialog::Folder {
                name,
                routing,
                route,
            } => self.rework("Moved to a new folder", |d, _, _| {
                let at = d.move_to_new_folder(&chosen, name.trim(), *routing, *route)?;
                Ok(BTreeSet::from([at]))
            }),
            Dialog::Group(draft) => self.put_draft(draft),
            Dialog::Name(naming) => self.put_names(naming),
            Dialog::Batch(how) => self.put_batch(&chosen, how),
            Dialog::Playlist(naming) => self.put_playlist(naming),
            Dialog::Instrument {
                before,
                at,
                pick: Some(b),
                ..
            } if self.doc.as_ref() == Some(before.as_ref()) && self.tape.live.is_none() => {
                let original = self.original.clone();
                self.rework("Switched instrument playlists", |next, _, _| {
                    original
                        .ok_or("open the original PTX session")?
                        .switch_instrument(next, *at, *b)?;
                    Ok(chosen)
                })
            }
            Dialog::Instrument { .. } => {
                Err("stop recording and reopen the playlist selector".into())
            }
            Dialog::Unused(unused) => self.delete_unused(unused),
            Dialog::Either(e) if self.doc.as_ref() != Some(&e.before) => {
                Err("the session has changed. Try the edit again.".into())
            }
            Dialog::Either(e) => {
                let next = if ok { &e.kept } else { &e.lost };
                let pool = self.pool.clone();
                match next.clone() {
                    Ok(next) => self.adopt(e.before.clone(), next, pool, chosen, e.done),
                    Err(e) => Err(e.into()),
                }
            }
        };
        if let Err(e) = result {
            self.status = format!("Error · {e}");
            // What was typed can be put right.
            if matches!(
                dialog,
                Dialog::Group(_)
                    | Dialog::Folder { .. }
                    | Dialog::Name(_)
                    | Dialog::Batch(_)
                    | Dialog::Playlist(_)
            ) {
                match &mut dialog {
                    Dialog::Name(naming) => naming.again(),
                    Dialog::Playlist(naming) => naming.again(),
                    _ => {}
                }
                self.board.dialog = Some(dialog);
            } else {
                self.choose_again();
            }
        }
        if self.board.dialog.is_none() {
            self.board.before = None;
        }
    }

    pub(super) fn track_menu(&mut self, ui: &mut egui::Ui) {
        if ui
            .add_enabled(self.doc.is_some(), egui::Button::new("Track Presets…"))
            .clicked()
        {
            self.open_track_presets();
            ui.close();
        }
        let chosen = self.chosen();
        let any = !chosen.is_empty();
        let first = chosen.first();
        let track = self
            .doc
            .as_ref()
            .zip(first)
            .and_then(|(d, &i)| d.tracks.get(i));
        let kinds = self
            .doc
            .iter()
            .flat_map(|d| chosen.iter().map(|&i| d.tracks[i].kind()));
        let kinds = kinds.collect::<Vec<_>>();
        let all = |kind| any && kinds.iter().all(|k| *k == kind);
        let off = track.is_some_and(|t| t.props.inactive);
        let folder = track.is_some_and(|t| t.props.folder.is_some() || t.props.within.is_some());
        let open = self.doc.is_some();
        let mut p = Picked(None);
        p.item(ui, open, "New…", "Ctrl+Shift+N", Do::New);
        if ui.button("New Instrument Track").clicked() {
            ui.close();
            if let Err(e) = self.add_midi(None) {
                self.status = format!("Error · {e}");
            }
        }
        p.item(ui, open, "Group…", "Ctrl+G", Do::Group(groups::Act::New));
        p.item(ui, any, "Duplicate…", "Alt+Shift+D", Do::Duplicate);
        p.item(
            ui,
            self.original.is_some() && chosen.len() == 2 && all(Kind::Instrument),
            "Switch Instrument Playlists",
            "",
            Do::SwitchInstrument,
        );
        p.item(ui, all(Kind::Audio), "Split Into Mono", "", Do::Split);
        p.item(ui, all(Kind::Audio), EXTRACT, "", Do::Extract);
        let name = if off { "Make Active" } else { "Make Inactive" };
        p.item(ui, any, name, "", Do::Active(off));
        p.item(ui, any, "Delete…", "", Do::Delete);
        ui.add_enabled_ui(any, |ui| {
            ui.menu_button("Mute Sends", |ui| {
                for (name, keys, bank) in [
                    ("All", "Shift+Q", Bank::All),
                    ("A–E", "Shift+4", Bank::First),
                    ("F–J", "Shift+5", Bank::Second),
                ] {
                    p.item(ui, any, name, keys, Do::MuteSends(bank));
                }
            });
        });
        ui.separator();
        let keys = "Ctrl+Alt+Shift+N";
        p.item(ui, any, "Move to New Folder…", keys, Do::NewFolder);
        p.item(ui, folder, "Open/Close Folder", "Shift+F", Do::Fold);
        let aux = all(Kind::Auxiliary);
        p.item(ui, aux, "Convert Aux to Routing Folder", "", Do::Convert);
        ui.separator();
        self.render_menu(ui);
        p.item(ui, open, "Create Click Track", "", Do::Click);
        let name = "Clear All Clip Indicators";
        p.item(ui, open, name, "Alt+C", Do::ClearClips);
        let trim = self
            .doc
            .as_ref()
            .is_some_and(|doc| chosen.iter().any(|&i| doc.tracks[i].has_trim()));
        p.item(ui, trim, "Coalesce Trim Automation", "", Do::CoalesceTrim);
        let vca = all(Kind::Vca);
        p.item(ui, vca, "Coalesce VCA Master Automation", "", Do::Coalesce);
        for (name, only) in [("Input Only", true), ("Auto Input", false)] {
            let name = format!("Set Record Tracks to {name}");
            let button = key_table::button(ui, &name, "Alt+K");
            if ui.add_enabled(self.arm.any()[0], button).clicked() {
                ui.close();
                self.arm.set_input(only);
            }
        }
        let button = key_table::button(ui, "Scroll To Track…", "Ctrl+Alt+F");
        if ui.add_enabled(open, button).clicked() {
            ui.close();
            self.scroll_to_track();
        }
        if let Some(what) = p.0 {
            self.track_do(what);
        }
    }
    /// The menu at the head of the Track List.
    pub(super) fn list_menu(&self, ui: &mut egui::Ui) -> Option<Do> {
        let any = !self.chosen().is_empty();
        let mut p = Picked(None);
        p.item(ui, true, "Show All Tracks", "", Do::ShowAll);
        p.item(ui, any, "Show Only Selected Tracks", "", Do::ShowOnly);
        const KINDS: [(Kind, &str); 7] = [
            (Kind::Audio, "Audio"),
            (Kind::Auxiliary, "Aux Input"),
            (Kind::Instrument, "Instrument"),
            (Kind::Master, "Master Fader"),
            (Kind::Vca, "VCA Master"),
            (Kind::RoutingFolder, "Routing Folder"),
            (Kind::Folder, "Basic Folder"),
        ];
        ui.menu_button("Show", |ui| {
            for (kind, name) in KINDS {
                p.item(ui, true, name, "", Do::Kind(kind, false));
            }
        });
        ui.separator();
        p.item(ui, true, "Hide All Tracks", "", Do::HideAll);
        p.item(ui, any, "Hide Selected Tracks", "", Do::Hide(true));
        ui.menu_button("Hide", |ui| {
            for (kind, name) in KINDS {
                p.item(ui, true, name, "", Do::Kind(kind, true));
            }
        });
        ui.separator();
        let was = self.board.hidden.is_some();
        let name = "Restore Previously Shown Tracks";
        p.item(ui, was, name, "", Do::Restore);
        ui.separator();
        ui.menu_button("Sort Tracks By", |ui| {
            for (by, name) in [
                (SortBy::Name, "Name"),
                (SortBy::Type, "Type"),
                (SortBy::EditGroup, "Edit Group"),
                (SortBy::MixGroup, "Mix Group"),
            ] {
                p.item(ui, true, name, "", Do::Sort(by));
            }
            later(ui, &["Voice"]);
        });
        p.0
    }
    /// Returns whether a key was one of the Track menu.
    pub(super) fn track_shortcuts(&mut self, ctx: &egui::Context) -> bool {
        let keys = track_keys();
        let hit = ctx.input_mut(|i| {
            let at = i.events.iter().position(|e| {
                let egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } = e
                else {
                    return false;
                };
                keys.iter()
                    .any(|k| k.1 == *key && start::exact(*modifiers, k.0))
            })?;
            match i.events.remove(at) {
                egui::Event::Key {
                    key,
                    modifiers,
                    repeat,
                    ..
                } => keys
                    .iter()
                    .find(|k| k.1 == key && start::exact(modifiers, k.0))
                    .map(|k| (k.2, repeat && !k.3)),
                _ => None,
            }
        });
        if let Some((what, false)) = hit {
            self.track_do(what);
        }
        hit.is_some()
    }

    /// Shows where a dragged track name lands, and moves the tracks there when
    /// it is let go. `rows` are the places of the tracks, side by side with
    /// `across`, and `area` is where they can be dropped.
    pub(super) fn drop_tracks(
        &mut self,
        ui: &egui::Ui,
        area: Rect,
        rows: &[(usize, Rect)],
        across: bool,
    ) {
        if tools::escaped(ui.ctx()) {
            self.board.drag = None;
        }
        let (Some(held), Some(doc)) = (self.board.drag, &self.doc) else {
            return;
        };
        let (at, down) = ui.input(|i| (i.pointer.latest_pos(), i.pointer.primary_down()));
        let Some(at) = at.filter(|p| area.contains(*p)) else {
            return;
        };
        let part = |r: &Rect| match across {
            true => (at.x - r.left()) / r.width(),
            false => (at.y - r.top()) / r.height(),
        };
        let row = rows.iter().find(|(_, r)| (0.0..1.).contains(&part(r)));
        let spot = match (row, rows.last()) {
            (Some((i, r)), _) => landing(doc, *i, part(r)),
            // Below all tracks is the end of the top level.
            (None, Some((i, r))) if part(r) >= 1. => Landing {
                to: doc.tracks.len(),
                into: None,
                row: *i,
                whole: false,
                after: true,
            },
            _ => match rows.first() {
                Some((i, r)) if part(r) < 0. => landing(doc, *i, 0.),
                _ => return,
            },
        };
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        if let Some((_, r)) = rows.iter().find(|(i, _)| *i == spot.row) {
            let p = ui.painter().with_clip_rect(area);
            let edge = Stroke::new(2_f32, ORANGE);
            let inset = spot.into.map_or(0, |f| doc.depth(f) + 1) as f32 * 8.;
            match (spot.whole, across, spot.after) {
                (true, ..) => {
                    p.rect_stroke(*r, 0., edge, egui::StrokeKind::Inside);
                }
                (_, true, after) => {
                    let x = if after { r.right() } else { r.left() };
                    p.vline(x, r.top() + inset..=r.bottom(), edge);
                }
                (_, false, after) => {
                    let y = if after { r.bottom() } else { r.top() };
                    p.hline(r.left() + inset..=r.right(), y, edge);
                }
            }
        }
        if down {
            return;
        }
        self.board.drag = None;
        let mut tracks = self.chosen();
        if !tracks.contains(&held) {
            tracks = BTreeSet::from([held]);
        }
        let moved = self.rework("Moved", |d, _, _| {
            d.move_tracks(&tracks, spot.to, spot.into)
        });
        if let Err(e) = moved {
            self.status = format!("Error · {e}");
        }
    }
}

#[cfg(test)]
#[path = "board_tests.rs"]
mod tests;
