//! Takes tracks out of the finished document.
//!
//! Every list with one row for each track has the number of its rows right ahead
//! of the first one. Groups have the places of their tracks, audio tracks those of
//! their playlists, and folders the identifiers. This is how five real sessions
//! are, and any other layout keeps its tracks.
//!
//! Clips and recordings stay in the session, which can have some that no track
//! uses. Clips can also say which track they were made on. Real sessions have such
//! marks for tracks that are gone, so they stay as well. Sends lead to buses and
//! not to tracks.
use super::{
    container::{Block, Container, unmask},
    desk,
    document::Document,
    index,
    mixer::{Id, Kind, TAG},
    order::{self, unknown, whole},
    save::{Home, Homes, Origin, origin},
};
use brotools_engine::{Result, Session};
use std::collections::{BTreeMap, BTreeSet};

/// The document with everything that goes, at the places it had.
struct Cuts {
    data: Vec<u8>,
    spans: BTreeMap<usize, usize>,
    /// Which rows of a list stay, by where it starts.
    lists: BTreeMap<u32, Vec<bool>>,
}
impl Cuts {
    fn put(&mut self, at: usize, bytes: &[u8]) {
        self.data[at..at + bytes.len()].copy_from_slice(bytes);
    }
    /// Takes the number of rows down, if it is what is there.
    fn count(&mut self, at: usize, old: usize, new: usize) -> Result<()> {
        let said = self.data.get(at..at + 4).ok_or_else(unknown)?;
        if said != u32::try_from(old)?.to_le_bytes() {
            return Err(unknown());
        }
        self.put(at, &u32::try_from(new)?.to_le_bytes());
        Ok(())
    }
    fn rows(&mut self, list: &Block, rows: &[&Block], stay: &[bool]) -> Result<()> {
        let spans = rows.iter().map(|r| whole(r)).collect::<Vec<_>>();
        let adjoin = spans.windows(2).all(|w| w[0].end == w[1].start);
        let first = spans.first().ok_or_else(unknown)?.start;
        if !adjoin || rows.len() != stay.len() || first < list.body.start + 4 {
            return Err(unknown());
        }
        let left = stay.iter().filter(|s| **s).count();
        self.count(first - 4, rows.len(), left)?;
        for (span, _) in spans.iter().zip(stay).filter(|(_, stay)| !**stay) {
            self.spans.insert(span.start, span.end);
        }
        let start = u32::try_from(whole(list).start)?;
        self.lists.insert(start, stay.to_vec());
        Ok(())
    }
    fn gone(&self, at: usize) -> bool {
        let near = self.spans.range(..=at).next_back();
        near.is_some_and(|(_, end)| at < *end)
    }
    /// Bytes that go between two places.
    fn lack(&self, from: usize, to: usize) -> usize {
        self.spans.range(from..to).map(|(a, z)| z - a).sum()
    }
    /// Blocks around something that goes get smaller.
    fn shrink(&mut self, blocks: &[Block]) -> Result<()> {
        for block in blocks {
            let span = whole(block);
            let lack = self.lack(span.start + 1, span.end);
            if self.gone(span.start) || lack == 0 {
                continue;
            }
            // Counts the kind as well.
            let size = u32::try_from(block.body.len() + 2 - lack)?;
            self.put(span.start + 3, &size.to_le_bytes());
            self.shrink(&block.children)?;
        }
        Ok(())
    }
}

/// Strips of tracks that the session does not have any more, with nothing left of
/// them, like one side.
fn missing(doc: &Document, homes: &Homes, now: &Session) -> Result<Vec<usize>> {
    let mixer = doc.mixer.as_ref().ok().and_then(|m| m.as_ref());
    let strips = &mixer.ok_or_else(unknown)?.strips;
    let there = now.tracks.iter().filter_map(|t| t.origin);
    let there = there.collect::<BTreeSet<_>>();
    let own = |strip: usize| {
        let kind = strips[strip].kind;
        let place = strips[..strip].iter().filter(|s| s.kind == kind).count();
        let mut all = vec![origin(Origin::Strip, strip), origin(Origin::Rack, strip)];
        match kind {
            Kind::Audio => {
                let ahead = doc.tracks.iter().take(place).map(|t| t.channels.len());
                let first = ahead.sum::<usize>();
                let count = doc.tracks.get(place).map_or(0, |t| t.channels.len());
                all.extend((first..first + count).map(|n| origin(Origin::Audio, n)));
            }
            Kind::Instrument => all.push(origin(Origin::Midi, place)),
            _ => {}
        }
        all
    };
    let gone = |h: &&Home| {
        strips.get(h.strip).is_some()
            && !there.contains(&h.origin)
            && own(h.strip).iter().all(|o| !there.contains(o))
    };
    let mut out = homes
        .iter()
        .filter(gone)
        .map(|h| h.strip)
        .collect::<Vec<_>>();
    out.sort_unstable();
    out.dedup();
    Ok(out)
}

