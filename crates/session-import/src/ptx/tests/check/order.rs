//! What each track has in every list of the session, by its identifier. A new
//! order may change where that is, and nothing else.
use super::source::{Source, Span, blocks};
use std::collections::BTreeMap;

type Id = [u8; 8];
pub struct Tracks {
    pub order: Vec<Id>,
    pub parents: BTreeMap<Id, Id>,
    pub instruments: Vec<Id>,
    /// Rows of MIDI inputs, and of the MIDI tracks they should belong to.
    pub inputs: (usize, usize),
    /// The numbers next to the tracks.
    pub numbers: Vec<u32>,
    /// The numbers they have in window layouts.
    pub layouts: Vec<Vec<usize>>,
    pub facts: BTreeMap<Id, Vec<(&'static str, Vec<u8>)>>,
}

const MARK: [u8; 4] = [0x2a, 0, 0, 0];

fn number(d: &[u8], at: usize, size: usize) -> usize {
    let bytes = d[at..at + size].iter().rev();
    bytes.fold(0, |n, &b| n << 8 | usize::from(b))
}
fn first_id(d: &[u8], (a, z): Span) -> (Id, usize) {
    let at = (a..z - 11).find(|&n| d[n..n + 4] == MARK).unwrap() + 4;
    (d[at..at + 8].try_into().unwrap(), at + 8)
}
/// Every block that lies in blocks of these kinds.
fn along(d: &[u8], inside: Span, path: &[u16]) -> Vec<Span> {
    let own = blocks(d, inside).into_iter();
    let own = own.filter(|b| b.0 == path[0]).map(|b| b.1);
    match &path[1..] {
        [] => own.collect(),
        rest => own.flat_map(|span| along(d, span, rest)).collect(),
    }
}

/// The row of an audio track, and its playlists in place of their numbers.
fn add_audio(s: &Source, id: Id, (a, z): Span, add: &mut impl FnMut(&'static str, Id, Span)) {
    let d = &s.d;
    let at = a + 4 + number(d, a, 4) + 1;
    let count = number(d, at, 4);
    let lists = s.kids(s.top(0x1054).unwrap(), 0x1052);
    add("audio", id, (a, at + 4));
    let end = at + 4 + 2 * count;
    let again = end + 4 + 4 + 8 + 7;
    add("audio", id, (end, again));
    for n in 0..count {
        let list = number(d, at + 4 + 2 * n, 2);
        add("playlist", id, lists[list]);
        if again < z {
            assert_eq!(number(d, again + 4 * n, 4), list);
        }
    }
    if again < z {
        add("audio", id, (again + 4 * count, z));
    }
}

pub fn tracks(raw: &[u8]) -> Tracks {
    let s = Source::new(raw);
    let d = &s.d;
    let list = s.top(0x2519).unwrap();
    let rows = s.kids(list, 0x251a);
    let count = rows.len() / 2;
    let mut facts = BTreeMap::<Id, Vec<(&'static str, Vec<u8>)>>::new();
    let mut order = Vec::new();
    let mut numbers = Vec::new();
    let mut plain = |what, (a, z): Span, id: Id, end: usize| {
        numbers.push(number(d, end, 2) as u32);
        let rest = [&d[a..end], &d[end + 2..z]].concat();
        facts.entry(id).or_default().push((what, rest));
    };
    // The short list, whose entries end with a number of three bytes.
    let mut at = list.0 + 20;
    for _ in 0..count {
        let (id, end) = first_id(d, (at + 6 + number(d, at + 2, 4), rows[0].0));
        plain("short", (at, end + 3), id, end);
        order.push(id);
        at = end + 3;
    }
    assert_eq!(at, rows[0].0 - 9);
    for (n, &row) in rows.iter().enumerate() {
        let (id, end) = first_id(d, (row.0 + 6 + number(d, row.0 + 2, 4), row.1));
        plain(["first", "second"][n / count], row, id, end);
        assert_eq!(id, order[n % count], "row {n}");
    }
    assert!((0..3 * count).all(|n| numbers[n] == numbers[n % count]));
    numbers.truncate(count);
    let mut add = |what, id: Id, (a, z): Span| {
        facts.get_mut(&id).unwrap().push((what, d[a..z].to_vec()));
    };
    if let Some(list) = s.top(0x2107) {
        for (row, id) in s.kids(list, 0x210b).into_iter().zip(&order) {
            assert_eq!(first_id(d, row).0, *id);
            add("all", *id, row);
        }
    }
    let strips = blocks(d, s.top(0x2624).unwrap());
    assert_eq!(strips.len(), count);
    let mut kinds = BTreeMap::<u16, Vec<Id>>::new();
    for ((kind, strip), id) in strips.into_iter().zip(&order) {
        assert_eq!(first_id(d, strip).0, *id);
        add("strip", *id, strip);
        kinds.entry(kind).or_default().push(*id);
    }
    // Rows that belong to nobody for certain are not held against a track.
    let clear = s.top(0x2004).map_or(0, |t| s.kids(t, 0x2005).len())
        == s.top(0x1058).map_or(0, |t| s.kids(t, 0x1057).len());
    for (what, kind, table, row) in [
        ("audio", 0x261c, 0x1015, 0x1014),
        ("midi", 0x2621, 0x1058, 0x1057),
        ("midi input", 0x2621, 0x2004, 0x2005),
    ] {
        let rows = s.top(table).map_or(vec![], |t| s.kids(t, row));
        if what == "midi input" && !clear {
            continue;
        }
        let ids = kinds.get(&kind).map_or(&[][..], Vec::as_slice);
        for (id, row) in ids.iter().zip(rows) {
            match what {
                "audio" => add_audio(&s, *id, row, &mut add),
                _ => add(what, *id, row),
            }
        }
    }
    let lists: [(_, &[u16], _); 3] = [
        ("marker", &[0x2030, 0x2077], 0x2506),
        ("other marker", &[0x271a, 0x2030, 0x2077], 0x2506),
        ("layout", &[0x2587, 0x2551, 0x258b, 0x258a], 0x2589),
    ];
    let mut layouts = Vec::new();
    for (what, path, row) in lists {
        for list in along(d, (20, d.len()), path) {
            let mut rows = s.kids(list, row);
            assert!(rows.is_empty() || rows.len() == count);
            if what == "layout" && !rows.is_empty() {
                let own = rows.iter().map(|r| number(d, r.0, 2)).collect::<Vec<_>>();
                // Each number up to that of the tracks is there once.
                let mut all = own.clone();
                all.sort_unstable();
                assert!(all.into_iter().eq(0..count), "{own:?}");
                layouts.push(own);
                rows.iter_mut().for_each(|r| r.0 += 2);
            }
            order.iter().zip(rows).for_each(|(id, r)| add(what, *id, r));
        }
    }
    let groups = along(d, (20, d.len()), &[0x202b, 0x202a]);
    for (n, (a, _)) in groups.into_iter().enumerate() {
        let name = number(d, a, 4);
        let at = a + 4 + name + 7;
        let of = (0..number(d, at, 4)).map(|i| number(d, at + 4 + 2 * i, 2));
        let of = of.collect::<Vec<_>>();
        assert!(of.is_sorted());
        for track in of {
            let own = [&[n as u8][..], &d[a + 4..a + 4 + name]].concat();
            let own = ("group", own);
            facts.get_mut(&order[track]).unwrap().push(own);
        }
    }
    let mut parents = BTreeMap::new();
    if let Some((a, z)) = s.top(0x210c) {
        let mut at = a + 4;
        let place = |id: &Id| order.iter().position(|o| o == id).unwrap();
        let mut last = None;
        for _ in 0..number(d, a, 4) {
            let (folder, end) = first_id(d, (at, z));
            assert!(last.replace(place(&folder)) < Some(place(&folder)));
            at = end + 4;
            let mut inside = Vec::new();
            for _ in 0..number(d, end, 4) {
                let (id, end) = first_id(d, (at, z));
                assert_eq!(parents.insert(id, folder), None);
                inside.push(place(&id));
                at = end;
            }
            assert!(inside.is_sorted());
        }
        assert_eq!(at, z);
    }
    let rows = |table, row| s.top(table).map_or(0, |t| s.kids(t, row).len());
    Tracks {
        order,
        parents,
        instruments: kinds.remove(&0x2621).unwrap_or_default(),
        inputs: (rows(0x2004, 0x2005), rows(0x1058, 0x1057)),
        numbers,
        layouts,
        facts,
    }
}
/// The numbers in window layouts, by track.
fn windows(tracks: &Tracks) -> Vec<BTreeMap<Id, usize>> {
    let ids = tracks.order.iter().copied();
    let own = |numbers: &Vec<usize>| ids.clone().zip(numbers.iter().copied()).collect();
    tracks.layouts.iter().map(own).collect()
}
/// Every playlist, with the audio tracks that have it.
fn playlists(raw: &[u8]) -> Vec<(Vec<Id>, Vec<u8>)> {
    let s = Source::new(raw);
    let d = &s.d;
    let Some(table) = s.top(0x1054) else {
        return Vec::new();
    };
    let rows = s.kids(table, 0x1052).into_iter();
    let mut out = rows
        .map(|(a, z)| (Vec::new(), d[a..z].to_vec()))
        .collect::<Vec<_>>();
    // Tracks behind those of the mixer have no strip, and stay.
    let strips = blocks(d, s.top(0x2624).unwrap()).into_iter();
    let mut strips = strips.filter(|b| b.0 == 0x261c).map(|b| first_id(d, b.1).0);
    for (a, _) in s.top(0x1015).map_or(vec![], |t| s.kids(t, 0x1014)) {
        let at = a + 4 + number(d, a, 4) + 1;
        let count = number(d, at, 4);
        let id = strips.next().unwrap_or([0xff; 8]);
        for n in 0..count {
            out[number(d, at + 4 + 2 * n, 2)].0.push(id);
        }
    }
    out
}
/// The new file has all tracks but some, with the same things in the same order.
/// Which ones are gone, by their names.
pub fn shortened(old: &[u8], new: &[u8]) -> Vec<String> {
    super::index::follow(&Source::new(new).d).unwrap();
    let (mut a, b) = (tracks(old), tracks(new));
    let gone = a.order.iter().filter(|id| !b.order.contains(id));
    let gone = gone.copied().collect::<Vec<_>>();
    let name = |id: &Id| {
        let row = &a.facts[id][0].1;
        String::from_utf8_lossy(&row[6..6 + number(row, 2, 4)]).into_owned()
    };
    let names = gone.iter().map(name).collect();
    let stays = |id: &Id| !gone.contains(id);
    a.facts.retain(|id, _| stays(id));
    a.parents.retain(|id, _| stays(id));
    // Playlists go with their last track. Those that no track had stay.
    let there = |id: &Id| stays(id) || !a.order.contains(id);
    let mut lists = playlists(old);
    lists.retain(|l| l.0.is_empty() || l.0.iter().any(there));
    lists.iter_mut().for_each(|l| l.0.retain(there));
    assert!(lists == playlists(new), "other playlists");
    assert!(a.facts == b.facts, "a track lost something");
    assert_eq!(a.parents, b.parents);
    // They close ranks in window layouts.
    let mut layouts = windows(&a);
    for numbers in &mut layouts {
        numbers.retain(|id, _| stays(id));
        let mut old = numbers.values().copied().collect::<Vec<_>>();
        old.sort_unstable();
        for number in numbers.values_mut() {
            *number = old.binary_search(number).unwrap();
        }
    }
    assert_eq!(layouts, windows(&b));
    let left = a.order.iter().zip(&a.numbers).filter(|t| stays(t.0));
    let mut last = 0;
    for ((id, number), (other, shown)) in left.zip(b.order.iter().zip(&b.numbers)) {
        assert_eq!(id, other);
        last += u32::from(*number > 0);
        assert_eq!(*shown, if *number > 0 { last } else { 0 });
    }
    names
}
/// Both files have the same tracks with the same things in the same folders. How
/// many of them have another place.
pub fn reordered(old: &[u8], new: &[u8]) -> usize {
    super::index::follow(&Source::new(new).d).unwrap();
    let (a, b) = (tracks(old), tracks(new));
    assert!(a.facts == b.facts, "a track has something of another one");
    assert_eq!(windows(&a), windows(&b));
    assert_eq!(a.parents, b.parents);
    // Those in sight count up, and the others stay out of sight.
    let hidden = |t: &Tracks| {
        let all = t.order.iter().zip(&t.numbers).filter(|n| *n.1 == 0);
        all.map(|n| *n.0).collect::<std::collections::BTreeSet<_>>()
    };
    assert_eq!(hidden(&a), hidden(&b));
    let shown = b.numbers.iter().filter(|n| **n > 0);
    assert!(
        shown
            .copied()
            .eq(1..=(b.order.len() - hidden(&b).len()) as u32)
    );
    assert_eq!(old.len(), new.len());
    a.order.iter().zip(&b.order).filter(|(a, b)| a != b).count()
}
