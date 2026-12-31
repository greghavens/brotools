//! Where a plug-in stands that a session has: its controls, its state, and which of
//! the helpers that play it may say so. Several can play it at once, and one that is
//! about to end can speak late. Only one of them counts at any time.
use super::{
    Result,
    wire::{Knob, Saved, accepted},
};
use brotools_engine::plugins::{Foreign, State, Values};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

/// Edits that wait for a helper one by one. Behind more of them it gets where the
/// controls stand by then, in the order in which they were set last.
const EDITS: usize = 4096;

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
/// Which requests for a state a place has answered, and how.
#[derive(Debug, Default)]
struct Answers {
    asked: u64,
    /// Each up to this number, with what was wrong.
    done: VecDeque<(u64, Option<String>)>,
    /// Nothing more will come.
    over: bool,
}
/// The requests to one place that plays the plug-in. What comes for one of them is
/// never taken for the answer to another.
#[derive(Debug, Default)]
pub(crate) struct Requests {
    all: Mutex<Answers>,
    said: Condvar,
}
impl Requests {
    pub fn ask(&self) -> u64 {
        let mut all = lock(&self.all);
        all.asked += 1;
        all.asked
    }
    /// The last that was asked for, unless it is answered.
    pub fn open(&self) -> Option<u64> {
        let all = lock(&self.all);
        let done = all.done.back().map_or(0, |d| d.0);
        (all.asked > done).then_some(all.asked)
    }
    pub fn answer(&self, number: u64, wrong: Option<String>) {
        let mut all = lock(&self.all);
        let last = all.done.back().map_or(0, |d| d.0);
        // Zero is nobody's, and none is answered twice.
        if number > last && number <= all.asked {
            all.done.push_back((number, wrong));
            if all.done.len() > 64 {
                all.done.pop_front();
            }
            self.said.notify_all();
        }
    }
    pub fn close(&self) {
        lock(&self.all).over = true;
        self.said.notify_all();
    }
    /// What came of this request, if it has.
    pub fn result(&self, number: u64) -> Option<Option<String>> {
        let all = lock(&self.all);
        let own = all.done.iter().find(|d| d.0 >= number);
        own.map(|d| d.1.clone())
    }
    /// Waits for it. None if the place has ended before.
    pub fn wait(&self, number: u64, until: Instant) -> Result<Option<Option<String>>> {
        let mut all = lock(&self.all);
        loop {
            if let Some(own) = all.done.iter().find(|d| d.0 >= number) {
                return Ok(Some(own.1.clone()));
            }
            if all.over {
                return Ok(None);
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err("the plug-in does not say its state in time".into());
            }
            let woken = self.said.wait_timeout(all, left);
            all = woken.unwrap_or_else(PoisonError::into_inner).0;
        }
    }
    /// Waits until the place has ended.
    pub fn end(&self, until: Instant) -> bool {
        let left = until.saturating_duration_since(Instant::now());
        let goes_on = |all: &mut Answers| !all.over;
        let woken = self.said.wait_timeout_while(lock(&self.all), left, goes_on);
        woken.unwrap_or_else(PoisonError::into_inner).0.over
    }
}

