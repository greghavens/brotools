//! Puts new track names into every table that lists the track.
use super::{
    document::Document,
    mixer::{Kind, TAG},
    save::{Homes, Origin, Tracks, find, origin},
    tree::{self, Node, Part},
};
use brotools_engine::{Result, Session};
use std::collections::{BTreeMap, BTreeSet};

/// Longest name the original shows in full is not known. The reader stops here.
pub(super) const LONGEST: usize = 255;

fn text(name: &str) -> Vec<u8> {
    let size = (name.len() as u32).to_le_bytes();
    [&size[..], name.as_bytes()].concat()
}
/// Replaces the name in front of an identifier. `gap` bytes lie between them.
fn swap(bytes: &mut Vec<u8>, id: &[u8; 8], gap: usize, [from, to]: [&str; 2]) -> Result<()> {
    let mark = [&TAG.to_le_bytes()[..], id].concat();
    let old = text(from);
    let ends = bytes.windows(mark.len()).enumerate();
    let mut found = ends.filter_map(|(at, w)| {
        let start = at.checked_sub(gap + old.len())?;
        (w == mark && bytes[start..].starts_with(&old)).then_some(start)
    });
    let (Some(start), None) = (found.next(), found.next()) else {
        return Err(format!("the name of {from} has an unknown place").into());
    };
    drop(found);
    bytes.splice(start..start + old.len(), text(to));
    Ok(())
}
/// Replaces the name a row starts with.
fn head(row: &mut Node, [from, to]: [&str; 2]) -> Result<()> {
    let old = text(from);
    let bytes = row.head(old.len())?;
    if !bytes.starts_with(&old) {
        return Err(format!("the name of {from} has an unknown place").into());
    }
    bytes.splice(..old.len(), text(to));
    Ok(())
}
fn row(table: &mut Node, kind: u16, place: usize) -> Result<&mut Node> {
    let mut rows = table.nodes().filter(|n| n.kind == kind);
    rows.nth(place).ok_or_else(|| "a track has no row".into())
}

/// One track and what it is called from now on.
struct Change<'a> {
    strip: usize,
    from: &'a str,
    to: &'a str,
}

/// A mono strip is carried by its ID and channel in Links, and its
/// playlist is addressed by index. A stereo strip can also supply a bus
/// named after the track, so keep those and other destinations unique.
fn independent_mono(doc: &Document, homes: &Homes, now: &Tracks) -> BTreeSet<usize> {
    let mut safe = BTreeSet::new();
    let Ok(Some(mixer)) = &doc.mixer else {
        return safe;
    };
    let mut ids = BTreeSet::new();
    if !super::desk::matches(mixer, doc)
        || !mixer
            .strips
            .iter()
            .all(|s| s.id != [0; 8] && ids.insert(s.id))
    {
        return safe;
    }
    let mut lists = BTreeSet::new();
    if !doc
        .tracks
        .iter()
        .flat_map(|row| &row.channels)
        .all(|&n| lists.insert(n))
        || lists.len() != doc.playlists.len()
    {
        return safe;
    }
    let known = homes
        .iter()
        .map(|home| (home.strip, home.origin))
        .collect::<BTreeMap<_, _>>();
    let audio = mixer
        .strips
        .iter()
        .enumerate()
        .filter(|(_, s)| s.kind == Kind::Audio);
    let mut place = 0;
    for ((index, strip), row) in audio.zip(&doc.tracks) {
        let own = origin(Origin::Audio, place);
        place += row.channels.len();
        if let [list] = row.channels[..]
            && doc.playlists[list].name == strip.name
            && known.get(&index) == Some(&own)
            && let Some(track) = now.get(own)
            && track.kind() == brotools_engine::Kind::Audio
            && track.take.is_none()
            && track.pan.is_none_or(|p| p.right.is_none())
        {
            safe.insert(index);
        }
    }
    safe
}

/// Names the tables can hold are written. The others stay as they were, and
/// the comparison afterwards lists them.
pub(super) fn rename(
    tree: &mut tree::Document,
    doc: &Document,
    homes: &Homes,
    before: &Session,
    now: &Tracks,
) -> Result<()> {
    let Ok(Some(mixer)) = &doc.mixer else {
        return Ok(());
    };
    let mut wanted = BTreeMap::new();
    for home in homes {
        let old = find(&before.tracks, home.origin);
        let (Some(a), Some(b)) = (old, now.get(home.origin)) else {
            continue;
        };
        if a.name != b.name {
            wanted.insert(home.strip, b.name.as_str());
        }
    }
    if wanted.is_empty() {
        return Ok(());
    }
    let independent = independent_mono(doc, homes, now);
    // A track that cannot give up its name keeps it from the one that wanted it,
    // so this goes on until all that are left can be written.
    while !wanted.is_empty() {
        let all = wanted.len();
        let mut uses = BTreeMap::<&str, (usize, bool)>::new();
        for (n, strip) in mixer.strips.iter().enumerate() {
            let name = wanted.get(&n).copied().unwrap_or(&strip.name);
            let (count, safe) = uses.entry(name).or_insert((0, true));
            *count += 1;
            *safe &= independent.contains(&n);
        }
        // Every row sharing the proposed label needs independent identity.
        wanted.retain(|_, to| {
            let fits = !to.is_empty() && to.len() <= LONGEST && !to.contains(char::is_control);
            let (count, safe) = uses[to];
            fits && (count == 1 || safe)
        });
        if wanted.len() < all {
            continue;
        }
        let Some(mut copy) = Tables::take(tree) else {
            return Ok(());
        };
        // All tables take a name, or none of them.
        wanted.retain(|&strip, to| {
            let from = mixer.strips[strip].name.as_str();
            write(&mut copy, doc, &Change { strip, from, to }).is_ok()
        });
        if wanted.len() == all {
            return copy.put(tree);
        }
    }
    Ok(())
}

