//! The plug-ins of an open session: each is opened once, beside everything else,
//! and is there for every way to play it.
use super::{Helper, Hosting, State, clap::CLAP, print::Print, scan::List};
use brotools_engine::{
    Session, Track,
    plugins::{Absent, Foreign, Host, Hosted, Hosts, Outside, Use},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    hash::{BuildHasher, RandomState},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    thread,
    time::{Duration, Instant},
};

enum What {
    Opening,
    Open(Arc<Hosting>),
    /// It could not be opened, and this is why.
    Failed(String),
}
struct Entry {
    rate: u32,
    what: What,
    /// Which opening this waits for.
    turn: u64,
}
struct Inner {
    helper: Helper,
    /// The ids name what a helper for tests opens.
    plain: bool,
    list: Mutex<Arc<List>>,
    all: Mutex<BTreeMap<u64, Entry>>,
    turns: AtomicU64,
    /// One was opened, or could not be.
    news: AtomicBool,
}
/// Copies share all of it.
#[derive(Clone)]
pub struct Plugs(Arc<Inner>);
/// What has happened since it was asked last.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Told {
    /// Some play from now on, or have another delay, once playback is prepared again.
    pub anew: bool,
    /// Which could not be opened, and why. Only told along with `anew`.
    pub words: Vec<String>,
    /// Which do not play right now although they should.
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
/// Every insert with such a plug-in that is not in frozen audio.
fn kept(tracks: &mut [Track]) -> impl Iterator<Item = (&str, &mut Foreign)> {
    tracks.iter_mut().flat_map(|t| {
        let frozen = t.frozen.as_ref().map_or(0, |f| f.inserts);
        let name = &*t.name;
        let own = t.inserts.iter_mut().skip(frozen);
        own.filter_map(move |i| Some((name, i.foreign.as_mut()?)))
    })
}
impl Plugs {
    pub fn new(helper: Helper, list: List) -> Self {
        Self::with(helper, list, false)
    }
    /// For the plug-ins that helpers for tests have.
    pub fn for_tests(helper: Helper) -> Self {
        Self::with(helper, List::default(), true)
    }
    fn with(helper: Helper, list: List, plain: bool) -> Self {
        Self(Arc::new(Inner {
            helper,
            plain,
            list: Mutex::new(Arc::new(list)),
            all: Mutex::default(),
            turns: AtomicU64::new(0),
            news: AtomicBool::new(false),
        }))
    }
    fn all(&self) -> MutexGuard<'_, BTreeMap<u64, Entry>> {
        self.0.all.lock().unwrap_or_else(PoisonError::into_inner)
    }
    /// What the last scan has found.
    pub fn list(&self) -> Arc<List> {
        let list = self.0.list.lock();
        list.unwrap_or_else(PoisonError::into_inner).clone()
    }
    /// After a scan. Those that could not be opened are tried again.
    pub fn set_list(&self, list: List) {
        *self.0.list.lock().unwrap_or_else(PoisonError::into_inner) = Arc::new(list);
        self.retry();
    }
    pub fn retry(&self) {
        let mut all = self.all();
        let before = all.len();
        all.retain(|_, e| !matches!(e.what, What::Failed(_)));
        if all.len() != before {
            self.0.news.store(true, Relaxed);
        }
    }
    fn name(&self, kept: &Foreign) -> Result<String, String> {
        if self.0.plain {
            return Ok(kept.id.clone());
        }
        if kept.format != CLAP {
            return Err("is of a kind that cannot be opened here".into());
        }
        let place = self.list().place(kept);
        place.ok_or_else(|| "is not on this computer".into())
    }
    /// Has a thread open it, for as long as nobody wants another in its place.
    fn open(&self, all: &mut BTreeMap<u64, Entry>, kept: &Foreign, rate: u32) {
        let turn = self.0.turns.fetch_add(1, Relaxed) + 1;
        let name = self.name(kept);
        let what = match &name {
            Ok(_) => What::Opening,
            Err(why) => What::Failed(why.clone()),
        };
        let instance = kept.instance;
        leave(all.insert(instance, Entry { rate, what, turn }));
        let Ok(name) = name else {
            self.0.news.store(true, Relaxed);
            return;
        };
        let (own, kept) = (Arc::downgrade(&self.0), kept.clone());
        let helper = self.0.helper.clone();
        let opener = thread::Builder::new().name("plug-in opener".into());
        let begun = opener.spawn(move || {
            let made = Hosting::open_kept(helper, &name, rate, &kept);
            let Some(own) = own.upgrade() else { return };
            let own = Plugs(own);
            let mut all = own.all();
            let entry = all.get_mut(&kept.instance);
            // Nobody may wait for it any more. It ends here then.
            if let Some(entry) = entry.filter(|e| e.turn == turn) {
                entry.what = match made {
                    Ok(hosting) => What::Open(hosting),
                    Err(e) => What::Failed(format!("cannot be opened: {e}")),
                };
                own.0.news.store(true, Relaxed);
            }
        });
        if let Err(e) = begun
            && let Some(entry) = all.get_mut(&instance)
        {
            entry.what = What::Failed(e.to_string());
        }
    }
    /// The one that plays this, if it is open. Whoever wants to know more asks
    /// `trouble`.
    pub fn hosting(&self, instance: u64) -> Option<Arc<Hosting>> {
        match &self.all().get(&instance)?.what {
            What::Open(hosting) => Some(hosting.clone()),
            _ => None,
        }
    }
    /// Why it does not play now.
    pub fn trouble(&self, instance: u64) -> Option<String> {
        match &self.all().get(&instance)?.what {
            What::Open(hosting) => hosting.statuses().last()?.told(),
            What::Opening => Some("The plug-in is being opened".into()),
            What::Failed(why) => Some(format!("The plug-in {why}")),
        }
    }
    /// Makes a session and the plug-ins agree, before the session is taken up. Each
    /// insert gets a number of its own. The controls follow the session, and the
    /// session has the last state, since no step to undo leads back from that.
    pub fn settle(&self, doc: &mut Session) {
        let mut seen = BTreeSet::new();
        for (_, kept) in kept(&mut doc.tracks) {
            let open = self.hosting(kept.instance);
            if let Some(hosting) = &open {
                note(hosting, kept);
            }
            if kept.instance == 0 || !seen.insert(kept.instance) {
                // A copy goes its own way from here.
                kept.instance = loop {
                    let new = RandomState::new().hash_one(kept.instance);
                    if new != 0 && seen.insert(new) {
                        break new;
                    }
                };
            } else if let Some(hosting) = open {
                for knob in hosting.knobs().iter().filter(|k| !k.kind.shows) {
                    if hosting.value(knob) != knob.now {
                        kept.values.entry(knob.id).or_insert(knob.now);
                    }
                }
                hosting.follow(&kept.values);
            }
        }
    }
    /// Sets the controls as the session has them.
    pub fn follow(&self, doc: &Session) {
        let all = doc.tracks.iter().flat_map(|t| &t.inserts);
        for kept in all.filter_map(|i| i.foreign.as_ref()) {
            if let Some(hosting) = self.hosting(kept.instance) {
                hosting.follow(&kept.values);
            }
        }
    }
    /// Writes what the plug-ins have said of their states into the session. Returns
    /// whether that changed it.
    pub fn note(&self, doc: &mut Session) -> bool {
        let mut any = false;
        for (_, kept) in kept(&mut doc.tracks) {
            if let Some(hosting) = self.hosting(kept.instance) {
                any |= note(&hosting, kept);
            }
        }
        any
    }
    /// Whether any plug-in of this session plays, so that its state may be another
    /// than it has said.
    pub fn plays(&self, doc: &Session) -> bool {
        let mut all = doc.tracks.iter().flat_map(|t| &t.inserts);
        all.any(|i| {
            let kept = i.foreign.as_ref();
            let open = kept.and_then(|k| self.hosting(k.instance));
            open.is_some_and(|h| !h.statuses().is_empty())
        })
    }
    /// Asks all that play for their states, and writes these into the session. Takes
    /// this long at most, so it is not for the thread of the window. Returns those
    /// that did not say it. Of them the session has the last that is known.
    pub fn fetch(&self, doc: &mut Session, wait: Duration) -> Vec<String> {
        let until = Instant::now() + wait;
        let mut asked = vec![];
        let mut silent = vec![];
        for (track, kept) in kept(&mut doc.tracks) {
            if let Some(hosting) = self.hosting(kept.instance) {
                let label = format!("{} on {track}", kept.name);
                match hosting.ask() {
                    Ok(Some(number)) => asked.push((hosting, number, label)),
                    Ok(None) => {}
                    Err(_) => silent.push(label),
                }
            }
        }
        for (hosting, number, label) in asked {
            let left = until.saturating_duration_since(Instant::now());
            if hosting.wait(number, left).is_err() {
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
        let mut here = BTreeSet::new();
        let mut all = self.all();
        for (track, kept) in kept(&mut doc.tracks) {
            here.insert(kept.instance);
            let Some(entry) = all.get(&kept.instance) else {
                continue;
            };
            let label = || format!("{} on {track}", kept.name);
            match &entry.what {
                What::Failed(why) if told.anew => {
                    told.words.push(format!("{} {why}", label()));
                }
                What::Open(hosting) => {
                    let states = hosting.statuses();
                    if states.iter().any(|s| s.state() == State::Changed) {
                        note(hosting, kept);
                        self.open(&mut all, kept, rate);
                    } else if let Some(last) = states.last()
                        && last.state() != State::Running
                        && let Some(why) = last.told()
                    {
                        told.now.push(format!("{}: {why}", label()));
                    }
                }
                _ => {}
            }
        }
        let frozen = doc.tracks.iter().flat_map(|t| &t.inserts);
        here.extend(frozen.filter_map(|i| Some(i.foreign.as_ref()?.instance)));
        let gone = all.keys().filter(|k| !here.contains(k)).copied();
        for key in gone.collect::<Vec<_>>() {
            leave(all.remove(&key));
        }
        told
    }
}
fn note(hosting: &Hosting, kept: &mut Foreign) -> bool {
    let Some(state) = hosting.state() else {
        return false;
    };
    let same =
        |old: &brotools_engine::plugins::State| Arc::ptr_eq(&old.0, &state.0) || *old == state;
    let new = !kept.state.as_ref().is_some_and(same);
    if new {
        kept.state = Some(state);
    }
    new
}
/// The end of a helper is waited for, so a thread does that.
fn leave(old: Option<Entry>) {
    if let Some(Entry {
        what: What::Open(hosting),
        ..
    }) = old
    {
        let _ = thread::Builder::new()
            .name("plug-in end".into())
            .spawn(move || drop(hosting));
    }
}
impl Hosts for Plugs {
    fn host(&self, kept: &Foreign, track: &str, rate: u32, how: Use) -> Hosted {
        let label = |why: &str| Absent::hosted(format!("{} on {track} {why}", kept.name));
        if how == Use::Print {
            let helper = self.0.helper.clone();
            return Print::hosted(helper, self.name(kept), kept, track, rate);
        }
        if kept.instance == 0 {
            return label("has no number yet");
        }
        let mut all = self.all();
        if all.get(&kept.instance).is_none_or(|e| e.rate != rate) {
            self.open(&mut all, kept, rate);
        }
        match all.get(&kept.instance).map(|e| &e.what) {
            Some(What::Open(hosting)) if how == Use::Play => Hosted(hosting.clone()),
            Some(What::Open(hosting)) => Hosted(Arc::new(Quiet(hosting.latency(), hosting.tail()))),
            Some(What::Failed(why)) => label(why),
            _ => label("is still being opened"),
        }
    }
}
