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
//!   an ordinary request. Whoever prepares the next waits for that, with a limit. If the
//!   owner is closing it waits for its end, as what it says there is the last word.
//! - **renew** (`reserve`): the owner is replaced at this moment, whether it has answered
//!   or not. The next generation gets a copy of the truth, its *base*. From here until
//!   `heard` nobody owns the insert, and the truth is what it was.
//! - **spare**: a helper that waits has a base too. It is only used if that is still the
//!   truth (`fits`). Otherwise another is prepared.
//! - **heard**: the helper is ready. If the truth has changed since its base, in state or
//!   edits, it is `Stale`: it is not heard, however often that has happened, and is
//!   prepared again. Otherwise it owns the insert, and its list of controls becomes that of
//!   the insert. It has not said anything yet, so no trouble is over and no request is
//!   answered. One that was replaced meanwhile plays, and owns nothing.
//! - **retire** (`closing`, `gone`): nobody plays it any more. It owns the insert until its
//!   last answer, or until a later one is reserved. Without a last answer that is named
//!   as the trouble.
//! - **crash**: the owner is gone without a last answer. That is the trouble.
//! - **switched off** (`rests`): nobody tries to start it any more. All open requests fail
//!   with the trouble.
//! - **given back**: a successor that is given up before it was heard leaves nobody who owns
//!   the insert. If the one it replaced was told to end, that owns it again (`back`), and
//!   its last word counts, also if it was said meanwhile.
//! - **late reply**: whatever else comes from a generation that does not own the insert changes
//!   nothing: no state, no control, no list, no trouble, no request.
//! - **request** (`ask`): is answered once the owner's state was taken over for it, or once
//!   the owner has failed to say it, by name. Between two owners it waits, and goes to the
//!   successor. If none comes, that is the trouble, and the answer. If nobody plays it,
//!   the truth and its trouble are the answer at once. An answer holds the truth of that
//!   moment, and whoever asked has it without asking the ledger again.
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
//! What only shows something, as a meter, is no setting. It is neither replayed nor written.
//!
//! What was in trouble stays so until the state of an owner was taken over, whether it is
//! the same one or a successor, or until the user goes on knowingly (`accept`).
use super::{
    Result,
    wire::{Knob, Saved, accepted},
};
use brotools_engine::plugins::{Foreign, State, Values};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet, VecDeque},
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, PoisonError, TryLockError, Weak,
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
    /// Its key input has a source.
    pub keyed: bool,
    /// How many settings were laid by then.
    pub laid: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Heard {
    /// It owns the insert.
    Owner,
    /// Another was reserved meanwhile. It plays, and nothing more.
    Beside,
    /// Not with this base. See `Ledger::again`.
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
/// The truth at one moment, and what was wrong with it.
#[derive(Debug)]
pub(crate) struct Truth {
    state: Option<Arc<[u8]>>,
    set: Values,
    moves: Vec<(u32, Move)>,
    pub wrong: Option<String>,
}
impl Truth {
    /// Writes it into a session or a copy of one. Returns whether that is news.
    pub fn note(&self, kept: &mut Foreign) -> bool {
        put(kept, &self.moves, &self.set, self.state.as_ref())
    }
}
/// Where the answer to a request is put. Reading it takes no lock, and whoever lets go
/// of this has let go of the request.
#[derive(Debug)]
pub(crate) struct Slot {
    #[cfg_attr(not(test), expect(dead_code))]
    pub number: u64,
    answer: OnceLock<Arc<Truth>>,
}
impl Slot {
    pub fn answer(&self) -> Option<&Arc<Truth>> {
        self.answer.get()
    }
}
/// See `Ledger::note`.
fn put(kept: &mut Foreign, moves: &[(u32, Move)], set: &Values, state: Option<&Arc<[u8]>>) -> bool {
    let mut new = kept.values.clone();
    for (id, own) in moves {
        let there = new.get(*id);
        let given = there.is_some_and(|v| own.given.contains(&v.to_bits()));
        // One that somebody has set elsewhere since then, or before, stays there.
        if there == own.from || there == Some(own.to) || given {
            new.insert(*id, own.to);
        }
    }
    // With the same in it, it also has the same order.
    let sorted = |v: &Values| {
        let all = v.all().iter().map(|v| (v.0, v.1.to_bits()));
        let mut all = all.collect::<Vec<_>>();
        all.sort_unstable();
        all
    };
    if !moves.is_empty() && sorted(&new) == sorted(set) {
        new.clone_from(set);
    }
    let mut any = new != kept.values;
    kept.values = new;
    if let Some(state) = state {
        let old = kept.state.as_ref().map(|s| &s.0);
        if !old.is_some_and(|old| Arc::ptr_eq(old, state)) {
            kept.state = Some(State(state.clone()));
            any = true;
        }
    }
    any
}
/// The last owner, which was replaced while no successor is heard yet.
#[derive(Debug)]
struct Parted {
    own: u64,
    /// It was told to end.
    closing: bool,
    /// It has said its last.
    ended: bool,
    /// The truth as if it still owned the insert, with all edits since then.
    kept: Box<Ledger>,
}
#[derive(Debug, Default)]
pub(crate) struct Ledger {
    /// Its key input has a source. That never changes.
    pub keyed: bool,
    state: Option<Arc<[u8]>>,
    version: u64,
    /// All that were set, in the order in which that was done last.
    set: Values,
    /// The last edits, with the number of the first of them.
    log: VecDeque<(u32, f64)>,
    first: u64,
    /// Where they stood before anybody set them.
    before: BTreeMap<u32, f64>,
    /// Where those stand that only show something.
    shown: BTreeMap<u32, f64>,
    /// The last at the end.
    moves: Vec<(u32, Move)>,
    knobs: Arc<Vec<Knob>>,
    /// Why the truth may be an old one.
    trouble: Option<String>,
    /// Trouble with which a successor went on, which has only what was known.
    regrets: Vec<String>,
    /// The last of them, which is told once.
    regretted: Option<String>,
    /// Somebody who played was replaced or has crashed, and no successor is heard yet.
    /// Nobody could say what has changed since then.
    handing: bool,
    parted: Option<Parted>,
    /// What is of no use any more. It can be large, so it goes once the lock is free.
    waste: Vec<Ledger>,
    /// The last generation that was reserved.
    top: u64,
    owner: Option<u64>,
    /// It was told to end.
    closing: bool,
    coming: Option<u64>,
    /// All that play, also beside the owner.
    plays: BTreeSet<u64>,
    /// The last request that this owner was sent.
    sent: u64,
    /// Places that are about to start one.
    tries: BTreeSet<u64>,
    asked: u64,
    /// Those without an answer.
    requests: BTreeMap<u64, Weak<Slot>>,
    /// How many settings were laid while it was open, and the last of them with the number of
    /// the last edit ahead of it.
    laid: u64,
    load: Option<(Arc<[u8]>, u64)>,
}
impl Ledger {
    pub fn new(values: &[(u32, f64)], state: Option<Arc<[u8]>>) -> Self {
        Self {
            state,
            set: values.iter().copied().collect(),
            ..Self::default()
        }
    }
    /// The truth as it is now, with what is wrong with it.
    pub fn answer(&mut self) -> Truth {
        self.give();
        Truth {
            state: self.state.clone(),
            set: self.set.clone(),
            moves: self.moves.clone(),
            wrong: self.trouble.clone(),
        }
    }
    /// Somebody hears now of all that the plug-in has moved.
    fn give(&mut self) {
        for (_, own) in &mut self.moves {
            own.given.insert(own.to.to_bits());
        }
        if let Some(parted) = &mut self.parted {
            for (id, own) in &mut parted.kept.moves {
                let told = self.moves.iter().find(|m| m.0 == *id);
                own.given.extend(told.map(|m| m.1.to.to_bits()));
            }
        }
    }
    /// Says that to every open request up to this one.
    fn say(&mut self, upto: u64) {
        let open = self.requests.range(..=upto);
        let open = open.filter_map(|r| r.1.upgrade()).collect::<Vec<_>>();
        self.requests.retain(|n, _| *n > upto);
        if !open.is_empty() {
            let answer = Arc::new(self.answer());
            for slot in open {
                let _ = slot.answer.set(answer.clone());
            }
        }
    }
    /// Nobody plays it, and nobody is about to.
    pub fn is_idle(&self) -> bool {
        self.owner.is_none() && self.coming.is_none() && self.tries.is_empty()
    }
    /// If nobody will answer any more, the truth is the answer.
    fn settle(&mut self) {
        if self.is_idle() {
            if std::mem::take(&mut self.handing) && self.trouble.is_none() {
                let why = "the plug-in was not started again, so nobody knows its last settings";
                self.trouble = Some(why.into());
            }
            self.say(u64::MAX);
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
        // The new list says where they stand by now, and which of them only show that.
        self.shown.clear();
        let count = self.set.all().len();
        self.set = accepted(&self.knobs, self.set.all()).into_iter().collect();
        // Some may only show something by now.
        self.moves.retain_mut(|(id, own)| {
            let now = self.set.get(*id);
            // The new list can allow another value than the one it was moved to.
            own.to = now.unwrap_or(own.to);
            now.is_some()
        });
        count - self.set.all().len()
    }
    /// It gets other settings, and plays on with them. Whatever was asked until now is
    /// answered with those from before, and nothing that is said of them counts any more.
    pub fn lay(&mut self, state: Arc<[u8]>, values: &[(u32, f64)], knobs: Vec<Knob>) {
        self.say(u64::MAX);
        self.part();
        (self.trouble, self.regretted) = (None, None);
        self.before.clear();
        self.shown.clear();
        self.moves.clear();
        self.set = accepted(&knobs, values).into_iter().collect();
        self.knobs = Arc::new(knobs);
        self.first = self.last_edit();
        self.load = Some((state.clone(), self.first));
        self.log = self.set.all().iter().copied().collect();
        self.state = Some(state);
        self.version += 1;
        self.laid += 1;
        // Who is open still is asked behind that.
        self.sent = 0;
    }
    pub fn laid(&self) -> u64 {
        self.laid
    }
    /// What one that has these is to be given first, and from which edit on it goes on then.
    pub fn load(&self, laid: u64) -> Option<(Arc<[u8]>, u64)> {
        self.load.clone().filter(|_| laid != self.laid)
    }

    // Generations.

    /// This place is about to start one, or has given that up.
    pub fn tries(&mut self, place: u64) {
        self.tries.insert(place);
    }
    /// The same in one step with a request to the owner, if there is one, for its last word.
    pub fn prepare(&mut self, place: u64) -> Option<Arc<Slot>> {
        self.tries(place);
        self.owner.is_some().then(|| self.ask())
    }
    /// Whether anybody is there, or on the way, who will answer. If not, whoever prepares
    /// the next one would wait for itself.
    pub fn is_heard(&self) -> bool {
        self.owner.is_some() || self.coming.is_some()
    }
    pub fn rests(&mut self, place: u64) {
        self.tries.remove(&place);
        self.settle();
    }
    #[cfg(test)]
    pub fn owner(&self) -> Option<u64> {
        self.owner
    }
    /// This one is told to end. If it owns the insert its last word is still to come.
    pub fn close(&mut self, own: u64) {
        self.closing |= self.owner == Some(own);
        if let Some(parted) = self.parted(own) {
            parted.closing = true;
            self.back();
        }
    }
    fn parted(&mut self, own: u64) -> Option<&mut Parted> {
        self.parted.as_mut().filter(|p| p.own == own)
    }
    /// Without a successor the last owner has the last word, if it was told to end. One
    /// that goes on is replaced by another, see `is_orphan`.
    fn back(&mut self) {
        if self.owner.is_some() || self.coming.is_some() {
            return;
        }
        let Some(mut parted) = self.parted.take_if(|p| p.closing) else {
            return;
        };
        self.owner = (!parted.ended).then_some(parted.own);
        (self.closing, self.handing) = (true, false);
        let kept = &mut *parted.kept;
        std::mem::swap(&mut self.state, &mut kept.state);
        std::mem::swap(&mut self.set, &mut kept.set);
        std::mem::swap(&mut self.before, &mut kept.before);
        std::mem::swap(&mut self.shown, &mut kept.shown);
        std::mem::swap(&mut self.moves, &mut kept.moves);
        std::mem::swap(&mut self.knobs, &mut kept.knobs);
        std::mem::swap(&mut self.trouble, &mut kept.trouble);
        std::mem::swap(&mut self.regretted, &mut kept.regretted);
        self.version = kept.version;
        self.waste.push(*parted.kept);
    }
    /// Nothing that it said is needed any more.
    fn part(&mut self) {
        let parted = self.parted.take();
        self.waste.extend(parted.map(|p| *p.kept));
    }
    pub fn is_closing(&self) -> bool {
        self.closing && self.owner.is_some()
    }
    pub fn base(&self) -> Base {
        Base {
            generation: 0,
            state: self.state.clone(),
            version: self.version,
            edit: self.last_edit(),
            values: self.set.all().to_vec(),
            keyed: self.keyed,
            laid: self.laid,
        }
    }
    /// Whether this is still the truth.
    pub fn fits(&self, base: &Base) -> bool {
        (base.version, base.edit) == (self.version, self.last_edit())
    }
    /// The next generation, with the truth as it is. Whoever owned the insert does not
    /// any more. `silent` says why it was not heard to its end.
    pub fn reserve(&mut self, silent: Option<String>) -> Base {
        self.handing |= !self.plays.is_empty();
        if let Some(own) = self.owner.take() {
            let kept = Self {
                state: self.state.clone(),
                version: self.version,
                set: self.set.clone(),
                log: self.log.clone(),
                first: self.first,
                before: self.before.clone(),
                shown: self.shown.clone(),
                moves: self.moves.clone(),
                knobs: self.knobs.clone(),
                trouble: self.trouble.clone(),
                regretted: self.regretted.clone(),
                owner: Some(own),
                ..Self::default()
            };
            self.parted = Some(Parted {
                own,
                closing: self.closing,
                ended: false,
                kept: Box::new(kept),
            });
            if silent.is_some() {
                self.trouble = silent;
            }
        }
        self.top += 1;
        self.coming = Some(self.top);
        Base {
            generation: self.top,
            ..self.base()
        }
    }
    /// Whether this one owns it, or nobody else does.
    pub fn leads(&self, own: u64) -> bool {
        self.owner == Some(own) || !self.is_heard()
    }
    /// One that only plays beside the owner, with the truth as it is.
    pub fn beside(&mut self) -> Base {
        self.top += 1;
        Base {
            generation: self.top,
            ..self.base()
        }
    }
    /// It is `Stale`, and is prepared again with the truth as it is. Whoever was replaced
    /// meanwhile replaces nobody with that.
    pub fn again(&mut self, own: u64) -> Base {
        match self.coming == Some(own) {
            true => self.reserve(None),
            false => Base {
                generation: own,
                ..self.base()
            },
        }
    }
    /// It is ready, with these controls.
    pub fn heard(&mut self, base: &Base, knobs: Vec<Knob>) -> Heard {
        let own = base.generation;
        if !self.fits(base) {
            return Heard::Stale;
        }
        self.plays.insert(own);
        if self.coming != Some(own) {
            return Heard::Beside;
        }
        // It is asked all that is still open, whoever was asked before.
        (self.owner, self.coming, self.sent) = (Some(own), None, 0);
        (self.handing, self.closing) = (false, false);
        self.part();
        self.renew(knobs);
        if self.trouble.is_some() && self.trouble != self.regretted {
            self.regretted.clone_from(&self.trouble);
            self.regrets.extend(self.trouble.clone());
        }
        Heard::Owner
    }
    /// It was reserved, and never plays.
    pub fn abandon(&mut self, own: u64) {
        self.coming.take_if(|c| *c == own);
        self.back();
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
        if let Some(parted) = self.parted(own) {
            match last {
                Last::Said => parted.ended = true,
                Last::Silent(_) => self.part(),
            }
        }
        if self.owner.take_if(|o| *o == own).is_some()
            && let Last::Silent(why) = last
        {
            self.trouble = Some(why);
            self.handing = true;
        }
    }
    /// Whether this one, which was replaced, is the last that plays, so that nobody could
    /// say what changes from here on. Another is to be prepared in its place.
    pub fn is_orphan(&self, own: u64) -> bool {
        self.is_idle() && self.plays.last() == Some(&own)
    }
    /// The user knows, and goes on with what there is.
    pub fn accept(&mut self) {
        (self.trouble, self.regretted) = (None, None);
        if let Some(parted) = &mut self.parted {
            parted.kept.accept();
        }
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
            let parted = self.parted(own);
            let old = parted.and_then(|p| p.kept.saved(own, number, saved).1);
            return (false, old);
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
        if self.trouble.is_none() {
            self.regretted = None;
        }
        // It was asked for nothing beyond that.
        self.say(number.min(self.sent));
        (true, old)
    }
    pub fn rescanned(&mut self, own: u64, knobs: Vec<Knob>) {
        if self.owner == Some(own) {
            self.renew(knobs);
        } else if let Some(parted) = self.parted(own) {
            parted.kept.renew(knobs);
        }
    }
    /// The plug-in has moved a control. It had all edits up to `seen` by then, and those
    /// behind that are still on their way to it.
    pub fn moved(&mut self, own: u64, id: u32, value: f64, seen: u64) {
        if let Some(parted) = self.parted(own) {
            parted.kept.moved(own, id, value, seen);
        }
        let Some(knob) = self.knob(id).filter(|_| self.owner == Some(own)) else {
            return;
        };
        if knob.kind.shows {
            self.shown.insert(id, value);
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
        // Whoever was prepared before that does not have it.
        self.version += 1;
    }

    // Requests.

    pub fn ask(&mut self) -> Arc<Slot> {
        self.asked += 1;
        let slot = Arc::new(Slot {
            number: self.asked,
            answer: OnceLock::new(),
        });
        // Nobody waits for those any more.
        self.requests.retain(|_, r| r.strong_count() > 0);
        self.requests.insert(self.asked, Arc::downgrade(&slot));
        if self.is_idle() {
            self.say(self.asked);
        }
        slot
    }
    /// What the owner is to be asked next, once.
    pub fn next_for(&mut self, own: u64) -> Option<u64> {
        if self.owner != Some(own) {
            return None;
        }
        let mut open = self.requests.iter().rev();
        let number = *open.find(|r| r.1.strong_count() > 0)?.0;
        (number > self.sent).then(|| {
            self.sent = number;
            number
        })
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
            .or_else(|| self.shown.get(&id).copied())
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
        if let Some(parted) = &mut self.parted {
            let kept = &mut parted.kept;
            kept.know(id);
            kept.write(id, value);
            for (id, value) in accepted(&kept.knobs, &[(id, value)]) {
                kept.set.insert(id, value);
            }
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
        let any = put(kept, &self.moves, &self.set, self.state.as_ref());
        self.give();
        any
    }
}

/// The ledger for several threads.
#[derive(Default)]
pub(crate) struct Settings {
    ledger: Mutex<Ledger>,
    /// How many edits there were, for a look without the lock.
    edits: AtomicU64,
    /// The same for `Ledger::laid`.
    laid: AtomicU64,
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
    /// Reads or writes.
    pub fn with<T>(&self, work: impl FnOnce(&mut Ledger) -> T) -> T {
        let mut ledger = lock(&self.ledger);
        let made = work(&mut ledger);
        self.edits.store(ledger.last_edit(), Relaxed);
        self.laid.store(ledger.laid, Relaxed);
        let quiet = ledger.is_idle() && ledger.trouble.is_none();
        self.quiet.store(quiet, Relaxed);
        let waste = std::mem::take(&mut ledger.waste);
        drop(ledger);
        drop(waste);
        made
    }
    pub fn edits(&self) -> u64 {
        self.edits.load(Relaxed)
    }
    pub fn laid(&self) -> u64 {
        self.laid.load(Relaxed)
    }
    /// For what a helper says that has these settings, which may be those from before.
    pub fn heed(&self, laid: u64, work: impl FnOnce(&mut Ledger)) {
        self.with(|l| {
            if l.laid == laid {
                work(l);
            }
        });
    }
    pub fn is_quiet(&self) -> bool {
        self.quiet.load(Relaxed)
    }
    /// The state that a helper has said. They can be large, so equal ones are found and
    /// old ones dropped while nobody waits.
    pub fn saved(&self, own: u64, laid: u64, number: u64, saved: Saved) {
        let saved = match saved {
            Saved::State(new) => {
                let old = self.with(|l| l.state.clone());
                let same = old.filter(|old| *old == new);
                Saved::State(same.unwrap_or(new))
            }
            other => other,
        };
        let mut old = None;
        self.heed(laid, |l| old = l.saved(own, number, saved).1);
        drop(old);
    }
    /// None if it takes too long to ask.
    pub fn ask(&self, until: Instant) -> Option<Request> {
        Some(Request(lock_until(&self.ledger, until)?.ask()))
    }
    /// See `Ledger::prepare`.
    pub fn prepare(&self, place: u64) -> Option<Request> {
        self.with(|l| l.prepare(place)).map(Request)
    }
    /// The truth as it is, for whoever waits no longer. None if that takes too long.
    pub fn answer(&self, until: Instant) -> Option<Truth> {
        Some(lock_until(&self.ledger, until)?.answer())
    }
}
/// Somebody waits for the state of the owner. Neither that nor its end takes the lock.
#[derive(Clone, Debug)]
pub(crate) struct Request(Arc<Slot>);
impl Request {
    pub fn answer(&self) -> Option<&Arc<Truth>> {
        self.0.answer()
    }
    /// Waits for the answer, until then at most. `stop` can end that earlier. None if
    /// there is none by then.
    pub fn wait(&self, until: Instant, stop: &dyn Fn() -> Result<()>) -> Option<&Arc<Truth>> {
        loop {
            if stop().is_err() {
                return None;
            }
            let left = until.saturating_duration_since(Instant::now());
            if self.answer().is_some() || left.is_zero() {
                return self.answer();
            }
            std::thread::sleep(left.min(Duration::from_millis(2)));
        }
    }
}
/// How long the state of one that ends is waited for. The helper itself gives up a
/// little earlier, and says so.
pub(crate) const FAREWELL: Duration = Duration::from_millis(2500);

#[cfg(test)]
#[path = "settings_tests.rs"]
mod tests;