#[derive(Default)]
struct Kept {
    state: Option<Arc<[u8]>>,
    /// Counts the states.
    version: u64,
    /// The places that play it, numbered as they began, and the one that counts.
    places: BTreeSet<u64>,
    last: u64,
    owner: u64,
    /// Why the state may be an old one.
    trouble: Option<String>,
}
#[derive(Default)]
struct Controls {
    /// All that were set, in the order in which that was done last.
    set: Values,
    /// The last edits, with the number of the first of them.
    edits: VecDeque<(u32, f64)>,
    first: u64,
    /// Where they stood before anybody set them.
    before: BTreeMap<u32, f64>,
    knobs: Arc<Vec<Knob>>,
    /// Those that the plug-in has moved, for the session to hear of.
    moved: Vec<(u32, f64)>,
}
impl Controls {
    fn knob(&self, id: u32) -> Option<&Knob> {
        self.knobs.iter().find(|k| k.id == id)
    }
    fn now(&self, id: u32) -> Option<f64> {
        self.set
            .get(id)
            .or_else(|| self.before.get(&id).copied())
            .or_else(|| self.knob(id).map(|k| k.now))
    }
    fn edit(&mut self, id: u32, value: f64) {
        if self.set.get(id).is_none()
            && let Some(now) = self.now(id)
        {
            self.before.entry(id).or_insert(now);
        }
        self.edits.push_back((id, value));
        if self.edits.len() > EDITS {
            self.edits.pop_front();
            self.first += 1;
        }
    }
    fn last(&self) -> u64 {
        self.first + self.edits.len() as u64
    }
}
/// What every helper gets as it starts, and what of that it has.
pub(crate) struct Start {
    pub state: Option<Arc<[u8]>>,
    pub version: u64,
    pub values: Vec<(u32, f64)>,
    pub edit: u64,
}
#[derive(Default)]
pub(crate) struct Settings {
    kept: Mutex<Kept>,
    controls: Mutex<Controls>,
    /// How many edits there were, for a look without the lock.
    edits: AtomicU64,
    /// It has another delay by now than it was opened with.
    pub outdated: AtomicBool,
}
impl Settings {
    pub fn of(values: &[(u32, f64)], state: Option<Arc<[u8]>>) -> Self {
        let own = Self::default();
        lock(&own.kept).state = state;
        lock(&own.controls).set = values.iter().copied().collect();
        own
    }
    pub fn of_kept(kept: &Foreign) -> Self {
        Self::of(kept.values.all(), kept.state.as_ref().map(|s| s.0.clone()))
    }
    pub fn start(&self) -> Start {
        let (state, version) = self.state();
        let controls = lock(&self.controls);
        Start {
            state,
            version,
            values: controls.set.all().to_vec(),
            edit: controls.last(),
        }
    }
    /// The state and its version.
    pub fn state(&self) -> (Option<Arc<[u8]>>, u64) {
        let kept = lock(&self.kept);
        (kept.state.clone(), kept.version)
    }
    pub fn trouble(&self) -> Option<String> {
        lock(&self.kept).trouble.clone()
    }
    /// A place begins to play it. Without another before it, it counts at once.
    pub fn join(&self) -> u64 {
        let mut kept = lock(&self.kept);
        kept.last += 1;
        let place = kept.last;
        kept.places.insert(place);
        if kept.owner == 0 {
            (kept.owner, kept.trouble) = (place, None);
        }
        place
    }
    pub fn owner(&self) -> u64 {
        lock(&self.kept).owner
    }
    /// From here on this place counts, and none that began before it.
    pub fn take(&self, place: u64) {
        let mut kept = lock(&self.kept);
        if place > kept.owner && kept.places.contains(&place) {
            // What it began with is what there is now.
            (kept.owner, kept.trouble) = (place, None);
        }
    }
    /// It plays no more, and the newest that still does counts from here on.
    pub fn leave(&self, place: u64, trouble: Option<String>) {
        let mut kept = lock(&self.kept);
        kept.places.remove(&place);
        if kept.owner == place {
            kept.owner = kept.places.last().copied().unwrap_or(0);
            if trouble.is_some() {
                kept.trouble = trouble;
            }
        }
    }
    /// Takes what a place says of the state, if that is the one that counts. One that
    /// cannot say it leaves what was there.
    pub fn keep(&self, place: u64, saved: Saved) -> bool {
        let state = match saved {
            Saved::State(state) => Ok(Some(state)),
            Saved::Nothing => Ok(None),
            Saved::Failed(why) => Err(why),
        };
        // They can be large, so they are compared before anybody has to wait.
        let old = self.state().0;
        let new = |s: &Arc<[u8]>| old.as_ref() != Some(s);
        let mut gone = None;
        let mut kept = lock(&self.kept);
        if kept.owner != place {
            return false;
        }
        match state {
            Ok(state) => {
                kept.trouble = None;
                if let Some(state) = state.filter(new) {
                    gone = kept.state.replace(state);
                    kept.version += 1;
                }
            }
            Err(why) => kept.trouble = Some(why),
        }
        drop(kept);
        drop(gone);
        true
    }
    /// The first state of all, from the helper that opened it.
    pub fn begin(&self, saved: Saved) {
        self.keep(0, saved);
    }

