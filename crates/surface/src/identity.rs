//! Which of several identical ports is which, also after one is unplugged.
use crate::keys::Found;
use std::collections::{BTreeMap, BTreeSet};

/// Ports as the system lists them: name and identifier.
type Listed = [Port];
pub(crate) type Port = (String, String);

/// What the ports are called, in every list. One keeps its name for as long as
/// it is there, whatever comes and goes. Identical ones are numbered.
#[derive(Default)]
pub(crate) struct Called {
    names: BTreeMap<Port, String>,
    /// When the newest list that was seen had been asked for.
    newest: u64,
}
impl Called {
    /// Names for a list, and whether it is the newest. Lists can overtake each
    /// other, and an old one does not know what has gone. It changes nothing.
    pub fn names(&mut self, asked: u64, listed: &Listed) -> (Vec<String>, bool) {
        let fresh = asked >= self.newest;
        if !fresh {
            let names = self.names.clone();
            return (Self { names, newest: 0 }.names(0, listed).0, false);
        }
        self.newest = asked;
        self.names.retain(|port, _| listed.contains(port));
        let names = listed.iter().map(|port| {
            if let Some(name) = self.names.get(port) {
                return name.clone();
            }
            let base = &port.0;
            let numbered = (2..).map(|n| format!("{base} #{n}"));
            let taken = |n: &String| self.names.values().any(|t| t == n);
            let mut all = std::iter::once(base.clone()).chain(numbered);
            let name = all.find(|n| !taken(n)).unwrap_or_default();
            self.names.insert(port.clone(), name.clone());
            name
        });
        (names.collect(), true)
    }
    /// The name under which a port was opened. Who had it takes the other.
    /// Does nothing for a port that has gone, whose name can be in use.
    pub fn rename(&mut self, port: &Port, name: &str) {
        let Some(before) = self.names.get_mut(port) else {
            return;
        };
        let before = std::mem::replace(before, name.into());
        let other = self
            .names
            .iter_mut()
            .find(|(p, n)| *p != port && *n == name);
        if let Some((_, other)) = other {
            *other = before;
        }
    }
}

/// The inputs of this computer: what they are called, and which are played.
/// Every list goes through here, whoever asked for it, so nothing is learned
/// from one half and not the other.
#[derive(Default)]
pub(crate) struct Inputs {
    pub called: Called,
    played: Identity,
    /// The newest list.
    latest: Vec<Port>,
}
impl Inputs {
    pub fn look(&mut self, asked: u64, listed: &Listed) -> (Vec<String>, bool) {
        let (names, fresh) = self.called.names(asked, listed);
        if fresh {
            self.played.observe(listed);
            self.latest = listed.to_vec();
        }
        (names, fresh)
    }
    /// The position of an input to play. Nothing if the list is out of date.
    pub fn open(
        &mut self,
        name: &str,
        asked: u64,
        listed: &Listed,
    ) -> Result<Option<usize>, String> {
        let (names, fresh) = self.look(asked, listed);
        if !fresh {
            return Ok(None);
        }
        // It can have been switched off since the list was asked for.
        if !self.played.expected.iter().any(|n| n == name) {
            return Err(format!("{name} is switched off"));
        }
        let at = self.played.locate(name, listed, &names)?;
        self.called.rename(&listed[at], name);
        Ok(Some(at))
    }
    pub fn play(&mut self, names: &[String], seen: &[Found], reused: bool) {
        self.played.expect(names, seen, reused);
        // One that came since the choice was shown is a twin too, even if the
        // chosen one has gone meanwhile.
        let mut all: Vec<Port> = seen.iter().map(|s| s.port.clone()).collect();
        all.extend(self.latest.iter().cloned());
        all.sort();
        all.dedup();
        self.played.meet(&all);
        self.played.observe(&self.latest);
    }
}

/// Remembers the port behind each name. Identical units are named "Desk",
/// "Desk #2" and so on, in the order they were first listed.
#[derive(Default)]
pub(crate) struct Identity {
    /// Names that will be opened.
    expected: Vec<String>,
    /// The port of each name. Its identifier can be out of date, and is empty
    /// for a lost unit whose old one proves nothing.
    bound: BTreeMap<String, Port>,
    /// Whether the system gives a freed identifier to the next device.
    reused: bool,
    /// Name and identifier of identical units that nobody set up. They never
    /// replace a lost one, also when they were gone for a while.
    spare: Vec<Port>,
    /// Most units of a name that were there at once.
    crowd: BTreeMap<String, usize>,
    /// For keyboards, the models of which several were there at once. One that
    /// comes back needs its old identifier, whatever else is there or not.
    twins: Option<BTreeSet<String>>,
}

