//! Who may say what the settings of an insert are, and when a request for them counts
//! as answered.
//!
//! `Ledger` has the one truth of an insert: its state, its controls as they were set,
//! the list of its controls, and what is wrong with all that. It knows no processes, no
//! threads and no time. Whoever has those tells it what happens. Several places can play
//! an insert at once, each with a helper of its own, and any of them can end, fail or
//! speak late.
//!
//! Every helper that is to play gets a *generation*. Numbers only go up.
//!
//! ```text
//!            reserve               heard               closing          gone
//!  (none) ------------> Coming ------------> Owner --------------> Closing ------> (none)
//!                         |                    |                      |
//!                         | reserve of a       | reserve of a         | reserve of a
//!                         | later one          | later one            | later one
//!                         v                    v                      v
//!                       Beside <------------ Beside                 Beside
//! ```
//!
//! At most one generation is `Coming` or owns the insert (`Owner`, `Closing`). `Beside`
//! still plays, and nothing that it says is ever taken again.
//!
//! The events, and what each does:
//!
//! - **open**: a first helper has told the controls and the state. That is the truth.
//!   If it could not say its state, that is the trouble.
//! - **hand over**: before another is prepared, the owner is asked for its last word with
//!   an ordinary request. Whoever prepares the next waits for that, with a limit.
//! - **renew** (`reserve`): the owner is replaced at this moment, whether it has answered
//!   or not. The next generation gets a copy of the truth, its *base*. From here until
//!   `heard` nobody owns the insert, and the truth is what it was.
//! - **spare**: a helper that waits has a base too. It is only used if that is still the
//!   truth (`fits`). Otherwise another is prepared.
//! - **heard**: the helper is ready. If its base is still the truth it owns the insert, its
//!   list of controls becomes that of the insert, and the truth is what is heard: every
//!   trouble is over and every open request is answered. If the truth has changed
//!   meanwhile it is `Stale`, and is prepared again. One that was replaced meanwhile
//!   plays, and owns nothing.
//! - **retire** (`closing`, `gone`): nobody plays it any more. It owns the insert until its
//!   last answer, or until a later one is reserved. Without a last answer that is named
//!   as the trouble.
//! - **crash**: the owner is gone without a last answer. That is the trouble.
//! - **switched off** (`rests`): nobody tries to start it any more. All open requests fail
//!   with the trouble.
//! - **late reply**: whatever comes from a generation that does not own the insert changes
//!   nothing: no state, no control, no list, no trouble, no request.
//! - **request** (`ask`): is answered once the owner's state was taken over for it, once the
//!   owner has failed to say it, by name, or once a successor is heard with the truth. If
//!   nobody plays it, the truth and its trouble are the answer. Results stay until
//!   whoever asked has let go of them.
//! - **edit**: is added to the log that every helper is fed from. A session that differs
//!   (`follow`) is replayed from the first control that differs, in its order, as one
//!   control can move others.
//! - **undo during opening**: if a control is gone from the session, and nobody knows where
//!   it stood before, no helper that got it can go back. `follow` says so, and the
//!   plug-in is opened again.
//! - **file capture** (`note`): writes the truth into a copy of the session. Reading takes
//!   nothing away, so everybody who asks gets it. A control that the plug-in has moved
//!   is moved in every session that still has it where it stood before that. It comes
//!   last in the order then, as a control that was set before could move it back.
//!   If nothing was set, the state alone says it.
//!
//! What was in trouble stays so until a successor is heard, until the owner says its state
//! after all, or until the user goes on knowingly (`accept`).
use super::{
    Result,
    wire::{Knob, Saved, accepted},
};
use brotools_engine::plugins::{Foreign, State, Values};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet, VecDeque},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError, TryLockError,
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
/// The same, but not for longer than this.
fn lock_until<T>(mutex: &Mutex<T>, until: Instant) -> Option<MutexGuard<'_, T>> {
    loop {
        match mutex.try_lock() {
            Ok(guard) => return Some(guard),
            Err(TryLockError::Poisoned(e)) => return Some(e.into_inner()),
            Err(TryLockError::WouldBlock) if Instant::now() >= until => return None,
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_micros(50)),
        }
    }
}

