//! Takes tracks out of the finished document.
//!
//! Every list with one row for each track has the number of its rows right ahead
//! of the first one. Groups and strips have the places of their tracks, audio tracks
//! those of their playlists, and folders the identifiers. This is how five real sessions
//! are, and any other layout keeps its tracks.
//!
//! Clips and recordings of the opened file stay in it, which can have some that no
//! track uses. Those that came later go with their last clip, however that went.
//! Clips can also say which track they were made on. Real sessions have such marks
//! for tracks that are gone, so they stay as well. Sends lead to buses and not to
//! tracks.
use super::{
    container::{Block, Container, unmask},
    desk,
    document::Document,
    index, marks,
    mixer::{Id, Kind, TAG},
    numbers::{Numbers, Of},
    order::{self, unknown, whole},
    save::{Home, Homes, Origin, origin},
    seen,
};
use brotools_engine::{Result, Session};
use std::collections::{BTreeMap, BTreeSet};

/// The document with everything that goes, at the places it had.
struct Cuts {
    data: Vec<u8>,
    spans: BTreeMap<usize, usize>,
    /// How many of the first rows of a list stay, by where it starts.
    lists: BTreeMap<u32, Vec<u32>>,
}
/// What goes, in order, with the bytes that go ahead of each.
struct Gaps(Vec<(usize, usize, usize)>);
impl Gaps {
    fn new(spans: &BTreeMap<usize, usize>) -> Self {
        let mut all = 0;
        let sum = spans.iter().map(|(from, to)| {
            all += to - from;
            (*from, *to, all - (to - from))
        });
        Self(sum.collect())
    }
    /// The last one that starts ahead of this place.
    fn near(&self, at: usize) -> Option<&(usize, usize, usize)> {
        self.0[..self.0.partition_point(|g| g.0 < at)].last()
    }
    fn gone(&self, at: usize) -> bool {
        self.near(at + 1).is_some_and(|g| at < g.1)
    }
    /// Bytes of those that start ahead of this place.
    fn ahead(&self, at: usize) -> usize {
        self.near(at).map_or(0, |(from, to, sum)| sum + to - from)
    }
}
impl Cuts {
    fn new(c: &Container) -> Self {
        Self {
            data: c.data().to_vec(),
            spans: BTreeMap::new(),
            lists: BTreeMap::new(),
        }
    }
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
        let mut left = 0;
        let counts = stay.iter().map(|stay| {
            left += u32::from(*stay);
            left
        });
        self.lists
            .insert(start, [0].into_iter().chain(counts).collect());
        Ok(())
    }
    /// Blocks around something that goes get smaller.
    fn shrink(&mut self, gaps: &Gaps, blocks: &[Block]) -> Result<()> {
        for block in blocks {
            let span = whole(block);
            let lack = gaps.ahead(span.end) - gaps.ahead(span.start + 1);
            if lack == 0 || gaps.gone(span.start) {
                continue;
            }
            // Counts the kind as well.
            let size = u32::try_from(block.body.len() + 2 - lack)?;
            self.put(span.start + 3, &size.to_le_bytes());
            self.shrink(gaps, &block.children)?;
        }
        Ok(())
    }
}