/// The system's name and the number from 1.
fn split<'a>(name: &'a str, listed: &Listed) -> (&'a str, usize) {
    let whole = listed.iter().any(|(base, _)| base == name);
    let parts = name.rsplit_once(" #").filter(|_| !whole);
    let number = parts.and_then(|(base, n)| Some((base, n.parse().ok()?)));
    number.filter(|(_, n)| *n > 1).unwrap_or((name, 1))
}

impl Identity {
    pub fn new<'a>(expected: impl Iterator<Item = &'a str>, reused: bool) -> Self {
        Self {
            expected: expected.map(str::to_owned).collect(),
            bound: BTreeMap::new(),
            reused,
            spare: vec![],
            crowd: BTreeMap::new(),
            twins: None,
        }
    }
    /// Other names from now on. Those that stay keep their ports, and new ones
    /// mean the ports they were `seen` with. For keyboards, which are never
    /// found by elimination among identical ones.
    pub fn expect(&mut self, names: &[String], seen: &[Found], reused: bool) {
        self.reused = reused;
        let twins = self.twins.get_or_insert_default();
        self.bound.retain(|name, _| names.contains(name));
        for name in names.iter().filter(|n| !self.expected.contains(n)) {
            let Some(Found { port, .. }) = seen.iter().find(|s| s.name == *name) else {
                continue;
            };
            if !self.bound.values().any(|b| b.1 == port.1) {
                // The first of its model starts afresh.
                let base = &port.0;
                if !self.bound.values().any(|b| b.0 == *base) {
                    self.spare.retain(|s| s.0 != *base);
                    self.crowd.remove(base);
                    twins.remove(base);
                }
                self.spare.retain(|s| s != port);
                self.bound.insert(name.clone(), port.clone());
            }
        }
        self.expected = names.to_vec();
        // The others beside them were not chosen.
        let seen: Vec<_> = seen.iter().map(|s| s.port.clone()).collect();
        self.meet(&seen);
        self.mark(&seen);
    }
    fn meet(&mut self, listed: &Listed) {
        let several = |base: &&String| listed.iter().filter(|(b, _)| b == *base).count() > 1;
        if let Some(twins) = &mut self.twins {
            twins.extend(listed.iter().map(|(b, _)| b).filter(several).cloned());
        }
    }
    fn owner(&self, id: &str) -> Option<&str> {
        let owner = self.bound.iter().find(|(_, bound)| bound.1 == id);
        owner.map(|(name, _)| &**name)
    }
    fn forget(&mut self, listed: &Listed) {
        for port in self.bound.values_mut().filter(|_| self.reused) {
            // Another device can have it now, so the name counts too.
            if !listed.contains(port) {
                port.1.clear();
            }
        }
    }
    /// Looks at the ports while units are open. Once every unit of a name has
    /// its port, the others of that name are spare.
    pub fn observe(&mut self, listed: &Listed) {
        self.forget(listed);
        self.meet(listed);
        self.mark(listed);
    }
    fn mark(&mut self, listed: &Listed) {
        for (base, id) in listed {
            let here = |port: &Port| listed.iter().any(|(_, l)| *l == port.1);
            let twin = |n: &&String| split(n, listed).0 == base;
            let mut twins = self.expected.iter().filter(twin).peekable();
            // Of a name that nobody chose there is nothing to replace.
            let settled =
                twins.peek().is_some() && twins.all(|n| self.bound.get(n).is_some_and(here));
            let new = (base.clone(), id.clone());
            if settled && self.owner(id).is_none() && !self.spare.contains(&new) {
                self.spare.push(new);
            }
            if settled {
                let here = listed.iter().filter(|(b, _)| b == base).count();
                let most = self.crowd.entry(base.clone()).or_default();
                *most = here.max(*most);
            }
        }
    }
    #[cfg(test)]
    fn find(&mut self, name: &str, listed: &Listed) -> Result<usize, String> {
        self.locate(name, listed, &Called::default().names(0, listed).0)
    }
    /// The position of a port in the list, whose ports are `called` so. Refuses to guess between identical
    /// units, because the wrong one would move the wrong tracks.
    pub fn locate(
        &mut self,
        name: &str,
        listed: &Listed,
        called: &[String],
    ) -> Result<usize, String> {
        self.forget(listed);
        let known = |port: &Port| listed.iter().position(|(_, l)| *l == port.1);
        if let Some(at) = self.bound.get(name).and_then(known) {
            self.observe(listed);
            return Ok(at);
        }
        let base = split(name, listed).0;
        let present: Vec<&Port> = listed.iter().filter(|(b, _)| b == base).collect();
        let unknown = |port: &&Port| self.owner(&port.1).is_none() && !self.spare.contains(port);
        let free: Vec<&Port> = present.iter().copied().filter(unknown).collect();
        if free.is_empty() {
            return Err(format!("{name} is not connected"));
        }
        let had = |n: &String| split(n, listed).0 == base && self.bound.contains_key(n);
        if self.expected.iter().any(had) && self.twins.as_ref().is_some_and(|t| t.contains(base)) {
            return Err(format!(
                "{name} cannot be told from other {base} units. If it is connected, untick it, click OK and tick it again"
            ));
        }
        let mut twins: Vec<(usize, &String)> = self
            .expected
            .iter()
            .map(|n| (split(n, listed), n))
            .filter(|((b, _), _)| *b == base)
            .map(|((_, number), n)| (number, n))
            .collect();
        twins.sort();
        twins.dedup();
        let place = |name: &str| {
            let at = called.iter().position(|n| n == name)?;
            (listed[at].0 == base).then(|| listed[at].clone())
        };
        let places: Option<Vec<_>> = twins.iter().map(|(_, n)| place(n)).collect();
        // The numbers count the list only the first time. Later the list can
        // be in any order.
        let first = !twins.iter().any(|(_, n)| self.bound.contains_key(*n));
        // Those that have lost their port.
        let missing = |n: &&str| self.bound.get(*n).and_then(known).is_none();
        let missing: Vec<&str> = twins
            .iter()
            .map(|(_, n)| n.as_str())
            .filter(|n| missing(n))
            .collect();
        // While one of them is away, the one that came may be a spare.
        let whole = present.len() >= self.crowd.get(base).copied().unwrap_or(0);
        let fresh = first && free.len() == present.len();
        let port = if let (true, Some(places), Some(own)) = (fresh, places, place(name)) {
            let twins = twins.iter().map(|(_, n)| (*n).clone());
            let all: Vec<_> = twins.zip(places).collect();
            self.bound.extend(all);
            own
        } else if whole && !first && missing == [name] && free.len() == 1 {
            free[0].clone()
        } else if !first && missing.len() > 1 {
            return Err(format!(
                "{} look the same and were disconnected together, so {name} cannot be recognised. Choose their ports again",
                missing.join(" and ")
            ));
        } else {
            return Err(format!(
                "{name} cannot be told from the other {base} units. Connect all of them, or choose their ports again"
            ));
        };
        let at = known(&port).unwrap_or_default();
        self.bound.insert(name.to_owned(), port);
        self.observe(listed);
        Ok(at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn listed(ports: &[(&str, &str)]) -> Vec<(String, String)> {
        let own = |(name, id): &(&str, &str)| (name.to_string(), id.to_string());
        ports.iter().map(own).collect()
    }
    fn two() -> (Identity, Vec<(String, String)>) {
        let mut i = Identity::new(["Desk", "Desk #2"].into_iter(), false);
        let all = listed(&[("Desk", "20:0"), ("Other", "9:0"), ("Desk", "24:0")]);
        // The first line opens before the second is even asked for.
        assert_eq!(i.find("Desk", &all), Ok(0));
        assert_eq!(i.find("Desk #2", &all), Ok(2));
        (i, all)
    }
    #[test]
    fn a_survivor_is_not_taken_for_its_twin() {
        let (mut i, _) = two();
        let left = listed(&[("Desk", "24:0")]);
        assert!(i.find("Desk", &left).is_err());
        assert_eq!(i.find("Desk #2", &left), Ok(0));
        // It returns with a new number, listed after its twin.
        let back = listed(&[("Desk", "24:0"), ("Desk", "28:0")]);
        assert_eq!(i.find("Desk", &back), Ok(1));
    }
    #[test]
    fn it_does_not_guess() {
        // Both gone and one back: it could be either.
        let (mut i, _) = two();
        let one = listed(&[("Desk", "30:0")]);
        assert!(i.find("Desk", &one).unwrap_err().contains("look the same"));
        assert!(i.find("Desk #2", &one).is_err());
        let both = listed(&[("Desk", "30:0"), ("Desk", "31:0")]);
        assert!(i.find("Desk", &both).is_err() && i.find("Desk #2", &both).is_err());
        // A spare that was there all along is not the lost unit.
        let mut i = Identity::new(["Desk #2"].into_iter(), false);
        assert_eq!(i.find("Desk #2", &both), Ok(1));
        assert!(
            i.find("Desk #2", &one)
                .unwrap_err()
                .contains("not connected")
        );
        let back = listed(&[("Desk", "30:0"), ("Desk", "32:0")]);
        assert_eq!(i.find("Desk #2", &back), Ok(1));
        // Both gone, and one of them back.
        assert!(i.find("Desk #2", &one).is_err());
        assert!(i.find("Desk #2", &listed(&[("Desk", "50:0")])).is_err());
        let both = listed(&[("Desk", "50:0"), ("Desk", "51:0")]);
        assert!(i.find("Desk #2", &both).is_err());
        // Only the first is there, but the second was set up.
        let mut i = Identity::new(["Desk #2"].into_iter(), false);
        assert!(i.find("Desk #2", &one).is_err());
        // Nor is one that was plugged in later, while all was well.
        let (mut i, mut all) = two();
        all.push(("Desk".into(), "40:0".into()));
        i.observe(&all);
        all.remove(0);
        assert!(i.find("Desk", &all).unwrap_err().contains("not connected"));
        // All gone, and two of the three back.
        let part = listed(&[("Desk", "60:0"), ("Desk", "61:0")]);
        assert!(i.find("Desk", &part).is_err() && i.find("Desk #2", &part).is_err());
        // The same at the start.
        let mut i = Identity::new(["Desk", "Desk #2"].into_iter(), false);
        assert!(i.find("Desk", &one).is_err());
        // One lost, and a spare that nobody set up beside the new one.
        let (mut i, _) = two();
        let spare = listed(&[("Desk", "24:0"), ("Desk", "30:0"), ("Desk", "31:0")]);
        assert!(i.find("Desk", &spare).is_err());
    }
    #[test]
    fn units_that_return_together_are_not_numbered_again() {
        // The second came back first and is listed first.
        let (mut i, all) = two();
        i.observe(&[]);
        let back = listed(&[("Desk", "30:0"), ("Desk", "31:0")]);
        let error = i.find("Desk", &back).unwrap_err();
        assert!(
            error.starts_with("Desk and Desk #2 look the same"),
            "{error}"
        );
        assert!(error.ends_with("Choose their ports again"), "{error}");
        assert!(i.find("Desk #2", &back).is_err());
        // Identifiers that belong to a device for good settle it, in any order.
        let turned = listed(&[("Desk", "24:0"), ("Desk", "20:0")]);
        assert_eq!(i.find("Desk", &turned), Ok(1));
        assert_eq!(i.find("Desk #2", &turned), Ok(0));
        // Choosing again starts afresh.
        let mut i = Identity::new(["Desk", "Desk #2"].into_iter(), false);
        assert_eq!(i.find("Desk", &back), Ok(0));
        // Two of three, beside one that stayed.
        let mut i = Identity::new(["Desk", "Desk #2", "Desk #3"].into_iter(), false);
        let three = |a, b, c| listed(&[("Desk", a), ("Desk", b), ("Desk", c)]);
        assert_eq!(i.find("Desk", &three("1", "2", "3")), Ok(0));
        i.observe(&listed(&[("Desk", "2")]));
        let part = three("2", "8", "9");
        assert_eq!(i.find("Desk #2", &part), Ok(0));
        assert!(
            i.find("Desk", &part)
                .unwrap_err()
                .contains("Desk and Desk #3")
        );
        assert!(i.find("Desk #3", &part).is_err());
        // Where numbers are given out again, an old one proves nothing.
        let mut i = Identity::new(["Desk", "Desk #2"].into_iter(), true);
        assert_eq!(i.find("Desk", &all), Ok(0));
        i.observe(&[]);
        assert!(i.find("Desk", &all).is_err() && i.find("Desk #2", &all).is_err());
        // One alone is still found, under either number.
        let mut i = Identity::new(["Desk", "Desk #2"].into_iter(), true);
        assert_eq!(i.find("Desk", &all), Ok(0));
        i.observe(&listed(&[("Desk", "24:0")]));
        assert_eq!(i.find("Desk", &all), Ok(0));
    }
    fn seen(all: &[(&str, &str, &str)]) -> Vec<Found> {
        let own = |&(name, base, id): &(&str, &str, &str)| Found {
            name: name.into(),
            port: (base.into(), id.into()),
        };
        all.iter().map(own).collect()
    }
    #[test]
    fn a_choice_means_the_port_that_was_seen() {
        // Another device was there all along and is chosen later.
        let mut i = Identity::default();
        let all = listed(&[("Upper", "1"), ("Lower", "2")]);
        let names = seen(&[("Upper", "Upper", "1"), ("Lower", "Lower", "2")]);
        i.expect(&["Upper".into()], &names, true);
        assert_eq!(i.find("Upper", &all), Ok(0));
        i.expect(&["Upper".into(), "Lower".into()], &names, true);
        assert_eq!(i.find("Lower", &all), Ok(1));
        // So is a twin that was a spare until now, in another order.
        let mut i = Identity::default();
        let names = seen(&[("Desk", "Desk", "1"), ("Desk #2", "Desk", "2")]);
        i.expect(&["Desk #2".into()], &names, true);
        let turned = listed(&[("Desk", "2"), ("Desk", "1")]);
        assert_eq!(i.find("Desk #2", &turned), Ok(0));
        i.expect(&["Desk".into(), "Desk #2".into()], &names, true);
        assert_eq!(i.find("Desk", &turned), Ok(1));
    }
    #[test]
    fn an_unchosen_twin_never_steps_in() {
        let names = seen(&[("Desk", "Desk", "1"), ("Desk #2", "Desk", "2")]);
        let left = listed(&[("Desk", "2")]);
        // Gone before it was opened at all.
        let mut i = Identity::default();
        i.expect(&["Desk".into()], &names, true);
        assert!(i.find("Desk", &left).is_err());
        // Or right after that, when no list had been looked at since.
        let mut i = Identity::new(["Desk"].into_iter(), true);
        let both = listed(&[("Desk", "1"), ("Desk", "2")]);
        assert_eq!(i.find("Desk", &both), Ok(0));
        assert!(i.find("Desk", &left).is_err());
        let back = listed(&[("Desk", "2"), ("Desk", "3")]);
        assert_eq!(i.find("Desk", &back), Ok(1));
        // The twin came after the choice, and before the port was opened.
        let mut i = Identity::default();
        i.expect(&["Desk".into()], &names[..1], true);
        assert_eq!(i.find("Desk", &both), Ok(0));
        assert!(i.find("Desk", &left).is_err());
    }
    #[test]
    fn a_list_from_before_the_choice_changes_nothing() {
        let mut i = Inputs::default();
        let old = listed(&[("Upper", "1")]);
        let all = listed(&[("Upper", "1"), ("Desk", "2"), ("Desk", "3")]);
        i.look(2, &all);
        let names = seen(&[("Desk", "Desk", "2"), ("Desk #2", "Desk", "3")]);
        i.play(&["Desk".into(), "Desk #2".into()], &names, true);
        assert_eq!(i.open("Desk", 1, &old), Ok(None));
        i.look(1, &old);
        assert_eq!(i.open("Desk", 3, &all), Ok(Some(1)));
        assert_eq!(i.open("Desk #2", 4, &all), Ok(Some(2)));
    }
    #[test]
    fn a_twin_that_any_window_saw_is_a_spare() {
        let mut i = Inputs::default();
        let alone = listed(&[("Desk", "1")]);
        i.look(1, &alone);
        i.play(&["Desk".into()], &seen(&[("Desk", "Desk", "1")]), true);
        assert_eq!(i.open("Desk", 2, &alone), Ok(Some(0)));
        // Listed by a window between two checks of the keyboard.
        i.look(3, &listed(&[("Desk", "1"), ("Desk", "2")]));
        assert!(i.open("Desk", 4, &listed(&[("Desk", "2")])).is_err());
    }
    #[test]
    fn a_twin_that_came_before_ok_is_a_spare() {
        let shown = seen(&[("Desk", "Desk", "1")]);
        let both = listed(&[("Desk", "1"), ("Desk", "2")]);
        let twin = listed(&[("Desk", "2")]);
        // Also if the chosen one has gone before OK.
        for gone in [false, true] {
            let mut i = Inputs::default();
            i.look(1, &listed(&[("Desk", "1")]));
            i.look(2, &both);
            if gone {
                i.look(3, &twin);
            }
            i.play(&["Desk".into()], &shown, true);
            assert!(i.open("Desk", 4, &twin).is_err());
            // Its identifier was free for a moment, so it proves nothing.
            assert!(i.open("Desk", 5, &both).is_err());
        }
    }
    #[test]
    fn a_unit_left_out_is_a_spare_while_another_is_away() {
        let mut i = Inputs::default();
        let (a, b, c) = (("Desk", "1"), ("Desk", "2"), ("Desk", "3"));
        let both = seen(&[("Desk", "Desk", "1"), ("Desk #2", "Desk", "2")]);
        i.look(1, &listed(&[a, b]));
        i.play(&["Desk".into()], &both, false);
        // The first is unplugged, and a third comes before OK.
        i.look(2, &listed(&[b]));
        i.look(3, &listed(&[b, c]));
        i.play(&["Desk".into(), "Desk #2".into()], &both[1..], false);
        assert!(i.open("Desk #2", 4, &listed(&[a, c])).is_err());
        assert_eq!(i.open("Desk", 5, &listed(&[a, c])), Ok(Some(0)));
        assert_eq!(i.open("Desk #2", 6, &listed(&[c, b, a])), Ok(Some(1)));
    }
    #[test]
    fn a_third_unit_never_replaces_one_that_came_back_unnoticed() {
        let mut i = Inputs::default();
        let (b, back, c) = (("Desk", "2"), ("Desk", "4"), ("Desk", "3"));
        let both = seen(&[("Desk", "Desk", "1"), ("Desk #2", "Desk", "2")]);
        i.look(1, &listed(&[("Desk", "1"), b]));
        i.play(&["Desk".into()], &both, true);
        i.look(2, &listed(&[b]));
        i.look(3, &listed(&[b, back]));
        i.play(&["Desk".into(), "Desk #2".into()], &both[1..], true);
        for (n, now) in [&[b, back, c][..], &[b, c], &[b, back], &[c]]
            .iter()
            .enumerate()
        {
            let said = i.open("Desk", 4 + n as u64, &listed(now)).unwrap_err();
            assert!(said.contains("untick it, click OK"), "{said}");
        }
        // Until it is chosen again.
        let all = seen(&[("Desk #2", "Desk", "2"), ("Desk", "Desk", "4")]);
        i.look(8, &listed(&[b, back]));
        i.play(&["Desk #2".into()], &all, true);
        i.play(&["Desk".into(), "Desk #2".into()], &all, true);
        assert_eq!(i.open("Desk", 9, &listed(&[b, back])), Ok(Some(1)));
    }
    #[test]
    fn an_open_that_ends_after_switching_off_leaves_nothing() {
        let mut i = Inputs::default();
        let both = seen(&[("Desk", "Desk", "1"), ("Desk #2", "Desk", "2")]);
        i.look(1, &listed(&[("Desk", "1"), ("Desk", "2")]));
        i.play(&["Desk".into()], &both, true);
        let alone = listed(&[("Desk", "1")]);
        i.look(2, &alone);
        i.play(&[], &[], true);
        let said = i.open("Desk", 3, &alone).unwrap_err();
        assert_eq!(said, "Desk is switched off");
        i.play(&["Desk".into()], &both[..1], true);
        assert_eq!(i.open("Desk", 4, &alone), Ok(Some(0)));
        i.look(5, &[]);
        assert_eq!(i.open("Desk", 6, &listed(&[("Desk", "9")])), Ok(Some(0)));
    }
    #[test]
    fn a_port_that_has_gone_takes_no_name() {
        let mut c = Called::default();
        let both = listed(&[("Desk", "1"), ("Desk", "2")]);
        c.names(1, &both[..1]);
        assert_eq!(c.names(2, &both[1..]).0, ["Desk"]);
        c.rename(&both[0], "Desk");
        assert_eq!(c.names(3, &both).0, ["Desk #2", "Desk"]);
    }
    #[test]
    fn a_choice_of_one_alone_forgets_its_former_twin() {
        let mut i = Identity::default();
        let both = seen(&[("Desk", "Desk", "1"), ("Desk #2", "Desk", "2")]);
        i.expect(&["Desk".into()], &both, true);
        i.expect(&[], &[], true);
        i.expect(&["Desk".into()], &both[..1], true);
        assert_eq!(i.find("Desk", &listed(&[("Desk", "1")])), Ok(0));
        i.observe(&[]);
        assert_eq!(i.find("Desk", &listed(&[("Desk", "9")])), Ok(0));
    }
    #[test]
    fn a_new_device_does_not_inherit_a_name() {
        let mut i = Identity::new(["Upper"].into_iter(), true);
        assert_eq!(i.find("Upper", &listed(&[("Upper", "20:0")])), Ok(0));
        let other = listed(&[("Drums", "20:0")]);
        assert!(i.find("Upper", &other).is_err());
        i.observe(&other);
        let both = listed(&[("Drums", "20:0"), ("Upper", "24:0")]);
        assert_eq!(i.find("Upper", &both), Ok(1));
    }
    #[test]
    fn a_port_keeps_its_name_while_it_is_there() {
        let mut c = Called::default();
        let both = listed(&[("Desk", "1"), ("X", "5"), ("Desk", "2")]);
        assert_eq!(c.names(1, &both).0, ["Desk", "X", "Desk #2"]);
        let turned = listed(&[("Desk", "2"), ("Desk", "1")]);
        assert_eq!(c.names(2, &turned).0, ["Desk #2", "Desk"]);
        // The survivor does not take the name of the one that is gone.
        let left = listed(&[("Desk", "2")]);
        assert_eq!(c.names(3, &left).0, ["Desk #2"]);
        // A list from before that says nothing about now.
        assert_eq!(c.names(1, &both).0, ["Desk", "X", "Desk #2"]);
        assert!(!c.names(1, &both).1);
        // Not even that the first one is back.
        let three = listed(&[("Desk", "3"), ("Desk", "1"), ("Desk", "2")]);
        assert_eq!(c.names(4, &three).0, ["Desk", "Desk #3", "Desk #2"]);
        let back = listed(&[("Desk", "2"), ("Desk", "3")]);
        assert_eq!(
            c.names(5, &back),
            (vec!["Desk #2".into(), "Desk".into()], true)
        );
        c.rename(&back[0], "Desk");
        assert_eq!(c.names(6, &back).0, ["Desk", "Desk #2"]);
        // Names mean the same to who opens them.
        let mut i = Identity::new(["Desk"].into_iter(), true);
        let called = ["Desk #2".to_owned(), "Desk".to_owned()];
        assert_eq!(i.locate("Desk", &back, &called), Ok(1));
    }
    #[test]
    fn single_units_and_names_with_numbers_just_work() {
        let mut i = Identity::new(["Unit #2", "X"].into_iter(), false);
        let all = listed(&[("X", "1"), ("Unit #2", "2")]);
        assert_eq!(i.find("Unit #2", &all), Ok(1));
        assert_eq!(i.find("X", &all), Ok(0));
        assert_eq!(i.find("X", &listed(&[("X", "7")])), Ok(0));
        // A spare does not matter before anything is lost.
        let mut i = Identity::new(["Desk", "Desk #2"].into_iter(), false);
        let three = listed(&[("Desk", "1"), ("Desk", "2"), ("Desk", "3")]);
        assert_eq!(
            (i.find("Desk", &three), i.find("Desk #2", &three)),
            (Ok(0), Ok(1))
        );
        // Only the second of two is set up.
        let mut i = Identity::new(["Desk #2"].into_iter(), false);
        let all = listed(&[("Desk", "1"), ("Desk", "2")]);
        assert_eq!(i.find("Desk #2", &all), Ok(1));
        assert!(i.find("Gone", &all).is_err());
    }
}
