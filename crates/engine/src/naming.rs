//! Renaming tracks, one by one or in batches, and sorting them.
use super::*;
use regex::{Captures, Regex, escape};
use std::collections::BTreeSet;

/// Text of the names to replace. With `clear` nothing of the old name stays.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Replace {
    pub on: bool,
    pub find: String,
    pub with: String,
    pub clear: bool,
    pub regex: bool,
}
/// Characters to take off, or with `range` the ones to keep, from the first
/// to the last, where 1 is the character at the counted end.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
pub struct Shorten {
    pub on: bool,
    pub start: usize,
    pub end: usize,
    pub range: bool,
    pub from: usize,
    pub to: usize,
    pub from_end: bool,
}
impl Default for Shorten {
    fn default() -> Self {
        Self {
            on: false,
            start: 0,
            end: 0,
            range: false,
            from: 1,
            to: 1,
            from_end: false,
        }
    }
}
/// Text to add. `at` is the character that the inserted text comes behind.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Extend {
    pub on: bool,
    pub prefix: Option<String>,
    pub insert: Option<String>,
    pub at: usize,
    pub suffix: Option<String>,
}
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Spot {
    Beginning,
    #[default]
    End,
    Index,
}
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
pub struct Numbers {
    pub on: bool,
    pub spot: Spot,
    pub at: usize,
    pub start: u32,
    pub places: usize,
    pub step: u32,
    pub between: Option<char>,
    /// A to Z in place of 1 to 26, then AA.
    pub letters: bool,
}
impl Default for Numbers {
    fn default() -> Self {
        Self {
            on: false,
            spot: Spot::End,
            at: 0,
            start: 1,
            places: 1,
            step: 1,
            between: None,
            letters: false,
        }
    }
}
/// The steps of a batch rename, in the order they are applied.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq)]
pub struct BatchRename {
    pub replace: Replace,
    pub shorten: Shorten,
    pub extend: Extend,
    pub numbers: Numbers,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortBy {
    Name,
    Type,
    EditGroup,
    MixGroup,
}
const MAX_PLACES: usize = 32;

/// A piece of the text that takes the place of a match.
enum Part {
    Text(String),
    /// What the numbered group matched.
    Group(usize),
    /// Only if that group matched: `(?1text)`.
    When(usize, Vec<Part>),
}
fn number(text: &mut &str) -> Option<usize> {
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    let n = text[..digits].parse().ok()?;
    *text = &text[digits..];
    Some(n)
}
fn parts(text: &mut &str, depth: usize) -> Result<Vec<Part>> {
    let (mut out, mut plain) = (Vec::new(), String::new());
    loop {
        let mut next = None;
        if let Some(rest) = text.strip_prefix("(?") {
            *text = rest;
            let group = number(text).ok_or("type the number of a group after (?")?;
            if depth == 8 {
                return Err("too many conditions inside each other".into());
            }
            let inner = parts(text, depth + 1)?;
            *text = text.strip_prefix(')').ok_or("a condition has no )")?;
            next = Some(Part::When(group, inner));
        } else if let Some(mut rest) = text.strip_prefix(['\\', '$'])
            && let Some(group) = number(&mut rest)
        {
            *text = rest;
            next = Some(Part::Group(group));
        }
        if let Some(next) = next {
            out.push(Part::Text(std::mem::take(&mut plain)));
            out.push(next);
            continue;
        }
        if depth > 0 && text.starts_with(')') {
            break;
        }
        let rest = text.strip_prefix('\\').filter(|r| !r.is_empty());
        let rest = rest.unwrap_or(text);
        let Some(c) = rest.chars().next() else { break };
        plain.push(c);
        *text = &rest[c.len_utf8()..];
    }
    out.push(Part::Text(plain));
    Ok(out)
}
fn fill(parts: &[Part], found: &Captures, out: &mut String) {
    for part in parts {
        match part {
            Part::Text(text) => out.push_str(text),
            Part::Group(n) => out.push_str(found.get(*n).map_or("", |m| m.as_str())),
            Part::When(n, inner) if found.get(*n).is_some() => fill(inner, found, out),
            Part::When(..) => {}
        }
    }
}
/// The place in the text behind this many characters.
fn behind(text: &str, count: usize) -> usize {
    text.char_indices().nth(count).map_or(text.len(), |c| c.0)
}
fn letters(mut n: u64) -> String {
    let mut out = Vec::new();
    while n > 0 {
        n -= 1;
        out.push(char::from(b'A' + (n % 26) as u8));
        n /= 26;
    }
    out.iter().rev().collect()
}
impl Shorten {
    fn run(&self, name: &str) -> String {
        let count = name.chars().count();
        let (skip, stop) = match (self.range, self.from_end) {
            (false, _) => (self.start, count.saturating_sub(self.end)),
            (true, false) => (self.from.max(1) - 1, self.to),
            (true, true) => {
                let from = |n: usize| (count + 1).saturating_sub(n);
                (from(self.to).max(1) - 1, from(self.from))
            }
        };
        let kept = name.chars().take(stop).skip(skip);
        kept.collect()
    }
}
impl Numbers {
    fn run(&self, name: &mut String, n: usize) -> Result<()> {
        let n = u64::from(self.start) + u64::from(self.step) * n as u64;
        let text = match self.letters {
            true if n == 0 => return Err("letters start at 1".into()),
            true => letters(n),
            false => format!("{n:0places$}", places = self.places.min(MAX_PLACES)),
        };
        let between = self.between.map(String::from).unwrap_or_default();
        let (at, text) = match self.spot {
            Spot::Beginning => (0, format!("{text}{between}")),
            Spot::End => (name.len(), format!("{between}{text}")),
            Spot::Index => (behind(name, self.at), format!("{between}{text}{between}")),
        };
        name.insert_str(at, &text);
        Ok(())
    }
}
impl BatchRename {
    /// What these names turn into.
    pub fn run(&self, names: &[&str]) -> Result<Vec<String>> {
        let r = &self.replace;
        let search = match r.on && !r.clear && !r.find.is_empty() {
            true if r.regex => {
                let find = Regex::new(&r.find).map_err(|e| format!("Find: {e}"))?;
                Some((find, parts(&mut r.with.as_str(), 0)?))
            }
            true => Some((
                Regex::new(&escape(&r.find))?,
                vec![Part::Text(r.with.clone())],
            )),
            false => None,
        };
        let one = |(n, name): (usize, &&str)| {
            let mut name = match &search {
                _ if r.on && r.clear => r.with.clone(),
                Some((find, with)) => {
                    let new = |found: &Captures| {
                        let mut out = String::new();
                        fill(with, found, &mut out);
                        out
                    };
                    find.replace_all(name, new).into_owned()
                }
                None => (*name).to_owned(),
            };
            if self.shorten.on {
                name = self.shorten.run(&name);
            }
            let add = &self.extend;
            if add.on {
                // The index counts in the name as it is before anything is added.
                if let Some(text) = &add.insert {
                    name.insert_str(behind(&name, add.at), text);
                }
                name.insert_str(0, add.prefix.as_deref().unwrap_or_default());
                name.push_str(add.suffix.as_deref().unwrap_or_default());
            }
            if self.numbers.on {
                self.numbers.run(&mut name, n)?;
            }
            Ok(name.trim().to_owned())
        };
        names.iter().enumerate().map(one).collect()
    }
}

const SIDES: [&str; 2] = [" · L", " · R"];
impl Session {
    /// The other side of a pair whose names differ only in the side, and what
    /// the names share.
    fn twin(&self, i: usize) -> Option<(usize, &str)> {
        let name = &self.tracks.get(i)?.name;
        let own = SIDES.iter().position(|s| name.ends_with(s))?;
        let stem = name.strip_suffix(SIDES[own])?;
        let other = self.sides(i).into_iter().find(|&n| n != i)?;
        let same = self.tracks[other].name.strip_suffix(SIDES[1 - own]) == Some(stem);
        same.then_some((other, stem))
    }
    /// Give tracks other names, all at once. Outputs, sends and key inputs go
    /// on finding them, and the sides of a pair keep one name.
    pub fn rename_tracks(&mut self, names: &BTreeMap<usize, String>) -> Result<()> {
        let mut new = BTreeMap::new();
        for (&i, name) in names {
            let track = self.tracks.get(i).ok_or("unknown track")?;
            if self.is_aside(i) {
                return Err(format!("the playlist {} is not showing", track.name).into());
            }
            let name = name.trim();
            let Some((other, stem)) = self.twin(i) else {
                new.insert(i, name.to_owned());
                continue;
            };
            let own = &track.name[stem.len()..];
            let side = &self.tracks[other].name[stem.len()..];
            let stem = name.strip_suffix(own).unwrap_or(name).trim_end();
            if stem.is_empty() {
                return Err("type a track name".into());
            }
            for (n, side) in [(i, own), (other, side)] {
                let name = format!("{stem}{side}");
                if new.insert(n, name.clone()).is_some_and(|old| old != name) {
                    return Err("both sides of a pair take the same name".into());
                }
            }
        }
        new.retain(|&i, name| self.tracks[i].name != *name);
        let mut count = BTreeMap::<&str, usize>::new();
        for (i, t) in self.tracks.iter().enumerate() {
            *count.entry(new.get(&i).unwrap_or(&t.name)).or_default() += 1;
        }
        for (&i, name) in &new {
            let bus = self.tracks[i].routing.auxiliary;
            if name.is_empty() {
                return Err("type a track name".into());
            }
            let output = self.outputs.iter().any(|o| o.name == *name);
            let reserved = output || name.eq_ignore_ascii_case("master");
            if count[name.as_str()] > 1 || bus && reserved {
                return Err(format!("the name {name} is taken").into());
            }
        }
        let known = |bus: bool| {
            let own = new.iter().map(|(&i, name)| (&self.tracks[i], name));
            let own = own.filter(move |(t, _)| t.routing.auxiliary || !bus);
            let own = own.map(|(t, name)| (t.name.clone(), name.clone()));
            own.collect::<BTreeMap<_, _>>()
        };
        let (buses, keys) = (known(true), known(false));
        for t in &mut self.tracks {
            let sends = t.routing.sends.iter_mut().map(|s| &mut s.bus);
            let path = t.routing.master.iter_mut();
            let path = path.filter_map(|m| m.path.name_mut());
            let uses = t.routing.output.iter_mut().chain(path).chain(sends);
            let heard = t.inserts.iter_mut().filter_map(|i| i.key.as_mut());
            let uses = uses.map(|n| (n, &buses)).chain(heard.map(|n| (n, &keys)));
            for (name, new) in uses {
                if let Some(new) = new.get(name) {
                    name.clone_from(new);
                }
            }
        }
        self.carry_names(&keys);
        for (i, name) in new {
            self.tracks[i].name = name;
        }
        Ok(())
    }
    /// The sides of a pair count as one track.
    pub fn batch_rename_tracks(
        &mut self,
        tracks: &BTreeSet<usize>,
        how: &BatchRename,
    ) -> Result<()> {
        let mut own = BTreeMap::new();
        for &i in tracks {
            let track = self.tracks.get(i).ok_or("unknown track")?;
            match self.twin(i) {
                Some((other, _)) if own.contains_key(&other) => {}
                Some((_, stem)) => {
                    own.insert(i, stem);
                }
                None => {
                    own.insert(i, track.name.as_str());
                }
            }
        }
        if own.is_empty() {
            return Err("select a track first".into());
        }
        let names = how.run(&own.values().copied().collect::<Vec<_>>())?;
        let names = own.into_keys().zip(names).collect();
        self.rename_tracks(&names)
    }
    /// Put the tracks in order, each folder's own among themselves. Those that
    /// are alike keep their order. Returns the new place of every track.
    pub fn sort_tracks(&mut self, by: SortBy) -> Result<Vec<usize>> {
        let key = |t: &Track| {
            let group = |fits: fn(&Group) -> bool| {
                let mut own = t.props.groups.iter().copied();
                own.find(|&id| self.group(id).is_some_and(|g| fits(&g)))
            };
            match by {
                SortBy::Name => (0, t.name.to_lowercase()),
                SortBy::Type => (kind_rank(t.kind()), String::new()),
                SortBy::EditGroup => (group(|g| g.edit).unwrap_or(u8::MAX), String::new()),
                SortBy::MixGroup => (group(|g| g.mix).unwrap_or(u8::MAX), String::new()),
            }
        };
        // Takes and sides stay with the first of them.
        let mut heads = BTreeMap::new();
        let home = |(i, t): (usize, &Track)| match t.take {
            Some(take) => *heads.entry(take.group).or_insert(i),
            None => i,
        };
        let homes = self.tracks.iter().enumerate().map(home).collect::<Vec<_>>();
        let mut order = homes.iter().enumerate().collect::<Vec<_>>();
        order.sort_by_cached_key(|(_, home)| (key(&self.tracks[**home]), **home));
        let order = order.into_iter().map(|o| o.0).collect::<Vec<_>>();
        self.staged(|doc| {
            let before = doc.clone();
            doc.reorder(&order);
            let moved = doc.arrange();
            if doc.conductor() != before.conductor() {
                return Err(
                    "these MIDI tracks disagree on the tempo, meter or key, so they keep their order".into(),
                );
            }
            let mut places = vec![0; order.len()];
            for (now, was) in order.into_iter().enumerate() {
                places[was] = moved[now];
            }
            Ok(places)
        })
    }
}
fn kind_rank(kind: Kind) -> u8 {
    match kind {
        Kind::Folder => 0,
        Kind::RoutingFolder => 1,
        Kind::Audio => 2,
        Kind::Auxiliary => 3,
        Kind::Instrument => 4,
        Kind::Vca => 5,
        Kind::Master => 6,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(how: &BatchRename, names: &[&str]) -> Vec<String> {
        how.run(names).unwrap()
    }
    fn swap(find: &str, with: &str, regex: bool) -> BatchRename {
        let (find, with) = (find.into(), with.into());
        let replace = Replace {
            on: true,
            find,
            with,
            clear: false,
            regex,
        };
        BatchRename {
            replace,
            ..Default::default()
        }
    }
    #[test]
    fn text_is_found_as_typed_or_as_a_pattern() {
        assert_eq!(run(&swap("a.", "$1", false), &["a. ab"]), ["$1 ab"]);
        assert_eq!(run(&swap("", "x", false), &["ab"]), ["ab"]);
        let dups = swap(r"\.dup\d+", "", true);
        assert_eq!(run(&dups, &["Bass.dup12", "dup1"]), ["Bass", "dup1"]);
        let many = swap(
            "(Audio)|(VCA)|(Aux)",
            "(?1Aud)(?2Group Master)(?3Bus)",
            true,
        );
        let names = ["Audio 1", "VCA 2", "Aux 3", "Kick"];
        assert_eq!(
            run(&many, &names),
            ["Aud 1", "Group Master 2", "Bus 3", "Kick"]
        );
        let turn = swap(r"(\w+) (\w+)", r"\2 $1 (x) \(\\é", true);
        assert_eq!(run(&turn, &["ab cd"]), [r"cd ab (x) (\é"]);
        assert!(swap("(", "", true).run(&["a"]).is_err());
        assert!(swap("(a)", "(?1b", true).run(&["a"]).is_err());
        assert!(swap("a", "(?b)", true).run(&["a"]).is_err());
        assert!(swap("a", &"(?1".repeat(99), true).run(&["a"]).is_err());
    }
    #[test]
    fn names_are_cut_by_characters() {
        let cut = |s: Shorten| {
            let shorten = Shorten { on: true, ..s };
            let how = BatchRename {
                shorten,
                ..Default::default()
            };
            run(&how, &["äbcdef"]).remove(0)
        };
        let s = Shorten::default;
        assert_eq!(
            cut(Shorten {
                start: 1,
                end: 2,
                ..s()
            }),
            "bcd"
        );
        assert_eq!(
            cut(Shorten {
                start: 9,
                end: 9,
                ..s()
            }),
            ""
        );
        let range = |from, to, from_end| {
            cut(Shorten {
                range: true,
                from,
                to,
                from_end,
                ..s()
            })
        };
        assert_eq!(range(1, 3, false), "äbc");
        assert_eq!(range(2, 99, false), "bcdef");
        assert_eq!(range(1, 3, true), "def");
        assert_eq!(range(2, 99, true), "äbcde");
        assert_eq!(range(4, 2, false), "");
    }
    #[test]
    fn text_and_numbers_are_added_in_order() {
        let mut how = BatchRename {
            extend: Extend {
                on: true,
                prefix: Some("<".into()),
                insert: Some("-".into()),
                at: 1,
                suffix: Some(">".into()),
            },
            ..Default::default()
        };
        assert_eq!(run(&how, &["ab", ""]), ["<a-b>", "<->"]);
        how.extend.on = false;
        how.numbers = Numbers {
            on: true,
            start: 9,
            places: 3,
            step: 2,
            between: Some('_'),
            ..Default::default()
        };
        assert_eq!(run(&how, &["ab", "cd"]), ["ab_009", "cd_011"]);
        how.numbers.spot = Spot::Beginning;
        assert_eq!(run(&how, &["ab"]), ["009_ab"]);
        (how.numbers.spot, how.numbers.at) = (Spot::Index, 1);
        assert_eq!(run(&how, &["ab"]), ["a_009_b"]);
        (how.numbers.letters, how.numbers.start) = (true, 26);
        assert_eq!(run(&how, &["ab", "ab"]), ["a_Z_b", "a_AB_b"]);
        how.numbers.start = 0;
        assert!(how.run(&["ab"]).is_err());
        how.replace = Replace {
            on: true,
            clear: true,
            with: "Tom ".into(),
            ..Default::default()
        };
        how.numbers = Numbers {
            on: true,
            ..Default::default()
        };
        assert_eq!(run(&how, &["ab", "cd"]), ["Tom 1", "Tom 2"]);
    }
}
