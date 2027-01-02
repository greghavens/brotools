//! The video track above all others, its window, and the thread that reads pictures.
//!
//! The picture follows what is heard, by the clock of the audio device. One that comes too
//! late is left out, and no audio ever waits for it.
use super::*;
mod optimized;
use crate::movie::{self, Movie, Picture, Reader, Stop};
use brotools_engine::video::{Cut, Shot, movie_file};
use egui::Pos2;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        Condvar, Mutex, MutexGuard, PoisonError,
        mpsc::{Receiver, TryRecvError, sync_channel},
    },
};

pub(super) const HIGH: f32 = 44.;
/// Pictures that are made ready ahead, and how many bytes they may take together.
const AHEAD: u64 = 8;
const ROOM: usize = 128 << 20;
/// As many pictures as can pass between two looks without being another place.
const NEAR: u64 = 48;
/// Small pictures on the timeline: how wide a place each has, and how many are kept.
const SMALL: f32 = 64.;
const KEPT: usize = 256;

fn lock<T>(own: &Mutex<T>) -> MutexGuard<'_, T> {
    own.lock().unwrap_or_else(PoisonError::into_inner)
}
/// A picture of a movie.
type Which = (PathBuf, u64);
/// What the window needs.
#[derive(Clone, PartialEq)]
struct Want {
    /// Another place, clip or session has another number, and takes nothing of the last one.
    turn: u64,
    which: Which,
    /// The last picture that belongs to it, and whether those after this one follow.
    last: u64,
    runs: bool,
}
#[derive(Default)]
struct Board {
    want: Option<Want>,
    /// Small ones, when nothing else is to be done.
    small: VecDeque<Which>,
    ready: VecDeque<(Which, Arc<Picture>)>,
    made: Vec<(Which, Option<Picture>)>,
    /// Pictures of this turn that cannot be shown, and why.
    bad: Vec<(Which, String)>,
    over: bool,
}
impl Board {
    /// What is to be shown from now on, or nothing. Whatever was made for another turn is
    /// given up.
    fn ask(&mut self, want: Option<Want>) {
        let turn = |w: &Option<Want>| w.as_ref().map(|w| w.turn);
        if turn(&self.want) != turn(&want) {
            let which = want.as_ref().map(|w| &w.which);
            self.ready.retain(|p| Some(&p.0) == which);
            self.bad.clear();
        }
        self.want = want;
    }
}
/// Reads pictures on a thread of its own, which ends with this.
struct Viewer {
    shared: Arc<(Mutex<Board>, Condvar)>,
    /// The programs that it reads the pictures and the small ones from.
    stops: [Arc<Stop>; 2],
}
impl Viewer {
    fn new(ctx: &egui::Context) -> Result<Self> {
        let shared = Arc::new((Mutex::new(Board::default()), Condvar::new()));
        let stops: [Arc<Stop>; 2] = Default::default();
        let (theirs, programs, ctx) = (shared.clone(), stops.clone(), ctx.clone());
        let thread = std::thread::Builder::new().name("video".into());
        thread.spawn(move || show(&theirs, &programs, &ctx))?;
        Ok(Self { shared, stops })
    }
    fn board(&self) -> MutexGuard<'_, Board> {
        lock(&self.shared.0)
    }
    fn ask(&self, want: Option<Want>) {
        let mut board = self.board();
        if board.want == want {
            return;
        }
        let other = board.want.as_ref().map(|w| w.turn) != want.as_ref().map(|w| w.turn);
        board.ask(want);
        drop(board);
        if other {
            // Nobody waits any longer for what was asked for before.
            let soon = Duration::from_millis(500);
            self.stops.iter().for_each(|s| s.hurry(soon));
        }
        self.shared.1.notify_all();
    }
}
impl Drop for Viewer {
    fn drop(&mut self) {
        self.board().over = true;
        self.shared.1.notify_all();
        self.stops.iter().for_each(|s| s.end());
    }
}
enum Job {
    Show(u64, Which),
    Small(Which),
}
/// What is to be done next, if anything.
fn next(board: &mut Board) -> Option<Job> {
    if let Some(want) = &board.want {
        let (path, n) = &want.which;
        let bytes = board.ready.iter().map(|p| p.1.pixels.len()).sum::<usize>();
        let known = |at: u64| {
            let is = |w: &Which| w.0 == *path && w.1 == at;
            board.ready.iter().any(|p| is(&p.0)) || board.bad.iter().any(|b| is(&b.0))
        };
        let last = match want.runs && bytes < ROOM {
            true => n.saturating_add(AHEAD).min(want.last),
            false => *n,
        };
        if let Some(at) = (*n..=last).find(|at| !known(*at)) {
            return Some(Job::Show(want.turn, (path.clone(), at)));
        }
    }
    board.small.pop_front().map(Job::Small)
}
fn show((board, call): &(Mutex<Board>, Condvar), stops: &[Arc<Stop>; 2], ctx: &egui::Context) {
    // The movie that was read last stays open, and another one for the small pictures.
    let mut open: [Option<Reader>; 2] = [None, None];
    loop {
        let job = {
            let mut own = lock(board);
            loop {
                if own.over {
                    return;
                }
                if let Some(job) = next(&mut own) {
                    break job;
                }
                // Nothing stays open that nobody asks for.
                open[1] = None;
                if own.want.is_none() {
                    open[0] = None;
                }
                own = call.wait(own).unwrap_or_else(PoisonError::into_inner);
            }
        };
        let (at, (path, n)) = match &job {
            Job::Show(_, which) => (0, which),
            Job::Small(which) => (1, which),
        };
        let made = (|| {
            if open[at].as_ref().is_none_or(|r| r.movie.path != *path) {
                open[at] = None;
                open[at] = Some(Reader::new(movie::open(path)?, stops[at].clone())?);
            }
            open[at].as_mut().ok_or("no movie")?.picture(*n)
        })();
        let mut own = lock(board);
        match job {
            Job::Show(turn, which) => {
                let Some(want) = own.want.clone().filter(|w| w.turn == turn) else {
                    continue;
                };
                match made {
                    Ok(picture) => {
                        // Those that have passed make room. This one shows even if it is
                        // late, and the next is that which belongs here by then.
                        let now = want.which.1;
                        let near = now..=now.saturating_add(AHEAD);
                        own.ready
                            .retain(|p| p.0.0 == which.0 && near.contains(&p.0.1));
                        own.ready.push_back((which, Arc::new(picture)));
                    }
                    Err(e) => own.bad.push((which, e.to_string())),
                }
            }
            Job::Small(which) => {
                let small = made.ok().map(|p| shrunk(&p));
                own.made.push((which, small));
            }
        }
        drop(own);
        ctx.request_repaint();
    }
}
/// As high as the track, and as wide as that makes it.
fn shrunk(own: &Picture) -> Picture {
    let [wide, high] = own.size.map(|n| n as usize);
    let less = high.min(HIGH as usize * 2);
    let size = [(wide * less / high).max(1), less];
    let mut pixels = Vec::with_capacity(size[0] * size[1] * 4);
    for y in 0..size[1] {
        for x in 0..size[0] {
            let at = (y * high / size[1] * wide + x * wide / size[0]) * 4;
            pixels.extend(&own.pixels[at..at + 4]);
        }
    }
    Picture {
        size: size.map(|n| n as u32),
        pixels,
    }
}
fn image(own: &Picture) -> egui::ColorImage {
    egui::ColorImage::from_rgba_unmultiplied(own.size.map(|n| n as usize), &own.pixels)
}

