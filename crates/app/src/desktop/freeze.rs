//! Freeze, Commit and Bounce of tracks and of the mix: what the buttons and
//! menus ask for, the dialogs, and the render that runs beside the window.
use super::*;
mod compressed;
mod presets;
use brotools_engine::{
    Bounce, Cancelled, Clip, Commit, CommitSource, Committed, Depth, Device, Format, Kind,
    MOST_SOURCES, MixSource, Mixdown, NewFile, Pace, Printing, Quality, Reserved, Track, Watch,
    discard,
};
use compressed::CopyFormat;
use egui::{Key as Button, Modifiers};
pub(super) use presets::Preset;
use skin::*;
use std::collections::BTreeSet;
use {board::Do, tracks::Ask};

/// What a click on a track's freeze controls asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Press {
    /// Freeze or unfreeze this track.
    Toggle,
    /// The same from a menu, which takes the selected tracks along.
    Menu,
    /// The same for every selected track, or every track there is.
    Selected,
    Every,
    UpTo(usize),
    Commit,
    /// The insert, and whether every track is meant.
    CommitUpTo(usize, bool),
    Bounce,
}
/// The kinds of tracks the button for the whole session reaches.
#[derive(Clone, Copy)]
struct Kinds {
    audio: bool,
    aux: bool,
    instrument: bool,
}
impl Kinds {
    const ALL: Self = Self {
        audio: true,
        aux: true,
        instrument: true,
    };
    fn has(self, track: &Track) -> bool {
        match track.kind() {
            Kind::Auxiliary | Kind::RoutingFolder => self.aux,
            Kind::Instrument => self.instrument,
            Kind::Audio => self.audio,
            Kind::Folder | Kind::Vca | Kind::Master => false,
        }
    }
}
#[derive(Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
enum Place {
    #[default]
    Session,
    Prompt,
    Folder,
}
/// Everything about renders of tracks that outlives one command.
pub(super) struct Freezer {
    kinds: Kinds,
    open: Option<Dialog>,
    pending: Option<Box<OffsetWarning>>,
    commit_selection: BTreeSet<usize>,
    job: Option<Job>,
    /// The choices of the last dialogs.
    commit: Commit,
    live_bus: Option<(Vec<usize>, usize)>,
    inputs: bool,
    split_count: Option<usize>,
    split: bool,
    stereo_commit: Option<bool>,
    bounce: Bounce,
    mix: Mixdown,
    listening: Option<CopyFormat>,
    artwork: String,
    /// What the mix is made of, and all there is to choose from.
    sources: Vec<Source>,
    offered: Vec<Source>,
    /// The session they and the name are for.
    mixed: PathBuf,
    /// Commit the selected time instead of whole tracks.
    edit: bool,
    place: Place,
    /// Put bounced files in the Clip List.
    import: bool,
    /// Bounce the mix as fast as it goes, and not as it is heard.
    offline: bool,
    /// The mix goes to equipment outside, which takes real time.
    outside: bool,
    /// Folder beside the session, and the one chosen last.
    inside: String,
    folder: PathBuf,
}
impl Default for Freezer {
    fn default() -> Self {
        Self {
            kinds: Kinds::ALL,
            open: None,
            pending: None,
            commit_selection: BTreeSet::new(),
            job: None,
            live_bus: None,
            inputs: false,
            split_count: None,
            split: false,
            stereo_commit: None,
            commit: Commit {
                tracks: BTreeSet::new(),
                up_to: None,
                range: None,
                consolidate: false,
                volume: false,
                pan: false,
                sends: true,
                groups: true,
                after_last: false,
                source: CommitSource::Mute,
            },
            bounce: Bounce {
                tracks: BTreeSet::new(),
                range: None,
                volume: false,
                pan: false,
                name: String::new(),
                folder: PathBuf::new(),
                format: Format::Interleaved,
                depth: Depth::Int24,
                flac: false,
            },
            listening: None,
            artwork: String::new(),
            mix: Mixdown {
                sources: vec![],
                range: None,
                name: String::new(),
                folder: PathBuf::new(),
                format: Format::Interleaved,
                depth: Depth::Int24,
                flac: false,
                stems: false,
                rate: None,
            },
            sources: vec![],
            offered: vec![],
            mixed: PathBuf::new(),
            edit: false,
            place: Place::Session,
            import: false,
            offline: true,
            outside: false,
            inside: "Bounced Files".into(),
            folder: std::env::home_dir().unwrap_or_default(),
        }
    }
}
impl Freezer {
    #[cfg(test)]
    pub fn source(&mut self, source: CommitSource) {
        self.commit.source = source;
    }
    /// A bounce needs the output.
    pub fn is_heard(&self) -> bool {
        self.job.as_ref().is_some_and(|j| j.heard.is_some())
    }
    /// A dialog or a render holds the session.
    pub fn busy(&self) -> bool {
        self.open.is_some() || self.job.is_some() || self.pending.is_some()
    }
}
#[derive(Clone, Copy, PartialEq)]
enum Dialog {
    Commit,
    Bounce,
    Mix,
}
enum Operation {
    Freeze(Vec<(usize, Option<usize>)>),
    Commit { options: Commit, stereo: bool },
}
struct OffsetWarning {
    inputs: Option<(usize, Vec<usize>)>,
    operation: Operation,
    buses: String,
    path: PathBuf,
    selection: BTreeSet<usize>,
    session: Session,
}
/// One of the mix sources with the name it is shown under.
type Source = (MixSource, String);

struct Rendered {
    /// The session with the new audio, unless only files were asked for.
    doc: Option<Session>,
    /// It holds the new audio already.
    pool: MediaPool,
    files: Vec<NewFile>,
    /// New tracks.
    tracks: BTreeSet<usize>,
    /// For the Clip List.
    clips: Vec<Clip>,
}
type Work = std::result::Result<Rendered, String>;
struct Job {
    title: &'static str,
    watch: Arc<Watch>,
    /// The session the render began with.
    before: Session,
    /// A script waits for it.
    told: bool,
    /// What is selected once it has changed the session.
    fits: Option<tools::Span>,
    /// Only of one at the pace of the device.
    heard: Option<Heard>,
    copied: Option<std::sync::mpsc::Receiver<Vec<brotools_engine::midi::NoteEdit>>>,
    worker: Option<thread::JoinHandle<Work>>,
}
/// A bounce that plays. The render makes the pass, and the window has the device.
struct Heard {
    from: std::sync::mpsc::Receiver<Printing>,
    pace: Option<Arc<Pace>>,
    rate: u32,
    /// Why the device does not play it.
    trouble: Option<String>,
}
impl Heard {
    /// The device did not get all of it in time, in words. The file is whole.
    fn skipped(&self) -> Option<String> {
        let (count, first) = self.pace.as_ref()?.skipped()?;
        let at = rulers::minutes(first, self.rate);
        let times = match count {
            1 => "once".into(),
            n => format!("{n} times"),
        };
        Some(format!(
            "the device missed its time {times}, first at {at} of the file, so listen to it there"
        ))
    }
}
impl Drop for Job {
    /// Whatever ends the render early waits for it, so that no half-written
    /// file stays behind.
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            self.watch.cancel();
            if let Ok(Ok(made)) = worker.join() {
                let _ = discard(&made.files, "".into());
            }
        }
    }
}

