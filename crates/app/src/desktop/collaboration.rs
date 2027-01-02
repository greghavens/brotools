//! Working on a session with others by way of a shared folder: the window, and the two
//! threads that read and write there. Nothing in here waits for that folder, which can be
//! at the far end of a network.
use super::*;
use brotools_engine::{
    Track,
    shared::{self, Arrived, Board, Member, PostId, Reader, Refused, Stake, Standing, What},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Mutex, mpsc},
};

/// Open each distinct movie once, outside the UI and audio threads. A
/// matching digest alone cannot say whether a movie has the posted frames.
fn movies_fit(project: &std::path::Path, video: Option<&brotools_engine::Video>) -> Result<()> {
    let mut seen = BTreeMap::new();
    for shot in video.into_iter().flat_map(|v| v.shots()) {
        let path = brotools_engine::video::movie_file(&shot.media, project);
        let timing = match seen.entry(path) {
            std::collections::btree_map::Entry::Occupied(old) => old.into_mut(),
            std::collections::btree_map::Entry::Vacant(new) => {
                let movie = crate::movie::open(new.key())?;
                new.insert((movie.count, movie.pace, movie.timing))
            }
        };
        if timing.0 != shot.whole || timing.1 != shot.pace || timing.2 != shot.timing {
            return Err("the movie timing differs from the video clip".into());
        }
    }
    Ok(())
}

/// How often the folder is read, and how long an edit rests before it is posted by itself.
const TURN: Duration = Duration::from_secs(3);
const REST: Duration = Duration::from_secs(10);

/// How long something that could not be loaded rests at first, and at most.
const PAUSE: Duration = Duration::from_secs(5);
const PAUSES: u32 = 6;

/// Counts every change of the session, those of the mixer and of plug-ins too.
type Revision = (u64, u64);
/// The session to look at next, as it was at that count.
type Look = Arc<Mutex<Option<(Revision, Session)>>>;