/// Where a movie that is being imported goes.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    Start,
    Insertion,
}
#[derive(Default, Clone, Copy, PartialEq)]
enum Destination {
    #[default]
    Main,
    New,
    Other(usize),
}
enum Asked {
    Optimize(optimized::Dialog),
    /// It is being looked into.
    Looks(Receiver<std::result::Result<Movie, String>>),
    /// Where it goes, and whether its sound comes along.
    Ready(Box<Movie>, Place, bool),
    /// Its sound is being written. Both go there together once it is.
    Sounds(Sounds),
}
/// The sound of a movie on its way, which is given up with this.
struct Sounds {
    from: Receiver<std::result::Result<tempfile::NamedTempFile, String>>,
    stop: Arc<Stop>,
    movie: Box<Movie>,
    start: u64,
}
impl Drop for Sounds {
    fn drop(&mut self) {
        self.stop.end();
    }
}
/// The picture in the window: which one, of which turn, and where it begins.
struct Shown {
    turn: u64,
    which: Which,
    since: u64,
    texture: egui::TextureHandle,
}
#[derive(Clone, Copy)]
enum Hold {
    Move(usize, f32),
    Trim(usize, bool),
}
#[derive(Default)]
pub(super) struct Videos {
    pub open: bool,
    pub universe: bool,
    thumbnail_size: u8,
    drag: Option<(usize, bool)>,
    /// The picture fills the window, whatever its shape is.
    stretch: bool,
    viewer: Option<Viewer>,
    shown: Option<Shown>,
    /// The number of the present turn, and what it is about: the clip, where that begins, and
    /// the picture it is at.
    turn: u64,
    about: Option<(PathBuf, u64, u64)>,
    small: BTreeMap<Which, Option<egui::TextureHandle>>,
    asked: Option<Asked>,
    chosen: Option<usize>,
    lane: usize,
    destination: Destination,
    thumbnails: Vec<Which>,
    hold: Option<Hold>,
}

