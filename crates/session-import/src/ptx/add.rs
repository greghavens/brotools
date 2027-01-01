//! Puts new audio tracks into the finished document.
//!
//! Much of a track is not known. Each new one starts as a copy of a track with the
//! same number of channels, behind all others in every list that has tracks, so no
//! row of another track changes. The identifier is new. What the copy has of its own
//! is written afterwards like any other edit.
use super::{
    clips::random,
    container::{Block, Container, Cursor, unmask},
    desk,
    document::Document,
    index::{self, Copied},
    looks, marks,
    mixer::{Id, Kind, Strip, TAG},
    names,
    numbers::{self, Numbers, Of},
    order::{self, unknown, whole},
    remove,
    save::{Home, Tracks},
    tree::{self, Node, Part},
};
use brotools_engine::{Result, Session, sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

/// What groups have behind their tracks if every track is in them.
const EVERY: [u8; 10] = [0xfe, 0xff, 0x10, 0x80, 1, 0, 0, 0, 0, 0];

/// Bytes that go in at one place of the old document.
struct Piece {
    at: usize,
    bytes: Vec<u8>,
    /// The smallest block that gets longer by them.
    inside: Range<usize>,
    /// The row they were made from, and their number in its list.
    from: Option<(Range<usize>, usize)>,
    /// That list counts it. The first set of tracks lies ahead of the counted rows.
    counted: bool,
}
struct Pieces {
    data: Vec<u8>,
    all: Vec<Piece>,
    /// How many rows lists had, by where they start. All get one or two more.
    lists: BTreeMap<u32, (u32, u32)>,
    ids: [Id; 2],
    /// Where the old document has the identifier of the track as such.
    own: Vec<usize>,
}
impl Pieces {
    fn put(&mut self, at: usize, bytes: &[u8]) {
        self.data[at..at + bytes.len()].copy_from_slice(bytes);
    }
    /// The identifier of the track is next, in a block that ends here.
    fn identified(&mut self, r: &mut Cursor, end: usize) -> Result<()> {
        if r.u32()? != TAG || r.take(8)? != self.ids[0] {
            return Err(unknown());
        }
        self.own.push(end - r.rest().len() - self.ids[0].len());
        Ok(())
    }
    /// Takes the number of rows up, if it is what is there.
    fn count(&mut self, at: usize, old: usize, new: usize) -> Result<()> {
        let said = self.data.get(at..at + 4).ok_or_else(unknown)?;
        if said != u32::try_from(old)?.to_le_bytes() {
            return Err(unknown());
        }
        self.put(at, &u32::try_from(new)?.to_le_bytes());
        Ok(())
    }
    /// Bytes of the old document for the new track. Only the fields that
    /// name the track get the new identifier. Those of paths have the same mark, so the
    /// same bytes anywhere else are not understood.
    fn renamed(&self, c: &Container, span: Range<usize>) -> Result<Vec<u8>> {
        let start = span.start;
        let mut out = c.data()[span].to_vec();
        let [from, to] = &self.ids;
        let mut at = 0;
        while let Some(own) = out.get(at..at + from.len()) {
            if own == from {
                if !self.own.contains(&(start + at)) {
                    return Err(unknown());
                }
                out[at..at + from.len()].copy_from_slice(to);
                at += from.len();
            } else {
                at += 1;
            }
        }
        Ok(out)
    }
    /// Copies rows of a list behind its last one. Changes are places in the old
    /// document, with what the copy has there.
    fn rows(
        &mut self,
        c: &Container,
        list: &Block,
        rows: &[&Block],
        models: &[usize],
        changes: &[(usize, Vec<u8>)],
    ) -> Result<()> {
        let spans = rows.iter().map(|r| whole(r)).collect::<Vec<_>>();
        let adjoin = spans.windows(2).all(|w| w[0].end == w[1].start);
        let (Some(first), Some(last)) = (spans.first(), spans.last()) else {
            return Err(unknown());
        };
        if !adjoin || first.start < list.body.start + 4 {
            return Err(unknown());
        }
        let new = rows.len() + models.len();
        self.count(first.start - 4, rows.len(), new)?;
        let lengths = (rows.len().try_into()?, new.try_into()?);
        self.lists.insert(whole(list).start.try_into()?, lengths);
        self.behind(c, list, last.end, &spans, models, changes)?;
        let own = self.all.iter_mut().rev().take(models.len());
        own.for_each(|p| p.counted = true);
        Ok(())
    }
    fn behind(
        &mut self,
        c: &Container,
        list: &Block,
        at: usize,
        spans: &[Range<usize>],
        models: &[usize],
        changes: &[(usize, Vec<u8>)],
    ) -> Result<()> {
        for (n, &model) in models.iter().enumerate() {
            let span = spans.get(model).ok_or_else(unknown)?.clone();
            let mut bytes = self.renamed(c, span.clone())?;
            for (place, new) in changes.iter().filter(|c| span.contains(&c.0)) {
                let place = place - span.start;
                let own = bytes.get_mut(place..place + new.len());
                own.ok_or_else(unknown)?.copy_from_slice(new);
            }
            self.all.push(Piece {
                at,
                bytes,
                inside: whole(list),
                from: Some((span, spans.len() + n + 1)),
                counted: false,
            });
        }
        Ok(())
    }
    fn grow(&mut self, blocks: &[Block]) -> Result<()> {
        for block in blocks {
            let span = whole(block);
            let own = |p: &&Piece| span.start <= p.inside.start && p.inside.end <= span.end;
            let more = self.all.iter().filter(own).map(|p| p.bytes.len());
            let more = more.sum::<usize>();
            if more > 0 {
                // Counts the kind as well.
                let size = u32::try_from(block.body.len() + 2 + more)?;
                self.put(span.start + 3, &size.to_le_bytes());
                self.grow(&block.children)?;
            }
        }
        Ok(())
    }
}

/// A number of a marker can be the row of the new track.
pub(super) const MARKER: &str =
    "a marker in the file has a number that may stand for the new track";

/// The identifier that comes from this text.
pub(super) fn identifier(seed: &str) -> Id {
    let hash = sha256(seed.as_bytes());
    let number = u64::from_str_radix(&hash[..16], 16).unwrap_or_default();
    number.to_be_bytes()
}

/// Where a row about a track has the identifier of it. Newer sessions repeat it there.
fn marked<'a>(c: &'a Container, row: &Block, id: &'a Id) -> impl Iterator<Item = usize> + 'a {
    let (start, mark) = (row.body.start, TAG.to_le_bytes());
    let all = c.data()[row.body.clone()].windows(mark.len() + id.len());
    let own = all
        .enumerate()
        .filter(move |(_, w)| w.strip_prefix(&mark) == Some(id));
    own.map(move |(at, _)| start + at + mark.len())
}
fn track_list(c: &Container, ids: &[Id], model: usize, out: &mut Pieces) -> Result<()> {
    let list = c.top(0x2519)?.ok_or_else(unknown)?;
    let rows = list.of(0x251a).collect::<Vec<_>>();
    let all = ids.len();
    let short = order::short_list(c, list, &rows, ids)?;
    let shown = short.iter().map(|s| s.number).collect::<Vec<_>>();
    let order = (0..all).chain([model]).collect::<Vec<_>>();
    // A track out of sight has no number, and neither has a copy of it.
    let own = *order::numbered(&shown, &order)?
        .last()
        .ok_or_else(unknown)?;
    if shown[model] == 0 {
        return Err(unknown());
    }
    // Each has the identifier right ahead of the number.
    out.own.push(short[model].at - ids[model].len());
    let mut changes = vec![(short[model].at, u16::try_from(own)?.to_le_bytes().to_vec())];
    for half in [model, model + all] {
        let at = order::number_in(c, rows[half], &ids[model], shown[model])?;
        out.own.extend(marked(c, rows[half], &ids[model]));
        changes.push((at, own.to_le_bytes().to_vec()));
    }
    let (first, second) = rows.split_at(all);
    let start = whole(first[0]).start;
    let end = whole(first[all - 1]).end;
    if short[all - 1].span.end != start || end + 4 != whole(second[0]).start {
        return Err(unknown());
    }
    out.count(list.body.start + 16, all, all + 1)?;
    let spans = short.iter().map(|s| s.span.clone()).collect::<Vec<_>>();
    out.behind(c, list, start, &spans, &[model], &changes)?;
    // The short form is not one of blocks.
    out.all.last_mut().ok_or_else(unknown)?.from = None;
    let spans = first.iter().map(|r| whole(r)).collect::<Vec<_>>();
    out.behind(c, list, end, &spans, &[model], &changes)?;
    out.rows(c, list, second, &[model], &changes)
}
/// The row of the track and those of its playlists, which nothing else has.
fn audio(c: &Container, doc: &Document, own: usize, seed: &str, out: &mut Pieces) -> Result<()> {
    let list = c.top(0x1015)?.ok_or_else(unknown)?;
    let rows = c.list(list, 0x1014)?;
    let (row, track) = (rows[own], &doc.tracks[own]);
    let single = track.channels.iter().all(|n| {
        let uses = doc.tracks.iter().flat_map(|t| &t.channels);
        uses.filter(|m| *m == n).count() == 1
    });
    if rows.len() != doc.tracks.len() || !single {
        return Err(unknown());
    }
    let mut r = c.read(row);
    r.text()?;
    r.skip(1)?;
    let count = r.u32()? as usize;
    let first = row.body.end - r.rest().len();
    if count != track.channels.len() {
        return Err(unknown());
    }
    for &n in &track.channels {
        if usize::from(r.u16()?) != n {
            return Err(unknown());
        }
    }
    // The identifier with its mark, and the width.
    r.skip(4)?;
    if r.u32()? != TAG {
        return Err(unknown());
    }
    let id = row.body.end - r.rest().len();
    let own_id = r.take(size_of::<Id>())? == out.ids[0];
    r.skip(7)?;
    let again = row.body.end - r.rest().len();
    let twice = !r.rest().is_empty();
    let mut changes = Vec::new();
    match own_id {
        true => out.own.push(id),
        // In real sessions no two of these rows share theirs.
        false => changes.push((id, identifier(&format!("{seed} playlists")).to_vec())),
    }
    for (n, &old) in track.channels.iter().enumerate() {
        let new = doc.playlists.len() + n;
        changes.push((first + 2 * n, u16::try_from(new)?.to_le_bytes().to_vec()));
        if twice {
            if r.u32()? as usize != old {
                return Err(unknown());
            }
            changes.push((again + 4 * n, u32::try_from(new)?.to_le_bytes().to_vec()));
        }
    }
    out.rows(c, list, &rows, &[own], &changes)?;
    let list = c.top(0x1054)?.ok_or_else(unknown)?;
    let rows = c.list(list, 0x1052)?;
    if rows.len() != doc.playlists.len() {
        return Err(unknown());
    }
    out.rows(c, list, &rows, &track.channels, &[])
}

/// How many sends a strip has room for.
const SENDS: usize = 10;
/// Where the strip of an audio track has a number for each of its sends.
fn send_numbers(c: &Container, strip: &Block) -> Result<(usize, [u32; SENDS])> {
    let body = strip.only(0x261b)?;
    let feeds = body.of(0x260d).collect::<Vec<_>>();
    let mut r = c.after(body, feeds.last().ok_or_else(unknown)?);
    // The number of sends sits ahead of the first one.
    r.skip(if feeds.len() == 1 { 4 } else { 2 })?;
    if usize::from(r.u16()?) != SENDS {
        return Err(unknown());
    }
    let at = body.body.end - r.rest().len();
    let mut out = [0; SENDS];
    for n in &mut out {
        *n = r.u32()?;
    }
    Ok((at, out))
}
/// Numbers and identifiers that every strip has for itself. That new ones may have any
/// value nothing else has is inferred from five real sessions, as is that the numbers
/// go on behind the highest one.
fn own_marks(
    c: &Container,
    strips: &[&Block],
    model: usize,
    seed: &str,
) -> Result<Vec<(usize, Vec<u8>)>> {
    let (at, old) = send_numbers(c, strips[model])?;
    let follow = |w: &[u32]| w[0].checked_add(1) == Some(w[1]);
    if !old.windows(2).all(follow) {
        return Err(unknown());
    }
    // Strips of other kinds have theirs in other places.
    let mut last = old[SENDS - 1];
    for strip in strips {
        let body = strip.of(0x261b).next().unwrap_or(strip);
        if let Some(feed) = body.of(0x260d).last() {
            let mut r = c.after(body, feed);
            r.skip(if body.of(0x260d).count() == 1 { 4 } else { 2 })?;
            for _ in 0..r.u16()? {
                last = last.max(r.u32()?);
            }
        }
    }
    let mut out = Vec::new();
    for n in 0..SENDS {
        let more = u32::try_from(n + 1)?;
        let new = last.checked_add(more).ok_or_else(unknown)?;
        out.push((at + 4 * n, new.to_le_bytes().to_vec()));
    }
    // A run of random identifiers, one for each send.
    const SIZE: usize = 16;
    let body = strips[model].only(0x261b)?;
    let from = at + 4 * SENDS;
    // Older sessions have one more block behind them.
    let next = body.children.iter().map(|b| whole(b).start);
    let end = next.filter(|s| *s >= from).min().unwrap_or(body.body.end);
    let tail = c.data().get(from..end).ok_or_else(unknown)?;
    let all = |run: &&[u8]| run.chunks(SIZE).all(|id| id.try_into().is_ok_and(random));
    let runs = tail.windows(SIZE * SENDS).enumerate();
    let mut runs = runs.filter(|(_, run)| all(run));
    let (Some((first, run)), None) = (runs.next(), runs.next()) else {
        return Err(unknown());
    };
    for (n, old) in run.chunks(SIZE).enumerate() {
        if c.data().windows(SIZE).filter(|w| *w == old).count() != 1 {
            return Err(unknown());
        }
        let hash = sha256(format!("{seed} send {n}").as_bytes());
        let number = u128::from_str_radix(&hash[..32], 16)?;
        let mut new = number.to_be_bytes();
        new[6] = new[6] & 0x0f | 0x40;
        new[8] = new[8] & 0x3f | 0x80;
        out.push((from + first + SIZE * n, new.to_vec()));
    }
    Ok(out)
}

/// The document with a copy of this audio track or Aux Input behind all others, or an error if
/// some list cannot have one more. What the copy has for itself comes from `seed`.
pub(super) fn copied(raw: &[u8], doc: &Document, model: usize, seed: &str) -> Result<Vec<u8>> {
    let c = Container::parse(raw)?;
    let c = &c;
    let mixer = doc.mixer.as_ref().ok().and_then(|m| m.as_ref());
    let mixer = mixer.ok_or_else(unknown)?;
    let ids = mixer.strips.iter().map(|s| s.id).collect::<Vec<_>>();
    let all = ids.len();
    let sound = mixer.strips.iter().filter(|s| s.kind == Kind::Audio);
    // Other playlists of tracks lie behind the rows of these and would move.
    let plain = sound.count() == doc.tracks.len() && desk::matches(mixer, doc);
    let single = ids.iter().filter(|i| **i == ids[model]).count() == 1;
    let kind = mixer.strips.get(model).map(|s| s.kind);
    // A path with the same identifier could be meant as well.
    let path = mixer.paths.contains_key(&ids[model]);
    let kind = kind.filter(|k| matches!(k, Kind::Audio | Kind::Auxiliary));
    if !plain || !single || path || kind.is_none() {
        return Err(unknown());
    }
    let sounds = kind == Some(Kind::Audio);
    let ahead = mixer.strips[..model].iter();
    let own = ahead.filter(|s| s.kind == Kind::Audio).count();
    let mut out = Pieces {
        data: c.data().to_vec(),
        all: vec![],
        lists: BTreeMap::new(),
        ids: [ids[model], identifier(seed)],
        own: vec![],
    };
    let new = out.ids[1];
    if c.data().windows(new.len()).any(|w| w == new) {
        return Err(unknown());
    }
    track_list(c, &ids, model, &mut out)?;
    if let Some((list, rows)) = order::all_tracks(c, &ids)? {
        let mut r = c.read(rows[model]);
        r.skip(4)?;
        r.text()?;
        r.skip(4)?;
        out.identified(&mut r, rows[model].body.end)?;
        out.rows(c, list, &rows, &[model], &[])?;
    }
    let strips = c.top(0x2624)?.ok_or_else(unknown)?;
    let rows = strips.children.iter().collect::<Vec<_>>();
    // The strip says what a list of ports or another row calls it.
    let ports = order::ports(c)?;
    // No row of another track changes, so only what is copied must not name one.
    let own_strip = std::slice::from_ref(rows[model]);
    if order::has_port(c, rows[model], &ports) || !order::held_in(c, own_strip)?.is_empty() {
        return Err(unknown());
    }
    let title = rows[model].only(0x261b)?.only(0x102d)?.only(0x2619)?;
    let mut r = c.read(title);
    r.text()?;
    r.skip(7)?;
    out.identified(&mut r, title.body.end)?;
    out.own.extend(marked(c, title, &ids[model]));
    if sounds {
        out.own.extend(numbers::listed(c, rows[model])?);
    }
    let numbers = Numbers::read(c, doc)?;
    if numbers.several.contains(&model) {
        return Err(unknown());
    }
    let span = whole(rows[model]);
    let changes = numbers.renewed(|of, old| match of {
        Of::Tracks if old == model => all,
        Of::Audio if old == own => doc.tracks.len(),
        _ => old,
    })?;
    let changes = changes.into_iter().filter(|c| span.contains(&c.0));
    let mut changes = changes.map(|(at, b)| (at, b.to_vec())).collect::<Vec<_>>();
    changes.extend(own_marks(c, &rows, model, seed)?);
    out.rows(c, strips, &rows, &[model], &changes)?;
    if sounds {
        audio(c, doc, own, seed, &mut out)?;
    }
    let mut markers = Vec::new();
    for (list, rows) in order::marks_and_layouts(c, all)? {
        let mut changes = Vec::new();
        if rows.iter().any(|r| r.kind == order::LAYOUT) {
            // Each has another number below the number of tracks, for what is unknown.
            let numbers = rows.iter().map(|r| c.read(r).u16().map(usize::from));
            let mut numbers = numbers.collect::<Result<Vec<_>>>()?;
            numbers.sort_unstable();
            if !numbers.into_iter().eq(0..all) {
                return Err(unknown());
            }
            let number = u16::try_from(all)?.to_le_bytes().to_vec();
            changes.push((rows[model].body.start, number));
            if !order::held_in(c, std::slice::from_ref(rows[model]))?.is_empty() {
                return Err(unknown());
            }
        } else {
            markers.push(whole(list));
        }
        out.rows(c, list, &rows, &[model], &changes)?;
    }
    for at in marks::places(c, all)? {
        out.count(at - 4, all, all + 1)?;
        let inside = markers.iter().find(|m| m.contains(&at));
        out.all.push(Piece {
            at: at + all,
            bytes: vec![c.data()[at + model]],
            inside: inside.ok_or_else(unknown)?.clone(),
            from: None,
            counted: false,
        });
    }
    let listed = c.top(0x202b)?.map_or(&[][..], |l| &l.children);
    for (group, block) in order::known_groups(c, doc)?.into_iter().zip(listed) {
        let count = group.tracks.len();
        let end = group.start + 2 * count;
        if c.data().get(end..end + EVERY.len()) != Some(&EVERY) {
            continue;
        }
        if count != all {
            return Err(unknown());
        }
        out.count(group.start - 4, all, all + 1)?;
        out.all.push(Piece {
            at: end,
            bytes: u16::try_from(all)?.to_le_bytes().to_vec(),
            inside: whole(block),
            from: None,
            counted: false,
        });
    }
    let (index, tables) = c.blocks.split_last().ok_or_else(unknown)?;
    out.grow(tables)?;
    out.all.sort_by_key(|p| p.at);
    let mut made = Vec::new();
    let (mut at, mut copies) = (0, Vec::new());
    for piece in &out.all {
        made.extend(&out.data[at..piece.at]);
        at = piece.at;
        if let Some((from, row)) = &piece.from {
            copies.push(Copied {
                from: from.start.try_into()?..from.end.try_into()?,
                to: made.len().try_into()?,
                row: u32::try_from(*row)?,
                list: match piece.counted {
                    true => Some(piece.inside.start.try_into()?),
                    false => None,
                },
            });
        }
        made.extend(&piece.bytes);
    }
    made.extend(&out.data[at..whole(index).start]);
    let place = |old: u32| {
        let ahead = out.all.iter().take_while(|p| p.at <= old as usize);
        let more = ahead.map(|p| p.bytes.len()).sum::<usize>();
        Ok(old + u32::try_from(more)?)
    };
    let rows = |list: u32| out.lists.get(&list).copied();
    let own = made.len();
    made.extend(index::lengthen(c.data(), index, &copies, place, rows)?);
    // Finds every block on its own, and has to come to the same places.
    let found = index::refresh(made.clone(), Some(u32::MAX))?;
    if found[own..] != made[own..] {
        return Err(unknown());
    }
    let bytes = unmask(&found);
    // Taking tracks out has the strictest rules, so the new one has to follow them. A
    // number of a marker can be the row of a track only now, for one.
    let longer = Document::decode(&bytes)?;
    let new = Container::parse(&bytes)?;
    if marks::places(&new, all + 1).is_err() {
        return Err(MARKER.into());
    }
    match remove::without(&new, &longer, &BTreeSet::from([all]))? == raw {
        true => Ok(bytes),
        false => Err(unknown()),
    }
}

const SLOT: u16 = 0x2625;
/// Empties the insert slots of this strip. Each strip has eleven, and an empty one is a
/// block of its own kind with one more in it and nothing else, in all strips of five real
/// sessions.
fn unplug(tree: &mut tree::Document, strip: usize) -> Result<()> {
    let row = tree.table(0x2624)?.nodes().nth(strip).ok_or_else(unknown)?;
    let rack = row.child(0x261b)?.child(0x2627)?;
    let slots = rack.nodes().map(|n| n.kind).collect::<Vec<_>>();
    if slots.len() != 11 || slots.iter().any(|k| ![0x2616, 0x2617, SLOT].contains(k)) {
        return Err(unknown());
    }
    let empty = rack.of(SLOT).collect::<Vec<_>>();
    let plain = |n: &&Node| match &n.parts[..] {
        [Part::Node(inner)] => inner.kind == 0x2626 && inner.parts.is_empty(),
        _ => false,
    };
    if !empty.iter().all(plain) || !empty.windows(2).all(|w| w[0] == w[1]) {
        return Err(unknown());
    }
    let model = (*empty.first().ok_or_else(unknown)?).clone();
    rack.nodes().for_each(|n| n.clone_from(&model));
    Ok(())
}
/// The document with one more track behind all others, that has nothing of its model but
/// the width and where it leads. Its name is one that no track has.
pub(super) fn placed(
    raw: &[u8],
    doc: &Document,
    model: usize,
    seed: &str,
    now: &Session,
) -> Result<Vec<u8>> {
    let long = copied(raw, doc, model, seed)?;
    let leads = |s: &Strip| {
        let to = s.main.iter().flat_map(|m| &m.to);
        to.map(|p| p.id).collect::<Vec<_>>()
    };
    let old = doc.mixer.as_ref().ok().and_then(|m| m.as_ref());
    let output = old.and_then(|m| m.strips.get(model)).map(leads);
    let doc = Document::decode(&long)?;
    let mixer = doc.mixer.as_ref().ok().and_then(|m| m.as_ref());
    let strips = &mixer.ok_or_else(unknown)?.strips;
    let last = strips.len() - 1;
    // An Aux Input has no playlists.
    let sounds = strips[last].kind == Kind::Audio;
    let channels = doc.tracks.last().filter(|_| sounds);
    let channels = channels.map_or(&[][..], |t| &t.channels);
    let mut tree = tree::Document::read(&long)?;
    unplug(&mut tree, last)?;
    let [mut own, mut bare] = [(); 2].map(|()| super::track(String::new(), 0., vec![]));
    own.props.comments.clone_from(&strips[last].look.comments);
    own.props.file_color = strips[last].look.color;
    bare.props.file_color = Some(looks::NONE);
    _ = looks::write(&mut tree, (last, &strips[last]), (&own, &bare));
    let playlists = tree.table(0x1054)?.nodes().filter(|n| n.kind == 0x1052);
    for (n, list) in playlists.enumerate() {
        if channels.contains(&n) {
            let size = u32::from_le_bytes(list.head(4)?[..4].try_into()?);
            list.refill(4 + size as usize, 0x1050, vec![], true)?;
        }
    }
    // The rules for new names are those for any other track.
    let name = format!("New {}", &seed[..16]);
    let home = Home {
        strip: last,
        origin: 0,
        pans: true,
    };
    let session = |name: &str| {
        let mut track = super::track(name.into(), 0., vec![]);
        track.origin = Some(home.origin);
        Session {
            tracks: vec![track],
            locations: vec![],
            ..now.clone()
        }
    };
    let (old, new) = (session(&strips[last].name), session(&name));
    let homes = &vec![home];
    names::rename(&mut tree, &doc, homes, &old, &Tracks::of(&new))?;
    let bytes = tree.write()?;
    let made = Document::decode(&bytes)?;
    let mixer = made.mixer.as_ref().ok().and_then(|m| m.as_ref());
    let own = mixer.and_then(|m| m.strips.last()).ok_or_else(unknown)?;
    let empty = channels
        .iter()
        .all(|&n| made.playlists[n].events.is_empty());
    let there = Some(leads(own)) == output;
    match own.name == name && own.inserts.is_empty() && empty && there {
        true => Ok(bytes),
        false => Err(unknown()),
    }
}