/// The list of tracks, which has them in a short form and in two sets of rows.
fn track_list(c: &Container, ids: &[Id], stay: &[bool], cuts: &mut Cuts) -> Result<()> {
    let list = c.top(0x2519)?.ok_or_else(unknown)?;
    let rows = list.of(0x251a).collect::<Vec<_>>();
    let all = ids.len();
    let short = order::short_list(c, list, &rows, ids)?;
    let left = stay.iter().filter(|s| **s).count();
    let mut last = 0;
    let numbers = short.iter().zip(stay).map(|(row, stay)| {
        last += u32::from(*stay && row.number > 0);
        if row.number > 0 { last } else { 0 }
    });
    let numbers = numbers.collect::<Vec<_>>();
    cuts.count(list.body.start + 16, all, left)?;
    for (n, row) in short.iter().enumerate() {
        cuts.put(row.at, &u16::try_from(numbers[n])?.to_le_bytes());
        for half in [n, n + all] {
            let at = order::number_in(c, rows[half], &ids[n], row.number)?;
            cuts.put(at, &numbers[n].to_le_bytes());
        }
        if !stay[n] {
            cuts.spans.insert(row.span.start, row.span.end);
        }
    }
    // The second set is the list, and the short form is not one of blocks.
    let start = whole(rows[0]).start;
    for row in rows[..all].iter().zip(stay).filter(|r| !*r.1) {
        let span = whole(row.0);
        cuts.spans.insert(span.start, span.end);
    }
    if whole(rows[all - 1]).end + 4 != whole(rows[all]).start || start < list.body.start + 20 {
        return Err(unknown());
    }
    cuts.rows(list, &rows[all..], stay)
}
/// The rows of audio tracks, with the numbers of their playlists. Those go if no
/// other track has them.
fn audio(c: &Container, doc: &Document, stay: &[bool], cuts: &mut Cuts) -> Result<()> {
    if stay.iter().all(|s| *s) {
        return Ok(());
    }
    let list = c.top(0x1015)?.ok_or_else(unknown)?;
    let rows = c.list(list, 0x1014)?;
    if rows.len() != doc.tracks.len() || rows.len() != stay.len() {
        return Err(unknown());
    }
    let mut used = vec![0; doc.playlists.len()];
    let mut kept = used.clone();
    for (track, stay) in doc.tracks.iter().zip(stay) {
        for &n in &track.channels {
            used[n] += 1;
            kept[n] += usize::from(*stay);
        }
    }
    // Playlists that no track had before are none of these.
    let lists = used.iter().zip(&kept).map(|(u, k)| *u == 0 || *k > 0);
    let lists = lists.collect::<Vec<_>>();
    let new = |old: usize| lists[..old].iter().filter(|s| **s).count();
    for ((row, track), _) in rows.iter().zip(&doc.tracks).zip(stay).filter(|r| *r.1) {
        let mut r = c.read(row);
        r.text()?;
        r.skip(1)?;
        let count = r.u32()? as usize;
        let first = row.body.end - r.rest().len();
        let same = count == track.channels.len()
            && track
                .channels
                .iter()
                .all(|&n| r.u16().is_ok_and(|m| usize::from(m) == n));
        if !same {
            return Err(unknown());
        }
        r.skip(4)?;
        if r.u32()? != TAG {
            return Err(unknown());
        }
        // Newer sessions have the numbers once more behind the identifier.
        r.skip(8 + 7)?;
        let again = row.body.end - r.rest().len();
        let twice = !r.rest().is_empty();
        for (n, &old) in track.channels.iter().enumerate() {
            cuts.put(first + 2 * n, &u16::try_from(new(old))?.to_le_bytes());
            if twice {
                if r.u32()? as usize != old {
                    return Err(unknown());
                }
                cuts.put(again + 4 * n, &u32::try_from(new(old))?.to_le_bytes());
            }
        }
    }
    cuts.rows(list, &rows, stay)?;
    let list = c.top(0x1054)?.ok_or_else(unknown)?;
    let rows = c.list(list, 0x1052)?;
    cuts.rows(list, &rows, &lists)?;
    // Newer sessions have numbers of other playlists, but none were ever seen.
    for (table, row) in [(0x1054, 0x4828), (0x1015, 0x4829), (0x1055, 0x1055)] {
        let table = c.top(table)?;
        let own = |t: &&Block| t.kind == row;
        let rows = table
            .into_iter()
            .flat_map(|t| t.of(row).chain([t].into_iter().filter(own)));
        for row in rows {
            if c.data()[row.body.clone()].iter().any(|b| *b != 0) {
                return Err(unknown());
            }
        }
    }
    Ok(())
}
fn midi(c: &Container, doc: &Document, stay: &[bool], cuts: &mut Cuts) -> Result<()> {
    if stay.iter().all(|s| *s) {
        return Ok(());
    }
    // The first one shows the tempo of the session.
    if stay.first() == Some(&false) || stay.len() != doc.midi_playlists.len() {
        return Err(unknown());
    }
    let list = c.top(0x1058)?.ok_or_else(unknown)?;
    cuts.rows(list, &c.list(list, 0x1057)?, stay)?;
    match c.top(0x2004)? {
        Some(list) => cuts.rows(list, &c.list(list, 0x2005)?, stay),
        None => Ok(()),
    }
}
/// Groups can lose tracks, but none was ever seen without any.
fn groups(c: &Container, stay: &[bool], cuts: &mut Cuts) -> Result<()> {
    for group in order::group_tracks(c, stay.len())? {
        let left = group.tracks.iter().filter(|&&n| stay[n]).count();
        if left == group.tracks.len() && stay.iter().all(|s| *s) {
            continue;
        }
        if left == 0 && !group.tracks.is_empty() {
            return Err(unknown());
        }
        cuts.count(group.start - 4, group.tracks.len(), left)?;
        for (n, &track) in group.tracks.iter().enumerate() {
            let at = group.start + 2 * n;
            let new = stay[..track].iter().filter(|s| **s).count();
            cuts.put(at, &u16::try_from(new)?.to_le_bytes());
            if !stay[track] {
                cuts.spans.insert(at, at + 2);
            }
        }
    }
    Ok(())
}
/// Folders go with all that is in them. One that got empty was never seen.
fn folders(c: &Container, ids: &[Id], stay: &[bool], cuts: &mut Cuts) -> Result<()> {
    let folders = order::folders(c, ids)?;
    let Some(list) = c.top(0x210c)? else {
        return Ok(());
    };
    const ENTRY: usize = 17;
    let mut at = list.body.start + 4;
    let left = folders.iter().filter(|f| stay[f.0]).count();
    cuts.count(list.body.start, folders.len(), left)?;
    for (folder, tracks) in &folders {
        let first = at + ENTRY + 4;
        let end = first + ENTRY * tracks.len();
        let inside = tracks.iter().filter(|&&t| stay[t]).count();
        if stay[*folder] != (inside > 0) && !tracks.is_empty() {
            return Err(unknown());
        }
        if stay[*folder] {
            cuts.count(first - 4, tracks.len(), inside)?;
            for (n, _) in tracks.iter().enumerate().filter(|t| !stay[*t.1]) {
                let at = first + ENTRY * n;
                cuts.spans.insert(at, at + ENTRY);
            }
        } else {
            cuts.spans.insert(at, end);
        }
        at = end;
    }
    match at == list.body.end {
        true => Ok(()),
        false => Err(unknown()),
    }
}

