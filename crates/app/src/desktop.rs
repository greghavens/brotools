//! Native editing surface. All document and filesystem work stays off the audio callback.
mod automation;
mod clipboard;
mod cycle;
mod devices;
mod icons;
mod locations;
mod media;
mod mix;
mod notes;
mod plugins;
mod preflight;
mod recovery;
mod routes;
mod tempo;
mod tools;
use super::*;
use brotools_engine::{History, MediaPool};
use eframe::egui::{self, Align2, Color32 as C, FontId, Rect, RichText, Stroke, pos2, vec2};
use rfd::FileDialog;

const BG: C = C::from_rgb(19, 23, 30);
const PANEL: C = C::from_rgb(31, 37, 46);
const ACCENT: C = C::from_rgb(113, 231, 193);
const DIM: C = C::from_rgb(158, 174, 191);
const PALETTE: [C; 6] = [
    ACCENT,
    C::from_rgb(139, 181, 255),
    C::from_rgb(230, 162, 251),
    C::from_rgb(250, 188, 109),
    C::from_rgb(247, 139, 152),
    C::from_rgb(155, 217, 248),
];
const HEADER: f32 = 248.;
const ROW: f32 = 104.;

pub fn launch(path: Option<PathBuf>) -> Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1250., 760.])
            .with_min_inner_size([960., 540.])
            .with_icon(icons::window().unwrap_or_default()),
        ..Default::default()
    };
    eframe::run_native(
        "Bro Tools",
        options,
        Box::new(move |cc| {
            let mut style = (*cc.egui_ctx.style()).clone();
            style.visuals = egui::Visuals::dark();
            style.visuals.panel_fill = BG;
            style.visuals.widgets.inactive.bg_fill = C::from_rgb(47, 57, 69);
            style.visuals.selection.bg_fill = C::from_rgb(35, 104, 91);
            style.spacing.button_padding = vec2(11., 7.);
            style.spacing.item_spacing = vec2(7., 6.);
            cc.egui_ctx.set_style(style);
            let mut studio = Studio::default();
            if let Some(p) = path {
                studio.action(Action::Open(p));
            } else if recovery::available() {
                studio.status = "Autosaves available · Media → Recover autosave…".into();
            }
            Ok(Box::new(studio))
        }),
    )
    .map_err(|e| e.to_string().into())
}

fn openable() -> Vec<&'static str> {
    let mut all = vec!["brotools", "json", "mid", "midi", "wav", "bwf"];
    all.extend(brotools_session_import::FOREIGN);
    all
}
/// Ask only when the session cannot be opened faithfully without an answer.
fn open_foreign(path: &std::path::Path) -> Result<brotools_session_import::Opened> {
    use brotools_session_import::Trouble;
    let mut choices = brotools_session_import::Choices::default();
    loop {
        let error = match brotools_session_import::open(path, &choices) {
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
            Some(Trouble::Takes(why)) => {
                let answer = rfd::MessageDialog::new()
                    .set_title("Alternate takes unavailable")
                    .set_description(format!(
                        "{why}\n\nOpen the main playlists only? Choose No to pick another audio folder."
                    ))
                    .set_buttons(rfd::MessageButtons::YesNoCancel)
                    .show();
                match answer {
                    rfd::MessageDialogResult::Yes => choices.main_only = true,
                    rfd::MessageDialogResult::No => {
                        let Some(folder) = FileDialog::new()
                            .set_title("Where is the audio?")
                            .pick_folder()
                        else {
                            return Err(error);
                        };
                        choices.audio = Some(folder);
                    }
                    _ => return Err(error),
                }
            }
            _ => return Err(error),
        }
    }
}

