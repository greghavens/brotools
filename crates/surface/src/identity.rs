//! Which of several identical ports is which, also after one is unplugged.
use std::collections::BTreeMap;

/// Ports as the system lists them: name and identifier.
type Listed = [(String, String)];

/// Remembers the port behind each name. Identical units are named "Desk",
/// "Desk #2" and so on, in the order they were first listed.
#[derive(Default)]
pub(crate) struct Identity {
    /// Names that will be opened.
    expected: Vec<String>,
    /// Name and identifier. An identifier can be out of date.
    bound: BTreeMap<String, String>,
    /// Name and identifier of identical units that nobody set up. They never
    /// replace a lost one, also when they were gone for a while.
    spare: Vec<(String, String)>,
    /// Most units of a name that were there at once.
    crowd: BTreeMap<String, usize>,
}

/// The system's name and the number from 1.
fn split<'a>(name: &'a str, listed: &Listed) -> (&'a str, usize) {
    let whole = listed.iter().any(|(base, _)| base == name);
    let parts = name.rsplit_once(" #").filter(|_| !whole);
    let number = parts.and_then(|(base, n)| Some((base, n.parse().ok()?)));
    number.filter(|(_, n)| *n > 1).unwrap_or((name, 1))
}

impl Identity {
    pub fn new<'a>(expected: impl Iterator<Item = &'a str>) -> Self {
        Self {
            expected: expected.map(str::to_owned).collect(),
            bound: BTreeMap::new(),
            spare: vec![],
            crowd: BTreeMap::new(),
        }
    }
    fn owner(&self, id: &str) -> Option<&str> {
        let owner = self.bound.iter().find(|(_, bound)| *bound == id);
        owner.map(|(name, _)| &**name)
    }
    /// Names for a list to choose from. Ports in use keep theirs.
    pub fn names(&self, listed: &Listed) -> Vec<String> {
        let kept: Vec<_> = listed.iter().map(|(_, id)| self.owner(id)).collect();
        let mut names: Vec<String> = vec![];
        for ((base, _), kept_name) in listed.iter().zip(&kept) {
            let free = |n: &String| !names.contains(n) && !kept.contains(&Some(&**n));
            let numbered = (2..).map(|n| format!("{base} #{n}"));
            let mut all = std::iter::once(base.clone()).chain(numbered);
            let name = match kept_name {
                Some(name) => (*name).to_owned(),
                None => all.find(free).unwrap_or_default(),
            };
            names.push(name);
        }
        names
    }
    /// Looks at the ports while units are open. Once every unit of a name has
    /// its port, the others of that name are spare.
    pub fn observe(&mut self, listed: &Listed) {
        for (base, id) in listed {
            let here = |id: &String| listed.iter().any(|(_, l)| l == id);
            let twin = |n: &&String| split(n, listed).0 == base;
            let mut twins = self.expected.iter().filter(twin);
            let settled = twins.all(|n| self.bound.get(n).is_some_and(here));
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
    /// The position of a port in the list. Refuses to guess between identical
    /// units, because the wrong one would move the wrong tracks.
    pub fn find(&mut self, name: &str, listed: &Listed) -> Result<usize, String> {
        let known = |id: &String| listed.iter().position(|(_, l)| l == id);
        if let Some(at) = self.bound.get(name).and_then(known) {
            return Ok(at);
        }
        let (base, number) = split(name, listed);
        let same = |(b, _): &&(String, String)| b == base;
        let present: Vec<&String> = listed.iter().filter(same).map(|(_, id)| id).collect();
        let spare = |id: &String| self.spare.iter().any(|(_, s)| s == id);
        let free: Vec<&String> = present
            .iter()
            .copied()
            .filter(|id| self.owner(id).is_none() && !spare(id))
            .collect();
        if free.is_empty() {
            return Err(format!("{name} is not connected"));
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
        let highest = twins.last().map_or(number, |(n, _)| *n);
        // Those that still have no port, or have lost it.
        let missing = |n: &String| self.bound.get(n).and_then(known).is_none();
        let missing: Vec<_> = twins.iter().filter(|(_, n)| missing(n)).collect();
        // While one of them is away, the one that came may be a spare.
        let whole = present.len() >= self.crowd.get(base).copied().unwrap_or(0);
        let id = if whole && free.len() == present.len() && free.len() >= highest {
            // Nobody has one, so the numbers count the list as they did when
            // the names were chosen.
            for (number, twin) in &twins {
                let id = free[number - 1].clone();
                self.bound.insert((*twin).clone(), id);
            }
            free[number - 1].clone()
        } else if whole && self.bound.contains_key(name) && missing.len() == free.len() {
            let rank = missing.iter().position(|(_, n)| *n == name);
            free[rank.ok_or_else(|| format!("{name} was not expected"))?].clone()
        } else {
            return Err(format!(
                "{name} cannot be told from the other {base} units. Connect all of them, or choose their ports again"
            ));
        };
        let at = known(&id).unwrap_or_default();
        self.bound.insert(name.to_owned(), id);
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
        let mut i = Identity::new(["Desk", "Desk #2"].into_iter());
        let all = listed(&[("Desk", "20:0"), ("Other", "9:0"), ("Desk", "24:0")]);
        assert_eq!(i.names(&all), ["Desk", "Other", "Desk #2"]);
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
        assert_eq!(i.names(&left), ["Desk #2"]);
        // It returns with a new number, listed after its twin.
        let back = listed(&[("Desk", "24:0"), ("Desk", "28:0")]);
        assert_eq!(i.find("Desk", &back), Ok(1));
        assert_eq!(i.names(&back), ["Desk #2", "Desk"]);
    }
    #[test]
    fn it_does_not_guess() {
        // Both gone and one back: it could be either.
        let (mut i, _) = two();
        let one = listed(&[("Desk", "30:0")]);
        assert!(i.find("Desk", &one).unwrap_err().contains("cannot be told"));
        assert!(i.find("Desk #2", &one).is_err());
        let both = listed(&[("Desk", "30:0"), ("Desk", "31:0")]);
        assert_eq!(i.find("Desk #2", &both), Ok(1));
        assert_eq!(i.find("Desk", &both), Ok(0));
        // A spare that was there all along is not the lost unit.
        let mut i = Identity::new(["Desk #2"].into_iter());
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
        assert_eq!(i.find("Desk #2", &both), Ok(1));
        // Only the first is there, but the second was set up.
        let mut i = Identity::new(["Desk #2"].into_iter());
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
        let mut i = Identity::new(["Desk", "Desk #2"].into_iter());
        assert!(i.find("Desk", &one).is_err());
        // One lost, and a spare that nobody set up beside the new one.
        let (mut i, _) = two();
        let spare = listed(&[("Desk", "24:0"), ("Desk", "30:0"), ("Desk", "31:0")]);
        assert!(i.find("Desk", &spare).is_err());
    }
    #[test]
    fn single_units_and_names_with_numbers_just_work() {
        let mut i = Identity::new(["Unit #2", "X"].into_iter());
        let all = listed(&[("X", "1"), ("Unit #2", "2")]);
        assert_eq!(i.find("Unit #2", &all), Ok(1));
        assert_eq!(i.find("X", &all), Ok(0));
        assert_eq!(i.find("X", &listed(&[("X", "7")])), Ok(0));
        // A spare does not matter before anything is lost.
        let mut i = Identity::new(["Desk", "Desk #2"].into_iter());
        let three = listed(&[("Desk", "1"), ("Desk", "2"), ("Desk", "3")]);
        assert_eq!(
            (i.find("Desk", &three), i.find("Desk #2", &three)),
            (Ok(0), Ok(1))
        );
        // Only the second of two is set up.
        let mut i = Identity::new(["Desk #2"].into_iter());
        let all = listed(&[("Desk", "1"), ("Desk", "2")]);
        assert_eq!(i.find("Desk #2", &all), Ok(1));
        assert!(i.find("Gone", &all).is_err());
    }
}
