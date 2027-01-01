//! The groups of tracks: their names, their numbers and who is in them. What a group is
//! for and what it links has bytes whose meaning is unknown, and where it says whether it
//! is on is unknown as well. All of that stays as it is.
use super::{
    container::Container,
    mixer::Mixer,
    names::LONGEST,
    order,
    save::{Homes, Tracks},
    tree::{self, Node, Part},
};
use brotools_engine::{Group, Result, Session};
use std::collections::BTreeSet;

const TABLE: u16 = 0x202b;
const GROUP: u16 = 0x202a;
/// The number of the group that holds every track.
const EVERY: u32 = u32::MAX;
/// As many groups a warning names.
const MOST: usize = 20;
/// The letter z of the last bank.
const LAST: u8 = 104;
/// What real groups without a VCA master have ahead of their number, and behind the rows
/// of their tracks with the block that ends them. Seven groups of one session have it.
const KIND: u8 = 1;
const BEHIND: [u8; 12] = [0xfe, 0xff, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff];
const END: (u16, u16, usize) = (0x258e, 4, 61);

/// One group of a document.
#[derive(Clone, Debug)]
pub(super) struct Row {
    /// 1 to 104, for a to z, 2a to 2z and so on.
    pub number: u8,
    pub name: String,
    /// The strips in it.
    pub tracks: Vec<usize>,
    /// Its place in the table.
    place: usize,
    /// A VCA master is in charge, whose strip has the name of the group too.
    led: bool,
}
impl Row {
    /// As far as it is known. It is off, so that nothing is linked that was not.
    pub fn shown(&self) -> Group {
        Group {
            edit_on: false,
            mix_on: false,
            ..Group::new(self.number, &self.name)
        }
    }
}

/// All groups but the one of every track. Nothing is read if one of them is odd.
pub(super) fn read(c: &Container, count: usize) -> Result<Vec<Row>> {
    let all = order::group_tracks(c, count)?;
    let Some(list) = c.top(TABLE)? else {
        return Ok(vec![]);
    };
    // The table has them twice.
    let (first, second) = list.children.split_at(list.children.len() / 2);
    let mut out = Vec::<Row>::new();
    for (place, ((a, b), group)) in first.iter().zip(second).zip(all).enumerate() {
        // With what stands ahead of them.
        if c.data()[order::whole(a)] != c.data()[order::whole(b)] {
            return Err(order::unknown());
        }
        let mut r = c.read(a);
        let (name, kind, number) = (r.text()?, r.u8()?, r.u32()?);
        match (number == EVERY, place) {
            (true, 0) => continue,
            (true, _) => return Err(order::unknown()),
            _ => {}
        }
        let number = u8::try_from(number)?;
        let fits = (1..=LAST).contains(&number) && matches!(kind, 1 | 2) && r.u16()? == 0;
        let next = out.last().is_none_or(|l| l.number < number);
        if !fits || !next || name.trim().is_empty() {
            return Err(order::unknown());
        }
        out.push(Row {
            number,
            name,
            tracks: group.tracks,
            place,
            led: group.master.is_some(),
        });
    }
    Ok(out)
}
/// The first names of the groups in a table that cannot be read, as far as there are some.
pub(super) fn names(c: &Container) -> Vec<String> {
    let list = c.top(TABLE).ok().flatten();
    let rows = list.map_or(&[][..], |l| &l.children);
    let mut out = BTreeSet::new();
    for row in rows.iter().take(MOST) {
        let mut r = c.read(row);
        let Ok(name) = r.text() else { continue };
        let every = r.skip(1).and_then(|()| r.u32()).ok() == Some(EVERY);
        if !every {
            out.insert(name.chars().take(80).collect());
        }
    }
    let mut out = out.into_iter().collect::<Vec<_>>();
    if rows.len() > MOST {
        out.push(format!("{} more rows", rows.len() - MOST));
    }
    out
}

