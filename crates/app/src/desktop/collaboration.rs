//! Working on a session with others by way of a shared folder: the window, and the two
//! threads that read and write there. Nothing in here waits for that folder, which can be
//! at the far end of a network.
use super::*;
use brotools_engine::{
    Track,
    shared::{self, Board, Member, PostId, Reader, Stake, Standing, Version, What},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Mutex, mpsc},
};

/// How often the folder is read, and how long an edit rests before it is posted by itself.
const TURN: Duration = Duration::from_secs(3);
const REST: Duration = Duration::from_secs(10);

/// What the watching thread has to say.
enum Seen {
    Board(std::result::Result<Box<Board>, String>),
    /// The shared tracks with changes that are not posted, at that count of edits.
    Unposted(u64, BTreeSet<String>),
}
struct Watcher {
    folder: PathBuf,
    /// The session to look at next.
    look: Arc<Mutex<Option<(u64, Session)>>>,
    stop: Arc<AtomicBool>,
    seen: mpsc::Receiver<Seen>,
}
impl Watcher {
    fn new(folder: PathBuf, ctx: egui::Context) -> Result<Self> {
        let (send, seen) = mpsc::channel();
        let look = Arc::<Mutex<Option<(u64, Session)>>>::default();
        let stop = Arc::new(AtomicBool::new(false));
        let (own, halt, from) = (look.clone(), stop.clone(), folder.clone());
        let watch = move || {
            let (mut reader, mut last, mut read) = (Reader::default(), None, None::<Instant>);
            while !halt.load(Relaxed) {
                let next = own.lock().map_or(None, |mut own| own.take());
                if let Some((edits, doc)) = next {
                    let all = doc.shared_tracks().into_iter();
                    let all = all.filter(|(_, unit)| doc.is_unposted(unit));
                    let all = all.map(|(track, _)| track).collect();
                    let _ = send.send(Seen::Unposted(edits, all));
                    ctx.request_repaint();
                }
                if read.is_none_or(|at| at.elapsed() >= TURN) {
                    let board = reader.read(&from).map(Box::new).map_err(|e| e.to_string());
                    if last.as_ref() != Some(&board) {
                        last = Some(board.clone());
                        let _ = send.send(Seen::Board(board));
                        ctx.request_repaint();
                    }
                    read = Some(Instant::now());
                }
                thread::sleep(Duration::from_millis(200));
            }
        };
        thread::Builder::new()
            .name("shared folder".into())
            .spawn(watch)?;
        Ok(Self {
            folder,
            look,
            stop,
            seen,
        })
    }
}
impl Drop for Watcher {
    fn drop(&mut self) {
        // It can hang on a drive that is gone, so nobody waits for it.
        self.stop.store(true, Relaxed);
    }
}
/// Something to be done in the folder.
enum Order {
    Say(What),
    /// These tracks of the session, over these posts.
    Post(Vec<(Vec<usize>, Option<PostId>)>),
    /// These posts, each as the track itself or as one apart.
    Load(Vec<(PostId, Version, bool)>),
}
enum Made {
    Said,
    Posted {
        unit: Vec<usize>,
        track: String,
        id: PostId,
    },
    Fetched(Fetched),
}
struct Fetched {
    id: PostId,
    version: Version,
    tracks: Vec<Track>,
    apart: bool,
}
/// The session as it was then, the reader back, and what became of each.
type Worked = (Session, Reader, Vec<Result<Made, String>>);
struct Job {
    title: &'static str,
    path: PathBuf,
    worker: thread::JoinHandle<Worked>,
}
type Result<T, E = Box<dyn std::error::Error>> = std::result::Result<T, E>;

