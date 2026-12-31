//! The rules one by one, and then all of them in random orders of everything that can
//! happen. No process and no clock is needed for either.
use super::*;
use crate::wire::Kind;

/// A program that moves the level, and the level.
const PROGRAM: u32 = 20;
const LEVEL: u32 = 7;

fn knob(id: u32) -> Knob {
    Knob {
        id,
        name: "a".into(),
        group: String::new(),
        least: 0.,
        most: 8.,
        start: 4.,
        now: 4.,
        kind: Kind::default(),
    }
}
fn knobs() -> Vec<Knob> {
    vec![knob(LEVEL), knob(PROGRAM)]
}
fn state(n: u8) -> Saved {
    Saved::State([n].into())
}
fn has(own: &Ledger) -> Option<u8> {
    own.state.as_ref().map(|s| s[0])
}
fn opened() -> Ledger {
    let mut own = Ledger::default();
    own.open(knobs(), Some(state(1)));
    own
}
/// The next one that owns it, without anything in between.
fn next(own: &mut Ledger) -> u64 {
    let base = own.reserve(None);
    assert_eq!(own.heard(&base, knobs(), false), Heard::Owner);
    base.generation
}

#[test]
fn whoever_was_replaced_says_nothing_any_more() {
    let mut own = opened();
    let old = next(&mut own);
    // From the moment the next is reserved, long before it is heard.
    let base = own.reserve(None);
    assert!(!own.saved(old, 0, state(9)).0);
    own.moved(old, LEVEL, 0., u64::MAX);
    own.rescanned(old, vec![]);
    own.crash(old, "late");
    assert_eq!((has(&own), own.trouble()), (Some(1), None));
    assert_eq!((own.knobs.len(), own.value(LEVEL)), (2, Some(4.)));
    assert_eq!(own.heard(&base, knobs(), false), Heard::Owner);
    // Its successor ends, and it still plays. Nobody owns the insert then.
    let mut own = opened();
    let old = next(&mut own);
    let new = next(&mut own);
    own.saved(new, 0, state(2));
    own.gone(new, Last::Said);
    assert!(!own.saved(old, 0, state(9)).0);
    assert_eq!((own.owner(), has(&own)), (None, Some(2)));
    // It is to be replaced by one that has the truth.
    assert!(own.is_orphan(old) && !own.is_orphan(new));
    assert!(next(&mut own) > new && !own.is_orphan(old));
}
#[test]
fn a_helper_is_only_heard_with_the_truth() {
    let mut own = opened();
    let spare = own.base();
    assert!(own.fits(&spare));
    let base = own.reserve(None);
    own.edit(LEVEL, 1.).unwrap();
    assert!(!own.fits(&spare));
    assert_eq!(own.heard(&base, knobs(), false), Heard::Stale);
    assert_eq!(own.owner(), None);
    let base = own.reserve(None);
    assert_eq!(base.values, [(LEVEL, 1.)]);
    assert_eq!(own.heard(&base, knobs(), false), Heard::Owner);
    // One that was overtaken is heard, and that is all.
    let first = own.reserve(None);
    let second = own.reserve(None);
    assert_eq!(own.heard(&first, vec![], false), Heard::Beside);
    assert_eq!((own.owner(), own.knobs.len()), (None, 2));
    assert_eq!(own.heard(&second, knobs(), false), Heard::Owner);
}
#[test]
fn a_request_is_answered_by_the_owner_or_by_name() {
    let mut own = opened();
    let first = next(&mut own);
    let (a, b) = (own.ask(), own.ask());
    assert_eq!(own.next_for(first), Some(b));
    assert_eq!(own.next_for(first), None, "it is asked once");
    let late = own.ask();
    // What it says by itself answers nobody, and none that it was not asked.
    own.saved(first, 0, state(2));
    assert_eq!(own.outcome(a), None);
    own.saved(first, u64::MAX, Saved::Failed("full".into()));
    let full = Some("full".to_owned());
    assert_eq!(
        [a, b].map(|n| own.outcome(n).cloned()),
        [Some(full.clone()), Some(full)]
    );
    assert_eq!(own.outcome(late), None);
    // However much is asked later, it stays until somebody lets go of it.
    for _ in 0..500 {
        let n = own.ask();
        own.next_for(first);
        own.saved(first, n, state(3));
        own.release(n);
    }
    assert_eq!(own.outcome(a).unwrap().as_deref(), Some("full"));
    own.release(a);
    assert_eq!((own.outcome(a), own.requests.len()), (None, 2));
    // One that is replaced leaves its requests to the next, and says no more to them.
    let open = own.ask();
    own.next_for(first);
    let base = own.reserve(None);
    own.saved(first, open, state(9));
    assert_eq!((own.outcome(open), has(&own)), (None, Some(3)));
    own.heard(&base, knobs(), false);
    assert_eq!(own.outcome(open), Some(&None));
}
#[test]
fn an_end_without_a_last_answer_stays_named() {
    let mut own = opened();
    own.tries(1);
    let first = next(&mut own);
    own.rests(1);
    let open = own.ask();
    own.tries(1);
    own.crash(first, "it crashed");
    // It is started again, so this is not the answer yet.
    assert_eq!(own.outcome(open), None);
    own.rests(1);
    let crashed = Some("it crashed".to_owned());
    assert_eq!(own.outcome(open), Some(&crashed));
    for _ in 0..3 {
        let n = own.ask();
        assert_eq!(own.outcome(n), Some(&crashed));
    }
    // Nobody hears of it by accident, but the next one has what there is.
    next(&mut own);
    assert_eq!(own.trouble(), None);
    assert_eq!(own.take_regrets(), ["it crashed"]);
    let last = own.owner().unwrap();
    own.gone(last, Last::Silent("no answer".into()));
    own.accept();
    let n = own.ask();
    assert_eq!(own.outcome(n), Some(&None));
}
#[test]
fn everybody_who_reads_gets_what_the_plug_in_has_moved() {
    let mut own = opened();
    own.edit(LEVEL, 1.).unwrap();
    let first = next(&mut own);
    let with = |x: f64| Foreign {
        values: [(LEVEL, x)].into(),
        ..Foreign::default()
    };
    let [mut session, mut autosave, mut bounce] = [with(1.), with(1.), with(1.)];
    own.moved(first, LEVEL, 2., u64::MAX);
    assert!(own.note(&mut autosave) && own.note(&mut session));
    assert!(!own.note(&mut session), "it is no news twice");
    own.moved(first, LEVEL, 3., u64::MAX);
    own.saved(first, 0, state(5));
    own.gone(first, Last::Said);
    // One has heard of it before, one has not, and nobody plays it any more.
    for kept in [&mut session, &mut autosave, &mut bounce] {
        assert!(own.note(kept));
        assert_eq!(kept.values.all(), [(LEVEL, 3.)]);
        assert_eq!(kept.state.as_ref().unwrap().0[..], [5]);
    }
    // One that somebody has set to something else stays there.
    let mut other = with(0.5);
    own.note(&mut other);
    assert_eq!(other.values.all(), [(LEVEL, 0.5)]);
    own.edit(LEVEL, 0.25).unwrap();
    let mut before = with(1.);
    own.note(&mut before);
    assert_eq!(before.values.all(), [(LEVEL, 1.)]);
}
#[test]
fn a_session_is_replayed_from_the_first_that_differs() {
    let mut own = opened();
    own.edit(PROGRAM, 3.).unwrap();
    own.edit(LEVEL, 0.25).unwrap();
    let was = own.set.clone();
    let from = own.last_edit();
    own.edit(PROGRAM, 5.).unwrap();
    let to = own.last_edit();
    assert!(own.follow(&was));
    // The level is where it was, but the program has moved it.
    assert_eq!(own.since(to, 9).0, [(PROGRAM, 3.), (LEVEL, 0.25)]);
    assert_eq!(own.set, was);
    let last = own.last_edit();
    assert!(own.follow(&was) && own.last_edit() == last);
    // Only the last one differs.
    assert!(own.follow(&[(PROGRAM, 3.), (LEVEL, 1.)].into()));
    assert_eq!(own.since(last, 9).0, [(LEVEL, 1.)]);
    assert_eq!(
        own.since(from, 2),
        (vec![(PROGRAM, 5.), (PROGRAM, 3.)], from + 2)
    );
    // Behind too many it is where all stand, in their order.
    for n in 0..=EDITS {
        own.edit(LEVEL, (n % 2) as f64).unwrap();
    }
    let all = own.since(from, 2);
    assert_eq!(all, (vec![(PROGRAM, 3.), (LEVEL, 0.)], own.last_edit()));
}
#[test]
fn what_was_there_from_the_start_cannot_be_taken_back_with_edits() {
    let mut own = Ledger::new(&[(LEVEL, 1.)], Some([1].into()));
    own.open(knobs(), None);
    assert!(!own.follow(&Values::default()));
    // One that was set while it was open can.
    own.edit(PROGRAM, 1.).unwrap();
    assert!(own.follow(&[(LEVEL, 1.)].into()));
    assert_eq!(own.set.all(), [(PROGRAM, 4.), (LEVEL, 1.)]);
}
#[test]
fn waiting_has_an_end_whoever_has_the_lock() {
    let own = Arc::new(Settings::of(&[], None));
    let base = own.with(|l| l.reserve(None));
    own.with(|l| l.heard(&base, vec![], false));
    let request = own.ask(Instant::now()).unwrap();
    let held = lock(&own.ledger);
    let since = Instant::now();
    let until = since + Duration::from_millis(50);
    assert!(own.ask(until).is_none());
    assert!(request.wait(until, &|| Ok(())).is_err());
    assert!(since.elapsed() < Duration::from_millis(500));
    drop(held);
    let stop = || Err("stop".into());
    let told = request.wait(since + Duration::from_secs(60), &stop);
    assert_eq!(told.unwrap_err().to_string(), "stop");
}

