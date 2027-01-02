//! Native editing surface. All document and filesystem work stays off the audio callback.
mod alternates;
mod arm;
mod arrange;
mod at_transients;
mod audiosuite;
mod auto_lanes;
mod auto_window;
mod automation;
mod beats;
mod board;
mod carry;
mod choices;
mod click;
mod clip_effects;
mod clip_list;
mod clip_view;
mod clipboard;
mod collaboration;
mod computer_keys;
mod configurations;
mod count;
mod curves;
mod cycle;
mod dashboard;
mod delay_view;
mod detective;
mod devices;
mod dialogs;
mod downmix;
mod drum_steps;
mod dynamic;
mod edit_dialogs;
mod edit_menus;
mod edit_panels;
mod edits;
mod elastic;
mod entry;
mod equipment;
mod event_list;
mod event_rows;
mod event_typing;
mod export_ptx;
mod faces;
mod field;
mod floats;
mod focus;
mod follow;
mod freeze;
mod gain_commands;
mod grooves;
mod groups;
mod hardware;
mod hear;
mod host_presets;
mod hosts;
mod icons;
mod import_data;
mod input_filter;
mod inputs;
mod key_table;
mod keylive;
mod keypad;
mod keytake;
mod lane_clip;
mod lane_edit;
mod lanes;
mod linking;
mod live;
mod locations;
mod machine;
mod master_meter;
mod media;
mod memory;
mod menus;
mod midi_edit;
mod midi_editor;
mod midi_heart;
mod midi_ops;
mod midi_out;
mod midi_projection;
mod midi_properties;
mod midi_track;
mod mix;
mod names;
mod notes;
mod nudge;
mod overwrite;
mod own_windows;
mod palette;
mod paths;
mod pdf;
mod picker;
mod playlists;
mod plugins;
mod preferences;
mod preflight;
mod presets;
mod project_notes;
mod ptx;
mod quantize_bar;
mod rates;
mod recovery;
mod revisions;
mod riding;
mod roll;
mod rolls;
mod routes;
mod rulers;
mod score_editor;
mod scripts;
mod search;
pub(crate) use scripts::send as send_script;
mod scrolling;
mod scrub;
mod sends;
mod session_setup;
mod signs;
mod skin;
mod solo;
mod sounds;
mod special;
mod start;
mod step_input;
mod strip;
mod surfaces;
mod surround;
mod sync;
mod tabbing;
mod templates;
mod tempo;
mod times;
mod toolbar;
mod tools;
mod track_presets;
mod tracks;
mod universe;
mod usage;
mod usual;
mod video;
mod wait;
mod waves;
mod window;
mod wire;
mod workspace;
mod zoom_toggle;
mod zooming;
use super::*;
use brotools_engine::{Depth, History, MediaPool};
use eframe::egui::{self, Align2, Color32 as C, FontId, Rect, RichText, Stroke, pos2, vec2};
pub(crate) use hosts::pool;
use picker::FileDialog;

const BG: C = skin::WINDOW;
const PANEL: C = skin::BAR;
const ACCENT: C = skin::NUMBER;
const DIM: C = skin::LABEL;
/// Room for the vertical scroll bar, and the height of the horizontal one.
const GUTTER: f32 = 14.;
/// Seconds until help shows beside the mouse.
const TIPS: f32 = 0.5;
const BOTTOM: f32 = 14.;
const PALETTE: [C; 6] = [
    ACCENT,
    C::from_rgb(139, 181, 255),
    C::from_rgb(230, 162, 251),
    C::from_rgb(250, 188, 109),
    C::from_rgb(247, 139, 152),
    C::from_rgb(155, 217, 248),
];

/// The look and the key rules of every window.
fn prepare(ctx: &egui::Context) {
    // There is one look, whatever the system has or changes to.
    ctx.set_theme(egui::Theme::Dark);
    let mut style = (*ctx.style()).clone();
    style.visuals = egui::Visuals::dark();
    skin::dress(&mut style);
    ctx.set_style(style);
    tools::menus_first(ctx);
    window::space_once(ctx);
    window::note_modals(ctx);
    window::lists_first(ctx);
    keypad::note_typing(ctx);
}
pub fn launch(path: Option<PathBuf>) -> Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1480., 860.])
            .with_min_inner_size([960., 540.])
            .with_icon(icons::window().unwrap_or_default()),
        ..Default::default()
    };
    start::run(
        options,
        Box::new(move |cc| {
            prepare(&cc.egui_ctx);
            let mut studio = Studio::default();
            studio.inputs.mouth = studio.midi_out.mouth.clone();
            studio.surfaces.load(&cc.egui_ctx);
            studio.sync.load(&cc.egui_ctx);
            let surfaces = &studio.surfaces;
            let used = |name: &str| surfaces.user(name).is_some();
            studio.inputs.load(&cc.egui_ctx, used);
            studio.midi_out.load();
            studio.rack.shelf.load();
            studio.hosts.load();
            studio.toolbars.load();
            let zoom = &mut studio.zooming.toggle.choices;
            let keypad = &mut studio.keypad.choices;
            studio
                .preferences
                .load(zoom, &mut studio.inputs.thru_off, keypad);
            studio.inputs.take.filter = studio.preferences.filter;
            if studio.preferences.dynamic {
                studio.turn_dynamic();
            }
            studio.preferences.load_devices(&mut studio.io);
            if studio.io.restored() {
                studio.io.scan();
            }
            studio.follow_scripts(&cc.egui_ctx);
            if let Some(p) = path {
                studio.action(Action::Open(p));
            } else if recovery::available() {
                studio.status = "Autosaves available · Media > Recover autosave…".into();
            }
            Ok(Box::new(studio))
        }),
    )
}

/// Audio that can be imported. The last two are packed and get copies that are not.
const AUDIO: [&str; 7] = ["wav", "bwf", "aif", "aiff", "aifc", "flac", "mp3"];
fn openable() -> Vec<&'static str> {
    let mut all = vec![
        "brotools",
        templates::SUFFIX,
        "json",
        "mid",
        "midi",
        "wav",
        "bwf",
    ];
    all.extend(brotools_session_import::FOREIGN);
    all
}
/// Ask only when the session cannot be opened faithfully without an answer.
fn open_foreign(path: &std::path::Path) -> Result<brotools_session_import::Opened> {
    use brotools_session_import::Trouble;
    let mut choices = brotools_session_import::Choices::default();
    let mut aaf = brotools_session_import::AafOptions::default();
    loop {
        let error = match brotools_session_import::open_with_aaf_options(path, &choices, aaf) {
            Ok(opened) => return Ok(opened),
            Err(error) => error,
        };
        match error.downcast_ref::<Trouble>() {
            Some(Trouble::Audio(why)) => {
                // Title bars are short. Name the first problem, not all of them.
                let why = why.chars().take(90).collect::<String>();
                let folder = FileDialog::new()
                    .set_directory(
                        choices
                            .audio
                            .as_deref()
                            .or(path.parent())
                            .unwrap_or(std::path::Path::new(".")),
                    )
                    .set_title(format!("Where is the audio? {why}"))
                    .pick_folder();
                let Some(folder) = folder else {
                    return Err(error);
                };
                choices.audio = Some(folder);
            }
            Some(Trouble::SplitAaf) if !aaf.split_mono => {
                if !ask_split_aaf() {
                    return Err(error);
                }
                aaf.split_mono = true;
            }
            Some(Trouble::MixedRates(hz)) if aaf.rate.is_none() => {
                if picker::ask(
                    "Different recording rates",
                    format!(
                        "Convert recordings to {hz} Hz in a new AAF project? Resampling changes samples. Complete originals stay in the project. Edits between samples will be refused."
                    ),
                ) != rfd::MessageDialogResult::Yes
                {
                    return Err(error);
                }
                aaf.rate = Some(*hz);
            }
            Some(Trouble::Takes(why)) => {
                if !ask_takes(why, &mut choices) {
                    return Err(error);
                }
            }
            _ => return Err(error),
        }
    }
}

fn ask_split_aaf() -> bool {
    picker::ask(
        "Split AAF channels?",
        "Import groups of three to eight mono channels as separate numbered tracks in source order? Each track starts muted and centered. Surround routing is unavailable. Check levels and pan before unmuting. Import.json records channel order.".into(),
    ) == rfd::MessageDialogResult::Yes
}

/// Whether to try again, and with what.
fn ask_takes(why: &str, choices: &mut brotools_session_import::Choices) -> bool {
    let answer = picker::ask(
        "Alternate takes unavailable",
        format!("{why}\n\nOpen the main playlists only? Choose No to pick another audio folder."),
    );
    match answer {
        rfd::MessageDialogResult::Yes => choices.main_only = true,
        rfd::MessageDialogResult::No => {
            let folder = FileDialog::new().set_title("Where is the audio?");
            let Some(folder) = folder.pick_folder() else {
                return false;
            };
            choices.audio = Some(folder);
        }
        _ => return false,
    }
    true
}

/// Where a player with this loop goes for a frame.
fn folded(looped: &Option<std::ops::Range<u64>>, frame: u64) -> u64 {
    match looped {
        Some(range) if !range.contains(&frame) => range.start,
        _ => frame,
    }
}
/// What a pause knows: the cursor, where it was as the stream went, where
/// playback first began, and the selection that plays by itself.
type Standing = (u64, Option<u64>, Option<u64>, Option<std::ops::Range<u64>>);
/// Loop, device, buffer and channels.
type Prepared = (
    Option<std::ops::Range<u64>>,
    Option<String>,
    Option<u32>,
    Option<audio_io::Pick>,
    // See `hosts::Hosts::stamp`.
    brotools_engine::SourceStamp,
    // See `MediaPool::midi_offset`.
    i64,
    bool,
);
#[derive(Default)]
struct Studio {
    dashboard: dashboard::Dashboard,
    track_presets: Option<track_presets::Presets>,
    last_width: Option<(bool, Option<brotools_engine::Layout>)>,
    scan: Option<preflight::Scan>,
    preflight: Option<brotools_engine::WavBatch>,
    locations: Option<locations::Editor>,
    memory: memory::Memory,
    panels: edit_panels::Panels,
    project_notes: Option<String>,
    revisions: Option<revisions::Window>,
    configurations: configurations::Configurations,
    routes: Option<routes::Editor>,
    recovery: recovery::Recovery,
    collection: Option<media::Job>,
    candidates: Option<media::Candidates>,
    freezer: freeze::Freezer,
    hosts: hosts::Hosts,
    io: audio_io::Setup,
    setup_open: bool,
    score: brotools_engine::midi::Score,
    /// Grid value used by the Grid mode.
    grid: brotools_engine::midi::Grid,
    nudge: nudge::Nudge,
    view: mix::View,
    meters: mix::Meters,
    delays: delay_view::Delays,
    scripts: scripts::Scripts,
    mode: tools::Mode,
    relative_grid: bool,
    separation: bool,
    tool: tools::Tool,
    scrub: Option<scrub::Scrub>,
    span: Option<tools::Span>,
    clipboard: Option<clipboard::Audio>,
    paste_target: Option<usize>,
    editors: midi_editor::Editors,
    event_list: event_list::EventList,
    suites: audiosuite::Suites,
    tempo: Option<tempo::Editor>,
    synth: Option<notes::SynthEditor>,
    gain_editor: Option<automation::GainEditor>,
    doc: Option<Session>,
    saved: Option<Session>,
    /// The file as it was read, if that is not `saved`. Its plug-ins got numbers since.
    disk: Option<Session>,
    /// Opened from another format and never saved as a Bro Tools project.
    unsaved: bool,
    /// The PTX file this session came from and is saved to.
    original: Option<brotools_session_import::Original>,
    /// Edits that file cannot take, waiting for an answer.
    unwritten: Option<ptx::Unwritten>,
    /// What saves call new tracks, by their marks, for every step of the history.
    origins: std::collections::BTreeMap<u64, u64>,
    left_out: Vec<String>,
    left_out_open: bool,
    path: PathBuf,
    history: History,
    pool: MediaPool,
    peaks: waves::Sounds,
    waves: waves::Waves,
    clip_show: clip_view::Shows,
    effects: clip_effects::Editor,
    recording: Option<record::Recording>,
    tape: live::Tape,
    playback: Option<Playback>,
    /// The open stream waits with its echoes intact.
    paused: bool,
    rolls: rolls::Rolls,
    count: count::Count,
    /// The last count-off.
    counted: click::Counted,
    click: click::Click,
    /// The selection that plays by itself, with its post-roll.
    part: Option<std::ops::Range<u64>>,
    /// A preview took the output from a paused stream, which goes on later.
    aside: bool,
    /// Where the cursor was then. None once it was sent elsewhere.
    halt: Option<u64>,
    /// Loop and device the open stream was prepared for.
    prepared: Prepared,
    ears: hear::Ears,
    riding: riding::Riding,
    retiring: Option<(Playback, Instant)>,
    /// A stop that the output has yet to answer, also of a pause that goes on
    /// without it, and the cursor it left.
    landing: Option<(Arc<Control>, u64)>,
    transport_status: String,
    playback_warning: String,
    cycle: cycle::Cycle,
    /// The Timeline selection and the Edit insertion while they are not linked.
    split: Option<linking::Split>,
    /// What is typed over a field of the Timeline selection.
    timing: Option<linking::Typed>,
    /// The selection that plays by itself, whatever the transport would play.
    alone: Option<linking::Alone>,
    dynamic: dynamic::Dynamic,
    cursor: u64,
    end: u64,
    selection: Option<(usize, usize)>,
    solo: solo::Solo,
    arm: arm::Arm,
    floats: floats::Floats,
    toolbars: arrange::Toolbars,
    preferences: preferences::Preferences,
    midi_out: midi_out::MidiOut,
    keys: key_table::Keys,
    search: Option<search::Search>,
    keypad: keypad::Keypad,
    /// Where playback first began, through every pause since.
    began: Option<u64>,
    palette: palette::Palette,
    setup: session_setup::Setup,
    hardware: hardware::Hardware,
    surround: surround::Window,
    scrolling: scrolling::Scrolling,
    usage: usage::Usage,
    master_meter: master_meter::MasterMeter,
    workspace: workspace::Workspace,
    rates: rates::Rates,
    universe: universe::Universe,
    dialog: Option<dialogs::Dialog>,
    session_data: Option<Box<import_data::Window>>,
    field_search: Option<Box<field::Search>>,
    alternates: alternates::Matches,
    downmix: Option<Box<downmix::Window>>,
    exporting: Option<export_ptx::Exporting>,
    surfaces: surfaces::Surfaces,
    sync: sync::Sync,
    shared: collaboration::Collaboration,
    videos: video::Videos,
    inputs: inputs::Inputs,
    zoom: f32,
    zooming: zooming::Zooming,
    tabbing: tabbing::Tabbing,
    /// Position of the scroll bar, 0 to 1.
    scroll: f64,
    /// Level of the input during a plain take.
    peak: f32,
    status: String,
    confirm_close: bool,
    close_cleanup_failed: bool,
    allow_close: bool,
    drag: Option<tools::Drag>,
    /// Clips on their way from the Clip List to a track.
    held_clips: clip_list::Held,
    clip_list: clip_list::Bin,
    /// How often the session was replaced or edited.
    edits: u64,
    show: tracks::Show,
    mixer_show: mix::Show,
    units: rulers::Units,
    /// What the second counter of the Transport shows.
    sub_units: rulers::Units,
    /// Track heights that differ from the usual one.
    heights: std::collections::BTreeMap<usize, f32>,
    auto_lanes: auto_lanes::Lanes,
    /// Bring this track into view.
    reveal: Option<usize>,
    /// Where the pointer is on the timeline.
    hover: Option<u64>,
    /// The last message and when it came.
    said: Option<(String, Instant)>,
    inspector: Option<ClipEdit>,
    mix_before: Option<Session>,
    /// The send that the mouse moves, until it lets go.
    turning: Option<mix::Turning>,
    /// Whether the mouse dragged anything when the mix was last drawn, and whether
    /// other values took the place of what it moved since.
    held: bool,
    overtaken: bool,
    rack: plugins::Racks,
    sends: sends::Sends,
    editing: edits::Editing,
    warps: elastic::Warps,
    choices: choices::Choices,
    board: board::Board,
}
struct ClipEdit {
    original_bounds: (u64, u64),
    clip: brotools_engine::Clip,
    fade_in: u64,
    fade_out: u64,
}
impl ClipEdit {
    fn finish(&self) -> Result<brotools_engine::Clip> {
        let mut clip = self.clip.clone();
        let start = clip.offset;
        let stop = start
            .checked_add(clip.frames)
            .ok_or("Source range overflow")?;
        let (before, length) = self.original_bounds;
        let after = before
            .checked_add(length)
            .ok_or("Original range overflow")?;
        let old = clip.fades.unwrap_or(brotools_engine::Fades {
            in_shape: Default::default(),
            out_shape: Default::default(),
            first: before,
            end: after,
            fade_in: 0,
            fade_out: 0,
        });
        if (start, stop) == (before, after)
            && (self.fade_in, self.fade_out) == (old.fade_in, old.fade_out)
        {
            return Ok(clip);
        }
        // A split inherits each parent envelope. Trimming a new internal edge
        // must not move a ramp still anchored to the far side of that split.
        let first = if old.first == before
            || start < old.first
            || (self.fade_in != 0 && self.fade_in != old.fade_in)
        {
            start
        } else {
            old.first
        };
        let end = if old.end == after
            || stop > old.end
            || (self.fade_out != 0 && self.fade_out != old.fade_out)
        {
            stop
        } else {
            old.end
        };
        // An inherited ramp may already span the cut. Reject a moved outer
        // ramp that would newly cross the untouched split edge.
        if (self.fade_in > clip.frames
            && (self.fade_in != old.fade_in || (first != old.first && old.fade_in <= length)))
            || (self.fade_out > clip.frames
                && (self.fade_out != old.fade_out || (end != old.end && old.fade_out <= length)))
        {
            return Err("Fade would cross the split. Shorten the fade first.".into());
        }
        if self.fade_in.max(self.fade_out)
            > end.checked_sub(first).ok_or("Invalid fade interval")?
        {
            return Err("Fade exceeds its source interval".into());
        }
        clip.fades = if self.fade_in == 0 && self.fade_out == 0 {
            None
        } else {
            Some(brotools_engine::Fades {
                in_shape: old.in_shape,
                out_shape: old.out_shape,
                first,
                end,
                fade_in: self.fade_in,
                fade_out: self.fade_out,
            })
        };
        Ok(clip)
    }
}
/// Imported split pairs preserve channel row order, including repeated events.
/// Refuse a changed layout before applying either half of the command.
fn clip_members(session: &Session, index: usize, clip: usize) -> Result<Vec<usize>> {
    let source = session.tracks.get(index).ok_or("missing audio lane")?;
    source.clips.get(clip).ok_or("missing selected clip")?;
    let Some(take) = source.take.filter(|v| v.side != 0) else {
        return Ok(vec![index]);
    };
    let partner = brotools_engine::Take {
        side: 3 - take.side,
        ..take
    };
    let (other, paired) = session
        .tracks
        .iter()
        .enumerate()
        .find(|(_, t)| t.take == Some(partner))
        .ok_or("missing stereo partner")?;
    if source.clips.len() != paired.clips.len()
        || source
            .clips
            .iter()
            .zip(&paired.clips)
            .any(|(l, r)| (l.start, l.frames) != (r.start, r.frames))
    {
        return Err("linked stereo clips disagree on placement".into());
    }
    Ok(vec![index, other])
}

/// A clip as a drag would leave it, or none where the move is refused.
fn shifted(clip: &brotools_engine::Clip, by: i128) -> Option<brotools_engine::Clip> {
    let by = i64::try_from(by).ok()?;
    let start = clip.start.checked_add_signed(by)?;
    let end = start.checked_add(clip.frames)?;
    // One that is too late already may come back.
    (end <= brotools_engine::LATEST || by <= 0).then(|| brotools_engine::Clip {
        start,
        ..clip.clone()
    })
}
/// The outline of a clip as a drag would leave it, with its ramps.
fn ghost(p: &egui::Painter, row: Rect, clip: &brotools_engine::Clip, x: impl Fn(u64) -> f32) {
    let end = clip.start.saturating_add(clip.frames);
    let shape = Rect::from_x_y_ranges(x(clip.start)..=x(end), row.y_range()).shrink2(vec2(0., 1.));
    let line = Stroke::new(2_f32, C::WHITE);
    p.rect_stroke(shape, 4., line, egui::StrokeKind::Inside);
    if let Some(f) = clip.fades {
        let top = |at| pos2(x(at), shape.top());
        if f.fade_in > 0 && f.first == clip.offset {
            p.line_segment(
                [
                    shape.left_bottom(),
                    top(clip.start.saturating_add(f.fade_in)),
                ],
                line,
            );
        }
        if f.fade_out > 0 && f.end == clip.offset + clip.frames {
            p.line_segment([top(end - f.fade_out), shape.right_bottom()], line);
        }
    }
}
fn paired_edit(
    original: &brotools_engine::Clip,
    edit: &brotools_engine::Clip,
    sibling: &brotools_engine::Clip,
) -> Result<brotools_engine::Clip> {
    let mut target = sibling.clone();
    target.start = edit.start;
    target.frames = edit.frames;
    let shift = |frame: u64| -> Result<u64> {
        u64::try_from(i128::from(frame) + i128::from(sibling.offset) - i128::from(original.offset))
            .map_err(|_| "edit exceeds the paired channel source".into())
    };
    target.offset = shift(edit.offset)?;
    if edit.fades != original.fades {
        target.fades = if let Some(mut f) = edit.fades {
            f.first = shift(f.first)?;
            f.end = shift(f.end)?;
            Some(f)
        } else {
            None
        };
    }
    if edit.gain != original.gain {
        target.gain = edit.gain;
    }
    if edit.muted != original.muted {
        target.muted = edit.muted;
    }
    Ok(target)
}

#[derive(Clone)]
enum Action {
    Edit(brotools_engine::Clip),
    Open(PathBuf),
    Import(Vec<PathBuf>, bool),
    Save(bool),
    RecoveryCopy,
    Bounce,
    /// Follow timecode, or no more. True records with it.
    Online(bool),
    /// Start from the cursor, or stop.
    Play,
    /// Hold playback where it is, or go on from there.
    Pause,
    Stop,
    /// The insertion goes there, and the transport with it unless that is dynamic.
    Place(u64),
    /// Stop, and go to the start of the session.
    Home,
    /// Record at once, or stop the running take.
    Record,
    /// Turn Wait for Note on or off.
    Wait,
    /// Give up the running take and its audio.
    Cancel,
    Undo(bool),
    /// Select notes by what they are, or put them somewhere else.
    Pick(brotools_engine::Criteria, Option<midi_ops::Target>),
    Split,
    DuplicateTake(usize),
    ChooseTake(usize),
    CompTake(usize),
    Crossfade {
        outgoing: Option<brotools_engine::FadeShape>,
        batch: bool,
        shape: brotools_engine::FadeShape,
    },
    Delete,
    ToggleClipMute,
    Copy(bool),
    Paste,
    Duplicate,
    Move(usize, usize, u64),
    /// Clips go to other tracks, or several go along theirs.
    Carry(
        brotools_engine::Clips,
        Box<brotools_engine::Carry>,
        Option<tools::Span>,
    ),
    /// Drag an end or a fade of a clip to a new place.
    Edge(usize, usize, tools::Zone, u64),
    ScrubTrim(Vec<(usize, usize)>, tools::Zone, u64),
    Seek(u64),
    /// Undo or redo until this many operations are done.
    Recall(usize),
    ClearRange,
    SeparateRange,
    Command(edits::Command),
    Select(edits::Select),
    /// Duplicate the selection and select both.
    Extend,
    /// Render from the AudioSuite window with this number.
    AudioSuite(u64),
}
fn clock(frame: u64, hz: u32) -> String {
    let ms = u128::from(frame) * 1000 / u128::from(hz);
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        ms / 3600000,
        (ms / 60000) % 60,
        (ms / 1000) % 60,
        ms % 1000
    )
}
/// A mono strip has one position. A stereo strip places each side.
/// Automation takes over the dials while it is there. Returns the side that a
/// button is down on.
fn pan_dials(
    ui: &mut egui::Ui,
    pan: &mut brotools_engine::Pan,
    moving: [bool; 2],
) -> Option<brotools_engine::PanSide> {
    use brotools_engine::PanSide;
    let mut held = None;
    ui.horizontal(|ui| {
        let mut dial = |at: &mut f32, side: PanSide, name: &str| {
            let mut value = (*at * 100.).round() as i32;
            let shown = |n: f64, _: std::ops::RangeInclusive<usize>| match n as i32 {
                0 => "C".into(),
                n if n < 0 => format!("L{}", -n),
                n => format!("R{n}"),
            };
            let read = |text: &str| {
                let text = text.trim().to_ascii_lowercase();
                match text.split_at_checked(1) {
                    Some(("c", "")) => Some(0.),
                    Some(("l", n)) => n.trim().parse::<f64>().ok().map(|n| -n),
                    Some(("r", n)) => n.trim().parse().ok(),
                    _ => text.parse().ok(),
                }
            };
            let dial = ui.add_enabled(
                !moving[usize::from(side == PanSide::Right)],
                egui::DragValue::new(&mut value)
                    .range(-100..=100)
                    .clamp_existing_to_range(false)
                    .custom_formatter(shown)
                    .custom_parser(read),
            );
            if dial.is_pointer_button_down_on() {
                held = Some(side);
            }
            if dial.on_hover_text(name).changed() {
                *at = value as f32 / 100.;
            }
        };
        dial(
            &mut pan.left,
            PanSide::Left,
            if pan.right.is_some() {
                "Pan left side"
            } else {
                "Pan"
            },
        );
        if let Some(right) = &mut pan.right {
            dial(right, PanSide::Right, "Pan right side");
        }
        ui.label(if moving.contains(&true) {
            "Pan •"
        } else {
            "Pan"
        });
    });
    held
}