/// The document without these strips, or an error if some list cannot do that.
fn without(raw: &[u8], doc: &Document, gone: &[usize]) -> Result<Vec<u8>> {
    let c = Container::parse(raw)?;
    let mixer = doc.mixer.as_ref().ok().and_then(|m| m.as_ref());
    let mixer = mixer.ok_or_else(unknown)?;
    let ids = mixer.strips.iter().map(|s| s.id).collect::<Vec<_>>();
    let single = ids.iter().collect::<BTreeSet<_>>().len() == ids.len();
    if !desk::matches(mixer, doc) || !single || gone.len() >= ids.len() {
        return Err(unknown());
    }
    let stay = (0..ids.len())
        .map(|n| !gone.contains(&n))
        .collect::<Vec<_>>();
    // Playlists behind those of the tracks are kept aside.
    let of = |kind: Kind, all: usize| {
        let strips = mixer.strips.iter().zip(&stay).filter(|s| s.0.kind == kind);
        let mut out = strips.map(|s| *s.1).collect::<Vec<_>>();
        out.resize(all.max(out.len()), true);
        out
    };
    let mut cuts = Cuts {
        data: c.data().to_vec(),
        spans: BTreeMap::new(),
        lists: BTreeMap::new(),
    };
    track_list(&c, &ids, &stay, &mut cuts)?;
    if let Some((list, rows)) = order::all_tracks(&c, &ids)? {
        cuts.rows(list, &rows, &stay)?;
    }
    let strips = c.top(0x2624)?.ok_or_else(unknown)?;
    cuts.rows(strips, &strips.children.iter().collect::<Vec<_>>(), &stay)?;
    audio(&c, doc, &of(Kind::Audio, doc.tracks.len()), &mut cuts)?;
    midi(
        &c,
        doc,
        &of(Kind::Instrument, doc.midi_playlists.len()),
        &mut cuts,
    )?;
    for (list, rows) in order::marks_and_layouts(&c, ids.len())? {
        cuts.rows(list, &rows, &stay)?;
    }
    groups(&c, &stay, &mut cuts)?;
    folders(&c, &ids, &stay, &mut cuts)?;
    let (index, tables) = c.blocks.split_last().ok_or_else(unknown)?;
    cuts.shrink(tables)?;
    let place = |old: u32| Ok(old - u32::try_from(cuts.lack(0, old as usize))?);
    let gone = |old: u32| cuts.gone(old as usize);
    let rows = |list: u32, row: u32| match cuts.lists.get(&list) {
        Some(stay) => stay.iter().take(row as usize).filter(|s| **s).count() as u32,
        None => row,
    };
    let index = index::shorten(c.data(), index, gone, place, rows)?;
    let mut out = Vec::with_capacity(cuts.data.len());
    let mut at = 0;
    for (from, to) in &cuts.spans {
        out.extend(&cuts.data[at..*from]);
        at = *to;
    }
    out.extend(&cuts.data[at..whole(c.blocks.last().ok_or_else(unknown)?).start]);
    let own = out.len();
    out.extend(index);
    // Finds every block on its own, and has to come to the same places.
    let made = index::refresh(out.clone(), Some(u32::MAX))?;
    match made[own..] == out[own..] {
        true => Ok(unmask(&made)),
        false => Err(unknown()),
    }
}

/// A document without the tracks that the session does not have any more. Those
/// that cannot go stay, and the comparison after a save names them. None if there
/// is nothing to do.
pub(super) fn tracks(
    raw: &[u8],
    doc: &Document,
    homes: &Homes,
    now: &Session,
) -> Result<Option<(Vec<u8>, Document, Homes)>> {
    let missing = missing(doc, homes, now).unwrap_or_default();
    if missing.is_empty() {
        return Ok(None);
    }
    let mut gone = missing.clone();
    let mut out = without(raw, doc, &gone).ok();
    if out.is_none() {
        gone.clear();
        for strip in missing {
            let more = [&gone[..], &[strip]].concat();
            if let Ok(bytes) = without(raw, doc, &more) {
                (gone, out) = (more, Some(bytes));
            }
        }
    }
    let Some(bytes) = out else { return Ok(None) };
    let left = homes.iter().filter(|h| !gone.contains(&h.strip));
    let left = left.map(|h| Home {
        strip: h.strip - gone.iter().filter(|g| **g < h.strip).count(),
        ..*h
    });
    let left = left.collect();
    let doc = Document::decode(&bytes)?;
    Ok(Some((bytes, doc, left)))
}