// The model.

/// The plug-in as it sounds: a state that says all, a program that moves the level.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Sound {
    level: f64,
    program: f64,
}
impl Sound {
    fn of(bytes: &[u8]) -> Self {
        let at = |n: usize| f64::from_le_bytes(bytes[n..n + 8].try_into().unwrap());
        Self {
            level: at(0),
            program: at(8),
        }
    }
    fn bytes(self) -> Arc<[u8]> {
        [self.level.to_le_bytes(), self.program.to_le_bytes()]
            .concat()
            .into()
    }
    fn set(&mut self, (id, value): (u32, f64)) {
        match id {
            PROGRAM => (self.program, self.level) = (value, 8. - value),
            _ => self.level = value,
        }
    }
    /// How it sounds once it was opened with this.
    fn opened(state: &[u8], values: &[(u32, f64)]) -> Self {
        let mut own = Self::of(state);
        values.iter().for_each(|v| own.set(*v));
        own
    }
}
/// A helper as it really is, whatever anybody thinks of it.
#[derive(Clone, Debug)]
struct Helper {
    base: Base,
    sound: Sound,
    edit: u64,
    heard: Option<Heard>,
    closing: bool,
    /// It has changed in a way that only its state can tell, and has not said that.
    unsaid: bool,
    /// Requests that it has been sent and has not answered.
    owes: Option<u64>,
}
/// Throws dice that fall the same way each time.
struct Dice(u64);
impl Dice {
    fn throw(&mut self, sides: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % sides
    }
}
/// What the rules say must be so, in the simplest words, and nothing of how.
struct Rules {
    /// Whoever has ever been replaced.
    replaced: BTreeSet<u64>,
    /// What the last one that counted has said, or began with.
    truth: Arc<[u8]>,
    /// Somebody ended without a last word, and nothing has happened since that ends
    /// the trouble.
    broken: bool,
}
#[test]
fn whatever_happens_in_whatever_order_the_rules_hold() {
    let mut counts = BTreeMap::<&str, u32>::new();
    for seed in 0..3000 {
        play(seed, &mut counts);
    }
    // All of it has happened, and often.
    for what in [
        "owner",
        "sounds",
        "beside",
        "stale",
        "spare",
        "late reply",
        "crash",
        "silent end",
        "last word",
        "answered",
        "failed by name",
        "off",
        "moved",
        "undo",
        "capture",
        "orphan",
        "accepted",
    ] {
        assert!(
            counts.get(what).is_some_and(|n| *n > 200),
            "{what}: {counts:?}"
        );
    }
}
fn play(seed: u64, counts: &mut BTreeMap<&'static str, u32>) {
    let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) + 1);
    let first = Sound {
        level: 4.,
        program: 4.,
    };
    let mut own = Ledger::default();
    own.open(knobs(), Some(Saved::State(first.bytes())));
    let mut rules = Rules {
        replaced: BTreeSet::new(),
        truth: first.bytes(),
        broken: false,
    };
    let mut helpers = BTreeMap::<u64, Helper>::new();
    let mut spare: Option<Base> = Some(own.base());
    let mut requests = BTreeMap::<u64, Option<Option<String>>>::new();
    // The open session, steps to undo, and copies that others write.
    let mut session = Foreign::default();
    own.note(&mut session);
    let mut steps = vec![session.clone()];
    let mut copies: Vec<Foreign> = vec![];
    let mut count = |what| *counts.entry(what).or_default() += 1;
    let mut tries = false;

    for step in 0..120 {
        let before = (
            own.state.clone(),
            own.knobs.clone(),
            own.trouble.clone(),
            own.set.clone(),
        );
        let (owner, top) = (own.owner(), own.top);
        // Who speaks in this step, if somebody does.
        let mut speaker = None;
        let pick = |dice: &mut Dice, all: &BTreeMap<u64, Helper>| {
            let n = dice.throw(all.len().max(1) as u64) as usize;
            all.keys().nth(n).copied()
        };
        match dice.throw(20) {
            // Another is to play: with a spare, or after the last word of the owner.
            0..=2 => {
                let silent = owner.is_some() && dice.throw(3) == 0;
                let base = own.reserve(silent.then(|| "silent".into()));
                rules.replaced.extend(owner);
                rules.replaced.extend(helpers.keys());
                rules.broken |= silent;
                let ready = spare.take().filter(|s| own.fits(s));
                if ready.is_some() {
                    count("spare");
                }
                let sound = Sound::opened(base.state.as_ref().unwrap(), &base.values);
                let edit = base.edit;
                helpers.insert(
                    base.generation,
                    Helper {
                        base,
                        sound,
                        edit,
                        heard: None,
                        closing: false,
                        unsaid: false,
                        owes: None,
                    },
                );
            }
            3..=5 => {
                let waits = helpers.iter().filter(|h| h.1.heard.is_none());
                let waits = waits.map(|h| *h.0).collect::<Vec<_>>();
                if waits.is_empty() {
                    continue;
                }
                let n = waits[dice.throw(waits.len() as u64) as usize];
                let helper = &helpers[&n];
                let fits = own.fits(&helper.base);
                let heard = own.heard(&helper.base, knobs(), false);
                let late = rules.replaced.contains(&n);
                match heard {
                    Heard::Owner => {
                        count("owner");
                        assert!(fits && !late);
                        rules.broken = false;
                    }
                    Heard::Beside => {
                        count("beside");
                        assert!(late);
                    }
                    Heard::Stale => {
                        count("stale");
                        assert!(!fits && !late);
                        own.abandon(n);
                        helpers.remove(&n);
                        rules.replaced.insert(n);
                    }
                }
                if let Some(helper) = helpers.get_mut(&n) {
                    helper.heard = Some(heard);
                }
            }
            // The plug-in changes by itself, and says so now or later.
            6 | 7 => {
                let Some(n) = pick(&mut dice, &helpers) else {
                    continue;
                };
                let helper = helpers.get_mut(&n).unwrap();
                if helper.heard.is_none() {
                    continue;
                }
                let value = dice.throw(17) as f64 / 2.;
                helper.sound.level = value;
                helper.unsaid |= own.set.is_empty();
                speaker = Some(n);
                own.moved(n, LEVEL, value, helper.edit);
                count("moved");
            }
            // It says its state, by itself or because it was asked.
            8..=10 => {
                let Some(n) = pick(&mut dice, &helpers) else {
                    continue;
                };
                let helper = helpers.get_mut(&n).unwrap();
                if helper.heard.is_none() {
                    continue;
                }
                speaker = Some(n);
                let number = helper.owes.take().unwrap_or(0);
                let fails = dice.throw(5) == 0;
                let saved = match fails {
                    true => Saved::Failed("full".into()),
                    false => Saved::State(helper.sound.bytes()),
                };
                let counts_now = own.owner() == Some(n);
                let (taken, _) = own.saved(n, number, saved);
                assert_eq!(taken, counts_now);
                if !taken {
                    count("late reply");
                } else if fails {
                    rules.broken = true;
                } else {
                    (rules.truth, rules.broken) = (helper.sound.bytes(), false);
                    helper.unsaid = false;
                }
            }
            11 => {
                let Some(n) = pick(&mut dice, &helpers) else {
                    continue;
                };
                let helper = helpers.remove(&n).unwrap();
                match (helper.heard, helper.closing) {
                    (None, _) => own.abandon(n),
                    (_, false) => {
                        count("crash");
                        own.crash(n, "crash");
                        rules.broken |= owner == Some(n);
                        // Its place tries again, or gives it up.
                        tries = dice.throw(2) == 0;
                        match tries {
                            true => own.tries(1),
                            false => {
                                count("off");
                                own.rests(1);
                            }
                        }
                    }
                    (_, true) => {
                        let said = dice.throw(2) == 0;
                        if said {
                            count("last word");
                            speaker = Some(n);
                            if own.saved(n, own.sent, Saved::State(helper.sound.bytes())).0 {
                                (rules.truth, rules.broken) = (helper.sound.bytes(), false);
                            }
                            own.gone(n, Last::Said);
                        } else {
                            count("silent end");
                            own.gone(n, Last::Silent("silent".into()));
                            rules.broken |= owner == Some(n);
                        }
                    }
                }
                rules.replaced.insert(n);
            }
            12 => {
                if let Some(n) = pick(&mut dice, &helpers) {
                    let helper = helpers.get_mut(&n).unwrap();
                    helper.closing = helper.heard.is_some();
                }
                if std::mem::take(&mut tries) {
                    own.rests(1);
                }
            }
            13 | 14 => {
                let n = own.ask();
                requests.insert(n, None);
                if let Some(owner) = own.owner()
                    && let Some(number) = own.next_for(owner)
                {
                    helpers.get_mut(&owner).unwrap().owes = Some(number);
                }
            }
            // An edit, and undo or redo to any step there ever was.
            15 | 16 => {
                let id = [LEVEL, PROGRAM][dice.throw(2) as usize];
                if let Some(value) = own.value(id) {
                    session.values.found(id, value);
                    steps.push(session.clone());
                }
                session.values.insert(id, dice.throw(17) as f64 / 2.);
                assert!(own.follow(&session.values));
                steps.push(session.clone());
            }
            17 => {
                count("undo");
                let n = dice.throw(steps.len() as u64) as usize;
                let mut step = steps[n].clone();
                own.note(&mut step);
                for (id, value) in own.absent(&step.values).unwrap() {
                    step.values.found(id, value);
                }
                assert!(own.follow(&step.values));
                session = step;
            }
            18 => match dice.throw(3) {
                0 if own.trouble().is_some() => {
                    count("accepted");
                    own.accept();
                    rules.broken = false;
                }
                1 => spare = Some(own.base()),
                _ => copies.push(session.clone()),
            },
            _ => {
                if let Some(orphan) = helpers.keys().copied().find(|n| own.is_orphan(*n)) {
                    count("orphan");
                    assert!(own.owner().is_none() && rules.replaced.contains(&orphan));
                }
                own.take_regrets();
            }
        }
        // Edits reach every helper that is heard, sooner or later.
        for helper in helpers.values_mut().filter(|h| h.heard.is_some()) {
            if dice.throw(2) == 0 {
                let (new, end) = own.since(helper.edit, 3);
                new.into_iter().for_each(|v| helper.sound.set(v));
                helper.edit = end;
            }
        }
        // 1. Numbers only go up, and who was replaced owns nothing and says nothing.
        assert!(own.top >= top, "{seed} {step}");
        if let Some(now) = own.owner() {
            assert!(!rules.replaced.contains(&now), "{seed} {step}");
            assert!(owner.is_none_or(|old| now >= old), "{seed} {step}");
        }
        if let Some(n) = speaker
            && owner != Some(n)
        {
            let after = (
                own.state.clone(),
                own.knobs.clone(),
                own.trouble.clone(),
                own.set.clone(),
            );
            assert_eq!(after, before, "{seed} {step}");
        }
        // The truth is what the last one that counted has said.
        assert_eq!(own.state.as_deref(), Some(&*rules.truth), "{seed} {step}");
        // 4. Trouble is there exactly as long as somebody's last word is missing.
        assert_eq!(own.trouble().is_some(), rules.broken, "{seed} {step}");
        // 2. Results stay, and none stays open once nobody can answer.
        for (n, seen) in &mut requests {
            let now = own.outcome(*n).cloned();
            if seen.is_some() {
                assert_eq!(*seen, now, "{seed} {step}");
            } else if let Some(now) = &now {
                count(if now.is_none() {
                    "answered"
                } else {
                    "failed by name"
                });
                // Whatever it says is so at this moment.
                assert_eq!(now.is_some(), own.trouble().is_some(), "{seed} {step}");
            }
            assert!(now.is_some() || !own.is_idle(), "{seed} {step}");
            *seen = now;
        }
        if dice.throw(4) == 0
            && let Some((n, _)) = requests.pop_first()
        {
            own.release(n);
        }
        // 3. Everybody who reads has all of it, and reading takes nothing away.
        own.note(&mut session);
        for copy in &mut copies {
            count("capture");
            let mut twice = copy.clone();
            own.note(copy);
            own.note(&mut twice);
            assert_eq!(*copy, twice);
            assert_eq!(copy.state.as_ref().map(|s| &*s.0), own.state.as_deref());
        }
        copies.truncate(3);
        assert_eq!(session.values, own.set, "{seed} {step}");
        // 5 and 6. A helper that has all edits and has not changed by itself sounds as
        // one that is opened from the file would.
        let file = Sound::opened(own.state.as_ref().unwrap(), session.values.all());
        if let Some(helper) = own.owner().and_then(|n| helpers.get(&n)) {
            let mut sound = helper.sound;
            own.since(helper.edit, usize::MAX)
                .0
                .into_iter()
                .for_each(|v| sound.set(v));
            if !helper.unsaid {
                count("sounds");
                assert_eq!(sound, file, "{seed} {step}");
            }
        }
    }
}
