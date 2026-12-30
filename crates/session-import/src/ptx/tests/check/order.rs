//! What each track has in every list of the session, by its identifier. A new
//! order may change where that is, and nothing else.
use super::source::{Source, Span, blocks};
use std::collections::{BTreeMap, BTreeSet};

type Id = [u8; 8];
pub struct Tracks {
    pub order: Vec<Id>,
    pub parents: BTreeMap<Id, Id>,
    pub instruments: Vec<Id>,
    /// The lists of MIDI inputs and outputs, which name strips by an identifier.
    pub ports: Vec<Vec<u8>>,
    /// Strips that they name.
    pub ported: Vec<Id>,
    /// Tracks that own paths of the session.
    pub owners: BTreeSet<Id>,
    /// Whether a layout for a control surface has places of tracks.
    pub surface: bool,
    /// Rows that a block in a strip may name. Their tracks have to stay in them.
    pub held: BTreeSet<usize>,
    /// The numbers next to the tracks.
    pub numbers: Vec<u32>,
    /// The numbers they have in window layouts.
    pub layouts: Vec<Vec<usize>>,
    /// Where the numbers in strips are: the place, the row, the row at the end, and
    /// the rows of the playlists with its own first.
    pub spots: BTreeMap<Id, Vec<usize>>,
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

/// A strip without its numbers, which have to be those of its place and row, and
/// the rows of the other playlists that it has.
fn unnumbered(
    d: &[u8],
    (kind, span): (u16, Span),
    place: usize,
    row: usize,
) -> (Vec<u8>, Vec<usize>, Vec<usize>) {
    let mut spots = Vec::new();
    let mut out = d[span.0..span.1].to_vec();
    let mut blank = |at: usize, want: usize| {
        assert_eq!(number(d, at, 4), want, "strip {place}");
        out[at - span.0..at - span.0 + 4].fill(0xee);
        spots.push(at);
    };
    let kids = blocks(d, span);
    let last = |kind| kids.iter().rfind(|b| b.0 == kind).unwrap().1;
    let mut places = kids
        .iter()
        .flat_map(|b| along(d, b.1, &[0x200a, 0x2015, 0x2434]));
    blank(places.next().unwrap().1, place + 1);
    assert_eq!(places.next(), None);
    // Where the row is, and where the numbers of the playlists are.
    let (own, count, again) = match kind {
        0x261c => {
            let at = last(0x261b).1;
            let mut end = last(0x200b).1 + 6;
            for _ in 0..2 {
                end += 2 + 20 * number(d, end, 2);
            }
            (at, number(d, at + 4, 2), end + 7)
        }
        0x2621 => {
            // From the back, where the next block starts.
            let end = last(0x2010).0 - 10;
            let fits = |n: &usize| {
                let at = end - 4 * n - 2;
                number(d, at, 2) == *n && number(d, at - 4, 4) == row
            };
            let most = (end - last(0x260d).1 - 6) / 4;
            let count = (1..=most).find(fits).unwrap();
            (end - 4 * count - 6, count, last(0x2611).1 + 199)
        }
        _ => return (out, vec![], spots),
    };
    blank(own, row);
    blank(again, row);
    let all = (0..count).map(|n| own + 6 + 4 * n);
    let (mine, others) = all.partition::<Vec<_>, _>(|at| number(d, *at, 4) == row);
    assert_eq!(mine.len(), 1);
    blank(mine[0], row);
    let others = others.into_iter().map(|at| {
        let other = number(d, at, 4);
        blank(at, other);
        other
    });
    let others = others.collect();
    (out, others, spots)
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

/// Rows that something may name have the same track as before.
fn stay_in_rows(old: &Tracks, new: &Tracks) {
    for &row in &old.held {
        assert_eq!(old.order[row], new.order[row], "row {row}");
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
    let all = strips.iter().map(|s| s.0).collect::<Vec<_>>();
    let total = |kind| all.iter().filter(|k| **k == kind).count();
    let mut taken = std::collections::BTreeSet::new();
    let mut strip_facts = Vec::new();
    let mut spots = BTreeMap::new();
    for (place, ((kind, strip), id)) in strips.into_iter().zip(&order).enumerate() {
        assert_eq!(first_id(d, strip).0, *id);
        let own = kinds.entry(kind).or_default();
        let (bytes, others, own_spots) = unnumbered(d, (kind, strip), place, own.len());
        spots.insert(*id, own_spots);
        strip_facts.push((*id, ("strip", bytes)));
        let (table, row) = match kind {
            0x261c => (0x1015, 0x1014),
            _ => (0x1058, 0x1057),
        };
        let rows = s.top(table).map_or(vec![], |t| s.kids(t, row));
        for other in others {
            // Rows behind those of the tracks, each of one track.
            assert!(other >= total(kind) && taken.insert((kind, other)));
            let (a, z) = rows[other];
            let end = if kind == 0x261c {
                a + 4 + number(d, a, 4)
            } else {
                z
            };
            strip_facts.push((*id, ("other playlist", d[a..end].to_vec())));
        }
        own.push(*id);
    }
    for (what, kind, table, row) in [
        ("audio", 0x261c, 0x1015, 0x1014),
        ("midi", 0x2621, 0x1058, 0x1057),
    ] {
        let rows = s.top(table).map_or(vec![], |t| s.kids(t, row));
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
    // Markers have a byte for each track, between two numbers of how many there are.
    for path in [&[0x2030, 0x2077][..], &[0x271a, 0x2030, 0x2077]] {
        for (a, z) in along(d, (20, d.len()), path) {
            let at = a + 10 + number(d, a + 6, 4) + 66;
            assert_eq!(number(d, at, 4), count);
            let first = s.kids((a, z), 0x2506)[0].0 - 9;
            // Behind them, by what the first byte there says, is a position or none.
            let behind = &d[at + 4 + count..first - 6];
            let fixed = match behind[0] {
                1 => &behind[17..],
                9 => &behind[25..],
                other => panic!("{other} behind the tracks of a marker"),
            };
            assert_eq!(behind[1..17], [0; 16]);
            assert_eq!(fixed.len(), 32);
            assert!(
                fixed
                    .iter()
                    .enumerate()
                    .all(|(n, b)| *b == if n % 16 < 4 { 255 } else { 0 })
            );
            let two = 2f64.to_le_bytes();
            assert_eq!([&d[at - 20..at - 12], &d[at - 12..at - 4]], [&two; 2]);
            assert_eq!(number(d, first - 4, 4), count);
            for (n, id) in order.iter().enumerate() {
                add("in a marker", *id, (at + 4 + n, at + 5 + n));
            }
        }
    }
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
    for (id, fact) in strip_facts {
        facts.get_mut(&id).unwrap().push(fact);
    }
    let groups = along(d, (20, d.len()), &[0x202b, 0x202a]);
    for (n, (a, _)) in groups.into_iter().enumerate() {
        let name = number(d, a, 4);
        let at = a + 4 + name + 7;
        let of = (0..number(d, at, 4)).map(|i| number(d, at + 4 + 2 * i, 2));
        let of = of.collect::<Vec<_>>();
        assert!(of.is_sorted());
        let own = [&[n as u8][..], &d[a + 4..a + 4 + name]].concat();
        for &track in &of {
            let own = ("group", own.clone());
            facts.get_mut(&order[track]).unwrap().push(own);
        }
        // The row of the VCA master in charge, which has to be one.
        let master = number(d, at + 4 + 2 * of.len() + 10, 2);
        if master != 0xffff {
            let id = order[master];
            assert!(kinds[&0x261f].contains(&id), "{master} is no VCA master");
            facts.get_mut(&id).unwrap().push(("in charge", own));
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
    let lists = [0x2004, 0x2023].into_iter().filter_map(|kind| s.top(kind));
    let lists = lists.collect::<Vec<_>>();
    // Each identifier is the last thing in a block of its own.
    let path = [0x2005, 0x2006, 0x2086, 0x208c, 0x2097];
    let named = lists.iter().flat_map(|l| along(d, *l, &path));
    let named = named.map(|(_, z)| &d[z - 16..z]).collect::<Vec<_>>();
    let strips = blocks(d, s.top(0x2624).unwrap());
    let ported = order.iter().zip(strips).filter(|(_, (_, (a, z)))| {
        let bytes = &d[*a..*z];
        named.iter().any(|n| bytes.windows(16).any(|w| w == *n))
    });
    let ported = ported.map(|s| *s.0).collect();
    let paths = s.top(0x1022).map(|l| along(d, l, &[0x1021, 0x1059]));
    let owners = paths.into_iter().flatten().map(|span| first_id(d, span).0);
    let owners = owners.collect();
    let surface = s.top(0x2302).map(|l| along(d, l, &[0x2301]));
    let surface = surface.into_iter().flatten().any(|(a, z)| z - a > 23);
    // The first number behind the first block in it.
    let mut held = BTreeSet::new();
    for (_, span) in blocks(d, s.top(0x2624).unwrap()) {
        for (_, holder) in blocks(d, span) {
            for own in along(d, holder, &[0x200a, 0x2015, 0x2580]) {
                held.insert(number(d, blocks(d, own)[0].1.1, 2));
            }
        }
    }
    held.retain(|n| *n < order.len());
    let ports = lists.iter().map(|&(a, z)| d[a..z].to_vec()).collect();
    Tracks {
        order,
        parents,
        instruments: kinds.remove(&0x2621).unwrap_or_default(),
        ports,
        ported,
        owners,
        surface,
        held,
        numbers,
        layouts,
        spots,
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
    assert!(a.ports == b.ports, "a MIDI input or output changed");
    stay_in_rows(&a, &b);
    assert!(!gone.iter().any(|id| a.ported.contains(id)));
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
    assert!(a.ports == b.ports, "a MIDI input or output changed");
    stay_in_rows(&a, &b);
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