/// What a helper is prepared with.
#[derive(Clone, Debug, Default)]
pub(crate) struct Base {
    pub generation: u64,
    pub state: Option<Arc<[u8]>>,
    /// The version of the state and the number of the last edit.
    pub version: u64,
    pub edit: u64,
    pub values: Vec<(u32, f64)>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Heard {
    /// It owns the insert.
    Owner,
    /// Another was reserved meanwhile. It plays, and nothing more.
    Beside,
    /// Not with this base.
    Stale,
}
/// How a generation has ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Last {
    /// With its last answer, whatever that was.
    Said,
    Silent(String),
}
/// A control that the plug-in has moved since somebody set it.
#[derive(Clone, Debug)]
struct Move {
    /// None if it was not set at all.
    from: Option<f64>,
    to: f64,
    /// Where it stood in sessions that have heard of it before, by their bits.
    given: HashSet<u64>,
}
#[derive(Debug, Default)]
pub(crate) struct Ledger {
    state: Option<Arc<[u8]>>,
    version: u64,
    /// All that were set, in the order in which that was done last.
    set: Values,
    /// The last edits, with the number of the first of them.
    log: VecDeque<(u32, f64)>,
    first: u64,
    /// Where they stood before anybody set them.
    before: BTreeMap<u32, f64>,
    /// The last at the end.
    moves: Vec<(u32, Move)>,
    knobs: Arc<Vec<Knob>>,
    /// Why the truth may be an old one.
    trouble: Option<String>,
    /// Trouble that ended with a successor, which has only what was known.
    regrets: Vec<String>,
    /// The last generation that was reserved.
    top: u64,
    owner: Option<u64>,
    coming: Option<u64>,
    /// All that play, also beside the owner.
    plays: BTreeSet<u64>,
    /// The last request that the owner was sent.
    sent: u64,
    /// Places that are about to start one.
    tries: BTreeSet<u64>,
    asked: u64,
    /// Until whoever asked lets go of them, with what was wrong.
    requests: BTreeMap<u64, Option<Option<String>>>,
}
impl Ledger {
    pub fn new(values: &[(u32, f64)], state: Option<Arc<[u8]>>) -> Self {
        Self {
            state,
            set: values.iter().copied().collect(),
            ..Self::default()
        }
    }
    /// What there is to say to every open request.
    fn answer(&mut self, upto: u64, wrong: &Option<String>) {
        for (_, open) in self.requests.range_mut(..=upto) {
            open.get_or_insert_with(|| wrong.clone());
        }
    }
    /// Nobody plays it, and nobody is about to.
    pub fn is_idle(&self) -> bool {
        self.owner.is_none() && self.coming.is_none() && self.tries.is_empty()
    }
    /// If nobody will answer any more, the truth is the answer.
    fn settle(&mut self) {
        if self.is_idle() {
            self.answer(u64::MAX, &self.trouble.clone());
        }
    }

    // Open.

    /// The controls of the first helper, and its state if nobody knew it. Returns how
    /// many of the settings have no control.
    pub fn open(&mut self, knobs: Vec<Knob>, saved: Option<Saved>) -> usize {
        match saved {
            Some(Saved::State(state)) => self.state = Some(state),
            Some(Saved::Failed(why)) => self.trouble = Some(why),
            Some(Saved::Nothing) | None => {}
        }
        self.renew(knobs)
    }
    fn renew(&mut self, knobs: Vec<Knob>) -> usize {
        self.knobs = Arc::new(knobs);
        let count = self.set.all().len();
        self.set = accepted(&self.knobs, self.set.all()).into_iter().collect();
        count - self.set.all().len()
    }

    // Generations.