/// The name of a group and the tracks in it, of those that are in the other session too.
fn state(s: &Session, other: &Session, id: u8) -> Option<(String, BTreeSet<u64>)> {
    let group = s.grouping.groups.iter().find(|g| g.id == id)?;
    let there = other.tracks.iter().filter_map(|t| t.origin);
    let there = there.collect::<BTreeSet<_>>();
    let inside = s.tracks.iter().filter(|t| t.props.groups.contains(&id));
    let inside = inside
        .filter_map(|t| t.origin)
        .filter(|o| there.contains(o));
    Some((group.name.clone(), inside.collect()))
}
/// A save that cannot write all wishes about groups must not undo what the last one did.
/// Each group that differs from what was written gets its last name and tracks, or all of
/// them do if they could not be written together.
pub(super) fn fall_back(now: &mut Session, last: &Session, written: &Session, mut all: bool) {
    loop {
        for id in 1..=LAST {
            let old = last.grouping.groups.iter().find(|g| g.id == id);
            let same = state(now, written, id) == state(written, now, id);
            if !all && (same || old.is_none()) {
                continue;
            }
            now.grouping.groups.retain(|g| g.id != id);
            now.grouping.groups.extend(old.cloned());
            for t in &mut now.tracks {
                let mut before = last.tracks.iter().filter(|o| o.origin == t.origin);
                match t.origin.is_some() && before.any(|o| o.props.groups.contains(&id)) {
                    true => t.props.groups.insert(id),
                    false => t.props.groups.remove(&id),
                };
            }
        }
        now.grouping.groups.sort_by_key(|g| g.id);
        // A last name can be one that another group has now. The one of all tracks is none
        // that a file has.
        let own = now.grouping.groups.iter().filter(|g| g.id != 0);
        let names = own.clone().map(|g| &g.name).collect::<BTreeSet<_>>();
        if all || names.len() == own.count() {
            return;
        }
        all = true;
    }
}
/// Whether the file has the groups that it was to keep.
pub(super) fn stays(written: &Session, wanted: &Session, last: &Session) -> bool {
    (1..=LAST).all(|id| {
        let there = [last, written]
            .iter()
            .any(|s| s.grouping.groups.iter().any(|g| g.id == id));
        !there || state(written, wanted, id) == state(wanted, written, id)
    })
}
/// The bytes of a group up to those behind its tracks.
fn head(name: Vec<u8>, middle: &[u8], tracks: &BTreeSet<usize>) -> Result<Vec<u8>> {
    let mut out = name;
    out.extend(middle);
    out.extend(u32::try_from(tracks.len())?.to_le_bytes());
    for &track in tracks {
        out.extend(u16::try_from(track)?.to_le_bytes());
    }
    Ok(out)
}
fn text(name: &str) -> Result<Vec<u8>> {
    let size = u32::try_from(name.len())?.to_le_bytes();
    Ok([&size, name.as_bytes()].concat())
}
/// Puts another name or other tracks into the table, takes groups out and adds new ones.
/// What a group cannot take stays as it was, and the comparison afterwards names it.
pub(super) fn write(
    tree: &mut tree::Document,
    mixer: &Mixer,
    homes: &Homes,
    now: &Session,
    tracks: &Tracks,
) -> Result<()> {
    // Without homes the session was opened without its groups.
    let Some(rows) = mixer.groups.as_ref().filter(|_| !homes.is_empty()) else {
        return Ok(());
    };
    if rows.is_empty() && now.grouping.groups.iter().all(|g| g.id == 0) {
        return Ok(());
    }
    // Strips that the session does not show stay where they are.
    let members = |number: u8, old: &[usize]| {
        let mut all = old.iter().copied().collect::<BTreeSet<_>>();
        for home in homes {
            match tracks.get(home.origin) {
                Some(t) if t.props.groups.contains(&number) => _ = all.insert(home.strip),
                Some(_) => _ = all.remove(&home.strip),
                None => {}
            }
        }
        all
    };
    let wanted = |number: u8| now.grouping.groups.iter().find(|g| g.id == number);
    let fits = |name: &str| {
        let plain = !name.trim().is_empty() && !name.contains(char::is_control);
        plain && name.len() <= LONGEST
    };
    let table = tree.table(TABLE)?;
    let all = table.of(GROUP).count();
    let (ahead, half) = (1, all / 2);
    let layout = |p: &[Part]| {
        let count = |p: &Part| matches!(p, Part::Bytes(b) if b.len() == 4);
        p.len() == 2 * half + 3 && count(&p[0]) && count(&p[half + 1])
    };
    if half == 0 || !layout(&table.parts) {
        return Err(order::unknown());
    }
    let (mut out, mut changed) = (Vec::new(), false);
    for (place, node) in table.of(GROUP).take(half).enumerate() {
        let Some(row) = rows.iter().find(|r| r.place == place) else {
            out.push((0, node.clone()));
            continue;
        };
        let mut node = node.clone();
        match wanted(row.number) {
            _ if row.led => {}
            None => {
                changed = true;
                continue;
            }
            Some(group) => {
                let old = row.tracks.iter().copied().collect::<BTreeSet<_>>();
                let mut tracks = members(row.number, &row.tracks);
                // None was ever seen without a track.
                if tracks.is_empty() {
                    tracks.clone_from(&old);
                }
                let named = group.name != row.name && fits(&group.name);
                if named || tracks != old {
                    let bytes = node.head(4)?;
                    let at = 4 + u32::from_le_bytes(bytes[..4].try_into()?) as usize;
                    let end = at + 7 + 4 + 2 * old.len();
                    let middle = bytes.get(at..at + 7).ok_or_else(order::unknown)?;
                    // A name that stays keeps its bytes.
                    let name = match named {
                        true => text(&group.name)?,
                        false => bytes[..at].to_vec(),
                    };
                    let new = head(name, middle, &tracks)?;
                    if bytes.len() < end {
                        return Err(order::unknown());
                    }
                    bytes.splice(..end, new);
                    changed = true;
                }
            }
        }
        out.push((row.number, node));
    }
    for group in &now.grouping.groups {
        let known = group.id == 0 || rows.iter().any(|r| r.number == group.id);
        let tracks = members(group.id, &[]);
        if known || tracks.is_empty() || !fits(&group.name) {
            continue;
        }
        let middle = [KIND, group.id, 0, 0, 0, 0, 0];
        let mut bytes = head(text(&group.name)?, &middle, &tracks)?;
        bytes.extend(BEHIND);
        let mut node = Node::new(GROUP, 5, bytes);
        let (kind, version, size) = END;
        let end = Node::new(kind, version, vec![0; size]);
        node.parts.push(Part::Node(end));
        out.push((group.id, node));
        changed = true;
    }
    if !changed {
        return Ok(());
    }
    // They are in the order of their numbers, with the one of every track ahead.
    out.sort_by_key(|g| g.0);
    // No two share a name, as strips of VCA masters go by it.
    let mut names = BTreeSet::new();
    for (number, node) in &mut out {
        let all = node.head(4)?;
        let size = u32::from_le_bytes(all[..4].try_into()?) as usize;
        let name = all.get(..4 + size).ok_or_else(order::unknown)?;
        if *number > 0 && !names.insert(name.to_vec()) {
            return Err("two groups share a name".into());
        }
    }
    let count = u32::try_from(out.len())?.to_le_bytes();
    let both = [0; 2].into_iter().flat_map(|_| {
        let rows = out.iter().map(|g| Part::Node(g.1.clone()));
        std::iter::once(Part::Bytes(count.to_vec())).chain(rows)
    });
    let both = both.collect::<Vec<_>>();
    table.parts.splice(..2 * (ahead + half), both);
    Ok(())
}