const BLUE: C = C::from_rgb(92, 168, 214);
const SOURCES: [(CommitSource, &str); 5] = [
    (CommitSource::HideInactive, "Hide and Make Inactive"),
    (CommitSource::Inactive, "Make Inactive"),
    (CommitSource::Mute, "Mute"),
    (CommitSource::Delete, "Delete"),
    (CommitSource::Keep, "Do Nothing"),
];
const FORMATS: [(Format, &str); 3] = [
    (Format::Mono, "Mono (Summed)"),
    (Format::MultipleMono, "Multiple Mono"),
    (Format::Interleaved, "Interleaved"),
];
const DEPTHS: [(Depth, &str); 3] = [
    (Depth::Int16, "16-Bit"),
    (Depth::Int24, "24-Bit"),
    (Depth::Float, "32-Bit Float"),
];
fn named<T: PartialEq + Copy>(all: &[(T, &'static str)], now: T) -> &'static str {
    all.iter().find(|a| a.0 == now).map_or("", |a| a.1)
}

/// Hidden and inactive tracks stay as they are.
fn able(doc: &Session, i: usize) -> bool {
    Kinds::ALL.has(&doc.tracks[i]) && doc.is_active(i) && doc.is_shown(i)
}
/// The snowflake of a track.
pub(super) fn button(ui: &mut egui::Ui, place: Rect, doc: &Session, i: usize) -> Option<Ask> {
    let on = doc.tracks[i].frozen.is_some();
    let able = able(doc, i);
    let all = ui.ctx().format_modifiers(Modifiers::ALT);
    let chosen = ui.ctx().format_modifiers(Modifiers::ALT | Modifiers::SHIFT);
    let help = format!("Freeze · {chosen}-click for selected tracks, {all}-click for all tracks");
    let press = key(
        ui,
        place,
        Key::new("Freeze", &help).lit(on, BLUE).enabled(able),
    );
    let ink = match (on, able) {
        (true, _) => C::BLACK,
        (_, true) => LABEL,
        _ => LABEL.gamma_multiply(0.45),
    };
    icons::mark(ui, place, "freeze", ink);
    let held = window::click_keys(&press);
    press
        .clicked()
        .then_some(Ask::Track(Do::Render(match (held.alt, held.shift) {
            (true, true) => Press::Selected,
            (true, false) => Press::Every,
            _ => Press::Toggle,
        })))
}
/// The commands of this file in the menu behind a track's name.
pub(super) fn track_menu(ui: &mut egui::Ui, track: &Track) -> Option<Do> {
    let freeze = match track.frozen {
        Some(_) => "Unfreeze",
        None => "Freeze",
    };
    let on = Kinds::ALL.has(track) && !track.props.inactive;
    let mut ask = None;
    for (name, press) in [
        (freeze, Press::Menu),
        ("Commit…", Press::Commit),
        ("Bounce…", Press::Bounce),
    ] {
        // What a Master Fader gets can be written to a file, and stays where it is.
        let bounces = name.starts_with("Bounce") && track.is_master();
        let on = on || bounces && !track.props.inactive;
        if ui.add_enabled(on, egui::Button::new(name)).clicked() {
            ask = Some(Do::Render(press));
            ui.close();
        }
    }
    ask
}
/// The menu behind an insert.
pub(super) fn insert_menu(press: &egui::Response, track: &Track, n: usize) -> Option<Ask> {
    let mut ask = None;
    egui::Popup::context_menu(press).show(|ui| {
        let commit = ui.button("Commit Up To This Insert…");
        let commit = commit.on_hover_text("Hold Alt to commit all tracks up to this insert");
        if commit.clicked() {
            let all = window::click_keys(&commit).alt;
            ask = Some(Ask::Track(Do::Render(Press::CommitUpTo(n, all))));
            ui.close();
        }
        let freeze = egui::Button::new("Freeze Up To This Insert");
        if ui.add_enabled(track.frozen.is_none(), freeze).clicked() {
            ask = Some(Ask::Track(Do::Render(Press::UpTo(n))));
            ui.close();
        }
    });
    ask
}
/// The name of an insert that is part of the frozen audio.
pub(super) fn held(ui: &egui::Ui, place: Rect, title: &str) {
    let icon = Rect::from_min_size(place.min, vec2(13., place.height()));
    icons::mark(ui, icon, "freeze", BLUE.gamma_multiply(0.8));
    let ink = LABEL.gamma_multiply(0.55);
    let text = RichText::new(title).italics().size(10.).color(ink);
    let room = place.width() - 16.;
    let wrap = Some(egui::TextWrapMode::Truncate);
    let galley = egui::WidgetText::from(text).into_galley(ui, wrap, room, egui::TextStyle::Body);
    let at = pos2(place.left() + 14., place.center().y - galley.size().y / 2.);
    ui.painter().galley(at, galley, ink);
}

impl Studio {
    fn chosen_tracks(&self) -> BTreeSet<usize> {
        self.with_sides(self.chosen())
    }
    fn with_sides(&self, tracks: impl IntoIterator<Item = usize>) -> BTreeSet<usize> {
        let Some(doc) = &self.doc else {
            return BTreeSet::new();
        };
        let mut all = tracks.into_iter().collect::<BTreeSet<_>>();
        all.retain(|&i| i < doc.tracks.len());
        all.extend(doc.linked(all.iter().copied()));
        all
    }
    /// Tracks of these kinds. To freeze them, only the takes that play count.
    fn every_track(&self, kinds: Kinds, freeze: bool) -> BTreeSet<usize> {
        let Some(doc) = &self.doc else {
            return BTreeSet::new();
        };
        let chosen = doc.chosen();
        let all = doc.tracks.iter().enumerate();
        let all = all.filter(|(i, t)| kinds.has(t) && (!freeze || chosen[*i]) && able(doc, *i));
        all.map(|(i, _)| i).collect()
    }
    fn any_loose(&self, tracks: &BTreeSet<usize>) -> bool {
        let doc = self.doc.as_ref();
        doc.is_some_and(|d| tracks.iter().any(|&i| d.tracks[i].frozen.is_none()))
    }
    fn any_frozen(&self) -> bool {
        self.doc.as_ref().is_some_and(|d| {
            let mut tracks = d.tracks.iter().enumerate();
            tracks.any(|(i, t)| t.frozen.is_some() && able(d, i))
        })
    }
    pub(super) fn press_render(&mut self, i: usize, press: Press) {
        let own = self.with_sides([i]);
        let on = |app: &Self| {
            let track = app.doc.as_ref().and_then(|d| d.tracks.get(i));
            track.is_some_and(|t| t.frozen.is_none())
        };
        let on = on(self);
        let done = match press {
            Press::Toggle => self.freeze(&own, on),
            Press::Menu => self.freeze(&self.chosen_or(own), on),
            Press::Selected => {
                // They decide by themselves, whichever track was clicked.
                let all = self.chosen_tracks();
                let on = self.any_loose(&all);
                self.freeze(&all, on)
            }
            Press::Every => self.freeze(&self.every_track(Kinds::ALL, on), on),
            Press::UpTo(n) => self.begin_freeze(own.into_iter().map(|i| (i, Some(n))).collect()),
            Press::Commit => {
                self.ask_commit(self.chosen_or(own), None);
                Ok(())
            }
            Press::CommitUpTo(n, false) => {
                self.ask_commit(own, Some(n));
                Ok(())
            }
            Press::CommitUpTo(n, true) => {
                let mut all = self.every_track(Kinds::ALL, true);
                let doc = self.doc.as_ref();
                all.retain(|&i| doc.is_some_and(|d| d.tracks[i].inserts.len() > n));
                self.ask_commit(all, Some(n));
                Ok(())
            }
            Press::Bounce => {
                self.ask_bounce(self.chosen_or(own));
                Ok(())
            }
        };
        if let Err(e) = done {
            self.status = format!("Error · {e}");
        }
    }
    /// The selected tracks if the clicked one is among them.
    fn chosen_or(&self, own: BTreeSet<usize>) -> BTreeSet<usize> {
        let all = self.chosen_tracks();
        match own.is_subset(&all) {
            true => all,
            false => own,
        }
    }
    /// Freeze or unfreeze those of these tracks that are not yet.
    fn freeze(&mut self, tracks: &BTreeSet<usize>, on: bool) -> Result<()> {
        self.commit_pending_mix();
        let before = self.doc.clone().ok_or("open a session")?;
        let mut tracks = tracks.clone();
        tracks.retain(|&i| before.tracks[i].frozen.is_none() == on);
        if tracks.is_empty() {
            return Err("select a track first".into());
        }
        if on {
            return self.begin_freeze(tracks.into_iter().map(|i| (i, None)).collect());
        }
        let mut next = before.clone();
        next.unfreeze_tracks(&tracks);
        self.rendered(before, next, self.pool.clone(), (BTreeSet::new(), "Frozen"))?;
        self.status = "Unfrozen".into();
        Ok(())
    }
    /// Every render has ended, one way or the other.
    pub(super) fn rendering(&self) -> bool {
        self.freezer.job.is_some()
    }
    fn begin_freeze(&mut self, tracks: Vec<(usize, Option<usize>)>) -> Result<()> {
        self.check_offsets(Operation::Freeze(tracks))
    }
    fn check_offsets(&mut self, operation: Operation) -> Result<()> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let targets = match &operation {
            Operation::Freeze(jobs) => jobs.iter().map(|j| j.0).collect(),
            Operation::Commit { options, .. } => self.with_sides(options.tracks.iter().copied()),
        };
        if !targets
            .iter()
            .any(|&i| doc.tracks.get(i).is_some_and(|t| t.routing.auxiliary))
        {
            return self.start_operation(operation);
        }
        let mixed = doc.mixed_offset_buses();
        let buses = targets
            .intersection(&mixed)
            .map(|&i| doc.tracks[i].name.as_str())
            .collect::<Vec<_>>();
        if buses.is_empty() {
            return self.start_operation(operation);
        }
        let inputs = match &operation {
            Operation::Freeze(jobs) => match jobs.as_slice() {
                [(bus, None)] => doc.freezable_bus_inputs(*bus).map(|inputs| (*bus, inputs)),
                _ => None,
            },
            Operation::Commit { .. } => None,
        };
        self.freezer.pending = Some(Box::new(OffsetWarning {
            inputs,
            operation,
            buses: buses.join(", "),
            path: self.path.clone(),
            selection: self.chosen(),
            session: doc.clone(),
        }));
        Ok(())
    }
    fn offset_warning(&mut self, ctx: &egui::Context) {
        let Some(warning) = self.freezer.pending.as_ref() else {
            return;
        };
        let mut cancel = ctx.input(|i| i.key_pressed(Button::Escape));
        let mut proceed = false;
        let mut instead = false;
        let label = match warning.operation {
            Operation::Freeze(_) => "Freeze Anyway",
            Operation::Commit { .. } => "Commit Anyway",
        };
        egui::Modal::new("mixed render offsets".into()).show(ctx,|ui| {
            ui.set_width(345.);
            ui.heading("Different input offsets");
            ui.label(&warning.buses);
            let help="These buses mix paths with different track offsets. The printed audio may sound different just after seeking or when a loop repeats. Cancel to keep the buses live.";
            ui.label(help);
            if let Some((_,inputs)) = &warning.inputs {
                ui.separator();
                ui.label("Freeze the input tracks separately. The bus stays live. Tracks with more than static Trim freeze before the first insert. Unfreeze to edit their clips.");
                egui::ScrollArea::vertical().max_height(96.).show(ui,|ui|{
                    for &i in inputs {ui.label(&warning.session.tracks[i].name);}
                });
                instead = ui.button("Freeze Inputs Instead").clicked();
                ui.separator();
            }
            ui.horizontal(|ui| {
                cancel |= ui.button("Cancel").clicked();
                proceed = ui.button(label).clicked();
            });
        });
        if cancel {
            self.freezer.pending = None;
        } else if proceed || instead {
            let Some(held) = self.freezer.pending.take() else {
                return;
            };
            let range_changed = matches!(&held.operation, Operation::Commit { options: c, .. } if c.range.is_some() && c.range!=self.time_range());
            if held.path != self.path
                || held.selection != self.chosen()
                || self.doc.as_ref() != Some(&held.session)
                || range_changed
            {
                self.status = "Session or selection changed. Start the render again.".into();
                return;
            }
            let done = if instead {
                let Some((bus, inputs)) = held.inputs else {
                    return;
                };
                self.render("Freeze", move |doc, path, pool, reserved, watch| {
                    // Input-only mode can change without a session revision.
                    let files = doc.freeze_bus_inputs(path, pool, bus, &inputs, reserved, watch)?;
                    Ok(Committed {
                        files,
                        ..Default::default()
                    })
                })
            } else {
                self.start_operation(held.operation)
            };
            if let Err(e) = done {
                self.status = format!("Error · {e}");
            }
        }
    }
    fn start_operation(&mut self, operation: Operation) -> Result<()> {
        match operation {
            Operation::Freeze(tracks) => {
                self.render("Freeze", move |doc, path, pool, reserved, watch| {
                    let files = doc.freeze_tracks(path, pool, &tracks, reserved, watch)?;
                    Ok(Committed {
                        files,
                        ..Default::default()
                    })
                })
            }
            Operation::Commit { options, stereo } => {
                self.render("Commit", move |doc, path, pool, reserved, watch| {
                    if stereo {
                        doc.commit_stereo(path, pool, &options, reserved, watch)
                    } else {
                        doc.commit_tracks(path, pool, &options, reserved, watch)
                    }
                })
            }
        }
    }
    /// Nothing else is under way.
    pub(super) fn may_render(&mut self) -> Result<()> {
        if self.freezer.job.is_some()
            || self.recording.is_some()
            || self.tape.live.is_some()
            || self.collection.is_some()
        {
            return Err("wait for the running render or recording".into());
        }
        if self.path.as_os_str().is_empty() {
            return Err("save the session first".into());
        }
        self.commit_pending_mix();
        // It can be over before anyone looks.
        self.rest_rides();
        Ok(())
    }
    /// The old clipboard stays intact until the render has been accepted.
    pub(super) fn copy_notes_from_audio(
        &mut self,
        clips: Vec<Clip>,
        mode: brotools_engine::Extraction,
    ) -> Result<()> {
        let (send, receive) = std::sync::mpsc::sync_channel(1);
        self.render(board::COPY_MIDI, move |doc, path, pool, _, watch| {
            let notes = doc.audio_as_midi(path, pool, &clips, mode, watch)?;
            send.send(notes).map_err(|_| Cancelled)?;
            Ok(Committed::default())
        })?;
        self.freezer
            .job
            .as_mut()
            .ok_or("missing extraction job")?
            .copied = Some(receive);
        Ok(())
    }
    /// Run a render beside the window. It works on copies of the session.
    pub(super) fn render(
        &mut self,
        title: &'static str,
        work: impl FnOnce(
            &mut Session,
            &std::path::Path,
            &mut MediaPool,
            &Reserved,
            &Watch,
        ) -> Result<Committed>
        + Send
        + 'static,
    ) -> Result<()> {
        self.may_render()?;
        let before = self.doc.clone().ok_or("open a session")?;
        let mut doc = before.clone();
        let (path, mut pool) = (self.path.clone(), self.pool.clone());
        let reserved = self.history.reserved(&self.path, &before);
        let watch = Arc::new(Watch::default());
        let seen = watch.clone();
        let capture = self.hosts.capture(&doc);
        let worker = thread::Builder::new()
            .name("track-render".into())
            .spawn(move || {
                // What is written sounds as what was heard last.
                let told = |e: Box<dyn std::error::Error>| match e.is::<Cancelled>() {
                    true => String::new(),
                    false => e.to_string(),
                };
                capture.insist(&mut doc, Some(&seen)).map_err(told)?;
                pool.watch = Some(seen.clone());
                let before = doc.clone();
                let made = work(&mut doc, &path, &mut pool, &reserved, &seen).map_err(told)?;
                pool.watch = None;
                let new = doc != before;
                // Decode the new audio here and not in the window.
                if new && let Err(e) = doc.audition(&path, &mut pool) {
                    return Err(discard(&made.files, e).to_string());
                }
                Ok(Rendered {
                    doc: new.then_some(doc),
                    pool,
                    files: made.files,
                    tracks: made.tracks,
                    clips: made.clips,
                })
            })?;
        self.freezer.job = Some(Job {
            title,
            watch,
            before,
            told: false,
            fits: None,
            heard: None,
            copied: None,
            worker: Some(worker),
        });
        Ok(())
    }
    /// Selects this if the render under way succeeds.
    pub(super) fn select_after(&mut self, span: tools::Span) {
        if let Some(job) = &mut self.freezer.job {
            job.fits = Some(span);
        }
    }
    /// Take over what a finished render made.
    /// Returns the files it has written, or none if it was cancelled.
    fn finish_render(&mut self) -> Result<Option<Vec<PathBuf>>> {
        let Some(mut job) = self.freezer.job.take() else {
            return Ok(None);
        };
        let Some(worker) = job.worker.take() else {
            return Ok(None);
        };
        let made = worker.join().map_err(|_| "the render stopped")?;
        // Cancel can come while the new audio is decoded, or later still.
        let made = made.and_then(|made| match job.watch.go_on() {
            Ok(()) => Ok(made),
            Err(e) => {
                let e = discard(&made.files, e);
                Err(if e.is::<Cancelled>() {
                    String::new()
                } else {
                    e.to_string()
                })
            }
        });
        let trouble = job.heard.as_mut().and_then(|h| h.trouble.take());
        let made = match made {
            Ok(made) => made,
            Err(_) if trouble.is_some() => return Err(trouble.unwrap_or_default().into()),
            Err(e) if e.is_empty() => {
                self.status = format!("{} cancelled", job.title);
                return Ok(None);
            }
            Err(e) => return Err(e.into()),
        };
        if let Some(copied) = job.copied.take() {
            if self.doc.as_ref() != Some(&job.before) {
                return Err("the session changed during extraction".into());
            }
            let notes = copied.try_recv().map_err(|_| "missing MIDI clipboard")?;
            self.status = format!("Copied {} MIDI notes", notes.len());
            self.editors.held = Some(midi_edit::Held::from_audio(notes));
            self.clipboard = None;
            return Ok(Some(vec![]));
        }
        let files = made.files.iter().map(|f| f.to_path_buf());
        let files = files.collect::<Vec<_>>();
        let Some(doc) = made.doc else {
            let first = made.files.first().map(|f| f.display().to_string());
            let first = first.unwrap_or_default();
            self.status = match made.files.len() {
                0 => "Nothing to change".into(),
                1 => format!("Bounced · {first}"),
                n => format!("Bounced {n} files · {first}"),
            };
            let skipped = job.heard.as_ref().and_then(Heard::skipped);
            if !made.clips.is_empty() {
                let done = format!("{} · in the Clip List", self.status);
                // The files are good, whatever becomes of the list.
                if self.doc.as_ref() != Some(&job.before) {
                    return Err(
                        format!("{}, but the session changed meanwhile", self.status).into(),
                    );
                }
                self.arrange(&done, |doc| {
                    doc.loose.extend(made.clips);
                    Ok(())
                })?;
            }
            if let Some(skipped) = skipped {
                self.status = format!("Error · {skipped} · {}", self.status);
            }
            return Ok(Some(files));
        };
        // What was written meanwhile comes on top of the result.
        self.settle_mix();
        let result = match self.doc.as_ref() == Some(&job.before) {
            true => {
                if job.title == elastic::FILES {
                    // It is a part of the step that came before.
                    let (span, status) = (self.span.clone(), self.status.clone());
                    self.editing.carry = true;
                    self.refresh(doc, self.path.clone(), made.pool)
                        .inspect_err(|_| self.editing.carry = false)
                        .map_err(|e| discard(&made.files, e))?;
                    (self.span, self.status) = (span, status);
                    return Ok(Some(files));
                }
                let said = self.warps.said.take().unwrap_or_default();
                let done = match job.title {
                    elastic::NAME => format!("Warped{said}"),
                    board::EXTRACT => "Extracted MIDI".into(),
                    _ if !made.tracks.is_empty() => "Committed".into(),
                    _ => "Frozen".into(),
                };
                let fits = job.fits.take();
                let done = self.rendered(job.before.clone(), doc, made.pool, (made.tracks, &done));
                if let (Ok(()), Some(span)) = (&done, fits) {
                    (self.selection, self.span) = (None, Some(span));
                }
                done
            }
            false => Err("the session changed during the render".into()),
        };
        match result {
            Ok(()) => Ok(Some(files)),
            Err(e) => Err(discard(&made.files, e)),
        }
    }
    /// Take the session over, with the new tracks chosen if there are any.
    pub(super) fn rendered(
        &mut self,
        before: Session,
        next: Session,
        pool: MediaPool,
        (new, done): (BTreeSet<usize>, &str),
    ) -> Result<()> {
        if !new.is_empty() {
            return self.adopt(before, next, pool, new, done);
        }
        let (span, chosen) = (self.span.clone(), self.chosen());
        self.adopt(before, next, pool, chosen, done)?;
        self.span = span;
        self.reveal = None;
        Ok(())
    }

    fn ask_commit(&mut self, tracks: BTreeSet<usize>, up_to: Option<usize>) {
        if tracks.is_empty() {
            self.status = "Error · select a track first".into();
            return;
        }
        self.freezer.commit_selection = self.chosen();
        let commit = &mut self.freezer.commit;
        (commit.tracks, commit.up_to) = (tracks, up_to);
        self.freezer.split = false;
        self.freezer.inputs = false;
        self.freezer.live_bus = self.doc.as_ref().and_then(|d| d.bus_input_commit(commit));
        self.freezer.split_count = self.doc.as_ref().and_then(|d| d.split_commit_count(commit));
        self.freezer.stereo_commit = self
            .doc
            .as_ref()
            .is_some_and(|d| d.can_commit_stereo(commit))
            .then_some(false);
        self.freezer.edit &= self.time_range().is_some();
        self.freezer.open = Some(Dialog::Commit);
    }
    fn ask_bounce(&mut self, tracks: BTreeSet<usize>) {
        let Some(doc) = self.doc.as_ref().filter(|_| !tracks.is_empty()) else {
            self.status = "Error · select a track first".into();
            return;
        };
        let odd = |c: char| c.is_control() || r#"\/:*?"<>|"#.contains(c);
        let name = match tracks.iter().collect::<Vec<_>>()[..] {
            [&one] => doc.tracks[one].name.replace(odd, "_"),
            _ => {
                let name = self.path.file_stem().unwrap_or_default();
                name.to_string_lossy().into_owned()
            }
        };
        (self.freezer.bounce.tracks, self.freezer.bounce.name) = (tracks, name);
        self.freezer.open = Some(Dialog::Bounce);
    }
    /// Bounce Mix. It begins with the sources of the last time that are still there.
    pub(super) fn ask_mix(&mut self) {
        // Dialogs and what is under way go first.
        if self.freezer.busy() {
            return;
        }
        let Some(doc) = &self.doc else { return };
        let offered = doc.bounce_sources();
        let mut old = std::mem::take(&mut self.freezer.sources);
        if self.freezer.mixed != self.path {
            self.freezer.mixed.clone_from(&self.path);
            self.freezer.mix.name.clear();
            old.clear();
        }
        let kind = |s: &Source| (std::mem::discriminant(&s.0), s.1.clone());
        // Their places can have moved since.
        let now = |s: &Source| offered.iter().find(|o| kind(o) == kind(s)).cloned();
        let mut sources = old.iter().filter_map(now).collect::<Vec<_>>();
        if sources.is_empty() {
            sources.extend(offered.first().cloned());
        }
        if self.freezer.mix.name.is_empty() {
            let name = self.path.file_stem().unwrap_or_default();
            self.freezer.mix.name = name.to_string_lossy().into_owned();
        }
        (self.freezer.sources, self.freezer.offered) = (sources, offered);
        self.freezer.listening = None;
        self.freezer.artwork.clear();
        self.freezer.open = Some(Dialog::Mix);
    }
    pub(super) fn ask_movie_bounce(&mut self) {
        if let Err(e) = self.save_movie_mix() {
            self.status = format!("Movie bounce · {e}");
        }
    }
    fn save_movie_mix(&mut self) -> Result<()> {
        self.may_render()?;
        if self.needs_real_time() {
            return Err("movie bounce requires an offline mix".into());
        }
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let track = doc
            .video
            .as_ref()
            .filter(|v| !v.offline)
            .ok_or("bring a video track online")?;
        let selected = self.timeline_range();
        let scope = if selected.is_some() {
            "Timeline Selection"
        } else {
            "Through Video End"
        };
        let range = selected.unwrap_or(0..track.end(doc.sample_rate));
        let rate = if doc.sample_rate > 65535 {
            48000
        } else {
            doc.sample_rate
        };
        let stem = self.path.file_stem().unwrap_or_default().to_string_lossy();
        let Some(mut destination) = FileDialog::new()
            .set_title(format!(
                "Bounce {scope} · PNG + Master 24-bit stereo {rate} Hz"
            ))
            .add_filter("QuickTime", &["mov"])
            .set_file_name(format!("{stem} Mix.mov"))
            .save_file()
        else {
            return Ok(());
        };
        if destination.extension().is_none() {
            destination.set_extension("mov");
        }
        self.render("Bounce Movie", move |doc, path, pool, reserved, watch| {
            let made =
                crate::movie::bounce::write(doc, path, pool, reserved, watch, &destination, range)?;
            Ok(Committed {
                files: vec![made],
                ..Default::default()
            })
        })
    }
    /// A single source as one file, for a script.
    pub(super) fn bounce_to(
        &mut self,
        name: String,
        folder: PathBuf,
        source: MixSource,
        range: Option<std::ops::Range<u64>>,
    ) -> Result<()> {
        let options = Mixdown {
            sources: vec![source],
            name,
            folder,
            range,
            stems: false,
            rate: None,
            flac: false,
            ..self.freezer.mix.clone()
        };
        let options = Mixdown {
            format: Default::default(),
            ..options
        };
        self.render("Bounce Mix", move |doc, path, pool, reserved, watch| {
            Ok(Committed {
                files: doc.bounce_mix(path, pool, &options, reserved, watch)?,
                ..Default::default()
            })
        })?;
        if let Some(job) = &mut self.freezer.job {
            job.told = true;
        }
        Ok(())
    }
    /// The entries of the Track menu.
    pub(super) fn render_menu(&mut self, ui: &mut egui::Ui) {
        let all = self.chosen_tracks();
        let off = !all.is_empty() && !self.any_loose(&all);
        let mut item = |name: &str, own: &str, held: Modifiers, key: Option<Button>| {
            let keys = key.map(|k| {
                let keys = egui::KeyboardShortcut::new(held, k);
                key_table::shown_as(ui.ctx(), own, ui.ctx().format_shortcut(&keys))
            });
            let entry = egui::Button::new(name).shortcut_text(keys.unwrap_or_default());
            let hit = ui.add_enabled(!all.is_empty(), entry).clicked();
            if hit {
                ui.close();
            }
            hit
        };
        let name = if off { "Unfreeze" } else { "Freeze" };
        if item(name, "", Modifiers::NONE, None)
            && let Err(e) = self.freeze(&self.chosen_tracks(), !off)
        {
            self.status = format!("Error · {e}");
        }
        if item("Commit…", "Alt+Shift+C", COMMIT.0, Some(COMMIT.1)) {
            self.ask_commit(self.chosen_tracks(), None);
        }
        if item("Bounce…", "Ctrl+Alt+Shift+B", BOUNCE.0, Some(BOUNCE.1)) {
            self.ask_bounce(self.chosen_tracks());
        }
    }
    /// Returns whether a key was one of these commands.
    pub(super) fn render_keys(&mut self, ctx: &egui::Context) -> bool {
        let pressed = |(held, key)| {
            ctx.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(held, key)))
        };
        if pressed(BOUNCE) {
            self.ask_bounce(self.chosen_tracks());
        } else if pressed(COMMIT) {
            self.ask_commit(self.chosen_tracks(), None);
        } else {
            return false;
        }
        true
    }
    /// The light in the toolbar for the whole session.
    pub(super) fn global_freeze(&mut self, ui: &mut egui::Ui, place: Rect) {
        let on = self.any_frozen();
        let ink = if on { BLUE } else { C::from_gray(60) };
        icons::mark(ui, place, "status-freeze", ink);
        let press = ui.interact(place, ui.id().with(GLOBAL), egui::Sense::click());
        press
            .widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, GLOBAL));
        let mut want = None;
        if press.clicked() {
            let held = window::click_keys(&press);
            want = match (held.alt, held.shift, held.command) {
                (true, true, _) => {
                    self.press_render(0, Press::Selected);
                    None
                }
                (true, ..) => Some((!on, Kinds::ALL)),
                (.., true) => Some((!on, self.freezer.kinds)),
                _ => None,
            };
        }
        egui::Popup::context_menu(&press)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                for (name, freeze) in [("Freeze All", true), ("Unfreeze All", false)] {
                    if ui.button(name).clicked() {
                        want = Some((freeze, self.freezer.kinds));
                        ui.close();
                    }
                }
                ui.separator();
                let kinds = &mut self.freezer.kinds;
                ui.checkbox(&mut kinds.audio, "Include all Audio Tracks");
                ui.checkbox(&mut kinds.aux, "Include all Aux Tracks");
                ui.checkbox(&mut kinds.instrument, "Include all Instrument Tracks");
            });
        let all = ui.ctx().format_modifiers(Modifiers::ALT);
        let some = ui.ctx().format_modifiers(Modifiers::COMMAND);
        press.on_hover_text(format!(
            "{all}-click to freeze or unfreeze all tracks, {some}-click only the kinds chosen with a right-click"
        ));
        if let Some((freeze, kinds)) = want
            && let Err(e) = self.freeze(&self.every_track(kinds, freeze), freeze)
        {
            self.status = match freeze {
                true => format!("Error · {e}"),
                false => "Nothing to unfreeze".into(),
            };
        }
    }

    /// The dialog or the progress of a render.
    pub(super) fn freezer_window(&mut self, ctx: &egui::Context) {
        if self.freezer.job.is_some() {
            return self.progress(ctx);
        }
        if self.freezer.pending.is_some() {
            return self.offset_warning(ctx);
        }
        let Some(dialog) = self.freezer.open else {
            return;
        };
        let mut cancel = ctx.input(|i| i.key_pressed(Button::Escape));
        let mut ok = ctx.input(|i| i.key_pressed(Button::Enter));
        // What is committed is an edit. Files are of what the Timeline selection plays.
        let range = match dialog {
            Dialog::Commit => self.time_range(),
            _ => self.timeline_range(),
        };
        let told = self.range_told(range.as_ref());
        let rate = self.doc.as_ref().map_or(0, |d| d.sample_rate);
        let doc = self.doc.as_ref();
        let commit = &self.freezer.commit;
        let aside = doc.is_some_and(|d| d.have_aside(&commit.tracks, false));
        let partial = commit.up_to.is_some_and(|slot| {
            commit
                .tracks
                .iter()
                .filter_map(|&i| doc?.tracks.get(i))
                .any(|t| t.inserts.len() > slot.saturating_add(1))
        });
        self.freezer.outside = self.needs_real_time();
        egui::Modal::new("track render".into()).show(ctx, |ui| match dialog {
            Dialog::Commit => self.freezer.commit_form(
                ui,
                (range.is_some(), aside, partial),
                self.doc.as_ref(),
                &mut ok,
                &mut cancel,
            ),
            Dialog::Bounce => {
                self.freezer
                    .bounce_form(ui, (rate, &told), self.doc.as_ref(), &mut ok, &mut cancel)
            }
            Dialog::Mix => {
                ui.set_width(400.);
                ui.heading("Bounce Mix");
                self.mix_presets(ui);
                self.freezer
                    .mix_form(ui, (rate, &told), &mut ok, &mut cancel)
            }
        });
        if cancel {
            self.freezer.open = None;
            return;
        }
        if !ok {
            return;
        }
        let folder = match dialog {
            Dialog::Commit => PathBuf::new(),
            _ => match self.destination() {
                Ok(Some(folder)) => folder,
                Ok(None) => return,
                Err(e) => {
                    self.status = format!("Error · {e}");
                    return;
                }
            },
        };
        let done = match dialog {
            Dialog::Commit if self.freezer.commit_selection != self.chosen() => {
                Err("Selection changed. Start Commit again.".into())
            }
            Dialog::Commit if self.freezer.inputs && !self.freezer.edit => {
                let options = self.freezer.commit.clone();
                let Some((inputs, _)) = self.freezer.live_bus.clone() else {
                    self.status = "Inputs changed. Start Commit again.".into();
                    return;
                };
                self.render("Commit", move |doc, path, pool, reserved, watch| {
                    doc.commit_bus_inputs(path, pool, &options, &inputs, reserved, watch)
                })
            }
            Dialog::Commit if self.freezer.split && !self.freezer.edit => {
                let options = self.freezer.commit.clone();
                self.render("Commit", move |doc, path, pool, reserved, watch| {
                    doc.commit_split_offsets(path, pool, &options, reserved, watch)
                })
            }
            Dialog::Commit => {
                let mut options = self.freezer.commit.clone();
                options.range = range.filter(|_| self.freezer.edit);
                self.check_offsets(Operation::Commit {
                    options,
                    stereo: self.freezer.stereo_commit == Some(true) && !self.freezer.edit,
                })
            }
            Dialog::Bounce => {
                let mut options = self.freezer.bounce.clone();
                (options.range, options.folder) = (range, folder);
                let import = self.freezer.import;
                self.render("Bounce", move |doc, path, pool, reserved, watch| {
                    let files = doc.bounce_tracks(path, pool, &options, reserved, watch)?;
                    let clips = listed(doc, path, &files, &options.range, import, watch)?;
                    Ok(Committed {
                        files,
                        clips,
                        ..Default::default()
                    })
                })
            }
            Dialog::Mix => {
                let mut options = self.freezer.mix.clone();
                (options.range, options.folder) = (range, folder);
                let sources = self.freezer.sources.iter();
                options.sources = sources.map(|s| s.0.clone()).collect();
                let listening = self.freezer.listening.filter(|_| !options.flac);
                let artwork = if matches!(listening, Some(CopyFormat::Mp3 | CopyFormat::Aac)) {
                    self.freezer.artwork.clone()
                } else {
                    String::new()
                };
                let import = self.freezer.import && listening.is_none();
                let (to, from) = std::sync::mpsc::channel();
                let heard = !self.freezer.offline || self.needs_real_time();
                let mut channels = 0;
                if heard {
                    // It has the output to itself.
                    self.quiet_auditions();
                    if self.playback.is_some() {
                        self.end_playback("Stopped");
                    }
                    channels = match self.open_out(rate) {
                        Ok(out) => u16::try_from(out.channels).unwrap_or(u16::MAX),
                        Err(e) => {
                            self.status = format!("Error · {e}");
                            return;
                        }
                    };
                }
                let done = self.render("Bounce Mix", move |doc, path, pool, reserved, watch| {
                    let cover = compressed::artwork(&artwork)?;
                    let device = Device {
                        play: &|pass| Ok(to.send(pass)?),
                        channels,
                        most: overdub::CHUNK,
                    };
                    let mut files = match heard {
                        true => {
                            doc.bounce_heard(path, pool, &options, reserved, (watch, device))?
                        }
                        false => doc.bounce_mix(path, pool, &options, reserved, watch)?,
                    };
                    if let Some(codec) = listening {
                        codec.append(&mut files, cover.as_deref(), reserved, watch)?;
                    }
                    let clips = listed(doc, path, &files, &options.range, import, watch)?;
                    Ok(Committed {
                        files,
                        clips,
                        ..Default::default()
                    })
                });
                if let Some(job) = self.freezer.job.as_mut().filter(|_| heard && done.is_ok()) {
                    job.heard = Some(Heard {
                        from,
                        pace: None,
                        rate,
                        trouble: None,
                    });
                }
                done
            }
        };
        self.freezer.open = None;
        if let Err(e) = done {
            self.status = format!("Error · {e}");
        }
    }
    /// What of the session a bounce will have.
    fn range_told(&self, range: Option<&std::ops::Range<u64>>) -> String {
        let (Some(range), Some(doc)) = (range, &self.doc) else {
            return "All of the session".into();
        };
        let bars = rulers::Bars::new(doc, &self.score);
        let at = |frame| rulers::show(self.units, frame, &bars);
        format!("{} to {}", at(range.start), at(range.end))
    }
    /// None if the user did not choose one after all.
    fn destination(&self) -> Result<Option<PathBuf>> {
        Ok(match self.freezer.place {
            Place::Folder => Some(self.freezer.folder.clone()),
            Place::Prompt => FileDialog::new().pick_folder(),
            Place::Session => {
                let inside = PathBuf::from(self.freezer.inside.trim());
                let plain = |c| matches!(c, std::path::Component::Normal(_));
                if !inside.components().all(plain) {
                    return Err("choose a folder inside the session folder".into());
                }
                let root = self.path.parent().unwrap_or(std::path::Path::new(""));
                Some(root.join(inside))
            }
        })
    }
    /// Gives the pass of a bounce to the device, and looks after that.
    fn hear_bounce(&mut self) {
        let Some(heard) = self.freezer.job.as_mut().and_then(|j| j.heard.as_mut()) else {
            return;
        };
        let lost = self.ears.has_lost_output();
        // Once all of it is there only the user can cancel it.
        let plays = heard.pace.as_ref().is_some_and(|p| !p.is_whole());
        let mut trouble =
            (plays && lost).then(|| "the output has stopped, so there is no file".to_owned());
        if let Ok(pass) = heard.from.try_recv() {
            heard.pace = Some(pass.pace());
            let out = self.open_out(pass.rate());
            trouble = out
                .and_then(|o| o.bounce(pass))
                .err()
                .map(|e| e.to_string());
        }
        if let (Some(why), Some(job)) = (trouble, &mut self.freezer.job) {
            job.watch.cancel();
            if let Some(heard) = &mut job.heard {
                heard.trouble.get_or_insert(why);
            }
        }
    }
    fn progress(&mut self, ctx: &egui::Context) {
        self.hear_bounce();
        let Some(job) = &self.freezer.job else { return };
        let mut stop = ctx.input(|i| i.key_pressed(Button::Escape));
        egui::Modal::new("track render progress".into()).show(ctx, |ui| {
            ui.set_width(320.);
            ui.heading(job.title);
            ui.label(match job.heard {
                None if job.title == "Bounce Movie" && job.watch.share() >= 1. => {
                    "Finished master mix"
                }
                Some(_) => "Playing in real time…",
                None => "Rendering audio…",
            });
            if job.title == "Bounce Movie" && job.watch.share() >= 1. {
                ui.spinner();
                ui.label("Writing pictures and audio…");
            } else {
                let bar = egui::ProgressBar::new(job.watch.share()).show_percentage();
                ui.add(bar.fill(PICKED));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let size = vec2(78., 17.);
                stop |= ui.add(egui::Button::new("Cancel").min_size(size)).clicked();
            });
        });
        // Ahead of the result, which can come in the same frame.
        if stop {
            job.watch.cancel();
        }
        if job.worker.as_ref().is_none_or(|w| w.is_finished()) {
            let told = job.told;
            let done = self.finish_render();
            if told {
                self.end_script_bounce(&done);
            }
            if let Err(e) = done {
                self.status = format!("Error · {e}");
            }
            ctx.request_repaint();
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(50));
    }
}
const GLOBAL: &str = "Global Freeze Tracks";
const COMMIT: (Modifiers, Button) = (Modifiers::ALT.plus(Modifiers::SHIFT), Button::C);
const BOUNCE: (Modifiers, Button) = (
    Modifiers::COMMAND
        .plus(Modifiers::ALT)
        .plus(Modifiers::SHIFT),
    Button::B,
);