/// Loop, device, buffer and channels.
type Prepared = (
    Option<std::ops::Range<u64>>,
    Option<String>,
    Option<u32>,
    Option<audio_io::Pick>,
);
type WaveTile = Arc<Vec<[f32; 2]>>;
#[derive(Default)]
struct Studio {
    scan: Option<preflight::Scan>,
    preflight: Option<brotools_engine::WavBatch>,
    locations: Option<locations::Editor>,
    routes: Option<routes::Editor>,
    recovery: recovery::Recovery,
    collection: Option<media::Job>,
    io: audio_io::Setup,
    setup_open: bool,
    score: brotools_engine::midi::Score,
    /// Grid value used by the Grid mode.
    grid: brotools_engine::midi::Grid,
    view: mix::View,
    meters: mix::Meters,
    mode: tools::Mode,
    tool: tools::Tool,
    span: Option<tools::Span>,
    clipboard: Option<clipboard::Audio>,
    paste_target: Option<usize>,
    roll: Option<notes::Roll>,
    tempo: Option<tempo::Editor>,
    synth: Option<notes::SynthEditor>,
    gain_editor: Option<automation::GainEditor>,
    doc: Option<Session>,
    saved: Option<Session>,
    /// Opened from another format and never saved as a Bro Tools project.
    unsaved: bool,
    left_out: Vec<String>,
    left_out_open: bool,
    path: PathBuf,
    history: History,
    pool: MediaPool,
    peaks: Vec<Vec<WaveTile>>,
    recording: Option<record::Recording>,
    playback: Option<Playback>,
    /// The open stream waits with its echoes intact.
    paused: bool,
    /// Loop and device the open stream was prepared for.
    prepared: Prepared,
    retiring: Option<(Playback, Instant)>,
    transport_status: String,
    playback_warning: String,
    cycle: cycle::Cycle,
    cursor: u64,
    end: u64,
    selection: Option<(usize, usize)>,
    solo: Option<usize>,
    zoom: f32,
    scroll: f32,
    peak: f32,
    status: String,
    confirm_close: bool,
    close_cleanup_failed: bool,
    allow_close: bool,
    drag: Option<tools::Drag>,
    inspector: Option<ClipEdit>,
    mix_before: Option<Session>,
    rack: Option<plugins::Rack>,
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

enum Action {
    Edit(brotools_engine::Clip),
    Open(PathBuf),
    Import(Vec<PathBuf>, bool),
    Save(bool),
    RecoveryCopy,
    Bounce,
    Play,
    Stop,
    Undo(bool),
    Split,
    DuplicateTake(usize),
    ChooseTake(usize),
    CompTake(usize),
    Crossfade { batch: bool, linear: bool },
    Delete,
    ToggleClipMute,
    Copy(bool),
    Paste,
    Duplicate,
    Move(usize, usize, u64),
    Seek(u64),
    ClearRange,
    SeparateRange,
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
/// Automation takes over the dials while it is there.
fn pan_dials(ui: &mut egui::Ui, pan: &mut brotools_engine::Pan, moving: bool) {
    ui.horizontal(|ui| {
        if moving {
            ui.disable();
        }
        let mut dial = |at: &mut f32, name: &str| {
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
            ui.add(
                egui::DragValue::new(&mut value)
                    .range(-100..=100)
                    .clamp_existing_to_range(false)
                    .custom_formatter(shown)
                    .custom_parser(read),
            )
            .on_hover_text(name)
            .changed()
            .then(|| *at = value as f32 / 100.);
        };
        dial(
            &mut pan.left,
            if pan.right.is_some() {
                "Pan left side"
            } else {
                "Pan"
            },
        );
        if let Some(right) = &mut pan.right {
            dial(right, "Pan right side");
        }
        ui.label(if moving { "Pan •" } else { "Pan" });
    });
}

impl Studio {
    fn commit_pending_mix(&mut self) {
        if let Some(before) = self.mix_before.take()
            && Some(&before) != self.doc.as_ref()
        {
            self.history.record(before);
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
        self.doc != self.saved
    }
    fn action(&mut self, a: Action) {
        if let Err(e) = self.run(a) {
            self.status = format!("Error · {e}");
        }
    }
    fn mix(&mut self) {
        let mut current = true;
        if let (Some(play), Some(doc)) = (&self.playback, &self.doc) {
            for (i, t) in doc.tracks.iter().enumerate() {
                let mut level = t.clone();
                level.mute |= !t.routing.auxiliary && self.solo.is_some_and(|s| s != i);
                current &= play.mixer.set(i, &level);
            }
        }
        if !current {
            // The strip changed its kind of pan. Prepare again on the next play.
            self.end_playback("Stopped to change the pan");
        }
    }
    fn refresh(&mut self, doc: Session, path: PathBuf, mut pool: MediaPool) -> Result<()> {
        self.commit_pending_mix();
        // The plug-in window stays only while it still shows the same track.
        let name = |d: &Session, i: usize| Some((d.tracks.len(), d.tracks.get(i)?.name.clone()));
        let keep = self.rack.as_ref().is_some_and(|rack| {
            let old = self.doc.as_ref().and_then(|d| name(d, rack.track()));
            self.path == path && old.is_some() && old == name(&doc, rack.track())
        });
        let plan = doc.audition(&path, &mut pool)?;
        let end = plan.end();
        let score = plan.into_score();
        let mut peaks = Vec::new();
        for t in &doc.tracks {
            peaks.push(
                t.clips
                    .iter()
                    .map(|c| pool.peak_tile(&path, doc.sample_rate, c, 8192))
                    .collect::<Result<Vec<_>>>()?,
            );
        }
        self.end_playback("Stopped");
        self.score = score;
        self.peaks = peaks;
        self.pool = pool;
        self.path = path;
        self.doc = Some(doc);
        self.recovery.changed();
        self.end = end;
        self.cycle.resize(end);
        self.cursor = self.cursor.min(end);
        self.selection = None;
        self.paste_target = None;
        self.drag = None;
        self.span = None;
        self.inspector = None;
        self.mix_before = None;
        if !keep {
            self.rack = None;
        }
        self.solo = None;
        Ok(())
    }
    fn run(&mut self, a: Action) -> Result<()> {
        self.commit_pending_mix();
        match a {
            Action::DuplicateTake(i) | Action::ChooseTake(i) | Action::CompTake(i) => {
                let before = self.doc.clone().ok_or("open a session")?;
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
                        next.comp_take(
                            i,
                            self.cycle
                                .active()
                                .ok_or("enable a loop to define the comp range")?,
                        )?;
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
                if brotools_session_import::is_midi(&p) {
                    return self.add_midi(Some(p));
                }
                if ["wav", "bwf"]
                    .iter()
                    .any(|w| p.extension().is_some_and(|e| e.eq_ignore_ascii_case(w)))
                {
                    return self.run(Action::Import(vec![p], false));
                }
                if self.dirty() {
                    return Err("save changes before opening another project".into());
                }
                let snapshot = recovery::is_snapshot(&p);
                let foreign = brotools_session_import::is_foreign(&p);
                let mut unsaved = false;
                let mut note = String::new();
                let mut left_out = Vec::new();
                if foreign {
                    let opened = open_foreign(&p)?;
                    unsaved = !opened.saved;
                    note = opened.note;
                    left_out = opened.left_out;
                    self.refresh(opened.session, opened.project, MediaPool::default())?;
                } else {
                    let doc = Session::load(&p)?;
                    self.refresh(doc, p.clone(), MediaPool::default())?;
                }
                self.unsaved = unsaved;
                self.rack = None;
                // Tempo rounding alone does not warrant an interruption.
                self.left_out_open = left_out.iter().any(|l| !l.starts_with("MIDI can sit"));
                self.left_out = left_out;
                self.clipboard = None;
                self.cycle = cycle::Cycle::default();
                self.cycle.resize(self.end);
                self.playback_warning.clear();
                self.transport_status.clear();
                self.saved = if snapshot { None } else { self.doc.clone() };
                if !snapshot {
                    self.recovery.clean();
                }
                self.history = History::default();
                self.cursor = 0;
                self.zoom = 1.;
                self.scroll = 0.;
                self.status = if snapshot {
                    "Autosave opened · Save As to keep recovered edits".into()
                } else if foreign {
                    format!(
                        "Opened {} · {note}",
                        p.file_name().unwrap_or_default().to_string_lossy()
                    )
                } else {
                    "Project loaded".into()
                };
            }
            Action::Import(files, spot) => {
                if files.is_empty() {
                    return Ok(());
                }
                let path = if self.path.as_os_str().is_empty() {
                    std::env::current_dir()?.join("Untitled.brotools")
                } else {
                    self.path.clone()
                };
                if let Some(doc) = &self.doc {
                    self.pool.retain_referenced(&path, doc, &self.history);
                }
                let mut incoming = if spot {
                    Session::broadcast_stems(&path, &files)?
                } else {
                    Session::stems(&path, &files)?
                };
                let mut next = self.doc.clone().unwrap_or_else(|| Session {
                    version: 1,
                    locations: vec![],
                    minimum_frames: None,
                    sample_rate: incoming.sample_rate,
                    tracks: vec![],
                });
                if incoming.sample_rate != next.sample_rate {
                    return Err("match the session sample rate before import".into());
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
            }
            Action::Save(copy) => {
                let Some(doc) = &self.doc else { return Ok(()) };
                if !copy
                    && !self.unsaved
                    && let Some(old) = &self.saved
                {
                    let backup = doc.save_revision(&self.path, old, &mut self.pool)?;
                    self.status = format!("Saved · Previous version in {}", backup.display());
                } else {
                    let mut dialog =
                        FileDialog::new().add_filter("Bro Tools session", &["brotools", "json"]);
                    if self.unsaved
                        && let (Some(folder), Some(name)) =
                            (self.path.parent(), self.path.file_name())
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
                    if !path.extension().is_some_and(|e| {
                        e.eq_ignore_ascii_case("brotools") || e.eq_ignore_ascii_case("json")
                    }) {
                        return Err("save a native session with .brotools or .json".into());
                    }
                    let next = doc.rebase(&self.path, &path)?;
                    next.save_new_cached(&path, &mut self.pool)?;
                    self.clipboard = None;
                    self.path = path;
                    self.doc = Some(next);
                    self.history = History::default();
                    self.status =
                        "Saved new project · Undo history reset for new media paths".into();
                }
                self.saved = self.doc.clone();
                self.unsaved = false;
                self.recovery.clean();
            }
            Action::RecoveryCopy => {
                let Some(doc) = &self.doc else { return Ok(()) };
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
            Action::Bounce => {
                let Some(doc) = &self.doc else { return Ok(()) };
                if let Some(mut path) = FileDialog::new()
                    .add_filter("Float WAV", &["wav"])
                    .set_file_name("Mix.wav")
                    .save_file()
                {
                    if path.extension().is_none() {
                        path.set_extension("wav");
                    }
                    doc.compile(&self.path, &mut self.pool)?.bounce(&path)?;
                    self.status = format!("Exported full mix · {}", path.display());
                }
            }
            Action::Play => {
                if let Some(play) = &self.playback {
                    self.cursor = play.ctrl.cursor();
                    if !self.paused {
                        play.ctrl.command.store(PAUSE, SeqCst);
                        self.paused = true;
                        self.transport_status = "Paused".into();
                        return Ok(());
                    }
                    if self.prepared == self.setup() {
                        play.ctrl.command.store(PLAY, SeqCst);
                        self.paused = false;
                        self.transport_status = "Playing".into();
                        return Ok(());
                    }
                    // The loop or device changed, so prepare a new stream.
                    self.end_playback("Paused");
                }
                let Some(doc) = &self.doc else { return Ok(()) };
                if self.end == 0 {
                    return Ok(());
                }
                if self.cursor >= self.end {
                    self.cursor = 0;
                }
                let mut p = doc.metered(&self.path, &mut self.pool)?;
                self.meters.clear();
                p.set_loop(self.cycle.active())?;
                p.seek(self.cursor);
                if let Some(s) = self.solo {
                    let m = p.mixer();
                    for (i, t) in doc.tracks.iter().enumerate() {
                        if i != s && !t.routing.auxiliary {
                            let mut muted = t.clone();
                            muted.mute = true;
                            m.set(i, &muted);
                        }
                    }
                }
                self.retiring = None;
                self.playback = Some(output(
                    p,
                    self.io.output.as_deref(),
                    self.io.block,
                    self.io.output_pick,
                )?);
                self.paused = false;
                self.prepared = self.setup();
                self.transport_status = "Playing".into();
                self.playback_warning.clear();
            }
            Action::Stop => {
                self.end_playback("Stopped");
                self.cursor = 0;
                self.transport_status = "Stopped".into();
            }
            Action::Seek(frame) => {
                self.cursor = frame.min(self.end);
                if self.paused && self.prepared != self.setup() {
                    // This stream still folds positions into its old loop.
                    self.end_playback("Paused");
                }
                if let Some(p) = &self.playback {
                    p.ctrl.seek(self.cursor);
                }
            }
            Action::Undo(redo) => {
                let Some(mut doc) = self.doc.clone() else {
                    return Ok(());
                };
                let changed = if redo {
                    self.history.redo(&mut doc)
                } else {
                    self.history.undo(&mut doc)
                };
                if changed {
                    if let Err(err) =
                        self.refresh(doc.clone(), self.path.clone(), self.pool.clone())
                    {
                        if redo {
                            self.history.undo(&mut doc);
                        } else {
                            self.history.redo(&mut doc);
                        }
                        return Err(err);
                    }
                    self.status = if redo { "Redone" } else { "Undone" }.into();
                }
            }
            Action::ClearRange | Action::SeparateRange => {
                let before = self.doc.clone().ok_or("open a project")?;
                let span = self.span.clone().ok_or("select a range first")?;
                let mut next = before.clone();
                let tracks = next.linked(span.tracks());
                let clear = matches!(a, Action::ClearRange);
                let changed = if clear {
                    let close = self.mode == tools::Mode::Shuffle;
                    next.clear_range(&tracks, span.range(), close)?
                } else {
                    next.separate_range(&tracks, span.range())?
                };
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
                let audio = clipboard::Audio::range(doc, &span)?;
                if cut {
                    self.run(Action::ClearRange)?;
                    self.span = None;
                    self.cursor = range.start;
                    self.paste_target = Some(*span.tracks().start());
                }
                self.clipboard = Some(audio);
                self.status = if cut { "Cut range" } else { "Copied range" }.into();
            }
            Action::Copy(cut) => {
                let doc = self.doc.as_ref().ok_or("open a project")?;
                let (i, j) = self.selection.ok_or("choose a clip")?;
                let audio = clipboard::Audio::copy(doc, i, j)?;
                let at = doc.tracks[i].clips[j].start;
                if cut {
                    self.run(Action::Delete)?;
                    self.cursor = at;
                    self.paste_target = Some(i);
                }
                self.clipboard = Some(audio);
                self.status = if cut { "Cut clip" } else { "Copied clip" }.into();
            }
            Action::Paste | Action::Duplicate => {
                let before = self.doc.clone().ok_or("open a project")?;
                let mut next = before.clone();
                let again = matches!(a, Action::Duplicate) && self.ranged();
                let copied = match self.span.as_ref().filter(|_| again) {
                    Some(span) => Some(clipboard::Audio::range(&before, span)?),
                    None => None,
                };
                let held = match a {
                    Action::Duplicate => copied.as_ref(),
                    _ => self.clipboard.as_ref(),
                };
                if let Some(audio) = held.filter(|a| a.is_range()) {
                    let (track, at) = match &self.span {
                        Some(span) if again => (*span.tracks().start(), span.range().end),
                        Some(span) => (*span.tracks().start(), span.range().start),
                        None => {
                            let chosen = self.selection.map(|(i, _)| i).or(self.paste_target);
                            (chosen.ok_or("click the target lane first")?, self.cursor)
                        }
                    };
                    let span = audio.replace(&mut next, track, at)?;
                    self.refresh(next, self.path.clone(), self.pool.clone())?;
                    self.history.record(before);
                    self.cursor = span.range().start;
                    self.paste_target = Some(track);
                    self.span = Some(span);
                    self.status = "Pasted range".into();
                    return Ok(());
                }
                let chosen = if matches!(a, Action::Duplicate) {
                    let (i, j) = self.selection.ok_or("select a clip to duplicate")?;
                    let audio = clipboard::Audio::copy(&before, i, j)?;
                    let source = &before.tracks[i].clips[j];
                    let at = source
                        .start
                        .checked_add(source.frames)
                        .ok_or("timeline overflow")?;
                    audio.paste(&mut next, i, at)?
                } else {
                    let i = self
                        .selection
                        .map(|(i, _)| i)
                        .or(self.paste_target)
                        .ok_or("click the target lane first")?;
                    self.clipboard
                        .as_ref()
                        .ok_or("copy an audio clip first")?
                        .paste(&mut next, i, self.cursor)?
                };
                let clip = &next.tracks[chosen.0].clips[chosen.1];
                let end = clip
                    .start
                    .checked_add(clip.frames)
                    .ok_or("paste overflow")?;
                self.refresh(next, self.path.clone(), self.pool.clone())?;
                self.history.record(before);
                self.cursor = end;
                self.selection = Some(chosen);
                self.status = "Inserted audio reference · Overlaps sum".into();
            }
            edit => {
                let Some(mut next) = self.doc.clone() else {
                    return Ok(());
                };
                let (source, j) = match &edit {
                    Action::Move(track, clip, _) => (*track, *clip),
                    _ => self.selection.ok_or("select a clip first")?,
                };
                let members = clip_members(&next, source, j)?;
                let original = next.tracks[source].clips[j].clone();
                for i in members {
                    match &edit {
                        Action::Edit(clip) => {
                            next.tracks[i].clips[j] = if i == source {
                                clip.clone()
                            } else {
                                paired_edit(&original, clip, &next.tracks[i].clips[j])?
                            };
                        }
                        Action::Split => next.split(i, j, self.cursor)?,
                        Action::Crossfade { batch, linear } => {
                            let (batch, linear) = (*batch, *linear);
                            use brotools_engine::FadeShape;
                            let track = &mut next.tracks[i];
                            let selected = &track.clips[j];
                            if !batch
                                && !(selected.start..selected.start + selected.frames)
                                    .contains(&self.cursor)
                            {
                                return Err("place the cursor in the selected clip overlap".into());
                            }
                            let shape = if linear {
                                FadeShape::Linear
                            } else {
                                FadeShape::EqualPower
                            };
                            track.crossfade((!batch).then_some(self.cursor), shape)?;
                        }
                        Action::ToggleClipMute => {
                            let clip = &mut next.tracks[i].clips[j];
                            clip.muted = !original.muted;
                        }
                        Action::Delete => {
                            if self.mode == tools::Mode::Shuffle {
                                next.tracks[i].shuffle_delete(j)?;
                            } else {
                                next.tracks[i].clips.remove(j);
                            }
                        }
                        Action::Move(_, _, start) => {
                            next.tracks[i].clips[j].start = *start;
                        }
                        _ => unreachable!(),
                    }
                }
                let previous = self.doc.clone().unwrap();
                self.refresh(next, self.path.clone(), self.pool.clone())?;
                self.history.record(previous);
                self.status = "Timeline edited · Source audio unchanged".into();
            }
        }
        Ok(())
    }
    fn setup(&self) -> Prepared {
        (
            self.cycle.active(),
            self.io.output.clone(),
            self.io.block,
            self.io.output_pick,
        )
    }
    fn end_playback(&mut self, reason: &str) {
        self.paused = false;
        if let Some(p) = self.playback.take() {
            self.playback_warning = p.ctrl.notices.summary();
            if !p.ctrl.failed.load(Relaxed) && !p.ctrl.done.load(Relaxed) {
                p.ctrl.retire.store(true, Relaxed);
                self.retiring = Some((p, Instant::now()));
            }
            self.transport_status = reason.into();
        }
    }
    fn poll_playback(&mut self, ctx: &egui::Context) {
        let strips = self.doc.as_ref().map_or(0, |d| d.tracks.len());
        let mixer = self.playback.as_ref().map(|p| &p.mixer);
        self.meters.listen(mixer, strips);
        if let Some(p) = &self.playback {
            self.cursor = p.ctrl.cursor();
            self.peak = (self.peak * 0.90).max(f32::from_bits(p.ctrl.peak.swap(0, Relaxed) as u32));
            if p.ctrl.failed.load(Relaxed) {
                self.end_playback("Output stream error");
            } else if p.ctrl.done.load(Relaxed) {
                let reason = if p.ctrl.requested_seek().is_some() {
                    "Stopped at seek target"
                } else {
                    "End of session"
                };
                self.end_playback(reason);
            }
            ctx.request_repaint_after(Duration::from_millis(16));
        } else {
            self.peak = 0.;
        }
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
    /// The part of the selection that lies inside the session.
    fn loopable(&self) -> Option<std::ops::Range<u64>> {
        let range = self.span.as_ref()?.range();
        let range = range.start..range.end.min(self.end);
        (!range.is_empty()).then_some(range)
    }
    fn ranged(&self) -> bool {
        self.span.as_ref().is_some_and(|s| !s.range().is_empty())
    }
    fn shortcuts(&mut self, ctx: &egui::Context) {
        if !ctx.wants_keyboard_input() {
            if ctx.input(|i| i.modifiers.is_none() && i.key_pressed(egui::Key::M)) {
                self.drop_marker();
                return;
            }
            if ctx.input(|i| i.modifiers.is_none() && i.key_pressed(egui::Key::L)) {
                self.open_locations();
                return;
            }
            if ctx.input(|i| i.modifiers.is_none() && i.key_pressed(egui::Key::R)) {
                self.open_routes();
                return;
            }
            for (mode, _, _, key) in tools::Mode::ALL {
                if ctx.input(|i| i.modifiers.is_none() && i.key_pressed(key)) {
                    self.mode = mode;
                }
            }
            for (tool, _, _, key) in tools::Tool::ALL {
                if ctx.input(|i| i.modifiers.is_none() && i.key_pressed(key)) {
                    self.tool = tool;
                }
            }
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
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
                let copies = matches!(cmd, Action::Copy(_));
                match self.run(cmd) {
                    Ok(()) if copies => ctx.copy_text("Bro Tools timeline clip".to_owned()),
                    Ok(()) => {}
                    Err(e) => self.status = format!("Error · {e}"),
                }
                return;
            }
            let action = ctx.input(|i| {
                use egui::Key;
                if i.key_pressed(Key::Space) {
                    Some(Action::Play)
                } else if i.key_pressed(Key::Home) {
                    Some(Action::Stop)
                } else if i.modifiers.command && i.key_pressed(Key::C) {
                    Some(Action::Copy(false))
                } else if i.modifiers.command && i.key_pressed(Key::X) {
                    Some(Action::Copy(true))
                } else if i.modifiers.command && i.key_pressed(Key::V) {
                    Some(Action::Paste)
                } else if i.modifiers.command && i.key_pressed(Key::D) {
                    Some(Action::Duplicate)
                } else if i.modifiers.command && i.key_pressed(Key::Z) {
                    Some(Action::Undo(i.modifiers.shift))
                } else if i.modifiers.command && i.key_pressed(Key::S) {
                    Some(Action::Save(i.modifiers.shift))
                } else if !i.modifiers.command && i.key_pressed(Key::X) {
                    Some(Action::Crossfade {
                        batch: i.modifiers.alt,
                        linear: i.modifiers.shift,
                    })
                } else if i.key_pressed(Key::T) && !i.modifiers.command {
                    self.selection.map(|(track, _)| {
                        if i.modifiers.alt {
                            Action::CompTake(track)
                        } else if i.modifiers.shift {
                            Action::DuplicateTake(track)
                        } else {
                            Action::ChooseTake(track)
                        }
                    })
                } else if i.modifiers.is_none() && i.key_pressed(Key::U) {
                    Some(Action::ToggleClipMute)
                } else if i.key_pressed(Key::B) || i.modifiers.command && i.key_pressed(Key::E) {
                    Some(self.separation())
                } else if i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace) {
                    Some(self.deletion())
                } else {
                    None
                }
            });
            if let Some(a) = action {
                self.action(a);
            }
        }
    }
}

impl Studio {
    fn begin_take(&mut self, passes: Option<record::Passes>) -> Result<()> {
        let Some(mut path) = FileDialog::new()
            .set_title("Record from selected input to a new WAV file")
            .add_filter("WAV", &["wav"])
            .set_file_name("Take.wav")
            .save_file()
        else {
            return Ok(());
        };
        if path.extension().is_none() {
            path.set_extension("wav");
        }
        if !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("wav"))
        {
            return Err("use a WAV filename".into());
        }
        if let Some(doc) = &self.doc {
            self.history.verify_take_path(&self.path, doc, &path)?;
            doc.compile(&self.path, &mut self.pool)?;
            self.pool.retain_referenced(&self.path, doc, &self.history);
        }
        self.end_playback("Stopped");
        self.recording = Some(record::Recording::begin(
            path,
            self.doc.as_ref().map(|s| s.sample_rate),
            if passes.is_some() {
                self.cycle.active().ok_or("enable a playback loop")?.start
            } else {
                self.cursor
            },
            &self.io,
            passes,
        )?);
        Ok(())
    }
    fn finish_take(&mut self) -> Result<()> {
        let Some(take) = self.recording.take() else {
            return Ok(());
        };
        let take = take.finish()?;
        self.place_or_recover(&take)
    }
    fn place_or_recover(&mut self, take: &record::Take) -> Result<()> {
        let result = if take.partial {
            Err("interrupted capture".into())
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
        self.refresh(next, project, self.pool.clone())?;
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
    fn import(&mut self, spot: bool) {
        if let Some(files) = FileDialog::new()
            .add_filter("WAV audio", &["wav", "bwf"])
            .pick_files()
        {
            self.action(Action::Import(files, spot));
        }
    }
    fn bar(&mut self, ui: &mut egui::Ui) {
        if ui.available_width() < 1100. {
            ui.spacing_mut().button_padding.x = 5.;
            ui.spacing_mut().item_spacing.x = 4.;
        }
        let hz = self.doc.as_ref().map_or(48000, |d| d.sample_rate);
        ui.horizontal(|ui| {
            ui.label(RichText::new("BRO TOOLS").size(19.).strong().color(ACCENT));
            ui.separator();
            if ui.add(icons::button(ui, "open", "Open", None)).clicked() {
                self.open();
            }
            self.midi_menu(ui);
            if ui
                .add(icons::button(ui, "audio-io", "Audio I/O", None))
                .clicked()
            {
                self.setup_open = true;
                self.io.scan();
            }
            if ui
                .add(icons::button(ui, "import", "Import WAV", None))
                .clicked()
            {
                self.import(false);
            }
            if ui
                .add(icons::button(ui, "waveform", "Spot BWF", None))
                .on_hover_text(
                    "Place complete files at their embedded time of day, including leading silence",
                )
                .clicked()
            {
                self.import(true);
            }
            self.media_menu(ui);
            if ui
                .add_enabled(
                    self.doc.is_some(),
                    icons::button(ui, "routing", "Routing", None),
                )
                .on_hover_text("R · Outputs, auxiliaries and sends")
                .clicked()
            {
                self.open_routes();
            }
            ui.add_enabled_ui(self.doc.is_some(), |ui| {
                if ui.add(icons::button(ui, "save", "Save", None)).clicked() {
                    self.action(Action::Save(false));
                }
                if ui
                    .add(icons::button(ui, "save-as", "Save as", None))
                    .clicked()
                {
                    self.action(Action::Save(true));
                }
                if ui
                    .add(icons::button(ui, "bounce", "Bounce WAV", None))
                    .on_hover_text("Full mix · Solo is monitor only")
                    .clicked()
                {
                    self.action(Action::Bounce);
                }
            });
            ui.separator();
            let name = if self.saved.is_none() {
                "Untitled"
            } else {
                self.path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Session")
            };
            ui.label(
                RichText::new(format!(
                    "{name}{}{}",
                    if self.unsaved {
                        " · not saved yet"
                    } else {
                        ""
                    },
                    if self.dirty() { "  *" } else { "" }
                ))
                .strong(),
            );
        });
        ui.separator();
        ui.horizontal(|ui| {
            let playing = self.playback.is_some() && !self.paused;
            if ui
                .add(icons::button(
                    ui,
                    "record",
                    RichText::new("Record").color(C::LIGHT_RED),
                    Some(C::LIGHT_RED),
                ))
                .on_hover_text("Record a new take at cursor · selected input · playback stops")
                .clicked()
                && let Err(e) = self.begin_take(None)
            {
                self.status = format!("Error · {e}");
            }
            if ui
                .add(
                    icons::button(
                        ui,
                        if playing { "pause" } else { "play" },
                        RichText::new(if playing { "Pause" } else { "Play" })
                            .color(BG)
                            .strong(),
                        Some(BG),
                    )
                    .fill(ACCENT)
                    .min_size(vec2(70., 32.)),
                )
                .on_hover_text("Space")
                .clicked()
            {
                self.action(Action::Play);
            }
            if ui
                .add(icons::button(ui, "stop", "Stop", None))
                .on_hover_text("Home")
                .clicked()
            {
                self.action(Action::Stop);
            }
            self.cycle.controls(ui, self.end, self.cursor, playing);
            if ui
                .add_enabled(
                    self.doc.is_some(),
                    icons::button(ui, "marker", "Cues", None),
                )
                .on_hover_text("M · drop a marker   L · memory locations")
                .clicked()
            {
                self.open_locations();
            }
            ui.label(
                RichText::new(clock(self.cursor, hz))
                    .monospace()
                    .size(25.)
                    .color(ACCENT),
            );
            ui.separator();
            if ui.add(icons::button(ui, "undo", "Undo", None)).clicked() {
                self.action(Action::Undo(false));
            }
            if ui.add(icons::button(ui, "redo", "Redo", None)).clicked() {
                self.action(Action::Undo(true));
            }
            if ui
                .add(icons::button(ui, "split", "Split", None))
                .on_hover_text("B · split at cursor")
                .clicked()
            {
                self.action(self.separation());
            }
            ui.menu_button("Fades", |ui| {
                for (label, batch, linear) in [
                    ("Equal power at cursor · X", false, false),
                    ("Linear at cursor · Shift X", false, true),
                    ("Equal power on track · Alt X", true, false),
                    ("Linear on track · Alt Shift X", true, true),
                ] {
                    if ui
                        .add_enabled(self.selection.is_some(), egui::Button::new(label))
                        .clicked()
                    {
                        ui.close();
                        self.action(Action::Crossfade { batch, linear });
                    }
                }
                ui.label("Replaces inner ramps of overlapping clips.");
            });
            if ui.button("Delete").clicked() {
                self.action(self.deletion());
            }
            ui.separator();
            if ui.button("−").clicked() {
                self.zoom = (self.zoom / 2.).max(1.);
            }
            if ui.button("+").clicked() {
                self.zoom = (self.zoom * 2.).min(128.);
            }
            if ui.button("Fit").clicked() {
                self.zoom = 1.;
                self.scroll = 0.;
            }
            ui.label(format!("{}×", self.zoom as u32));
            ui.separator();
            ui.label(RichText::new("OUT").color(DIM));
            let (r, _) = ui.allocate_exact_size(
                vec2(ui.available_width().clamp(60., 200.), 10.),
                egui::Sense::hover(),
            );
            ui.painter().rect_filled(r, 3., PANEL);
            let level = (1. + self.peak.log10() / 3.).clamp(0., 1.);
            ui.painter().rect_filled(
                Rect::from_min_size(r.min, vec2(r.width() * level, 10.)),
                3.,
                if self.peak >= 1. {
                    C::LIGHT_RED
                } else {
                    ACCENT
                },
            );
        });
    }
    /// Edit modes, grid value and tools, the way they sit above the tracks.
    fn edit_bar(&mut self, ui: &mut egui::Ui) {
        use brotools_engine::midi::Grid;
        ui.horizontal_wrapped(|ui| {
            self.view_switch(ui);
            ui.separator();
            for (mode, name, help, _) in tools::Mode::ALL {
                let pick = ui.selectable_label(self.mode == mode, name);
                if pick.on_hover_text(help).clicked() {
                    self.mode = mode;
                }
            }
            let mut grid = match self.grid {
                Grid::Slip => Grid::Quarter,
                other => other,
            };
            let values = [
                (Grid::Quarter, "1/4 note"),
                (Grid::Eighth, "1/8 note"),
                (Grid::EighthTriplet, "1/8 triplet"),
                (Grid::Sixteenth, "1/16 note"),
                (Grid::ThirtySecond, "1/32 note"),
            ];
            let mut known = values.iter();
            let shown = known.find(|v| v.0 == grid).map_or("Samples", |v| v.1);
            egui::ComboBox::from_id_salt("grid value")
                .width(100.)
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    ui.label(if self.score.has_clock() {
                        "Follows the tempo map"
                    } else {
                        "120 BPM until there is a tempo map"
                    });
                    for (value, name) in values {
                        ui.selectable_value(&mut grid, value, name);
                    }
                    let samples = matches!(grid, Grid::Samples(_));
                    if ui.selectable_label(samples, "Samples").clicked() {
                        grid = Grid::Samples(100);
                    }
                })
                .response
                .on_hover_text("Grid value · Hold Shift to move freely in Grid mode");
            if let Grid::Samples(step) = &mut grid {
                ui.add(egui::DragValue::new(step).range(1..=u32::MAX));
            }
            self.grid = grid;
            ui.separator();
            for (tool, name, help, _) in tools::Tool::ALL {
                let pick = ui.selectable_label(self.tool == tool, name);
                if pick.on_hover_text(help).clicked() {
                    self.tool = tool;
                }
            }
            ui.separator();
            ui.menu_button("Edit", |ui| {
                for (name, action) in [
                    ("Cut · Ctrl/Cmd X", Action::Copy(true)),
                    ("Copy · Ctrl/Cmd C", Action::Copy(false)),
                    ("Paste at cursor · Ctrl/Cmd V", Action::Paste),
                    ("Duplicate after clip · Ctrl/Cmd D", Action::Duplicate),
                    ("Separate · B", self.separation()),
                    ("Clear · Delete", self.deletion()),
                ] {
                    if ui.button(name).clicked() {
                        ui.close();
                        self.action(action);
                    }
                }
            });
            let hz = self.doc.as_ref().map_or(48_000, |d| d.sample_rate);
            // Always here, so a new selection never moves the tracks below it.
            let range = self
                .span
                .as_ref()
                .map_or(self.cursor..self.cursor, tools::Span::range);
            ui.separator();
            let parts = [
                ("Start", range.start),
                ("End", range.end),
                ("Length", range.end - range.start),
            ];
            for (name, at) in parts {
                ui.label(RichText::new(name).color(DIM));
                ui.monospace(clock(at, hz));
            }
            let playing = self.playback.is_some() && !self.paused;
            let button = egui::Button::new("Loop selection");
            let range = self.loopable();
            if ui
                .add_enabled(!playing && range.is_some(), button)
                .clicked()
            {
                self.cycle.recall(range);
            }
        });
    }
    fn timeline(&mut self, ui: &mut egui::Ui) {
        let Some(doc) = &mut self.doc else {
            ui.add_space(ui.available_height() * 0.3);
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new("Bros before Pros")
                        .size(18.)
                        .italics()
                        .color(ACCENT),
                );
                ui.label(RichText::new("Start a session").size(32.).strong());
                ui.label(
                    RichText::new(
                        "Drop WAV or MIDI files here, or open a Bro Tools or Pro Tools session.",
                    )
                    .size(16.)
                    .color(DIM),
                );
                ui.add_space(12.);
                if ui
                    .button(RichText::new("Import WAV files").size(17.))
                    .clicked()
                {
                    self.import(false);
                }
                if ui.button("Open session").clicked() {
                    self.open();
                }
            });
            return;
        };
        let visible = self.end.max(1) as f64 / self.zoom as f64;
        let width = ui.available_width() - HEADER - 18.;
        let scale = width as f64 / visible;
        self.scroll = self.scroll.clamp(0., 1.);
        if self.zoom > 1. {
            ui.horizontal(|ui| {
                ui.label("View");
                ui.add_sized(
                    [width, 18.],
                    egui::Slider::new(&mut self.scroll, 0.0..=1.).show_value(false),
                );
            });
        }
        let start = (self.end as f64 - visible).max(0.) * self.scroll as f64;
        let (r, response) =
            ui.allocate_exact_size(vec2(width + HEADER, 32.), egui::Sense::click_and_drag());
        let left = r.left() + HEADER;
        let x = |frame: u64| left + ((frame as f64 - start) * scale) as f32;
        let frame = |x: f32| (start + f64::from(x - left) / scale).round().max(0.) as u64;
        let free = self.mode != tools::Mode::Grid || ui.input(|i| i.modifiers.shift);
        let grid = match self.grid {
            _ if free => brotools_engine::midi::Grid::Slip,
            brotools_engine::midi::Grid::Slip => brotools_engine::midi::Grid::Quarter,
            value => value,
        };
        let sample_rate = doc.sample_rate;
        let snap = |sample| self.score.snap(sample, sample_rate, grid);
        let pointer_frame = |at| snap(frame(at));
        let mut action = None;
        let mut mix_changed = false;
        let p = ui.painter();
        p.text(
            r.left_center() + vec2(9., 0.),
            Align2::LEFT_CENTER,
            format!("EDIT   /   TRACKS   {}", doc.tracks.len()),
            FontId::monospace(12.),
            DIM,
        );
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
        let mut divisions = Vec::new();
        if grid != brotools_engine::midi::Grid::Slip && scale > 0. {
            let mut point = left;
            // Bound work by visible pixels even on long, heavily zoomed-out projects.
            while point <= r.right() && divisions.len() < 512 {
                let tx = x(pointer_frame(point));
                if tx >= left
                    && tx <= r.right()
                    && divisions.last().is_none_or(|last| tx - last >= 7.)
                {
                    divisions.push(tx);
                    p.vline(
                        tx,
                        r.y_range(),
                        Stroke::new(1_f32, ACCENT.gamma_multiply(0.65)),
                    );
                }
                point += 7.;
            }
        }
        let ticks = (width / 120.).floor().max(2.) as usize;
        for i in 0..ticks {
            let tx = left + i as f32 * width / ticks as f32;
            p.text(
                pos2(tx + 5., r.center().y),
                Align2::LEFT_CENTER,
                clock(frame(tx), doc.sample_rate),
                FontId::monospace(11.),
                DIM,
            );
        }
        for (at, name) in self
            .score
            .cues
            .iter()
            .map(|c| (c.frame, &c.name))
            .chain(doc.locations.iter().map(|l| (l.start, &l.name)))
        {
            let pos = x(at);
            if pos >= left && pos <= r.right() {
                let mark = Rect::from_min_size(pos2(pos, r.top()), vec2(10., 8.));
                p.rect_filled(mark, 2., ACCENT);
                p.text(
                    mark.right_top() + vec2(3., 0.),
                    Align2::LEFT_TOP,
                    name,
                    FontId::monospace(10.),
                    ACCENT,
                );
                if response.clicked()
                    && response
                        .interact_pointer_pos()
                        .is_some_and(|pt| mark.contains(pt))
                {
                    action = Some(Action::Seek(at));
                }
            }
        }
        if action.is_none()
            && response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
            && pos.x >= left
        {
            self.span = None;
            action = Some(Action::Seek(pointer_frame(pos.x)));
        }
        // Dragging along the ruler selects that time on every track.
        let last = doc.tracks.len().saturating_sub(1);
        if let Some(pos) = response
            .interact_pointer_pos()
            .filter(|_| last < doc.tracks.len())
        {
            if response.drag_started()
                && let Some(from) = ui.input(|i| i.pointer.press_origin())
                && from.x >= left
            {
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
        let mut spot = None;
        let (pointer, alt) = ui.input(|i| (i.pointer.latest_pos(), i.modifiers.alt));
        let mut under = None;
        let mut previous = None;
        let mut rack = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for i in 0..doc.tracks.len() {
                    let color = PALETTE[i % PALETTE.len()];
                    let (row, _) =
                        ui.allocate_exact_size(vec2(width + HEADER, ROW), egui::Sense::hover());
                    if !ui.is_rect_visible(row) {
                        continue;
                    }
                    let lane = Rect::from_min_max(pos2(left, row.top()), row.max);
                    let p = ui.painter_at(lane);
                    p.rect_filled(
                        lane,
                        3.,
                        if i % 2 == 0 {
                            C::from_rgb(26, 32, 41)
                        } else {
                            C::from_rgb(23, 29, 37)
                        },
                    );
                    for &tx in &divisions {
                        p.vline(
                            tx,
                            lane.y_range(),
                            Stroke::new(1_f32, ACCENT.gamma_multiply(0.24)),
                        );
                    }
                    for k in 0..ticks {
                        let tx = left + k as f32 * width / ticks as f32;
                        p.vline(tx, lane.y_range(), Stroke::new(1_f32, C::from_gray(51)));
                    }
                    let header = Rect::from_min_max(row.min, pos2(left - 5., row.bottom()));
                    ui.painter().rect_filled(header, 4., PANEL);
                    ui.painter().rect_filled(
                        Rect::from_min_size(header.min, vec2(4., ROW)),
                        2.,
                        color,
                    );
                    let mut controls = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(header.shrink2(vec2(11., 6.)))
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                    );
                    controls.set_clip_rect(header.intersect(ui.clip_rect()));
                    controls.spacing_mut().button_padding = vec2(6., 3.);
                    controls.spacing_mut().slider_width = 110.;
                    controls.spacing_mut().item_spacing.y = 3.;
                    let t = &doc.tracks[i];
                    let mut gain = t.gain;
                    let mut bal = t.balance;
                    let mut pan = t.pan;
                    let mut mute = t.mute;
                    controls.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("{:02}", i + 1))
                                .monospace()
                                .color(color),
                        );
                        if ui
                            .selectable_label(mute, "M")
                            .on_hover_text("Mute")
                            .clicked()
                        {
                            mute = !mute;
                        }
                        if t.routing.auxiliary {
                            ui.colored_label(ACCENT, "AUX");
                        } else if ui
                            .selectable_label(self.solo == Some(i), "S")
                            .on_hover_text("Solo monitor")
                            .clicked()
                        {
                            self.solo = if self.solo == Some(i) { None } else { Some(i) };
                            mix_changed = true;
                        }
                        if !t.routing.auxiliary && t.midi.is_none() {
                            ui.menu_button("T", |ui| {
                                ui.strong(&t.name);
                                if ui.button("Duplicate as muted take").clicked() {
                                    action = Some(Action::DuplicateTake(i));
                                    ui.close();
                                }
                                if let Some(take) = t.take {
                                    if ui.button("Play this take exclusively in group").clicked() {
                                        action = Some(Action::ChooseTake(i));
                                        ui.close();
                                    }
                                    if take.lane != 0
                                        && ui
                                            .add_enabled(
                                                self.cycle.enabled,
                                                egui::Button::new("Copy loop to main"),
                                            )
                                            .on_hover_text("Replace the main range, including gaps")
                                            .clicked()
                                    {
                                        action = Some(Action::CompTake(i));
                                        ui.close();
                                    }
                                }
                            })
                            .response
                            .on_hover_text("Takes and comping");
                        }
                        ui.add(egui::Label::new(RichText::new(&t.name).strong()).truncate())
                            .on_hover_text(&t.name);
                    });
                    controls.add(
                        egui::Slider::new(&mut gain, 0.0..=4.0)
                            .text("Gain")
                            .clamping(egui::SliderClamping::Edits)
                            .fixed_decimals(2),
                    );
                    match &mut pan {
                        Some(pan) => pan_dials(&mut controls, pan, !t.pan_points.is_empty()),
                        None => {
                            controls.add(
                                egui::Slider::new(&mut bal, -1.0..=1.0)
                                    .text("Pan")
                                    .clamping(egui::SliderClamping::Edits)
                                    .fixed_decimals(2),
                            );
                        }
                    }
                    if (gain, bal, pan, mute) != (t.gain, t.balance, t.pan, t.mute) {
                        if self.mix_before.is_none() && previous.is_none() {
                            previous = Some(doc.clone());
                        }
                        let track = &mut doc.tracks[i];
                        track.gain = gain;
                        track.balance = bal;
                        track.pan = pan;
                        track.mute = mute;
                        self.recovery.changed();
                        mix_changed = true;
                    }
                    if pointer.is_some_and(|p| row.y_range().contains(p.y)) {
                        under = Some(i);
                    }
                    let touch = ui.interact(
                        lane,
                        ui.id().with(("lane", i)),
                        egui::Sense::click_and_drag(),
                    );
                    let track = &doc.tracks[i];
                    controls.horizontal(|ui| {
                        if let Some(m) = &track.midi
                            && ui.button("Piano roll").clicked()
                        {
                            self.roll = Some(notes::Roll::new(i, m.ppq));
                            self.selection = None;
                        }
                        let label = if track.gain_points.is_empty() {
                            "Automate"
                        } else {
                            "Gain curve •"
                        };
                        if ui
                            .button(label)
                            .on_hover_text("Edit track gain automation")
                            .clicked()
                        {
                            self.gain_editor =
                                Some(automation::GainEditor::new(i, &track.gain_points));
                        }
                        let label = match track.inserts.len() {
                            0 => "Plug-ins".to_owned(),
                            n => format!("Plug-ins {n}"),
                        };
                        if ui.button(label).on_hover_text("Track inserts").clicked() {
                            rack = Some(i);
                        }
                    });
                    if let Some(m) = &track.midi {
                        let notes = &self.score.notes[i];
                        let low = notes.iter().map(|n| n.key).min().unwrap_or(48);
                        let high = notes.iter().map(|n| n.key).max().unwrap_or(72);
                        let dy = ((ROW - 18.) / f32::from(high - low + 1)).min(10.);
                        for n in notes {
                            let box_ = Rect::from_min_max(
                                pos2(
                                    x(n.start),
                                    row.center().y
                                        + (f32::from(high)
                                            - f32::from(n.key)
                                            - f32::from(high - low) * 0.5)
                                            * dy,
                                ),
                                pos2(
                                    x(n.stop).max(x(n.start) + 2.),
                                    row.center().y
                                        + (f32::from(high)
                                            - f32::from(n.key)
                                            - f32::from(high - low) * 0.5)
                                            * dy
                                        + dy.max(2.)
                                        - 0.5,
                                ),
                            );
                            if box_.intersects(lane) {
                                p.rect_filled(
                                    box_,
                                    1.,
                                    color.gamma_multiply(0.4 + f32::from(n.velocity) / 210.),
                                );
                            }
                        }
                        if notes.is_empty() {
                            p.text(
                                lane.left_center() + vec2(10., 0.),
                                Align2::LEFT_CENTER,
                                format!("MIDI · {} events · {} PPQ", m.events.len(), m.ppq),
                                FontId::monospace(12.),
                                DIM,
                            );
                        }
                    }
                    let place = |clip: &brotools_engine::Clip| {
                        let x1 = x(clip.start);
                        let x2 = x(clip.start + clip.frames).max(x1 + 1.);
                        Rect::from_min_max(pos2(x1, row.top() + 3.), pos2(x2, row.bottom() - 3.))
                    };
                    // The clip drawn last lies on top.
                    let find = |at: egui::Pos2| {
                        let clips = track.clips.iter().enumerate().rev();
                        clips
                            .map(|(j, c)| (j, place(c)))
                            .find(|(_, r)| r.contains(at))
                    };
                    if let Some(at) = touch.hover_pos()
                        && self.drag.is_none()
                    {
                        let hit = find(at);
                        let zone = tools::zone(self.tool, hit.map(|h| h.1), at);
                        ui.ctx().set_cursor_icon(zone.cursor());
                    }
                    let pressed = ui.input(|i| i.pointer.press_origin());
                    if touch.drag_started()
                        && let Some(from) = pressed
                    {
                        let hit = find(from);
                        let zone = tools::zone(self.tool, hit.map(|h| h.1), from);
                        self.paste_target = Some(i);
                        self.selection = hit.map(|h| (i, h.0));
                        self.span = None;
                        self.drag = match (zone, hit) {
                            (tools::Zone::Zoom, _) => None,
                            (tools::Zone::Grab, Some((j, _))) => Some(tools::Drag::Move {
                                track: i,
                                clip: j,
                                from: track.clips[j].start,
                                hold: from.x,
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
                        && let Some(at) = touch.interact_pointer_pos()
                    {
                        let hit = find(at);
                        let zone = tools::zone(self.tool, hit.map(|h| h.1), at);
                        self.paste_target = Some(i);
                        self.span = None;
                        if zone == tools::Zone::Zoom {
                            zoom_to = Some((frame(at.x), if alt { 0.5 } else { 2. }));
                        } else {
                            self.selection = hit.map(|h| (i, h.0));
                            action = Some(Action::Seek(pointer_frame(at.x)));
                            if self.mode == tools::Mode::Spot && zone == tools::Zone::Grab {
                                spot = self.selection;
                            }
                        }
                    }
                    if touch.double_clicked() && self.tool != tools::Tool::Zoom {
                        spot = touch
                            .interact_pointer_pos()
                            .and_then(find)
                            .map(|h| (i, h.0));
                    }
                    for (j, clip) in track.clips.iter().enumerate() {
                        let selected = self.selection == Some((i, j));
                        let whole = place(clip);
                        let (x1, x2) = (whole.left(), whole.right());
                        let rect = whole.intersect(lane);
                        if !rect.is_positive() {
                            continue;
                        }
                        let muted = clip.muted || track.mute || self.solo.is_some_and(|s| s != i);
                        let tint = if muted { DIM } else { color };
                        p.rect_filled(
                            rect,
                            4.,
                            tint.gamma_multiply(if selected { 0.43 } else { 0.22 }),
                        );
                        p.rect_stroke(
                            rect,
                            4.,
                            Stroke::new(
                                if selected { 2. } else { 1_f32 },
                                if selected { C::WHITE } else { tint },
                            ),
                            egui::StrokeKind::Inside,
                        );
                        let cp = p.with_clip_rect(rect.shrink(1.));
                        cp.text(
                            rect.min + vec2(7., 4.),
                            Align2::LEFT_TOP,
                            if clip.muted {
                                format!(
                                    "Muted · {}",
                                    clip.media.file_name().unwrap_or_default().to_string_lossy()
                                )
                            } else {
                                clip.media
                                    .file_name()
                                    .unwrap_or_default()
                                    .to_string_lossy()
                                    .into_owned()
                            },
                            FontId::proportional(12.),
                            tint,
                        );
                        let peaks = &self.peaks[i][j];
                        let mid = rect.center().y + 8.;
                        cp.hline(
                            rect.x_range(),
                            mid,
                            Stroke::new(1_f32, tint.gamma_multiply(0.55)),
                        );
                        let bin = |px: f32| {
                            (((px - x1) / (x2 - x1) * peaks.len() as f32) as usize)
                                .min(peaks.len() - 1)
                        };
                        for px in (rect.left() as i32..rect.right().ceil() as i32).step_by(2) {
                            let a = bin(px as f32);
                            let b = bin(px as f32 + 2.);
                            let [lo, hi] = peaks[a..=b]
                                .iter()
                                .fold([0f32; 2], |[l, h], v| [l.min(v[0]), h.max(v[1])]);
                            let source = clip.offset
                                + frame(px as f32)
                                    .saturating_sub(clip.start)
                                    .min(clip.frames - 1);
                            let gain = clip.gain.abs() * clip.fades.map_or(1., |f| f.level(source));
                            cp.vline(
                                px as f32,
                                mid - (hi * gain).min(1.) * 34.0..=mid - (lo * gain).max(-1.) * 34.,
                                Stroke::new(1.5_f32, tint),
                            );
                        }
                    }
                    let at = pointer.map_or(left, |p| p.x);
                    match self.drag {
                        Some(tools::Drag::Move {
                            track: t,
                            clip,
                            from,
                            hold,
                        }) if t == i => {
                            let moved = (f64::from(at - hold) / scale).round() as i64;
                            let to = snap(from.saturating_add_signed(moved));
                            p.vline(x(to), row.y_range(), Stroke::new(2_f32, C::WHITE));
                            if let Some(c) = track.clips.get(clip) {
                                let ghost = place(c).translate(vec2(x(to) - x(from), 0.));
                                p.rect_stroke(
                                    ghost,
                                    4.,
                                    Stroke::new(1.5_f32, C::WHITE),
                                    egui::StrokeKind::Inside,
                                );
                            }
                            if touch.drag_stopped() {
                                self.drag = None;
                                action = Some(Action::Move(i, clip, to));
                            }
                        }
                        Some(tools::Drag::Edge {
                            track: t,
                            clip: j,
                            zone,
                        }) if t == i => {
                            if let Some(clip) = track.clips.get(j) {
                                let media = self.pool.length(&self.path, sample_rate, clip);
                                let to = pointer_frame(at.max(left));
                                match tools::drag_edge(clip, zone, to, media) {
                                    Ok(edit) => {
                                        let shape = place(&edit);
                                        p.rect_stroke(
                                            shape,
                                            4.,
                                            Stroke::new(2_f32, C::WHITE),
                                            egui::StrokeKind::Inside,
                                        );
                                        if let Some(f) = edit.fades {
                                            let line = Stroke::new(2_f32, C::WHITE);
                                            let end = edit.start + edit.frames;
                                            if zone == tools::Zone::FadeIn {
                                                let top =
                                                    pos2(x(edit.start + f.fade_in), shape.top());
                                                p.line_segment([shape.left_bottom(), top], line);
                                            } else if zone == tools::Zone::FadeOut {
                                                let top = pos2(x(end - f.fade_out), shape.top());
                                                p.line_segment([top, shape.right_bottom()], line);
                                            }
                                        }
                                        if touch.drag_stopped() && edit != *clip {
                                            action = Some(Action::Edit(edit));
                                        }
                                    }
                                    Err(e) if touch.drag_stopped() => {
                                        self.status = format!("Error · {e}");
                                    }
                                    Err(_) => {}
                                }
                            }
                            if touch.drag_stopped() {
                                self.drag = None;
                            }
                        }
                        _ => {}
                    }
                    // Draw both sides above overlapping waveforms, including
                    // source-anchored ramps inherited by a later split.
                    for clip in &track.clips {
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
                                    pos2(px, row.bottom() - 10. - level * (row.height() - 34.))
                                };
                                let mut from = point(0);
                                for n in 1..=steps {
                                    let to = point(n);
                                    p.line_segment(
                                        [from, to],
                                        Stroke::new(1.5_f32, C::from_rgb(253, 224, 151)),
                                    );
                                    from = to;
                                }
                            }
                        }
                    }
                    if let Some(span) = &self.span
                        && span.tracks().contains(&i)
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
                    p.vline(
                        x(self.cursor),
                        row.y_range(),
                        Stroke::new(2_f32, C::from_rgb(255, 207, 112)),
                    );
                }
            });
        if matches!(self.drag, Some(tools::Drag::Select)) {
            let at = pointer.map_or(left, |p| p.x.clamp(left, r.right()));
            let over_ruler = pointer.is_some_and(|p| r.y_range().contains(p.y));
            if let (Some(span), Some(track), false) = (&mut self.span, under, over_ruler) {
                span.extend(track, pointer_frame(at));
            }
            if !ui.input(|i| i.pointer.primary_down()) {
                self.drag = None;
                if let Some(range) = self.span.as_ref().map(tools::Span::range) {
                    action = Some(Action::Seek(range.start));
                }
            }
        }
        if let Some((center, factor)) = zoom_to {
            self.zoom = (self.zoom * factor).clamp(1., 128.);
            let visible = self.end.max(1) as f64 / f64::from(self.zoom);
            let hidden = self.end as f64 - visible;
            let first = center as f64 - visible / 2.;
            self.scroll = if hidden > 0. {
                (first / hidden) as f32
            } else {
                0.
            };
        }
        if let Some((i, j)) = spot
            && let Some(clip) = self
                .doc
                .as_ref()
                .and_then(|d| d.tracks.get(i)?.clips.get(j))
        {
            let (fade_in, fade_out) = clip.fades.map_or((0, 0), |f| (f.fade_in, f.fade_out));
            self.selection = Some((i, j));
            self.inspector = Some(ClipEdit {
                original_bounds: (clip.offset, clip.frames),
                clip: clip.clone(),
                fade_in,
                fade_out,
            });
        }
        if let Some(track) = rack {
            self.open_rack(track);
        }
        if let Some(before) = previous {
            self.mix_before = Some(before);
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            self.commit_pending_mix();
        }
        if mix_changed {
            self.mix();
        }
        if let Some(a) = action {
            self.action(a);
        }
    }
}
impl eframe::App for Studio {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.poll_collection(ctx);
        self.poll_scan(ctx);
        if self.recording.is_some() {
            self.poll_recovery(ctx);
        }
        if let Some((stream, since)) = &self.retiring {
            if stream.ctrl.done.load(Relaxed)
                || stream.ctrl.failed.load(Relaxed)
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
            if stop && let Err(e) = self.finish_take() {
                self.status = format!("Error · {e}");
            }
            ctx.request_repaint_after(Duration::from_millis(25));
            return;
        }
        if ctx.input(|i| i.viewport().close_requested())
            && self.collection.is_none()
            && (self.dirty()
                || self.clip_draft_changed()
                || self.roll.as_ref().is_some_and(notes::Roll::changed)
                || self.gain_draft_changed()
                || self.routes_changed()
                || self.patch_dirty()
                || self.tempo.is_some()
                || self.locations_changed())
            && !self.allow_close
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirm_close = true;
        }
        if ctx.input(|i| i.viewport().close_requested())
            && !self.confirm_close
            && self.collection.is_none()
        {
            self.recovery.clean();
            if self.recovery.needs_cleanup() && !self.allow_close {
                self.close_cleanup_failed = true;
                self.confirm_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            } else {
                return;
            }
        }
        // Taken in every state, or the key would enlarge the whole interface.
        let switch = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Equals);
        if ctx.input_mut(|i| i.consume_shortcut(&switch)) {
            self.view = match self.view {
                mix::View::Edit => mix::View::Mix,
                mix::View::Mix => mix::View::Edit,
            };
        }
        self.poll_playback(ctx);
        if !self.confirm_close
            && (self.roll.is_some() || self.inspector.is_some() || self.gain_editor.is_some())
            && !ctx.wants_keyboard_input()
            && ctx.input(|i| i.key_pressed(egui::Key::Space))
        {
            self.action(Action::Play);
        }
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
        } else if self.scan.as_ref().is_some_and(|scan| !scan.dismissed) {
            self.scan_window(ctx);
        } else if self.left_out_open {
            self.left_out_window(ctx);
        } else if self.preflight.is_some() {
            self.preflight_window(ctx);
        } else if self.locations.is_some() {
            self.location_editor(ctx);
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
        } else if self.roll.is_some() {
            self.piano_roll(ctx);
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
            self.shortcuts(ctx);
            self.plugins_window(ctx);
        }
        self.zoom = self.zoom.max(1.);
        egui::TopBottomPanel::top("transport")
            .frame(egui::Frame::new().fill(PANEL).inner_margin(14))
            .show(ctx, |ui| {
                self.bar(ui);
                match self.view {
                    mix::View::Edit => self.edit_bar(ui),
                    mix::View::Mix => self.mix_bar(ui),
                }
            });
        egui::TopBottomPanel::bottom("status")
            .frame(egui::Frame::new().fill(PANEL).inner_margin(10))
            .show(ctx, |ui| {
                for error in [&self.recovery.error, &self.recovery.cleanup_error]
                    .into_iter()
                    .flatten()
                {
                    ui.colored_label(C::LIGHT_RED, error);
                }
                let warning = self.playback.as_ref().map(|p| p.ctrl.notices.summary());
                let warning = warning.as_deref().unwrap_or(&self.playback_warning);
                if !warning.is_empty() {
                    let source = if self.playback.is_some() {
                        "Playback"
                    } else {
                        "Last playback"
                    };
                    ui.colored_label(C::LIGHT_RED, format!("{source} · {warning}"));
                }
                ui.horizontal(|ui| {
                    if !self.transport_status.is_empty() {
                        ui.label(&self.transport_status);
                        ui.separator();
                    }
                    if let Some(doc) = &self.doc {
                        ui.label(
                            RichText::new(format!(
                                "{} Hz   /   {} samples",
                                doc.sample_rate, self.cursor
                            ))
                            .monospace()
                            .color(ACCENT),
                        );
                        ui.separator();
                    }
                    ui.add(
                        egui::Label::new(if self.status.is_empty() {
                            "Ready"
                        } else {
                            &self.status
                        })
                        .truncate(),
                    )
                    .on_hover_text(&self.status);
                });
            });
        egui::CentralPanel::default().show(ctx, |ui| match self.view {
            mix::View::Edit => self.timeline(ui),
            mix::View::Mix => self.mix_window(ui),
        });
        self.poll_recovery(ctx);
    }
}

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
        studio.run(Action::Open(path))?;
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
                notices: "possible gap".into(),
            };
            let error = studio.place_or_recover(&take).unwrap_err().to_string();
            assert!(error.contains("take.wav") && error.contains("48000"));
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
                    frames: trimmed,
                    start: 0,
                    offset,
                    gain: 1.,
                    fades: Some(parent),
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
}