/// Strips of tracks that the session does not have any more, with nothing left of
/// them, like one side.
pub(super) fn missing(doc: &Document, homes: &Homes, now: &Session) -> Result<Vec<usize>> {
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
    let mut numbers = short.iter().map(|s| s.number).collect::<Vec<_>>();
    let rest = (0..all).filter(|&n| stay[n]).collect::<Vec<_>>();
    for (n, new) in rest.iter().zip(order::numbered(&numbers, &rest)?) {
        numbers[*n] = new;
    }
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
        if r.u32()? != 0 || r.u32()? != TAG {
            return Err(unknown());
        }
        r.skip(8)?;
        let wide = r.take(7)?.to_vec();
        if wide != [wide[0], 0, wide[0], 0, 0, 0, 0] {
            return Err(unknown());
        }
        // Newer sessions have the numbers once more, and then one of these ends.
        let again = row.body.end - r.rest().len();
        let twice = !r.rest().is_empty();
        let ends = [[wide[0], 0, 0, 0, 0, 0]; 2];
        let end = r.rest().get(4 * count..).unwrap_or(&[1]);
        if twice && end != &ends[0][..5] && end != ends[1] {
            return Err(unknown());
        }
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
    // The first one shows the tempo of the session.
    if stay.first() == Some(&false) || stay.len() != doc.midi_playlists.len() {
        return Err(unknown());
    }
    let list = c.top(0x1058)?.ok_or_else(unknown)?;
    cuts.rows(list, &c.list(list, 0x1057)?, stay)
}
/// Each track has a number in a window layout. What it stands for is unknown. In
/// five real sessions they are those from zero up to the number of tracks, each
/// once and in no order that shows. So those that are left close ranks, and any
/// others keep the tracks.
fn layout(c: &Container, rows: &[&Block], stay: &[bool], cuts: &mut Cuts) -> Result<()> {
    let number = |row: &&Block| c.read(row).u16().map(usize::from);
    let numbers = rows.iter().map(number).collect::<Result<Vec<_>>>()?;
    let mut tracks = vec![None; rows.len()];
    for (track, &number) in numbers.iter().enumerate() {
        let place = tracks.get_mut(number).ok_or_else(unknown)?;
        if place.replace(track).is_some() {
            return Err(unknown());
        }
    }
    let left = tracks.into_iter().flatten().filter(|&t| stay[t]);
    for (new, track) in left.enumerate() {
        cuts.put(rows[track].body.start, &u16::try_from(new)?.to_le_bytes());
    }
    Ok(())
}
/// Strips that a list of MIDI inputs or outputs names by an identifier. Nothing says
/// yet what becomes of such a row when its track goes, so these stay.
pub(super) fn with_ports(c: &Container) -> Result<BTreeSet<usize>> {
    let ports = order::ports(c)?;
    let strips = &c.top(0x2624)?.ok_or_else(unknown)?.children;
    let named = strips.iter().enumerate();
    let named = named.filter(|(_, strip)| order::has_port(c, strip, &ports));
    Ok(named.map(|(n, _)| n).collect())
}
/// Strips that own paths of the session. Those would be left without their track.
pub(super) fn with_paths(c: &Container, doc: &Document) -> Result<BTreeSet<usize>> {
    let owners = marks::owners(c)?;
    let mixer = doc.mixer.as_ref().ok().and_then(|m| m.as_ref());
    let strips = mixer.ok_or_else(unknown)?.strips.iter().enumerate();
    Ok(strips
        .filter(|(_, s)| owners.contains(&s.id))
        .map(|(n, _)| n)
        .collect())
}
/// Groups can lose tracks, but none was ever seen without any. Nor was one that had
/// lost its VCA master.
fn groups(c: &Container, doc: &Document, stay: &[bool], cuts: &mut Cuts) -> Result<()> {
    for group in order::linked_groups(c, doc)? {
        if let Some((at, row)) = group.link() {
            // The master is no track here, so this is a second line of defence.
            if !stay[row] {
                return Err(unknown());
            }
            let new = stay[..row].iter().filter(|s| **s).count();
            cuts.put(at, &u16::try_from(new)?.to_le_bytes());
        }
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

/// Those of the missing strips that can go. A folder goes with all that is in it,
/// or stays with some of that, and no group loses its last track.
fn possible(c: &Container, doc: &Document, missing: &[usize]) -> Result<BTreeSet<usize>> {
    let mixer = doc.mixer.as_ref().ok().and_then(|m| m.as_ref());
    let strips = &mixer.ok_or_else(unknown)?.strips;
    let count = strips.len();
    let groups = order::linked_groups(c, doc)?;
    // A list that cannot be read could name any track.
    let ports = with_ports(c)?;
    let paths = with_paths(c, doc)?;
    // No track ahead of such a row can go without another one in it.
    if seen::unseen(c).is_some() {
        return Err(unknown());
    }
    // Without its clips another track could get a gain that had no room.
    if doc.levels.is_short() {
        return Err(unknown());
    }
    let held = order::held_rows(c)?.last().copied();
    let mut whole = vec![false; count];
    missing.iter().for_each(|&n| whole[n] = true);
    // Lists that only some tracks are in hold no others back.
    let (tracks, lists) = (doc.tracks.len(), doc.midi_playlists.len());
    let mut cuts = Cuts::new(c);
    let audio = audio(c, doc, &vec![true; tracks], &mut cuts).is_ok();
    let midi = midi(c, doc, &vec![true; lists], &mut cuts).is_ok();
    let first = strips.iter().position(|s| s.kind == Kind::Instrument);
    // Nothing says yet how to take the other playlists of a track along.
    let several = Numbers::read(c, doc)?.several;
    for (n, strip) in strips.iter().enumerate() {
        whole[n] &= match strip.kind {
            Kind::Audio => audio,
            Kind::Instrument => midi && Some(n) != first,
            _ => true,
        };
        whole[n] &= !several.contains(&n) && !ports.contains(&n) && !paths.contains(&n);
        whole[n] &= held.is_none_or(|last| n > last);
    }
    let ids = strips.iter().map(|s| s.id).collect::<Vec<_>>();
    let folders = order::folders(c, &ids)?;
    let inside = order::nested(count, &folders).ok_or_else(unknown)?;
    let mut parents = vec![None; count];
    for (folder, tracks) in &folders {
        tracks.iter().for_each(|&t| parents[t] = Some(*folder));
    }
    // Folders lie ahead of what they hold.
    for n in (0..count).rev() {
        whole[n] &= inside[n].iter().all(|&t| whole[t]);
    }
    let mut left = groups.iter().map(|g| g.tracks.len()).collect::<Vec<_>>();
    let mut of = vec![vec![]; count];
    for (n, group) in groups.iter().enumerate() {
        group.tracks.iter().for_each(|&t| of[t].push(n));
    }
    let mut rest = inside.iter().map(Vec::len).collect::<Vec<_>>();
    let top = |&n: &usize| whole[n] && !parents[n].is_some_and(|p: usize| whole[p]);
    let mut next = (0..count).rev().filter(top).collect::<Vec<_>>();
    let mut gone = BTreeSet::new();
    while let Some(root) = next.pop() {
        let mut all = vec![root];
        let mut taken = BTreeMap::<usize, usize>::new();
        let mut at = 0;
        while let Some(&n) = all.get(at) {
            all.extend(&inside[n]);
            of[n]
                .iter()
                .for_each(|g| *taken.entry(*g).or_default() += 1);
            at += 1;
        }
        let last = parents[root].is_some_and(|p| rest[p] == 1);
        if last || taken.iter().any(|(g, n)| left[*g] == *n) {
            next.extend(inside[root].iter().rev());
            continue;
        }
        taken.iter().for_each(|(g, n)| left[*g] -= n);
        parents[root].into_iter().for_each(|p| rest[p] -= 1);
        gone.extend(all);
    }
    Ok(gone)
}

/// The document without these strips, or an error if some list cannot do that.
pub(super) fn without(c: &Container, doc: &Document, gone: &BTreeSet<usize>) -> Result<Vec<u8>> {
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
    // Behind the tracks are other playlists of those that stay.
    let of = |kind: Kind, all: usize| {
        let strips = mixer.strips.iter().zip(&stay).filter(|s| s.0.kind == kind);
        let mut out = strips.map(|s| *s.1).collect::<Vec<_>>();
        out.resize(all.max(out.len()), true);
        out
    };
    let mut cuts = Cuts::new(c);
    track_list(c, &ids, &stay, &mut cuts)?;
    if let Some((list, rows)) = order::all_tracks(c, &ids)? {
        cuts.rows(list, &rows, &stay)?;
    }
    let strips = c.top(0x2624)?.ok_or_else(unknown)?;
    cuts.rows(strips, &strips.children.iter().collect::<Vec<_>>(), &stay)?;
    let sound = of(Kind::Audio, doc.tracks.len());
    if sound.contains(&false) {
        audio(c, doc, &sound, &mut cuts)?;
    }
    let notes = of(Kind::Instrument, doc.midi_playlists.len());
    if notes.contains(&false) {
        midi(c, doc, &notes, &mut cuts)?;
    }
    let numbers = Numbers::read(c, doc)?;
    if gone.iter().any(|n| numbers.several.contains(n)) {
        return Err(unknown());
    }
    // How many stay ahead of each.
    let ahead = |stay: &[bool]| {
        let mut left = 0;
        let count = |stay: &bool| {
            left += usize::from(*stay);
            left - usize::from(*stay)
        };
        stay.iter().map(count).collect::<Vec<_>>()
    };
    let (tracks, sound, notes) = (ahead(&stay), ahead(&sound), ahead(&notes));
    let left = |of, old: usize| match of {
        Of::Tracks => tracks[old],
        Of::Audio => sound[old],
        Of::Midi => notes[old],
    };
    for (at, bytes) in numbers.renewed(left)? {
        cuts.put(at, &bytes);
    }
    for at in marks::places(c, ids.len())? {
        let left = stay.iter().filter(|s| **s).count();
        cuts.count(at - 4, stay.len(), left)?;
        for (n, _) in stay.iter().enumerate().filter(|(_, stay)| !**stay) {
            cuts.spans.insert(at + n, at + n + 1);
        }
    }
    for (list, rows) in order::marks_and_layouts(c, ids.len())? {
        if rows.iter().any(|r| r.kind == order::LAYOUT) {
            layout(c, &rows, &stay, &mut cuts)?;
        }
        cuts.rows(list, &rows, &stay)?;
    }
    groups(c, doc, &stay, &mut cuts)?;
    folders(c, &ids, &stay, &mut cuts)?;
    let (index, tables) = c.blocks.split_last().ok_or_else(unknown)?;
    let gaps = Gaps::new(&cuts.spans);
    cuts.shrink(&gaps, tables)?;
    let place = |old: u32| Ok(old - u32::try_from(gaps.ahead(old as usize))?);
    let gone = |old: u32| gaps.gone(old as usize);
    let rows = |list: u32, row: u32| match cuts.lists.get(&list) {
        Some(left) => left[left.len().min(row as usize + 1) - 1],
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
    stay: bool,
) -> Result<Option<(Vec<u8>, Document, Homes)>> {
    let missing = missing(doc, homes, now).unwrap_or_default();
    if missing.is_empty() || stay {
        return Ok(None);
    }
    let c = Container::parse(raw)?;
    let gone = possible(&c, doc, &missing).unwrap_or_default();
    if gone.is_empty() {
        return Ok(None);
    }
    let Ok(bytes) = without(&c, doc, &gone) else {
        return Ok(None);
    };
    let left = homes.iter().filter(|h| !gone.contains(&h.strip));
    let left = left.map(|h| Home {
        strip: h.strip - gone.range(..h.strip).count(),
        ..*h
    });
    let left = left.collect();
    let doc = Document::decode(&bytes)?;
    Ok(Some((bytes, doc, left)))
}