impl Studio {
    /// What was set in the mixer is one edit. What is being written goes into
    /// the session, and becomes one ahead of the next edit.
    fn commit_pending_mix(&mut self) {
        // The stream can be further than the window has seen.
        self.follow_ride();
        self.settle_mix();
    }
    /// No control is held any more. A move that waits for the first block may
    /// still become part of the edit.
    fn rest_mix(&mut self) {
        self.turning = None;
        if self.mix_before.is_some() || !self.riding.is_early() {
            self.settle_mix();
        }
        if let Some(doc) = &self.doc
            && self.riding.is_done()
        {
            self.history.close(doc);
        }
    }
    fn settle_mix(&mut self) {
        let early = self.riding.is_early();
        self.riding.settle();
        if let Some(before) = self.mix_before.take()
            && Some(&before) != self.doc.as_ref()
        {
            self.history.record(before);
        }
        if early {
            // What was simply set stays, whatever is written after it.
            self.close_step();
        }
    }
    fn clip_draft_changed(&self) -> bool {
        self.inspector.as_ref().is_some_and(|edit| {
            let current = self
                .selection
                .and_then(|(i, j)| self.doc.as_ref()?.tracks.get(i)?.clips.get(j));
            !edit
                .finish()
                .is_ok_and(|proposed| Some(&proposed) == current)
        })
    }
    fn dirty(&self) -> bool {
        self.doc != self.saved || self.riding.waits() || self.monitors_anew()
    }
    /// Whether other tracks are in Input Only than in the file. PTX cannot store this change.
    fn monitors_anew(&self) -> bool {
        let both = self.doc.as_ref().zip(self.saved.as_ref());
        self.original.is_none() && both.is_some_and(|(doc, saved)| !arm::alike(doc, saved))
    }
    /// Choose the track that commands and pasted audio go to.
    fn pick(&mut self, track: usize) {
        self.span = None;
        self.selection = self.selection.filter(|s| s.0 == track);
        // Whether this is a choice of the user is up to the caller.
        let turn = self.editors.edit.turn;
        self.editors.edit.let_go();
        self.editors.edit.turn = turn;
        self.paste_target = Some(track);
        self.board.pick(track);
    }
    /// Choose one clip in place of any selected time.
    fn pick_clip(&mut self, track: usize, clip: usize) {
        self.pick(track);
        self.selection = Some((track, clip));
    }
    fn action(&mut self, a: Action) {
        self.note_choice();
        if let Err(e) = self.run(a.clone()) {
            self.refused(a, e);
        }
        self.note_choice();
    }
    fn mix(&mut self) {
        // A group or a solo changes on all tracks with one block.
        let together = self.ears.change();
        self.hold_strips();
        self.ears.retry();
        if let Some(doc) = &self.doc {
            self.ears.level(&self.riding.staged(doc), &self.solo);
        }
        let current = self.set_strips();
        drop(together);
        if !current && self.tape.live.is_none() {
            // The strip was built for another kind of pan, or as a silent take.
            // Prepare again on the next play.
            self.interrupt("Stopped to change the mix");
        }
    }
    /// A running take cannot stop to prepare a track again, so such a change is
    /// taken back. The buttons then show what is heard.
    fn hold_strips(&mut self) {
        let (Some(_), Some(play), Some(doc)) = (&self.tape.live, &self.playback, &mut self.doc)
        else {
            return;
        };
        let misfits = |doc: &Session| {
            let heard = doc.heard().ok();
            let all = heard.iter().flat_map(|d| d.tracks.iter().enumerate());
            // The outputs behind the tracks always fit.
            let all = all.take(doc.tracks.len());
            let held = all.filter(|(i, t)| !play.mixer.fits(*i, t));
            held.map(|(i, _)| i).collect::<Vec<_>>()
        };
        let held = misfits(doc);
        if held.is_empty() {
            return;
        }
        let old = self.mix_before.as_ref();
        // Which takes are chosen goes back with their mutes.
        let groups = held.iter().filter_map(|&i| Some(doc.tracks[i].take?.group));
        let groups = groups.collect::<std::collections::BTreeSet<_>>();
        for (track, old) in doc
            .tracks
            .iter_mut()
            .zip(old.iter().flat_map(|d| &d.tracks))
        {
            if track.take.is_some_and(|t| groups.contains(&t.group)) {
                (track.mute, track.props.chosen) = (old.mute, old.props.chosen);
            }
        }
        for &i in &held {
            let track = &mut doc.tracks[i];
            match old.and_then(|d| d.tracks.get(i)) {
                Some(old) => {
                    track.mute = old.mute;
                    // Only another kind of pan does not fit. A move does.
                    if track.pan.is_some() != old.pan.is_some() {
                        track.pan = old.pan;
                    }
                }
                None => track.mute = true,
            }
        }
        let names = held.iter().map(|&i| doc.tracks[i].name.as_str());
        let names = names.collect::<Vec<_>>().join(", ");
        self.status = format!("Error · {names} can only be heard after the recording");
    }
    /// One operation back, or on. Returns whether there was one.
    fn step(&mut self, redo: bool) -> Result<bool> {
        self.end_hands(|_| true);
        // This can close a pass, which is an operation then.
        self.break_rides();
        let done = self.history.done();
        let to = if redo {
            Some(done + 1)
        } else {
            done.checked_sub(1)
        };
        to.map_or(Ok(false), |to| self.travel(to))
    }
    /// Returns whether it went anywhere.
    fn travel(&mut self, done: usize) -> Result<bool> {
        let Some(mut doc) = self.doc.clone() else {
            return Ok(false);
        };
        self.note_choice();
        self.rack.open.iter_mut().for_each(|r| r.hosted.forget());
        let (from, mut choice) = (self.history.done(), None);
        // Solos follow every edit on the way, as single steps would have them.
        let (mut solo, mut arm) = (self.solo.clone(), self.arm.clone());
        let ids = self.surfaces.ids.clone();
        let mut places: Vec<_> = (0..doc.tracks.len()).map(Some).collect();
        let mut trail = plugins::Trail::new(&doc);
        while self.history.done() != done {
            let (at, before) = (self.history.done(), doc.clone());
            let next = if done > at { at + 1 } else { at - 1 };
            if !self.history.go(&mut doc, next) {
                break;
            }
            choice = self.step_choice(done < from, &before, &doc).or(choice);
            solo.follow(&before, &doc);
            let step = solo::Solo::places(&before, &doc);
            arm.follow(&step, &doc);
            trail.step(&step, &before, &doc);
            for place in &mut places {
                *place = place.and_then(|i| step.get(i).copied().flatten());
            }
        }
        if self.history.done() == from {
            return Ok(false);
        }
        self.rack.plan = Some(trail);
        if let Err(err) = self.take_up(doc.clone(), self.path.clone(), self.pool.clone()) {
            self.rack.plan = None;
            self.history.go(&mut doc, from);
            return Err(err);
        }
        self.overtake();
        self.editing.lose();
        if self.history.done().abs_diff(from) > 1 {
            self.editing.steps.lose();
        }
        self.solo = solo;
        self.arm = arm;
        self.surfaces.ids = ids;
        self.surfaces.wide.clear();
        let count = self.doc.as_ref().map_or(0, |d| d.tracks.len());
        self.surfaces.follow(&places, count);
        self.recall_choice(choice);
        self.know_origins();
        let back = self.history.done() < from;
        self.status = if back { "Undone" } else { "Redone" }.into();
        // What is shared is no step of the history, whoever asks for it.
        self.keep_stakes();
        // Only now, as the steps are counted on the way.
        self.limit_undo();
        Ok(true)
    }
    /// Take over an edited session, unless the edit reached a frozen track or went
    /// beyond the latest time.
    fn refresh(&mut self, doc: Session, path: PathBuf, pool: MediaPool) -> Result<()> {
        self.replace(doc, path, pool, true)
    }
    /// The same with what was just recorded, which is kept wherever it lies.
    fn keep_take(&mut self, doc: Session) -> Result<()> {
        self.replace(doc, self.path.clone(), self.pool.clone(), false)
    }
    fn replace(
        &mut self,
        mut doc: Session,
        path: PathBuf,
        mut pool: MediaPool,
        bound: bool,
    ) -> Result<()> {
        if let Some(old) = self.doc.as_ref().filter(|_| self.path == path) {
            doc.end_masters();
            if let Err(e) = old.check_frozen(&doc) {
                self.editing.steady = Default::default();
                return Err(e);
            }
            if !std::mem::take(&mut self.warps.searched)
                && doc.changes_tempo(old)?
                && !doc.stretch_ready(&path, &pool)
            {
                self.editing.steady = Default::default();
                return Err(self.lay_later(doc, pool)?.into());
            }
            doc.settle_in(Some(old), &path, &mut pool)?;
            doc.keep_listed(old);
            self.warps.follow(old, &doc, &mut self.editing.carry);
        } else {
            doc.settle(None)?;
        }
        self.take_in(doc, path, pool, bound)
    }
    /// Another session, or an earlier state of this one.
    fn reset_session_windows(&mut self) {
        self.suites.last_print.clear();
        self.master_meter = Default::default();
        self.effects.open = false;
        self.field_search = None;
        self.alternates = Default::default();
        self.track_presets = None;
        self.last_width = None;
        self.give_up_wait();
        self.arm.end_monitor();
        self.editing = Default::default();
        self.forget_searches();
        self.setup.forget();
        self.unwritten = None;
        self.rack.clear();
        self.sends.clear();
        self.board.hidden = None;
        self.clipboard = None;
        self.meters.clear();
        self.cycle = cycle::Cycle::default();
        self.cycle.resize(self.end);
        self.playback_warning.clear();
        self.transport_status.clear();
        self.history = History::default();
        self.cursor = 0;
        self.split = self.split.take().map(|_| linking::Split::default());
        self.dynamic.reset(0);
        self.zoom = 1.;
        self.scroll = 0.;
        self.forget_zoom();
    }
    fn take_up(&mut self, doc: Session, path: PathBuf, pool: MediaPool) -> Result<()> {
        self.take_in(doc, path, pool, false)
    }
    fn take_in(
        &mut self,
        mut doc: Session,
        path: PathBuf,
        mut pool: MediaPool,
        bound: bool,
    ) -> Result<()> {
        if self.tape.live.is_some() {
            return Err(live::BUSY.into());
        }
        doc.mark_clips();
        // Other settings for plug-ins that are open, and nothing else. They play on.
        // Where that could not be heard or waited for they are opened anew.
        let goes = !self.takes() && (!self.paused || self.ears.is_quiet());
        let laid = (goes && self.path == path && !self.editing.replaces)
            .then(|| self.hosts.plugs().zip(self.doc.as_ref()))
            .flatten()
            .and_then(|(plugs, old)| plugs.lays(old, &doc));
        let laid = laid.and_then(|places| Some((self.others_at_rest(&doc, &places)?, places)));
        let steady = std::mem::take(&mut self.editing.steady);
        let carry = std::mem::take(&mut self.editing.carry);
        let replaces = std::mem::take(&mut self.editing.replaces) || self.path != path;
        if replaces && self.hosts.is_asking() {
            return Err("wait until the session is saved".into());
        }
        let plugs = self.hosts.next(replaces);
        self.hosts.equip(plugs.as_ref(), &mut pool);
        (pool.midi_offset, pool.backups) = (self.pool.midi_offset, self.pool.backups);
        (pool.raw_keys, pool.raw_inputs) = (self.pool.raw_keys, self.pool.raw_inputs);
        if let Some(plugs) = &plugs {
            plugs.settle(&mut doc, self.doc.as_ref().filter(|_| !replaces));
        }
        // An edit that leaves the clips alone leaves those of the last trim too.
        let alike = |old: &Session| {
            let clips = |d: &Session| d.tracks.iter().map(|t| t.clips.len()).collect::<Vec<_>>();
            let mut pairs = old.tracks.iter().zip(&doc.tracks);
            clips(old) == clips(&doc) && pairs.all(|(a, b)| a.clips == b.clips)
        };
        if self.path != path || !self.doc.as_ref().is_some_and(alike) {
            self.editing.trims = None;
        }
        self.settle_mix();
        // Two tracks that differ only in color can have changed places.
        let still = |old: &Session| {
            let places = doc.places_since(old).into_iter().flatten().enumerate();
            old.recolored(&doc)
                && places.filter(|(i, p)| *p == Some(*i)).count() == doc.tracks.len()
        };
        if let (Some((rests, places)), Some(plugs), Some(old)) = (&laid, &plugs, &self.doc) {
            plugs.lay(old, &doc, places, rests);
            self.lay_owns(&doc, places);
        }
        if !replaces && (laid.is_some() || self.doc.as_ref().is_some_and(still)) {
            // Nothing that is playing or selected has changed.
            // Going through several steps can still have moved the windows.
            if let Some(old) = &self.doc {
                let places = solo::Solo::places(old, &doc);
                self.riding.follow(&places);
                self.sends.follow(&places, old, &doc);
                self.meters.follow_sends(&places, old, &doc);
            }
            if let Some(old) = self.doc.as_ref().filter(|_| self.rack.plan.is_some()) {
                let places = solo::Solo::places(old, &doc);
                self.surfaces
                    .follow_inserts(&self.rack.follow(&places, old, &doc));
            }
            self.doc = Some(doc);
            self.edits += 1;
            self.recovery.changed();
            if laid.is_some() {
                // What rests goes along.
                self.update_inserts();
            }
            return Ok(());
        }
        let made = doc.audition(&path, &mut pool).and_then(|plan| {
            let end = plan.end();
            if let Some(old) = self.doc.as_ref().filter(|_| bound && self.path == path) {
                old.check_latest(&doc, [self.end, end])?;
            }
            let peaks = waves::load(&doc, &path, &pool)?;
            Ok((end, plan.into_score(), peaks))
        });
        // The plug-ins have followed the edited session, and now go back.
        let (end, score, peaks) = made.inspect_err(|_| self.hosts.follow(self.doc.as_ref()))?;
        let carry = carry
            && !self.paused
            && self.playback.is_some()
            && (!self.rack.editing_chain
                || Self::native_chain(&doc)
                || self.rack.serial_chain && self.ready_chain(&doc));
        let hosted_edit = if carry && self.rack.serial_chain {
            self.hosted_edit(&doc)
        } else {
            None
        };
        // Nothing can fail from here on.
        self.hosts.install(plugs);
        match replaces {
            true => {
                self.sync.leave_machine();
                // What was chosen belongs to the session before, even if this one
                // is from the same file.
                self.choices = Default::default();
                self.auto_lanes.lost = false;
                self.groove_clipboard(None);
                self.surround.forget();
                self.riding.forget();
                self.overtake();
                // Also if it is read from the same place again.
                self.shared.renew();
                self.event_list.renew();
                self.editors.mark = None;
                self.clip_list.forget();
                self.warps.forget();
                self.hush_file();
                self.held_clips.clear();
                self.board.sought = None;
            }
            false => {
                if let Some(old) = self.doc.as_ref().filter(|_| self.path == path) {
                    let places = solo::Solo::places(old, &doc);
                    self.rack.foresee(&places, old, &doc);
                }
                self.carry_rides(&mut doc, carry)
            }
        }
        let names = |d: &Session| d.tracks.iter().map(|t| t.name.clone()).collect::<Vec<_>>();
        let same = self.path == path && self.doc.as_ref().map(names) == Some(names(&doc));
        if !same {
            // Lights belong to tracks that may have moved.
            self.meters.clear();
        }
        // The track in use stays, with its lane, wherever it is now. Clips are
        // chosen again by the edits that keep them.
        let mut stays = None;
        // Heights go along with their tracks.
        match self.doc.as_ref().filter(|_| self.path == path) {
            Some(old) => {
                let places = solo::Solo::places(old, &doc);
                let place = |(i, high)| Some((places.get(i).copied().flatten()?, high));
                let heights = std::mem::take(&mut self.heights).into_iter();
                self.heights = heights.filter_map(place).collect();
                let trail = self.rack.plan.as_ref();
                self.auto_lanes.follow(old, &doc, &places, trail);
                self.zooming.follow(&places);
                self.zooming.toggle.move_rows(&places);
                stays = (!replaces).then(|| self.in_use(&doc, &places));
            }
            None => {
                self.heights.clear();
                self.auto_lanes.clear();
                self.zooming.follow(&[]);
                self.zooming.toggle.forget_rows();
            }
        }
        self.auto_lanes.initial_views(&doc);
        let kept = |d: &Session| edits::same_tracks(d, &doc);
        if self.path != path || !self.doc.as_ref().is_some_and(kept) {
            self.editing.forget();
        } else if let Some(old) = &self.doc {
            self.editing.follow(old, &doc, steady);
        }
        // The second banks open once something is in them, and may be closed again.
        let filled = |f: fn(&brotools_engine::Track) -> usize| {
            let second = |doc: &Session| doc.tracks.iter().any(|t| f(t) > 5);
            let already = self.path == path && self.doc.as_ref().is_some_and(second);
            second(&doc) && !already
        };
        if filled(|t| t.inserts.len()) {
            (self.show.more_inserts, self.mixer_show.more_inserts) = (true, true);
        }
        if filled(|t| t.routing.sends.len()) {
            (self.show.more_sends, self.mixer_show.more_sends) = (true, true);
        }
        match &self.doc {
            Some(old) if self.path == path => {
                self.solo.follow(old, &doc);
                let places = solo::Solo::places(old, &doc);
                self.arm.follow(&places, &doc);
                self.surfaces.follow(&places, doc.tracks.len());
                let trail = self.rack.plan.as_ref();
                self.riding.check_sends(old, &doc, &places, trail);
                self.riding.note_choices(old, &doc, &places);
                self.riding.follow(&places);
                let trail = self.rack.follow(&places, old, &doc);
                self.surfaces.follow_inserts(&trail);
                self.counted.follow(&trail);
                self.sends.follow(&places, old, &doc);
                self.meters.follow_sends(&places, old, &doc);
                // A session that was read again still has the same tracks.
                for (old, place) in old.tracks.iter().zip(places.iter().copied()) {
                    if let Some(new) = place.and_then(|n| doc.tracks.get_mut(n)) {
                        new.props.mark = old.props.mark;
                    }
                }
                self.editors.follow(&places);
                self.suites.follow_keys(old, &doc, &places);
            }
            _ => {
                self.solo.reset();
                self.solo.update(&doc);
                self.surround.forget();
                self.riding.forget();
                self.arm.reset();
                self.tape.guitar_next = false;
                self.tape.ready = false;
                self.rack.clear();
                self.sends.clear();
                self.board.hidden = None;
                self.editors.reset();
                self.surfaces.follow(&[], doc.tracks.len());
            }
        }
        if replaces {
            self.arm.open(&doc);
        }
        self.arm.keep(&mut doc);
        doc.mark_tracks();
        if !self.score.same_clock(&score) {
            // Its tick is at another place now.
            self.editors.mark = None;
        }
        self.score = score;
        self.peaks = peaks;
        self.pool = pool;
        self.path = path;
        self.end = end;
        self.cycle.resize(end);
        self.doc = Some(doc.clone());
        self.edits += 1;
        // The old one plays on meanwhile.
        let opening = carry && self.defer_instrument(&doc);
        let next = (carry && !opening).then(|| self.successor(&doc));
        // Ready helpers still create an asynchronous audio client for the
        // successor. Ordinary follow keeps rendering the prior mix until
        // Stage::holds releases it. Only parallel priming requires readiness now.
        let mut next = next.filter(|next| {
            !self.rack.editing_chain
                || next
                    .as_ref()
                    .is_ok_and(|(p, _)| self.rack.serial_chain || p.ready())
        });
        // Keep serial follow unless every hosted effect has independent
        // clients and the prepared player preserves the longest path delay.
        if let (Some(chain), Some(Ok((player, _)))) = (hosted_edit, &mut next)
            && chain.independent(player)
        {
            self.rack.serial_chain = false;
        }
        // Once it is over it moves no more, so where it got to is read after.
        let rolling = |p: &Playback| !p.failed() && !p.ctrl.done.load(Acquire);
        let rolls = self.playback.as_ref().is_some_and(rolling);
        if let Some(p) = self.playback.as_ref().filter(|_| carry) {
            self.cursor = p.ctrl.reached();
        }
        self.ears.stale();
        self.recovery.changed();
        self.cursor = self.cursor.min(end);
        self.dynamic.at = self.dynamic.at.min(end);
        if replaces {
            self.dynamic.reset(self.cursor);
        }
        self.selection = None;
        self.board.drag = None;
        self.use_again(stays.unwrap_or_default());
        if replaces {
            self.videos.reset();
            self.memory.reset();
            self.project_notes = None;
            self.revisions = None;
            self.configurations.reset();
        }
        self.videos.let_go();
        self.hush_scrub();
        self.drag = None;
        self.inspector = None;
        self.mix_before = None;
        // At the end there is nothing left to play.
        if let Some(next) = next.filter(|_| rolls && self.cursor < end)
            && let Some(mut old) = self.playback.take()
        {
            // Bars that still pass are heard on.
            match next
                .and_then(|(p, looped)| self.roll(p, Some(&mut old), Default::default(), looped))
            {
                // It fades as soon as the new one plays.
                Ok(()) => {
                    self.retiring = Some((old, Instant::now()));
                    if self.playback.as_ref().is_some_and(|p| p.count.is_some()) {
                        // The count-off was made for the session before.
                        self.update_inserts();
                        self.mix();
                    }
                }
                Err(e) => {
                    self.playback = Some(old);
                    self.give_up();
                    self.leave_off("Stopped");
                    // The edit itself is done.
                    self.playback_warning = format!("Playback stopped: {e}");
                }
            }
        } else if replaces {
            self.make_way();
        } else if !opening {
            self.interrupt("Stopped");
        }
        self.cursor = self.cursor.min(end);
        self.clamp_split(end);
        if self.alone_is_over() {
            self.end_playback("Stopped");
        }
        self.settle_point();
        self.lose_hands();
        Ok(())
    }
    /// A player for the edited session that ends where the current one does.
    /// Comes with its loop.
    fn successor(&mut self, doc: &Session) -> Result<(Player, Option<std::ops::Range<u64>>)> {
        if self.alone_is_over() {
            return Err("the session has nothing left of the selection".into());
        }
        let mut p = self.player(doc)?;
        let looped = self.looped(self.cursor);
        p.set_loop(looped.clone())?;
        if let Some(part) = &self.part {
            p.end_at(part.end);
        }
        p.go_on(self.cursor);
        Ok((p, looped))
    }
    /// Play this after a count-off, or have it go on from the last one. It
    /// neither records nor punches. `looped` is what the player was given.
    fn roll(
        &mut self,
        mut p: Player,
        last: Option<&mut Playback>,
        count: stage::Count,
        looped: Option<std::ops::Range<u64>>,
    ) -> Result<()> {
        let goes_on = last.is_some();
        let old = self.prepared.0.clone();
        let playback = self
            .arm_rides(&mut p, goes_on)
            .and_then(|()| self.start_after(p, last, count));
        let playback = playback.inspect_err(|_| self.disarm_rides())?;
        let counting = playback.ctrl.waits.load(Relaxed) > 0;
        self.riding.begin(&playback, goes_on);
        let ctrl = playback.ctrl.clone();
        let stamp = playback.stamp;
        self.playback = Some(playback);
        self.paused = false;
        self.aside = false;
        self.prepared = self.setup();
        // Another plug-in can be open by now, which this one is without.
        self.prepared.4 = stamp;
        if self.dynamic.on {
            // Without the one that the marker is behind.
            self.prepared.0 = looped;
        }
        if goes_on && old != self.prepared.0 {
            self.riding.loops.push((ctrl, old));
        }
        let told = if counting { count::TOLD } else { "Playing" };
        self.transport_status = told.into();
        self.playback_warning.clear();
        Ok(())
    }
    /// Play, go on after a pause, or stop.
    fn turn_playback(&mut self) -> Result<()> {
        if let Some(plugs) = self.hosts.plugs() {
            plugs.still(false);
        }
        // As it is now, before anything of it is settled.
        let kept = self.standing();
        let sought = std::mem::take(&mut self.dynamic.sought);
        if self.dynamic.on && (kept.is_none() && self.playback.is_none() || sought) {
            let done = self.play_marker(true);
            self.dynamic.sought = sought && done.is_err();
            return self.stand_again(kept, done);
        }
        let moved = self.settle_pause();
        if moved {
            // A loop is played from its start then, without what led to it.
            self.cursor = folded(&self.looped(self.cursor), self.cursor);
            (self.began, self.halt) = (Some(self.cursor), Some(self.cursor));
        }
        let done = self.play_or_stop(kept.is_some(), moved);
        self.stand_again(kept, done)
    }
    fn standing(&self) -> Option<Standing> {
        let at = self.playback.as_ref().filter(|_| self.paused);
        let at = at.map(|p| p.ctrl.cursor());
        let (at, halt) = match at {
            Some(at) => (at, Some(at)),
            None if self.aside => (self.cursor, self.halt),
            None => return None,
        };
        Some((at, halt, self.began, self.part.clone()))
    }
    /// Takes up a pause again if nothing has followed it.
    fn stand_again(&mut self, kept: Option<Standing>, done: Result<()>) -> Result<()> {
        if let Some(kept) = kept.filter(|_| self.playback.is_none() && !self.aside) {
            (self.cursor, self.halt, self.began, self.part) = kept;
            self.aside = true;
            self.settle_point();
            self.transport_status = "Paused".into();
        }
        done
    }
    /// After a pause it is `halted`, and may have been `moved` in it.
    fn play_or_stop(&mut self, halted: bool, moved: bool) -> Result<()> {
        // A preview ends a pause only on the output.
        self.aside = false;
        if let Some(play) = &self.playback {
            self.cursor = play.ctrl.cursor();
            if !self.paused {
                self.quiet_auditions();
                self.stop_playback();
                return Ok(());
            }
            // A count-off comes before every start.
            let counts = self.count.on && !self.count.recording;
            let same = self.prepared == self.setup() && self.cursor < self.end;
            // The window may not have seen yet that its output is lost.
            let same = same && !play.failed();
            // Tracks in write mode need a stream made for that.
            if !counts && same && !self.writes_next() {
                // Auditions end where the transport begins.
                let ctrl = play.ctrl.clone();
                self.quiet_auditions();
                self.resume_rides();
                ctrl.command.store(PLAY, SeqCst);
                self.paused = false;
                self.scrolling.watch(true);
                self.transport_status = "Playing".into();
                return Ok(());
            }
            // The loop or device changed, so prepare a new stream.
            self.release("Paused");
        }
        let Some(doc) = self.doc.clone() else {
            return Ok(());
        };
        if self.end == 0 {
            return Ok(());
        }
        if !halted {
            self.riding.start_over();
        }
        let over = self.cursor >= self.end;
        if over {
            // Nothing is left of what was paused.
            self.cursor = 0;
            (self.part, self.alone) = (None, None);
            self.began = self.began.map(|_| 0);
        }
        self.click.records = false;
        if !halted {
            self.come_back(false);
        }
        let mut p = self.player(&doc)?;
        let looped = self.looped(self.cursor);
        p.set_loop(looped.clone())?;
        let [before, after] = self.rolls.active();
        // A selection plays alone, unless the cursor was moved away. A pause
        // that nothing has moved knows whether it was in one, and one at the
        // end of the session was moved away from any.
        let fresh = !halted || moved && !over;
        let alone = self.alone.clone();
        let free = alone.is_some() || !self.dynamic.on;
        let part = alone
            .and_then(|a| a.part(self.end))
            .or_else(|| self.loopable())
            .filter(|_| looped.is_none() && fresh && free);
        let part = part.filter(|r| r.start == self.cursor);
        let part = part.map(|r| r.start..r.end.saturating_add(after));
        // What was paused goes on from there, only counted off again,
        // and ends where it would have.
        let held = self.part.take();
        let held = held.filter(|_| halted && looped.is_none());
        let resumed = halted && part.is_none();
        let part = held.or(part);
        if let Some(part) = &part {
            p.end_at(part.end);
        }
        let mut began = self.began.filter(|_| halted).unwrap_or(self.cursor);
        if let Some(range) = looped.as_ref().filter(|r| !r.contains(&began)) {
            // From elsewhere a loop plays from its start, but a pause that
            // nothing has moved began where it did.
            if !halted || moved {
                began = range.start;
            }
        }
        let before = if resumed { 0 } else { before };
        match looped.clone() {
            Some(range) if range.start < self.cursor && self.cursor < range.end => {
                p.seek(self.cursor);
            }
            Some(range) if resumed => p.approach(range.start.min(self.cursor)),
            Some(range) => p.approach(range.start.saturating_sub(before)),
            None => p.seek(self.cursor.saturating_sub(before)),
        }
        self.quiet_auditions();
        let count = self.count_in(&doc, p.position());
        self.roll(p, None, count, looped)?;
        (self.part, self.began) = (part, Some(began));
        // It can be over before the next frame.
        self.scrolling.watch(true);
        Ok(())
    }
    /// A pause without a stream, which goes on from here.
    fn set_aside(&mut self) {
        (self.aside, self.halt) = (true, Some(self.cursor));
    }
    /// What moved the cursor in such a pause counts as a seek. Returns whether
    /// something has.
    fn settle_pause(&mut self) -> bool {
        let moved = self.aside && self.halt != Some(self.cursor);
        if moved {
            (self.part, self.alone, self.began) = (None, None, Some(self.cursor));
            self.halt = Some(self.cursor);
        }
        moved
    }
    fn run(&mut self, a: Action) -> Result<()> {
        self.settle_use();
        if self.in_lane() && !self.is_for_points(&a) && self.is_for_clips(&a) {
            return Err(lane_edit::CLIPS.into());
        }
        self.carry_out(a)
    }
    fn trim_edges(&mut self, targets: &[(usize, usize)], zone: tools::Zone, to: u64) -> Result<()> {
        let before = self.doc.clone().ok_or("open a session")?;
        let mut next = before.clone();
        let files = (&self.pool, self.path.as_path());
        let mut changed = std::collections::BTreeSet::new();
        for &target in targets {
            for ((t, c), mut new) in edits::edges(&before, files, target, zone, to)? {
                if !changed.insert((t, c)) {
                    continue;
                }
                let old = &mut next.tracks[t].clips[c];
                self.preferences.usual.shape(old, &mut new);
                edits::may_change(old, &new, self.allowed())?;
                *old = new;
            }
        }
        if next == before {
            return Ok(());
        }
        self.editing.steady = true;
        self.refresh(next, self.path.clone(), self.pool.clone())?;
        self.history.record(before);
        self.status = "Timeline edited · Source audio unchanged".into();
        Ok(())
    }
    fn carry_out(&mut self, a: Action) -> Result<()> {
        self.catch_up();
        if let (Action::Place(at), Some(split)) = (&a, &mut self.split) {
            // The transport has a place of its own.
            split.edit = (*at).min(self.end);
            self.editors.mark = None;
            self.settle_point();
            return Ok(());
        }
        if self.drives_machine(&a) {
            return Ok(());
        }
        self.heed_hand(&a);
        // Nothing moves the cursor under what is done now. A stop while nothing
        // plays still waits for where the last pause or stop was.
        let waits = matches!(a, Action::Stop) && self.playback.is_none();
        if !waits || !self.preferences.follows {
            self.landing = None;
        }
        if let Some(live) = &mut self.tape.live {
            return match a {
                Action::Play | Action::Stop | Action::Home => {
                    live.home |= matches!(a, Action::Home);
                    live.stop();
                    Ok(())
                }
                Action::Record => self.press_live(),
                Action::Cancel => {
                    live.cancel();
                    Ok(())
                }
                _ => Err(live::BUSY.into()),
            };
        }
        let a = match a {
            Action::Place(at) if self.dynamic.on => {
                self.place_insertion(at);
                return Ok(());
            }
            Action::Place(at) => Action::Seek(at),
            Action::Seek(at) if self.dynamic.on && self.move_marker(at) => return Ok(()),
            a => a,
        };
        if matches!(a, Action::Cancel) {
            // The take is over already.
            self.give_up_wait();
            return Ok(());
        }
        let mut captured = None;
        if matches!(a, Action::Save(_) | Action::RecoveryCopy) {
            // One that was captured before keeps what it had then.
            if let Some(doc) = &mut self.doc {
                self.arm.keep(doc);
            }
            captured = self.hosts.captured();
            if captured.is_none() {
                // What is held right now belongs to it.
                self.commit_pending_mix();
                if let Some(doc) = &self.doc
                    && self.hosts.ask(doc, &self.path, &a, self.scripts.quiet)?
                {
                    self.status = "Waiting for the plug-ins to save their settings".into();
                    return Ok(());
                }
            }
        }
        if matches!(a, Action::Wait) {
            self.turn_wait();
            return Ok(());
        }
        if let Action::Online(records) = a {
            self.go_online(records);
            return Ok(());
        }
        if self.waiting() && matches!(a, Action::Play | Action::Stop | Action::Record) {
            self.give_up_wait();
            return Ok(());
        }
        if matches!(a, Action::Home) {
            self.give_up_wait();
        }
        let idle = self.playback.is_none() || self.paused;
        if matches!(a, Action::Play) && idle && self.punches() {
            return self.begin_punches();
        }
        if matches!(
            a,
            Action::Play
                | Action::Pause
                | Action::Stop
                | Action::Home
                | Action::Seek(_)
                | Action::Record
        ) {
            self.stop_spin();
        }
        if matches!(a, Action::Record) || self.tape.ready && matches!(a, Action::Play) && idle {
            return self.record();
        }
        let jumps = matches!(a, Action::Seek(_)) && self.playback.is_some();
        if jumps && !self.ears.room_for(4) {
            // The end of a pass and what is written from there on could not go
            // along, so all stays as it is.
            return Err("the device has stopped answering".into());
        }
        if matches!(
            a,
            Action::Play | Action::Pause | Action::Stop | Action::Home | Action::Seek(_)
        ) {
            self.end_pass();
            // The stream is where the pass has ended until it hears of this.
            self.write_rides();
            // A send that is still held can be given up yet.
            if self.turning.is_none() {
                self.settle_mix();
            }
        } else {
            self.commit_pending_mix();
        }
        if self.is_for_points(&a) {
            return self.edit_curve(&a);
        }
        match a {
            Action::DuplicateTake(i) | Action::ChooseTake(i) | Action::CompTake(i) => {
                let before = self.doc.clone().ok_or("open a session")?;
                let allow = self.allowed();
                let mut next = before.clone();
                let status = match a {
                    Action::DuplicateTake(_) => {
                        next.duplicate_take(i)?;
                        "Added a muted copy of the take"
                    }
                    Action::ChooseTake(_) => {
                        next.select_take(i)?;
                        "Selected take · other lanes muted"
                    }
                    _ => {
                        let range = self.cycle.active();
                        let range = range.ok_or("enable a loop to define the comp range")?;
                        edits::permit(allow, &mut next, |doc| doc.comp_take(i, range))?;
                        "Loop copied to main · select main to hear the comp"
                    }
                };
                if next != before {
                    self.refresh(next, self.path.clone(), self.pool.clone())?;
                    self.history.record(before);
                }
                self.status = status.into();
            }
            Action::Open(p) => {
                // A command line can have named it from where that was typed.
                let p = std::path::absolute(p)?;
                if brotools_session_import::is_midi(&p) {
                    return self.add_midi(Some(p));
                }
                let wav = ["wav", "bwf", "flac", "mp3"]
                    .iter()
                    .any(|w| p.extension().is_some_and(|e| e.eq_ignore_ascii_case(w)));
                // One opened by itself makes a session with its markers.
                if wav || (self.doc.is_some() && brotools_session_import::is_aiff(&p)) {
                    return self.run(Action::Import(vec![p], false));
                }
                // What the window has not seen yet counts too.
                self.follow_ride();
                self.settle_owns();
                if self.dirty() && !self.workspace.discard {
                    return Err("save changes before opening another project".into());
                }
                if templates::is_template(&p) {
                    self.new_from(p);
                    return Ok(());
                }
                let snapshot = recovery::is_snapshot(&p);
                let foreign = brotools_session_import::is_foreign(&p);
                let mut unsaved = false;
                let mut note = String::new();
                let mut left_out = Vec::new();
                let original;
                let mut read = None;
                if foreign {
                    let opened = if self.scripts.quiet {
                        brotools_session_import::open(&p, &Default::default())?
                    } else {
                        open_foreign(&p)?
                    };
                    original = opened.original;
                    unsaved = !opened.saved && original.is_none();
                    note = opened.note;
                    left_out = opened.left_out;
                    self.editing.replaces = true;
                    self.take_up(opened.session, opened.project, MediaPool::default())?;
                } else if snapshot {
                    let found = ptx::recovered(&p, Session::load(&p)?);
                    (original, note) = (found.original, found.note);
                    self.editing.replaces = true;
                    self.take_up(found.session, found.project, MediaPool::default())?;
                } else {
                    let doc = Session::load(&p)?;
                    read = Some(doc.clone());
                    original = None;
                    self.editing.replaces = true;
                    self.take_up(doc, p.clone(), MediaPool::default())?;
                }
                self.reset_session_windows();
                self.unsaved = unsaved;
                self.original = original;
                // Tempo rounding alone does not warrant an interruption.
                self.left_out_open = left_out.iter().any(|l| !l.starts_with("MIDI can sit"));
                self.left_out = left_out;
                self.saved = if snapshot { None } else { self.doc.clone() };
                self.disk = read
                    .filter(|_| !snapshot)
                    .filter(|r| self.doc.as_ref() != Some(r));
                if !snapshot {
                    self.remember_project(&p);
                    self.recovery.clean();
                }
                self.status = if snapshot {
                    note
                } else if foreign {
                    format!(
                        "Opened {} · {note}",
                        p.file_name().unwrap_or_default().to_string_lossy()
                    )
                } else {
                    "Project loaded".into()
                };
                self.tell_loose();
                self.tell_inputs();
            }
            Action::Import(files, spot) => {
                if self.other_rate(&files).is_some() {
                    return self.convert(files, spot, self.preferences.usual.quality);
                }
                self.import_files(&files, spot, &[])?;
            }
            Action::Save(copy) => self.save(copy, captured)?,
            Action::RecoveryCopy => {
                let captured = captured.map(|c| c.doc).or_else(|| {
                    let mut doc = self.doc.clone()?;
                    self.hosts.note(&mut doc);
                    Some(doc)
                });
                let Some(doc) = captured else { return Ok(()) };
                if let Some(mut path) = FileDialog::new()
                    .set_title("Save edits without verifying or copying audio")
                    .add_filter("Bro Tools session", &["brotools"])
                    .set_file_name("Recovery.brotools")
                    .save_file()
                {
                    if path.extension().is_none() {
                        path.set_extension("brotools");
                    }
                    doc.save_recovery_copy(&self.path, &path)?;
                    self.status = format!(
                        "Recovery copy saved · Media unverified · {}",
                        path.display()
                    );
                }
            }
            Action::Bounce => self.ask_mix(),
            Action::Play => self.turn_playback()?,
            Action::Pause => match &self.playback {
                Some(play) if !self.paused => {
                    self.cursor = play.ctrl.cursor();
                    play.ctrl.command.store(PAUSE, SeqCst);
                    self.hush_keys();
                    self.end_pass();
                    self.paused = true;
                    self.settle_point();
                    self.transport_status = "Paused".into();
                }
                // No take begins with this, whatever Play would do.
                _ if self.paused || self.aside => self.turn_playback()?,
                _ => {}
            },
            Action::Stop | Action::Home => {
                self.quiet_auditions();
                self.stop_playback();
                if matches!(a, Action::Home) {
                    self.go_to_zero();
                }
                self.transport_status = "Stopped".into();
            }
            Action::Seek(frame) => {
                // Whoever knows the exact tick says so afterwards.
                if self.split.is_none() {
                    self.editors.mark = None;
                }
                if self.dynamic.on && self.relocate(frame)? {
                    return Ok(());
                }
                self.cursor = frame.min(self.end);
                let halted = self.paused || self.aside;
                let part = self.part.take().is_some() && self.playback.is_some();
                if part && !self.paused {
                    // Its playback ends with the selection, but this goes on.
                    let to = self.cursor;
                    self.end_playback("Stopped");
                    self.cursor = to;
                    self.settle_point();
                    self.play_on(Default::default())?;
                    self.sync.jumped = true;
                    return Ok(());
                }
                if self.paused {
                    // What plays from there is settled once it goes on.
                    self.release("Paused");
                }
                if self.playback.is_some() {
                    // A loop does not let it out.
                    self.cursor = folded(&self.prepared.0, self.cursor);
                } else if halted {
                    (self.aside, self.halt) = (true, None);
                }
                if !self.dynamic.on {
                    self.began = self.began.map(|_| self.cursor);
                }
                if halted || self.playback.is_some() {
                    self.hush_keys();
                }
                self.sync.jumped = true;
                if let Some(p) = &self.playback {
                    p.ctrl.prepare(self.cursor);
                    // What is written there is heard from its first frame on.
                    let _together = self.ears.change();
                    p.ctrl.seek(self.cursor);
                    self.ready_writes();
                }
                self.settle_point();
            }
            Action::Undo(redo) => {
                self.step(redo)?;
            }
            Action::Recall(done) => {
                self.break_rides();
                self.travel(done)?;
            }
            Action::Command(command) => {
                let bar = match command {
                    edits::Command::Meter(bar, ..) => Some(bar),
                    _ => None,
                };
                self.editors.changed.take();
                let source = match command {
                    edits::Command::Notes(_) => self.chosen_notes().map(|(source, _)| source),
                    _ => None,
                };
                self.command(command)?;
                if let Some(source) = source {
                    self.keep_chosen(source);
                }
                if let Some(bar) = bar {
                    self.metered(bar)?;
                }
            }
            Action::Split => self.command(edits::Command::Split)?,
            Action::Delete => self.command(edits::Command::Delete)?,
            Action::ToggleClipMute => self.command(edits::Command::Mute)?,
            Action::Edge(
                track,
                clip,
                zone @ (tools::Zone::TrimStart | tools::Zone::TrimEnd),
                to,
            ) if self.stretches() => {
                let start = zone == tools::Zone::TrimStart;
                let ordinary = self
                    .doc
                    .as_ref()
                    .and_then(|doc| doc.tracks.get(track))
                    .is_some_and(|t| {
                        t.props.elastic.is_none()
                            && t.clips
                                .get(clip)
                                .is_some_and(|c| c.props.warp.is_none() && !c.holds_notes())
                    });
                if ordinary && self.preferences.usual.tce_shift {
                    self.time_trim(track, clip, start, to)?;
                } else {
                    let edit = brotools_engine::WarpEdit::Stretch(start, to);
                    self.warp(vec![((track, clip), edit)])?;
                }
            }
            Action::Edge(track, clip, zone, to) => self.trim_edges(&[(track, clip)], zone, to)?,
            Action::ScrubTrim(targets, zone, to) => self.trim_edges(&targets, zone, to)?,
            Action::Move(track, clip, to) => {
                self.command(edits::Command::Move(track, clip, to))?;
            }
            Action::Carry(clips, how, cut) => self.carry_clips(&clips, &how, cut)?,
            Action::Select(how) => self.reselect(how)?,
            Action::Extend => self.duplicate_and_extend()?,
            Action::Pick(by, to) => self.pick_notes(&by, to)?,
            Action::AudioSuite(id) => self.render_audiosuite(id)?,
            Action::ClearRange | Action::SeparateRange => {
                let before = self.doc.clone().ok_or("open a project")?;
                let span = self.span.clone().ok_or("select a range first")?;
                let mut next = before.clone();
                let clear = matches!(a, Action::ClearRange);
                let close = self.mode == tools::Mode::Shuffle;
                let follow = !self.editing.apart;
                let changed = edits::permit(self.allowed(), &mut next, |doc| match clear {
                    true => clipboard::clear(doc, &span, close, follow),
                    false => clipboard::separate(doc, &span),
                })?;
                if !changed {
                    self.status = "Nothing to edit in the selection".into();
                    return Ok(());
                }
                self.refresh(next, self.path.clone(), self.pool.clone())?;
                self.history.record(before);
                // Closing the gap moved other audio to this place.
                let closed = clear && self.mode == tools::Mode::Shuffle;
                self.span = (!closed).then_some(span);
                let done = if clear { "Cleared" } else { "Separated" };
                self.status = format!("{done} the selected range");
            }
            Action::Copy(cut) if self.ranged() => {
                let doc = self.doc.as_ref().ok_or("open a project")?;
                let span = self.span.clone().ok_or("select a range first")?;
                let range = span.range();
                let audio = clipboard::Audio::range(doc, &span, !self.editing.apart)?;
                let upper = Some(audio.upper(doc, &span));
                if cut {
                    self.run(Action::ClearRange)?;
                    self.span = None;
                    self.put_insertion(range.start);
                    self.paste_target = upper;
                }
                self.clipboard = Some(audio);
                self.editors.held = None;
                self.editing.label = true;
                self.status = if cut { "Cut range" } else { "Copied range" }.into();
            }
            Action::Copy(cut) => {
                let doc = self.doc.as_ref().ok_or("open a project")?;
                let (i, j) = self.selection.ok_or("choose a clip")?;
                let area = self.area()?;
                let own = clip_members(doc, i, j)?.len();
                let grouped =
                    !doc.tracks[i].clips[j].props.groups.is_empty() || area.clips.len() > own;
                let at = area.range.start;
                let (audio, i) = if grouped {
                    let first = *area.tracks.first().ok_or("choose a clip")?;
                    let audio = clipboard::Audio::members(doc, &area, !self.editing.apart)?;
                    (audio, first)
                } else {
                    (clipboard::Audio::copy(doc, i, j, !self.editing.apart)?, i)
                };
                if cut {
                    self.run(Action::Delete)?;
                    self.put_insertion(at);
                    self.paste_target = Some(i);
                }
                self.clipboard = Some(audio);
                self.editors.held = None;
                self.editing.label = true;
                self.status = if cut { "Cut clip" } else { "Copied clip" }.into();
            }
            Action::Paste if self.holds_gain() => {
                self.command(edits::Command::Gain(gain_commands::Gain::Paste))?;
            }
            Action::Paste if self.pastes_notes() => self.paste_notes()?,
            Action::Duplicate if self.repeats() => {
                self.command(edits::Command::Repeat(1))?;
                let at = match self.span.as_ref().filter(|_| self.ranged()) {
                    Some(span) => span.range().start,
                    None => self.area()?.range.start,
                };
                self.put_insertion(at.min(self.end));
            }
            Action::Paste if self.holds_curves() => {
                self.command(edits::Command::Special(special::Special::Paste {
                    fill: false,
                }))?;
            }
            Action::Paste | Action::Duplicate => {
                let before = self.doc.clone().ok_or("open a project")?;
                let mut next = before.clone();
                let held = match a {
                    Action::Duplicate => None,
                    _ => self.clipboard.as_ref(),
                };
                // A selected range is where it goes. Tracks above that hold
                // nothing of the kind do not count.
                let upper = |span: &tools::Span| {
                    held.map_or(*span.tracks().start(), |h| h.upper(&before, span))
                };
                let goal = match &self.span {
                    Some(span) => Some((upper(span), self.paste_place())),
                    None => {
                        let chosen = self.selection.map(|(i, _)| i).or(self.paste_target);
                        chosen.map(|i| (i, self.insertion()..self.insertion()))
                    }
                };
                let shuffle = self.mode == tools::Mode::Shuffle;
                let follow = !self.editing.apart;
                if let Some(audio) = held.filter(|a| a.is_range()) {
                    let (track, old) = goal.ok_or("click the target lane first")?;
                    let at = old.start;
                    let pasted = edits::permit(self.allowed(), &mut next, |doc| {
                        audio.replace(doc, track, old, shuffle, follow)
                    })?;
                    if next != before {
                        self.refresh(next, self.path.clone(), self.pool.clone())?;
                        self.history.record(before);
                    }
                    self.put_insertion(at.min(self.end));
                    self.paste_target = Some(track);
                    match pasted.span {
                        Some(span) => {
                            self.editing.made = Some(span.clone());
                            self.span = Some(span);
                        }
                        None => self.pick_made(&pasted.clips),
                    }
                    self.status = "Pasted range".into();
                    self.status += &follow::left_out(pasted.missing);
                    return Ok(());
                }
                let (chosen, made, missing) = if matches!(a, Action::Duplicate) {
                    // Not on a hidden track.
                    self.area()?;
                    let (i, j) = self.selection.ok_or("select a clip to duplicate")?;
                    let audio = clipboard::Audio::copy(&before, i, j, follow)?;
                    let source = &before.tracks[i].clips[j];
                    let at = source
                        .start
                        .checked_add(source.frames)
                        .ok_or("timeline overflow")?;
                    audio.paste(&mut next, i, at..at, false, follow)?
                } else {
                    let (i, old) = goal.ok_or("click the target lane first")?;
                    if !before.is_shown(i) {
                        return Err("this track is hidden. Show it first.".into());
                    }
                    let held = held.ok_or("copy an audio clip first")?;
                    edits::permit(self.allowed(), &mut next, |doc| {
                        held.paste(doc, i, old, shuffle, follow)
                    })?
                };
                let clip = &next.tracks[chosen.0].clips[chosen.1];
                let end = clip
                    .start
                    .checked_add(clip.frames)
                    .ok_or("paste overflow")?;
                self.refresh(next, self.path.clone(), self.pool.clone())?;
                self.history.record(before);
                self.put_insertion(end);
                self.paste_target = Some(chosen.0);
                self.pick_made(&made);
                // The same clips from the side that was asked for.
                self.selection = self.selection.map(|_| chosen);
                self.status = "Inserted audio reference · Overlaps sum".into();
                self.status += &follow::left_out(missing);
            }
            edit => {
                let Some(mut next) = self.doc.clone() else {
                    return Ok(());
                };
                let (source, j) = self.selection.ok_or("select a clip first")?;
                self.area()?;
                let allow = self.allowed();
                let members = clip_members(&next, source, j)?;
                let original = next.tracks[source].clips[j].clone();
                let muted = match &edit {
                    Action::Edit(clip) => edits::mute_group(&mut next, (source, j), clip, allow)?,
                    _ => false,
                };
                let members = if muted { vec![] } else { members };
                for i in members {
                    match &edit {
                        Action::Edit(clip) => {
                            let old = &next.tracks[i].clips[j];
                            let new = if i == source {
                                clip.clone()
                            } else {
                                paired_edit(&original, clip, old)?
                            };
                            edits::may_change(old, &new, allow)?;
                            next.tracks[i].clips[j] = new;
                        }
                        Action::Crossfade {
                            batch,
                            shape,
                            outgoing,
                        } => {
                            let (batch, shape) = (*batch, *shape);
                            let selected = &next.tracks[i].clips[j];
                            if !batch
                                && !(selected.start..selected.start + selected.frames)
                                    .contains(&self.insertion())
                            {
                                return Err("place the cursor in the selected clip overlap".into());
                            }
                            let at = (!batch).then_some(self.insertion());
                            edits::permit(allow, &mut next, |doc| {
                                doc.tracks[i].crossfade_curves(at, shape, outgoing.unwrap_or(shape))
                            })?;
                        }
                        _ => unreachable!(),
                    }
                }
                let previous = self.doc.clone().unwrap();
                self.editing.steady = matches!(edit, Action::Edit(_));
                if self.editing.steady && !self.editing.apart {
                    follow::placed(&previous, &mut next, (source, j))?;
                }
                self.refresh(next, self.path.clone(), self.pool.clone())?;
                self.history.record(previous);
                self.status = "Timeline edited · Source audio unchanged".into();
            }
        }
        Ok(())
    }
    fn setup(&self) -> Prepared {
        (
            match &self.alone {
                Some(alone) => alone.looped(self.end),
                None => self.cycle.active(),
            },
            self.io.output.clone(),
            self.io.block,
            self.io.output_pick,
            self.hosts.stamp(),
            self.pool.midi_offset,
            self.pool.raw_keys,
        )
    }
    /// Whether the input of a track is heard in place of its recording.
    fn replaced(&self, i: usize) -> bool {
        let live = self.tape.live.as_ref();
        self.arm.only().contains(&i) || live.is_some_and(|l| l.punched(i))
    }
    /// The strips of a session as they are heard: under masters, folders, solos and
    /// the input buttons.
    fn levels(&self, doc: &Session) -> Result<Vec<brotools_engine::Track>> {
        let mut levels = groups::levels(doc, &self.solo)?;
        for (i, level) in levels.iter_mut().enumerate() {
            if self.replaced(i) {
                level.shut_off();
            }
        }
        Ok(levels)
    }
    /// The session as the solo and input buttons leave it.
    fn player(&mut self, doc: &Session) -> Result<Player> {
        // On all of its channels or on two, by what the device has at this rate.
        let wide = doc.outputs.iter().any(|o| o.wide.is_some());
        let there = match wide {
            true => Some(self.open_out(doc.sample_rate)?.channels),
            false => None,
        };
        self.surround.made = there;
        let there = there.and_then(|n| u16::try_from(n).ok());
        let player = self.sounding(|own| -> Result<Player> {
            let shown = doc.for_width(there);
            let mut player = shown.metered(&own.path, &mut own.pool)?;
            own.surround.strips = doc.channel_strips()?;
            own.add_keys(doc, &mut player);
            Ok(player)
        })?;
        // Read once it is told where to begin.
        self.click.wire(doc, &player.controls());
        self.riding.fresh(&*doc.heard()?, player.delays());
        self.meters.clear();
        let m = player.mixer();
        for (i, level) in self.levels(doc)?.iter().enumerate() {
            m.set(i, level);
        }
        self.solo.listen(doc, &m);
        Ok(player)
    }
    /// Play from the cursor to the end of the session, whatever else the Play
    /// button would do now.
    fn play_on(&mut self, count: stage::Count) -> Result<()> {
        let Some(doc) = self.doc.clone().filter(|_| self.cursor < self.end) else {
            return Ok(());
        };
        self.click.records = false;
        self.riding.start_over();
        self.come_back(false);
        let mut player = self.player(&doc)?;
        player.seek(self.cursor);
        self.roll(player, None, count, None)?;
        self.began = Some(self.cursor);
        self.scrolling.watch(true);
        Ok(())
    }
    fn end_playback(&mut self, reason: &str) {
        if let Some(live) = &mut self.tape.live {
            // The stream has to stay until the take is finished.
            return live.stop();
        }
        self.settle_pause();
        let held = self.finish_pass();
        self.part = None;
        let back = self.alone.take().is_some_and(|a| a.back);
        match self.began.take() {
            // The marker goes along with the insertion.
            Some(_) if self.preferences.follows && !back => self.dynamic.at = self.cursor,
            Some(began) => {
                self.cursor = began.min(self.end);
                self.settle_point();
            }
            None => {}
        }
        self.dynamic.sought = false;
        self.release(reason);
        if held {
            // Inputs go back to their own levels.
            self.mix();
        }
    }
    /// Stop, as someone asked for it. A later Play does not record.
    fn stop_playback(&mut self) {
        self.tape.ready = false;
        self.leave_off("Stopped");
    }
    /// End playback before its own end, where the output has got to.
    fn leave_off(&mut self, reason: &str) {
        // A take knows by itself where it ended, also while it is placed.
        let own = |p: &&Playback| self.tape.live.is_none() && !p.let_go;
        let ctrl = self.playback.as_ref().filter(own).map(|p| p.ctrl.clone());
        if let Some(ctrl) = &ctrl {
            self.cursor = ctrl.cursor();
            #[cfg(test)]
            if let Some(meddle) = crate::LOOKED.take() {
                meddle();
            }
        }
        let back = self.alone.as_ref().is_some_and(|a| a.back);
        self.end_playback(reason);
        if let Some(ctrl) = ctrl.filter(|_| self.preferences.follows && !back) {
            self.landing = Some((ctrl, self.cursor));
        }
    }
    /// The cursor, and in a pause the insertion point, go where the output is.
    fn follow_output(&mut self) {
        if let Some(p) = &self.playback {
            let at = p.ctrl.cursor();
            if std::mem::replace(&mut self.cursor, at) != at {
                self.settle_point();
            }
        }
    }
    /// Since a pause or a stop a block may have played that no frame of the
    /// window has seen yet. Whatever is asked for goes by the cursor after this.
    /// While it plays, what is written goes by the frames of the window.
    fn catch_up(&mut self) {
        self.land();
        if self.paused {
            self.follow_output();
        }
    }
    /// A block may have played since the cursor was read for a stop.
    fn land(&mut self) {
        let at = self.landing.as_ref().and_then(|(ctrl, _)| {
            // One that is over or lost by then answers no more.
            let same = |r: &(Playback, Instant)| Arc::ptr_eq(&r.0.ctrl, ctrl) && !r.0.failed();
            let gone = ctrl.done.load(Acquire) || !self.retiring.as_ref().is_some_and(same);
            ctrl.stopped().or_else(|| gone.then(|| ctrl.cursor()))
        });
        if let Some(at) = at
            && let Some((_, was)) = self.landing.take()
            && self.playback.is_none()
            && self.cursor == was
        {
            self.cursor = at.min(self.end);
            if self.dynamic.at == was {
                self.dynamic.at = self.cursor;
            }
            if self.halt == Some(was) {
                // A pause that nothing has moved goes on from there.
                self.halt = Some(self.cursor);
            }
            self.settle_point();
        }
    }
    /// The transport starts out from here, wherever an older stop ends.
    fn set_out_from(&mut self, frame: u64) {
        self.landing = None;
        self.cursor = frame;
    }
    /// The insertion and the marker.
    fn go_to_zero(&mut self) {
        self.set_out_from(0);
        self.dynamic.at = 0;
        self.settle_point();
    }
    /// End playback for a take, which begins where the cursor is now.
    fn make_way(&mut self) {
        self.began = None;
        self.end_playback("Stopped");
    }
    /// End playback for something else that changed. A pause goes on.
    fn interrupt(&mut self, reason: &str) {
        if self.paused {
            self.lend_output();
        } else if !self.aside {
            self.leave_off(reason);
        }
    }
    /// Let go of the stream only. The transport keeps its place, and what it
    /// knows of where playback began and ends.
    fn release(&mut self, reason: &str) {
        // Keys struck since a take stopped go on.
        let ends = self.playback.as_ref().map(|p| !p.let_go);
        if ends.unwrap_or(self.aside) {
            self.hush_keys();
        }
        self.paused = false;
        self.aside = false;
        if let Some(p) = self.playback.take() {
            self.playback_warning = p.ctrl.notices.summary();
            if !p.failed() && !p.ctrl.done.load(Acquire) {
                p.ctrl.end();
                self.retiring = Some((p, Instant::now()));
            }
            self.transport_status = reason.into();
            self.settle_point();
        }
    }
    fn poll_playback(&mut self, ctx: &egui::Context) {
        self.land();
        let strips = self.doc.as_ref().map_or(0, |d| d.tracks.len());
        let mixer = self.playback.as_ref().map(|p| &p.mixer);
        let mut other = self.arm.only().clone();
        let live = self.tape.live.as_ref();
        other.extend((0..strips).filter(|&i| live.is_some_and(|l| l.punched(i))));
        self.meters.listen(mixer, strips, &other);
        self.meters.listen_sends(mixer, self.doc.as_ref(), &other);
        self.surround.listen(mixer);
        self.hear_load();
        // Once it is over or lost, the cursor read after that is where.
        let how = |p: &Playback| (p.failed(), p.ctrl.done.load(Acquire));
        let (lost, over) = self.playback.as_ref().map(how).unwrap_or_default();
        if self.playback.is_some() {
            self.follow_output();
            #[cfg(test)]
            if let Some(meddle) = crate::LOOKED.take() {
                meddle();
            }
            // It can be over already, and all of it counts.
            self.ride();
        } else {
            // They may have waited for a dialog.
            self.end_step();
        }
        if let Some(p) = &self.playback {
            if lost {
                let told = "Output stream error";
                if self.paused {
                    // It goes on once there is an output again.
                    self.lend_output();
                    self.transport_status = told.into();
                } else {
                    self.end_playback(told);
                }
            } else if over {
                let reason = if p.ctrl.requested_seek().is_some() {
                    "Stopped at seek target"
                } else if self.part.is_some() {
                    "End of selection"
                } else {
                    "End of session"
                };
                self.end_playback(reason);
            }
            ctx.request_repaint_after(Duration::from_millis(16));
        }
        self.follow_count();
        self.poll_dynamic();
        self.poll_live(ctx);
        self.poll_ears(ctx);
        self.connect_master_meter();
        let fresh = self.ears.peak();
        self.meters.hear(fresh);
        let usual = self.preferences.usual;
        self.follow_usual();
        if self.meters.put_out(usual.lights.time()) | self.meters.falls() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        self.limit_undo();
        // One that nobody waits for never shows.
        let delay = if usual.tips { TIPS } else { 1e6 };
        if ctx.style().interaction.tooltip_delay != delay {
            ctx.all_styles_mut(|s| s.interaction.tooltip_delay = delay);
        }
        self.peak = 0.;
    }
    /// A selected range comes first, then the selected clip.
    fn deletion(&self) -> Action {
        match self.ranged() {
            true => Action::ClearRange,
            false => Action::Delete,
        }
    }
    fn separation(&self) -> Action {
        match self.ranged() {
            true => Action::SeparateRange,
            false => Action::Split,
        }
    }
    /// The Edit selection as a stretch of time, for all that render, show or measure
    /// it. What plays and records goes by `timeline_range`. In a lane it can go on behind the end of the session, up to
    /// the last point, but that is no time of the session.
    fn time_range(&self) -> Option<std::ops::Range<u64>> {
        let span = self.span.as_ref()?;
        let mut range = span.range();
        if span.lane().is_some() {
            range.end = range.end.min(self.end);
        }
        (!range.is_empty()).then_some(range)
    }
    /// The part of the Timeline selection that lies inside the session.
    fn loopable(&self) -> Option<std::ops::Range<u64>> {
        let range = self.timeline_range()?;
        let range = range.start..range.end.min(self.end);
        (!range.is_empty()).then_some(range)
    }
    fn ranged(&self) -> bool {
        self.span.as_ref().is_some_and(|s| !s.range().is_empty())
    }
    /// Let the system know that there is something to paste.
    fn show_copied(&mut self, ctx: &egui::Context) {
        if std::mem::take(&mut self.editing.label) {
            ctx.copy_text("Bro Tools timeline clip".to_owned());
        }
    }
    fn shortcuts(&mut self, ctx: &egui::Context) {
        self.catch_up();
        self.show_copied(ctx);
        if self.run_keys(ctx) || self.workspace_keys(ctx) {
            return;
        }
        if !ctx.wants_keyboard_input() {
            self.claim_letters(ctx);
            if self.edit_window_notes(ctx) {
                return;
            }
            // A 1 of the keypad is no 1 for what follows.
            keypad::claim(ctx);
            self.shuttle_keys(ctx);
            if self.sync_keys(ctx)
                || self.video_keys(ctx)
                || self.dynamic_keys(ctx)
                || self.render_keys(ctx)
                || self.tab_keys(ctx)
                || window::float_keys(ctx)
                || self.focus_keys(ctx)
                || self.nudge_keys(ctx)
                || self.zoom_keys(ctx)
                || self.track_shortcuts(ctx)
                || self.edit_shortcuts(ctx)
            {
                return;
            }
            if ctx.input_mut(live::pause_key) {
                self.window_key(Action::Pause, true);
                return;
            }
            ctx.input_mut(start::drop_rest);
            let plain = |key| {
                let held = ctx.input(|i| window::struck(i, key));
                held.is_some_and(|m| m.is_none())
            };
            if plain(egui::Key::M) {
                self.drop_marker();
                return;
            }
            if plain(egui::Key::L) {
                self.open_locations();
                return;
            }
            if plain(egui::Key::R) {
                self.open_routes(routes::Page::Bus);
                return;
            }
            // Input monitoring has the same key without Alt, and takes both.
            let held = ctx.input(|i| window::struck(i, egui::Key::I));
            let both = egui::Modifiers::ALT | egui::Modifiers::SHIFT;
            if held.is_some_and(|m| m.matches_exact(both)) {
                return self.ask_session_data();
            }
            if self.arm_keys(ctx) {
                return;
            }
            // The longer combinations come first, or the short ones take them.
            use egui::{Key, KeyboardShortcut, Modifiers};
            let all = Modifiers::COMMAND;
            let pressed = |held: Modifiers, key| {
                ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(held, key)))
            };
            if pressed(all | Modifiers::SHIFT, Key::I) {
                return self.import(false);
            }
            if pressed(all, Key::I) {
                return self.ask_beat();
            }
            if pressed(all | Modifiers::SHIFT, Key::N) {
                return self.new_tracks();
            }
            if pressed(all | Modifiers::ALT, Key::F) {
                return self.scroll_to_track();
            }
            if pressed(all, Key::Num2) && self.doc.is_some() {
                self.setup.open = self.turned(self.setup.open);
                return;
            }
            if pressed(Modifiers::ALT, Key::Num7) {
                self.universe.open ^= true;
                return;
            }
            if pressed(Modifiers::ALT, Key::Semicolon) {
                return self.turn_workspace();
            }
            if pressed(Modifiers::ALT, Key::Equals) {
                self.turn_event_list();
                return;
            }
            if pressed(all | Modifiers::ALT, Key::M) {
                self.mixer_show.narrow ^= true;
                return;
            }
            if pressed(all, Key::N) {
                return self.new_session();
            }
            if pressed(all, Key::A) {
                return self.select_all();
            }
            if pressed(all, Key::O) {
                return self.open();
            }
            if pressed(all, Key::Q) {
                self.give_up_wait();
                return ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            if ctx.input_mut(live::record_key) {
                self.window_key(Action::Record, true);
                return;
            }
            if ctx.input(|i| window::presses(i, Key::F11)) > 0 {
                self.window_key(Action::Wait, true);
                return;
            }
            for (held, key, action) in [
                (all | Modifiers::ALT, Key::B, Action::Bounce),
                (all, Key::M, Action::ToggleClipMute),
                (all, Key::B, self.deletion()),
                (all, Key::E, self.separation()),
                (all, Key::Enter, Action::Seek(self.end)),
                (Modifiers::NONE, Key::Enter, Action::Seek(0)),
            ] {
                if pressed(held, key) {
                    return self.action(action);
                }
            }
            for (mode, _, _, key) in tools::Mode::ALL {
                if plain(key) {
                    self.mode = mode;
                }
            }
            for (tool, _, _, key) in tools::Tool::ALL {
                let Some(key) = key else { continue };
                // The same key goes through the kinds of a tool.
                for _ in 0..ctx.input(|i| window::presses(i, key)) {
                    if tool == tools::Tool::Pencil
                        && self.tool == tool
                        && !self.preferences.tool_lock
                    {
                        self.editors.shape = self.editors.shape.next();
                    }
                    self.tool = tool;
                }
            }
            if tools::smart(ctx) {
                self.tool = tools::Tool::Smart;
            }
            // Only a range that is being drawn goes with its drag.
            let other = !matches!(self.drag, Some(tools::Drag::Select)) && ctx.input(tools::held);
            if tools::escaped(ctx) && !other {
                self.picked();
                self.span = None;
            }
            // egui-winit translates system clipboard shortcuts to semantic
            // events. The desktop clipboard receives only an opaque label.
            let transfer = ctx.input(|i| {
                i.events.iter().find_map(|event| match event {
                    egui::Event::Copy => Some(Action::Copy(false)),
                    egui::Event::Cut => Some(Action::Copy(true)),
                    egui::Event::Paste(_) => Some(Action::Paste),
                    _ => None,
                })
            });
            if let Some(cmd) = transfer {
                if let Err(e) = self.run(cmd.clone()) {
                    self.refused(cmd, e);
                }
                self.show_copied(ctx);
                return;
            }
            let action = ctx.input(|i| {
                use egui::Key;
                let with = |key| window::struck(i, key).filter(|m| m.command);
                let without = |key| window::struck(i, key).filter(|m| !m.command);
                if i.key_pressed(Key::Space) {
                    Some(Action::Play)
                } else if i.key_pressed(Key::Home) {
                    Some(Action::Home)
                } else if with(Key::C).is_some() {
                    Some(Action::Copy(false))
                } else if with(Key::X).is_some() {
                    Some(Action::Copy(true))
                } else if with(Key::V).is_some() {
                    Some(Action::Paste)
                } else if with(Key::D).is_some() {
                    Some(Action::Duplicate)
                } else if let Some(held) = with(Key::Z) {
                    Some(Action::Undo(held.shift))
                } else if let Some(held) = with(Key::S) {
                    Some(Action::Save(held.shift))
                } else if let Some(held) = without(Key::X) {
                    Some(Action::Crossfade {
                        batch: held.alt,
                        outgoing: None,
                        shape: if held.shift {
                            brotools_engine::FadeShape::Linear
                        } else {
                            brotools_engine::FadeShape::EqualPower
                        },
                    })
                } else if let Some(held) = without(Key::T).filter(|m| !m.alt) {
                    self.selection.map(|(track, _)| {
                        if held.shift {
                            Action::DuplicateTake(track)
                        } else {
                            Action::ChooseTake(track)
                        }
                    })
                } else if without(Key::U).is_some_and(|m| m.is_none()) {
                    Some(Action::ToggleClipMute)
                } else if i.key_pressed(Key::B) {
                    Some(self.separation())
                } else if i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace) {
                    Some(self.deletion())
                } else {
                    None
                }
            });
            if let Some(a) = action {
                self.window_key(a, true);
            }
        }
    }
}

