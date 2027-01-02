//! Which input is which keyboard. A wrong one would play into a recording, so
//! nothing is guessed among identical units.
use crate::{
    identity::{Called, Port, split},
    keys::Found,
};
use std::collections::{BTreeMap, BTreeSet};

/// The inputs of this computer: what they are called, and which are played.
/// Every list goes through here, whoever asked for it, in the order in which
/// they were made.
#[derive(Default)]
pub(crate) struct Inputs {
    pub called: Called,
    /// The newest list, and the number of the list since which each of its
    /// ports has been there.
    latest: BTreeMap<Port, u64>,
    /// The names to play and the port of each. A name from the settings has
    /// none until it is opened. The identifier of one that has gone is empty
    /// if another device can get it.
    wanted: BTreeMap<String, Option<Port>>,
    /// Models of which several were there at once, and the number of the last
    /// list that had them.
    twins: BTreeMap<String, u64>,
    newest: u64,
    /// Whether the system gives a freed identifier to the next device.
    reused: bool,
}
impl Inputs {
    /// Takes a new list and names its ports.
    pub fn look(&mut self, listed: &[Port]) -> Vec<String> {
        self.newest += 1;
        let before = std::mem::take(&mut self.latest);
        let since = |p: &Port| before.get(p).copied().unwrap_or(self.newest);
        self.latest = listed.iter().map(|p| (p.clone(), since(p))).collect();
        self.meet(listed);
        self.forget();
        self.called.names(listed)
    }
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    pub fn departed(&mut self, ids: &BTreeSet<String>) {
        self.latest.retain(|p, _| {
            #[cfg(target_os = "windows")]
            let id = &p.1.to_ascii_lowercase();
            #[cfg(not(target_os = "windows"))]
            let id = &p.1;
            !ids.contains(id)
        });
    }
    /// The number of the list since which a port has been there.
    pub fn since(&self, port: &Port) -> Option<u64> {
        self.latest.get(port).copied()
    }
    /// The same for a window to choose from.
    pub fn found(&mut self, listed: &[Port]) -> Vec<Found> {
        let names = self.look(listed);
        let all = names.into_iter().zip(listed);
        all.map(|(name, port)| Found {
            name,
            port: port.clone(),
            since: self.since(port).unwrap_or_default(),
            asked: self.newest,
        })
        .collect()
    }
    fn meet<'a>(&mut self, there: impl IntoIterator<Item = &'a Port>) {
        let mut once = BTreeSet::new();
        for (model, _) in there {
            if !once.insert(model) {
                self.twins.insert(model.clone(), self.newest);
            }
        }
    }
    fn forget(&mut self) {
        for port in self.wanted.values_mut().flatten() {
            if self.reused && !self.latest.contains_key(port) {
                port.1.clear();
            }
        }
    }
    fn owned(&self, port: &Port) -> bool {
        self.wanted.values().flatten().any(|p| p == port)
    }
    /// The names to play from now on. Those that stay keep their ports, and new
    /// ones mean the ports they were `seen` with.
    pub fn play(&mut self, names: &[String], seen: &[Found], reused: bool) {
        self.reused = reused;
        self.wanted.retain(|name, _| names.contains(name));
        for name in names {
            if self.wanted.contains_key(name) {
                continue;
            }
            let port = seen.iter().find(|f| f.name == *name).map(|f| {
                let model = &f.port.0;
                let mut port = f.port.clone();
                // It may have gone since, and another have its identifier.
                let same = !reused || self.since(&port) == Some(f.since);
                if !same || self.owned(&port) {
                    port.1.clear();
                }
                // The first of its model starts afresh with the window's list.
                let first = !self.wanted.values().flatten().any(|p| p.0 == *model);
                if first && self.twins.get(model).is_some_and(|last| *last < f.asked) {
                    self.twins.remove(model);
                }
                port
            });
            self.wanted.insert(name.clone(), port);
        }
        // One that came after the window's list is a twin too, even if the
        // chosen one has gone meanwhile.
        let shown = seen.iter().map(|f| f.port.clone());
        let all: BTreeSet<Port> = shown.chain(self.latest.keys().cloned()).collect();
        self.meet(&all);
    }
    /// The position of an input to play.
    pub fn open(&mut self, name: &str, listed: &[Port]) -> Result<usize, String> {
        let names = self.look(listed);
        // It can have been switched off meanwhile.
        let Some(port) = self.wanted.get(name) else {
            return Err(format!("{name} is switched off"));
        };
        let at = match port {
            Some(port) => self.returned(name, port, listed)?,
            None => self.restored(name, &names, listed)?,
        };
        self.wanted.insert(name.into(), Some(listed[at].clone()));
        self.called.rename(&listed[at], name);
        Ok(at)
    }
    /// One that has had a port: by its identifier, or because there has never
    /// been more than one of its model.
    fn returned(&self, name: &str, port: &Port, listed: &[Port]) -> Result<usize, String> {
        if let Some(at) = listed.iter().position(|p| p == port) {
            return Ok(at);
        }
        let model = &port.0;
        let free = |p: &Port| p.0 == *model && !self.owned(p);
        let at = listed.iter().position(free).ok_or_else(|| gone(name))?;
        match self.twins.contains_key(model) {
            true => Err(unsure(name, model)),
            false => Ok(at),
        }
    }
    /// One from the settings, which know only names. Those of a model are given
    /// their ports together, or their numbers would mean nothing.
    fn restored(
        &mut self,
        name: &str,
        called: &[String],
        listed: &[Port],
    ) -> Result<usize, String> {
        let place = |n: &str| called.iter().position(|c| c == n);
        let at = place(name).filter(|at| !self.owned(&listed[*at]));
        let at = at.ok_or_else(|| gone(name))?;
        let model = &listed[at].0;
        if self.wanted.values().flatten().any(|p| p.0 == *model) {
            return Err(unsure(name, model));
        }
        // A name that has a port keeps it, whatever it looks like.
        let twin = |(n, p): &(&String, &Option<Port>)| p.is_none() && split(n, listed).0 == model;
        let twins = self.wanted.iter().filter(twin);
        let twins: Vec<_> = twins.map(|(n, _)| n.clone()).collect();
        let places: Option<Vec<_>> = twins.iter().map(|n| place(n)).collect();
        let ours = |at: &usize| listed[*at].0 == *model;
        let places = places.filter(|all| all.iter().all(ours));
        let places = places.ok_or_else(|| {
            format!("{name} cannot be told from other {model} units. Connect all of them")
        })?;
        for (name, at) in twins.into_iter().zip(places) {
            self.wanted.insert(name, Some(listed[at].clone()));
        }
        Ok(at)
    }
}
fn gone(name: &str) -> String {
    format!("{name} is not connected")
}
fn unsure(name: &str, model: &str) -> String {
    format!(
        "{name} cannot be told from other {model} units. If it is connected, untick it, click OK and tick it again"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct Rig(Inputs);
    type Ports<'a> = &'a [(&'a str, &'a str)];
    fn listed(ports: Ports) -> Vec<Port> {
        let own = |(name, id): &(&str, &str)| (name.to_string(), id.to_string());
        ports.iter().map(own).collect()
    }
    impl Rig {
        fn see(&mut self, ports: Ports) -> Vec<Found> {
            self.0.found(&listed(ports))
        }
        fn play(&mut self, names: &[&str], seen: &[Found]) {
            let names: Vec<_> = names.iter().map(|n| n.to_string()).collect();
            self.0.play(&names, seen, true);
        }
        /// The identifier of the port that is opened, or why there is none.
        fn open<'a>(&mut self, name: &str, ports: Ports<'a>) -> Result<&'a str, String> {
            Ok(ports[self.0.open(name, &listed(ports))?].1)
        }
    }
    const A: (&str, &str) = ("Desk", "1");
    const B: (&str, &str) = ("Desk", "2");
    const C: (&str, &str) = ("Desk", "3");
    fn untick<T: std::fmt::Debug>(got: Result<T, String>) {
        let said = got.unwrap_err();
        assert!(said.contains("untick it, click OK"), "{said}");
    }

    #[test]
    fn a_choice_means_the_port_that_was_seen() {
        let mut r = Rig::default();
        let all = [("Upper", "1"), ("Lower", "2")];
        let seen = r.see(&all);
        r.play(&["Upper"], &seen);
        assert_eq!(r.open("Upper", &all), Ok("1"));
        r.play(&["Upper", "Lower"], &seen);
        assert_eq!(r.open("Lower", &all), Ok("2"));
        // So does a twin, in any order.
        let mut r = Rig::default();
        let seen = r.see(&[A, B]);
        r.play(&["Desk #2"], &seen);
        assert_eq!(r.open("Desk #2", &[B, A]), Ok("2"));
        r.play(&["Desk", "Desk #2"], &seen);
        assert_eq!(r.open("Desk", &[B, A]), Ok("1"));
    }
    #[test]
    fn a_single_one_comes_back_by_itself() {
        let mut r = Rig::default();
        let seen = r.see(&[A, ("X", "5")]);
        r.play(&["Desk"], &seen);
        assert_eq!(r.open("Desk", &[A]), Ok("1"));
        assert_eq!(r.open("Desk", &[]).unwrap_err(), "Desk is not connected");
        // Another device has its identifier now.
        assert!(r.open("Desk", &[("X", "1")]).is_err());
        assert_eq!(r.open("Desk", &[("X", "1"), B]), Ok("2"));
    }
    #[test]
    fn a_twin_never_steps_in() {
        // Seen beside it in the window, by a check, or by nobody but the list
        // that opened it.
        for seen_by in 0..4 {
            let mut r = Rig::default();
            let seen = r.see(if seen_by == 0 { &[A, B] } else { &[A] });
            if seen_by == 1 {
                // Even if the chosen one had gone before OK.
                r.see(&[A, B]);
                r.see(&[B]);
            }
            r.play(&["Desk"], &seen);
            if seen_by == 2 {
                r.see(&[A, B]);
            }
            if seen_by == 3 {
                assert_eq!(r.open("Desk", &[B, A]), Ok("1"));
            }
            untick(r.open("Desk", &[B]));
            untick(r.open("Desk", &[B, C]));
            untick(r.open("Desk", &[C]));
        }
        // It came between two lists that never had both, or for a moment.
        for came in [&[&[B][..]][..], &[&[A, B], &[A]]] {
            let mut r = Rig::default();
            let seen = r.see(&[A]);
            came.iter().for_each(|ports| _ = r.see(ports));
            r.play(&["Desk"], &seen);
            r.see(&[]);
            untick(r.open("Desk", &[B]));
        }
    }
    #[test]
    fn a_choice_from_an_old_window_does_not_trust_an_identifier() {
        let mut r = Rig::default();
        let seen = r.see(&[A, B]);
        r.play(&["Desk"], &seen);
        let seen = r.see(&[A, B]);
        r.see(&[A]);
        // Another unit has the port that the window showed.
        r.see(&[A, B]);
        r.play(&["Desk", "Desk #2"], &seen);
        untick(r.open("Desk #2", &[A, B]));
        assert_eq!(r.open("Desk", &[A, B]), Ok("1"));
        let seen = r.see(&[A, B]);
        r.play(&["Desk"], &seen);
        r.play(&["Desk", "Desk #2"], &seen);
        assert_eq!(r.open("Desk #2", &[A, B]), Ok("2"));
    }
    #[test]
    fn a_number_belongs_to_the_model_and_not_to_the_name() {
        let mut r = Rig::default();
        let seen = r.see(&[A, B]);
        r.play(&["Desk #2"], &seen);
        assert_eq!(r.open("Desk #2", &[A, B]), Ok("2"));
        let other = ("Desk #2", "9");
        r.see(&[A]);
        untick(r.open("Desk #2", &[A, other]));
        let said = r.open("Desk #2", &[other]).unwrap_err();
        assert_eq!(said, "Desk #2 is not connected");
    }
    #[test]
    fn it_can_always_be_chosen_again() {
        let mut r = Rig::default();
        let seen = r.see(&[A, B]);
        r.play(&["Desk"], &seen);
        r.see(&[]);
        // Alone, with the identifier that the other one had.
        untick(r.open("Desk", &[B]));
        r.play(&[], &[]);
        let seen = r.see(&[B]);
        assert_eq!(seen[0].name, "Desk");
        r.play(&["Desk"], &seen);
        assert_eq!(r.open("Desk", &[B]), Ok("2"));
        // It is the only one now, so it comes back by itself.
        r.see(&[]);
        assert_eq!(r.open("Desk", &[C]), Ok("3"));
    }
    #[test]
    fn an_open_after_switching_off_changes_nothing() {
        let mut r = Rig::default();
        let seen = r.see(&[A, B]);
        r.play(&["Desk"], &seen);
        assert_eq!(r.open("Desk", &[A, B]), Ok("1"));
        r.play(&[], &[]);
        assert_eq!(r.open("Desk", &[A]).unwrap_err(), "Desk is switched off");
        let seen = r.see(&[A]);
        r.play(&["Desk"], &seen);
        assert_eq!(r.open("Desk", &[A]), Ok("1"));
    }
    #[test]
    fn names_from_the_settings_need_all_their_units() {
        let mut r = Rig::default();
        r.play(&["Desk", "Desk #2", "Unit #2"], &[]);
        let unit = ("Unit #2", "7");
        assert_eq!(r.open("Unit #2", &[unit]), Ok("7"));
        let said = r.open("Desk", &[A]).unwrap_err();
        assert!(said.ends_with("Connect all of them"), "{said}");
        assert!(r.open("Desk #2", &[A]).is_err());
        assert_eq!(r.open("Desk #2", &[A, unit, B]), Ok("2"));
        assert_eq!(r.open("Desk", &[A, unit, B]), Ok("1"));
        assert_eq!(r.open("Desk", &[B]).unwrap_err(), "Desk is not connected");
        untick(r.open("Desk", &[B, C]));
        // Only the second was chosen.
        let mut r = Rig::default();
        r.play(&["Desk #2"], &[]);
        assert!(r.open("Desk #2", &[A]).is_err());
        assert_eq!(r.open("Desk #2", &[A, B]), Ok("2"));
    }
    #[test]
    fn a_name_that_has_a_port_keeps_it_when_others_are_restored() {
        let mut r = Rig::default();
        r.play(&["Desk", "Desk #2"], &[]);
        let own = ("Desk #2", "9");
        assert_eq!(r.open("Desk #2", &[own]), Ok("9"));
        r.see(&[]);
        assert_eq!(r.open("Desk", &[A, B]), Ok("1"));
        assert!(r.open("Desk #2", &[A, B]).is_err());
        assert_eq!(r.open("Desk #2", &[A, B, own]), Ok("9"));
    }
    #[test]
    fn a_port_that_was_away_is_there_since_later() {
        let mut r = Rig::default();
        let port = |p: (&str, &str)| (p.0.to_owned(), p.1.to_owned());
        r.see(&[A, B]);
        r.see(&[B, A]);
        assert_eq!(r.0.since(&port(B)), Some(1));
        r.see(&[A]);
        assert_eq!(r.0.since(&port(B)), None);
        r.see(&[A, B]);
        assert_eq!(
            (r.0.since(&port(A)), r.0.since(&port(B))),
            (Some(1), Some(4))
        );
    }
    #[test]
    fn stable_identifiers_are_proof_enough() {
        let mut i = Inputs::default();
        let both = listed(&[A, B]);
        let seen = i.found(&both);
        i.play(&["Desk".into(), "Desk #2".into()], &seen, false);
        i.look(&[]);
        assert_eq!(i.open("Desk #2", &both[1..]), Ok(0));
        assert!(i.open("Desk", &both[1..]).is_err());
        assert_eq!(i.open("Desk", &listed(&[B, C, A])), Ok(2));
    }

    /// Units come and go and get each other's identifiers, and windows are old
    /// when OK is clicked. Whatever is opened is the unit that
    /// was ticked, unless there never was a second one of its model.
    #[test]
    fn no_order_of_events_opens_another_unit() {
        const MODELS: [&str; 3] = ["Desk", "Keys", "Keys #2"];
        #[derive(Clone)]
        struct Unit {
            number: u64,
            port: Port,
        }
        struct Ticked {
            unit: u64,
            model: String,
            /// Two of its model were there at once since the window's list.
            twins: bool,
        }
        let (mut opened, mut refused, mut replaced) = (0, 0, 0);
        for seed in 0..3000_u64 {
            let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
            let mut random = |n: usize| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state % n as u64) as usize
            };
            let mut r = Rig::default();
            let mut there: Vec<Unit> = vec![];
            let mut ticked: BTreeMap<String, Ticked> = BTreeMap::new();
            // What a window shows, the units behind it, and the models of which
            // two were there at some time since.
            let mut window: (Vec<Found>, Vec<Unit>, BTreeSet<String>) = Default::default();
            let mut number = 0;
            for _ in 0..60 {
                match random(7) {
                    0 | 1 if there.len() < 5 => {
                        // The lowest free identifier, as ALSA does it.
                        let id = (1..).map(|n| n.to_string());
                        let id = id.filter(|id| there.iter().all(|u| u.port.1 != *id));
                        let port = (MODELS[random(3)].to_owned(), id.take(1).collect());
                        number += 1;
                        there.insert(random(there.len() + 1), Unit { number, port });
                    }
                    2 | 3 if !there.is_empty() => _ = there.remove(random(there.len())),
                    4 => {
                        let ports: Vec<_> = there.iter().map(|u| u.port.clone()).collect();
                        window = (r.0.found(&ports), there.clone(), BTreeSet::new());
                    }
                    5 => {
                        // OK, with one more ticked or one less.
                        let mut names: Vec<_> = ticked.keys().cloned().collect();
                        let pick = random(4);
                        if pick < window.0.len() && !names.contains(&window.0[pick].name) {
                            let (name, unit) = (&window.0[pick].name, &window.1[pick]);
                            names.push(name.clone());
                            let model = unit.port.0.clone();
                            let of = |u: &&Unit| u.port.0 == model;
                            let shown = window.1.iter().filter(of).count() > 1;
                            let twins = shown || window.2.contains(&model);
                            let unit = unit.number;
                            ticked.insert(name.clone(), Ticked { unit, model, twins });
                        } else if !names.is_empty() {
                            let gone = names.swap_remove(random(names.len()));
                            ticked.remove(&gone);
                        }
                        r.0.play(&names, &window.0, true);
                    }
                    _ => {}
                }
                // The check of every open keyboard sees each change.
                let ports: Vec<_> = there.iter().map(|u| u.port.clone()).collect();
                r.0.look(&ports);
                for model in MODELS {
                    if there.iter().filter(|u| u.port.0 == model).count() > 1 {
                        window.2.insert(model.into());
                        let same = |t: &&mut Ticked| t.model == model;
                        ticked
                            .values_mut()
                            .filter(same)
                            .for_each(|t| t.twins = true);
                    }
                }
                let names: Vec<_> = ticked.keys().cloned().collect();
                let mut taken = BTreeSet::new();
                for name in names {
                    let Ok(at) = r.0.open(&name, &ports) else {
                        refused += 1;
                        continue;
                    };
                    let unit = &there[at];
                    assert!(taken.insert(unit.number), "{seed}: {name} is a second one");
                    let own = ticked.get_mut(&name).unwrap();
                    assert_eq!(unit.port.0, own.model, "{seed}: {name}");
                    opened += 1;
                    if own.unit != unit.number {
                        assert!(!own.twins, "{seed}: {name} is another unit");
                        own.unit = unit.number;
                        replaced += 1;
                    }
                }
            }
        }
        assert!(opened > 10_000 && refused > 10_000 && replaced > 100);
    }
}