    /// This place is about to start one, or has given that up.
    pub fn tries(&mut self, place: u64) {
        self.tries.insert(place);
    }
    pub fn rests(&mut self, place: u64) {
        self.tries.remove(&place);
        self.settle();
    }
    pub fn owner(&self) -> Option<u64> {
        self.owner
    }
    pub fn base(&self) -> Base {
        Base {
            generation: 0,
            state: self.state.clone(),
            version: self.version,
            edit: self.last_edit(),
            values: self.set.all().to_vec(),
        }
    }
    /// Whether this is still the truth.
    pub fn fits(&self, base: &Base) -> bool {
        (base.version, base.edit) == (self.version, self.last_edit())
    }
    /// The next generation, with the truth as it is. Whoever owned the insert does not
    /// any more. `silent` says why it was not heard to its end.
    pub fn reserve(&mut self, silent: Option<String>) -> Base {
        if self.owner.take().is_some() && silent.is_some() {
            self.trouble = silent;
        }
        self.top += 1;
        self.coming = Some(self.top);
        Base {
            generation: self.top,
            ..self.base()
        }
    }
    /// It is ready, with these controls. `anyhow` if it was prepared often enough: what
    /// was edited since then reaches it as any edit.
    pub fn heard(&mut self, base: &Base, knobs: Vec<Knob>, anyhow: bool) -> Heard {
        let own = base.generation;
        if self.coming != Some(own) {
            self.plays.insert(own);
            return Heard::Beside;
        }
        if base.version != self.version || !anyhow && !self.fits(base) {
            return Heard::Stale;
        }
        (self.owner, self.coming, self.sent) = (Some(own), None, self.asked);
        self.plays.insert(own);
        self.renew(knobs);
        self.regrets.extend(self.trouble.take());
        self.answer(u64::MAX, &None);
        Heard::Owner
    }
    /// It was reserved, and never plays.
    pub fn abandon(&mut self, own: u64) {
        self.coming.take_if(|c| *c == own);
        self.settle();
    }
    /// It is gone, and nobody has closed it.
    pub fn crash(&mut self, own: u64, why: &str) {
        self.end(own, Last::Silent(why.into()));
    }
    /// It has ended after somebody has closed it.
    pub fn gone(&mut self, own: u64, last: Last) {
        self.end(own, last);
        self.settle();
    }
    fn end(&mut self, own: u64, last: Last) {
        self.plays.remove(&own);
        self.coming.take_if(|c| *c == own);
        if self.owner.take_if(|o| *o == own).is_some()
            && let Last::Silent(why) = last
        {
            self.trouble = Some(why);
        }
    }
    /// Whether this one, which was replaced, is the last that plays, so that nobody could
    /// say what changes from here on. Another is to be prepared in its place.
    pub fn is_orphan(&self, own: u64) -> bool {
        self.is_idle() && self.plays.last() == Some(&own)
    }
    /// The user knows, and goes on with what there is.
    pub fn accept(&mut self) {
        self.trouble = None;
    }
    #[cfg(test)]
    pub fn trouble(&self) -> Option<&String> {
        self.trouble.as_ref()
    }
    pub fn take_regrets(&mut self) -> Vec<String> {
        std::mem::take(&mut self.regrets)
    }

    // What the owner says.

    /// Its state, for all requests up to this number. Zero is by itself. Returns what
    /// was there before, which can be large, and whether anybody listened.
    pub fn saved(&mut self, own: u64, number: u64, saved: Saved) -> (bool, Option<Arc<[u8]>>) {
        if self.owner != Some(own) {
            return (false, None);
        }
        let mut old = None;
        self.trouble = match saved {
            Saved::State(state) => {
                // The same bytes are no news to anybody.
                if self.state.as_ref().is_none_or(|s| !Arc::ptr_eq(s, &state)) {
                    old = self.state.replace(state);
                    self.version += 1;
                }
                None
            }
            Saved::Nothing => None,
            Saved::Failed(why) => Some(why),
        };
        // It was asked for nothing beyond that.
        self.answer(number.min(self.sent), &self.trouble.clone());
        (true, old)
    }
    pub fn rescanned(&mut self, own: u64, knobs: Vec<Knob>) {
        if self.owner == Some(own) {
            self.renew(knobs);
        }
    }
    /// The plug-in has moved a control. It had all edits up to `seen` by then, and those
    /// behind that are still on their way to it.
    pub fn moved(&mut self, own: u64, id: u32, value: f64, seen: u64) {
        if self.owner != Some(own) || !self.knobs.iter().any(|k| k.id == id) {
            return;
        }
        let from = self.set.get(id);
        if self.set.is_empty() {
            // Nobody has set anything, so this is where it stands.
            self.before.insert(id, value);
            return;
        }
        let later = self.since(seen, usize::MAX).0;
        let later = later.iter().map(|v| v.0).collect::<BTreeSet<_>>();
        if later.contains(&id) {
            // Somebody has set it since then, which counts.
            return;
        }
        self.know(id);
        let all = self.set.all().iter().filter(|v| v.0 != id).copied();
        let mut all = all.collect::<Vec<_>>();
        let place = all.iter().position(|v| later.contains(&v.0));
        all.insert(place.unwrap_or(all.len()), (id, value));
        self.set = all.into_iter().collect();
        let old = self.moves.iter().position(|m| m.0 == id);
        let mut own = match old {
            Some(n) => self.moves.remove(n).1,
            None => Move {
                from,
                to: value,
                given: HashSet::new(),
            },
        };
        own.to = value;
        self.moves.push((id, own));
    }

    // Requests.