/// The tables that name tracks.
struct Tables(BTreeMap<u16, Node>);
const LISTS: [u16; 6] = [0x2519, 0x2107, 0x2624, 0x1015, 0x1054, 0x1058];
impl Tables {
    /// None if one of them is there twice, as only one could be written.
    fn take(tree: &tree::Document) -> Option<Self> {
        let mut out = BTreeMap::new();
        for table in tree.tables.iter().filter(|t| LISTS.contains(&t.kind)) {
            if out.insert(table.kind, table.clone()).is_some() {
                return None;
            }
        }
        Some(Self(out))
    }
    fn get(&mut self, kind: u16) -> Result<&mut Node> {
        let table = self.0.get_mut(&kind);
        table.ok_or_else(|| format!("the session has no block {kind:#x}").into())
    }
    fn put(self, tree: &mut tree::Document) -> Result<()> {
        for (kind, table) in self.0 {
            *tree.table(kind)? = table;
        }
        Ok(())
    }
}
fn write(tables: &mut Tables, doc: &Document, change: &Change) -> Result<()> {
    let Change { strip, from, to } = *change;
    let names = [from, to];
    let mixer = doc.mixer.as_ref().ok().and_then(|m| m.as_ref());
    let strips = &mixer.ok_or("the session has no mixer")?.strips;
    let own = &strips[strip];
    // The track list names each track at the start and in two sets of rows.
    let list = tables.get(0x2519)?;
    let mut rows = 0;
    for part in &mut list.parts {
        match part {
            Part::Bytes(bytes) if rows == 0 => swap(bytes, &own.id, 6, names)?,
            Part::Node(node) if node.kind == 0x251a => {
                let bytes = node.head(0)?;
                if bytes.windows(8).any(|w| w == own.id) {
                    swap(bytes, &own.id, 6, names)?;
                }
                rows += 1;
            }
            _ => {}
        }
        if rows == 0 {
            // Only the bytes ahead of the first row hold the short list.
            rows = usize::from(matches!(part, Part::Bytes(_)));
        }
    }
    // Newer sessions list all tracks once more.
    if let Ok(all) = tables.get(0x2107) {
        let mut found = 0;
        for node in all.nodes().filter(|n| n.kind == 0x210b) {
            let bytes = node.head(0)?;
            if bytes.windows(8).any(|w| w == own.id) {
                swap(bytes, &own.id, 4, names)?;
                found += 1;
            }
        }
        if found != 1 {
            return Err("a track is missing from the list of all tracks".into());
        }
    }
    let ahead = strips[..strip].iter().filter(|s| s.kind == own.kind);
    let place = ahead.count();
    match own.kind {
        Kind::Audio => {
            head(row(tables.get(0x1015)?, 0x1014, place)?, names)?;
            let channels = &doc.tracks[place].channels;
            for &list in channels.iter().collect::<BTreeSet<_>>() {
                if doc.playlists[list].name != from {
                    return Err("a playlist has a name of its own".into());
                }
                let shared = |t: &&super::document::TrackRow| t.channels.contains(&list);
                if doc.tracks.iter().filter(shared).count() != 1 {
                    return Err("tracks share a playlist".into());
                }
                head(row(tables.get(0x1054)?, 0x1052, list)?, names)?;
            }
        }
        Kind::Instrument => head(row(tables.get(0x1058)?, 0x1057, place)?, names)?,
        // Their strips carry the name as well. Those of other tracks keep the
        // one they were made with.
        Kind::Auxiliary | Kind::Master => {
            let strip = tables.get(0x2624)?.nodes().nth(strip);
            let body = strip.ok_or("a track has no strip")?.child(0x261b)?;
            head(body.child(0x102d)?.child(0x2619)?, names)?;
        }
        // Basic folders have neither an audio playlist nor an auxiliary
        // strip title. Only accept a recognized folder in the folder map.
        Kind::Folder
            if mixer
                .as_ref()
                .is_some_and(|m| m.folders.iter().any(|f| f.0 == strip)) =>
        {
            let row = tables
                .get(0x2624)?
                .nodes()
                .nth(strip)
                .ok_or("missing basic folder")?;
            if row.kind != 0x263b {
                return Err("unrecognized folder strip".into());
            }
        }
        Kind::Folder | Kind::Vca => return Err("unknown folder or VCA name layout".into()),
    }
    Ok(())
}