/// What the watching thread has to say.
enum Seen {
    Board(std::result::Result<Box<Board>, String>),
    /// The shared tracks with changes that are not posted, at that count of edits.
    Unposted(Revision, BTreeSet<String>),
}
struct Watcher {
    folder: PathBuf,
    look: Look,
    stop: Arc<AtomicBool>,
    seen: mpsc::Receiver<Seen>,
}
impl Watcher {
    fn new(folder: PathBuf, ctx: egui::Context) -> Result<Self> {
        let (send, seen) = mpsc::channel();
        let look = Look::default();
        let stop = Arc::new(AtomicBool::new(false));
        let (own, halt, from) = (look.clone(), stop.clone(), folder.clone());
        let watch = move || {
            let (mut reader, mut last, mut read) = (Reader::default(), None, None::<Instant>);
            while !halt.load(Relaxed) {
                let next = own.lock().map_or(None, |mut own| own.take());
                if let Some((edits, doc)) = next {
                    let all = doc.unposted();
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
/// A track of this session, as it was when something was asked for.
#[derive(Clone, PartialEq)]
struct Asked {
    mark: u64,
    /// What it is to the others, and the post that it was like last.
    track: Option<String>,
    base: Option<PostId>,
}
/// Something to be done in the folder. It waits for its turn, so each says what it is
/// about, and is looked at again before it is carried out.
enum Order {
    Say(What),
    /// These tracks, each over this post.
    Post(Vec<(Asked, Option<PostId>)>),
    /// These posts, and whether nobody asked for it.
    Load(Vec<Want>, bool),
}
struct Want {
    id: PostId,
    /// What the track was like here.
    from: Option<PostId>,
    /// As a track of its own.
    apart: bool,
    /// What is no track goes over what the user saw here.
    over: Option<String>,
}
enum Made {
    Said,
    /// Or why the others were not told.
    Left(Option<String>),
    Posted {
        /// Nothing for what is no track.
        unit: Vec<usize>,
        stake: Box<Stake>,
    },
    Fetched(Box<Arrived>, bool),
    Refused(PostId, Refused),
    Wrong(String),
}
/// The session as it was then, the reader back with what the pool has searched, and what
/// became of each.
type Worked = (Session, (Reader, MediaPool), Vec<Made>);
struct Job {
    title: &'static str,
    /// Of the session it is for.
    turn: u64,
    worker: thread::JoinHandle<Worked>,
}
/// A post that could not be loaded.
struct Rest {
    until: Instant,
    times: u32,
}

#[derive(Default)]
pub(super) struct Collaboration {
    pub open: bool,
    name: String,
    text: String,
    /// Counts the sessions that were opened, the same one again too.
    turn: u64,
    begun: bool,
    watcher: Option<Watcher>,
    board: Option<Box<Board>>,
    /// Why the folder could not be read the last time.
    trouble: Option<String>,
    /// At which count of changes these tracks had some that are not posted.
    unposted: Option<(Revision, BTreeSet<String>)>,
    /// The count that was looked at last, and since when it has not moved.
    looked: Option<(Revision, Instant)>,
    reader: Option<Reader>,
    orders: Vec<Order>,
    job: Option<Job>,
    fetched: Vec<(Arrived, bool)>,
    /// What this session is to the others is no part of undo: it stays what it is,
    /// whatever state of the session comes back. By the marks of the tracks.
    member: Option<Member>,
    stakes: BTreeMap<u64, Box<Stake>>,
    /// Shared tracks that were taken out here. They do not come back by themselves.
    gone: BTreeSet<String>,
    /// What rests before it is tried again, and what is not tried again.
    rests: BTreeMap<PostId, Rest>,
    failed: BTreeMap<PostId, String>,
    loads: bool,
    posts: bool,
    /// Whether to leave is asked.
    leaving: bool,
    /// Whether the window has the keys, once it is open.
    front: Option<bool>,
    /// The field that is there and can be typed in.
    field: Option<egui::Id>,
}
impl Collaboration {
    /// Another session, or the same one opened again. Nothing that was asked for in the
    /// last one goes on in this one.
    pub fn renew(&mut self) {
        *self = Self {
            open: self.open,
            front: self.front,
            field: self.field,
            name: std::mem::take(&mut self.name),
            turn: self.turn + 1,
            ..Self::default()
        };
    }
    /// The tracks with changes, if that is known of the session as it is now.
    fn changes(&self, now: Revision) -> Option<&BTreeSet<String>> {
        let known = self.unposted.as_ref().filter(|(at, _)| *at == now);
        known.map(|(_, all)| all)
    }
    fn refuse(&mut self, id: PostId, why: Refused) {
        match why {
            Refused::Never(why) => _ = self.failed.insert(id, why),
            Refused::Later(_) => {
                let times = self.rests.get(&id).map_or(0, |r| r.times);
                let until = Instant::now() + PAUSE * (1 << times.min(PAUSES));
                let times = times + 1;
                self.rests.insert(id, Rest { until, times });
            }
        }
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
    fn changed_at(&self) -> Revision {
        (self.edits, self.recovery.revision)
    }
    /// An undo or a copy of a track says nothing about what the others have.
    pub(super) fn keep_stakes(&mut self) {
        let mut now = self.changed_at();
        let shared = &mut self.shared;
        let Some(doc) = &mut self.doc else {
            return;
        };
        if !shared.begun {
            shared.begun = true;
            shared.member = doc.member().cloned();
            if let Err(e) = doc.renew_stakes() {
                self.status = format!("Error · {e}");
            }
            for t in &doc.tracks {
                let stake = t.props.mark.id().zip(t.props.shared.clone());
                shared.stakes.extend(stake);
            }
        } else if shared.looked.is_none_or(|l| l.0 != now) {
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
                now.1 = self.recovery.revision;
            }
        } else {
            return;
        }
        shared.looked = Some((now, Instant::now()));
        self.look_again();
    }
    /// Has the watching thread compare the tracks with what was posted.
    fn look_again(&self) {
        let (Some(doc), Some(watcher)) = (&self.doc, &self.shared.watcher) else {
            return;
        };
        let mut doc = doc.clone();
        // As a post has it, with what the plug-ins have said of themselves.
        self.hosts.note(&mut doc);
        if let Ok(mut look) = watcher.look.lock() {
            *look = Some((self.changed_at(), doc));
        }
    }
    /// This track is what its stake says now.
    fn note_stakes(&mut self, track: &str) {
        let Some(doc) = &self.doc else { return };
        for t in &doc.tracks {
            let own = t.props.shared.as_ref().filter(|s| s.track == track);
            if let Some((mark, stake)) = t.props.mark.id().zip(own) {
                self.shared.stakes.insert(mark, stake.clone());
            }
        }
        (self.shared.looked, self.shared.unposted) = (None, None);
    }
    fn watch_folder(&mut self, ctx: &egui::Context) {
        let shared = &mut self.shared;
        let folder = shared.member.as_ref().map(|m| &m.folder);
        if shared.watcher.as_ref().map(|w| &w.folder) != folder {
            (shared.board, shared.trouble, shared.watcher) = (None, None, None);
            if let Some(folder) = folder {
                match Watcher::new(folder.clone(), ctx.clone()) {
                    Ok(watcher) => shared.watcher = Some(watcher),
                    Err(e) => shared.trouble = Some(e.to_string()),
                }
            }
            self.look_again();
        }
        let shared = &mut self.shared;
        let mut read = false;
        let seen = shared.watcher.iter().flat_map(|w| w.seen.try_iter());
        for seen in seen.collect::<Vec<_>>() {
            match seen {
                Seen::Board(Ok(board)) => {
                    (shared.board, shared.trouble, read) = (Some(board), None, true);
                    // What was missing can have come.
                    for rest in shared.rests.values_mut() {
                        rest.until = rest.until.min(Instant::now() + PAUSE);
                    }
                }
                // What was read before is still what the others have posted.
                Seen::Board(Err(e)) => shared.trouble = Some(e),
                Seen::Unposted(at, all) => shared.unposted = Some((at, all)),
            }
        }
        if read {
            self.lose_posts();
        }
    }
    /// Loads and posts what is to go by itself.
    fn go_along(&mut self) {
        let shared = &self.shared;
        let busy = shared.job.is_some() || !shared.orders.is_empty() || !shared.fetched.is_empty();
        let known = shared
            .board
            .as_deref()
            .zip(shared.changes(self.changed_at()));
        let (Some((board, changed)), Some(doc), Some(member)) = (known, &self.doc, &shared.member)
        else {
            return;
        };
        if busy {
            return;
        }
        let here = doc.shared_tracks();
        let rested = shared.looked.is_some_and(|l| l.1.elapsed() >= REST);
        if shared.posts && rested {
            let dated = board
                .tracks
                .iter()
                .filter(|(_, own)| own.owner.as_ref() == Some(&member.id))
                .filter(|(_, own)| own.latest.as_ref().is_some_and(|id| board.is_dated(id)));
            let all = changed.iter().chain(dated.map(|d| d.0));
            let mine = all.collect::<BTreeSet<_>>();
            let mine = mine.into_iter().filter_map(|track| {
                let own = board.tracks.get(track)?;
                let asked = self.asked_about(track, here.get(track))?;
                let free = own.owner.as_ref().is_none_or(|o| *o == member.id);
                let base = asked.base.clone();
                (free && !own.unknown && base == own.latest).then_some((asked, base))
            });
            let mine = mine.collect::<Vec<_>>();
            if !mine.is_empty() {
                return self.shared.orders.push(Order::Post(mine));
            }
        }
        if shared.loads {
            let rests = |id: &PostId| {
                let rest = shared.rests.get(id);
                shared.failed.contains_key(id) || rest.is_some_and(|r| r.until > Instant::now())
            };
            let news = board.tracks.iter().filter_map(|(track, own)| {
                let gone = shared.gone.contains(track) || changed.contains(track);
                let base = doc.base_of(track, here.get(track));
                let new = !gone && own.missing == 0 && is_new(own, base.as_ref(), member);
                let id = own.latest.clone().filter(|id| new && !rests(id))?;
                let asks = board.version(&id).is_some_and(|v| doc.groups_take(v));
                let asks = asks || board.is_dated(&id);
                (!asks).then_some(Want {
                    id,
                    from: base,
                    apart: false,
                    over: None,
                })
            });
            let news = news.collect::<Vec<_>>();
            if !news.is_empty() {
                self.shared.orders.push(Order::Load(news, true));
            }
        }
    }
    /// What a track of these lanes is to the others now.
    fn asked_of(&self, unit: &[usize]) -> Option<Asked> {
        let doc = self.doc.as_ref()?;
        let main = |i: &&usize| doc.tracks[**i].take.is_none_or(|t| t.lane == 0);
        let main = *unit.iter().find(main)?;
        let stake = doc.stake(unit);
        Some(Asked {
            mark: doc.tracks[main].props.mark.id()?,
            track: stake.map(|s| s.track.clone()),
            base: stake.and_then(|s| s.base.clone()),
        })
    }
    /// The same by its name for everybody, also for what is no track.
    fn asked_about(&self, track: &str, unit: Option<&Vec<usize>>) -> Option<Asked> {
        if !shared::is_thing(track) {
            return self.asked_of(unit?);
        }
        Some(Asked {
            mark: 0,
            track: Some(track.into()),
            base: self.doc.as_ref()?.base_of(track, None),
        })
    }
    /// The lanes of a track that was asked about, if nothing has become of it since.
    fn still(&self, asked: &Asked) -> Option<Vec<usize>> {
        let doc = self.doc.as_ref()?;
        if let Some(track) = asked.track.as_ref().filter(|t| shared::is_thing(t)) {
            return (doc.base_of(track, None) == asked.base).then(Vec::new);
        }
        let mut all = doc.tracks.iter();
        let i = all.position(|t| t.props.mark.id() == Some(asked.mark))?;
        let unit = doc.shared_unit(i);
        (self.asked_of(&unit).as_ref() == Some(asked)).then_some(unit)
    }
    fn begin_order(&mut self, ctx: &egui::Context) {
        if self.shared.job.is_some() || self.shared.orders.is_empty() {
            return;
        }
        // It is about the session as others will hear it.
        self.commit_pending_mix();
        let (Some(mut doc), Some(member)) = (self.doc.clone(), self.shared.member.clone()) else {
            return self.shared.orders.clear();
        };
        let order = self.shared.orders.remove(0);
        let mut reader = self.shared.reader.take().unwrap_or_default();
        let project = self.path.clone();
        let title = match &order {
            Order::Say(_) => "Posting",
            Order::Post(_) => "Posting tracks",
            Order::Load(..) => "Loading tracks",
        };
        let board = self.shared.board.as_deref();
        let latest = |track: &str| board?.tracks.get(track)?.latest.clone();
        let barred = |asked: &Asked| {
            let own = asked.track.as_ref().and_then(|t| board?.tracks.get(t));
            own.is_some_and(|o| o.unknown)
        };
        let (mut posts, mut loads, mut stale) = (Vec::new(), Vec::new(), 0);
        let (mut said, mut alone) = (None, false);
        match order {
            Order::Say(what) => said = Some(what),
            Order::Post(mut all) => {
                // With the first tempo go those that were posted without one. Edits wait for the
                // user.
                let first = |a: &(Asked, _)| a.0.track.as_deref() == Some(shared::TEMPO);
                if all.iter().any(first) && latest(shared::TEMPO).is_none() {
                    let here = doc.shared_tracks();
                    let mut now = doc.clone();
                    self.hosts.note(&mut now);
                    for (track, own) in board.iter().flat_map(|b| &b.tracks) {
                        let free = own.owner.as_ref().is_none_or(|o| *o == member.id);
                        let asked = here.get(track).and_then(|u| self.asked_of(u));
                        let asked = asked.filter(|a| free && a.base == own.latest);
                        let new = |a: &Asked| all.iter().all(|b| b.0 != *a);
                        let dated = own.latest.as_ref().and_then(|id| board?.version(id));
                        if let Some(asked) = asked.filter(new)
                            && dated.is_some_and(shared::Version::lacks_tempo)
                            && !now.is_unposted(&here[track])
                        {
                            all.push((asked, own.latest.clone()));
                        }
                    }
                }
                // The tempo comes first, folders ahead of what is in them, and groups after
                // the tracks that they name.
                all.sort_by_key(|(asked, _)| match asked.track.as_deref() {
                    Some(shared::TEMPO) => 0,
                    Some(thing) if shared::is_thing(thing) => usize::MAX,
                    _ => {
                        let unit = self.still(asked).unwrap_or_default();
                        unit.first().map_or(1, |&i| doc.depth(i) + 1)
                    }
                });
                for (asked, over) in all {
                    let there = asked.track.as_deref().map(latest);
                    match self
                        .still(&asked)
                        .filter(|_| there.is_none_or(|t| t == over) && !barred(&asked))
                    {
                        Some(unit) => posts.push((unit, asked.track, over)),
                        None => stale += 1,
                    }
                }
            }
            Order::Load(all, by_itself) => {
                alone = by_itself;
                let here = doc.shared_tracks();
                for want in all {
                    let version = board.and_then(|b| b.version(&want.id));
                    let version = version.filter(|v| {
                        let own = board.and_then(|b| b.tracks.get(&v.track));
                        let base = doc.base_of(&v.track, here.get(&v.track)) == want.from;
                        let dated = board.is_some_and(|b| b.is_dated(&want.id));
                        let known = own.is_some_and(|o| !o.unknown) && !dated;
                        known
                            && match &want.over {
                                Some(over) => {
                                    base && doc.seen_digest(&v.track).is_ok_and(|d| d == *over)
                                }
                                None => {
                                    want.apart
                                        || base && latest(&v.track).as_ref() == Some(&want.id)
                                }
                            }
                    });
                    match version.cloned() {
                        Some(version) => loads.push((want, version)),
                        None => stale += 1,
                    }
                }
            }
        }
        if stale > 0 {
            self.status = "Error · a track has changed since this was asked for, so look at it \
                           again"
                .into();
        }
        if said.is_none() && posts.is_empty() && loads.is_empty() {
            self.shared.reader = Some(reader);
            return;
        }
        let capture = self.hosts.capture(&doc);
        let mut pool = self.pool.clone();
        let ctx = ctx.clone();
        let work = move || {
            let mut made = Vec::new();
            if let Some(what) = said {
                let leaves = matches!(what, What::Leave);
                made.push(match member.send(&mut reader, what) {
                    done if leaves => Made::Left(done.err().map(|e| e.to_string())),
                    Ok(_) => Made::Said,
                    Err(e) => Made::Wrong(e.to_string()),
                });
            }
            if !posts.is_empty() {
                // As it sounds now, with what its plug-ins say of themselves.
                let known = capture.insist(&mut doc, None);
                for (unit, track, over) in posts.into_iter().filter(|_| known.is_ok()) {
                    let thing = track.filter(|t| shared::is_thing(t));
                    let done = match thing {
                        Some(track) if track == shared::VIDEO => {
                            movies_fit(&project, doc.video.as_deref())
                                .and_then(|()| doc.post_video(&project, over, &mut reader))
                        }
                        Some(track) => doc.post_thing(&track, over, &mut reader),
                        None => doc.post_track(&project, &unit, over, &mut reader),
                    };
                    // What follows can name it, as the tracks in a folder do.
                    let done = done.and_then(|stake| {
                        match unit.is_empty() {
                            true => doc.set_thing(stake.clone())?,
                            false => doc.note_posted(&doc.clone(), &unit, &stake)?,
                        }
                        Ok(Box::new(stake))
                    });
                    made.push(match done {
                        Ok(stake) => Made::Posted { unit, stake },
                        Err(e) => Made::Wrong(e.to_string()),
                    });
                }
                made.extend(known.err().map(|e| Made::Wrong(e.to_string())));
            }
            for (want, version) in loads {
                let fetched = doc
                    .fetch_track(&project, &version, &mut pool)
                    .and_then(|tracks| {
                        if version.track == shared::VIDEO {
                            version
                                .local_video()
                                .and_then(|v| movies_fit(&project, v.as_deref()))
                                .map_err(|e| Refused::Never(e.to_string()))?;
                        }
                        Ok(tracks)
                    });
                made.push(match fetched {
                    Ok(tracks) => Made::Fetched(
                        Box::new(Arrived {
                            id: want.id,
                            version,
                            tracks,
                            from: want.from,
                            apart: want.apart,
                            over: want.over,
                        }),
                        alone,
                    ),
                    Err(why) => Made::Refused(want.id, why),
                });
            }
            ctx.request_repaint();
            (doc, (reader, pool), made)
        };
        let worker = thread::Builder::new().name("shared session".into());
        let turn = self.shared.turn;
        match worker.spawn(work) {
            Ok(worker) => {
                self.shared.job = Some(Job {
                    title,
                    turn,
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
        let Ok((then, (reader, pool), all)) = job.worker.join() else {
            self.status = "Error · the shared folder could not be used".into();
            return;
        };
        if job.turn != self.shared.turn {
            return;
        }
        self.shared.reader = Some(reader);
        self.pool.learn(pool);
        let (mut posted, mut wrong) = (0, Vec::new());
        for made in all {
            match made {
                Made::Said => {}
                Made::Left(why) => return self.leave_shared(why),
                Made::Posted { unit, stake } => {
                    let Some(doc) = &mut self.doc else { return };
                    self.hosts.note(doc);
                    let noted = match unit.is_empty() {
                        true => doc.set_thing((*stake).clone()),
                        false => doc.note_posted(&then, &unit, &stake),
                    };
                    if let Err(e) = noted {
                        wrong.push(e.to_string());
                    }
                    posted += 1;
                    self.recovery.changed();
                    if unit.is_empty() {
                        self.shared.member = doc.member().cloned();
                    }
                    self.note_stakes(&stake.track);
                    self.lose_posts();
                }
                Made::Fetched(own, alone) => self.shared.fetched.push((*own, alone)),
                Made::Refused(id, why) => {
                    wrong.push(why.why().to_owned());
                    self.shared.refuse(id, why);
                }
                Made::Wrong(e) => wrong.push(e),
            }
        }
        if !wrong.is_empty() {
            self.status = format!("Error · {}", wrong.join(" · "));
        } else if posted > 0 {
            let plural = if posted == 1 { "" } else { "s" };
            self.status = format!("Posted {posted} change{plural}");
        }
    }
    /// The session stays as it is, and is one of its own from here on.
    fn leave_shared(&mut self, untold: Option<String>) {
        if let Some(doc) = &mut self.doc {
            doc.leave_shared();
        }
        self.shared.renew();
        // Nothing that comes back from the history shares it again.
        self.shared.begun = true;
        self.recovery.changed();
        self.status = match untold {
            None => "You have left the shared session".into(),
            Some(why) => format!("Error · you have left, but the others were not told: {why}"),
        };
    }
    /// Tracks here that were like a post that is lost have to be posted again.
    fn lose_posts(&mut self) {
        let shared = &mut self.shared;
        let Some(board) = &shared.board else { return };
        let count = shared.stakes.len();
        let mut lost = 0;
        for stake in shared.member.iter_mut().flat_map(|m| &mut m.things) {
            let base = stake.base.as_ref();
            if base.is_some_and(|b| board.without.contains_key(b)) {
                stake.lose();
                lost += 1;
            }
        }
        shared.stakes.retain(|_, stake| {
            let base = stake.base.as_ref();
            if base.is_none_or(|b| !board.without.contains_key(b)) {
                return true;
            }
            stake.lose();
            lost += 1;
            // One that nobody has any more can be shared anew.
            board.tracks.contains_key(&stake.track)
        });
        let gone = count - shared.stakes.len();
        if lost == 0 {
            return;
        }
        shared.looked = None;
        self.keep_stakes();
        self.status = match gone {
            0 => "Error · the others go on without a post that is lost, so post its track again",
            _ => "Error · the others go on without a post that is lost, so share its track again",
        }
        .into();
    }
    /// All that has come is one step to undo.
    fn put_fetched(&mut self) {
        self.commit_pending_mix();
        let mut all = std::mem::take(&mut self.shared.fetched);
        // Tracks go along with a new tempo first, and then others come in that have it.
        let tempo = |one: &(Arrived, bool)| one.0.version.track == shared::TEMPO;
        if all.iter().any(tempo) {
            let (first, rest) = all.into_iter().partition(tempo);
            (all, self.shared.fetched) = (first, rest);
        }
        // The board can say something else of these tracks by now.
        let board = self.shared.board.as_deref();
        let count = all.len();
        all.retain(|(one, alone)| {
            let own = board.and_then(|b| b.tracks.get(&one.version.track));
            // It can have been given up since.
            let gone = board.is_some_and(|b| b.without.contains_key(&one.id));
            let fits = own.is_some_and(|o| is_settled(o, one.from.as_ref(), *alone));
            let dated = board.is_some_and(|b| b.is_dated(&one.id));
            let known = own.is_none_or(|o| !o.unknown) && !dated;
            !gone && known && (one.apart || one.over.is_some() || fits)
        });
        if all.len() < count {
            self.status = "Error · a track waits for a post that is not here".into();
        }
        let mut all = all.into_iter().map(|(one, _)| one).collect::<Vec<_>>();
        let Some(before) = self.doc.clone() else {
            return;
        };
        // In the order in which they were posted.
        all.sort_by(|a, b| a.id.cmp(&b.id));
        let ids = all.iter().map(|one| one.id.clone()).collect::<Vec<_>>();
        let from = all.iter().map(|one| (one.id.clone(), one.from.clone()));
        let from = from.collect::<BTreeMap<_, _>>();
        let mut next = before.clone();
        self.hosts.note(&mut next);
        let mut refused = next.load_tracks(all, &self.path, &mut self.pool);
        // A change of tempo waits here, not in the window, for what it stretches.
        if next.changes_tempo(&before).unwrap_or(true)
            && !next.stretch_ready(&self.path, &self.pool)
        {
            let why = Refused::Later("its recordings have to be searched first".into());
            refused = ids.iter().map(|id| (id.clone(), why.clone())).collect();
        }
        let mut wrong = refused
            .iter()
            .map(|r| r.1.why().to_owned())
            .collect::<Vec<_>>();
        let done = ids
            .into_iter()
            .filter(|id| refused.iter().all(|r| r.0 != *id));
        let done = done.collect::<Vec<_>>();
        for (id, why) in refused {
            self.shared.refuse(id, why);
        }
        if !done.is_empty() {
            let count = done.len();
            let plural = if count == 1 { "" } else { "s" };
            let told = format!("Loaded {count} change{plural} from others");
            let own = |t: &Track| t.props.mark.id().zip(t.props.shared.clone());
            let kept = (self.shared.stakes.clone(), self.shared.member.clone());
            self.shared.member = next.member().cloned();
            // One that came second is a change over what was here, for the user to post.
            let things = self.shared.member.iter_mut().flat_map(|m| &mut m.things);
            for stake in things {
                let board = self.shared.board.as_deref();
                let own = board.and_then(|b| b.tracks.get(&stake.track));
                let id = stake.base.clone().filter(|id| done.contains(id));
                if let Some(id) = id.filter(|id| own.is_some_and(|o| o.lost.contains(id))) {
                    stake.lose();
                    stake.base = from.get(&id).cloned().flatten();
                }
            }
            self.shared
                .stakes
                .extend(next.tracks.iter().filter_map(own));
            let chosen = self.chosen();
            match self.adopt(before, next, self.pool.clone(), chosen, &told) {
                Ok(()) => {
                    for id in done {
                        self.shared.rests.remove(&id);
                        self.shared.failed.remove(&id);
                    }
                    self.shared.looked = None;
                    self.lose_posts();
                }
                Err(e) => {
                    (self.shared.stakes, self.shared.member) = kept;
                    for id in done {
                        self.shared.refuse(id, Refused::Later(e.to_string()));
                    }
                    wrong.push(e.to_string());
                }
            }
        }
        if !wrong.is_empty() {
            self.status = format!("Error · {}", wrong.join(" · "));
        }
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
            units.insert(doc.shared_unit(i));
        }
        let things = shared::THINGS.iter().map(|t| t.0);
        // The initial share covers the audio session. A movie may contain
        // other sound and metadata. Its first post requires the Video row.
        let things = things.filter(|t| *t != shared::VIDEO).filter(|t| {
            let mut doc = doc.clone();
            doc.set_member(None);
            doc.is_thing_unposted(t)
        });
        let things = things.collect::<Vec<_>>();
        let units = units.iter().filter_map(|u| self.asked_of(u));
        // Whatever they were in another folder, they are new in this one.
        let units = units.map(|a| Asked {
            track: None,
            base: None,
            ..a
        });
        let things = things.into_iter().map(|track| Asked {
            mark: 0,
            track: Some(track.into()),
            base: None,
        });
        let units = units.chain(things).map(|a| (a, None)).collect();
        self.shared.stakes.clear();
        self.join(Member { folder, ..member });
        self.shared.orders.push(Order::Post(units));
        Ok(())
    }
    fn join(&mut self, member: Member) {
        self.shared.member = Some(member);
        self.shared.looked = None;
        self.keep_stakes();
        self.shared.orders.push(Order::Say(What::Join));
    }
    /// Begins a session here that gets the tracks of a shared one.
    fn open_shared(&mut self) -> Result<()> {
        let member = Member::new(PathBuf::new(), &self.shared.name)?;
        self.settle_owns();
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
            self.shared.front = None;
            if let Some(old) = self.shared.field.take() {
                ctx.memory_mut(|m| m.surrender_focus(old));
            }
            return;
        }
        let mut open = true;
        let mut act = None;
        let old = self.shared.field.take();
        let shown = egui::Window::new("Collaboration")
            .open(&mut open)
            .collapsible(false)
            .default_size([620., 360.])
            .show(ctx, |ui| {
                ui.add_enabled_ui(free, |ui| act = self.collaboration_face(ui));
            });
        // Until something else is clicked, all that is typed goes to its field and not to
        // the commands of the session.
        let own = shown.map(|s| s.response.layer_id);
        let front = window::leads(ctx, own, &mut self.shared.front);
        let front = front && !ctx.input(|i| i.key_pressed(egui::Key::Escape));
        self.shared.front = Some(front);
        let now = self.shared.field;
        let want = now.filter(|_| front && open);
        ctx.memory_mut(|m| {
            for id in old.into_iter().chain(now).filter(|id| want != Some(*id)) {
                m.surrender_focus(id);
            }
            if let Some(id) =
                want.filter(|_| m.focused().is_none() && m.top_modal_layer().is_none())
            {
                m.request_focus(id);
            }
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
        if let Some(e) = &self.shared.trouble {
            ui.colored_label(skin::RED, e);
        }
        let board = match &self.shared.board {
            Some(board) => board.clone(),
            None => {
                ui.label("Reading the shared folder…");
                return None;
            }
        };
        let doc = self.doc.as_ref()?;
        let here = doc.shared_tracks();
        let known = self.shared.changes(self.changed_at());
        // As in the session, and then those that are not here yet.
        let mut order = board.tracks.iter().collect::<Vec<_>>();
        order.sort_by_key(|(track, own)| {
            let at = here.get(*track).and_then(|u| u.first());
            let at = at.map_or(usize::MAX - 1, |at| at + 1);
            let at = match track.as_str() {
                shared::TEMPO => 0,
                thing if shared::is_thing(thing) => usize::MAX,
                _ => at,
            };
            (at, &own.name)
        });
        let (mut post, mut load) = (Vec::new(), Vec::new());
        let chosen = self.chosen().into_iter().next();
        let (mut posts, mut loads) = (self.shared.posts, self.shared.loads);
        let rows = egui::ScrollArea::vertical().max_height(220.);
        rows.show(ui, |ui| {
            egui::Grid::new("shared tracks")
                .striped(true)
                .show(ui, |ui| {
                    for &(track, own) in &order {
                        let unit = here.get(track);
                        ui.label(&own.name);
                        act = owner(ui, &board, own, &member, track).or(act.take());
                        let base = doc.base_of(track, unit);
                        let thing = shared::is_thing(track);
                        let changed = known.is_some_and(|k| k.contains(track));
                        let changed = (thing || unit.is_some()) && changed;
                        let there = unit.is_some() || thing && (changed || base.is_some());
                        let asked = self.asked_about(track, unit);
                        // One of its own that is on its way is not older than what is there.
                        let latest = own.latest.as_ref().and_then(|id| board.version(id));
                        let takes = thing && latest.is_some_and(|v| doc.groups_take(v));
                        let dated = own.latest.as_ref().is_some_and(|id| board.is_dated(id));
                        let settled = !own.unknown && is_settled(own, base.as_ref(), false);
                        let newer = settled && base != own.latest;
                        let mine = own.owner.as_ref().is_none_or(|o| *o == member.id);
                        ui.label(match (there, changed, newer) {
                            _ if own.unknown => "Needs a later Bro Tools",
                            _ if dated => "Has to be posted again",
                            _ if !settled => "On its way",
                            _ if own.missing > 0 && track == shared::VIDEO => "Waits for movies",
                            _ if own.missing > 0 => "Waits for recordings",
                            (false, ..) => "Not loaded",
                            (_, true, true) => "Changed here and by others",
                            (_, true, false) => "Changed here",
                            (_, false, true) if takes => "Newer, and takes from your tracks",
                            (_, false, true) => "Newer from others",
                            _ => "Up to date",
                        });
                        if (changed || dated) && mine && settled && !newer {
                            post.extend(asked.clone().map(|a| (a, base.clone())));
                        }
                        let name = if newer { "Post Over Theirs" } else { "Post" };
                        let may = (changed || dated && !newer) && mine && settled;
                        if ui.add_enabled(may, egui::Button::new(name)).clicked()
                            && let Some(asked) = asked
                        {
                            let one = (asked, own.latest.clone());
                            act = Some(Act::Order(Order::Post(vec![one])));
                        }
                        let apart = changed || takes;
                        let name = match (apart, thing) {
                            (true, true) => "Load Over Mine",
                            (true, false) => "Load as New Track",
                            _ => "Load",
                        };
                        let may = newer && !dated && own.missing == 0 && known.is_some();
                        let over = || doc.seen_digest(track).ok().filter(|_| thing);
                        let want = |id: &PostId, apart: bool| Want {
                            id: id.clone(),
                            from: base.clone(),
                            apart: apart && !thing,
                            over: apart.then(over).flatten(),
                        };
                        if may && !apart {
                            load.extend(own.latest.as_ref().map(|id| want(id, false)));
                        }
                        if ui.add_enabled(may, egui::Button::new(name)).clicked()
                            && let Some(id) = &own.latest
                        {
                            let one = vec![want(id, apart)];
                            act = Some(Act::Order(Order::Load(one, false)));
                        }
                        ui.end_row();
                        // They came to nothing, and are all still there.
                        for id in own.lost.iter().rev().take(5) {
                            ui.label("");
                            ui.weak(format!(
                                "{} posted at the same time",
                                board.name_of(&id.author)
                            ));
                            ui.label("");
                            ui.label("");
                            let name = match thing {
                                true => "Load Over Mine",
                                false => "Load as New Track",
                            };
                            let button = egui::Button::new(name);
                            if ui
                                .add_enabled(!own.unknown && !board.is_dated(id), button)
                                .clicked()
                            {
                                let one = vec![want(id, true)];
                                act = Some(Act::Order(Order::Load(one, false)));
                            }
                            ui.end_row();
                        }
                    }
                    for (track, name) in shared::THINGS {
                        let here = known.is_some_and(|k| k.contains(track));
                        if !here || board.tracks.contains_key(track) {
                            continue;
                        }
                        ui.label(name);
                        ui.weak("Nobody");
                        ui.label("Not shared");
                        let button = if track == shared::VIDEO {
                            "Share Video and Movies"
                        } else {
                            "Share"
                        };
                        if ui.button(button).clicked() {
                            let asked = self.asked_about(track, None);
                            let one = asked.map(|a| Order::Post(vec![(a, None)]));
                            act = one.map(Act::Order).or(act.take());
                        }
                        ui.end_row();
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
                act = Some(Act::Order(Order::Load(std::mem::take(&mut load), false)));
            }
            ui.checkbox(&mut posts, "Post by Itself");
            ui.checkbox(&mut loads, "Load by Itself");
            let track = chosen;
            let track = track.filter(|&i| doc.tracks[i].props.shared.is_none());
            let new = ui.add_enabled(track.is_some(), egui::Button::new("Share Selected Track"));
            if let Some(track) = track.filter(|_| new.clicked()) {
                let asked = self.asked_of(&doc.shared_unit(track));
                let one = asked.map(|a| Order::Post(vec![(a, None)]));
                act = one.map(Act::Order).or(act.take());
            }
            if let Some(job) = &self.shared.job {
                ui.spinner();
                ui.label(job.title);
            }
        });
        (self.shared.posts, self.shared.loads) = (posts, loads);
        for why in self.shared.failed.values().take(3) {
            ui.weak(format!("Not loaded: {why}"));
        }
        let names = |gone| {
            let all = board.people.iter();
            let all = all.filter(|(id, _)| board.left.contains(*id) == gone);
            all.map(|p| p.1.as_str()).collect::<Vec<_>>().join(", ")
        };
        ui.label(format!("With: {}", names(false)));
        if !board.left.is_empty() {
            ui.weak(format!("Left: {}", names(true)));
        }
        let (own, others): (Vec<_>, Vec<_>) = board
            .without
            .iter()
            .partition(|(id, _)| id.author == member.id);
        if !own.is_empty() {
            let own = own.iter().map(|(id, _)| id.number.to_string());
            let own = own.collect::<Vec<_>>().join(", ");
            let told = format!("Posts of yours were lost, and all go on without them: {own}");
            ui.colored_label(skin::RED, told);
        }
        for (id, who) in others.iter().rev().take(3) {
            let (who, name) = (board.name_of(who), board.name_of(&id.author));
            ui.weak(format!("{who} goes on without a lost post of {name}"));
        }
        for (id, name) in board.unknown.iter().rev().take(3) {
            let told = format!(
                "{name} has posted something that only a later version of Bro Tools knows: {}",
                id.file()
            );
            ui.colored_label(skin::ORANGE, told);
        }
        for (id, track) in board.refused.iter().rev().take(3) {
            let name = board.tracks.get(track).map_or("a track", |t| &t.name);
            let who = board.name_of(&id.author);
            ui.weak(format!(
                "{who} wanted to take {name}, but another one was first"
            ));
        }
        let held = egui::ScrollArea::vertical().id_salt("held posts");
        held.max_height(110.).show(ui, |ui| {
            for (post, why) in &board.held {
                ui.horizontal(|ui| {
                    let told = format!("Waiting · {}: {why}", post.file());
                    ui.colored_label(skin::ORANGE, told);
                    let skip = ui.button("Go On Without It").on_hover_text(
                        "Only for a post that is lost. It never counts again for anybody, and \
                         its author is told.",
                    );
                    if skip.clicked() {
                        let post = post.clone();
                        act = Some(Act::Order(Order::Say(What::Without { post })));
                    }
                });
            }
        });
        for wait in board.waits.iter().take(5) {
            ui.colored_label(skin::ORANGE, format!("Waiting · {wait}"));
        }
        ui.separator();
        for (name, _, text) in board.said.iter().rev().take(5).rev() {
            ui.label(format!("{name}: {text}"));
        }
        ui.horizontal(|ui| {
            let id = egui::Id::new(("collaboration message", self.shared.turn));
            self.shared.field = ui.is_enabled().then_some(id);
            let line = egui::TextEdit::singleline(&mut self.shared.text).id(id);
            let line = line.char_limit(500);
            let line = ui.add(line.hint_text("Say something").desired_width(400.));
            let enter = line.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (ui.button("Send").clicked() || enter) && !self.shared.text.trim().is_empty() {
                let text = std::mem::take(&mut self.shared.text);
                act = Some(Act::Order(Order::Say(What::Say { text })));
            }
        });
        ui.horizontal(|ui| {
            if !self.shared.leaving {
                self.shared.leaving = ui.button("Leave Shared Session…").clicked();
                return;
            }
            ui.label("Your session stays as it is, and its tracks are not shared any more.");
            if ui.button("Leave").clicked() {
                self.shared.leaving = false;
                act = Some(Act::Order(Order::Say(What::Leave)));
            }
            if ui.button("Cancel").clicked() {
                self.shared.leaving = false;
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
            let id = egui::Id::new("collaboration name");
            self.shared.field = ui.is_enabled().then_some(id);
            let name = egui::TextEdit::singleline(&mut self.shared.name).id(id);
            ui.add(name.char_limit(60));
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
/// Whether it is known what became of the post that the track here is like. Nothing goes
/// over one by itself unless it was the latest in its turn.
fn is_settled(own: &Standing, base: Option<&PostId>, alone: bool) -> bool {
    base.is_none_or(|b| own.won.contains(b) || !alone && own.lost.contains(b))
}
/// Whether another one has posted what is not here.
fn is_new(own: &Standing, base: Option<&PostId>, member: &Member) -> bool {
    let by = |id: &PostId| id.author != member.id;
    !own.unknown
        && is_settled(own, base, true)
        && own.latest.as_ref().is_some_and(by)
        && base != own.latest.as_ref()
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
                let name = if asked { "Withdraw Request" } else { "Request" };
                if ui.button(name).clicked() {
                    what = Some(match asked {
                        true => What::Withdraw { track },
                        false => What::Request { track },
                    });
                } else if ui.button("Seize").clicked() {
                    let seize = true;
                    what = Some(What::Take { track, seize });
                }
            }
        }
    });
    what.map(|what| Act::Order(Order::Say(what)))
}