    pub fn ask(&mut self) -> u64 {
        self.asked += 1;
        self.requests.insert(self.asked, None);
        // Between two owners the truth is what the next one begins with.
        if self.is_idle() || self.owner.is_none() && self.trouble.is_none() {
            self.answer(self.asked, &self.trouble.clone());
        }
        self.asked
    }
    /// What the owner is to be asked next, once.
    pub fn next_for(&mut self, own: u64) -> Option<u64> {
        if self.owner != Some(own) {
            return None;
        }
        let open = self.requests.iter().rev().find(|r| r.1.is_none());
        let number = *open?.0;
        (number > self.sent).then(|| {
            self.sent = number;
            number
        })
    }
    pub fn outcome(&self, number: u64) -> Option<&Option<String>> {
        self.requests.get(&number)?.as_ref()
    }
    pub fn release(&mut self, number: u64) {
        self.requests.remove(&number);
    }

    // Controls.

    pub fn knobs(&self) -> Arc<Vec<Knob>> {
        self.knobs.clone()
    }
    /// Where they stood before anybody set them, for one that is opened again.
    pub fn before(&self) -> BTreeMap<u32, f64> {
        self.before.clone()
    }
    pub fn set_before(&mut self, before: BTreeMap<u32, f64>) {
        self.before = before;
    }
    pub fn last_edit(&self) -> u64 {
        self.first + self.log.len() as u64
    }
    fn knob(&self, id: u32) -> Option<&Knob> {
        self.knobs.iter().find(|k| k.id == id)
    }
    pub fn value(&self, id: u32) -> Option<f64> {
        self.set
            .get(id)
            .or_else(|| self.before.get(&id).copied())
            .or_else(|| self.knob(id).map(|k| k.now))
    }
    fn write(&mut self, id: u32, value: f64) {
        self.moves.retain(|m| m.0 != id);
        self.log.push_back((id, value));
        if self.log.len() > EDITS {
            self.log.pop_front();
            self.first += 1;
        }
    }
    /// Sets one, and returns the value that it can have.
    pub fn edit(&mut self, id: u32, value: f64) -> Result<f64> {
        let knob = self.knob(id).ok_or("the plug-in has no such control")?;
        if knob.kind.shows {
            return Err(format!("{} only shows something", knob.name).into());
        }
        let value = knob.fits(value);
        self.know(id);
        self.write(id, value);
        self.set.insert(id, value);
        Ok(value)
    }
    /// Notes where one stands before it is set for the first time.
    fn know(&mut self, id: u32) {
        if self.set.get(id).is_none()
            && let Some(now) = self.value(id)
        {
            self.before.entry(id).or_insert(now);
        }
    }
    /// Those that are set and not among these, and where they stood before. None if
    /// nobody knows that of one of them.
    pub fn absent(&self, values: &Values) -> Option<Vec<(u32, f64)>> {
        let absent = self.set.all().iter().map(|v| v.0);
        let absent = absent.filter(|id| values.get(*id).is_none());
        absent
            .map(|id| Some((id, *self.before.get(&id)?)))
            .collect()
    }
    /// Sets them all as a session has them. Those that were set and are not among them go
    /// back to where they stood before. Returns whether that can be done with edits.
    pub fn follow(&mut self, values: &Values) -> bool {
        let Some(absent) = self.absent(values) else {
            return false;
        };
        let mut new = accepted(&self.knobs, &absent);
        new.extend(accepted(&self.knobs, values.all()));
        let old = self.set.all();
        let same = new.iter().zip(old).take_while(|(a, b)| a == b).count();
        // What comes behind the first that differs may have been moved by it.
        for &(id, value) in &new[same..] {
            self.know(id);
            self.write(id, value);
        }
        self.set = new.into_iter().collect();
        true
    }
    /// What was edited behind this, in order, and up to where that goes. If too much
    /// has gathered it is where all controls stand.
    pub fn since(&self, edit: u64, most: usize) -> (Vec<(u32, f64)>, u64) {
        if edit < self.first {
            return (self.set.all().to_vec(), self.last_edit());
        }
        let new = self.log.iter().skip((edit - self.first) as usize);
        let new = new.take(most).copied().collect::<Vec<_>>();
        let end = edit + new.len() as u64;
        (new, end)
    }

    // Files.

