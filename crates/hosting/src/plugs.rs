//! The plug-ins of an open session: each is opened once, beside everything else,
//! and is there for every way to play it.
use super::{
    Helper, Hosting, State,
    clap::CLAP,
    print::Print,
    scan::{List, Placed},
    settings::lock,
};
use brotools_engine::{
    Session, Track,
    plugins::{Absent, Foreign, Host, Hosted, Hosts, Outside, Place, Use},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    hash::{BuildHasher, RandomState},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    thread,
    time::{Duration, Instant},
};

/// One that changes its delay more often than this within that time stays off, or
/// playback would never come to rest.
const CHANGES: usize = 3;
const WITHIN: Duration = Duration::from_secs(60);
/// How long it is told that one was late.
const TELLS: Duration = Duration::from_secs(10);

enum What {
    /// The one from before plays on meanwhile, if there is one.
    Opening(Option<Arc<Hosting>>),
    Open(Arc<Hosting>),
    /// It could not be opened, and this is why.
    Failed(String),
}
struct Entry {
    /// What the session has of it now. Whatever is opened has to agree with it.
    want: Foreign,
    rate: u32,
    what: What,
    /// Which opening this waits for.
    turn: u64,
    /// When it was opened again for another delay.
    changes: Vec<Instant>,
    /// Blocks that were missed where it plays now, and when that grew last.
    missed: u64,
    late: Option<Instant>,
}
impl Entry {
    fn is_for(&self, kept: &Foreign, rate: u32) -> bool {
        (&self.want.format, &self.want.id, self.rate) == (&kept.format, &kept.id, rate)
    }
    fn hosting(&self) -> Option<&Arc<Hosting>> {
        match &self.what {
            What::Open(hosting) => Some(hosting),
            What::Opening(old) => old.as_ref(),
            What::Failed(_) => None,
        }
    }
}
type All = BTreeMap<u64, Entry>;
struct Inner {
    helper: Helper,
    /// The ids name what a helper for tests opens.
    plain: bool,
    list: Arc<Mutex<Arc<List>>>,
    all: Mutex<All>,
    /// Where controls stood before anybody set them, also of plug-ins that were
    /// opened again or are gone for now.
    before: Mutex<BTreeMap<u64, BTreeMap<u32, f64>>>,
    turns: AtomicU64,
    /// Changes with everything that a player would have to be made anew for.
    stamp: AtomicU64,
    /// One was opened, or could not be.
    news: AtomicBool,
}
/// Copies share all of it. Each session that is opened has its own, see `fresh`.
#[derive(Clone)]
pub struct Plugs(Arc<Inner>);
/// What has happened since it was asked last.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Told {
    /// Some play from now on, or have another delay, once playback is prepared again.
    pub anew: bool,
    /// Which could not be opened, or not as the session has them. Only told along
    /// with `anew`.
    pub words: Vec<String>,
    /// Which do not play right now although they should, or were late.
    pub now: Vec<String>,
}
/// Has the delay of one, and plays nothing.
struct Quiet(usize, f64);
impl Host for Quiet {
    fn latency(&self) -> usize {
        self.0
    }
    fn tail(&self) -> f64 {
        self.1
    }
    fn start(&self, rate: u32) -> Box<dyn Outside> {
        Absent("a plug-in was not prepared to play".into()).start(rate)
    }
}
/// How many of the inserts of a track are in its frozen audio.
fn held(track: &Track) -> usize {
    track.frozen.as_ref().map_or(0, |f| f.inserts)
}
/// Every insert with such a plug-in that is not in frozen audio. Only these are
/// played, moved, asked and written to.
fn alive(tracks: &mut [Track]) -> impl Iterator<Item = (&str, &mut Foreign)> {
    tracks.iter_mut().flat_map(|t| {
        let frozen = held(t);
        let name = &*t.name;
        let own = t.inserts.iter_mut().skip(frozen);
        own.filter_map(move |i| Some((name, i.foreign.as_mut()?)))
    })
}
fn seen(tracks: &[Track]) -> impl Iterator<Item = (&str, &Foreign)> {
    tracks.iter().flat_map(|t| {
        let own = t.inserts.iter().skip(held(t));
        own.filter_map(|i| Some((&*t.name, i.foreign.as_ref()?)))
    })
}
/// Gives each insert a number of its own, those in frozen audio as well. Of several
/// with the same the one keeps it that had it before.
fn number(doc: &mut Session, old: Option<&Session>) {
    let mut owners = BTreeMap::new();
    for track in old.iter().flat_map(|o| &o.tracks) {
        for kept in track.inserts.iter().filter_map(|i| i.foreign.as_ref()) {
            owners.entry(kept.instance).or_insert(track.name.clone());
        }
    }
    let there = |t: &Track, n: u64| {
        let mut all = t.inserts.iter().filter_map(|i| i.foreign.as_ref());
        all.any(|k| k.instance == n)
    };
    // One whose track is gone is the first that there is.
    owners.retain(|n, name| doc.tracks.iter().any(|t| t.name == *name && there(t, *n)));
    let mut seen = BTreeSet::new();
    let mut taken = owners.keys().copied().collect::<BTreeSet<_>>();
    taken.insert(0);
    for track in &mut doc.tracks {
        for kept in track.inserts.iter_mut().filter_map(|i| i.foreign.as_mut()) {
            let own = owners.get(&kept.instance);
            let mine = kept.instance != 0 && own.is_none_or(|name| *name == track.name);
            if mine && seen.insert(kept.instance) {
                taken.insert(kept.instance);
                continue;
            }
            // A copy goes its own way from here.
            kept.instance = loop {
                let new = RandomState::new().hash_one(kept.instance);
                if taken.insert(new) {
                    break new;
                }
            };
            seen.insert(kept.instance);
        }
    }
}
impl Plugs {
    pub fn new(helper: Helper, list: List) -> Self {
        Self::with(helper, Arc::new(Mutex::new(Arc::new(list))), false)
    }
    /// For the plug-ins that helpers for tests have.
    pub fn for_tests(helper: Helper) -> Self {
        Self::with(helper, Arc::default(), true)
    }
    fn with(helper: Helper, list: Arc<Mutex<Arc<List>>>, plain: bool) -> Self {
        Self(Arc::new(Inner {
            helper,
            plain,
            list,
            all: Mutex::default(),
            before: Mutex::default(),
            turns: AtomicU64::new(0),
            stamp: AtomicU64::new(RandomState::new().hash_one(0)),
            news: AtomicBool::new(false),
        }))
    }
    /// For another session. Two files can have the same numbers in them, as one that
    /// was saved under another name.
    pub fn fresh(&self) -> Self {
        Self::with(self.0.helper.clone(), self.0.list.clone(), self.0.plain)
    }
    /// Another one means that players were made with other plug-ins.
    pub fn stamp(&self) -> u64 {
        self.0.stamp.load(Relaxed)
    }
    fn tell(&self) {
        self.0.stamp.fetch_add(1, Relaxed);
        self.0.news.store(true, Relaxed);
    }
    /// What the last scan has found.
    pub fn list(&self) -> Arc<List> {
        lock(&self.0.list).clone()
    }
    /// After a scan. Those that could not be opened are tried again.
    pub fn set_list(&self, list: List) {
        *lock(&self.0.list) = Arc::new(list);
        self.retry();
    }
    pub fn retry(&self) {
        let mut all = lock(&self.0.all);
        let failed = |e: &Entry| matches!(e.what, What::Failed(_));
        let any = all.values().any(failed);
        all.retain(|_, e| !failed(e));
        drop(all);
        if any {
            self.tell();
        }
    }
    /// What finds the file of a plug-in, and makes sure that it still is the one that
    /// was looked into. That reads all of it, so the window does not wait for it.
    fn finder(
        &self,
        kept: &Foreign,
    ) -> impl Fn() -> Result<String, String> + Send + Sync + 'static {
        enum How {
            Is(String),
            Not(&'static str),
            At(Placed),
        }
        let how = if self.0.plain {
            How::Is(kept.id.clone())
        } else if kept.format != CLAP {
            How::Not("is of a kind that cannot be opened here")
        } else {
            self.list()
                .place(kept)
                .map_or(How::Not("is not on this computer"), How::At)
        };
        move || match &how {
            How::Is(name) => Ok(name.clone()),
            How::Not(why) => Err((*why).into()),
            How::At(placed) => placed.name().map_err(|e| e.to_string()),
        }
    }
    /// Has a thread open what the session has, for as long as nobody wants another in
    /// its place.
    fn open(&self, all: &mut All, kept: &Foreign, rate: u32) {
        let turn = self.0.turns.fetch_add(1, Relaxed) + 1;
        let old = all.remove(&kept.instance);
        let changes = old.as_ref().map(|o| o.changes.clone());
        // One of the same kind plays on until the new one is there.
        let old = old.filter(|o| o.is_for(kept, rate));
        let hosting = old.as_ref().and_then(Entry::hosting).cloned();
        if let Some(hosting) = &hosting {
            lock(&self.0.before).insert(kept.instance, hosting.before());
        }
        let entry = Entry {
            want: kept.clone(),
            rate,
            what: What::Opening(hosting),
            turn,
            changes: changes.unwrap_or_default(),
            missed: 0,
            late: None,
        };
        all.insert(kept.instance, entry);
        let (own, instance) = (Arc::downgrade(&self.0), kept.instance);
        let helper = self.0.helper.clone();
        let find = self.finder(kept);
        let opener = thread::Builder::new().name("plug-in opener".into());
        let begun = opener.spawn(move || {
            loop {
                let Some(inner) = own.upgrade().map(Self) else {
                    return;
                };
                let want = {
                    let all = lock(&inner.0.all);
                    let entry = all.get(&instance).filter(|e| e.turn == turn);
                    let Some(entry) = entry else { return };
                    entry.want.clone()
                };
                let before = lock(&inner.0.before).get(&instance).cloned();
                // It takes a while, and the session may close.
                drop(inner);
                let made = find().and_then(|name| {
                    let before = before.unwrap_or_default();
                    let made = Hosting::open_again(helper.clone(), &name, rate, &want, before);
                    made.map_err(|e| format!("cannot be opened: {e}"))
                });
                let Some(inner) = own.upgrade().map(Self) else {
                    return;
                };
                let mut all = lock(&inner.0.all);
                // Nobody may wait for it any more. It ends here then.
                let entry = all.get_mut(&instance).filter(|e| e.turn == turn);
                let Some(entry) = entry else { return };
                if let Ok(hosting) = &made {
                    if entry.want.state != want.state {
                        // Only one that is opened anew takes another state.
                        continue;
                    }
                    hosting.follow(&entry.want.values);
                }
                entry.what = match made {
                    Ok(hosting) => What::Open(hosting),
                    Err(why) => What::Failed(why),
                };
                drop(all);
                return inner.tell();
            }
        });
        if let Err(e) = begun
            && let Some(entry) = all.get_mut(&instance)
        {
            entry.what = What::Failed(e.to_string());
            self.tell();
        }
    }
    /// The one that plays this, if it is open. Whoever wants to know more asks
    /// `trouble`.
    pub fn hosting(&self, instance: u64) -> Option<Arc<Hosting>> {
        lock(&self.0.all).get(&instance)?.hosting().cloned()
    }
    /// The same, if it is the plug-in that the session means.
    fn own(&self, kept: &Foreign, rate: u32) -> Option<Arc<Hosting>> {
        let all = lock(&self.0.all);
        let entry = all.get(&kept.instance).filter(|e| e.is_for(kept, rate));
        entry?.hosting().cloned()
    }
    /// Why it does not play now, or what the user should know of it.
    pub fn trouble(&self, instance: u64) -> Option<String> {
        let all = lock(&self.0.all);
        match &all.get(&instance)?.what {
            What::Open(hosting) => {
                let states = hosting.statuses();
                let bad = states.iter().find(|s| s.state() != State::Running);
                let worst = bad.or_else(|| states.iter().max_by_key(|s| s.missed()));
                let told = worst.and_then(|s| s.told());
                told.or_else(|| hosting.left_out())
            }
            What::Opening(_) => Some("The plug-in is being opened".into()),
            What::Failed(why) => Some(format!("The plug-in {why}")),
        }
    }
    /// Notes what the session has, for one that is still being opened.
    fn want(&self, kept: &Foreign, rate: u32) {
        let mut all = lock(&self.0.all);
        if let Some(entry) = all.get_mut(&kept.instance)
            && entry.is_for(kept, rate)
        {
            entry.want = kept.clone();
        }
    }
    /// Makes a session and the plug-ins agree, before the session is taken up in place
    /// of the `old` one. Each insert gets a number of its own. The controls follow the
    /// session, and the session has the last state, since no step to undo leads back
    /// from that.
    pub fn settle(&self, doc: &mut Session, old: Option<&Session>) {
        let rate = doc.sample_rate;
        // A copy begins with what the original has by now.
        for (_, kept) in alive(&mut doc.tracks) {
            if let Some(hosting) = self.own(kept, rate) {
                hosting.note(kept);
                for (id, value) in hosting.absent(&kept.values) {
                    kept.values.found(id, value);
                }
            }
        }
        number(doc, old);
        self.follow(doc);
    }
    /// Sets the controls as the session has them.
    pub fn follow(&self, doc: &Session) {
        for (_, kept) in seen(&doc.tracks) {
            if let Some(hosting) = self.own(kept, doc.sample_rate) {
                hosting.follow(&kept.values);
            }
            self.want(kept, doc.sample_rate);
        }
    }
    /// Where a control of this stands now.
    pub fn value(&self, kept: &Foreign, id: u32) -> Option<f64> {
        let set = kept.values.get(id);
        set.or_else(|| {
            let hosting = self.hosting(kept.instance)?;
            let knobs = hosting.knobs();
            let knob = knobs.iter().find(|k| k.id == id)?;
            Some(hosting.value(knob))
        })
    }
    /// Writes what the plug-ins have said of their states into the session, and which
    /// controls they have moved. Returns whether that changed it.
    pub fn note(&self, doc: &mut Session) -> bool {
        let rate = doc.sample_rate;
        let mut any = false;
        for (_, kept) in alive(&mut doc.tracks) {
            if let Some(hosting) = self.own(kept, rate) {
                any |= hosting.note(kept);
            }
        }
        any
    }
    /// Whether any plug-in of this session may have another state than it has said, or
    /// could not say it.
    pub fn may_say_more(&self, doc: &Session) -> bool {
        seen(&doc.tracks).any(|(_, kept)| {
            let own = self.own(kept, doc.sample_rate);
            own.is_some_and(|h| h.may_say_more())
        })
    }
    /// Asks all that play, or have just ended, for their states, and writes these into
    /// the session. Takes this long at most, so it is not for the thread of the window.
    /// Returns those that did not say it. Of them the session has the last that is
    /// known.
    pub fn fetch(&self, doc: &mut Session, wait: Duration) -> Vec<String> {
        let until = Instant::now() + wait;
        let rate = doc.sample_rate;
        let mut asked = vec![];
        let mut silent = vec![];
        for (track, kept) in seen(&doc.tracks) {
            if let Some(hosting) = self.own(kept, rate) {
                let label = format!("{} on {track}", kept.name);
                match hosting.ask() {
                    Ok(ask) => asked.push((hosting, ask, label)),
                    Err(_) => silent.push(label),
                }
            }
        }
        for (hosting, ask, label) in asked {
            if hosting.wait(ask, until).is_err() {
                silent.push(label);
            }
        }
        self.note(doc);
        silent
    }
    /// To be asked again and again. Opens anew what has another delay by now, lets go
    /// of what the session has no more, and tells of the rest.
    pub fn poll(&self, doc: &mut Session) -> Told {
        let mut told = Told {
            anew: self.0.news.swap(false, Relaxed),
            ..Told::default()
        };
        let rate = doc.sample_rate;
        let now = Instant::now();
        let mut all = lock(&self.0.all);
        for (track, kept) in alive(&mut doc.tracks) {
            let Some(entry) = all.get_mut(&kept.instance) else {
                continue;
            };
            let label = format!("{} on {track}", kept.name);
            match &entry.what {
                What::Failed(why) if told.anew => told.words.push(format!("{label} {why}")),
                What::Open(hosting) if hosting.is_outdated() => {
                    hosting.note(kept);
                    entry.changes.retain(|t| t.elapsed() < WITHIN);
                    entry.changes.push(now);
                    if entry.changes.len() > CHANGES {
                        let why = "changes its delay again and again, so it stays off";
                        entry.what = What::Failed(why.into());
                        entry.changes.clear();
                        self.tell();
                    } else {
                        self.open(&mut all, kept, rate);
                    }
                }
                What::Open(hosting) => {
                    hosting.tend();
                    if let Some(why) = hosting.left_out().filter(|_| told.anew) {
                        told.words.push(format!("{label}: {why}"));
                    }
                    let states = hosting.statuses();
                    let bad = states.iter().find(|s| s.state() != State::Running);
                    let missed = states.iter().map(|s| s.missed()).sum();
                    if missed > entry.missed {
                        entry.late = Some(now);
                    }
                    entry.missed = missed;
                    let late = entry.late.is_some_and(|t| t.elapsed() < TELLS);
                    let late = states.iter().filter(|_| late).max_by_key(|s| s.missed());
                    if let Some(why) = bad.or(late).and_then(|s| s.told()) {
                        told.now.push(format!("{label}: {why}"));
                    }
                }
                _ => {}
            }
        }
        let inserts = doc.tracks.iter().flat_map(|t| &t.inserts);
        let here = inserts.filter_map(|i| Some(i.foreign.as_ref()?.instance));
        let here = here.collect::<BTreeSet<_>>();
        let gone = all.keys().filter(|k| !here.contains(k)).copied();
        for key in gone.collect::<Vec<_>>() {
            if let Some(hosting) = all.remove(&key).as_ref().and_then(Entry::hosting) {
                lock(&self.0.before).insert(key, hosting.before());
            }
        }
        told
    }
}
impl Hosts for Plugs {
    fn host(&self, kept: &Foreign, place: &Place) -> Hosted {
        let Place {
            track, rate, how, ..
        } = *place;
        if how == Use::Print {
            let helper = self.0.helper.clone();
            return Print::hosted(helper, self.finder(kept), kept, place);
        }
        let label = |why: &str| Absent::hosted(format!("{} on {track} {why}", kept.name));
        if kept.instance == 0 {
            return label("has no number yet");
        }
        let mut all = lock(&self.0.all);
        if all
            .get(&kept.instance)
            .is_none_or(|e| !e.is_for(kept, rate))
        {
            self.open(&mut all, kept, rate);
        }
        let Some(entry) = all.get(&kept.instance) else {
            return label("cannot be opened");
        };
        match (entry.hosting(), &entry.what) {
            (Some(hosting), _) if how == Use::Play => Hosted(hosting.clone()),
            (Some(hosting), _) => Hosted(Arc::new(Quiet(hosting.latency(), hosting.tail()))),
            (_, What::Failed(why)) => label(why),
            _ => label("is still being opened"),
        }
    }
}