impl Videos {
    /// Another session, which has nothing to do with any of this.
    pub fn reset(&mut self) {
        *self = Self {
            open: self.open,
            stretch: self.stretch,
            ..Self::default()
        };
    }
    /// An edit was made, after which clips can have other numbers.
    pub fn let_go(&mut self) {
        (self.chosen, self.hold, self.drag) = (None, None, None);
    }
    /// Nothing is to be seen here.
    fn clear(&mut self) {
        (self.shown, self.about) = (None, None);
        if let Some(viewer) = &self.viewer {
            viewer.ask(None);
        }
    }
}
/// Where in a loop something is heard that was thought to be here. `turns` is how often it
/// has come round, and the loops are those of the last round and of this one.
pub(super) fn looped(at: f64, turns: u64, [was, now]: [Option<std::ops::Range<u64>>; 2]) -> f64 {
    let ends = |r: std::ops::Range<u64>| (r.start as f64, r.end as f64);
    match (was.map(ends), now.map(ends)) {
        // The device is late, and this is the end of the last round.
        (Some((from, to)), Some((start, _))) if turns > 0 && at < start => {
            (to - (start - at)).max(from)
        }
        (_, Some((from, to))) if at >= to && to > from => from + (at - to) % (to - from),
        _ => at,
    }
}
impl Studio {
    pub(super) fn has_video(&self) -> bool {
        self.doc.as_ref().is_some_and(|d| d.video.is_some())
    }
    fn cut_video(&mut self, cut: Cut) {
        self.action(edits::Command::Video(cut).into());
    }
    pub(super) fn video_keys(&mut self, ctx: &egui::Context) -> bool {
        use egui::{Key, KeyboardShortcut, Modifiers};
        let pressed =
            |held, key| ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(held, key)));
        let all = Modifiers::COMMAND;
        if pressed(all | Modifiers::ALT | Modifiers::SHIFT, Key::I) {
            self.ask_video();
        } else if pressed(all, Key::Num9) {
            self.videos.open = self.turned(self.videos.open);
        } else if self.has_video() && pressed(all | Modifiers::SHIFT, Key::J) {
            self.cut_video(Cut::Offline);
        } else {
            return false;
        }
        true
    }
    /// Import Video.
    pub(super) fn ask_video(&mut self) {
        if self.original.is_some() {
            self.status = "Error · a PTX session keeps no video track here. Save it as a \
                           Bro Tools session first"
                .into();
            return;
        }
        if self.doc.is_none() || self.dialog_open() || self.tape.live.is_some() {
            return;
        }
        let file = FileDialog::new()
            .set_title("Import Video")
            .add_filter("Movies", &["mov", "mp4", "m4v", "avi"])
            .pick_file();
        if let Some(path) = file {
            self.look_into_video(path);
        }
    }
    fn look_into_video(&mut self, path: PathBuf) {
        self.videos.destination = Destination::Main;
        let (say, said) = sync_channel(1);
        let thread = std::thread::Builder::new().name("video file".into());
        let work = move || _ = say.send(movie::open(&path).map_err(|e| e.to_string()));
        match thread.spawn(work) {
            Ok(_) => self.videos.asked = Some(Asked::Looks(said)),
            Err(e) => self.status = format!("Error · {e}"),
        }
    }
    pub(super) fn asks_video(&self) -> bool {
        matches!(
            self.videos.asked,
            Some(Asked::Ready(..) | Asked::Optimize(_))
        )
    }
    /// Looks after an import, and asks where the movie goes.
    pub(super) fn poll_video(&mut self, ctx: &egui::Context) {
        let Some(asked) = self.videos.asked.take() else {
            return;
        };
        let again = Duration::from_millis(50);
        self.videos.asked = match asked {
            Asked::Optimize(dialog) => dialog.poll(ctx, &mut self.status),
            Asked::Looks(from) => match from.try_recv() {
                Ok(Ok(movie)) => {
                    let sounds = movie.sound_late().is_some();
                    Some(Asked::Ready(Box::new(movie), Place::Start, sounds))
                }
                Ok(Err(e)) => {
                    self.status = format!("Error · {e}");
                    None
                }
                Err(TryRecvError::Empty) => {
                    ctx.request_repaint_after(again);
                    Some(Asked::Looks(from))
                }
                Err(TryRecvError::Disconnected) => None,
            },
            Asked::Ready(movie, mut place, mut sounds) => {
                let mut done = None;
                let answer = egui::Modal::new("video".into()).show(ctx, |ui| {
                    ui.heading("Video Import Options");
                    let [wide, high] = movie.size;
                    let pace = f64::from(movie.pace[0]) / f64::from(movie.pace[1]);
                    let name = movie.path.file_name().unwrap_or_default();
                    ui.label(format!(
                        "{} · {wide} × {high} · {pace:.3} frames per second",
                        name.to_string_lossy()
                    ));
                    if movie.timing.is_some() {
                        ui.label("Variable frame rate · using individual picture times");
                    }
                    if !movie.is_own() && movie::ffmpeg().is_none() {
                        ui.colored_label(C::LIGHT_RED, movie::MISSING);
                    }
                    if let Some(video) = self.doc.as_ref().and_then(|d| d.video.as_ref()) {
                        let to = &mut self.videos.destination;
                        let title = match *to {
                            Destination::Main => format!("{} · Main", video.name),
                            Destination::New => "New Main Video Track".to_owned(),
                            Destination::Other(i) => video
                                .others
                                .get(i)
                                .map_or_else(|| "Missing track".into(), |v| v.name.clone()),
                        };
                        egui::ComboBox::from_label("Video Track")
                            .selected_text(title)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(to, Destination::New, "New Main Video Track");
                                ui.selectable_value(
                                    to,
                                    Destination::Main,
                                    format!("{} · Main", video.name),
                                );
                                for (i, track) in video.others.iter().enumerate() {
                                    ui.selectable_value(to, Destination::Other(i), &track.name);
                                }
                            });
                    }
                    ui.label("Location");
                    skin::radio_value(ui, &mut place, Place::Start, "Session Start");
                    skin::radio_value(ui, &mut place, Place::Insertion, "Insertion");
                    let from = egui::Checkbox::new(&mut sounds, "Import Audio from File");
                    ui.add_enabled(movie.sound_late().is_some(), from);
                    ui.horizontal(|ui| {
                        if ui.button("Cancel").clicked() {
                            done = Some(false);
                        }
                        if ui.button("OK").clicked() {
                            done = Some(true);
                        }
                    });
                });
                match done.or(answer.should_close().then_some(false)) {
                    None => Some(Asked::Ready(movie, place, sounds)),
                    Some(false) => None,
                    Some(true) => self.take_video(movie, place, sounds),
                }
            }
            Asked::Sounds(own) => match own.from.try_recv() {
                Ok(Ok(file)) => {
                    self.commit_video(&own.movie, own.start, Some(file));
                    None
                }
                Ok(Err(e)) => {
                    self.status = format!("Error · the video was not imported: {e}");
                    None
                }
                Err(TryRecvError::Empty) => {
                    ctx.request_repaint_after(again);
                    Some(Asked::Sounds(own))
                }
                Err(TryRecvError::Disconnected) => None,
            },
        };
    }
    fn take_video(&mut self, movie: Box<Movie>, place: Place, sounds: bool) -> Option<Asked> {
        let start = if place == Place::Start {
            0
        } else {
            self.insertion()
        };
        if !sounds {
            self.commit_video(&movie, start, None);
            return None;
        }
        // The picture waits for the sound, so that both are one edit of this session.
        let hz = self.doc.as_ref()?.sample_rate;
        let folder = self.path.parent()?.join("Audio Files");
        let (say, from) = sync_channel(1);
        let stop = Arc::<Stop>::default();
        let (own, theirs) = (movie.clone(), stop.clone());
        let work = move || {
            let write = || -> Result<tempfile::NamedTempFile> {
                std::fs::create_dir_all(&folder)?;
                let mut how = tempfile::Builder::new();
                let file = how.prefix("video-").suffix(".wav").tempfile_in(&folder)?;
                own.write_sound(hz, file.reopen()?, &theirs)?;
                Ok(file)
            };
            let _ = say.send(write().map_err(|e| e.to_string()));
        };
        let thread = std::thread::Builder::new().name("video sound".into());
        thread.spawn(work).ok()?;
        self.status = "Taking the sound out of the movie…".into();
        Some(Asked::Sounds(Sounds {
            from,
            stop,
            movie,
            start,
        }))
    }
    fn commit_video(&mut self, movie: &Movie, at: u64, sound: Option<tempfile::NamedTempFile>) {
        match self.add_video(movie, at, sound) {
            Ok(()) => {
                self.videos.open = true;
                self.reveals();
                let words = self.uneven_words().map(|w| format!(" · {w}"));
                self.status = format!("Video imported{}", words.unwrap_or_default());
            }
            Err(e) => self.status = format!("Error · the video was not imported: {e}"),
        }
    }
    /// Picture and sound in one edit, each as late as it lies in the movie.
    fn add_video(
        &mut self,
        movie: &Movie,
        at: u64,
        sound: Option<tempfile::NamedTempFile>,
    ) -> Result<()> {
        self.commit_pending_mix();
        let before = self.doc.clone().ok_or("open a session")?;
        let mut next = before.clone();
        let late = |seconds: f64| {
            let own = (seconds * f64::from(before.sample_rate)).round() as u64;
            at.saturating_add(own)
        };
        let shot = Shot {
            media: movie.path.clone(),
            start: late(movie.late),
            first: 0,
            count: movie.count,
            whole: movie.count,
            pace: movie.pace,
            timing: movie.timing.clone(),
            muted: false,
        };
        let edit = match self.videos.destination {
            Destination::New => Cut::NewTrack(shot),
            Destination::Main => Cut::Add(shot),
            Destination::Other(index) => Cut::Lane(index + 1, Box::new(Cut::Add(shot))),
        };
        next.cut_video(&edit)?;
        if let Some(sound) = sound {
            let folder = sound.path().parent().ok_or("no folder")?.to_owned();
            let name = movie.path.file_stem().unwrap_or_default().to_string_lossy();
            let named = |n: u32| match n {
                0 => folder.join(format!("{name}.wav")),
                n => folder.join(format!("{name}-{n:02}.wav")),
            };
            let free = (0..1_000).map(named).find(|p| !p.exists());
            let file = free.ok_or("there are too many files of this name")?;
            sound.persist_noclobber(&file)?;
            let mut own = Session::stems(&self.path, &[file])?;
            let start = late(movie.sound_late().unwrap_or_default());
            let clips = own.tracks.iter_mut().flat_map(|t| &mut t.clips);
            clips.for_each(|c| c.start = start);
            own.bind_media(&self.path)?;
            next.tracks.append(&mut own.tracks);
        }
        self.refresh(next, self.path.clone(), self.pool.clone())?;
        self.history.record(before);
        Ok(())
    }
    /// What is wrong with the pace of the video, if so.
    fn uneven_words(&self) -> Option<String> {
        let doc = self.doc.as_ref()?;
        let shot = doc.uneven_video()?;
        if shot.timing.is_some() {
            return Some("Variable frame rate · using individual picture times".into());
        }
        let [up, down] = shot.pace.map(f64::from);
        Some(format!(
            "The video runs at {:.3} frames per second and the session counts at {}",
            up / down,
            doc.timecode.rate.name()
        ))
    }
    /// The sample that is heard now, and whether it goes on by itself.
    fn seen_now(&self) -> (u64, bool) {
        if let Some(scrub) = &self.scrub {
            return (scrub.heard(), false);
        }
        let hz = self.doc.as_ref().map_or(1, |d| d.sample_rate);
        let playing = self.playback.as_ref().filter(|_| !self.paused);
        let heard = playing.and_then(|p| {
            let (at, turns) = p.ctrl.heard_in(Instant::now(), hz)?;
            // What follows timecode plays without the loop.
            let last = self.prepared.0.clone().filter(|_| !self.sync.leads());
            let own = |turn| self.riding.loop_of(turn, &last);
            Some(looped(
                at,
                turns,
                [own(turns.saturating_sub(1)), own(turns)],
            ))
        });
        let heard = heard.map(|at| at.max(0.) as u64);
        (heard.unwrap_or(self.cursor), heard.is_some())
    }
    /// The Video window, and what its thread has to know. Returns a key for the session.
    fn video_range(&mut self, from: usize, to: usize, whole: bool, zoom: bool, select: bool) {
        let Some(doc) = &self.doc else { return };
        let Some(video) = &doc.video else { return };
        let Some(clips) = video.clips.get(from.min(to)..=from.max(to)) else {
            return;
        };
        let Some(first) = clips.iter().map(|c| c.start).min() else {
            return;
        };
        let last = clips
            .iter()
            .map(|c| c.end(doc.sample_rate))
            .max()
            .unwrap_or(first);
        let old = self.sight();
        if select {
            self.select_time(first..if whole { last } else { first });
            self.videos.lane = 0;
            self.videos.chosen = Some(from);
        }
        if zoom || (first as f64) < old.first() || first as f64 >= old.first() + old.visible() {
            let visible = if zoom && whole {
                last.saturating_sub(first).max(1) as f64
            } else {
                old.visible().max(1.)
            };
            self.show_from(first as f64, visible);
            self.keep_view(old);
        }
    }
    fn video_universe(&mut self, ctx: &egui::Context) {
        if !self.videos.universe {
            return;
        }
        let Some(video) = self.doc.as_ref().and_then(|d| d.video.as_ref()) else {
            self.videos.universe = false;
            return;
        };
        let mut open = true;
        let mut wanted = Vec::new();
        let mut action = None;
        let state = &mut self.videos;
        egui::Window::new("Video Universe")
            .open(&mut open)
            .default_width(540.)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("−").clicked() {
                        state.thumbnail_size = state.thumbnail_size.saturating_sub(1);
                    }
                    if ui.button("+").clicked() {
                        state.thumbnail_size = (state.thumbnail_size + 1).min(3);
                    }
                    ui.label("Top to zoom · Bottom to select · Alt-drag for both");
                });
                if video.clips.is_empty() {
                    ui.weak("No video clips");
                    return;
                }
                let width = 96. + f32::from(state.thumbnail_size) * 48.;
                let height = width * 0.625;
                egui::ScrollArea::horizontal()
                    .scroll_source(egui::scroll_area::ScrollSource {
                        drag: false,
                        ..Default::default()
                    })
                    .show_viewport(ui, |ui, view| {
                        let (strip, response) = ui.allocate_exact_size(
                            vec2(width * video.clips.len() as f32, height),
                            egui::Sense::click_and_drag(),
                        );
                        let first = (view.left() / width) as usize;
                        let end = ((view.right() / width).ceil() as usize).min(video.clips.len());
                        let paint = ui.painter_at(strip);
                        for i in first..end {
                            let shot = &video.clips[i];
                            let r = Rect::from_min_size(
                                strip.min + vec2(width * i as f32, 0.),
                                vec2(width, height),
                            )
                            .shrink(2.);
                            paint.rect_filled(
                                r,
                                2.,
                                if state.lane == 0 && state.chosen == Some(i) {
                                    C::from_rgb(130, 178, 224)
                                } else {
                                    C::from_gray(48)
                                },
                            );
                            let which = (
                                movie_file(&shot.media, &self.path),
                                shot.first + shot.count / 2,
                            );
                            match state.small.get(&which) {
                                Some(Some(texture)) => {
                                    let size = texture.size_vec2();
                                    let scale =
                                        ((r.width() - 4.) / size.x).min((r.height() - 4.) / size.y);
                                    paint.image(
                                        texture.id(),
                                        Rect::from_center_size(r.center(), size * scale),
                                        Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                                        C::WHITE,
                                    );
                                }
                                None => wanted.push(which),
                                Some(None) => {}
                            }
                            let label = if shot.muted {
                                format!("{} · muted", i + 1)
                            } else {
                                (i + 1).to_string()
                            };
                            paint.text(
                                r.left_top() + vec2(4., 2.),
                                Align2::LEFT_TOP,
                                label,
                                egui::FontId::proportional(12.),
                                C::WHITE,
                            );
                        }
                        let hit = |p: Pos2| {
                            (((p.x - strip.left()) / width) as usize).min(video.clips.len() - 1)
                        };
                        let top = |p: Pos2| p.y < strip.center().y;
                        if let Some(p) = response.hover_pos() {
                            ctx.set_cursor_icon(if top(p) {
                                egui::CursorIcon::ZoomIn
                            } else {
                                egui::CursorIcon::Text
                            });
                        }
                        if response.drag_started_by(egui::PointerButton::Primary) {
                            state.drag = ui
                                .input(|i| i.pointer.press_origin())
                                .map(|p| (hit(p), top(p)));
                        }
                        if tools::escaped(ctx) {
                            state.drag = None;
                        }
                        if response.drag_stopped_by(egui::PointerButton::Primary) {
                            if let (Some((start, upper)), Some(p)) =
                                (state.drag.take(), response.interact_pointer_pos())
                            {
                                let both = ui.input(|i| i.modifiers.alt);
                                action = Some((start, hit(p), true, upper || both, !upper || both));
                            }
                        } else if response.clicked()
                            && let Some(p) = response.interact_pointer_pos()
                        {
                            action =
                                Some((hit(p), hit(p), response.double_clicked(), top(p), !top(p)));
                        }
                    });
            });
        state.universe = open;
        self.ask_small(ctx, wanted);
        if let Some((a, b, whole, zoom, select)) = action {
            self.video_range(a, b, whole, zoom, select);
        }
    }
    pub(super) fn video_window(&mut self, ctx: &egui::Context) -> Option<Action> {
        if !self.has_video() {
            self.videos.clear();
            self.videos.viewer = None;
            self.videos.small.clear();
        }
        self.video_universe(ctx);
        if !self.videos.open {
            self.videos.clear();
            return None;
        }
        let shell = window::Shell {
            id: egui::Id::new("Video"),
            title: "Video",
            size: vec2(640., 380.),
            least: vec2(160., 90.),
        };
        let words = self.follow_picture(ctx);
        let uneven = self.uneven_words();
        let videos = &mut self.videos;
        let mut spot = None;
        let (open, key) = window::show(ctx, &shell, |ui| {
            let all = ui.max_rect();
            let back = ui.interact(all, ui.id().with("picture"), egui::Sense::click());
            ui.painter().rect_filled(all, 0., C::BLACK);
            if let Some(own) = videos.shown.as_ref().map(|s| &s.texture) {
                let size = own.size_vec2();
                let fit = (all.width() / size.x).min(all.height() / size.y);
                let place = match videos.stretch {
                    true => all,
                    false => Rect::from_center_size(all.center(), size * fit),
                };
                let whole = Rect::from_min_max(Pos2::ZERO, pos2(1., 1.));
                ui.painter().image(own.id(), place, whole, C::WHITE);
            }
            let lines = words.iter().chain(&uneven);
            for (n, words) in lines.enumerate() {
                let at = all.left_top() + vec2(8., 6. + 16. * n as f32);
                let font = FontId::proportional(12.);
                ui.painter()
                    .text(at, Align2::LEFT_TOP, words, font, C::LIGHT_RED);
            }
            back.context_menu(|ui| {
                skin::radio_value(ui, &mut videos.stretch, false, "Pillarbox/Letterbox");
                skin::radio_value(ui, &mut videos.stretch, true, "Stretch");
                ui.separator();
                let to = egui::Button::new("Move Selected Clip to This Frame");
                if ui.add_enabled(videos.shown.is_some(), to).clicked() {
                    spot = videos.shown.as_ref().map(|s| s.since);
                }
            });
        });
        self.videos.open = open;
        if spot.is_some() {
            self.spot_to_picture(spot);
        }
        key
    }
    /// The selected clip begins where this picture does.
    fn spot_to_picture(&mut self, since: Option<u64>) {
        match (self.selection, since) {
            (Some((track, clip)), Some(at)) => self.action(Action::Move(track, clip, at)),
            (None, _) => self.status = "Select a clip to move first".into(),
            (_, None) => self.status = "There is no video at the insertion".into(),
        }
    }
    /// Asks for the picture that belongs here, and shows the best one that is ready.
    /// Returns what is wrong.
    fn follow_picture(&mut self, ctx: &egui::Context) -> Option<String> {
        let (at, runs) = self.seen_now();
        let doc = self.doc.as_ref()?;
        let video = doc.video.as_ref()?;
        if video.offline {
            // Whatever was wrong is looked at anew once it is online.
            self.videos.clear();
            self.videos.viewer = None;
            return Some("The video track is offline".into());
        }
        let hz = doc.sample_rate;
        let Some((n, picture, _)) = video.at(at, hz) else {
            self.videos.clear();
            return None;
        };
        let shot = video.clips[n].clone();
        let which = (movie_file(&shot.media, &self.path), picture);
        if self.videos.viewer.is_none() {
            match Viewer::new(ctx) {
                Ok(own) => self.videos.viewer = Some(own),
                Err(e) => return Some(e.to_string()),
            }
        }
        // What goes on in the same clip belongs together. A scrub can also go back.
        let near = |was: u64| match (runs, self.scrub.is_some()) {
            (true, _) => (was..=was.saturating_add(NEAR)).contains(&picture),
            (_, true) => was.abs_diff(picture) <= NEAR,
            _ => was == picture,
        };
        let videos = &mut self.videos;
        let about = videos.about.as_ref();
        if !about.is_some_and(|a| a.0 == which.0 && a.1 == shot.start && near(a.2)) {
            videos.turn += 1;
        }
        videos.about = Some((which.0.clone(), shot.start, picture));
        let turn = videos.turn;
        let viewer = videos.viewer.as_ref()?;
        viewer.ask(Some(Want {
            turn,
            which: which.clone(),
            last: shot.first + shot.count - 1,
            runs,
        }));
        let board = viewer.board();
        let bad = board.bad.iter().find(|b| b.0 == which);
        let trouble = bad.map(|b| b.1.clone());
        // This one, or the last one before it that has come in time.
        let ready = board.ready.iter();
        let ready = ready.filter(|p| p.0.0 == which.0 && p.0.1 <= picture && p.0.1 >= shot.first);
        let ready = ready.max_by_key(|p| p.0.1).cloned();
        drop(board);
        let fits = |s: &Shown| s.which == which || s.turn == turn && s.which.1 <= picture;
        if trouble.is_some() || !videos.shown.as_ref().is_some_and(fits) {
            videos.shown = None;
        }
        if let Some((own, picture)) = ready.filter(|_| trouble.is_none()) {
            let how = egui::TextureOptions::LINEAR;
            let since = shot.since(own.1, hz);
            if videos.shown.as_ref().is_none_or(|s| s.which != own) {
                let texture = ctx.load_texture("video", image(&picture), how);
                videos.shown = Some(Shown {
                    turn,
                    which: own,
                    since,
                    texture,
                });
            } else if let Some(shown) = &mut videos.shown {
                (shown.turn, shown.since) = (turn, since);
            }
        }
        if runs {
            ctx.request_repaint_after(Duration::from_millis(8));
        }
        trouble
    }
    /// The track above the others. Returns where a click puts the insertion.
    pub(super) fn video_lane(
        &mut self,
        ui: &mut egui::Ui,
        (row, left): (Rect, f32),
        x: impl Fn(u64) -> f32,
        frame: impl Fn(f32) -> u64,
        grid: Option<brotools_engine::midi::Grid>,
    ) -> Option<Action> {
        let count = 1 + self.doc.as_ref()?.video.as_ref()?.others.len();
        let mut panel = ui.new_child(egui::UiBuilder::new().max_rect(row).id_salt("video tracks"));
        panel.set_clip_rect(ui.clip_rect().intersect(row));
        panel.spacing_mut().item_spacing.y = 0.;
        let mut action = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .max_height(row.height())
            .show_rows(&mut panel, HIGH, count, |ui, range| {
                for index in range {
                    let (row, _) = ui.allocate_exact_size(
                        vec2(ui.available_width(), HIGH),
                        egui::Sense::hover(),
                    );
                    let event = ui
                        .push_id(index, |ui| {
                            self.video_row(ui, (row, left, index), &x, &frame, grid)
                        })
                        .inner;
                    action = event.or(action.take());
                }
            });
        if !ui.input(|i| i.pointer.primary_down()) {
            self.videos.hold = None;
        }
        let wanted = std::mem::take(&mut self.videos.thumbnails);
        self.ask_small(ui.ctx(), wanted);
        action
    }
    fn video_row(
        &mut self,
        ui: &mut egui::Ui,
        (row, left, index): (Rect, f32, usize),
        x: impl Fn(u64) -> f32,
        frame: impl Fn(f32) -> u64,
        grid: Option<brotools_engine::midi::Grid>,
    ) -> Option<Action> {
        let doc = self.doc.as_ref()?;
        let hz = doc.sample_rate;
        let video = Box::new(doc.video.as_ref()?.lane(index)?);
        let uneven = if index == 0 {
            self.uneven_words()
        } else {
            None
        };
        let p = ui.painter_at(row);
        p.rect_filled(row, 0., C::from_gray(24));
        let head = Rect::from_min_max(row.min, pos2(left, row.bottom()));
        p.rect_filled(head, 0., C::from_gray(58));
        let mut icon = Rect::from_center_size(head.left_center() + vec2(14., 0.), vec2(16., 16.));
        icons::mark(ui, icon, "track-video", C::from_gray(208));
        icon = head.shrink2(vec2(28., 6.));
        let font = FontId::proportional(11.);
        let ink = C::from_gray(208);
        p.text(
            icon.left_top(),
            Align2::LEFT_TOP,
            &video.name,
            font.clone(),
            ink,
        );
        let state = match (video.offline, uneven.is_some()) {
            _ if index != 0 => "Secondary",
            (true, _) => "Offline",
            (_, true) => "Check frame rate",
            _ => "Online",
        };
        let warns = if uneven.is_some() { C::LIGHT_RED } else { DIM };
        p.text(
            icon.left_bottom(),
            Align2::LEFT_BOTTOM,
            state,
            font.clone(),
            warns,
        );
        let touch = ui.interact(head, ui.id().with("video head"), egui::Sense::click());
        let touch = match &uneven {
            Some(words) => touch.on_hover_text(words),
            None => touch,
        };
        let mut cut = None;
        let (mut shows, mut imports) = (false, false);
        touch.context_menu(|ui| {
            shows |= ui.button("Show Video Window").clicked();
            imports |= ui.button("Import Video…").clicked();
            ui.separator();
            for (name, on, what) in [
                (
                    if index == 0 {
                        "Online"
                    } else {
                        "Make Main Video Track"
                    },
                    !video.offline,
                    if index == 0 {
                        Cut::Offline
                    } else {
                        Cut::Main(index)
                    },
                ),
                ("Frames View", video.pictures, Cut::Pictures),
            ] {
                if skin::radio(ui, on, name).clicked() {
                    cut = Some(what);
                    ui.close();
                }
            }
            ui.separator();
            if ui.button("Remove Video Track").clicked() {
                cut = Some(Cut::Remove);
            }
        });
        let lane = Rect::from_min_max(pos2(left, row.top()), row.max);
        let p = ui.painter_at(lane);
        let touch = ui.interact(
            lane,
            ui.id().with("video lane"),
            egui::Sense::click_and_drag(),
        );
        let place = |c: &Shot| {
            let ends = x(c.start)..=x(c.end(hz));
            Rect::from_x_y_ranges(ends, lane.shrink2(vec2(0., 2.)).y_range())
        };
        let all = video.clips.iter().enumerate();
        let find = |at: Pos2| all.clone().rev().find(|c| place(c.1).contains(at));
        let edge = |own: &Shot, at: f32| {
            let r = place(own);
            let near = (r.width() / 4.).min(7.);
            let ends = [at < r.left() + near, at > r.right() - near];
            ends.contains(&true).then_some(ends[1])
        };
        if let Some((_, own)) = touch.hover_pos().and_then(find) {
            let at = touch.hover_pos().map_or(0., |p| p.x);
            ui.ctx().set_cursor_icon(match edge(own, at) {
                Some(_) => egui::CursorIcon::ResizeHorizontal,
                None => egui::CursorIcon::Grab,
            });
        }
        if touch.secondary_clicked() {
            // The menu is for the clip here, or for none.
            let at = touch.interact_pointer_pos();
            self.videos.lane = index;
            self.videos.chosen = at.and_then(find).map(|c| c.0);
        }
        if touch.drag_started_by(egui::PointerButton::Primary)
            && let Some(at) = ui.input(|i| i.pointer.press_origin())
        {
            self.videos.lane = index;
            self.videos.hold = find(at).map(|(n, own)| {
                self.videos.chosen = Some(n);
                match edge(own, at.x) {
                    Some(end) => Hold::Trim(n, end),
                    None => Hold::Move(n, at.x),
                }
            });
        }
        let mut drawn = video.clips.clone();
        if self.videos.lane == index
            && let Some(hold) = self.videos.hold
            && let Some(at) = ui.input(|i| i.pointer.latest_pos())
        {
            let what = match hold {
                Hold::Move(n, from) => video
                    .clips
                    .get(n)
                    .map(|c| Cut::Move(n, frame(x(c.start) + at.x - from))),
                Hold::Trim(n, end) => Some(Cut::Trim(n, end, frame(at.x))),
            };
            // It shows what it will be, by the same rules.
            let mut next = Session {
                video: Some(video.clone()),
                sample_rate: hz,
                ..blank()
            };
            if let Some(what) = &what
                && next.cut_video(what).is_ok()
                && let Some(next) = next.video
            {
                drawn = next.clips;
            }
            if tools::escaped(ui.ctx()) {
                self.videos.hold = None;
            } else if !ui.input(|i| i.pointer.primary_down()) {
                self.videos.hold = None;
                cut = what;
            }
        }
        let mut wanted = vec![];
        for (n, own) in drawn.iter().enumerate() {
            let whole = place(own);
            let seen = whole.intersect(lane);
            if !seen.is_positive() {
                continue;
            }
            let chosen = self.videos.lane == index && self.videos.chosen == Some(n);
            let ink = match (own.muted, chosen) {
                (true, _) => C::from_gray(90),
                (_, true) => C::from_rgb(150, 170, 220),
                _ => C::from_rgb(92, 108, 150),
            };
            p.rect_filled(seen, 2., ink);
            let file = movie_file(&own.media, &self.path);
            if video.pictures && (index != 0 || !video.offline) {
                let first = ((seen.left() - whole.left()) / SMALL) as u32;
                let count = (seen.width() / SMALL) as u32 + 2;
                for slot in first..first + count {
                    let from = whole.left() + slot as f32 * SMALL;
                    let at =
                        Rect::from_min_size(pos2(from, whole.top()), vec2(SMALL, whole.height()));
                    let Some((picture, _)) = own.at(frame(from.max(left)), hz) else {
                        continue;
                    };
                    let which = (file.clone(), picture);
                    match self.videos.small.get(&which) {
                        Some(Some(texture)) => {
                            let size = texture.size_vec2();
                            let wide = (size.x * at.height() / size.y).min(SMALL - 1.);
                            let at = Rect::from_min_size(at.min, vec2(wide, at.height()));
                            let whole = Rect::from_min_max(Pos2::ZERO, pos2(1., 1.));
                            let p = p.with_clip_rect(seen);
                            p.image(texture.id(), at, whole, C::WHITE);
                        }
                        Some(None) => {}
                        None => wanted.push(which),
                    }
                }
            }
            let name = own.media.file_name().unwrap_or_default().to_string_lossy();
            let at = seen.left_top() + vec2(4., 2.);
            let p = p.with_clip_rect(seen);
            // On a plate, as the pictures under it can be bright.
            let name = p.layout_no_wrap(name.into_owned(), font.clone(), C::WHITE);
            let plate = Rect::from_min_size(at - vec2(3., 1.), name.size() + vec2(6., 2.));
            p.rect_filled(plate, 1., C::from_black_alpha(170));
            p.galley(at, name, C::WHITE);
        }
        self.videos.thumbnails.extend(wanted);
        let mut action = None;
        if touch.clicked()
            && let Some(at) = touch.interact_pointer_pos()
        {
            self.videos.lane = index;
            self.videos.chosen = find(at).map(|c| c.0);
            action = Some(Action::Place(frame(at.x)));
        }
        let (chosen, cursor) = (self.videos.chosen, self.insertion());
        let mut spots = false;
        touch.context_menu(|ui| {
            let mut one = |ui: &mut egui::Ui, on, name, what: Option<Cut>| {
                if ui.add_enabled(on, egui::Button::new(name)).clicked() {
                    cut = what;
                    ui.close();
                }
            };
            let some = chosen.is_some_and(|n| n < video.clips.len());
            one(
                ui,
                true,
                "Separate at Insertion",
                Some(Cut::Separate(cursor)),
            );
            one(ui, some, "Mute/Unmute", chosen.map(Cut::Mute));
            one(ui, some, "Clear", chosen.map(Cut::Clear));
            ui.separator();
            spots |= ui
                .button("Move Selected Audio Clip to This Frame")
                .clicked();
        });
        if shows {
            self.videos.open = true;
            self.reveals();
        }
        if imports {
            self.ask_video();
            if index > 0 && matches!(self.videos.asked, Some(Asked::Looks(_))) {
                self.videos.destination = Destination::Other(index - 1);
            }
        }
        if spots {
            let since = video.at(cursor, hz).map(|v| v.2);
            self.spot_to_picture(since);
        }
        if let (Some(grid), Some(Cut::Move(_, at) | Cut::Trim(_, _, at))) = (grid, &mut cut) {
            *at = self.score.snap(*at, hz, grid);
        }
        cut.map(|cut| {
            let edit = if index == 0 || matches!(cut, Cut::Main(_)) {
                cut
            } else {
                Cut::Lane(index, Box::new(cut))
            };
            edits::Command::Video(edit).into()
        })
        .or(action)
    }
    /// Small pictures for the timeline, of movies that are read here.
    fn ask_small(&mut self, ctx: &egui::Context, wanted: Vec<Which>) {
        if self.videos.viewer.is_none() && !wanted.is_empty() {
            self.videos.viewer = Viewer::new(ctx).ok();
        }
        let Some(viewer) = &self.videos.viewer else {
            return;
        };
        let mut board = viewer.board();
        let made = std::mem::take(&mut board.made);
        // What has gone out of sight is not needed any more.
        if self.videos.universe {
            // The timeline and Universe may ask for thumbnails in the same frame.
            for which in wanted.into_iter().take(KEPT / 2) {
                if board.small.len() >= KEPT {
                    break;
                }
                if !board.small.contains(&which) {
                    board.small.push_back(which);
                }
            }
        } else {
            board.small = wanted.into_iter().take(KEPT / 2).collect();
        }
        if !board.small.is_empty() {
            viewer.shared.1.notify_all();
        }
        drop(board);
        if self.videos.small.len() + made.len() > KEPT {
            self.videos.small.clear();
        }
        for (which, picture) in made {
            let how = egui::TextureOptions::LINEAR;
            let own = picture.map(|p| ctx.load_texture("small video", image(&p), how));
            self.videos.small.insert(which, own);
        }
    }
}

#[cfg(test)]
#[path = "video_tests.rs"]
mod tests;