impl Studio {
    fn begin_take(&mut self, passes: Option<record::Passes>) -> Result<()> {
        if self.recording.is_some() || self.tape.live.is_some() {
            return Err("a recording is already running".into());
        }
        if self.dialog_open() {
            return Err(live::DIALOG.into());
        }
        if cfg!(test) {
            return Err("a test cannot answer a file dialog".into());
        }
        let ending = self.doc.as_ref().map_or("wav", |d| d.container.ending());
        let Some(mut path) = FileDialog::new()
            .set_title("Record from selected input to a new file")
            .add_filter("WAV or AIFF", &["wav", "aif", "aiff"])
            .set_file_name(format!("Take.{ending}"))
            .save_file()
        else {
            return Ok(());
        };
        if path.extension().is_none() {
            path.set_extension(ending);
        }
        if brotools_engine::Container::of(&path).is_none() {
            return Err("use a WAV or AIFF filename".into());
        }
        self.record_into(path, passes)
    }
    fn record_into(&mut self, path: PathBuf, passes: Option<record::Passes>) -> Result<()> {
        self.or_pause(|s| s.try_record_into(path, passes))
    }
    /// Only if this fails, a pause that it has ended is taken up again.
    fn or_pause(&mut self, begin: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        self.land();
        if self.tape.live.is_none() {
            // It ends what plays, so it begins where that has got to.
            self.follow_output();
        }
        let kept = self.standing();
        match begin(self) {
            Ok(()) => Ok(()),
            failed => self.stand_again(kept, failed),
        }
    }
    fn try_record_into(&mut self, path: PathBuf, passes: Option<record::Passes>) -> Result<()> {
        if let Some(doc) = &self.doc {
            self.history.verify_take_path(&self.path, doc, &path)?;
            doc.compile(&self.path, &mut self.pool)?;
            self.pool.retain_referenced(&self.path, doc, &self.history);
        }
        self.quiet_auditions();
        self.make_way();
        self.ears.close();
        self.end_thru();
        self.come_back(true);
        let begun = record::Recording::begin(
            path,
            self.doc.as_ref().map(|s| s.sample_rate),
            if passes.is_some() {
                self.cycle.active().ok_or("enable a playback loop")?.start
            } else {
                self.cursor
            },
            &self.io,
            passes,
            self.doc.as_ref().map_or(Depth::Float, |s| s.bit_depth),
        );
        self.io.learn(true, &begun);
        let take = begun?;
        if let Some(doc) = &self.doc {
            take.reserve(self.history.reserved(&self.path, doc));
            take.clock(doc.timecode);
        }
        self.recording = Some(take);
        Ok(())
    }
    fn finish_take(&mut self) -> Result<()> {
        let Some(take) = self.recording.take() else {
            return Ok(());
        };
        let start = take.start;
        self.conclude(start, take.finish())
    }
    /// Places what was recorded and leaves the cursor as Stop does.
    fn conclude(&mut self, start: u64, take: Result<record::Take>) -> Result<()> {
        // The window may not have seen the last block.
        let end = take.as_ref().ok().filter(|t| t.kept > 0);
        let at = end.map_or(self.cursor, record::Take::end);
        let done = take.and_then(|take| self.place_or_recover(&take));
        let to = if self.preferences.follows { at } else { start };
        self.cursor = to.min(self.end);
        self.settle_point();
        done
    }
    fn place_or_recover(&mut self, take: &record::Take) -> Result<()> {
        let result = if take.partial {
            let kept = clock(take.kept, take.rate);
            let told = [take.cause.as_str(), &take.notices];
            let told = told.into_iter().filter(|t| !t.is_empty());
            let told = told.collect::<Vec<_>>().join(" · ");
            Err(format!("cut short, {kept} kept: {told}").into())
        } else {
            self.place_take(take)
        };
        if let Err(e) = result {
            let recovery = match take.recover() {
                Ok(path) => format!("Open {}", path.display()),
                Err(error) => format!("Could not save position: {error}"),
            };
            return Err(format!(
                "Take {} at frame {} ({} Hz) · {e} · {recovery}",
                take.path.display(),
                take.start,
                take.rate
            )
            .into());
        }
        Ok(())
    }
    fn place_take(&mut self, take: &record::Take) -> Result<()> {
        let project = if self.path.as_os_str().is_empty() {
            take.path.with_extension("brotools")
        } else {
            self.path.clone()
        };
        let mut next = take.session(&project)?;
        let before = self.doc.clone();
        if let Some(mut existing) = before.clone() {
            if take.passes.is_some() {
                let group = existing
                    .tracks
                    .iter()
                    .filter_map(|t| t.take.map(|v| v.group))
                    .max()
                    .unwrap_or_default()
                    .checked_add(1)
                    .ok_or("take group limit")?;
                for track in &mut next.tracks {
                    track
                        .take
                        .as_mut()
                        .ok_or("loop recording missing lane")?
                        .group = group;
                }
            }
            existing.tracks.append(&mut next.tracks);
            next = existing;
        }
        self.replace(next, project, self.pool.clone(), false)?;
        if let Some(previous) = before {
            self.history.record(previous);
        }
        self.status = format!("Recorded {} {}", take.path.display(), take.notices);
        Ok(())
    }
    fn open(&mut self) {
        if let Some(p) = FileDialog::new()
            .add_filter("Sessions", &openable())
            .pick_file()
        {
            self.action(Action::Open(p));
        }
    }
    /// New tracks for these files, where some have a converted copy by now.
    fn import_files(
        &mut self,
        files: &[PathBuf],
        spot: bool,
        made: &[Option<brotools_engine::Converted>],
    ) -> Result<()> {
        if files.is_empty() {
            return Ok(());
        }
        let has = |n: usize| made.get(n).is_some_and(Option::is_some);
        if (0..files.len()).any(|n| !has(n) && rates::is_packed(&files[n])) {
            let why = "save a session first. What is in FLAC and MP3 files goes into its Audio Files folder";
            return Err(why.into());
        }
        let path = if self.path.as_os_str().is_empty() {
            std::env::current_dir()?.join("Untitled.brotools")
        } else {
            self.path.clone()
        };
        if let Some(doc) = &self.doc {
            self.pool.retain_referenced(&path, doc, &self.history);
        }
        // Converted copies stand in for their files, under the names of those.
        let copy = |n: usize| made.get(n)?.as_ref().map(|m| m.file.to_path_buf());
        let all = files.iter().enumerate();
        let now = all.map(|(n, f)| copy(n).unwrap_or_else(|| f.clone()));
        let now = now.collect::<Vec<_>>();
        let mut incoming = if spot {
            Session::broadcast_stems(&path, &now)?
        } else {
            Session::stems(&path, &now)?
        };
        for (n, (track, file)) in incoming.tracks.iter_mut().zip(files).enumerate() {
            if let Some(Some(copy)) = made.get(n)
                && !copy.comments.is_empty()
                && track.props.comments.is_empty()
            {
                track.props.comments.clone_from(&copy.comments);
            }
            if let Some(name) = file.file_stem().and_then(|n| n.to_str()) {
                name.clone_into(&mut track.name);
            }
        }
        let mut next = self.doc.clone().unwrap_or_else(|| Session {
            grouping: Default::default(),
            timecode: Default::default(),
            pan_depth: Default::default(),
            bit_depth: Depth::Int24,
            song: None,
            split_stereo: false,
            bar_offset: 0,
            container: Default::default(),
            outputs: vec![],
            loose: vec![],
            video: None,
            version: 1,
            locations: vec![],
            minimum_frames: None,
            sample_rate: incoming.sample_rate,
            tracks: vec![],
        });
        if incoming.sample_rate != next.sample_rate {
            return Err("match the session sample rate before import".into());
        }
        if spot {
            // One clip per file, still at its time of day.
            let clips = incoming.tracks.iter_mut().flat_map(|t| &mut t.clips);
            for (clip, file) in clips.zip(files) {
                let at = next.timecode.place(clip.start, next.sample_rate);
                clip.start = at.map_err(|e| format!("{}: {e}", file.display()))?;
            }
        }
        incoming.bind_media(&path)?;
        next.tracks.append(&mut incoming.tracks);
        let before = self.doc.clone();
        self.refresh(next, path, self.pool.clone())?;
        if let Some(previous) = before {
            self.history.record(previous);
        }
        self.status = format!(
            "WAV files imported   {} · {} · Audio only",
            files.len(),
            if spot {
                "BWF time references"
            } else {
                "Frame zero"
            }
        );
        Ok(())
    }
    fn import(&mut self, spot: bool) {
        if let Some(files) = FileDialog::new()
            .add_filter("Audio files", &AUDIO)
            .pick_files()
        {
            self.offer_files(files, spot);
        }
    }
    /// Asks for the exact place of a clip.
    fn spot_clip(&mut self, (i, j): (usize, usize)) {
        let doc = self.doc.as_ref();
        let Some(clip) = doc.and_then(|d| d.tracks.get(i)?.clips.get(j)) else {
            return;
        };
        let (fade_in, fade_out) = clip.fades.map_or((0, 0), |f| (f.fade_in, f.fade_out));
        // As a click on the clip does, which can have set a roll instead.
        self.editors.edit.let_go();
        self.span = None;
        self.paste_target = Some(i);
        self.board.pick(i);
        self.selection = Some((i, j));
        self.inspector = Some(ClipEdit {
            original_bounds: (clip.offset, clip.frames),
            clip: clip.clone(),
            fade_in,
            fade_out,
        });
    }
    fn timeline(&mut self, ui: &mut egui::Ui) {
        self.universe(ui);
        let picks = self.chosen();
        let picked = self.doc.as_ref();
        let picked = picked.and_then(|d| self.arm.picked_punch(d, &picks));
        let chosen_clips = match self.selection {
            Some(_) if !self.ranged() => self.area().map(|a| a.clips).unwrap_or_default(),
            one => one.into_iter().collect(),
        };
        // What a drag of one of the selected clips takes along.
        let lane = self.span.as_ref().and_then(tools::Span::lane);
        let several = self.area().ok().filter(|_| self.ranged() && lane.is_none());
        let several = several.map(|a| a.clips).filter(|own| own.len() > 1);
        self.follow_zoom();
        let stretches = self.stretches();
        let rolled = self.rolled();
        let still = !rolled.is_empty() || self.stopped();
        let follows = self.follows();
        let timed = self.time_range();
        let timeline = self.timeline_range();
        let (apart, armed) = (self.split.clone(), self.arm.any()[0]);
        let under_way = self.playback.is_some() || self.aside;
        let insertion = self.insertion();
        // Where a clip goes that is clicked with Start.
        let goal = self.time_range();
        let Some(doc) = &mut self.doc else {
            self.dashboard_page(ui);
            return;
        };
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        let visible = self.end.max(1) as f64 / self.zoom as f64;
        let head = self.show.header();
        let width = (ui.available_width() - head - GUTTER).max(50.);
        self.zooming.width = width;
        let scale = width as f64 / visible;
        let hidden = (self.end as f64 - visible).max(0.);
        let centered = self.scrolling.mode == scrolling::Mode::Center;
        if ui.rect_contains_pointer(ui.max_rect()) {
            let by = f64::from(ui.input(|i| i.smooth_scroll_delta.x)) / scale;
            if centered {
                if !under_way && self.tape.live.is_none() && by != 0. {
                    self.cursor = ((self.cursor as f64 - by).round() as u64).min(self.end);
                }
            } else if hidden > 0. {
                self.scroll -= by / hidden;
            }
        }
        let mut sight = scrolling::View {
            zoom: self.zoom,
            scroll: self.scroll.clamp(0., 1.),
            visible,
            hidden,
            cursor: self.cursor,
            chosen: (self.selection, timed.clone()),
        };
        sight.scroll = self.scrolling.follow(&sight);
        self.scroll = sight.scroll;
        let start = self.scrolling.origin(&sight);
        let strip = f32::from(u8::from(self.dynamic.on)) * tracks::RULER;
        let movies = doc
            .video
            .as_ref()
            .map_or(0., |v| video::HIGH * (1 + v.others.len()).min(3) as f32);
        let (r, response) = ui.allocate_exact_size(
            vec2(width + head, self.show.rulers() + strip + movies),
            egui::Sense::click_and_drag(),
        );
        let left = r.left() + head;
        let drawing = waves::Sight { start, left, scale };
        let x = |frame: u64| left + ((frame as f64 - start) * scale) as f32;
        let frame = |x: f32| (start + f64::from(x - left) / scale).round().max(0.) as u64;
        let chosen = match self.grid {
            brotools_engine::midi::Grid::Slip => brotools_engine::midi::Grid::Quarter,
            value => value,
        };
        let gridded = self.mode == tools::Mode::Grid;
        let sample_rate = doc.sample_rate;
        // Holding Shift lets go of the grid but leaves it in view.
        let snap_with = |sample, keys: egui::Modifiers| {
            let grid = match gridded && !keys.shift {
                true => chosen,
                false => brotools_engine::midi::Grid::Slip,
            };
            self.score.snap(sample, sample_rate, grid)
        };
        let now = ui.input(|i| i.modifiers);
        let snap = |sample| snap_with(sample, now);
        let pointer_frame = |at| snap(frame(at));
        let mut action = None;
        // Where the Timeline goes by itself, or what of it is selected.
        let mut time_to = None;
        let mut scrub_from = None;
        let mut trim_from = None;
        if let Some(detective) = &mut self.editing.detective {
            detective.missed(ui.ctx());
        }
        // The toolkit ends a drag on Escape as if the button had been let go.
        if tools::escaped(ui.ctx()) {
            self.auto_lanes.hand = None;
            if let Some(detective) = &mut self.editing.detective {
                detective.let_go();
            }
            self.warps.let_go();
            match &self.drag {
                Some(tools::Drag::Move { .. } | tools::Drag::Edge { .. }) => self.drag = None,
                Some(tools::Drag::Roll(_, was)) => {
                    self.rolls.amounts = *was;
                    self.drag = None;
                }
                Some(tools::Drag::Edit(_) | tools::Drag::SongStart) => self.drag = None,
                Some(tools::Drag::Time(_, was)) => {
                    if let Some(split) = &mut self.split {
                        split.range = was.clone();
                    }
                    self.drag = None;
                }
                _ => {}
            }
        }
        let mut song_gesture = matches!(self.drag, Some(tools::Drag::SongStart));
        let mut open_tempo = false;
        let mut on_mark = None;
        let mut identify = None;
        let mut warped = None;
        let mut gain_asked = None;
        let mut midi_from = None;
        let p = ui.painter();
        let mut divisions = Vec::new();
        if gridded && self.show.grid && scale > 0. {
            let mut point = left;
            // Bound work by visible pixels even on long, heavily zoomed-out projects.
            while point <= r.right() && divisions.len() < 512 {
                let tx = x(self.score.snap(frame(point), sample_rate, chosen));
                if tx >= left
                    && tx <= r.right()
                    && divisions.last().is_none_or(|last| tx - last >= 7.)
                {
                    divisions.push(tx);
                }
                point += 7.;
            }
        }
        let bars = rulers::Bars::new(doc, &self.score);
        let view = frame(left)..frame(r.right());
        let most = (width / 60.) as usize;
        let lines = bars.lines(view.clone(), most);
        let pointer_at = response.interact_pointer_pos();
        let lane = |n: usize| {
            let top = r.top() + n as f32 * tracks::RULER;
            Rect::from_min_size(pos2(r.left(), top), vec2(r.width(), tracks::RULER))
        };
        // The main ruler, or the first of those that show time.
        let shows = [
            (rulers::Units::Bars, self.show.bars),
            (rulers::Units::Minutes, self.show.minutes),
            (rulers::Units::Timecode, self.show.timecode),
            (rulers::Units::Feet, self.show.feet),
            (rulers::Units::Samples, self.show.samples),
        ];
        let main = shows.iter().find(|s| s.1 && s.0 == self.units);
        let main = main.or_else(|| shows.iter().find(|s| s.1)).map(|s| s.0);
        let dynamic = self.dynamic.on;
        let mut strip = None;
        let mut n = 0;
        // Without a selection they stand at the cursor, unless that moves.
        let row = lane(0);
        let flags = self.rolls.flags(&rolled).map(x);
        let flags = [(flags[0], -7.), (flags[1], 7.)].map(|(at, wide): (f32, f32)| {
            let view = left - 0.5..=r.right() + 0.5;
            // At the edge of the view a flag turns inwards.
            let turned = view.contains(&at) && !view.contains(&(at + wide));
            let tip = if turned { at - wide } else { at + wide };
            let place = Rect::from_two_pos(pos2(at, row.top() + 1.), pos2(tip, row.top() + 9.));
            (at, tip, place)
        });
        // Names, colours and marks of one ruler.
        let mut ruler = |name: &str, back: C, ink: C, marks: &[(u64, String)]| {
            let (row, first) = (lane(n), n == 0);
            n += 1;
            p.rect_filled(row, 0., back);
            let label = Rect::from_min_max(row.min, pos2(left, row.bottom()));
            p.rect_filled(label, 0., skin::LIST);
            p.hline(
                row.x_range(),
                row.top() + 0.5,
                Stroke::new(1_f32, skin::RIM),
            );
            p.text(
                label.left_center() + vec2(28., 0.),
                Align2::LEFT_CENTER,
                name,
                FontId::proportional(10.),
                C::from_gray(208),
            );
            let p = p.with_clip_rect(Rect::from_min_max(pos2(left, row.top()), row.max));
            for (n, (at, text)) in marks.iter().enumerate() {
                let song_flag = matches!(name, "Tempo" | "Manual Tempo")
                    && *at == doc.song.as_ref().map_or(0, |s| s.start);
                let at = x(*at);
                p.vline(at, row.y_range(), Stroke::new(1_f32, ink));
                // What began ahead of the view would only show its last digit.
                if at < left - 0.5 {
                    continue;
                }
                let text = p.layout_no_wrap(text.clone(), FontId::proportional(10.), ink);
                let wide = text.size().x;
                // The flags that would stand on it move it aside, if there is room.
                let mut to = at + if song_flag { 13. } else { 3. };
                for flag in flags.iter().map(|f| f.2).filter(|_| first && still) {
                    if flag.left() < to + wide && flag.right() > to {
                        to = flag.right() + 2.;
                    }
                }
                let next = marks.get(n + 1).map_or(row.right(), |m| x(m.0));
                if to == at + 3. || to + wide < next {
                    p.galley(pos2(to, row.center().y - text.size().y / 2.), text, ink);
                }
            }
            row
        };
        let plain = (C::from_gray(45), C::from_gray(208));
        let none = !(self.show.minutes
            || self.show.timecode
            || self.show.feet
            || self.show.samples
            || self.show.tempo
            || self.show.keys
            || self.show.chords
            || self.show.meter
            || self.show.markers);
        if self.show.bars || none {
            let marks = lines
                .iter()
                .map(|(bar, at)| (*at, bars.number(*bar).to_string()))
                .collect::<Vec<_>>();
            ruler("Bars|Beats", plain.0, plain.1, &marks);
            if dynamic && main.is_none_or(|m| m == rulers::Units::Bars) {
                strip = Some(ruler("", plain.0, plain.1, &[]));
            }
        }
        if self.show.minutes {
            let marks = rulers::seconds(view.clone(), sample_rate, most);
            ruler("Min:Secs", plain.0, plain.1, &marks);
            if dynamic && main == Some(rulers::Units::Minutes) {
                strip = Some(ruler("", plain.0, plain.1, &[]));
            }
        }
        if self.show.timecode {
            let marks = rulers::timecodes(view.clone(), &bars, most);
            ruler("Timecode", plain.0, plain.1, &marks);
            if dynamic && main == Some(rulers::Units::Timecode) {
                strip = Some(ruler("", plain.0, plain.1, &[]));
            }
        }
        if self.show.feet {
            let marks = rulers::feet(view.clone(), &bars, most);
            ruler("Feet+Frames", plain.0, plain.1, &marks);
            if dynamic && main == Some(rulers::Units::Feet) {
                strip = Some(ruler("", plain.0, plain.1, &[]));
            }
        }
        if self.show.samples {
            let marks = rulers::seconds(view.clone(), sample_rate, most * 2 / 3);
            let marks = marks
                .into_iter()
                .map(|(at, _)| (at, at.to_string()))
                .collect::<Vec<_>>();
            ruler("Samples", plain.0, plain.1, &marks);
            if dynamic && main == Some(rulers::Units::Samples) {
                strip = Some(ruler("", plain.0, plain.1, &[]));
            }
        }
        if dynamic && strip.is_none() {
            // Only tempo, meter or markers are there.
            strip = Some(ruler("", plain.0, plain.1, &[]));
        }
        if self.show.tempo {
            let marks = self
                .score
                .tempos()
                .into_iter()
                .map(|(at, micros)| (at, format!("♩{:.2}", 60e6 / f64::from(micros))))
                .collect::<Vec<_>>();
            let row = if doc.manual_tempo().is_some() {
                ruler("Manual Tempo", plain.0, plain.1, &marks)
            } else {
                ruler(
                    "Tempo",
                    C::from_rgb(0, 100, 68),
                    C::from_rgb(94, 177, 142),
                    &marks,
                )
            };
            if response.double_clicked() && pointer_at.is_some_and(|at| row.contains(at)) {
                open_tempo = true;
            }
            let origin = doc.song.as_ref().map_or(0, |s| s.start);
            let pole = x(origin);
            let flag = Rect::from_min_size(pos2(pole, row.top() + 1.), vec2(11., 10.));
            let ink = C::from_rgb(245, 193, 85);
            let paint = p.with_clip_rect(Rect::from_min_max(pos2(left, row.top()), row.max));
            if pole >= left && pole <= row.right() {
                paint.vline(pole, row.y_range(), Stroke::new(1_f32, ink));
                paint.add(egui::Shape::convex_polygon(
                    vec![flag.left_top(), flag.right_center(), flag.left_bottom()],
                    ink,
                    Stroke::NONE,
                ));
                let hit = |at: egui::Pos2| at.x >= left && flag.expand(2.).contains(at);
                if response.hover_pos().is_some_and(hit) {
                    response
                        .clone()
                        .on_hover_text("Song Start · Start+Shift-drag to move by whole bars");
                }
                if response.drag_started_by(egui::PointerButton::Primary)
                    && start::exact(
                        start::pressed_with(ui.ctx()),
                        start::START | egui::Modifiers::SHIFT,
                    )
                    && ui.input(|i| i.pointer.press_origin().is_some_and(hit))
                    && !tools::escaped(ui.ctx())
                {
                    song_gesture = true;
                    self.drag = Some(tools::Drag::SongStart);
                }
            }
            if matches!(self.drag, Some(tools::Drag::SongStart)) {
                let up = ui.input(zooming::released);
                if let Some(pos) = up.map(|r| r.0).or(pointer_at) {
                    let to = frame(pos.x.clamp(left, row.right()));
                    paint.vline(x(to), row.y_range(), Stroke::new(2_f32, C::WHITE));
                    if up.is_some() && response.drag_stopped() && !under_way && to != origin {
                        action = Some(
                            edits::Command::SongStart(to, brotools_engine::Along::Nothing, None)
                                .into(),
                        );
                    }
                }
                if up.is_some() || !ui.input(|i| i.pointer.primary_down()) {
                    self.drag = None;
                }
            }
        } else if matches!(self.drag, Some(tools::Drag::SongStart)) {
            self.drag = None;
        }
        if self.show.meter {
            let marks = bars
                .meters
                .iter()
                .map(|m| (bars.start(m), format!("{}/{}", m.beats, m.unit)))
                .collect::<Vec<_>>();
            let back = C::from_rgb(0, 96, 116);
            ruler("Meter", back, C::from_rgb(120, 186, 202), &marks);
        }
        for (enabled, chords, name) in [
            (self.show.keys, false, "Keys"),
            (self.show.chords, true, "Chords"),
        ] {
            if enabled {
                let marks = doc
                    .harmony(chords)
                    .into_iter()
                    .map(|(tick, value)| (bars.frame(tick), value.label()))
                    .collect::<Vec<_>>();
                ruler(
                    name,
                    C::from_rgb(73, 58, 110),
                    C::from_rgb(221, 211, 255),
                    &marks,
                );
            }
        }
        let mut guides = Vec::new();
        let mut scoped = std::collections::BTreeMap::<&str, Vec<f32>>::new();
        if self.show.markers {
            let row = ruler("Markers", C::from_gray(38), plain.1, &[]);
            let p = p.with_clip_rect(Rect::from_min_max(pos2(left, row.top()), row.max));
            let cues = self.score.cues.iter().map(|c| (c.frame, &c.name));
            let cues = cues.map(|(at, name)| (at, name, None));
            let places = doc
                .locations
                .iter()
                .filter(|l| !l.general.timeless && l.general.marker_track.is_none());
            let all = cues.chain(places.map(|l| (l.start, &l.name, Some(l.number))));
            let all = all.collect::<Vec<_>>();
            let mut starts = all.iter().map(|m| m.0).collect::<Vec<_>>();
            starts.sort_unstable();
            if self.show.ruler_lines || self.show.folder_lines {
                let visible = |at: f32| at >= left && at <= r.right();
                if self.show.ruler_lines {
                    guides.extend(
                        self.score
                            .cues
                            .iter()
                            .map(|c| x(c.frame))
                            .filter(|&at| visible(at)),
                    );
                }
                for l in doc
                    .locations
                    .iter()
                    .filter(|l| !l.general.timeless && l.general.marker_track.is_none())
                {
                    let at = x(l.start);
                    if !visible(at) {
                        continue;
                    }
                    if let Some(folder) = l
                        .general
                        .marker_folder
                        .as_deref()
                        .filter(|_| l.end.is_none())
                    {
                        if self.show.folder_lines {
                            scoped.entry(folder).or_default().push(at);
                        }
                    } else if self.show.ruler_lines {
                        guides.push(at);
                    }
                }
                for points in scoped.values_mut().chain([&mut guides]) {
                    points.sort_unstable_by(f32::total_cmp);
                    points.dedup_by_key(|at| at.round() as i32);
                }
            }
            for (at, name, number) in all {
                let mark = Rect::from_min_size(pos2(x(at) - 5., row.top() + 2.), vec2(10., 13.));
                if mark.right() < left || mark.left() > r.right() {
                    continue;
                }
                let yellow = C::from_rgb(232, 196, 60);
                p.add(egui::Shape::convex_polygon(
                    vec![
                        mark.left_top(),
                        mark.right_top(),
                        mark.right_center(),
                        mark.center_bottom(),
                        mark.left_center(),
                    ],
                    yellow,
                    Stroke::NONE,
                ));
                // The name ends where the next marker begins.
                let next = starts.get(starts.partition_point(|&s| s <= at));
                let end = next.map_or(row.right(), |&next| x(next) - 7.);
                let room = Rect::from_min_max(row.min, pos2(end, row.bottom()));
                p.with_clip_rect(room.intersect(p.clip_rect())).text(
                    pos2(mark.right() + 3., row.center().y),
                    Align2::LEFT_CENTER,
                    name,
                    FontId::proportional(10.),
                    plain.1,
                );
                if response.clicked() && pointer_at.is_some_and(|at| mark.contains(at)) {
                    let held = window::click_keys(&response);
                    let location = doc.locations.iter().find(|l| Some(l.number) == number);
                    let plain = location.is_none_or(|l| l.general.is_plain());
                    let press = if held.alt {
                        memory::Press::Delete
                    } else if start::is_held(held)
                        && !held.shift
                        && let Some(range) = goal.as_ref().filter(|r| r.contains(&at))
                        && location.is_some_and(|l| l.end.is_none())
                    {
                        memory::Press::Snap(if held.command { range.end } else { range.start })
                    } else if response.double_clicked() || held.command || start::is_held(held) {
                        memory::Press::Edit
                    } else {
                        memory::Press::Recall
                    };
                    if let Some(number) = number
                        && !(plain && matches!(press, memory::Press::Recall))
                    {
                        on_mark = Some((number, press));
                        continue;
                    }
                    match apart {
                        Some(_) => time_to = Some(at..at),
                        None => {
                            self.editors.picks += 1;
                            action = Some(Action::Place(at));
                        }
                    }
                }
            }
        }
        let row = lane(0);
        for (n, &(pole, tip, flag)) in flags.iter().enumerate().filter(|_| still) {
            let ink = match self.rolls.on[n] {
                true => arm::GREEN,
                false => C::from_gray(130),
            };
            let p = p.with_clip_rect(Rect::from_min_max(pos2(left, row.top()), row.max));
            p.vline(pole, row.y_range(), Stroke::new(1_f32, ink));
            let corners = [
                pos2(pole, flag.top()),
                pos2(tip, flag.center().y),
                pos2(pole, flag.bottom()),
            ];
            let shape = egui::Shape::convex_polygon(corners.to_vec(), ink, Stroke::NONE);
            p.add(shape);
        }
        // The columns are named beside the lowest ruler.
        let base = lane(n.max(1) - 1);
        let mut column = base.left() + head;
        let columns = self
            .show
            .racks()
            .into_iter()
            .map(|(on, name)| (on, name, 75.));
        let columns = columns.chain([
            (
                self.show.midi_properties,
                "REAL-TIME PROPERTIES",
                tracks::PROPERTIES,
            ),
            (self.show.io, "I / O", 85.),
        ]);
        for (on, name, wide) in columns.rev() {
            if on {
                column -= wide;
                p.text(
                    pos2(column + wide / 2., base.center().y),
                    Align2::CENTER_CENTER,
                    name,
                    FontId::proportional(9.),
                    DIM,
                );
            }
        }
        if let Some(range) = self.cycle.active() {
            let from = x(range.start).max(left);
            let to = x(range.end).min(r.right());
            if from < to {
                p.rect_filled(
                    Rect::from_min_max(pos2(from, r.top()), pos2(to, r.bottom())),
                    0.,
                    ACCENT.gamma_multiply(0.13),
                );
                p.hline(from..=to, r.bottom() - 1., Stroke::new(2_f32, ACCENT));
            }
        }
        let band = Rect::from_min_max(pos2(left, r.top()), r.max);
        if let Some(range) = &timeline {
            let (from, to) = (x(range.start).max(left), x(range.end).min(r.right()));
            if from < to {
                let place = Rect::from_x_y_ranges(from..=to, r.y_range());
                p.rect_filled(place, 0., C::from_white_alpha(40));
            }
        }
        p.with_clip_rect(band).vline(
            x(self.cursor),
            r.y_range(),
            Stroke::new(
                1_f32,
                if centered && self.tape.live.is_none() {
                    C::from_rgb(82, 150, 255)
                } else {
                    C::from_rgb(254, 60, 60)
                },
            ),
        );
        // Arrows for the Timeline selection and brackets for the Edit selection.
        let row = lane(0);
        let edit = timed.clone().unwrap_or(insertion..insertion);
        let ends = timeline
            .as_ref()
            .map(|range| [range.start, range.end])
            .or_else(|| apart.as_ref().map(|_| [self.cursor; 2]));
        if let Some(ends) = ends {
            let p = p.with_clip_rect(Rect::from_min_max(pos2(left, row.top()), row.max));
            let edit = match (&self.drag, pointer_at) {
                (Some(tools::Drag::Edit(pull)), Some(at)) => pull.to(pointer_frame(at.x)),
                _ => edit.clone(),
            };
            let ends = if apart.is_none() {
                [edit.start, edit.end]
            } else {
                for (at, side) in [(edit.start, 1.), (edit.end, -1.)] {
                    let at = x(at);
                    let line = Stroke::new(2_f32, C::BLACK);
                    p.vline(at, row.y_range().shrink(3.), line);
                    for y in [row.top() + 4., row.bottom() - 4.] {
                        p.line_segment([pos2(at, y), pos2(at + 4. * side, y)], line);
                    }
                }
                ends
            };
            let ink = match armed {
                true => skin::RED,
                false => C::from_rgb(82, 150, 255),
            };
            for (at, tip, back) in [
                (ends[0], row.bottom() - 1., row.top() + 7.),
                (ends[1], row.top() + 1., row.bottom() - 7.),
            ] {
                let at = x(at);
                let corners = vec![pos2(at, tip), pos2(at - 5., back), pos2(at + 5., back)];
                p.add(egui::Shape::convex_polygon(corners, ink, Stroke::NONE));
            }
        }
        if let Some(strip) = strip {
            let strip = Rect::from_min_max(pos2(left, strip.top()), strip.max);
            let to = self.dynamic.strip(ui, (strip, self.end), x, pointer_frame);
            action = to.map(Action::Seek).or(action);
        }
        // Out of sight, the cursor has a marker at the edge of the main ruler.
        let mut found = false;
        if let Some(side) = sight.away() {
            let row = lane(0);
            let (tip, back) = match side {
                scrolling::Side::Before => (left + 2., left + 11.),
                // Beside the button of the Keyboard Focus.
                scrolling::Side::After => (r.right() - 32., r.right() - 41.),
            };
            let corners = [
                pos2(tip, row.center().y),
                pos2(back, row.top() + 3.),
                pos2(back, row.bottom() - 3.),
            ];
            let blue = C::from_rgb(82, 150, 255);
            p.add(egui::Shape::convex_polygon(
                corners.to_vec(),
                blue,
                Stroke::NONE,
            ));
            let mark = Rect::from_points(&corners).expand(3.);
            found = response.clicked() && pointer_at.is_some_and(|at| mark.contains(at));
        }
        let corner = lane(0);
        let place = pos2(corner.right() - 15., corner.center().y);
        let place = Rect::from_center_size(place, vec2(26., 12.));
        let on = self.board.focus == focus::Focus::Commands;
        if tracks::field(ui, place, "Commands Keyboard Focus", "a–z", on).clicked() {
            self.board.press_focus(focus::Focus::Commands);
        }
        if song_gesture {
            time_to = None;
        } else if found || on_mark.is_some() {
            (action, time_to) = (None, None);
        } else if action.is_none()
            && time_to.is_none()
            && response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
            && pos.x >= left
            && apart.is_some()
        {
            let at = pointer_frame(pos.x);
            time_to = Some(at..at);
        } else if action.is_none()
            && time_to.is_none()
            && response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
            && pos.x >= left
        {
            self.editors.picks += 1;
            // The insertion point stays on its track, or in its lane.
            let at = pointer_frame(pos.x);
            let own = self.span.take().filter(|_| self.selection.is_none());
            self.span = own.and_then(|s| {
                let point = tools::Span::new(*s.tracks().start(), at.min(self.end));
                Some(point.in_lane(Some(s.lane()?)))
            });
            action = Some(Action::Place(at));
        }
        // Dragging along the ruler selects that time on every track.
        let last = doc.tracks.len().saturating_sub(1);
        if !song_gesture
            && let Some(pos) = response
                .interact_pointer_pos()
                .filter(|_| last < doc.tracks.len())
        {
            // An arrow comes before the flag beside it.
            let arrow = |from: egui::Pos2| {
                let near = |at: u64| row.contains(from) && (x(at) - from.x).abs() <= 5.;
                let ends = ends.as_ref()?;
                [1, 0].into_iter().find(|n| near(ends[*n]))
            };
            let bracket = |from: egui::Pos2| {
                // Inside of the bracket, or just beside it.
                let near = |at: u64, side: f32| {
                    let away = (from.x - x(at)) * side;
                    row.contains(from) && (-3. ..=6.).contains(&away)
                };
                let there = apart.is_some() && arrow(from).is_none();
                let hits = [near(edit.start, 1.), near(edit.end, -1.)];
                [1, 0].into_iter().find(|n| there && hits[*n])
            };
            if response.drag_started()
                && let Some(from) = ui.input(|i| i.pointer.press_origin())
                && from.x >= left
                && arrow(from).is_none()
                && bracket(from).is_none()
                // The later one is drawn above the other.
                && let Some(n) = [0., 2.].into_iter().find_map(|more| {
                    let hit = |f: &(f32, f32, Rect)| f.2.expand(more).contains(from);
                    flags.iter().rposition(hit).filter(|_| still)
                })
            {
                self.drag = Some(tools::Drag::Roll(n, self.rolls.amounts));
            } else if response.drag_started()
                && let Some(from) = ui.input(|i| i.pointer.press_origin())
                && from.x >= left
                && let Some(n) = bracket(from)
            {
                let ends = [edit.start, edit.end];
                self.drag = Some(tools::Drag::Edit(match start::pressed_with(ui.ctx()).alt {
                    true => linking::Pull::Both(edit.clone(), frame(from.x)),
                    false => linking::Pull::End(ends[1 - n]),
                }));
            } else if response.drag_started()
                && let Some(ends) = ends
                && let Some(from) = ui.input(|i| i.pointer.press_origin())
                && from.x >= left
                && (apart.is_some() || arrow(from).is_some())
            {
                let held = start::pressed_with(ui.ctx());
                let pull = match arrow(from) {
                    Some(_) if held.alt => linking::Pull::Both(ends[0]..ends[1], frame(from.x)),
                    Some(n) => linking::Pull::End(ends[1 - n]),
                    None => linking::Pull::New(pointer_frame(from.x)),
                };
                self.drag = Some(match &apart {
                    Some(split) => tools::Drag::Time(pull, split.range.clone()),
                    None => tools::Drag::Edit(pull),
                });
            } else if response.drag_started()
                && let Some(from) = ui.input(|i| i.pointer.press_origin())
                && from.x >= left
            {
                self.editors.picks += 1;
                self.selection = None;
                self.span = Some(tools::Span::new(0, pointer_frame(from.x)));
                self.drag = Some(tools::Drag::Select);
            }
            if response.dragged()
                && let (Some(span), Some(tools::Drag::Select)) = (&mut self.span, &self.drag)
            {
                span.extend(last, pointer_frame(pos.x.clamp(left, r.right())));
            }
        }
        let mut zoom_to = None;
        let mut begin_zoom = None;
        let (mut spot, mut spotted, mut refused) = (None, false, None);
        let mut notes_did = Vec::new();
        let pointer = ui.input(|i| i.pointer.latest_pos());
        let marked = match self.span.as_ref().filter(|s| !s.range().is_empty()) {
            Some(span) => {
                let own = span.tracks().filter(|&i| board::seen(doc, i));
                doc.edit_tracks(&own.collect())
            }
            None => Default::default(),
        };
        let folders = board::Folders::new(doc);
        let mut rows = Vec::new();
        let mut drops = Vec::new();
        let mut ghosts = Vec::new();
        let mut under = None;
        let mut asked = None;
        let mut lanes_asked = None;
        let mut lane_touched = None;
        let preview = self.auto_lanes.preview(doc);
        let beside = auto_lanes::Sight {
            doc,
            drawn: preview.as_ref().unwrap_or(doc),
            tool: self.tool,
            records: self.tape.live.is_some(),
            by_points: !self.preferences.whole_clips,
            snap: &snap_with,
            riding: &self.riding,
            cursor: self.cursor,
            left,
            width: width + head,
            x: &x,
            frame: &frame,
            lines: match self.show.grid {
                true => lines.iter().map(|l| x(l.1)).collect(),
                false => Vec::new(),
            },
            divisions: &divisions,
        };
        let paths = paths::Names::of(doc);
        self.hover = pointer
            .filter(|p| p.x >= left && p.x <= r.right() && ui.max_rect().contains(*p))
            .map(|p| frame(p.x));
        let below = (ui.available_height() - BOTTOM).max(20.);
        let floor = ui.painter().clone();
        let vacant = Rect::from_min_size(r.left_bottom(), vec2(width + head, below));
        floor.rect_filled(vacant, 0., C::from_gray(41));
        let mut pane = egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .max_height(below)
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible);
        if let Some(top) = self.universe.jump() {
            pane = pane.vertical_scroll_offset(top);
        }
        // Where the tracks end, in sight or not.
        let mut bottom = r.bottom();
        let pane = pane.show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            for i in (0..doc.tracks.len()).filter(|&i| board::seen(doc, i)) {
                let color = tracks::color(doc, i);
                let silent = doc.is_muted(i) || !doc.is_active(i);
                let high = self.heights.get(&i).copied().unwrap_or(tracks::MEDIUM);
                let (row, _) =
                    ui.allocate_exact_size(vec2(width + head, high), egui::Sense::hover());
                let range = self.span.as_ref().map(tools::Span::range);
                let range = range.filter(|r| !r.is_empty() && marked.contains(&i));
                let (act, ask, on) = self.auto_lanes.show(ui, i, &beside, range);
                lane_touched = ask.map(|ask| (i, ask)).or(lane_touched.take());
                lanes_asked = act.map(|act| (i, act)).or(lanes_asked);
                if on {
                    under = Some(i);
                }
                if self.reveal == Some(i) {
                    self.reveal = None;
                    // One that fills the window shows nothing of the others.
                    let top = std::mem::take(&mut self.zooming.toggle.top);
                    let full = top || high >= self.zooming.deep - 1.;
                    ui.scroll_to_rect(row, full.then_some(egui::Align::Min));
                }
                // The lanes of a track belong to it, also when only they are in sight.
                let mut whole = row;
                whole.max.y += self.auto_lanes.high(i);
                bottom = whole.max.y;
                if ui.is_rect_visible(whole) {
                    drops.push((i, whole));
                }
                if !ui.is_rect_visible(row) {
                    continue;
                }
                rows.push((i, row));
                let lane = Rect::from_min_max(pos2(left, row.top()), row.max);
                let p = ui.painter_at(lane);
                p.rect_filled(lane, 0., C::from_gray(24));
                if self.show.grid {
                    for (_, at) in &lines {
                        let line = Stroke::new(1_f32, C::from_gray(48));
                        p.vline(x(*at), lane.y_range(), line);
                    }
                }
                for &tx in &divisions {
                    p.vline(tx, lane.y_range(), Stroke::new(1_f32, C::from_gray(40)));
                }
                p.hline(
                    lane.x_range(),
                    lane.bottom() - 0.5,
                    Stroke::new(1_f32, C::from_gray(70)),
                );
                let header = Rect::from_min_max(row.min, pos2(left, row.bottom()));
                let look = tracks::Look {
                    show: &self.show,
                    solo: self.solo.has(i),
                    momentary: self.solo.momentary,
                    safe: self.solo.safe(i, &doc.tracks[i]),
                    arm: arm::Lamp {
                        picked,
                        follows: follows == Some(i),
                        ..self.arm.displayed(
                            doc,
                            i,
                            self.io.width(true),
                            &self.tape,
                            self.preferences.usual.direct_style,
                        )
                    },
                    picked: picks.contains(&i),
                    doc,
                    track: i,
                    folders: &folders,
                    color,
                    rack: sends::views::Rack {
                        track: i,
                        paths: &paths,
                        sends: &self.sends,
                        levels: self.meters.sends.get(i).map_or(&[], |s| s),
                        metered: !self.preferences.bare_sends,
                    },
                    level: self
                        .meters
                        .strips
                        .get(i)
                        .map_or([0.; 2], |m| m.level[usize::from(!self.meters.ahead)]),
                    loops: self.cycle.enabled,
                    view: self.auto_lanes.view(i),
                    warps: self.warps.shows(doc, i),
                    analysis: self.warps.analysing(doc, i),
                };
                let ask = ui
                    .push_id(("track", i), |ui| {
                        tracks::header(ui, header, &self.riding.shown(doc, i, self.cursor), &look)
                    })
                    .inner;
                let act = ui.push_id(("lanes", i), |ui| {
                    self.auto_lanes.button(ui, header, doc, i)
                });
                lanes_asked = act.inner.map(|act| (i, act)).or(lanes_asked);
                // The lower edge of the header changes the height.
                let edge = Rect::from_min_max(
                    pos2(row.left(), row.bottom() - 3.),
                    pos2(left, row.bottom()),
                );
                let grip = ui.interact(edge, ui.id().with(("edge", i)), egui::Sense::drag());
                if grip.hovered() || grip.dragged() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
                }
                if grip.dragged()
                    && let Some(at) = grip.interact_pointer_pos()
                {
                    let want = at.y - row.top();
                    let near = tracks::HEIGHTS
                        .iter()
                        .min_by(|a, b| (a.1 - want).abs().total_cmp(&(b.1 - want).abs()));
                    if let Some((_, size)) = near {
                        self.heights.insert(i, *size);
                    }
                }
                if let Some(ask) = ask {
                    asked = Some((i, ask));
                }
                if pointer.is_some_and(|p| row.y_range().contains(p.y)) {
                    under = Some(i);
                }
                // The curve that the track shows has the mouse.
                let covered = self.auto_lanes.view(i).is_some();
                let sense = match covered {
                    true => egui::Sense::hover(),
                    false => egui::Sense::click_and_drag(),
                };
                let touch = ui.interact(lane, ui.id().with(("lane", i)), sense);
                let track = &doc.tracks[i];
                let mut noted = covered;
                if track.midi.is_some() {
                    let quiet = silent || self.solo.hides(i, track);
                    let strip = midi_track::Strip {
                        zoom: self.zooming.notes,
                        doc,
                        score: &self.score,
                        bars: &bars,
                        track: i,
                        lane,
                        covered: covered || track.shows_note_clips(),
                        clips: track.shows_note_clips(),
                        color: if quiet { C::from_gray(119) } else { color },
                        tool: self.tool,
                        shape: self.editors.shape,
                        entry: self.editors.entry,
                        mode: self.mode,
                        grid: chosen,
                        x: &x,
                        frame: &frame,
                    };
                    let editors = &mut self.editors;
                    let (hand, on) = (&mut editors.edit, &mut self.paste_target);
                    noted |= strip.show(ui, &touch, hand, &mut notes_did, on);
                }
                if track.props.folder.is_some() {
                    board::overview(&p, doc, i, lane, x);
                }
                let place = |clip: &brotools_engine::Clip| {
                    let x1 = x(clip.start);
                    let x2 = x(clip.start + clip.frames).max(x1 + 1.);
                    Rect::from_min_max(pos2(x1, row.top() + 1.), pos2(x2, row.bottom() - 1.))
                };
                // The clip drawn last lies on top.
                let frozen = track.frozen.is_some();
                let shown = track.sounding();
                let order = clip_view::order(shown);
                let find = |at: egui::Pos2| {
                    // What plays is not what could be edited.
                    if frozen || track.midi.is_some() && !track.shows_note_clips() {
                        return None;
                    }
                    let clips = order.iter().rev().map(|&j| (j, place(&track.clips[j])));
                    let mut clips = clips.filter(|(_, r)| r.contains(at));
                    clips.next().or_else(|| {
                        // A clip group holds its gaps too.
                        let j = edits::top(&track.clips, frame(at.x))?;
                        let span = track.clips[j].span();
                        let part = x(span.start)..=x(span.end);
                        Some((j, Rect::from_x_y_ranges(part, row.y_range())))
                    })
                };
                if let Some(detective) = &mut self.editing.detective
                    && self.drag.is_none()
                    && !covered
                {
                    let tool = self.tool;
                    let hand = detective::Hand {
                        touch: &touch,
                        grabs: &|at| {
                            let zone = tools::zone(tool, find(at).map(|h| h.1), at);
                            tool == tools::Tool::Grab || zone == tools::Zone::Grab
                        },
                        x: &x,
                        frame: &frame,
                        rate: sample_rate,
                    };
                    match detective.touch(i, &hand) {
                        detective::Handled::No => {}
                        detective::Handled::Yes => noted = true,
                        detective::Handled::Ask(at) => (noted, identify) = (true, Some(at)),
                    }
                }
                if self.drag.is_none() && !noted {
                    let tool = self.tool;
                    let pencil = tool == tools::Tool::Pencil
                        && (self.warps.analysing(doc, i)
                            || start::exact(start::pressed_with(ui.ctx()), start::START));
                    let hand = detective::Hand {
                        touch: &touch,
                        grabs: &|at| {
                            let zone = tools::zone(tool, find(at).map(|h| h.1), at);
                            pencil || tool == tools::Tool::Grab || zone == tools::Zone::Grab
                        },
                        x: &x,
                        frame: &frame,
                        rate: sample_rate,
                    };
                    let clip = |at| find(at).map(|h| h.0);
                    let (meant, edit) = self.warps.touch(doc, i, clip, &hand, pencil);
                    noted |= meant;
                    warped = edit.or(warped);
                }
                if let Some(at) = touch.hover_pos().filter(|_| !noted)
                    && self.drag.is_none()
                {
                    let hit = find(at);
                    let zone = tools::zone(self.tool, hit.map(|h| h.1), at);
                    ui.ctx().set_cursor_icon(zone.cursor());
                }
                let pressed = ui.input(|i| i.pointer.press_origin());
                if touch.drag_started()
                    && !noted
                    && let Some(from) = pressed
                {
                    let hit = find(from);
                    // The Selector is the Scrubber while the Start key is held.
                    let start = touch.drag_started_by(egui::PointerButton::Primary)
                        && start::is_held(start::pressed_with(ui.ctx()));
                    let zone = match self.tool {
                        tools::Tool::Trim
                            if self.warps.scrub_trim
                                && touch.drag_started_by(egui::PointerButton::Primary) =>
                        {
                            trim_from = Some(start::pressed_with(ui.ctx()).alt);
                            tools::Zone::Scrub
                        }
                        tools::Tool::Select if start => tools::Zone::Scrub,
                        tool => tools::zone(tool, hit.map(|h| h.1), from),
                    };
                    if zone == tools::Zone::Zoom
                        && start
                        && start::exact(start::pressed_with(ui.ctx()), start::START)
                    {
                        begin_zoom = Some((i, from, frame(from.x)));
                    }
                    let keeps = [tools::Zone::Zoom, tools::Zone::Scrub, tools::Zone::Nothing];
                    if !keeps.contains(&zone) {
                        self.paste_target = Some(i);
                        self.board.pick(i);
                        self.editors.edit.let_go();
                        // One of several that are selected takes the others along.
                        let many = several.as_ref().filter(|_| zone == tools::Zone::Grab);
                        let many = many.filter(|own| hit.is_some_and(|h| own.contains(&(i, h.0))));
                        let mut dragged = carry::Dragged::new(many.cloned());
                        dragged.insertion = goal.as_ref().map_or(insertion, |r| r.start);
                        if zone == tools::Zone::Grab
                            && self.tool == tools::Tool::Grab
                            && self.separation
                        {
                            dragged.cut = self.span.clone().filter(|s| {
                                s.lane().is_none()
                                    && s.tracks().contains(&i)
                                    && s.range().contains(&pointer_frame(from.x))
                            });
                        }
                        self.editing.dragged = dragged;
                        if many.is_none() {
                            self.selection = hit.map(|h| (i, h.0));
                            self.span = None;
                        }
                    }
                    self.drag = match (zone, hit) {
                        (tools::Zone::Zoom | tools::Zone::Nothing, _) => None,
                        (tools::Zone::Scrub, _) => {
                            scrub_from = Some((i, from));
                            None
                        }
                        // The other buttons move nothing.
                        (tools::Zone::Grab, Some(_))
                            if !touch.drag_started_by(egui::PointerButton::Primary) =>
                        {
                            None
                        }
                        (tools::Zone::Grab, Some((j, _))) => Some(tools::Drag::Move {
                            track: i,
                            clip: j,
                            from: self
                                .editing
                                .dragged
                                .cut
                                .as_ref()
                                .map_or(track.clips[j].start, |s| s.range().start),
                            hold: drawing.start + f64::from(from.x - left) / scale,
                        }),
                        (tools::Zone::Select, _) | (_, None) => {
                            self.selection = None;
                            self.span = Some(tools::Span::new(i, pointer_frame(from.x)));
                            Some(tools::Drag::Select)
                        }
                        (zone, Some((j, _))) => Some(tools::Drag::Edge {
                            track: i,
                            clip: j,
                            zone,
                        }),
                    };
                } else if touch.clicked()
                    && !noted
                    && let Some(at) = touch.interact_pointer_pos()
                {
                    let hit = find(at);
                    let zone = tools::zone(self.tool, hit.map(|h| h.1), at);
                    if zone == tools::Zone::Zoom {
                        // Looking closer selects nothing.
                        let alt = zooming::clicked_with(ui.ctx()).alt;
                        zoom_to = Some((frame(at.x), if alt { 0.5 } else { 2. }));
                    } else if zone == tools::Zone::Nothing {
                        // Nothing to draw on, and nothing to choose.
                    } else if zone == tools::Zone::Select && zooming::clicked_with(ui.ctx()).alt {
                        self.rolls.point(&rolled, pointer_frame(at.x));
                    } else if let (tools::Zone::Grab, Some((j, _))) = (zone, hit)
                        && start::is_held(zooming::clicked_with(ui.ctx()))
                    {
                        let held = zooming::clicked_with(ui.ctx());
                        let goal = goal.clone().unwrap_or(insertion..insertion);
                        let to = match (held.command, held.shift) {
                            (true, _) => brotools_engine::Snap::End(goal.end),
                            (_, true) => brotools_engine::Snap::Sync(goal.start),
                            _ => brotools_engine::Snap::Start(goal.start),
                        };
                        self.paste_target = Some(i);
                        self.board.pick(i);
                        self.editors.edit.let_go();
                        (self.span, self.selection) = (None, Some((i, j)));
                        action = Some(edits::Command::Snap(to).into());
                    } else {
                        self.paste_target = Some(i);
                        self.board.pick(i);
                        self.editors.edit.let_go();
                        self.span = None;
                        self.selection = hit.map(|h| (i, h.0));
                        action = Some(Action::Place(pointer_frame(at.x)));
                        if self.mode == tools::Mode::Spot && zone == tools::Zone::Grab {
                            spot = self.selection;
                        }
                    }
                }
                let chooses = !matches!(
                    self.tool,
                    tools::Tool::Zoom | tools::Tool::Pencil | tools::Tool::Scrub
                );
                if touch.double_clicked() && !noted && chooses {
                    spot = touch
                        .interact_pointer_pos()
                        .and_then(find)
                        .map(|h| (i, h.0));
                }
                let pairs = match self.waves.overlapped || self.clip_show.shadows {
                    true => waves::overlaps(shown, &order, drawing.frames(lane)),
                    false => Vec::new(),
                };
                let crossings = match self.waves.overlapped {
                    true => waves::crossings(shown, &pairs),
                    false => Default::default(),
                };
                let shadows = match self.clip_show.shadows {
                    true => waves::covers(shown, &pairs),
                    false => Default::default(),
                };
                let look = clip_view::Look {
                    show: self.clip_show,
                    sight: &drawing,
                    lane,
                    time: &|at| rulers::show(self.units, at, &bars),
                };
                for &j in &order {
                    let clip = &shown[j];
                    let color = tracks::clip_color(doc, i, j);
                    let selected = !frozen && chosen_clips.contains(&(i, j));
                    let whole = place(clip);
                    let rect = whole.intersect(lane);
                    if !rect.is_positive() {
                        continue;
                    }
                    let muted = clip.muted || silent || self.solo.hides(i, track);
                    let ink = match (muted, selected) {
                        (true, _) => C::from_gray(119),
                        (_, true) => color,
                        _ => color.gamma_multiply_u8(70).blend(C::from_black_alpha(150)),
                    };
                    let ink = ink.to_opaque();
                    let face = match (muted, selected) {
                        (true, _) => C::from_gray(62),
                        (_, true) => C::from_gray(16),
                        _ => color,
                    };
                    // Over notes the waveform stands on its own.
                    let bare = track.midi.is_some() && !track.shows_note_clips();
                    let ink = match bare {
                        true => C::from_white_alpha(110),
                        false => ink,
                    };
                    if !bare {
                        p.rect_filled(rect, 1., face);
                    }
                    let cp = p.with_clip_rect(rect.shrink(1.));
                    let wave = |j: usize, ink| waves::Wave {
                        clip: &shown[j],
                        sides: &self.peaks[i][j],
                        ink,
                        tall: self.zooming.waveform(i),
                    };
                    let own = wave(j, ink);
                    own.paint(&cp, rect, self.waves, &drawing);
                    for &k in crossings.get(&j).into_iter().flatten() {
                        // What lies under this clip shows where they cross.
                        let both = place(&shown[k]).intersect(rect);
                        if both.is_positive() {
                            let p = cp.with_clip_rect(both);
                            wave(k, ink.gamma_multiply(0.6)).paint(&p, both, self.waves, &drawing);
                        }
                    }
                    if clip.holds_notes() {
                        if track.shows_note_clips() {
                            clip_view::sketch(&cp, clip, whole, ink);
                        }
                    } else if own.sides.is_empty() {
                        let place = rect.shrink2(vec2(4., 0.));
                        tracks::fitted(ui, place, 10., ink, "Offline");
                    }
                    look.paint(&cp, clip, rect, (ink, face), own.sides.len());
                    // Clips above this one cover the rest of the shadow.
                    if let Some(above) = shadows.get(&j) {
                        clip_view::shadows(&cp, above.iter().map(|&k| place(&shown[k])), rect);
                    }
                    let edge = if selected { C::WHITE } else { C::BLACK };
                    p.rect_stroke(rect, 1., Stroke::new(1_f32, edge), egui::StrokeKind::Inside);
                }
                // Draw both sides above overlapping waveforms, including
                // source-anchored ramps inherited by a later split.
                for clip in shown {
                    if let Some(fades) = clip.fades {
                        let end = clip.offset + clip.frames;
                        let mut previous = None;
                        for span in [
                            fades.first..fades.first + fades.fade_in,
                            fades.end - fades.fade_out..fades.end,
                        ] {
                            let first = span.start.max(clip.offset).max(previous.unwrap_or(0));
                            let stop = span.end.min(end);
                            if stop <= first {
                                continue;
                            }
                            previous = Some(stop);
                            let at = |src: u64| x(clip.start + (src - clip.offset));
                            if at(stop) < lane.left() || at(first) > lane.right() {
                                continue;
                            }
                            let left = at(first).max(lane.left());
                            let right = at(stop - 1).min(lane.right());
                            if right < left {
                                continue;
                            }
                            let steps = ((right - left).ceil() as usize).clamp(1, 96);
                            let point = |step: usize| {
                                let px = left + (right - left) * (step as f32 / steps as f32);
                                let pos = clip.offset
                                    + frame(px).saturating_sub(clip.start).min(clip.frames - 1);
                                let level = fades.level(pos.clamp(first, stop - 1));
                                pos2(px, row.bottom() - 2. - level * (row.height() - 4.))
                            };
                            let mut from = point(0);
                            for n in 1..=steps {
                                let to = point(n);
                                p.line_segment([from, to], Stroke::new(1_f32, C::WHITE));
                                from = to;
                            }
                        }
                    }
                }
                self.warps.show_events(&p, doc, i, lane, x);
                // Names and gain stand above the fades. From the top layer down, each clip
                // shows them where nothing covers it yet.
                let (mut covered, mut free) = (Vec::new(), Vec::new());
                let mut icons = Vec::new();
                // A running take lies above them all.
                let live = self.tape.live.as_ref();
                let taken = live.map_or(vec![], |live| live.covers(i, x));
                for &part in &taken {
                    clip_view::cover(&mut covered, part, |_| {});
                }
                for &j in order.iter().rev() {
                    let whole = place(&shown[j]).intersect(lane);
                    if !whole.is_positive() {
                        continue;
                    }
                    free.clear();
                    let sides = self.peaks[i][j].len();
                    let has_labels = look.has_labels(whole, sides);
                    clip_view::cover(&mut covered, whole.x_range(), |part| {
                        if has_labels {
                            // The takes are in order.
                            let n = taken.partition_point(|t| t.max < part.min - 0.5);
                            let after = taken.get(n).is_some_and(|t| t.max < part.min + 0.5);
                            free.push((part, after));
                        }
                    });
                    let seen = look.labels(&p, &shown[j], whole, sides, &free);
                    icons.extend(seen.into_iter().map(|icon| (j, icon)));
                }
                clip_view::groups(&p, shown, self.clip_show.name, lane, x);
                if touch.secondary_clicked() {
                    let at = touch.interact_pointer_pos().unwrap_or_default();
                    let hit = icons.iter().find(|(_, icon)| !frozen && icon.contains(at));
                    self.editing.gain_icon = hit.map(|(j, _)| (i, *j)).or_else(|| {
                        if frozen || track.midi.is_some() || self.auto_lanes.view(i).is_some() {
                            return None;
                        }
                        let mut top = order.iter().rev().copied();
                        let j = top.find(|&j| place(&shown[j]).contains(at))?;
                        Some((i, j))
                    });
                }
                let asks = self.editing.gain_icon.filter(|icon| icon.0 == i);
                if let Some((clip, on)) = asks.and_then(|a| Some((track.clips.get(a.1)?, a))) {
                    egui::Popup::context_menu(&touch).show(|ui| {
                        let line = self.clip_show.gain_line;
                        gain_asked = gain_commands::menu(ui, clip, line).map(|what| (on, what));
                        if !clip.holds_notes() && ui.button(board::COPY_MIDI).clicked() {
                            ui.close();
                            midi_from = Some(on);
                        }
                    });
                }
                if self.auto_lanes.view(i).is_some() {
                    let range = self.span.as_ref().map(tools::Span::range);
                    let range = range.filter(|r| !r.is_empty() && marked.contains(&i));
                    let ask = self
                        .auto_lanes
                        .show_view(ui, i, lane, &beside, range.as_ref());
                    lane_touched = ask.map(|ask| (i, ask)).or(lane_touched.take());
                }
                if let Some(strip) = &self.editing.strip {
                    strip.show(&p, i, lane, x);
                }
                self.warps.show(&p, doc, i, lane, x);
                if let Some(detective) = &self.editing.detective {
                    detective.show(&p, i, lane, x, &bars);
                }
                let at = pointer.map_or(left, |p| p.x);
                match self.drag {
                    Some(tools::Drag::Edge {
                        track: t,
                        clip: j,
                        zone,
                    }) if t == i => {
                        let mut to = pointer_frame(at.max(left));
                        // With Start no further than the next clip.
                        let trims = matches!(zone, tools::Zone::TrimStart | tools::Zone::TrimEnd);
                        if trims && start::is_held(zooming::clicked_with(ui.ctx())) {
                            to = edits::up_to_next(doc, (i, j), zone, to);
                        }
                        let files = (&self.pool, self.path.as_path());
                        // A drop tells what stands in the way.
                        let made = match stretches {
                            true => Ok(elastic::stretched(&track.clips[j], (i, j), zone, to)),
                            false => edits::edges(doc, files, (i, j), zone, to),
                        };
                        let usual = self.preferences.usual;
                        let made = made.unwrap_or_default().into_iter();
                        ghosts.extend(made.map(|((t, c), mut clip)| {
                            usual.shape(&doc.tracks[t].clips[c], &mut clip);
                            (t, clip)
                        }));
                        if touch.drag_stopped() {
                            action = Some(Action::Edge(i, j, zone, to));
                        }
                        if touch.drag_stopped() {
                            self.drag = None;
                        }
                    }
                    _ => {}
                }
                if let Some(live) = &self.tape.live {
                    live.draw(&p, i, lane, x);
                }
                if let Some(span) = &self.span
                    && marked.contains(&i)
                    && !span.range().is_empty()
                {
                    let range = span.range();
                    let (from, to) = (x(range.start), x(range.end));
                    p.rect_filled(
                        Rect::from_x_y_ranges(from..=to, lane.y_range()),
                        0.,
                        C::from_rgba_unmultiplied(238, 242, 246, 56),
                    );
                }
                p.vline(x(insertion), row.y_range(), Stroke::new(1_f32, C::WHITE));
                if centered {
                    let color = if self.tape.live.is_some() {
                        C::from_rgb(254, 60, 60)
                    } else {
                        C::from_rgb(82, 150, 255)
                    };
                    p.vline(x(self.cursor), row.y_range(), Stroke::new(1_f32, color));
                } else if apart.is_some() && under_way {
                    let ink = Stroke::new(1_f32, C::from_rgb(254, 60, 60));
                    p.vline(x(self.cursor), row.y_range(), ink);
                }
            }
            // The tracks in view, without their names.
            let p = ui.painter_at(ui.clip_rect().with_min_x(left));
            if let Some(tools::Drag::Move {
                track,
                clip,
                from,
                hold,
            }) = self.drag
                && let Some(held) = doc.tracks.get(track).and_then(|t| t.clips.get(clip))
            {
                let released = ui.input(zooming::released);
                // Only its own button ends it, and not where the window lost it.
                let lost = ui.input(|i| {
                    let left = egui::Event::WindowFocused(false);
                    released.is_none() && !i.pointer.primary_down() || i.events.contains(&left)
                });
                let at = released.map(|r| r.0).or(pointer);
                if lost {
                    self.drag = None;
                    self.editing.dragged = Default::default();
                } else if let Some(at) = at {
                    let keys = zooming::clicked_with(ui.ctx());
                    let moved = start + f64::from(at.x - left) / scale - hold;
                    let moved = moved.round() as i64;
                    // The sync point meets the grid in place of the start.
                    let lead = if self.editing.dragged.cut.is_some() {
                        0
                    } else {
                        clip_view::lead(held)
                    };
                    let to = from.saturating_add_signed(lead.saturating_add(moved));
                    let to = if gridded && self.relative_grid && !keys.shift {
                        let anchor = snap_with(from.saturating_add_signed(lead), keys);
                        let landed = snap_with(anchor.saturating_add_signed(moved), keys);
                        from.saturating_add_signed(landed as i64 - anchor as i64)
                    } else {
                        snap_with(to, keys).saturating_add_signed(-lead)
                    };
                    // With Start it keeps its time.
                    let still = start::is_held(keys);

                    let below = at.y > bottom && vacant.contains(at) && at.x >= left;
                    let onto = if below {
                        doc.tracks.len()
                    } else {
                        carry::row_at(&drops, at.y).unwrap_or(track)
                    };
                    let to = match (still, onto == track) {
                        (true, true) => self.editing.dragged.insertion,
                        (true, false) => from,
                        _ => to,
                    };
                    let still = still && onto != track;
                    let goal = carry::Goal {
                        one: (track, clip),
                        onto,
                        by: to as i64 - from as i64,
                        copy: keys.alt,
                        still,
                        shuffle: self.mode == tools::Mode::Shuffle,
                        follow: !self.editing.apart,
                    };
                    let dragged = &mut self.editing.dragged;
                    let plan = dragged.plan(doc, &self.path, goal);
                    match &plan {
                        Ok(made) => {
                            let first = made.iter().map(|m| m.1.start).min();
                            for (_, row) in
                                rows.iter().filter(|row| made.iter().any(|m| m.0 == row.0))
                            {
                                let at = x(first.unwrap_or(to));
                                p.vline(at, row.y_range(), Stroke::new(2_f32, C::WHITE));
                            }
                            if below {
                                for (t, _) in made {
                                    if !rows.iter().any(|r| r.0 == *t) {
                                        let top = bottom + (*t - doc.tracks.len()) as f32 * 32.;
                                        rows.push((
                                            *t,
                                            Rect::from_x_y_ranges(
                                                left..=r.right(),
                                                top..=top + 32.,
                                            ),
                                        ));
                                    }
                                }
                            }
                            ghosts.extend(made.iter().cloned());
                            if (goal.onto, goal.copy) != (track, false) {
                                ui.ctx().set_cursor_icon(match goal.copy {
                                    true => egui::CursorIcon::Copy,
                                    false => egui::CursorIcon::Grabbing,
                                });
                            }
                        }
                        // The status line says why once it is let go.
                        Err(_) => {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::NotAllowed);
                            if let Some((_, row)) = rows.iter().find(|row| row.0 == onto) {
                                let end = to.saturating_add(held.frames);
                                let on = Rect::from_x_y_ranges(x(to)..=x(end), row.y_range());
                                let edge = Stroke::new(2_f32, C::from_rgb(220, 70, 60));
                                p.rect_stroke(on, 0., edge, egui::StrokeKind::Inside);
                            }
                        }
                    }
                    if released.is_some() {
                        self.drag = None;
                        match dragged.drop(doc, &self.path, goal, to) {
                            Ok(done) => action = Some(done),
                            Err(e) => refused = Some(e),
                        }
                        spotted = self.mode == tools::Mode::Spot;
                    } else {
                        // At an edge the view goes along.
                        let view = ui.clip_rect();
                        let pull =
                            |at: f32, from: f32, to: f32| (at - to).max(0.) + (at - from).min(0.);
                        let down = pull(at.y, view.top() + 12., view.bottom() - 12.);
                        if down != 0. {
                            ui.scroll_with_delta(vec2(0., -down.clamp(-16., 16.)));
                        }
                        let side = pull(at.x, left, r.right());
                        if side != 0. && hidden > 0. {
                            let by = f64::from(side.clamp(-24., 24.)) / scale / hidden;
                            self.scroll = (self.scroll + by).clamp(0., 1.);
                        }
                        if down != 0. || side != 0. {
                            ui.ctx().request_repaint();
                        }
                    }
                }
            }
            for (t, clip) in &ghosts {
                if let Some((_, row)) = rows.iter().find(|row| row.0 == *t) {
                    let whole = Rect::from_x_y_ranges(
                        x(clip.start)..=x(clip.start.saturating_add(clip.frames)),
                        row.y_range(),
                    );
                    // Its full height, also where a part of the track is out of sight.
                    let seen = p.clip_rect().x_range();
                    let rect = whole.shrink2(vec2(0., 1.));
                    let rect = rect.intersect(Rect::from_x_y_ranges(seen, rect.y_range()));
                    if self.clip_show.transparent && rect.is_positive() {
                        let sides = self.pool.sounds(&self.path, doc.sample_rate, clip);
                        p.rect_filled(rect, 1., C::from_white_alpha(28));
                        let wave = waves::Wave {
                            clip,
                            sides: &sides.unwrap_or_default(),
                            ink: C::from_white_alpha(150),
                            tall: self.zooming.waveform(*t),
                        };
                        wave.paint(&p, rect, self.waves, &drawing);
                    }
                    ghost(&p, *row, clip, x);
                }
            }
        });
        if self.show.markers
            && !guides.is_empty()
            && let (Some((_, first)), Some((_, last))) = (drops.first(), drops.last())
        {
            let area = Rect::from_min_max(pos2(left, first.top()), pos2(r.right(), last.bottom()))
                .intersect(pane.inner_rect);
            if area.is_positive() {
                let painter = floor.with_clip_rect(area);
                let line = Stroke::new(1_f32, C::from_rgba_unmultiplied(232, 196, 60, 155));
                for at in guides {
                    painter.vline(at, area.y_range(), line);
                }
            }
        }
        if self.show.markers {
            let mut local = std::collections::BTreeMap::<&str, Vec<_>>::new();
            for marker in &doc.locations {
                if let Some(name) = marker.general.marker_track.as_deref()
                    && !marker.general.timeless
                {
                    let at = x(marker.start);
                    if (left..=r.right()).contains(&at) {
                        local.entry(name).or_default().push((at, marker));
                    }
                }
            }
            for &(i, row) in &drops {
                let Some(points) = local.get(doc.tracks[i].name.as_str()) else {
                    continue;
                };
                let p = floor.with_clip_rect(pane.inner_rect.intersect(row));
                let ink = C::from_rgb(232, 196, 60);
                for &(at, marker) in points {
                    p.vline(at, row.y_range(), Stroke::new(1_f32, ink));
                    p.text(
                        pos2(at + 3., row.top() + 1.),
                        egui::Align2::LEFT_TOP,
                        &marker.name,
                        egui::FontId::proportional(11.),
                        ink,
                    );
                }
            }
        }
        if !scoped.is_empty() {
            let parents = doc
                .tracks
                .iter()
                .filter_map(|t| t.props.folder.map(|f| (f.id, t)))
                .collect::<std::collections::BTreeMap<_, _>>();
            let painter = floor.with_clip_rect(pane.inner_rect);
            let line = Stroke::new(1_f32, C::from_rgba_unmultiplied(232, 196, 60, 155));
            for &(i, row) in &drops {
                let track = &doc.tracks[i];
                let chain = std::iter::successors(Some(track), |t| {
                    t.props.within.and_then(|id| parents.get(&id).copied())
                });
                for t in chain
                    .take(parents.len() + 1)
                    .filter(|t| t.props.folder.is_some())
                {
                    if let Some(points) = scoped.get(t.name.as_str()) {
                        for &at in points {
                            painter.vline(at, row.y_range(), line);
                        }
                    }
                }
            }
        }
        let all = self.end.max(1) as f64;
        let part = start / all..(start + visible) / all;
        self.zooming.deep = pane.inner_rect.height();
        self.universe
            .seen(pane.state.offset.y, pane.inner_rect.height(), part);
        if let Some(tools::Drag::Roll(n, _)) = self.drag {
            if let Some(at) = pointer {
                let to = pointer_frame(at.x.clamp(left, r.right()));
                let both = ui.input(|i| i.modifiers.alt);
                self.rolls.drag(n, &rolled, to, both);
            }
            if !ui.input(|i| i.pointer.primary_down()) {
                self.drag = None;
            }
        }
        let mut edit_to = None;
        if let Some(tools::Drag::Edit(pull)) = &self.drag
            && !ui.input(|i| i.pointer.primary_down())
        {
            edit_to = pointer.map(|at| pull.to(pointer_frame(at.x.clamp(left, r.right()))));
            self.drag = None;
        }
        if let Some(tools::Drag::Time(pull, _)) = &self.drag {
            if let (Some(at), Some(split)) = (pointer, &mut self.split) {
                split.range = pull.to(pointer_frame(at.x.clamp(left, r.right())));
            }
            if !ui.input(|i| i.pointer.primary_down()) {
                self.drag = None;
                time_to = self.split.as_ref().map(|s| s.range.clone());
            }
        }
        if matches!(self.drag, Some(tools::Drag::Select)) {
            let at = pointer.map_or(left, |p| p.x.clamp(left, r.right()));
            let over_ruler = pointer.is_some_and(|p| r.y_range().contains(p.y));
            if let (Some(span), Some(track), false) = (&mut self.span, under, over_ruler) {
                span.extend(track, pointer_frame(at));
            }
            if !ui.input(|i| i.pointer.primary_down()) {
                self.drag = None;
                if let Some(range) = self.span.as_ref().map(tools::Span::range) {
                    action = Some(Action::Place(range.start));
                }
            }
        }
        let names = Rect::from_min_max(r.left_bottom(), pos2(left, r.bottom() + below));
        // It is let go where the button came up, wherever the mouse is by now. The
        // lanes below a track take no clips.
        let let_go = ui.input(|i| zooming::released(i).map(|r| r.0));
        if let Some(at) = let_go.or(pointer).filter(|_| !self.held_clips.is_empty()) {
            let to = pointer_frame(at.x);
            let lanes = Rect::from_min_max(pos2(left, r.bottom()), pos2(r.right(), names.bottom()));
            self.drop_clip(ui, lanes, (&rows, bottom), at, (x(to), to, scale));
        }
        if movies > 0. {
            let row = Rect::from_min_max(pos2(r.left(), r.bottom() - movies), r.max);
            let grid = gridded.then_some(chosen).filter(|_| !now.shift);
            let act = self.video_lane(ui, (row, left), x, frame, grid);
            action = act.or(action);
            let at = x(self.cursor);
            if (left..=r.right()).contains(&at) {
                let ink = Stroke::new(1_f32, C::from_rgb(254, 60, 60));
                floor.vline(at, row.y_range(), ink);
            }
        }
        if let Some((i, from)) = scrub_from {
            let at = frame(from.x).min(self.end);
            let span = self.span.as_ref().filter(|_| trim_from.is_none());
            let own = scrub::under(&rows, i, from, span, Some(at));
            let result = match trim_from {
                Some(flip) => self.begin_scrub_trim(own, from.x, at, flip, 1. / scale),
                None => self.begin_scrub(own, from.x, at),
            };
            match result {
                Ok(()) => self.drag = Some(tools::Drag::Scrub),
                Err(e) => self.status = format!("Error · {e}"),
            }
        }
        if let Some(when) = self.riding.join_marker() {
            let at = x(when).round() + 0.5;
            if (left..=r.right()).contains(&at) {
                floor.vline(
                    at,
                    r.bottom()..=bottom,
                    Stroke::new(1_f32, C::from_rgb(254, 60, 60)),
                );
            }
        }
        if let Some(at) = pointer {
            self.move_scrub(at.x, 1. / scale, now);
        }
        if let Some(own) = &self.scrub {
            let at = x(own.heard()).round() + 0.5;
            if (left..=r.right()).contains(&at) {
                let ink = Stroke::new(1_f32, C::from_rgb(254, 60, 60));
                floor.vline(at, r.bottom()..=bottom, ink);
            }
        }
        if self.aux_in_space(ui, pane.inner_rect, bottom, "edit") {
            return;
        }
        self.drop_tracks(ui, names, &drops, false);
        if !ui.input(|i| i.pointer.primary_down()) {
            // It was let go where no track can land.
            self.board.drag = None;
        }
        self.scrollbar(ui, left, width, visible);
        self.track_notes_did(notes_did);
        if found {
            self.magnify(self.cursor, 1.);
            self.scrolling.resume();
        }
        if let Some((number, press)) = on_mark {
            self.press_location(number, press);
        }
        if open_tempo {
            if self.conductor() {
                self.open_tempo();
            } else {
                self.open_manual();
            }
        }
        if let Some(at) = identify {
            self.ask_trigger(at);
        }
        if let Some(on) = midi_from {
            if self.work().is_ok_and(|area| area.clips.contains(&on)) {
                self.ask_copy_midi();
            } else if let Some(clip) = self
                .doc
                .as_ref()
                .and_then(|doc| doc.tracks.get(on.0)?.clips.get(on.1))
            {
                self.ask_midi_for(vec![clip.clone()]);
            }
        }
        if let Some((on, what)) = gain_asked {
            match what {
                Some(how) => self.action(edits::Command::GainOf(on, how).into()),
                None => self.clip_show.gain_line ^= true,
            }
        }
        if let Some(edit) = warped
            && let Err(e) = self.warp(vec![edit])
        {
            self.status = format!("Error · {e}");
        }
        self.drag_zoom(ui.ctx(), begin_zoom);
        if let Some((center, factor)) = zoom_to {
            let was = self.sight();
            self.magnify(center, factor);
            self.keep_view(was);
        }
        if let Some(one) = spot {
            self.spot_clip(one);
        }
        if let Some((i, ask)) = asked {
            self.answer_mouse(ui.ctx(), i, ask);
        }
        if let Some((i, act)) = lanes_asked {
            self.do_lanes(i, act);
        }
        if let Some((i, ask)) = lane_touched {
            match ask {
                lane_edit::Ask::Seek(lane, at) => {
                    self.choose_lane(i);
                    let point = tools::Span::new(i, at.min(self.end));
                    self.span = Some(point.in_lane(Some(lane)));
                    action = Some(Action::Place(at));
                }
                lane_edit::Ask::Zoom(lane, at, by) => {
                    self.look_in_lane(i, lane);
                    let was = self.sight();
                    self.magnify(at, by);
                    self.keep_view(was);
                }
                ask => self.answer_lane(i, ask),
            }
        }
        if let Some(hand) = &self.auto_lanes.hand {
            lane_edit::tell(ui, &hand.reads);
        }
        // It was let go where its lane is not in sight. Other buttons end nothing.
        if !ui.input(|i| i.pointer.primary_down()) {
            self.auto_lanes.hand = None;
        }
        self.auto_lanes.tidy();
        if tools::let_go(ui.ctx()) && !self.holding() {
            self.rest_mix();
        }
        self.release_faders(ui.ctx());
        if let Some(range) = edit_to {
            self.retime(range);
        }
        if let Some(range) = time_to {
            self.set_time(range, true);
        }
        if let Some(e) = refused {
            self.status = format!("Error · {e}");
        }
        if let Some(a) = action {
            let edits = self.edits;
            self.action(a);
            if let Some(one) = self.selection.filter(|_| spotted && self.edits != edits) {
                self.spot_clip(one);
            }
        }
        self.follow_selection();
        self.note_choice();
    }
    /// The bar under the tracks: drag it to move through the session.
    fn scrollbar(&mut self, ui: &mut egui::Ui, left: f32, width: f32, visible: f64) {
        let size = vec2(ui.available_width(), BOTTOM);
        let (r, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        ui.painter().rect_filled(r, 0., PANEL);
        let bar = Rect::from_min_size(pos2(left, r.top()), vec2(width, BOTTOM));
        ui.painter().rect_filled(bar, 0., BG);
        let centered = self.scrolling.mode == scrolling::Mode::Center;
        let end = self.end.max(1) as f64;
        let length = if centered { end + visible } else { end };
        let part = (visible / length).clamp(0., 1.) as f32;
        let mut position = if centered {
            self.cursor as f64 / end
        } else {
            self.scroll
        };
        let thumb = (width * part).max(24.);
        let room = width - thumb;
        let from = bar.left() + room.max(0.) * position as f32;
        let knob = Rect::from_min_size(pos2(from, bar.top() + 2.), vec2(thumb, BOTTOM - 4.));
        let touch = ui.interact(bar, ui.id().with("scroll"), egui::Sense::click_and_drag());
        if room > 0. {
            if touch.dragged() {
                let by = f64::from(touch.drag_delta().x / room);
                position = (position + by).clamp(0., 1.);
            } else if touch.clicked()
                && let Some(at) = touch.interact_pointer_pos()
            {
                let to = (at.x - bar.left() - thumb / 2.) / room;
                position = f64::from(to).clamp(0., 1.);
            }
            if !centered {
                self.scroll = position;
            } else if self.playback.is_none()
                && !self.aside
                && self.tape.live.is_none()
                && (touch.clicked() || touch.dragged())
            {
                self.cursor = ((position * end).round() as u64).min(self.end);
            }
        }
        let lit = touch.hovered() || touch.dragged();
        let face = if lit { skin::FACE_OVER } else { skin::FACE };
        ui.painter().rect_filled(knob, 5., face);
    }
}
impl Studio {
    /// Writes a new project and goes on in it.
    /// Writes one revision of the session. Whatever was edited since that was captured
    /// goes on being the open session, and stays unsaved.
    fn save(&mut self, copy: bool, captured: Option<hosts::Captured>) -> Result<()> {
        let Some(open) = self.doc.clone() else {
            return Ok(());
        };
        let (doc, mut later) = match captured {
            Some(own)
                if own.base == open
                    && (self.original.is_some() || arm::alike(&own.base, &open)) =>
            {
                (own.doc, None)
            }
            Some(own) => (own.doc, Some(open)),
            None => {
                let mut doc = open;
                self.hosts.note(&mut doc);
                (doc, None)
            }
        };
        if later.is_some() && self.original.is_some() {
            // Its questions are about the session that is open.
            return Err(
                "the session was edited while the plug-ins said their settings, so nothing was \
                 saved. Save it once more"
                    .into(),
            );
        }
        self.doc = Some(doc);
        let made = self.write_session(copy, &mut later);
        if let Some(mut later) = later {
            self.hosts.note(&mut later);
            self.doc = Some(later);
            if self.dirty() {
                self.recovery.changed();
            }
        }
        made
    }
    /// The open session as it is. What was edited `later` follows it to another place.
    fn write_session(&mut self, copy: bool, later: &mut Option<Session>) -> Result<()> {
        if self.original.is_some() {
            return self.save_ptx(copy);
        }
        let Some(doc) = &self.doc else { return Ok(()) };
        if !copy
            && !self.unsaved
            && let Some(old) = &self.saved
        {
            let old = self.disk.as_ref().unwrap_or(old);
            let backup = doc.save_revision(&self.path, old, &mut self.pool)?;
            self.status = format!("Saved · Previous version in {}", backup.display());
            self.tell_loose();
        } else {
            let mut dialog =
                FileDialog::new().add_filter("Bro Tools session", &["brotools", "json"]);
            if self.unsaved
                && let (Some(folder), Some(name)) = (self.path.parent(), self.path.file_name())
            {
                dialog = dialog
                    .set_directory(folder)
                    .set_file_name(name.to_string_lossy());
            } else {
                dialog = dialog.set_file_name("Session.brotools");
            }
            let Some(mut path) = dialog.save_file() else {
                return Ok(());
            };
            if path.extension().is_none() {
                path.set_extension("brotools");
            }
            self.save_elsewhere(path, later)?;
        }
        self.saved = self.doc.clone();
        self.disk = None;
        self.unsaved = false;
        self.recovery.clean();
        Ok(())
    }
    fn save_elsewhere(&mut self, path: PathBuf, later: &mut Option<Session>) -> Result<()> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let next = doc.rebase(&self.path, &path)?;
        // Both or none, as they have to be in the same place.
        let moved = later.as_ref().map(|l| l.rebase(&self.path, &path));
        let moved = moved.transpose()?;
        self.save_native(next, path)?;
        *later = moved;
        Ok(())
    }
    fn save_native(&mut self, next: Session, path: PathBuf) -> Result<()> {
        if !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("brotools") || e.eq_ignore_ascii_case("json"))
        {
            return Err("save a native session with .brotools or .json".into());
        }
        next.save_new_cached(&path, &mut self.pool)?;
        self.remember_project(&path);
        self.clipboard = None;
        self.path = path;
        self.doc = Some(next);
        self.edits += 1;
        self.history = History::default();
        self.status = "Saved new project · Undo history reset for new media paths".into();
        self.tell_loose();
        Ok(())
    }
    fn window_title(&mut self, ctx: &egui::Context) {
        let view = match self.view {
            mix::View::Edit => "Edit",
            mix::View::Mix => "Mix",
        };
        let name = match (&self.doc, &self.saved) {
            (None, _) => "Bro Tools".to_owned(),
            (_, None) if self.original.is_none() => format!("{view}: Untitled - Bro Tools"),
            _ => {
                let file = self.original.as_ref().map_or(&*self.path, |o| o.path());
                let name = file.file_stem().unwrap_or_default().to_string_lossy();
                let star = if self.dirty() { " *" } else { "" };
                format!("{view}: {name}{star} - Bro Tools")
            }
        };
        if ctx.input(|i| i.viewport().title.as_deref() != Some(&name)) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(name));
        }
    }
    /// Problems stay on screen. Anything else shows for a moment.
    fn messages(&mut self, ctx: &egui::Context) {
        if self.said.as_ref().is_none_or(|s| s.0 != self.status) {
            self.said = Some((self.status.clone(), Instant::now()));
        }
        let warning = self.playback.as_ref().map(|p| p.ctrl.notices.summary());
        let warning = warning.as_deref().unwrap_or(&self.playback_warning);
        let mut lines = [&self.recovery.error, &self.recovery.cleanup_error]
            .into_iter()
            .flatten()
            .chain(self.hosts.words())
            .map(|e| (true, e.to_string()))
            .collect::<Vec<_>>();
        if !warning.is_empty() {
            lines.push((true, format!("Playback · {warning}")));
        }
        let bad = self.status.starts_with("Error");
        let since = self.said.as_ref().map_or(Duration::MAX, |s| s.1.elapsed());
        let brief = Duration::from_secs(6);
        if !self.status.is_empty() && (bad || since < brief) {
            lines.push((bad, self.status.clone()));
            if !bad {
                ctx.request_repaint_after(brief.saturating_sub(since));
            }
        }
        lines.extend(self.missing_devices().into_iter().map(|told| (true, told)));
        lines.extend(self.silent_outputs().map(|told| (true, told)));
        lines.extend(self.gear_words().into_iter().map(|told| (true, told)));
        if lines.is_empty() {
            return;
        }
        egui::TopBottomPanel::bottom("messages")
            .frame(egui::Frame::new().fill(PANEL).inner_margin(4))
            .show(ctx, |ui| {
                for (bad, line) in lines {
                    let ink = if bad { skin::RED } else { skin::HEAD };
                    let text = RichText::new(&line).size(11.).color(ink);
                    ui.add(egui::Label::new(text).truncate())
                        .on_hover_text(line);
                }
            });
    }
}
pub(crate) fn blank() -> Session {
    Session {
        grouping: Default::default(),
        timecode: Default::default(),
        pan_depth: Default::default(),
        bit_depth: Default::default(),
        song: None,
        split_stereo: false,
        bar_offset: 0,
        container: Default::default(),
        outputs: vec![],
        loose: vec![],
        video: None,
        locations: vec![],
        minimum_frames: None,
        version: 1,
        sample_rate: 48_000,
        tracks: vec![],
    }
}
impl eframe::App for Studio {
    fn raw_input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        start::tell(ctx, input);
        key_table::publish(ctx, &self.preferences.keys);
        key_table::translate(ctx, input.viewport_id, &mut input.events);
    }
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.note_window(frame);
        self.poll_solo(ctx);
        let asked = std::mem::take(&mut self.floats.asked);
        self.floats.hidden = window::begin(ctx, asked);
        self.mark_blocked();
        // Before anything is polled, which can end what holds the session.
        self.note_pads(ctx);
        self.poll_collection(ctx);
        self.poll_scan(ctx);
        self.poll_tabs(ctx);
        self.follow_warps(ctx);
        self.poll_hosts(ctx);
        self.poll_audiosuite(ctx);
        self.answer_scripts();
        self.inputs.perform(
            ctx,
            self.doc.is_some() && !self.dialog_open() && !self.floats.hidden,
        );
        let played = self.inputs.hear();
        let [first, played] = self.part_played(played);
        self.editing.steps.hear(played);
        self.editors.sweep();
        self.poll_print(ctx);
        self.poll_scrub(ctx);
        let free = !self.dialog_open();
        self.poll_sync(ctx, free);
        self.poll_midi_out(ctx);
        if !self.editors.ringing.is_empty() {
            // Nothing else wakes an idle window to close the output.
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if self.recording.is_some() {
            self.poll_recovery(ctx);
        }
        if let Some((stream, since)) = &self.retiring {
            if stream.ctrl.done.load(Relaxed)
                || stream.failed()
                || since.elapsed() > Duration::from_secs(1)
            {
                self.retiring = None;
            } else {
                ctx.request_repaint_after(Duration::from_millis(16));
            }
        }
        if let Some(take) = &self.recording {
            let closing = ctx.input(|i| i.viewport().close_requested());
            if closing {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
            let (position, pass_number) = take.pass_position();
            self.cursor = position;
            self.peak = (self.peak * 0.91).max(take.peak());
            let mut stop = closing
                || take.failed()
                || take.reached_out()
                || ctx.input(|i| i.key_pressed(egui::Key::Space));
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.add_space(ui.available_height() * 0.28);
                ui.vertical_centered(|ui| {
                    ui.heading(RichText::new("RECORDING").color(C::LIGHT_RED));
                    ui.label(
                        RichText::new(clock(take.frames(), take.rate))
                            .size(40.)
                            .monospace(),
                    );
                    ui.label(format!(
                        "{}  /  {} Hz  /  Start sample {}",
                        take.input_label, take.rate, take.start
                    ));
                    if let Some((pass, total)) = pass_number {
                        ui.label(format!("Pass {pass} of {total} · automatic stop"));
                    }
                    let peak = take.high_water_percent();
                    ui.label(format!("Capture queue peak {peak}%"));
                    if peak >= 75 {
                        ui.colored_label(C::LIGHT_RED, "Recording storage falling behind");
                    }
                    let warning = take.notices();
                    if !warning.is_empty() {
                        ui.colored_label(C::LIGHT_RED, warning);
                    }
                    ui.add(
                        egui::ProgressBar::new(self.peak.min(1.))
                            .desired_width(360.)
                            .fill(if self.peak >= 1. {
                                C::LIGHT_RED
                            } else {
                                ACCENT
                            }),
                    );
                    stop |= ui.button("Stop and keep take   [Space]").clicked();
                });
            });
            // The playback has ended, and its load with it.
            self.hear_load();
            stop |= self.floats(ctx, false);
            stop |= self.midi_editors(ctx, false);
            stop |= self.event_list_window(ctx, false);
            stop |= self.audiosuites(ctx, false);
            stop |= self.surfaces(ctx, false);
            keypad::claim(ctx);
            stop |= self.run_pads(ctx, false);
            if stop && let Err(e) = self.finish_take() {
                self.status = format!("Error · {e}");
            }
            ctx.request_repaint_after(Duration::from_millis(25));
            return;
        }
        self.heed_escape(ctx);
        self.settle_offset(ctx);
        // Taken in every state, or the key would enlarge the whole interface.
        let switch = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Equals);
        if ctx.input_mut(|i| i.consume_shortcut(&switch)) {
            self.view = match self.view {
                mix::View::Edit => mix::View::Mix,
                mix::View::Mix => mix::View::Edit,
            };
        }
        if ctx.input_mut(live::hush_key) {
            self.notes_off();
        }
        self.stop_keys(ctx);
        self.poll_playback(ctx);
        self.poll_devices(ctx);
        let playing = self.playback.is_some() && !self.paused;
        self.scrolling.watch(playing);
        if !self.confirm_close
            && (self.inspector.is_some() || self.gain_editor.is_some())
            && !ctx.wants_keyboard_input()
            && ctx.input_mut(live::play_key)
        {
            self.action(Action::Play);
        }
        // No dialog holds the session.
        let mut free = false;
        if self.confirm_close {
            egui::Modal::new("discard".into()).show(ctx, |ui| {
                if self.close_cleanup_failed {
                    ui.colored_label(
                        C::LIGHT_RED,
                        "An old autosave could not be removed. Closing may leave it on disk.",
                    );
                }
                ui.heading("Unsaved changes");
                ui.label("Close this session and discard your changes?");
                ui.horizontal(|ui| {
                    if ui.button("Keep editing").clicked() {
                        self.confirm_close = false;
                        self.close_cleanup_failed = false;
                        self.recovery.changed();
                    }
                    if ui
                        .button(if self.close_cleanup_failed {
                            "Close anyway"
                        } else {
                            "Discard and close"
                        })
                        .clicked()
                    {
                        self.recovery.clean();
                        if self.recovery.needs_cleanup() && !self.close_cleanup_failed {
                            self.close_cleanup_failed = true;
                            return;
                        }
                        self.allow_close = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
            });
        } else if self.workspace.asks() {
            self.leave_window(ctx);
        } else if self.scan.as_ref().is_some_and(|scan| !scan.dismissed) {
            self.scan_window(ctx);
        } else if self.unwritten.is_some() {
            self.unwritten_window(ctx);
        } else if self.left_out_open {
            self.left_out_window(ctx);
        } else if self.preflight.is_some() {
            self.preflight_window(ctx);
        } else if self.rates.asks() {
            self.rates_window(ctx);
        } else if self.surfaces.is_open() {
            self.peripherals(ctx);
        } else if self.inputs.filter_dialog.is_some() {
            self.filter_window(ctx);
        } else if self.inputs.is_open() {
            self.input_window(ctx);
        } else if self.asks_midi_out() {
            self.midi_out_window(ctx);
        } else if self.suites.busy() {
            self.audiosuite_progress(ctx);
        } else if self.dialog.is_some() {
            self.dialog_window(ctx);
        } else if let Some(panel) = &mut self.downmix {
            if panel.show(ctx) {
                self.downmix = None;
            }
        } else if self.alternates.open() {
            self.alternate_window(ctx);
        } else if self.field_search.is_some() {
            self.field_window(ctx);
        } else if self.session_data.is_some() {
            self.session_data_window(ctx);
        } else if self.exporting.is_some() {
            self.export_window(ctx);
        } else if self.freezer.busy() {
            self.freezer_window(ctx);
        } else if self.search.is_some() {
            self.show_search(ctx);
        } else if self.board.dialog.is_some() {
            self.track_dialog(ctx);
        } else if self.editing.dialog.is_some() {
            self.edit_dialog(ctx);
        } else if self.clip_list.dialog.is_some() {
            self.clip_list_dialog(ctx);
        } else if self.locations.is_some() {
            self.location_editor(ctx);
        } else if self.candidates.is_some() {
            self.candidates_dialog(ctx);
        } else if self.revisions.is_some() {
            self.revision_dialog(ctx);
        } else if self.project_notes.is_some() {
            self.project_notes_dialog(ctx);
        } else if self.memory.dialog.is_some() {
            self.memory_dialog(ctx);
        } else if self.configurations.dialog.is_some() {
            self.configuration_dialog(ctx);
        } else if self.solo.fader {
            self.solo_fader(ctx);
        } else if self.routes.is_some() {
            self.routing_window(ctx);
        } else if self.setup_open {
            self.audio_setup(ctx);
        } else if self.gain_editor.is_some() {
            self.gain_editor(ctx);
        } else if self.synth.is_some() {
            self.synth_editor(ctx);
        } else if self.tempo.is_some() {
            self.edit_tempo(ctx);
        } else if let Some(edit) = &mut self.inspector {
            let mut apply = false;
            let mut cancel = ctx.input(|i| i.key_pressed(egui::Key::Escape));
            egui::Modal::new("clip editor".into()).show(ctx, |ui| {
                ui.heading("Clip properties");
                ui.label(
                    "Times are in sample frames. Editing fades anchors them to the new boundaries.",
                );
                egui::Grid::new("clip-fields").show(ui, |ui| {
                    for (name, value) in [
                        ("Timeline start", &mut edit.clip.start),
                        ("Source offset", &mut edit.clip.offset),
                        ("Length", &mut edit.clip.frames),
                        ("Fade in", &mut edit.fade_in),
                        ("Fade out", &mut edit.fade_out),
                    ] {
                        ui.label(name);
                        ui.add(egui::DragValue::new(value).speed(10.0));
                        ui.end_row();
                    }
                    ui.label("Clip state");
                    ui.checkbox(&mut edit.clip.muted, "Muted");
                    ui.end_row();
                    ui.label("Linear gain");
                    ui.add(egui::DragValue::new(&mut edit.clip.gain).speed(0.01));
                    ui.end_row();
                });
                ui.horizontal(|ui| {
                    apply = ui.button("Apply").clicked();
                    cancel |= ui.button("Cancel").clicked();
                });
            });
            if apply {
                let result = edit.finish();
                self.inspector = None;
                match result {
                    Ok(clip) => self.action(Action::Edit(clip)),
                    Err(e) => self.status = format!("Error · {e}"),
                }
            } else if cancel {
                self.inspector = None;
            }
        } else {
            let files = ctx.input(|i| {
                i.raw
                    .dropped_files
                    .iter()
                    .filter_map(|f| f.path.clone())
                    .collect::<Vec<_>>()
            });
            if files.len() == 1
                && files[0].extension().is_some_and(|s| {
                    s.eq_ignore_ascii_case("ptf")
                        || openable().iter().any(|ext| s.eq_ignore_ascii_case(ext))
                })
            {
                self.action(Action::Open(files[0].clone()));
            } else if !files.is_empty() {
                self.action(Action::Import(files, false));
            }
            free = true;
            self.times_window(ctx);
            self.midi_ops_window(ctx);
            self.properties_window(ctx);
            self.projected_window(ctx);
            self.track_presets_window(ctx);
            if self.doc.is_some() {
                self.dashboard_window(ctx);
            }
            if !self.strip_window(ctx) && !self.dock_focused() {
                self.shortcuts(ctx);
            }
        }
        self.zoom = self.zoom.max(1.);
        self.window_title(ctx);
        let flat = egui::Frame::new().fill(PANEL);
        egui::TopBottomPanel::top("menus")
            .frame(flat.inner_margin(egui::Margin::symmetric(6, 1)))
            .show(ctx, |ui| self.menu_bar(ui));
        if self.view == mix::View::Edit {
            egui::TopBottomPanel::top("toolbar")
                .frame(flat)
                .show_separator_line(false)
                .show(ctx, |ui| self.toolbar(ui));
        }
        self.messages(ctx);
        if self.doc.is_some() {
            let list = egui::Frame::new().fill(skin::LIST);
            if self.show.tracks {
                egui::SidePanel::left("track list")
                    .frame(list)
                    .default_width(130.)
                    .width_range(70.0..=400.)
                    .show(ctx, |ui| {
                        egui::TopBottomPanel::bottom("group list")
                            .frame(list)
                            .resizable(true)
                            .default_height(140.)
                            .height_range(40.0..=ui.available_height() * 0.7)
                            .show_inside(ui, |ui| self.group_list(ui));
                        self.track_list(ui);
                    });
            }
            if self.show.clips && self.view == mix::View::Edit {
                self.edit_panels(ctx, list);
            }
        }
        if self.doc.is_some() {
            self.effects_panel(ctx, free && !self.taken());
        }
        if self.view == mix::View::Edit && self.doc.is_some() {
            self.dock_panel(ctx, free && !self.taken());
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG))
            .show(ctx, |ui| match self.view {
                mix::View::Edit => self.timeline(ui),
                mix::View::Mix => self.mix_window(ui),
            });
        self.settle_drag(ctx);
        self.poll_video(ctx);
        self.workspace_window(ctx, free && !self.taken());
        self.collaborate(ctx, free && !self.taken());
        self.poll_recovery(ctx);
        // A take or a dialog can have begun since, and holds the session. The
        // faders of a surface go on working through a take on armed tracks.
        let mut stop = self.floats(ctx, free) && self.tape.live.is_some();
        let live = self.tape.live.is_some();
        stop |= self.midi_editors(ctx, free) && live;
        stop |= self.event_list_window(ctx, free) && live;
        stop |= self.audiosuites(ctx, free) && live;
        stop |= self.surfaces(ctx, free && !self.asked());
        let free = free && !self.asked();
        // Those that nothing else has asked for, as beside a button.
        keypad::claim(ctx);
        stop |= self.run_pads(ctx, free) && live;
        self.run_configurations(ctx);
        if stop && !self.drives_machine(&Action::Stop) {
            self.sync.hand();
            if let Some(live) = &mut self.tape.live {
                live.stop();
            } else if let Err(e) = self.finish_take() {
                self.status = format!("Error · {e}");
            }
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            self.give_up_wait();
        }
        if self.follow_wait(ctx, &first) {
            // Nothing else may wake the window for it.
            ctx.request_repaint();
        }
        self.closing(ctx);
    }
}
impl Studio {
    /// A recording or a dialog has the session to itself.
    fn taken(&self) -> bool {
        self.tape.live.is_some() || self.asked()
    }
    /// The same but for a take on armed tracks, which leaves the transport and
    /// the faders in use.
    fn asked(&self) -> bool {
        self.search.is_some()
            || self.recording.is_some()
            || self.confirm_close
            || self.scan.as_ref().is_some_and(|scan| !scan.dismissed)
            || self.left_out_open
            || self.unwritten.is_some()
            || self.preflight.is_some()
            || self.rates.asks()
            || self.surfaces.is_open()
            || self.inputs.filter_dialog.is_some()
            || self.inputs.is_open()
            || self.asks_midi_out()
            || self.dialog.is_some()
            || self.downmix.is_some()
            || self.alternates.open()
            || self.field_search.is_some()
            || self.session_data.is_some()
            || self.exporting.is_some()
            || self.freezer.busy()
            || self.board.dialog.is_some()
            || self.editing.dialog.is_some()
            || self.clip_list.dialog.is_some()
            || self.workspace.asks()
            || self.editing.strip.as_ref().is_some_and(strip::Window::asks)
            || self.locations.is_some()
            || self.candidates.is_some()
            || self.revisions.is_some()
            || self.project_notes.is_some()
            || self.memory.dialog.is_some()
            || self.configurations.dialog.is_some()
            || self.solo.fader
            || self.routes.is_some()
            || self.setup_open
            || self.gain_editor.is_some()
            || self.synth.is_some()
            || self.tempo.is_some()
            || self.suites.busy()
            || self.inspector.is_some()
    }
    /// The same with the dialogs that leave the session free.
    pub(super) fn dialog_open(&self) -> bool {
        self.asked()
            || self.editors.spot.is_some()
            || self.rack.asks()
            || self.setup.asks()
            || self.asks_video()
    }
    /// A dialog, a drag or a held control has the session, so nothing else may change it
    /// now.
    fn occupied(&self) -> bool {
        let moves = self.held || self.drag.is_some() || self.turning.is_some();
        self.dialog_open() || moves || self.holding() || self.editors.edit.dragging()
    }
    /// Decide on a request to close. Comes last, so that an edit made in the
    /// same frame counts.
    fn closing(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        self.settle_owns();
        let changed = self.dirty()
            || self.clip_draft_changed()
            || self.gain_draft_changed()
            || self.routes_changed()
            || self.patch_dirty()
            || self.tempo.is_some()
            || self.notes_changed()
            || self.locations_changed()
            || self.renaming()
            || self.unwritten.is_some();
        if self.collection.is_some() {
            // It can have begun in this very frame.
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.status = "Export still writing · close when it completes".into();
        } else if self.hosts.is_asking() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.status = "The session is being saved · close when it completes".into();
        } else if self.rendering() || self.suites.busy() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.status = "Render still running · cancel it or wait".into();
        } else if self.fetching() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.status = "Import still running · cancel it or wait".into();
        } else if self.is_exporting() || self.editors.printing.is_some() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.status = "Export still writing · close when it completes".into();
        } else if !self.drop_session_data() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        } else if let Some(live) = &mut self.tape.live {
            // The window stays until the take is safe, and then asks as usual.
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            live.stop();
        } else if self.recording.is_some() {
            // The next frame offers to stop the take.
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        } else if changed && !self.allow_close {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirm_close = true;
        } else if !self.confirm_close {
            self.recovery.clean();
            if self.recovery.close_later(ctx) && !self.allow_close {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.status = "Closing once the last autosave is written".into();
                return;
            }
            if self.recovery.needs_cleanup() && !self.allow_close {
                self.close_cleanup_failed = true;
                self.confirm_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
        }
        ctx.request_repaint();
    }
}

