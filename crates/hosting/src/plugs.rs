//! The plug-ins of an open session: each is opened once, beside everything else,
//! and is there for every way to play it.
use super::{
    Helper, Hosting, State as Stands,
    clap::FORMATS,
    keep::{Older, Ready, start},
    presets::{self, Preset},
    print::Print,
    scan::{List, Placed},
    settings::{Base, Request, lock},
    wire::{Saved, accepted},
};
use brotools_engine::{
    Session, Track,
    plugins::{Absent, Foreign, Host, Hosted, Hosts, Outside, Place, State, Use},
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
/// How long it is told that something went wrong and is over.
const TELLS: Duration = Duration::from_secs(20);
/// How often one is opened again for its key input because it has changed meanwhile.
const LOOKS: u32 = 2;

enum What {
    /// The one from before plays on meanwhile, if there is one.
    Opening(Option<Arc<Hosting>>),
    Open(Arc<Hosting>),
    /// The same, which plays on with the settings from before until it gets these.
    Laying(Arc<Hosting>),
    /// It could not be opened, and this is why.
    Failed(String),
}
struct Entry {
    /// What the session has of it now. Whatever is opened has to agree with it.
    want: Foreign,
    rate: u32,
    /// Its key input has a source, for which it is opened in another way.
    keyed: bool,
    /// Why it is still open as before, as it did not say its state. If the user tries once
    /// more it goes on without that.
    unsaid: Option<String>,
    what: What,
    /// Which opening this waits for.
    turn: u64,
    /// When it was opened again for another delay.
    changes: Vec<Instant>,
    /// `Plugs::stamp` when it was opened. A player with an older one is without it.
    since: u64,
    /// `Hosting::faults` when somebody looked last.
    faults: (u64, u64),
    /// What went wrong since then, and is still told for a while.
    notes: Vec<(String, Instant)>,
}
impl Entry {
    fn is_for(&self, kept: &Foreign, rate: u32) -> bool {
        (&self.want.format, &self.want.id, self.rate) == (&kept.format, &kept.id, rate)
    }
    /// Whether it has to be opened again, as its key input has got a source or lost it.
    fn is_rekeyed(&mut self, keyed: bool) -> bool {
        if let What::Open(hosting) = &self.what
            && hosting.fits(keyed)
        {
            self.keyed = keyed;
        }
        self.keyed != keyed
    }
    fn hosting(&self) -> Option<&Arc<Hosting>> {
        match &self.what {
            What::Open(hosting) => Some(hosting),
            What::Opening(old) => old.as_ref(),
            What::Laying(_) | What::Failed(_) => None,
        }
    }
    /// The same, also if it has other settings until now.
    fn shown(&self) -> Option<&Arc<Hosting>> {
        match &self.what {
            What::Laying(hosting) => Some(hosting),
            _ => self.hosting(),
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
    /// Goes up with everything that a player would have to be made anew for. The upper
    /// half tells sessions apart.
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
    /// Which are not heard right now although they should be, and what went wrong a
    /// short time ago, by insert.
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
/// See `Plugs::finder`.
pub(crate) type Finder =
    Box<dyn Fn(&dyn Fn() -> super::Result<()>) -> Result<String, String> + Send + Sync>;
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
    keyed(tracks).map(|(track, kept, _)| (track, kept))
}
/// The same, and whether their key inputs have a source.
fn keyed(tracks: &[Track]) -> impl Iterator<Item = (&str, &Foreign, bool)> {
    tracks.iter().flat_map(|t| {
        let own = t.inserts.iter().skip(held(t));
        own.filter_map(|i| Some((&*t.name, i.foreign.as_ref()?, i.key.is_some())))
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
            stamp: AtomicU64::new((RandomState::new().hash_one(0) | 1) << 32),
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
    fn tell(&self) -> u64 {
        self.0.news.store(true, Relaxed);
        self.0.stamp.fetch_add(1, Relaxed) + 1
    }
    /// What the last scan has found.
    pub fn list(&self) -> Arc<List> {
        lock(&self.0.list).clone()
    }
    /// After a scan. Those that could not be opened are opened now, if they can be, also
    /// where nobody prepares a player.
    pub fn set_list(&self, list: List) {
        *lock(&self.0.list) = Arc::new(list);
        self.retry();
    }
    pub fn retry(&self) {
        let mut all = lock(&self.0.all);
        let failed = all.values().filter(|e| matches!(e.what, What::Failed(_)));
        let failed = failed
            .map(|e| (e.want.clone(), e.rate, e.keyed))
            .collect::<Vec<_>>();
        for (kept, rate, keyed) in failed {
            self.open(&mut all, &kept, (rate, keyed));
        }
    }
    /// What finds the file of a plug-in, and makes sure that it still is the one that
    /// was looked into. That reads all of it, so the window does not wait for it. It can be
    /// told to stop.
    fn finder(&self, list: &List, kept: &Foreign) -> Finder {
        enum How {
            Is(String),
            Not(&'static str),
            At(Placed),
        }
        let how = if self.0.plain {
            How::Is(kept.id.clone())
        } else if !FORMATS.contains(&&*kept.format) {
            How::Not("is of a kind that cannot be opened here")
        } else {
            list.place(kept)
                .map_or(How::Not("is not on this computer"), How::At)
        };
        Box::new(move |stop| match &how {
            How::Is(name) => Ok(name.clone()),
            How::Not(why) => Err((*why).into()),
            How::At(placed) => placed.name(stop).map_err(|e| e.to_string()),
        })
    }
    /// Has a thread open what the session has, for as long as nobody wants another in
    /// its place.
    fn open(&self, all: &mut All, kept: &Foreign, (rate, keyed): (u32, bool)) {
        let turn = self.0.turns.fetch_add(1, Relaxed) + 1;
        let old = all.remove(&kept.instance);
        let changes = old.as_ref().map(|o| o.changes.clone());
        let unsaid = old.as_ref().and_then(|o| o.unsaid.clone());
        let insists = unsaid.is_some();
        // One of the same kind plays on until the new one is there.
        let old = old.filter(|o| o.is_for(kept, rate));
        let hosting = old.as_ref().and_then(Entry::hosting).cloned();
        if let Some(hosting) = &hosting {
            lock(&self.0.before).insert(kept.instance, hosting.before());
        }
        let entry = Entry {
            want: kept.clone(),
            rate,
            keyed,
            unsaid,
            what: What::Opening(hosting),
            turn,
            changes: changes.unwrap_or_default(),
            since: 0,
            faults: (0, 0),
            notes: vec![],
        };
        all.insert(kept.instance, entry);
        let (own, instance) = (Arc::downgrade(&self.0), kept.instance);
        // Only for its key input. What it has not said yet goes along.
        let mut looks = 0;
        let helper = self.0.helper.clone();
        let mut list = self.list();
        let mut find = self.finder(&list, kept);
        let opener = thread::Builder::new().name("plug-in opener".into());
        let begun = opener.spawn(move || {
            loop {
                let Some(inner) = own.upgrade().map(Self) else {
                    return;
                };
                let (known, old) = {
                    let all = lock(&inner.0.all);
                    let entry = all.get(&instance).filter(|e| e.turn == turn);
                    let Some(entry) = entry else { return };
                    let old = entry.hosting().filter(|h| !h.fits(keyed)).cloned();
                    (entry.want.clone(), old)
                };
                let mut want = known.clone();
                if let Some(old) = &old
                    && let Err(why) = old.latest(&mut want)
                {
                    if !insists {
                        return inner.keep_old(instance, turn, old, &why);
                    }
                    old.note(&mut want);
                }
                let before = match &old {
                    Some(old) => Some(old.before()),
                    None => lock(&inner.0.before).get(&instance).cloned(),
                };
                // It takes a while, and the session may close.
                drop(inner);
                let made = find(&|| Ok(())).and_then(|name| {
                    let before = before.unwrap_or_default();
                    let made =
                        Hosting::open_again(helper.clone(), &name, rate, (&want, keyed), before);
                    made.map_err(|e| format!("cannot be opened: {e}"))
                });
                // It may have been changed once more meanwhile.
                let mut last = want.clone();
                looks += 1;
                let old_now = old.as_ref().filter(|_| made.is_ok() && looks < LOOKS);
                let said = old_now.map(|old| (old, old.latest(&mut last)));
                let Some(inner) = own.upgrade().map(Self) else {
                    return;
                };
                match said {
                    Some((old, Err(why))) if !insists => {
                        return inner.keep_old(instance, turn, old, &why);
                    }
                    Some((_, Ok(()))) if last.state != want.state => continue,
                    _ => {}
                }
                let mut all = lock(&inner.0.all);
                // Nobody may wait for it any more. It ends here then.
                let entry = all.get_mut(&instance).filter(|e| e.turn == turn);
                let Some(entry) = entry else { return };
                let found = inner.list();
                if made.is_err() && !Arc::ptr_eq(&list, &found) {
                    // A scan has ended meanwhile, and may know of it.
                    (find, list) = (inner.finder(&found, &want), found);
                    continue;
                }
                if let Ok(hosting) = &made {
                    // Only one that is opened anew takes another state, or lets go of a
                    // control that it was opened with.
                    let same = [&known, &want].map(|w| w.state == entry.want.state);
                    let mut values = entry.want.clone();
                    if let Some(old) = &old {
                        old.note(&mut values);
                    }
                    // One that says another state each time is not waited for.
                    let other = same == [false; 2] && !(old.is_some() && looks >= LOOKS);
                    if other || !hosting.follow(&values.values) {
                        continue;
                    }
                    if let Some(left) = hosting.left_out() {
                        entry.notes.push((left, Instant::now()));
                    }
                }
                entry.unsaid = None;
                entry.what = match made {
                    Ok(hosting) => What::Open(hosting),
                    Err(why) => What::Failed(why),
                };
                // Under the lock, so that nobody sees the one without the other.
                entry.since = inner.tell();
                return;
            }
        });
        if let Err(e) = begun
            && let Some(entry) = all.get_mut(&instance)
        {
            entry.what = What::Failed(e.to_string());
            entry.since = self.tell();
        }
    }
    /// It cannot say what it has by now, so nobody takes its place.
    fn keep_old(&self, instance: u64, turn: u64, old: &Arc<Hosting>, why: &str) {
        let mut all = lock(&self.0.all);
        let Some(entry) = all.get_mut(&instance).filter(|e| e.turn == turn) else {
            return;
        };
        let why = format!(
            "The key input is not used, as {why}. Take it away and choose it again to go on \
             with the last known settings"
        );
        entry.unsaid = Some(why.clone());
        entry.notes.push((why, Instant::now()));
        entry.what = What::Open(old.clone());
        entry.since = self.tell();
    }
    /// Whether the one that is there is open for a key input, or without, as it has to be.
    pub fn fits(&self, instance: u64, keyed: bool) -> bool {
        self.hosting(instance).is_some_and(|h| h.fits(keyed))
    }
    /// The one that plays this, if it is open. Whoever wants to know more asks
    /// `trouble`.
    pub fn hosting(&self, instance: u64) -> Option<Arc<Hosting>> {
        lock(&self.0.all).get(&instance)?.shown().cloned()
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
        let entry = all.get(&instance)?;
        match &entry.what {
            What::Open(hosting) if entry.unsaid.is_some() && !hosting.fits(entry.keyed) => {
                entry.unsaid.clone()
            }
            What::Open(hosting) | What::Laying(hosting) => {
                let states = hosting.statuses();
                let bad = states.iter().find(|s| s.state() != Stands::Running);
                let worst = bad.or_else(|| states.iter().max_by_key(|s| s.missed()));
                let told = worst.and_then(|s| s.told());
                told.or_else(|| hosting.left_out())
            }
            What::Opening(_) => Some("The plug-in is being opened".into()),
            What::Failed(why) => Some(format!("The plug-in {why}")),
        }
    }
    /// Whether it is on its way, and nothing of it is there until then.
    pub fn is_opening(&self, instance: u64) -> bool {
        let all = lock(&self.0.all);
        let what = all.get(&instance).map(|e| &e.what);
        matches!(what, None | Some(What::Opening(None)))
    }
    /// Whether anybody has asked for it. Nobody does for an inactive track.
    pub fn is_asked_for(&self, instance: u64) -> bool {
        lock(&self.0.all).contains_key(&instance)
    }
    /// Whether it is there with the settings that it has to have, and not only the one from
    /// before.
    pub fn is_open(&self, instance: u64) -> bool {
        let all = lock(&self.0.all);
        let what = all.get(&instance).map(|e| &e.what);
        matches!(what, Some(What::Open(_)))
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
    /// What this brings along to choose from, by this list. Opens it for that, so it takes
    /// a while.
    pub fn presets(&self, list: &List, kept: &Foreign) -> Result<Vec<Preset>, String> {
        let name = self.finder(list, kept)(&|| Ok(()))?;
        presets::of(&self.0.helper, &name).map_err(|e| e.to_string())
    }
    /// Its state with all that was set since it said that, for a file that only has a state.
    /// Opens it for that, with a key input or without, so it takes a while.
    pub fn whole(&self, kept: &Foreign, rate: u32, keyed: bool) -> Result<State, String> {
        let name = self.finder(&self.list(), kept)(&|| Ok(()))?;
        let base = Base {
            state: kept.state.as_ref().map(|s| s.0.clone()),
            values: kept.values.all().to_vec(),
            keyed,
            ..Base::default()
        };
        let ready = start(&self.0.helper, &name, rate, base, (true, false), &|| Ok(()));
        let mut ready = ready.map_err(|e| e.to_string())?;
        let values = kept.values.all();
        if accepted(&ready.knobs, values).len() != values.len() {
            return Err("the plug-in does not take all of these settings".into());
        }
        match ready.saved.take() {
            Some(Saved::State(state)) => Ok(State(state)),
            Some(Saved::Failed(why)) => Err(why),
            _ => Err("the plug-in has no state for a file".into()),
        }
    }
    /// Sets the controls as the session has them. If that takes more than edits, the
    /// plug-in is opened again with what the session has.
    pub fn follow(&self, doc: &Session) {
        let rate = doc.sample_rate;
        for (_, kept, keyed) in keyed(&doc.tracks) {
            let own = self.own(kept, rate);
            let lost = own.is_some_and(|h| !h.follow(&kept.values));
            let mut all = lock(&self.0.all);
            if lost
                || all
                    .get_mut(&kept.instance)
                    .is_some_and(|e| e.is_rekeyed(keyed))
            {
                self.open(&mut all, kept, (rate, keyed));
            }
            drop(all);
            self.want(kept, rate);
        }
    }
    /// The inserts that differ between these two in nothing but the settings of a plug-in
    /// that is open, if all else sounds the same. Those can be laid.
    pub fn lays(&self, old: &Session, new: &Session) -> Option<Vec<[usize; 2]>> {
        let inserts = |t: &Track| t.inserts.len();
        let same = |(a, b): (&Track, &Track)| inserts(a) == inserts(b);
        let pairs = || old.tracks.iter().zip(&new.tracks);
        if old.tracks.len() != new.tracks.len() || !pairs().all(same) {
            return None;
        }
        let numbers = old.tracks.iter().flat_map(|t| &t.inserts);
        let numbers = numbers.filter_map(|i| Some(i.foreign.as_ref()?.instance));
        let numbers = numbers.collect::<BTreeSet<_>>();
        let mut places = vec![];
        for (i, (a, b)) in pairs().enumerate() {
            for (n, (a, b)) in a.inserts.iter().zip(&b.inserts).enumerate() {
                let both = a.foreign.as_ref().zip(b.foreign.as_ref());
                if let Some((_, b)) = both.filter(|(a, b)| a.instance != b.instance) {
                    // One that was there already has moved.
                    if numbers.contains(&b.instance) {
                        return None;
                    }
                    places.push([i, n]);
                }
            }
        }
        if places.is_empty() {
            return None;
        }
        let all = lock(&self.0.all);
        for [i, n] in &places {
            let (track, insert) = (&new.tracks[*i], &new.tracks[*i].inserts[*n]);
            let before = old.tracks[*i].inserts[*n].foreign.as_ref()?;
            let entry = all.get(&before.instance)?;
            let (What::Open(hosting) | What::Laying(hosting)) = &entry.what else {
                return None;
            };
            let fits = entry.is_for(insert.foreign.as_ref()?, new.sample_rate)
                && hosting.fits(insert.key.is_some());
            if *n < held(track) || !fits || !hosting.is_well() {
                return None;
            }
        }
        drop(all);
        let mut like = new.clone();
        for (a, b) in old.tracks.iter().zip(&mut like.tracks) {
            for (a, b) in a.inserts.iter().zip(&mut b.inserts) {
                if let (Some(a), Some(b)) = (&a.foreign, &mut b.foreign) {
                    b.state.clone_from(&a.state);
                    if a.instance != b.instance {
                        b.instance = a.instance;
                        b.values.clone_from(&a.values);
                    }
                }
            }
        }
        (like == *old || old.recolored(&like)).then_some(places)
    }
    /// Has the plug-ins at these places play on with the settings that they have in the new
    /// session. See `lays`. `rests` has the controls of each that automation has elsewhere at
    /// rest with them.
    pub fn lay(&self, old: &Session, new: &Session, places: &[[usize; 2]], rests: &[Vec<u32>]) {
        let mut all = lock(&self.0.all);
        for ([i, n], rests) in places.iter().zip(rests) {
            let before = old.tracks[*i].inserts[*n].foreign.as_ref();
            let Some(own) = new.tracks[*i].inserts[*n].foreign.as_ref() else {
                continue;
            };
            let entry = before.and_then(|b| all.remove(&b.instance));
            let Some(mut entry) = entry else { continue };
            let Some(hosting) = entry.shown().cloned() else {
                continue;
            };
            let turn = self.0.turns.fetch_add(1, Relaxed) + 1;
            entry.turn = turn;
            entry.want = own.clone();
            // Whatever is on its way for an earlier choice ends here.
            let wish = hosting.withdraw();
            hosting.keep_from(rests);
            let (rate, keyed) = (entry.rate, entry.keyed);
            entry.what = What::Laying(hosting.clone());
            all.insert(own.instance, entry);
            let (inner, instance) = (Arc::downgrade(&self.0), own.instance);
            let (helper, find) = (self.0.helper.clone(), self.finder(&self.list(), own));
            let want = own.clone();
            let begun = thread::Builder::new().name("plug-in settings".into());
            let begun = begun.spawn(move || {
                let made = find(&|| Ok(())).and_then(|name| {
                    let next = Self::next(&helper, &name, rate, &want, keyed)?;
                    match hosting.refuses(&next.0) {
                        Some(why) => Err(why.into()),
                        None => Ok(next),
                    }
                });
                let Some(own) = inner.upgrade().map(Self) else {
                    return;
                };
                let is = || {
                    let all = lock(&own.0.all);
                    all.get(&instance).is_some_and(|e| e.turn == turn)
                };
                let done = made.and_then(|(ready, state)| {
                    let done = hosting.plan(ready, state, want.values, wish);
                    loop {
                        if let Some(how) = lock(&done).take() {
                            return how;
                        }
                        hosting.tend_plan();
                        if hosting.wish() == wish && !(hosting.is_well() && is()) {
                            hosting.withdraw();
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    }
                });
                let mut all = lock(&own.0.all);
                let entry = all.get_mut(&instance).filter(|e| e.turn == turn);
                let Some(entry) = entry else { return };
                // What was set meanwhile comes last.
                let done = done.and_then(|()| match hosting.follow(&entry.want.values) {
                    true => Ok(()),
                    false => Err("what was set meanwhile cannot be taken back".into()),
                });
                match done {
                    Ok(()) => entry.what = What::Open(hosting),
                    Err(why) => {
                        let why = format!("The plug-in is opened anew for its settings, as {why}");
                        entry.notes.push((why, Instant::now()));
                        let (want, notes) = (entry.want.clone(), std::mem::take(&mut entry.notes));
                        own.open(&mut all, &want, (rate, keyed));
                        if let Some(entry) = all.get_mut(&instance) {
                            entry.notes = notes;
                        }
                    }
                }
            });
            if begun.is_err() {
                self.open(&mut all, own, (rate, keyed));
            }
        }
    }
    /// The next helper for one that plays, which has the settings that are wanted, and its
    /// state with them.
    fn next(
        helper: &Helper,
        name: &str,
        rate: u32,
        want: &Foreign,
        keyed: bool,
    ) -> Result<(Ready, Arc<[u8]>), String> {
        let base = Base {
            state: want.state.as_ref().map(|s| s.0.clone()),
            values: want.values.all().to_vec(),
            keyed,
            ..Base::default()
        };
        let ready = start(helper, name, rate, base, (true, false), &|| Ok(()));
        let mut ready = ready.map_err(|e| e.to_string())?;
        let values = want.values.all();
        if accepted(&ready.knobs, values).len() != values.len() {
            return Err("it has no control for some of them".into());
        }
        match (&want.state, ready.saved.take()) {
            (Some(state), Some(Saved::State(_))) => Ok((ready, state.0.clone())),
            (None, Some(Saved::State(state))) => Ok((ready, state)),
            _ => Err("it does not say its state".into()),
        }
    }
    /// Whether it waits for other settings, and is heard with those from before.
    pub fn is_laying(&self, instance: u64) -> bool {
        let all = lock(&self.0.all);
        let what = all.get(&instance).map(|e| &e.what);
        matches!(what, Some(What::Laying(_)))
    }
    /// The same for any of them.
    pub fn lays_any(&self) -> bool {
        let all = lock(&self.0.all);
        all.values().any(|e| matches!(e.what, What::Laying(_)))
    }
    /// Opens those anew that wait for other settings, as they could not get them now.
    pub fn open_waiting(&self) {
        let mut all = lock(&self.0.all);
        let waits = all.values().filter_map(|e| match &e.what {
            What::Laying(hosting) => Some((hosting.clone(), e.want.clone(), e.rate, e.keyed)),
            _ => None,
        });
        for (hosting, want, rate, keyed) in waits.collect::<Vec<_>>() {
            hosting.withdraw();
            self.open(&mut all, &want, (rate, keyed));
        }
    }
    /// Whether all is paused, so that nothing could be heard of a change.
    pub fn still(&self, on: bool) {
        let all = lock(&self.0.all);
        all.values()
            .filter_map(Entry::shown)
            .for_each(|h| h.still(on));
    }
    /// Where a control of this stands now.
    pub fn value(&self, kept: &Foreign, id: u32) -> Option<f64> {
        let set = kept.values.get(id);
        set.or_else(|| {
            // Until it has other settings nobody knows where they have it.
            let hosting = lock(&self.0.all).get(&kept.instance)?.hosting().cloned()?;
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
    /// Whether nobody has anything to say beyond what `note` writes. Does not wait.
    pub fn is_quiet(&self, doc: &Session) -> bool {
        seen(&doc.tracks).all(|(_, kept)| {
            let own = self.own(kept, doc.sample_rate);
            own.is_none_or(|h| h.is_quiet()) && !self.is_laying(kept.instance)
        })
    }
    /// The plug-ins of this session as they are now, each asked for its state. Whatever
    /// becomes of the session later, the answers are taken from these. Does not wait.
    pub fn pin(&self, doc: &Session) -> Pinned {
        let all = seen(&doc.tracks).filter_map(|(track, kept)| {
            // One that waits for other settings is written with those that are heard.
            let waits = self.is_laying(kept.instance);
            let hosting = match waits {
                true => self.hosting(kept.instance)?,
                false => self.own(kept, doc.sample_rate)?,
            };
            Some(Pin {
                waits,
                instance: kept.instance,
                label: format!("{} on {track}", kept.name),
                request: hosting.ask(Instant::now()),
                hosting,
            })
        });
        Pinned(all.collect())
    }
    /// Those that a player with this stamp is without, although they are open by now.
    pub fn missing(&self, doc: &Session, stamp: u64) -> Vec<String> {
        let all = lock(&self.0.all);
        let missing = seen(&doc.tracks).filter(|(_, kept)| {
            let entry = all.get(&kept.instance);
            entry.is_some_and(|e| matches!(e.what, What::Open(_)) && e.since > stamp)
        });
        let tell = |(track, kept): (&str, &Foreign)| format!("{} on {track}", kept.name);
        missing.map(tell).collect()
    }
    /// To be asked again and again, whatever goes on. Opens anew what has another delay by
    /// now, lets go of what the session has no more, and tells of each insert that is not
    /// heard as it should be. Changes nothing in the session.
    pub fn poll(&self, doc: &Session) -> Told {
        let mut told = Told {
            anew: self.0.news.swap(false, Relaxed),
            ..Told::default()
        };
        let rate = doc.sample_rate;
        let now = Instant::now();
        let mut all = lock(&self.0.all);
        for (track, kept) in seen(&doc.tracks) {
            let Some(entry) = all.get_mut(&kept.instance) else {
                continue;
            };
            let label = format!("{} on {track}", kept.name);
            let mut tell = |why: &str| told.now.push(format!("{label}: {why}"));
            let hosting = match &entry.what {
                What::Failed(why) => {
                    tell(&format!("The plug-in {why}"));
                    continue;
                }
                What::Opening(old) => {
                    tell("The plug-in is being opened");
                    old.clone()
                }
                What::Open(hosting) | What::Laying(hosting) => Some(hosting.clone()),
            };
            let Some(hosting) = hosting else { continue };
            let states = hosting.statuses();
            let bad = states.iter().filter(|s| s.state() != Stands::Running);
            let bad = bad.filter_map(|s| s.told()).collect::<Vec<_>>();
            // Every fault is told, also if whoever had it is well again or gone.
            let (missed, times, why) = hosting.faults();
            let old = std::mem::replace(&mut entry.faults, (missed, times));
            if times > old.1 && bad.is_empty() {
                let why = format!("The plug-in has failed: {why}");
                entry.notes.push((why, now));
            }
            if missed > old.0 {
                let frames = (missed - old.0) * crate::wire::BLOCK as u64;
                let late = "The plug-in was late";
                entry.notes.retain(|n| !n.0.starts_with(late));
                let why = format!("{late} · {frames} frames were heard without it");
                entry.notes.push((why, now));
            }
            for why in hosting.take_regrets() {
                let why = format!("The plug-in went on with its last known settings, as {why}");
                entry.notes.push((why, now));
            }
            entry.notes.retain(|n| n.1.elapsed() < TELLS);
            bad.iter().for_each(|why| tell(why));
            entry.notes.iter().for_each(|n| tell(&n.0));
            if !matches!(entry.what, What::Open(_)) {
                continue;
            }
            if !hosting.is_outdated() {
                hosting.tend();
                continue;
            }
            // Whatever it has said by now is what the next one begins with.
            let mut want = kept.clone();
            hosting.note(&mut want);
            entry.changes.retain(|t| t.elapsed() < WITHIN);
            entry.changes.push(now);
            if entry.changes.len() > CHANGES {
                let why = "changes its delay again and again, so it stays off";
                entry.what = What::Failed(why.into());
                entry.changes.clear();
                entry.since = self.tell();
            } else {
                let keyed = entry.keyed;
                self.open(&mut all, &want, (rate, keyed));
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
/// One plug-in of a session that was captured.
#[derive(Clone)]
struct Pin {
    /// The session has settings for it that are not heard yet.
    waits: bool,
    instance: u64,
    label: String,
    hosting: Arc<Hosting>,
    /// None if that could not be asked at once.
    request: Option<Request>,
}
/// See `Plugs::pin`.
#[derive(Clone, Default)]
pub struct Pinned(Vec<Pin>);
impl Pinned {
    /// Writes what they answer into a copy of the session that they were pinned for. Takes
    /// this long at most, so it is not for the thread of the window. `stop` can end it
    /// earlier. Returns those whose state may be an old one, by plug-in and track.
    pub fn fetch(
        &self,
        doc: &mut Session,
        wait: Duration,
        stop: &dyn Fn() -> super::Result<()>,
    ) -> Vec<String> {
        let until = Instant::now() + wait;
        let mut old = vec![];
        let ask = |pin: &Pin| pin.request.clone().or_else(|| pin.hosting.ask(until));
        // All of them are asked before the first one is waited for.
        let asked = self.0.iter().map(ask).collect::<Vec<_>>();
        for (pin, request) in self.0.iter().zip(asked) {
            let mut all = alive(&mut doc.tracks);
            let kept = all.find(|(_, kept)| kept.instance == pin.instance);
            let Some((_, kept)) = kept else { continue };
            let answer = request.as_ref().and_then(|r| r.wait(until, stop));
            if answer.is_none_or(|a| a.wrong.is_some()) {
                old.push(pin.label.clone());
            }
            match answer {
                Some(answer) if pin.waits => answer.restore(kept),
                Some(answer) => _ = answer.note(kept),
                // Nothing newer is known than this, if even that can be had.
                None => {
                    if let Some(known) = pin.hosting.answer(Instant::now()) {
                        match pin.waits {
                            true => known.restore(kept),
                            false => _ = known.note(kept),
                        }
                    }
                }
            }
        }
        old
    }
    /// The user goes on with what is known of all these, although it may be old.
    pub fn accept(&self) {
        self.0.iter().for_each(|p| p.hosting.accept());
    }
}
impl Hosts for Plugs {
    fn stamp(&self) -> u64 {
        Self::stamp(self)
    }
    fn host(&self, kept: &Foreign, place: &Place) -> Hosted {
        let Place {
            track, rate, how, ..
        } = *place;
        if how == Use::Print {
            let helper = self.0.helper.clone();
            return Print::hosted(helper, self.finder(&self.list(), kept), kept, place);
        }
        let label = |why: &str| Absent::hosted(format!("{} on {track} {why}", kept.name));
        if kept.instance == 0 {
            return label("has no number yet");
        }
        let mut all = lock(&self.0.all);
        if all
            .get_mut(&kept.instance)
            .is_none_or(|e| !e.is_for(kept, rate) || how == Use::Play && e.is_rekeyed(place.keyed))
        {
            self.open(&mut all, kept, (rate, place.keyed));
        }
        let Some(entry) = all.get(&kept.instance) else {
            return label("cannot be opened");
        };
        if let (What::Laying(hosting), Use::Play) = (&entry.what, how) {
            return Hosted(Arc::new(Older {
                hosting: hosting.clone(),
                opens: true,
            }));
        }
        match (entry.shown(), &entry.what) {
            (Some(hosting), what) if how == Use::Play && !hosting.fits(place.keyed) => {
                Hosted(Arc::new(Older {
                    hosting: hosting.clone(),
                    opens: matches!(what, What::Opening(_)),
                }))
            }
            (Some(hosting), _) if how == Use::Play => Hosted(hosting.clone()),
            (Some(hosting), _) => Hosted(Arc::new(Quiet(hosting.latency(), hosting.tail()))),
            (_, What::Failed(why)) => label(why),
            _ => Absent::opening(format!("{} on {track} is still being opened", kept.name)),
        }
    }
}