    /// Writes the truth into a session or a copy of one. Returns whether that is news.
    pub fn note(&mut self, kept: &mut Foreign) -> bool {
        let mut any = false;
        let mut new = kept.values.clone();
        for (id, own) in &mut self.moves {
            let there = new.get(*id);
            let given = there.is_some_and(|v| own.given.contains(&v.to_bits()));
            // One that somebody has set elsewhere since then, or before, stays there.
            if there == own.from || there == Some(own.to) || given {
                new.insert(*id, own.to);
                own.given.insert(own.to.to_bits());
            }
        }
        // With the same in it, it also has the same order.
        let sorted = |v: &Values| {
            let mut all = v
                .all()
                .iter()
                .map(|v| (v.0, v.1.to_bits()))
                .collect::<Vec<_>>();
            all.sort_unstable();
            all
        };
        if !self.moves.is_empty() && sorted(&new) == sorted(&self.set) {
            new.clone_from(&self.set);
        }
        any |= new != kept.values;
        kept.values = new;
        let Some(state) = &self.state else {
            return any;
        };
        let old = kept.state.as_ref().map(|s| &s.0);
        let same = old.is_some_and(|old| Arc::ptr_eq(old, state));
        if !same {
            kept.state = Some(State(state.clone()));
        }
        any || !same
    }
}

/// The ledger for several threads, and the way to wait for it.
#[derive(Default)]
pub(crate) struct Settings {
    ledger: Mutex<Ledger>,
    said: Condvar,
    /// How many edits there were, for a look without the lock.
    edits: AtomicU64,
    /// Nobody plays it and nothing is wrong, for the same.
    quiet: AtomicBool,
    /// It has another delay by now than it was opened with.
    pub outdated: AtomicBool,
}
impl Settings {
    pub fn of(values: &[(u32, f64)], state: Option<Arc<[u8]>>) -> Self {
        Self {
            ledger: Mutex::new(Ledger::new(values, state)),
            quiet: AtomicBool::new(true),
            ..Self::default()
        }
    }
    pub fn of_kept(kept: &Foreign) -> Self {
        Self::of(kept.values.all(), kept.state.as_ref().map(|s| s.0.clone()))
    }
    /// Reads or writes, and wakes whoever waits for that.
    pub fn with<T>(&self, work: impl FnOnce(&mut Ledger) -> T) -> T {
        let mut ledger = lock(&self.ledger);
        let made = work(&mut ledger);
        self.edits.store(ledger.last_edit(), Relaxed);
        let quiet = ledger.is_idle() && ledger.trouble.is_none();
        self.quiet.store(quiet, Relaxed);
        drop(ledger);
        self.said.notify_all();
        made
    }
    pub fn edits(&self) -> u64 {
        self.edits.load(Relaxed)
    }
    pub fn is_quiet(&self) -> bool {
        self.quiet.load(Relaxed)
    }
    /// The state that a helper has said. They can be large, so equal ones are found and
    /// old ones dropped while nobody waits.
    pub fn saved(&self, own: u64, number: u64, saved: Saved) {
        let saved = match saved {
            Saved::State(new) => {
                let old = self.with(|l| l.state.clone());
                let same = old.filter(|old| *old == new);
                Saved::State(same.unwrap_or(new))
            }
            other => other,
        };
        let old = self.with(|l| l.saved(own, number, saved));
        drop(old);
    }
    /// A request that is let go of when this is dropped. None if that takes too long.
    pub fn ask(self: &Arc<Self>, until: Instant) -> Option<Request> {
        let mut ledger = lock_until(&self.ledger, until)?;
        let number = ledger.ask();
        drop(ledger);
        Some(Request {
            settings: self.clone(),
            number,
        })
    }
}
/// Somebody waits for the state of the owner.
pub(crate) struct Request {
    settings: Arc<Settings>,
    number: u64,
}
impl Drop for Request {
    fn drop(&mut self) {
        lock(&self.settings.ledger).release(self.number);
    }
}
impl Request {
    pub fn outcome(&self) -> Option<Option<String>> {
        lock(&self.settings.ledger).outcome(self.number).cloned()
    }
    /// Waits for the answer, until then at most. `stop` can end that earlier.
    pub fn wait(&self, until: Instant, stop: &dyn Fn() -> Result<()>) -> Result<()> {
        let late = || "the plug-in does not say its state in time".into();
        loop {
            stop()?;
            let mut ledger = lock_until(&self.settings.ledger, until).ok_or_else(late)?;
            if let Some(outcome) = ledger.outcome(self.number) {
                return match outcome {
                    None => Ok(()),
                    Some(why) => Err(why.clone().into()),
                };
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(late());
            }
            // Not for all of it, as nobody wakes this if it is to stop.
            let some = left.min(Duration::from_millis(20));
            let woken = self.settings.said.wait_timeout(ledger, some);
            ledger = woken.unwrap_or_else(PoisonError::into_inner).0;
            drop(ledger);
        }
    }
}
/// How long the state of one that ends is waited for. The helper itself gives up a
/// little earlier, and says so.
pub(crate) const FAREWELL: Duration = Duration::from_millis(2500);

#[cfg(test)]
#[path = "settings_tests.rs"]
mod tests;