fn group(ui: &mut egui::Ui, name: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(4.);
    ui.label(RichText::new(name).color(HEAD).strong());
    ui.indent(name, add);
}
fn choice<T: PartialEq + Copy>(
    ui: &mut egui::Ui,
    id: &str,
    now: &mut T,
    all: &[(T, &'static str)],
) {
    let shown = named(all, *now);
    egui::ComboBox::from_id_salt(id)
        .width(170.)
        .selected_text(shown)
        .show_ui(ui, |ui| {
            for (value, name) in all {
                ui.selectable_value(now, *value, *name);
            }
        });
}
/// The next or previous of a list, stopping at its ends.
fn step<T: PartialEq + Copy>(now: &mut T, all: &[(T, &'static str)], by: isize) {
    let at = all.iter().position(|a| a.0 == *now).unwrap_or(0);
    let to = at.saturating_add_signed(by).min(all.len() - 1);
    *now = all[to].0;
}
/// Renders never wait for the clock here, as no hardware takes part in them.
fn offline(ui: &mut egui::Ui) {
    let mut on = true;
    let offline = ui.add_enabled(false, egui::Checkbox::new(&mut on, "Offline"));
    offline.on_disabled_hover_text("Tracks always render faster than real time");
}
fn finish(ui: &mut egui::Ui, name: &str, ok: &mut bool, cancel: &mut bool) {
    ui.separator();
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let size = vec2(78., 17.);
        let main = egui::Button::new(name).fill(PICKED).min_size(size);
        *ok |= ui.add(main).clicked();
        *cancel |= ui.add(egui::Button::new("Cancel").min_size(size)).clicked();
    });
}
impl Freezer {
    /// `aside` is whether the tracks have playlists that are not showing.
    fn commit_form(
        &mut self,
        ui: &mut egui::Ui,
        (ranged, aside, partial): (bool, bool, bool),
        doc: Option<&Session>,
        ok: &mut bool,
        cancel: &mut bool,
    ) {
        const WHAT: [(bool, &str); 2] = [(false, "Selected Tracks"), (true, "Edit Selection")];
        let options = &mut self.commit;
        let hit = |key| ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, key));
        if ranged && (hit(Button::ArrowUp) || hit(Button::ArrowDown)) {
            self.edit = !self.edit;
        }
        if hit(Button::ArrowLeft) {
            step(&mut options.source, &SOURCES, -1);
        }
        if hit(Button::ArrowRight) {
            step(&mut options.source, &SOURCES, 1);
        }
        ui.set_width(300.);
        ui.heading("Commit Tracks");
        ui.horizontal(|ui| {
            ui.label("Commit:");
            choice(
                ui,
                "commit",
                &mut self.edit,
                &WHAT[..1 + usize::from(ranged)],
            );
        });
        if !self.edit
            && let (Some((inputs, count)), Some(doc)) = (&self.live_bus, doc)
        {
            ui.checkbox(
                &mut self.inputs,
                format!("Commit inputs · keep bus live ({count} tracks)"),
            );
            if self.inputs {
                self.split = false;
                ui.label("Print one stereo track per input offset. The bus keeps its inserts, automation and delay. Undo restores these routes together.");
                egui::ScrollArea::vertical()
                    .max_height(116.)
                    .show(ui, |ui| {
                        for &i in inputs {
                            if let Some(t) = doc.tracks.get(i) {
                                let action = if t.routing.output.is_some() {
                                    "Make inactive"
                                } else {
                                    "Remove bus sends"
                                };
                                ui.label(format!("{action} · {}", t.name));
                            }
                        }
                    });
                offline(ui);
                finish(ui, "OK", ok, cancel);
                return;
            }
        } else {
            self.inputs = false;
        }
        if !self.edit
            && let Some(count) = self.split_count
        {
            ui.checkbox(&mut self.split, format!("Split by input delay ({count} tracks)"))
                .on_hover_text("Keep different input delays live across seeks and loop turns. Each delay gets its own committed track.");
        } else {
            self.split = false;
        }
        if let Some(stereo) = &mut self.stereo_commit {
            if self.edit {
                *stereo = false;
            } else {
                ui.checkbox(stereo, "Commit stereo output").on_hover_text("Print the Down Mixer output, including any supported stereo effects after it, as one stereo track. Leave unchecked for one track per surround pair.");
            }
        }
        ui.checkbox(&mut options.consolidate, "Consolidate Clips");
        group(ui, "Render Automation", |ui| {
            ui.checkbox(&mut options.volume, "Volume and Mute");
            ui.checkbox(&mut options.pan, "Pan");
            if partial && (options.volume || options.pan) {
                ui.label("The selected controls print before any remaining inserts and post-insert saturation. This can change the sound. Clear both boxes to keep the original order.");
            }
        });
        group(ui, "Copy", |ui| {
            ui.checkbox(&mut options.sends, "Sends");
            ui.checkbox(&mut options.groups, "Group Assignments");
        });
        ui.add_space(4.);
        ui.checkbox(&mut options.after_last, "Insert After Last Selected Track");
        ui.horizontal(|ui| {
            ui.label("Source Tracks:");
            choice(ui, "source tracks", &mut options.source, &SOURCES);
        });
        if aside && options.source == CommitSource::Delete {
            ui.label("The alternate playlists of the source tracks are deleted with them.");
        }
        offline(ui);
        finish(ui, "OK", ok, cancel);
    }
    fn bounce_form(
        &mut self,
        ui: &mut egui::Ui,
        (rate, told): (u32, &str),
        doc: Option<&Session>,
        ok: &mut bool,
        cancel: &mut bool,
    ) {
        let options = &mut self.bounce;
        ui.set_width(400.);
        ui.heading("Track Bounce");
        if options
            .tracks
            .iter()
            .filter_map(|&i| doc?.tracks.get(i))
            .any(|t| t.routing.wide.is_some())
        {
            ui.label("Unfreeze first. A final active Down Mixer prints stereo if its bypass is fixed. Follow Down Mixer directly with a stereo-only effect such as Bro Width to print the stereo mix even during bypass changes. Use Bounce Mix for all channels.");
        }
        egui::Grid::new("track bounce")
            .num_columns(2)
            .show(ui, |ui| {
                ui.label("File Name:");
                let edit = egui::TextEdit::singleline(&mut options.name).desired_width(270.);
                let edit = ui.add(edit);
                if ui.memory(|m| m.focused().is_none()) && !*ok {
                    edit.request_focus();
                }
                ui.end_row();
                file_rows(
                    ui,
                    &mut options.format,
                    (&mut options.depth, &mut options.flac),
                    None,
                    (rate, told),
                );
            });
        group(ui, "Render Automation", |ui| {
            ui.checkbox(&mut options.volume, "Volume");
            ui.checkbox(&mut options.pan, "Pan");
        });
        self.location(ui);
        ui.add_space(4.);
        import_after(ui, &mut self.import, !self.bounce.flac);
        offline(ui);
        finish(ui, "Bounce", ok, cancel);
    }
    fn mix_form(
        &mut self,
        ui: &mut egui::Ui,
        (rate, told): (u32, &str),
        ok: &mut bool,
        cancel: &mut bool,
    ) {
        ui.set_width(400.);
        egui::Grid::new("bounce mix").num_columns(2).show(ui, |ui| {
            let options = &mut self.mix;
            ui.label("File Name:");
            let edit = egui::TextEdit::singleline(&mut options.name).desired_width(270.);
            let edit = ui.add(edit);
            if ui.memory(|m| m.focused().is_none()) && !*ok {
                edit.request_focus();
            }
            ui.end_row();
            source_rows(ui, &mut self.sources, &self.offered);
            let to = Some(&mut options.rate);
            file_rows(
                ui,
                &mut options.format,
                (&mut options.depth, &mut options.flac),
                to,
                (rate, told),
            );
        });
        self.location(ui);
        ui.add_space(4.);
        if self.sources.iter().any(|s| {
            matches!(
                s.0,
                MixSource::OutputSpeaker(..) | MixSource::BusSpeaker(..)
            )
        }) {
            self.mix.stems = false;
            ui.label(
                "Each selected speaker prints one mono file. Select complete paths for stems.",
            );
        } else {
            ui.checkbox(&mut self.mix.stems, "Stems: One File per Track")
                .on_hover_text("Writes each track that plays or sends into a source by itself");
        }
        if self.mix.flac {
            self.listening = None;
        } else {
            ui.horizontal(|ui| {
                ui.label("Listening copy:");
                choice(
                    ui,
                    "listening copy",
                    &mut self.listening,
                    &[
                        (None, "None"),
                        (Some(CopyFormat::Mp3), "MP3"),
                        (Some(CopyFormat::Vorbis), "Ogg Vorbis"),
                        (Some(CopyFormat::Aac), "AAC (M4A)"),
                    ],
                );
            });
            if self.listening.is_some() {
                ui.label("Uses local FFmpeg for mono or stereo WAV at 44.1 or 48 kHz. A failed encode cancels the bounce.");
            }
        }
        if matches!(self.listening, Some(CopyFormat::Mp3 | CopyFormat::Aac)) {
            ui.label("Optional JPEG cover including its metadata");
            ui.add(
                egui::TextEdit::singleline(&mut self.artwork)
                    .hint_text("Full path to JPEG, up to 8 MiB"),
            );
        } else {
            self.artwork.clear();
        }
        let fits = self.mix.rate.is_none() && !self.mix.flac && self.listening.is_none();
        import_after(ui, &mut self.import, fits);
        let mut on = self.offline && !self.outside;
        let tick = ui.add_enabled(!self.outside, egui::Checkbox::new(&mut on, "Offline"));
        let tick = tick.on_hover_text("Turn this off to bounce in real time and hear it");
        if tick.changed() {
            self.offline = on;
        }
        if self.outside {
            ui.label("Hardware inserts only play in real time");
        }
        finish(ui, "Bounce", ok, cancel);
    }
    /// Where the files go.
    fn location(&mut self, ui: &mut egui::Ui) {
        group(ui, "Location", |ui| {
            ui.horizontal(|ui| {
                skin::radio_value(ui, &mut self.place, Place::Session, "Session Folder:");
                let edit = egui::TextEdit::singleline(&mut self.inside).desired_width(190.);
                if ui.add(edit).changed() {
                    self.place = Place::Session;
                }
            });
            skin::radio_value(ui, &mut self.place, Place::Prompt, "Prompt for Location");
            ui.horizontal(|ui| {
                skin::radio_value(ui, &mut self.place, Place::Folder, "Directory:");
                let shown = self.folder.display().to_string();
                ui.add_sized([170., 18.], egui::Label::new(shown).truncate());
                if ui.button("Choose…").clicked()
                    && let Some(folder) =
                        FileDialog::new().set_directory(&self.folder).pick_folder()
                {
                    (self.folder, self.place) = (folder, Place::Folder);
                }
            });
        });
    }
}
/// The session takes only files at its own rate that are not packed.
fn import_after(ui: &mut egui::Ui, on: &mut bool, fits: bool) {
    *on &= fits;
    ui.add_enabled(fits, egui::Checkbox::new(on, "Import After Bounce"));
}
/// Clips of the finished files, if they are wanted.
fn listed(
    doc: &Session,
    path: &std::path::Path,
    files: &[NewFile],
    range: &Option<std::ops::Range<u64>>,
    import: bool,
    watch: &Watch,
) -> Result<Vec<Clip>> {
    if !import {
        return Ok(vec![]);
    }
    let at = range.as_ref().map_or(0, |r| r.start);
    doc.clips_of(path, files, at, watch).map_err(|e| {
        if e.is::<Cancelled>() {
            return discard(files, e);
        }
        // The files are good, whatever becomes of the list.
        let first = files.first().map(|f| f.display().to_string());
        let first = first.unwrap_or_default();
        format!("bounced to {first}, but not into the Clip List ({e})").into()
    })
}
/// What bounced files are like.
fn file_rows(
    ui: &mut egui::Ui,
    format: &mut Format,
    (depth, flac): (&mut Depth, &mut bool),
    to: Option<&mut Option<(u32, Quality)>>,
    (rate, told): (u32, &str),
) {
    ui.label("File Type:");
    choice(ui, "file type", flac, &[(false, "WAV"), (true, "FLAC")]);
    ui.end_row();
    ui.label("File Format:");
    choice(ui, "file format", format, &FORMATS);
    ui.end_row();
    ui.label("Bit Depth:");
    // FLAC holds whole numbers alone.
    let most = if *flac { 2 } else { DEPTHS.len() };
    if !DEPTHS[..most].iter().any(|d| d.0 == *depth) {
        *depth = Depth::Int24;
    }
    choice(ui, "bit depth", depth, &DEPTHS[..most]);
    ui.end_row();
    ui.label("Sample Rate:");
    let name = |hz: u32| format!("{} kHz", f64::from(hz) / 1000.);
    match to {
        None => _ = ui.label(name(rate)),
        Some(to) => {
            *to = to.filter(|t| t.0 != rate);
            let how = to.map_or(Quality::default(), |t| t.1);
            egui::ComboBox::from_id_salt("bounce rate")
                .width(170.)
                .selected_text(name(to.map_or(rate, |t| t.0)))
                .show_ui(ui, |ui| {
                    let all = audio_io::RATES.into_iter().filter(|hz| *hz != rate);
                    for one in std::iter::once(None).chain(all.map(|hz| Some((hz, how)))) {
                        ui.selectable_value(to, one, name(one.map_or(rate, |t| t.0)));
                    }
                });
            if let Some((_, how)) = to {
                ui.end_row();
                ui.label("Conversion Quality:");
                rates::quality(ui, how);
            }
        }
    }
    ui.end_row();
    ui.label("Range:");
    ui.label(told);
    ui.end_row();
}
/// A row for each source, every one with what no other row has.
fn source_rows(ui: &mut egui::Ui, sources: &mut Vec<Source>, offered: &[Source]) {
    let rest = offered.iter().filter(|o| !sources.contains(o));
    let rest = rest.cloned().collect::<Vec<_>>();
    let (mut add, mut remove) = (false, None);
    let count = sources.len();
    for (n, own) in sources.iter_mut().enumerate() {
        ui.label(if n == 0 { "Mix Source:" } else { "" });
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt(("mix source", n))
                .width(170.)
                .selected_text(&own.1)
                .show_ui(ui, |ui| {
                    for title in ["Output", "Bus", "Output speakers", "Bus speakers"] {
                        let is = |s: &Source| match s.0 {
                            MixSource::Master|MixSource::Output(_) => "Output",
                            MixSource::Bus(_) => "Bus",
                            MixSource::OutputSpeaker(..) => "Output speakers",
                            MixSource::BusSpeaker(..) => "Bus speakers",
                        }==title;
                        let all = offered.iter().filter(|o| is(o));
                        let mut all = all.filter(|o| *o == own || rest.contains(o)).peekable();
                        if all.peek().is_some() {
                            ui.label(RichText::new(title).color(HEAD).strong());
                        }
                        for one in all.cloned().collect::<Vec<_>>() {
                            let name = one.1.clone();
                            ui.selectable_value(own, one, name);
                        }
                    }
                });
            let small = |text| egui::Button::new(text).min_size(vec2(18., 17.));
            if count > 1 {
                let less = ui.add(small("−")).on_hover_text("Remove this source");
                remove = less.clicked().then_some(n).or(remove);
            }
            if n + 1 == count {
                let room = count < MOST_SOURCES && !rest.is_empty();
                let more = ui.add_enabled(room, small("+"));
                add = more
                    .on_hover_text("Bounce another source as well")
                    .clicked();
            }
        });
        ui.end_row();
    }
    if let Some(n) = remove {
        sources.remove(n);
    } else if add {
        sources.extend(rest.into_iter().next());
    }
}

#[cfg(test)]
#[path = "freeze_tests.rs"]
mod tests;