#[cfg(test)]
#[path = "desktop/latest_tests.rs"]
mod latest_tests;
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn split_pair_timeline_actions_share_one_undo_and_retain_source_offsets() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("Pair.brotools");
        let mut files = vec![];
        for side in ["L", "R"] {
            let file = dir.path().join(format!("Dialog.{side}.wav"));
            let mut wav = hound::WavWriter::create(
                &file,
                hound::WavSpec {
                    channels: 1,
                    sample_rate: 48000,
                    bits_per_sample: 16,
                    sample_format: hound::SampleFormat::Int,
                },
            )?;
            for _ in 0..16 {
                wav.write_sample(128i16)?;
            }
            wav.finalize()?;
            files.push(file);
        }
        let mut doc = Session::stems(&path, &files)?;
        for (i, t) in doc.tracks.iter_mut().enumerate() {
            t.take = Some(brotools_engine::Take {
                group: 1,
                lane: 0,
                side: i as u8 + 1,
            });
            t.clips[0].offset = i as u64;
            t.clips[0].frames = 10;
        }
        doc.save_new(&path)?;
        let mut studio = Studio::default();
        studio.run(Action::Open(path))?;
        studio.selection = Some((1, 0));
        studio.run(Action::Move(1, 0, 128))?;
        studio.selection = Some((0, 0));
        let mut clip = studio.doc.as_ref().unwrap().tracks[0].clips[0].clone();
        clip.offset = 2;
        clip.frames = 7;
        studio.run(Action::Edit(clip))?;
        studio.cursor = 131;
        studio.selection = Some((0, 0));
        studio.run(Action::Split)?;
        studio.selection = Some((1, 0));
        studio.run(Action::ToggleClipMute)?;
        for (i, track) in studio.doc.as_ref().unwrap().tracks.iter().enumerate() {
            assert_eq!(track.clips.len(), 2);
            assert_eq!(
                (
                    track.clips[0].start,
                    track.clips[0].offset,
                    track.clips[0].frames
                ),
                (128, 2 + i as u64, 3)
            );
            assert!(track.clips[0].muted);
            assert!(!track.clips[1].muted);
            assert_eq!(track.clips[1].start, 131);
            assert_eq!(track.clips[0].media, doc.tracks[i].clips[0].media);
        }
        studio.selection = Some((1, 1));
        studio.run(Action::Delete)?;
        assert!(
            studio
                .doc
                .as_ref()
                .unwrap()
                .tracks
                .iter()
                .all(|t| t.clips.len() == 1)
        );
        for _ in 0..5 {
            studio.run(Action::Undo(false))?;
        }
        assert_eq!(studio.doc.as_ref(), Some(&doc));
        Ok(())
    }
    #[test]
    fn cut_then_paste_retains_original_position_and_duplicate_shares_source() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("trim.brotools");
        let wav = dir.path().join("take.wav");
        let mut w = hound::WavWriter::create(
            &wav,
            hound::WavSpec {
                channels: 1,
                sample_rate: 48000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )?;
        for _ in 0..16 {
            w.write_sample(512i16)?;
        }
        w.finalize()?;
        let mut doc = Session::stems(&path, &[wav])?;
        let clip = &mut doc.tracks[0].clips[0];
        clip.start = 8765;
        clip.frames = 5;
        clip.offset = 3;
        clip.muted = true;
        doc.bind_media(&path)?;
        doc.save_new(&path)?;
        let mut studio = Studio::default();
        studio.run(Action::Open(path))?;
        studio.selection = Some((0, 0));
        studio.run(Action::Copy(true))?;
        assert!(studio.doc.as_ref().unwrap().tracks[0].clips.is_empty());
        studio.run(Action::Paste)?;
        // The Clip List kept it meanwhile.
        doc.loose.clone_from(&studio.doc.as_ref().unwrap().loose);
        assert_eq!(doc.loose.len(), 1);
        assert_eq!(studio.doc.as_ref(), Some(&doc));
        studio.run(Action::Duplicate)?;
        let mut after = doc.tracks[0].clips[0].clone();
        after.start += 5;
        assert_eq!(studio.doc.as_ref().unwrap().tracks[0].clips[1], after);
        studio.run(Action::Undo(false))?;
        assert_eq!(studio.doc.as_ref(), Some(&doc));
        Ok(())
    }

    #[test]
    fn painting_timeline_preserves_full_precision_faders() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("precision.brotools");
        let mut studio = Studio::default();
        studio.add_midi(None)?;
        let mut doc = studio.doc.take().unwrap();
        doc.tracks[0].gain = 0.77777;
        doc.tracks[0].balance = 0.333;
        doc.save_new(&path)?;
        studio.run(Action::Open(path))?;
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| studio.timeline(ui));
        });
        assert_eq!(studio.doc.as_ref().unwrap().tracks[0].balance, 0.333);
        assert_eq!(studio.doc.as_ref().unwrap().tracks[0].gain, 0.77777);
        assert!(!studio.dirty());
        Ok(())
    }
    #[test]
    fn opening_another_session_resets_previous_transport_notices() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("next.brotools");
        Session {
            grouping: Default::default(),
            timecode: Default::default(),
            pan_depth: Default::default(),
            bit_depth: Default::default(),
            song: None,
            split_stereo: false,
            bar_offset: 0,
            container: Default::default(),
            outputs: vec![],
            loose: vec![],
            video: None,
            version: 1,
            sample_rate: 48000,
            locations: vec![],
            minimum_frames: None,
            tracks: vec![],
        }
        .save_new(&path)?;
        let mut studio = Studio {
            playback_warning: "possible gap".into(),
            transport_status: "End of session".into(),
            ..Default::default()
        };
        assert!(
            studio
                .run(Action::Open(dir.path().join("missing.brotools")))
                .is_err()
        );
        assert_eq!(studio.playback_warning, "possible gap");
        assert!(studio.preferences.recent.is_empty());
        studio.preferences.file = Some(dir.path().join("preferences.json"));
        studio.run(Action::Open(path.clone()))?;
        studio.remember_project(&path);
        let mut loaded = Studio::default();
        loaded.preferences.file = studio.preferences.file.clone();
        loaded
            .preferences
            .load(&mut Default::default(), &mut false, &mut Default::default());
        assert_eq!(loaded.preferences.recent, [path]);
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| loaded.dashboard_page(ui));
        });
        assert!(studio.playback_warning.is_empty() && studio.transport_status.is_empty());
        Ok(())
    }
    #[test]
    fn offline_and_interrupted_takes_keep_position_in_recovery_session() -> Result<()> {
        for partial in [false, true] {
            let dir = tempfile::tempdir()?;
            let wav = dir.path().join("take.wav");
            let mut w = hound::WavWriter::create(
                &wav,
                hound::WavSpec {
                    channels: 1,
                    sample_rate: 48000,
                    bits_per_sample: 16,
                    sample_format: hound::SampleFormat::Int,
                },
            )?;
            w.write_sample(16384i16)?;
            w.finalize()?;
            let project = dir.path().join("old.brotools");
            let source = dir.path().join("old.wav");
            std::fs::copy(&wav, &source)?;
            let mut studio = Studio::default();
            let original = Session::stems(&project, std::slice::from_ref(&source))?;
            studio.refresh(original.clone(), project, MediaPool::default())?;
            if !partial {
                std::fs::remove_file(&source)?;
            }
            let take = record::Take {
                path: wav.clone(),
                start: 48000,
                rate: 48000,
                passes: None,
                partial,
                cause: String::from(if partial { "the disk was too slow" } else { "" }),
                kept: 72000,
                notices: "possible gap".into(),
            };
            let error = studio.place_or_recover(&take).unwrap_err().to_string();
            assert!(error.contains("take.wav") && error.contains("48000"));
            let told = "cut short, 00:00:01.500 kept: the disk was too slow · possible gap";
            assert_eq!(error.contains(told), partial, "{error}");
            assert_eq!(studio.doc.as_ref(), Some(&original));
            let recovery = wav.with_added_extension("recovery.brotools");
            let recovered = Session::load(&recovery)?;
            assert_eq!(recovered.tracks[0].name.contains("[partial]"), partial);
            assert_eq!(recovered.tracks[0].clips[0].start, 48000);
            assert_eq!(recovered.prepare(&recovery)?.end(), 48001);
        }
        Ok(())
    }
    #[test]
    fn inherited_ramps_can_be_removed_without_moving_the_other_side() -> Result<()> {
        for (offset, length, fade_in, fade_out) in [(0, 7, 10, 0), (95, 5, 0, 10)] {
            let edit = ClipEdit {
                original_bounds: (offset, length),
                fade_in,
                fade_out,
                clip: brotools_engine::Clip {
                    muted: false,
                    sha256: None,
                    media: "split.wav".into(),
                    right: None,
                    frames: length,
                    start: 0,
                    offset,
                    gain: 1.,
                    fades: Some(brotools_engine::Fades {
                        in_shape: Default::default(),
                        out_shape: Default::default(),
                        first: 0,
                        end: 100,
                        fade_in: 10,
                        fade_out: 10,
                    }),
                    props: Default::default(),
                },
            };
            let result = edit.finish()?.fades.unwrap();
            assert_eq!(
                (result.first, result.end, result.fade_in, result.fade_out),
                (0, 100, fade_in, fade_out)
            );
        }
        Ok(())
    }
    #[test]
    fn split_trims_do_not_create_new_edges() -> Result<()> {
        let parent = brotools_engine::Fades {
            in_shape: Default::default(),
            out_shape: Default::default(),
            first: 0,
            end: 100,
            fade_in: 10,
            fade_out: 10,
        };
        for (offset, length, trimmed) in [
            (0, 50, 49),
            (50, 50, 49),
            (0, 7, 6),
            (7, 93, 92),
            (95, 5, 4),
        ] {
            let edit = ClipEdit {
                original_bounds: (offset, length),
                fade_in: 10,
                fade_out: 10,
                clip: brotools_engine::Clip {
                    muted: false,
                    sha256: None,
                    media: "split.wav".into(),
                    right: None,
                    frames: trimmed,
                    start: 0,
                    offset,
                    gain: 1.,
                    fades: Some(parent),
                    props: Default::default(),
                },
            };
            let fade = edit.finish()?.fades.unwrap();
            if offset == 50 {
                let mut shorter = edit.clip.clone();
                shorter.frames = 5;
                let shortened = ClipEdit {
                    clip: shorter,
                    ..edit
                };
                assert!(shortened.finish().is_err());
            }
            assert_eq!(fade.first, 0);
            assert_eq!(
                fade.end,
                if offset + length == 100 {
                    offset + trimmed
                } else {
                    100
                }
            );
            for frame in offset..(offset + trimmed).min(89) {
                assert_eq!(fade.level(frame), parent.level(frame));
            }
        }
        Ok(())
    }
    #[test]
    fn extending_a_clip_moves_its_fade_but_gain_edits_preserve_split_anchors() -> Result<()> {
        let mut edit = ClipEdit {
            original_bounds: (0, 2),
            fade_in: 0,
            fade_out: 2,
            clip: brotools_engine::Clip {
                muted: false,
                sha256: None,
                media: "audio.wav".into(),
                right: None,
                frames: 4,
                start: 0,
                offset: 0,
                gain: 1.,
                fades: Some(brotools_engine::Fades {
                    in_shape: Default::default(),
                    out_shape: Default::default(),
                    first: 0,
                    end: 2,
                    fade_in: 0,
                    fade_out: 2,
                }),
                props: Default::default(),
            },
        };
        let fade = edit.finish()?.fades.unwrap();
        assert_eq!([fade.level(1), fade.level(2), fade.level(3)], [1., 1., 0.]);
        edit.clip.fades = Some(fade);
        edit.clip.frames = 2;
        edit.clip.gain = 0.5;
        assert_eq!(edit.finish()?.fades, Some(fade));
        edit.original_bounds = (0, 4);
        edit.clip.frames = 1;
        assert!(edit.finish().is_err());
        Ok(())
    }
    #[test]
    fn closing_asks_about_an_edit_of_the_same_moment() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("one.wav");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut wav = hound::WavWriter::create(&file, spec)?;
        (0..480).try_for_each(|_| wav.write_sample(8_000i16))?;
        wav.finalize()?;
        let path = dir.path().join("mix.brotools");
        Session::stems(&path, &[file])?.save_new(&path)?;
        let ctx = egui::Context::default();
        let mut studio = Studio::default();
        studio.run(Action::Open(path))?;
        // Whether the window stays open after these events and a close request.
        let close = |studio: &mut Studio, events: Vec<egui::Event>| {
            let mut input = egui::RawInput {
                events,
                ..Default::default()
            };
            let root = input.viewports.entry(egui::ViewportId::ROOT).or_default();
            root.events.push(egui::ViewportEvent::Close);
            let mut frame = eframe::Frame::_new_kittest();
            let out = ctx.run(input, |ctx| eframe::App::update(studio, ctx, &mut frame));
            out.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .contains(&egui::ViewportCommand::CancelClose)
        };
        assert!(!close(&mut studio, vec![]));
        assert!(!studio.confirm_close && !studio.taken());
        // Names typed so far count, those that only stand there do not.
        studio.selection = Some((0, 0));
        studio.ask_names();
        assert!(studio.taken());
        assert!(!close(&mut studio, vec![]));
        if let Some(edit_dialogs::Dialog::Rename { left, named }) = &mut studio.editing.dialog {
            named.push(((0, 0), "Verse".into()));
            left.clear();
        }
        assert!(close(&mut studio, vec![]));
        assert!(std::mem::take(&mut studio.confirm_close));
        studio.editing.dialog = None;
        // They still count while the question about the lock is open.
        studio.selection = Some((0, 0));
        studio.run(Action::Command(edits::Command::EditLock))?;
        studio.run(Action::Save(false))?;
        assert!(!close(&mut studio, vec![]));
        let names = vec![((0, 0), "Verse".into())];
        studio.action(Action::Command(edits::Command::Rename(names)));
        assert!(matches!(
            studio.editing.dialog,
            Some(edit_dialogs::Dialog::Locked(_))
        ));
        assert!(close(&mut studio, vec![]));
        assert!(std::mem::take(&mut studio.confirm_close));
        studio.editing.dialog = None;
        studio.selection = Some((0, 0));
        studio.run(Action::Command(edits::Command::EditLock))?;
        studio.run(Action::Save(false))?;
        // A render that began in this frame.
        let (done, wait) = std::sync::mpsc::channel::<()>();
        studio.collection = Some(std::thread::spawn(move || {
            let _ = wait.recv();
            Err("stopped".into())
        }));
        assert!(close(&mut studio, vec![]));
        drop(done);
        studio.collection.take().map(|job| job.join());
        studio.selection = Some((0, 0));
        let delete = egui::Event::Key {
            key: egui::Key::Delete,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        assert!(close(&mut studio, vec![delete]));
        assert!(studio.doc.as_ref().unwrap().tracks[0].clips.is_empty());
        assert!(studio.confirm_close);
        // Once the loss is accepted nothing holds the window.
        studio.allow_close = true;
        assert!(!close(&mut studio, vec![]));
        Ok(())
    }
}