#[derive(Default)]
pub(super) struct Collaboration {
    pub open: bool,
    name: String,
    text: String,
    watcher: Option<Watcher>,
    board: Option<Result<Box<Board>, String>>,
    unposted: BTreeSet<String>,
    /// The edits that this is about, and since when there are no others.
    looked: (u64, Option<Instant>),
    reader: Option<Reader>,
    orders: Vec<Order>,
    job: Option<Job>,
    fetched: Vec<Fetched>,
    /// What this session is to the others is no part of undo: it stays what it is,
    /// whatever state of the session comes back. By the marks of the tracks.
    path: PathBuf,
    member: Option<Member>,
    stakes: BTreeMap<u64, Box<Stake>>,
    /// Shared tracks that were taken out here, and posts that could not be loaded. They
    /// do not come back by themselves.
    gone: BTreeSet<String>,
    failed: BTreeSet<PostId>,
    loads: bool,
    posts: bool,
}
impl Collaboration {
    fn known(&self) -> Option<&Board> {
        self.board.as_ref()?.as_ref().ok().map(|b| &**b)
    }
}

impl Studio {
    /// Once in every frame.
    pub(super) fn collaborate(&mut self, ctx: &egui::Context, free: bool) {
        self.keep_stakes();
        self.watch_folder(ctx);
        self.end_order();
        let free = free && self.tape.live.is_none() && !self.occupied();
        if free && !self.shared.fetched.is_empty() {
            self.put_fetched();
        }
        if free && self.stopped() {
            self.go_along();
        }
        self.begin_order(ctx);
        self.collaboration_window(ctx, free);
    }
    /// An undo or a copy of a track says nothing about what the others have.
    fn keep_stakes(&mut self) {
        let shared = &mut self.shared;
        let Some(doc) = &mut self.doc else {
            shared.member = None;
            return;
        };
        if shared.path != self.path {
            let name = std::mem::take(&mut shared.name);
            let (open, orders) = (shared.open, std::mem::take(&mut shared.orders));
            *shared = Collaboration {
                path: self.path.clone(),
                member: doc.member().cloned(),
                name,
                open,
                orders,
                ..Default::default()
            };
            for t in &doc.tracks {
                let stake = t.props.mark.id().zip(t.props.shared.clone());
                shared.stakes.extend(stake);
            }
        } else if shared.looked.0 != self.edits {
            let mut there = BTreeSet::new();
            let mut changed = doc.member() != shared.member.as_ref();
            doc.set_member(shared.member.clone());
            for t in &mut doc.tracks {
                let own = t.props.mark.id().and_then(|m| shared.stakes.get(&m));
                there.extend(own.map(|s| s.track.clone()));
                if t.props.shared.as_ref() != own {
                    (t.props.shared, changed) = (own.cloned(), true);
                }
            }
            let known = shared.stakes.values().map(|s| s.track.clone());
            shared.gone = known.filter(|t| !there.contains(t)).collect();
            if changed {
                self.recovery.changed();
            }
        } else {
            return;
        }
        shared.looked = (self.edits, Some(Instant::now()));
        if shared.member.is_some()
            && let Some(watcher) = &shared.watcher
            && let Ok(mut look) = watcher.look.lock()
        {
            *look = Some((self.edits, doc.clone()));
        }
    }
    /// The tracks of this mark are what their stake says now.
    fn note_stakes(&mut self, track: &str) {
        let Some(doc) = &self.doc else { return };
        for t in &doc.tracks {
            let own = t.props.shared.as_ref().filter(|s| s.track == track);
            if let Some((mark, stake)) = t.props.mark.id().zip(own) {
                self.shared.stakes.insert(mark, stake.clone());
            }
        }
        // Looked at again.
        self.shared.looked.0 = u64::MAX;
    }
    fn watch_folder(&mut self, ctx: &egui::Context) {
        let shared = &mut self.shared;
        let folder = shared.member.as_ref().map(|m| &m.folder);
        if shared.watcher.as_ref().map(|w| &w.folder) != folder {
            shared.board = None;
            shared.watcher = None;
            if let Some(folder) = folder {
                match Watcher::new(folder.clone(), ctx.clone()) {
                    Ok(watcher) => {
                        if let (Some(doc), Ok(mut look)) = (&self.doc, watcher.look.lock()) {
                            *look = Some((self.edits, doc.clone()));
                        }
                        shared.watcher = Some(watcher);
                    }
                    Err(e) => shared.board = Some(Err(e.to_string())),
                }
            }
        }
        let seen = shared.watcher.iter().flat_map(|w| w.seen.try_iter());
        for seen in seen.collect::<Vec<_>>() {
            match seen {
                Seen::Board(board) => shared.board = Some(board),
                Seen::Unposted(edits, all) if edits == self.edits => shared.unposted = all,
                Seen::Unposted(..) => {}
            }
        }
    }
    /// Loads and posts what is to go by itself.
    fn go_along(&mut self) {
        let shared = &self.shared;
        let busy = shared.job.is_some() || !shared.orders.is_empty() || !shared.fetched.is_empty();
        let (Some(board), Some(doc), Some(member)) = (shared.known(), &self.doc, &shared.member)
        else {
            return;
        };
        if busy {
            return;
        }
        let here = doc.shared_tracks();
        if shared.loads {
            let news = board.tracks.iter().filter(|(track, own)| {
                let gone = shared.gone.contains(*track) || shared.unposted.contains(*track);
                !gone && own.missing == 0 && self.is_new(own, here.get(*track), member)
            });
            let news = news.filter_map(|(_, own)| own.latest.clone());
            let news = news.filter(|id| !shared.failed.contains(id));
            let news = news.filter_map(|id| Some((id.clone(), board.version(&id)?.clone(), false)));
            let news = news.collect::<Vec<_>>();
            if !news.is_empty() {
                return self.shared.orders.push(Order::Load(news));
            }
        }
        let rested = shared.looked.1.is_some_and(|at| at.elapsed() >= REST);
        if shared.posts && rested {
            let mine = shared.unposted.iter().filter_map(|track| {
                let own = board.tracks.get(track)?;
                let unit = here.get(track)?;
                let base = doc.stake(unit)?.base.clone();
                let free = own.owner.as_ref().is_none_or(|o| *o == member.id);
                (free && base == own.latest).then(|| (unit.clone(), base))
            });
            let mine = mine.collect::<Vec<_>>();
            if !mine.is_empty() {
                self.shared.orders.push(Order::Post(mine));
            }
        }
    }
    /// Whether another one has posted what is not here.
    fn is_new(&self, own: &Standing, unit: Option<&Vec<usize>>, member: &Member) -> bool {
        let by = |id: &PostId| id.author != member.id;
        let base = unit.and_then(|u| self.doc.as_ref()?.stake(u)?.base.clone());
        let lost = base.as_ref().is_some_and(|b| own.lost.contains(b));
        own.latest.as_ref().is_some_and(by) && base != own.latest && !lost
    }
    fn begin_order(&mut self, ctx: &egui::Context) {
        if self.shared.job.is_some() || self.shared.orders.is_empty() {
            return;
        }
        let (Some(mut doc), Some(member)) = (self.doc.clone(), self.shared.member.clone()) else {
            return;
        };
        let order = self.shared.orders.remove(0);
        let mut reader = self.shared.reader.take().unwrap_or_default();
        let path = self.path.clone();
        let title = match &order {
            Order::Say(_) => "Posting",
            Order::Post(_) => "Posting tracks",
            Order::Load(_) => "Loading tracks",
        };
        if matches!(order, Order::Post(_)) {
            self.commit_pending_mix();
            doc = self.doc.clone().unwrap_or(doc);
        }
        let capture = self.hosts.capture(&doc);
        let (ctx, project) = (ctx.clone(), path.clone());
        let work = move || {
            let mut made = Vec::new();
            match order {
                Order::Say(what) => made.push(member.send(&mut reader, what).map(|_| Made::Said)),
                Order::Post(all) => {
                    // As it sounds now, with what its plug-ins say of themselves.
                    let said = capture.insist(&mut doc, None);
                    for (unit, base) in all.into_iter().filter(|_| said.is_ok()) {
                        let done = doc.post_track(&project, &unit, base, &mut reader);
                        made.push(done.map(|(track, id)| Made::Posted { unit, track, id }));
                    }
                    made.extend(said.err().map(Err));
                }
                Order::Load(all) => {
                    for (id, version, apart) in all {
                        let done = doc.fetch_track(&project, &version);
                        made.push(done.map(|tracks| {
                            Made::Fetched(Fetched {
                                id,
                                version,
                                tracks,
                                apart,
                            })
                        }));
                    }
                }
            }
            ctx.request_repaint();
            let made = made.into_iter().map(|m| m.map_err(|e| e.to_string()));
            (doc, reader, made.collect())
        };
        match thread::Builder::new()
            .name("shared session".into())
            .spawn(work)
        {
            Ok(worker) => {
                self.shared.job = Some(Job {
                    title,
                    path,
                    worker,
                });
            }
            Err(e) => self.status = format!("Error · {e}"),
        }
    }
    fn end_order(&mut self) {
        let Some(job) = self.shared.job.take_if(|j| j.worker.is_finished()) else {
            return;
        };
        let Ok((then, reader, all)) = job.worker.join() else {
            self.status = "Error · the shared folder could not be used".into();
            return;
        };
        self.shared.reader = Some(reader);
        if job.path != self.path {
            return;
        }
        let (mut posted, mut wrong) = (0, Vec::new());
        for made in all {
            match made {
                Ok(Made::Said) => {}
                Ok(Made::Posted { unit, track, id }) => {
                    let Some(doc) = &mut self.doc else { return };
                    self.hosts.note(doc);
                    if let Err(e) = doc.note_posted(&then, &unit, &track, &id) {
                        wrong.push(e.to_string());
                    }
                    posted += 1;
                    self.recovery.changed();
                    self.note_stakes(&track);
                }
                Ok(Made::Fetched(own)) => self.shared.fetched.push(own),
                Err(e) => wrong.push(e),
            }
        }
        if !wrong.is_empty() {
            self.status = format!("Error · {}", wrong.join(" · "));
        } else if posted > 0 {
            let plural = if posted == 1 { "" } else { "s" };
            self.status = format!("Posted {posted} track{plural}");
        }
    }
    /// All that has come is one step to undo.
    fn put_fetched(&mut self) {
        self.commit_pending_mix();
        let mut left = std::mem::take(&mut self.shared.fetched);
        // In the order in which they were posted.
        left.sort_by(|a, b| a.id.cmp(&b.id));
        let Some(before) = self.doc.clone() else {
            return;
        };
        let (mut next, mut done) = (before.clone(), Vec::new());
        let mut wrong = Vec::new();
        // A track can need a bus that comes with it.
        while !left.is_empty() {
            let count = left.len();
            wrong.clear();
            left.retain(|own| {
                let tracks = own.tracks.clone();
                match next.put_track(&own.id, &own.version, tracks, own.apart) {
                    Ok(()) => done.push((own.id.clone(), own.version.track.clone())),
                    Err(e) => {
                        wrong.push(e.to_string());
                        return true;
                    }
                }
                false
            });
            if left.len() == count {
                break;
            }
        }
        self.shared
            .failed
            .extend(left.into_iter().map(|own| own.id));
        if !done.is_empty() {
            let count = done.len();
            let plural = if count == 1 { "" } else { "s" };
            let told = format!("Loaded {count} track{plural} from others");
            // The marks of new tracks tell what they are as soon as they are here.
            next.mark_tracks();
            for t in &next.tracks {
                let own = t.props.shared.as_ref();
                let own = own.filter(|s| done.iter().any(|d| d.1 == s.track));
                self.shared
                    .stakes
                    .extend(t.props.mark.id().zip(own.cloned()));
            }
            let chosen = self.chosen();
            let kept = self.shared.stakes.clone();
            if let Err(e) = self.adopt(before, next, self.pool.clone(), chosen, &told) {
                self.shared.failed.extend(done.into_iter().map(|d| d.0));
                self.shared.stakes = kept;
                self.keep_known_stakes();
                wrong.push(e.to_string());
            }
        }
        if !wrong.is_empty() {
            self.status = format!("Error · {}", wrong.join(" · "));
        }
    }
    /// Nothing was loaded, so what is here says what its tracks are.
    fn keep_known_stakes(&mut self) {
        let Some(doc) = &self.doc else { return };
        let all = doc.tracks.iter();
        let all = all.filter_map(|t| t.props.mark.id().zip(t.props.shared.clone()));
        self.shared.stakes = all.collect();
    }
    /// Makes a folder for this session inside of one that others have too, and posts all.
    fn share_session(&mut self) -> Result<()> {
        let member = Member::new(PathBuf::new(), &self.shared.name)?;
        if self.unsaved || self.path.as_os_str().is_empty() {
            return Err("save the session first".into());
        }
        let Some(folder) = FileDialog::new()
            .set_title("A folder that the others have too")
            .pick_folder()
        else {
            return Ok(());
        };
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let name = self.path.file_stem().unwrap_or_default().to_string_lossy();
        let folder = folder.join(format!("{name} Shared"));
        shared::create(&folder, &name, doc.sample_rate)?;
        let mut units = BTreeSet::new();
        for i in doc.rows() {
            use brotools_engine::Kind::{Audio, Auxiliary, Instrument};
            if matches!(doc.tracks[i].kind(), Audio | Auxiliary | Instrument) {
                units.insert(doc.shared_unit(i));
            }
        }
        let units = units.into_iter().map(|u| (u, None)).collect();
        self.join(Member { folder, ..member });
        self.shared.orders.push(Order::Post(units));
        Ok(())
    }
    fn join(&mut self, member: Member) {
        self.shared.member = Some(member.clone());
        if let Some(doc) = &mut self.doc {
            doc.set_member(Some(member));
            self.recovery.changed();
        }
        self.shared.orders.push(Order::Say(What::Join));
    }
    /// Begins a session here that gets the tracks of a shared one.
    fn open_shared(&mut self) -> Result<()> {
        let member = Member::new(PathBuf::new(), &self.shared.name)?;
        if self.dirty() {
            return Err("save changes to the open session first".into());
        }
        let Some(folder) = FileDialog::new()
            .set_title("The folder of the shared session")
            .pick_folder()
        else {
            return Ok(());
        };
        let root = shared::root(&folder)?;
        let Some(path) = FileDialog::new()
            .set_title("Your own session, outside of that folder")
            .add_filter("Bro Tools session", &["brotools"])
            .set_file_name(format!("{}.brotools", root.name.replace(['/', '\\'], "_")))
            .save_file()
        else {
            return Ok(());
        };
        let path = path.with_extension("brotools");
        let home = path.parent().ok_or("choose a folder")?.canonicalize()?;
        if home.starts_with(folder.canonicalize()?) {
            return Err("your own session has to be outside of the shared folder".into());
        }
        let member = Member { folder, ..member };
        let mut doc = shared::blank(root.sample_rate);
        doc.set_member(Some(member.clone()));
        doc.save_new(&path)?;
        self.run(Action::Open(path))?;
        self.keep_stakes();
        self.join(member);
        self.shared.loads = true;
        Ok(())
    }
    fn collaboration_window(&mut self, ctx: &egui::Context, free: bool) {
        if !self.shared.open {
            return;
        }
        let mut open = true;
        let mut act = None;
        egui::Window::new("Collaboration")
            .open(&mut open)
            .collapsible(false)
            .default_size([620., 360.])
            .show(ctx, |ui| {
                ui.add_enabled_ui(free, |ui| act = self.collaboration_face(ui));
            });
        self.shared.open = open;
        let done = match act {
            None => Ok(()),
            Some(Act::Share) => self.share_session(),
            Some(Act::Open) => self.open_shared(),
            Some(Act::Order(order)) => {
                self.shared.orders.push(order);
                Ok(())
            }
        };
        if let Err(e) = done {
            self.status = format!("Error · {e}");
        }
    }
    fn collaboration_face(&mut self, ui: &mut egui::Ui) -> Option<Act> {
        let Some(member) = self.shared.member.clone() else {
            return self.collaboration_form(ui);
        };
        let mut act = None;
        ui.horizontal(|ui| {
            ui.label(format!("You are {}", member.name));
            ui.weak(member.folder.display().to_string());
        });
        let board = match &self.shared.board {
            Some(Ok(board)) => board.clone(),
            Some(Err(e)) => {
                ui.colored_label(skin::RED, e);
                return None;
            }
            None => {
                ui.label("Reading the shared folder…");
                return None;
            }
        };
        let doc = self.doc.as_ref()?;
        let here = doc.shared_tracks();
        let (mut post, mut load) = (Vec::new(), Vec::new());
        let chosen = self.chosen().into_iter().next();
        let rows = egui::ScrollArea::vertical().max_height(220.);
        rows.show(ui, |ui| {
            egui::Grid::new("shared tracks")
                .striped(true)
                .show(ui, |ui| {
                    for (track, own) in &board.tracks {
                        let unit = here.get(track);
                        ui.label(&own.name);
                        act = owner(ui, &board, own, &member, track).or(act.take());
                        let base = unit.and_then(|u| doc.stake(u)?.base.clone());
                        let changed = unit.is_some() && self.shared.unposted.contains(track);
                        let newer = base != own.latest;
                        let mine = own.owner.as_ref().is_none_or(|o| *o == member.id);
                        let version = |id: &PostId| Some((id.clone(), board.version(id)?.clone()));
                        let latest = own.latest.as_ref().and_then(version);
                        ui.label(match (unit.is_some(), changed, newer) {
                            _ if own.missing > 0 => "Waits for recordings",
                            (false, ..) => "Not loaded",
                            (_, true, true) => "Changed here and by others",
                            (_, true, false) => "Changed here",
                            (_, false, true) => "Newer from others",
                            _ => "Up to date",
                        });
                        if changed && mine && !newer {
                            post.extend(unit.map(|u| (u.clone(), base.clone())));
                        }
                        let name = if newer { "Post Over Theirs" } else { "Post" };
                        let may = changed && mine;
                        if ui.add_enabled(may, egui::Button::new(name)).clicked()
                            && let Some(unit) = unit
                        {
                            let one = (unit.clone(), own.latest.clone());
                            act = Some(Act::Order(Order::Post(vec![one])));
                        }
                        let apart = changed;
                        let name = if apart { "Load as New Track" } else { "Load" };
                        let may = newer && own.missing == 0;
                        if may && !apart {
                            load.extend(latest.clone().map(|(id, v)| (id, v, false)));
                        }
                        if ui.add_enabled(may, egui::Button::new(name)).clicked()
                            && let Some((id, version)) = latest
                        {
                            act = Some(Act::Order(Order::Load(vec![(id, version, apart)])));
                        }
                        ui.end_row();
                        // They came to nothing, and are all still there.
                        for (id, lost) in own.lost.iter().rev().take(5).filter_map(version) {
                            ui.label("");
                            ui.weak(format!(
                                "{} posted at the same time",
                                board.name_of(&id.author)
                            ));
                            ui.label("");
                            ui.label("");
                            if ui.button("Load as New Track").clicked() {
                                act = Some(Act::Order(Order::Load(vec![(id, lost, true)])));
                            }
                            ui.end_row();
                        }
                    }
                });
        });
        ui.horizontal(|ui| {
            let idle = self.shared.job.is_none();
            let all = egui::Button::new("Post All My Changes");
            if ui.add_enabled(idle && !post.is_empty(), all).clicked() {
                act = Some(Act::Order(Order::Post(std::mem::take(&mut post))));
            }
            let all = egui::Button::new("Load All");
            if ui.add_enabled(idle && !load.is_empty(), all).clicked() {
                act = Some(Act::Order(Order::Load(std::mem::take(&mut load))));
            }
            ui.checkbox(&mut self.shared.posts, "Post by Itself");
            ui.checkbox(&mut self.shared.loads, "Load by Itself");
            let track = chosen;
            let track = track.filter(|&i| doc.tracks[i].props.shared.is_none());
            let new = ui.add_enabled(track.is_some(), egui::Button::new("Share Selected Track"));
            if let Some(track) = track.filter(|_| new.clicked()) {
                act = Some(Act::Order(Order::Post(vec![(
                    doc.shared_unit(track),
                    None,
                )])));
            }
            if let Some(job) = &self.shared.job {
                ui.spinner();
                ui.label(job.title);
            }
        });
        let names = board.people.values().map(String::as_str);
        ui.label(format!("With: {}", names.collect::<Vec<_>>().join(", ")));
        for (id, track) in board.refused.iter().rev().take(3) {
            let name = board.tracks.get(track).map_or("a track", |t| &t.name);
            let who = board.name_of(&id.author);
            ui.weak(format!(
                "{who} wanted to take {name}, but another one was first"
            ));
        }
        for wait in board.waits.iter().take(5) {
            ui.colored_label(skin::ORANGE, format!("Waiting · {wait}"));
        }
        ui.separator();
        for (name, _, text) in board.said.iter().rev().take(5).rev() {
            ui.label(format!("{name}: {text}"));
        }
        ui.horizontal(|ui| {
            let line = egui::TextEdit::singleline(&mut self.shared.text).char_limit(500);
            let line = ui.add(line.hint_text("Say something").desired_width(400.));
            let enter = line.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (ui.button("Send").clicked() || enter) && !self.shared.text.trim().is_empty() {
                let text = std::mem::take(&mut self.shared.text);
                act = Some(Act::Order(Order::Say(What::Say { text })));
            }
        });
        act
    }
    fn collaboration_form(&mut self, ui: &mut egui::Ui) -> Option<Act> {
        ui.label(
            "Share a session through a folder that all of you have, such as a network drive or \
             a folder that a program of yours keeps in step.",
        );
        ui.horizontal(|ui| {
            ui.label("Your name:");
            ui.add(egui::TextEdit::singleline(&mut self.shared.name).char_limit(60));
        });
        let mut act = None;
        ui.horizontal(|ui| {
            let share = egui::Button::new("Share This Session…");
            if ui.add_enabled(self.doc.is_some(), share).clicked() {
                act = Some(Act::Share);
            }
            if ui.button("Open Shared Session…").clicked() {
                act = Some(Act::Open);
            }
        });
        act
    }
}
enum Act {
    Share,
    Open,
    Order(Order),
}
/// Who owns a track, and what can be done about that.
fn owner(
    ui: &mut egui::Ui,
    board: &Board,
    own: &Standing,
    member: &Member,
    track: &str,
) -> Option<Act> {
    let mut what = None;
    ui.horizontal(|ui| {
        let track = track.to_owned();
        match &own.owner {
            None => {
                ui.weak("Nobody");
                if ui.button("Take").clicked() {
                    let seize = false;
                    what = Some(What::Take { track, seize });
                }
            }
            Some(id) if *id == member.id => {
                ui.colored_label(skin::NUMBER, "You");
                if ui.button("Release").clicked() {
                    what = Some(What::Release { track });
                }
                let asked = own.asked.iter().map(|a| board.name_of(a));
                let asked = asked.collect::<Vec<_>>().join(", ");
                if !asked.is_empty() {
                    ui.colored_label(skin::ORANGE, format!("{asked} would like it"));
                }
            }
            Some(id) => {
                ui.colored_label(skin::ORANGE, board.name_of(id));
                let asked = own.asked.contains(&member.id);
                if ui
                    .add_enabled(!asked, egui::Button::new("Request"))
                    .clicked()
                {
                    what = Some(What::Request { track });
                } else if ui.button("Seize").clicked() {
                    let seize = true;
                    what = Some(What::Take { track, seize });
                }
            }
        }
    });
    what.map(|what| Act::Order(Order::Say(what)))
}