    pub fn knobs(&self) -> Arc<Vec<Knob>> {
        lock(&self.controls).knobs.clone()
    }
    /// The controls are these from now on. What was set goes by their rule. Returns
    /// how many of that have no place any more.
    pub fn renew(&self, knobs: Vec<Knob>) -> usize {
        let mut own = lock(&self.controls);
        own.knobs = Arc::new(knobs);
        let count = own.set.all().len();
        own.set = accepted(&own.knobs, own.set.all()).into_iter().collect();
        count - own.set.all().len()
    }
    /// Where they stood before anybody set them.
    pub fn before(&self) -> BTreeMap<u32, f64> {
        lock(&self.controls).before.clone()
    }
    pub fn set_before(&self, before: BTreeMap<u32, f64>) {
        lock(&self.controls).before = before;
    }
    pub fn values(&self) -> Values {
        lock(&self.controls).set.clone()
    }
    pub fn value(&self, id: u32) -> Option<f64> {
        lock(&self.controls).now(id)
    }
    /// Sets one, and returns the value that it can have.
    pub fn set(&self, id: u32, value: f64) -> Result<f64> {
        let mut own = lock(&self.controls);
        let knob = own.knob(id).ok_or("the plug-in has no such control")?;
        if knob.kind.shows {
            return Err(format!("{} only shows something", knob.name).into());
        }
        let value = knob.fits(value);
        own.edit(id, value);
        own.set.insert(id, value);
        self.edits.store(own.last(), Relaxed);
        Ok(value)
    }
    /// Sets them all as a session has them. Those that were set and are not among
    /// them go back to where they stood before.
    pub fn follow(&self, values: &Values) {
        let mut own = lock(&self.controls);
        let mut all = accepted(&own.knobs, values.all());
        let absent = own.set.all().iter().filter(|v| values.get(v.0).is_none());
        let absent = absent.filter_map(|v| Some((v.0, *own.before.get(&v.0)?)));
        let mut set = accepted(&own.knobs, &absent.collect::<Vec<_>>());
        set.append(&mut all);
        for &(id, value) in &set {
            if own.now(id) != Some(value) {
                own.edit(id, value);
            }
        }
        own.set = set.into_iter().collect();
        self.edits.store(own.last(), Relaxed);
    }
    /// Those that are set and not among these, and where they stood before.
    pub fn absent(&self, values: &Values) -> Vec<(u32, f64)> {
        let own = lock(&self.controls);
        let absent = own.set.all().iter().filter(|v| values.get(v.0).is_none());
        let absent = absent.filter_map(|v| Some((v.0, *own.before.get(&v.0)?)));
        absent.collect()
    }
    /// The plug-in has moved one by itself.
    pub fn moved(&self, place: u64, id: u32, value: f64) {
        if self.owner() != place {
            return;
        }
        let mut own = lock(&self.controls);
        if own.knob(id).is_none() {
            return;
        }
        if own.set.moved(id, value) {
            own.moved.push((id, value));
        } else if own.set.get(id).is_none() {
            own.before.insert(id, value);
        }
    }
    /// What the plug-in has moved since this was asked last, of what was set.
    pub fn take_moved(&self) -> Vec<(u32, f64)> {
        std::mem::take(&mut lock(&self.controls).moved)
    }
    pub fn edits(&self) -> u64 {
        self.edits.load(Relaxed)
    }
    /// What was edited behind this, in order, and up to where that goes. If too much
    /// has gathered it is where all controls stand.
    pub fn since(&self, edit: u64, most: usize) -> (Vec<(u32, f64)>, u64) {
        let own = lock(&self.controls);
        if edit < own.first {
            return (own.set.all().to_vec(), own.last());
        }
        let new = own.edits.iter().skip((edit - own.first) as usize);
        let new = new.take(most).copied().collect::<Vec<_>>();
        let end = edit + new.len() as u64;
        (new, end)
    }
}
/// What a session keeps of it.
pub(crate) fn note(settings: &Settings, kept: &mut Foreign) -> bool {
    let mut any = false;
    for (id, value) in settings.take_moved() {
        any |= kept.values.moved(id, value);
    }
    let Some(state) = settings.state().0 else {
        return any;
    };
    let old = kept.state.as_ref().map(|s| &s.0);
    let same = old.is_some_and(|old| Arc::ptr_eq(old, &state) || *old == state);
    if !same {
        kept.state = Some(State(state));
    }
    any || !same
}
/// How long the state of one that ends is waited for. The helper itself gives up a
/// little earlier, and says so.
pub(crate) const FAREWELL: Duration = Duration::from_millis(2500);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::Kind;

    fn state(n: u8) -> Saved {
        Saved::State([n].into())
    }
    fn knob(id: u32) -> Knob {
        Knob {
            id,
            name: "a".into(),
            group: String::new(),
            least: 0.,
            most: 1.,
            start: 0.5,
            now: 0.5,
            kind: Kind::default(),
        }
    }
    fn has(settings: &Settings) -> Option<u8> {
        settings.state().0.map(|s| s[0])
    }
    #[test]
    fn only_one_place_says_what_the_state_is() {
        let own = Settings::default();
        own.begin(state(1));
        let (old, new) = (own.join(), own.join());
        // Until the new one takes over, the old one counts.
        assert!(own.keep(old, state(2)) && !own.keep(new, state(9)));
        own.take(new);
        assert!(own.keep(new, state(3)));
        for late in [state(4), Saved::Failed("late".into()), Saved::Nothing] {
            assert!(!own.keep(old, late));
        }
        assert_eq!((has(&own), own.trouble()), (Some(3), None));
        // It cannot take that back, and its end changes nothing.
        own.take(old);
        own.leave(old, Some("late".into()));
        assert_eq!((own.owner(), own.trouble()), (new, None));
        // Of those that still play, the newest counts once this one ends.
        let next = own.join();
        own.leave(new, None);
        assert_eq!(own.owner(), next);
        assert!(own.keep(next, state(5)));
        own.leave(next, Some("no answer".into()));
        assert_eq!(own.trouble().as_deref(), Some("no answer"));
        assert_eq!((own.owner(), has(&own)), (0, Some(5)));
        // The next begins with that, so it is what there is.
        own.join();
        assert_eq!(own.trouble(), None);
    }
    #[test]
    fn a_state_that_cannot_be_said_leaves_the_last() {
        let own = Settings::default();
        own.begin(state(1));
        let version = own.state().1;
        let place = own.join();
        own.keep(place, state(1));
        assert_eq!(own.state().1, version, "it is the same");
        own.keep(place, Saved::Failed("full".into()));
        assert_eq!((has(&own), own.trouble()), (Some(1), Some("full".into())));
        own.keep(place, state(2));
        assert_eq!((has(&own), own.trouble()), (Some(2), None));
    }
    #[test]
    fn an_answer_belongs_to_its_request() {
        let own = Requests::default();
        let soon = || Instant::now() + Duration::from_millis(1);
        let first = own.ask();
        assert_eq!(own.open(), Some(first));
        own.answer(first, Some("full".into()));
        // What the plug-in says by itself is no answer, before or behind it.
        own.answer(0, None);
        let second = own.ask();
        own.answer(0, Some("later".into()));
        own.answer(second + 1, None);
        assert!(own.wait(second, soon()).is_err());
        own.answer(second, None);
        assert_eq!(own.wait(first, soon()).unwrap(), Some(Some("full".into())));
        assert_eq!(own.wait(second, soon()).unwrap(), Some(None));
        // One answer is for all that were asked before it.
        let some = [own.ask(), own.ask(), own.ask()];
        own.answer(some[1], None);
        assert_eq!(own.result(some[0]), Some(None));
        assert_eq!((own.result(some[2]), own.open()), (None, Some(some[2])));
        assert!(!own.end(soon()));
        own.close();
        assert!(own.end(soon()));
        assert_eq!(own.wait(some[2], soon()).unwrap(), None);
    }
    #[test]
    fn edits_arrive_in_order_and_all_of_them() {
        let own = Settings::default();
        own.renew(vec![knob(7), knob(20)]);
        let begun = own.start();
        for (id, value) in [(20, 0.25), (7, 0.75), (7, 5.), (20, 0.5)] {
            own.set(id, value).unwrap();
        }
        assert!(own.set(8, 1.).is_err());
        let (some, next) = own.since(begun.edit, 3);
        assert_eq!(some, [(20, 0.25), (7, 0.75), (7, 1.)]);
        let (rest, end) = own.since(next, 3);
        assert_eq!((rest, end), (vec![(20, 0.5)], own.edits()));
        // A new helper gets where they stand, the last to be set at the end.
        assert_eq!(own.start().values, [(7, 1.), (20, 0.5)]);
        // Behind too many it is that as well.
        for n in 0..=EDITS {
            own.set(7, (n % 2) as f64).unwrap();
        }
        let (all, last) = own.since(end, 3);
        assert_eq!(all, [(20, 0.5), (7, 0.)]);
        assert_eq!(last, own.edits());
    }
    #[test]
    fn what_was_not_set_goes_back_to_where_it_stood_before() {
        let own = Settings::default();
        own.renew(vec![knob(7), knob(20)]);
        own.set(7, 1.).unwrap();
        // Another list, as after a new opening, does not change what was before.
        let mut late = knob(7);
        late.now = 1.;
        own.renew(vec![late, knob(20)]);
        own.set(20, 0.).unwrap();
        own.follow(&[(20, 0.25)].into());
        assert_eq!(own.values().all(), [(7, 0.5), (20, 0.25)]);
        let edits = own.edits();
        own.follow(&own.values());
        assert_eq!(own.edits(), edits, "nothing was edited");
        // A list without one of them, or with another range.
        let mut half = knob(20);
        (half.most, half.start, half.now) = (0.125, 0., 0.);
        assert_eq!(own.renew(vec![half]), 1);
        assert_eq!(own.values().all(), [(20, 0.125)]);
    }
    #[test]
    fn a_control_that_the_plug_in_moves_stays_there() {
        let own = Settings::default();
        own.renew(vec![knob(7), knob(20)]);
        own.set(7, 1.).unwrap();
        let (old, new) = (own.join(), own.join());
        own.moved(new, 7, 0.);
        own.moved(old, 7, 0.25);
        own.moved(old, 20, 0.75);
        own.moved(old, 99, 0.75);
        assert_eq!(own.values().all(), [(7, 0.25)]);
        assert_eq!(own.value(20), Some(0.75));
        let mut kept = Foreign {
            values: [(7, 1.)].into(),
            ..Foreign::default()
        };
        assert!(note(&own, &mut kept));
        assert_eq!(kept.values.all(), [(7, 0.25)]);
        assert!(!note(&own, &mut kept));
    }
}
