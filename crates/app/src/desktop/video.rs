//! The video track above all others, its window, and the thread that reads pictures.
//!
//! The picture follows what is heard, by the clock of the audio device. One that comes too
//! late is left out, and no audio ever waits for it.
use super::*;
use crate::movie::{self, Movie, Picture, Reader};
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
/// Small pictures on the timeline: how wide a place each has, and how many are kept.
const SMALL: f32 = 64.;
const KEPT: usize = 256;

fn lock<T>(own: &Mutex<T>) -> MutexGuard<'_, T> {
    own.lock().unwrap_or_else(PoisonError::into_inner)
}
/// A picture of a movie.
type Which = (PathBuf, u64);
#[derive(Default)]
struct Board {
    /// The one that shows now, and whether those after it follow.
    want: Option<(Which, bool)>,
    /// Small ones, when nothing else is to be done.
    small: VecDeque<Which>,
    ready: VecDeque<(Which, Arc<Picture>)>,
    made: Vec<(Which, Option<Picture>)>,
    /// Which movie cannot be shown, and why.
    trouble: Option<(PathBuf, String)>,
    over: bool,
}
/// Reads pictures on a thread of its own, which ends with this.
struct Viewer(Arc<(Mutex<Board>, Condvar)>);
impl Viewer {
    fn new(ctx: &egui::Context) -> Result<Self> {
        let board = Arc::new((Mutex::new(Board::default()), Condvar::new()));
        let (theirs, ctx) = (board.clone(), ctx.clone());
        let thread = std::thread::Builder::new().name("video".into());
        thread.spawn(move || show(&theirs, &ctx))?;
        Ok(Self(board))
    }
    fn board(&self) -> MutexGuard<'_, Board> {
        lock(&self.0.0)
    }
}
impl Drop for Viewer {
    fn drop(&mut self) {
        self.board().over = true;
        self.0.1.notify_all();
    }
}
enum Job {
    Show(Which),
    Small(Which),
}
/// What is to be done next, if anything.
fn next(board: &mut Board) -> Option<Job> {
    if let Some(((path, n), runs)) = &board.want {
        let bytes = board.ready.iter().map(|p| p.1.pixels.len()).sum::<usize>();
        let there = |at: u64| board.ready.iter().any(|p| p.0.0 == *path && p.0.1 == at);
        let failed = board.trouble.as_ref().is_some_and(|t| t.0 == *path);
        let last = if *runs && bytes < ROOM { n + AHEAD } else { *n };
        if let Some(at) = (*n..=last).find(|at| !there(*at)).filter(|_| !failed) {
            return Some(Job::Show((path.clone(), at)));
        }
    }
    board.small.pop_front().map(Job::Small)
}
fn show((board, call): &(Mutex<Board>, Condvar), ctx: &egui::Context) {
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
                own = call.wait(own).unwrap_or_else(PoisonError::into_inner);
            }
        };
        let (at, (path, n)) = match &job {
            Job::Show(which) => (0, which),
            Job::Small(which) => (1, which),
        };
        let made = (|| {
            if open[at].as_ref().is_none_or(|r| r.movie.path != *path) {
                open[at] = None;
                open[at] = Some(Reader::new(movie::open(path)?)?);
            }
            open[at].as_mut().ok_or("no movie")?.picture(*n)
        })();
        let mut own = lock(board);
        match job {
            Job::Show(which) => match made {
                Ok(picture) => {
                    // Those that have passed make room. This one shows even if it is late,
                    // and the next is that which belongs here by then.
                    if let Some(((path, now), _)) = own.want.clone() {
                        own.ready
                            .retain(|p| p.0.0 == path && (now..=now + AHEAD).contains(&p.0.1));
                    }
                    own.ready.push_back((which, Arc::new(picture)));
                }
                Err(e) => own.trouble = Some((which.0, e.to_string())),
            },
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
enum Asked {
    /// It is being looked into.
    Looks(Receiver<std::result::Result<Movie, String>>),
    /// Where it goes, and whether its sound comes along.
    Ready(Box<Movie>, Place, bool),
    /// Its sound is being written, and goes there once it is.
    Sounds(Receiver<std::result::Result<PathBuf, String>>, u64),
}
#[derive(Clone, Copy)]
enum Hold {
    Move(usize, f32),
    Trim(usize, bool),
}
#[derive(Default)]
pub(super) struct Videos {
    pub open: bool,
    /// The picture fills the window, whatever its shape is.
    stretch: bool,
    viewer: Option<Viewer>,
    /// What shows, with its texture.
    shown: Option<(Which, egui::TextureHandle)>,
    small: BTreeMap<Which, Option<egui::TextureHandle>>,
    asked: Option<Asked>,
    chosen: Option<usize>,
    hold: Option<Hold>,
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
            self.videos.open ^= true;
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
            self.status = "Error · a Pro Tools session keeps no video track here. Save it as a \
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
        let (say, said) = sync_channel(1);
        let thread = std::thread::Builder::new().name("video file".into());
        let work = move || _ = say.send(movie::open(&path).map_err(|e| e.to_string()));
        match thread.spawn(work) {
            Ok(_) => self.videos.asked = Some(Asked::Looks(said)),
            Err(e) => self.status = format!("Error · {e}"),
        }
    }
    pub(super) fn asks_video(&self) -> bool {
        matches!(self.videos.asked, Some(Asked::Ready(..)))
    }
    /// Looks after an import, and asks where the movie goes.
    pub(super) fn poll_video(&mut self, ctx: &egui::Context) {
        let Some(asked) = self.videos.asked.take() else {
            return;
        };
        let again = Duration::from_millis(50);
        self.videos.asked = match asked {
            Asked::Looks(from) => match from.try_recv() {
                Ok(Ok(movie)) => {
                    let sounds = movie.sounds;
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
                    if !movie.is_own() && movie::ffmpeg().is_none() {
                        ui.colored_label(C::LIGHT_RED, movie::MISSING);
                    }
                    ui.label("Location");
                    ui.radio_value(&mut place, Place::Start, "Session Start");
                    ui.radio_value(&mut place, Place::Insertion, "Insertion");
                    let from = egui::Checkbox::new(&mut sounds, "Import Audio from File");
                    ui.add_enabled(movie.sounds, from);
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
                    Some(true) => self.take_video(&movie, place, sounds),
                }
            }
            Asked::Sounds(from, start) => match from.try_recv() {
                Ok(Ok(file)) => {
                    self.take_sound(file, start);
                    None
                }
                Ok(Err(e)) => {
                    self.status = format!("Error · the sound of the movie: {e}");
                    None
                }
                Err(TryRecvError::Empty) => {
                    ctx.request_repaint_after(again);
                    Some(Asked::Sounds(from, start))
                }
                Err(TryRecvError::Disconnected) => None,
            },
        };
    }
    fn take_video(&mut self, movie: &Movie, place: Place, sounds: bool) -> Option<Asked> {
        let start = if place == Place::Start {
            0
        } else {
            self.cursor
        };
        self.cut_video(Cut::Add(Shot {
            media: movie.path.clone(),
            start,
            first: 0,
            count: movie.count,
            whole: movie.count,
            pace: movie.pace,
            muted: false,
        }));
        self.has_video().then_some(())?;
        self.videos.open = true;
        if let Some(words) = self.uneven_words() {
            self.status = format!("Video imported · {words}");
        }
        let folder = self.path.parent().filter(|_| sounds)?.join("Audio Files");
        let (movie, (say, said)) = (movie.clone(), sync_channel(1));
        let work = move || {
            let write = || -> Result<PathBuf> {
                std::fs::create_dir_all(&folder)?;
                let name = movie.path.file_stem().unwrap_or_default().to_string_lossy();
                let place = |n: u32| match n {
                    0 => folder.join(format!("{name}.wav")),
                    n => folder.join(format!("{name}-{n:02}.wav")),
                };
                let free = (0..1_000).map(place).find(|p| !p.exists());
                let to = free.ok_or("there are too many files of this name")?;
                movie.write_sound(&to)?;
                Ok(to)
            };
            let _ = say.send(write().map_err(|e| e.to_string()));
        };
        let thread = std::thread::Builder::new().name("video sound".into());
        thread.spawn(work).ok()?;
        Some(Asked::Sounds(said, start))
    }
    /// Its sound goes on a track of its own, where the movie begins.
    fn take_sound(&mut self, file: PathBuf, start: u64) {
        let before = self.doc.as_ref().map_or(0, |d| d.tracks.len());
        self.action(Action::Import(vec![file], false));
        let after = self.doc.as_ref().map_or(0, |d| d.tracks.len());
        if start > 0 && after > before {
            self.action(Action::Move(before, 0, start));
        }
    }
    /// What is wrong with the pace of the video, if so.
    fn uneven_words(&self) -> Option<String> {
        let doc = self.doc.as_ref()?;
        let [up, down] = doc.uneven_video()?.pace.map(f64::from);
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
        let heard = playing.and_then(|p| p.ctrl.heard_at(Instant::now(), hz));
        let heard = heard.map(|at| at.max(0.) as u64);
        (heard.unwrap_or(self.cursor), heard.is_some())
    }
    /// The Video window, and what its thread has to know. Returns a key for the session.
    pub(super) fn video_window(&mut self, ctx: &egui::Context) -> Option<Action> {
        if !self.has_video() {
            (self.videos.viewer, self.videos.shown) = (None, None);
            self.videos.small.clear();
        }
        if !self.videos.open {
            self.videos.shown = None;
            if let Some(viewer) = &self.videos.viewer {
                let mut board = viewer.board();
                board.want = None;
                board.ready.clear();
            }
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
        let mut spot = false;
        let (open, key) = window::show(ctx, &shell, |ui| {
            let all = ui.max_rect();
            let back = ui.interact(all, ui.id().with("picture"), egui::Sense::click());
            ui.painter().rect_filled(all, 0., C::BLACK);
            if let Some((_, own)) = &videos.shown {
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
                ui.radio_value(&mut videos.stretch, false, "Pillarbox/Letterbox");
                ui.radio_value(&mut videos.stretch, true, "Stretch");
                ui.separator();
                spot |= ui.button("Move Selected Clip to This Frame").clicked();
            });
        });
        self.videos.open = open;
        if spot {
            self.spot_to_picture();
        }
        key
    }
    /// The selected clip begins where the picture that shows does.
    pub(super) fn spot_to_picture(&mut self) {
        let doc = self.doc.as_ref();
        let since = doc.and_then(|d| {
            let shown = d.video.as_ref()?.at(self.cursor, d.sample_rate)?;
            Some(shown.2)
        });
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
            (self.videos.shown, self.videos.viewer) = (None, None);
            return Some("The video track is offline".into());
        }
        let Some((n, picture, _)) = video.at(at, doc.sample_rate) else {
            self.videos.shown = None;
            return None;
        };
        let which = (movie_file(&video.clips[n].media, &self.path), picture);
        if self.videos.viewer.is_none() {
            match Viewer::new(ctx) {
                Ok(own) => self.videos.viewer = Some(own),
                Err(e) => return Some(e.to_string()),
            }
        }
        let viewer = self.videos.viewer.as_ref()?;
        let mut board = viewer.board();
        let want = Some((which.clone(), runs));
        if board.want != want {
            board.want = want;
            viewer.0.1.notify_all();
        }
        let trouble = board.trouble.as_ref().filter(|t| t.0 == which.0);
        let trouble = trouble.map(|t| t.1.clone());
        // This one, or the last one before it that has come.
        let ready = board
            .ready
            .iter()
            .filter(|p| p.0.0 == which.0 && p.0.1 <= which.1);
        let ready = ready.max_by_key(|p| p.0.1).cloned();
        drop(board);
        if let Some((own, picture)) = ready
            && self.videos.shown.as_ref().is_none_or(|s| s.0 != own)
        {
            let how = egui::TextureOptions::LINEAR;
            match &mut self.videos.shown {
                Some((which, texture)) => {
                    texture.set(image(&picture), how);
                    *which = own;
                }
                none => *none = Some((own, ctx.load_texture("video", image(&picture), how))),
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
        let doc = self.doc.as_ref()?;
        let (hz, video) = (doc.sample_rate, doc.video.clone()?);
        let uneven = self.uneven_words();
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
                ("Online", !video.offline, Cut::Offline),
                ("Frames View", video.pictures, Cut::Pictures),
            ] {
                if ui.radio(on, name).clicked() {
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
        if let Some((n, own)) = touch.hover_pos().and_then(&find) {
            let at = touch.hover_pos().map_or(0., |p| p.x);
            ui.ctx().set_cursor_icon(match edge(own, at) {
                Some(_) => egui::CursorIcon::ResizeHorizontal,
                None => egui::CursorIcon::Grab,
            });
            if touch.secondary_clicked() {
                self.videos.chosen = Some(n);
            }
        }
        if touch.drag_started_by(egui::PointerButton::Primary)
            && let Some(at) = ui.input(|i| i.pointer.press_origin())
        {
            self.videos.hold = find(at).map(|(n, own)| {
                self.videos.chosen = Some(n);
                match edge(own, at.x) {
                    Some(end) => Hold::Trim(n, end),
                    None => Hold::Move(n, at.x),
                }
            });
        }
        let mut drawn = video.clips.clone();
        if let Some(hold) = self.videos.hold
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
            let chosen = self.videos.chosen == Some(n);
            let ink = match (own.muted, chosen) {
                (true, _) => C::from_gray(90),
                (_, true) => C::from_rgb(150, 170, 220),
                _ => C::from_rgb(92, 108, 150),
            };
            p.rect_filled(seen, 2., ink);
            let file = movie_file(&own.media, &self.path);
            if video.pictures && !video.offline {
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
            p.text(at, Align2::LEFT_TOP, name, font.clone(), C::WHITE);
        }
        self.ask_small(ui.ctx(), wanted);
        let mut action = None;
        if touch.clicked()
            && let Some(at) = touch.interact_pointer_pos()
        {
            self.videos.chosen = find(at).map(|c| c.0);
            action = Some(Action::Place(frame(at.x)));
        }
        let (chosen, cursor) = (self.videos.chosen, self.cursor);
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
        self.videos.open |= shows;
        if imports {
            self.ask_video();
        }
        if spots {
            self.spot_to_picture();
        }
        if let (Some(grid), Some(Cut::Move(_, at) | Cut::Trim(_, _, at))) = (grid, &mut cut) {
            *at = self.score.snap(*at, hz, grid);
        }
        cut.map(|cut| edits::Command::Video(cut).into()).or(action)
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
        board.small = wanted.into_iter().take(KEPT / 2).collect();
        if !board.small.is_empty() {
            viewer.0.1.notify_all();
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
