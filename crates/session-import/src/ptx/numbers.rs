//! The numbers in strips of the mixer that follow the order of the tracks.
//!
//! Each strip has the place of its track, from 1. Those of audio and instrument
//! tracks also have the row of the track in the list of its kind, and the rows of
//! all its playlists there. The others of those lie behind the rows of the tracks,
//! and each belongs to one of them.
//! This is how all strips of five real sessions are. Any other layout is an error,
//! and keeps the tracks where they are.
//!
//! For some hours Bro Tools moved and deleted tracks without writing these numbers.
//! A save can put them right again in a file like that, if the user wants it. It
//! cannot if a track went and left another playlist of its own behind. Numbers that
//! differ in any other way are not from that, and nothing is said about them.
use super::{
    container::{Block, Container, Cursor, unmask},
    desk,
    document::Document,
    mixer::{Id, Kind, TAG},
    order::{unknown, whole},
};
use brotools_engine::Result;
use std::collections::{BTreeMap, BTreeSet};

/// What a number counts, from zero.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Of {
    Tracks,
    Audio,
    Midi,
}
struct Number {
    at: usize,
    of: Of,
    /// What it should be.
    old: usize,
    /// What it is.
    found: usize,
}
pub(super) struct Numbers {
    all: Vec<Number>,
    /// Strips with other playlists than their own.
    pub several: BTreeSet<usize>,
    /// The rows of those, by strip.
    others: BTreeMap<usize, Vec<usize>>,
    /// Every playlist belongs to a track.
    owned: bool,
    /// Some number points behind the last row.
    beyond: bool,
    /// The place or own row of some track is wrong, and not only those of other
    /// playlists.
    tracks: bool,
}
/// Sizes of what follows an instrument, with its row at one place in all of them.
const ENDS: [usize; 4] = [205, 210, 226, 235];
const ROW: usize = 199;

/// A number that should be this one, with its place in the document.
fn number(r: &mut Cursor, end: usize, of: Of, old: usize) -> Result<Number> {
    let at = end - r.rest().len();
    let first = u32::from(of == Of::Tracks);
    let found = r.u32()?.checked_sub(first).ok_or_else(unknown)? as usize;
    Ok(Number { at, of, old, found })
}
fn done(r: &Cursor) -> Result<()> {
    match r.rest() {
        [] => Ok(()),
        _ => Err(unknown()),
    }
}
/// The bytes from a child up to the next one, which has to be one of these, and
/// where they end.
fn behind<'a>(
    c: &'a Container,
    parent: &Block,
    child: &Block,
    next: &[Option<u16>],
) -> Result<(Cursor<'a>, usize)> {
    let mut all = parent.children.iter();
    let own = all.find(|b| b.body.start > child.body.end);
    if !next.contains(&own.map(|b| b.kind)) {
        return Err(unknown());
    }
    let end = own.map_or(parent.body.end, |b| whole(b).start);
    Ok((c.cursor(child.body.end..end), end))
}
fn zeros(r: &mut Cursor, count: usize) -> Result<()> {
    match r.take(count)?.iter().all(|b| *b == 0) {
        true => Ok(()),
        false => Err(unknown()),
    }
}

/// The rows of one kind.
struct Rows {
    of: Of,
    /// Those of tracks, and of all playlists.
    tracks: usize,
    all: usize,
    next: usize,
    /// What the strips say that the rows of their tracks are, with their places.
    own: Vec<(usize, usize)>,
    /// Other playlists that a track was found for, by what the strips say.
    taken: BTreeSet<usize>,
}
impl Rows {
    /// A row, then the number of playlists and their rows, with its own among them.
    fn read(&mut self, r: &mut Cursor, end: usize, out: &mut Vec<Number>) -> Result<bool> {
        let place = out.last().ok_or_else(unknown)?.found;
        let row = number(r, end, self.of, self.next)?;
        let found = row.found;
        self.own.push((place, found));
        out.push(row);
        let count = r.u16()?;
        let mut own = 0;
        for _ in 0..count {
            let mut one = number(r, end, self.of, self.next)?;
            if one.found == found {
                own += 1;
            } else if self.taken.insert(one.found) {
                one.old = one.found;
            } else {
                return Err(unknown());
            }
            out.push(one);
        }
        match own {
            1 => Ok(count > 1),
            _ => Err(unknown()),
        }
    }
    /// The row once more, at the end of the strip.
    fn again(&self, r: &mut Cursor, end: usize) -> Result<Number> {
        let row = number(r, end, self.of, self.next)?;
        match self.own.last().is_some_and(|own| own.1 == row.found) {
            true => Ok(row),
            false => Err(unknown()),
        }
    }
    /// How far the rows of other playlists are behind where they should be. Each
    /// of them belongs to a track, and they follow all rows of tracks. Tracks that
    /// moved took place and row along, so both are in the same order. None if
    /// there are playlists of nobody, which hide how far that is.
    fn behind(mut self) -> Result<Option<usize>> {
        self.own.sort_unstable();
        let sorted = self
            .own
            .windows(2)
            .all(|w| w[0].0 < w[1].0 && w[0].1 < w[1].1);
        let last = self.own.last().map(|own| own.1);
        let first = self.taken.first().copied().unwrap_or(self.tracks);
        if !sorted || !self.taken.is_empty() && last >= Some(first) {
            return Err(unknown());
        }
        if self.tracks + self.taken.len() < self.all {
            return Ok(None);
        }
        let end = first + self.taken.len();
        let fits =
            self.tracks + self.taken.len() == self.all && self.taken.iter().copied().eq(first..end);
        match fits {
            true => first.checked_sub(self.tracks).ok_or_else(unknown).map(Some),
            false => Err(unknown()),
        }
    }
}

/// Whether tracks that went can be why these places and rows are missing. Those of
/// one kind have to fit between the ones that are left of it, and each missing
/// place was one track. Any number can have gone from the end.
pub(super) fn explained(places: &BTreeSet<usize>, own: [&[(usize, usize)]; 2]) -> bool {
    // By the place where they have to be found: how many rows are missing.
    let mut due = [BTreeMap::new(), BTreeMap::new()];
    for (due, own) in due.iter_mut().zip(own) {
        let mut own = own.to_vec();
        own.sort_unstable();
        let mut next = 0;
        for (place, row) in own {
            let Some(gone) = row.checked_sub(next) else {
                return false;
            };
            due.insert(place, gone);
            next = row + 1;
        }
    }
    let mut next = 0;
    for &place in places {
        let mut free = place - next;
        next = place + 1;
        // The one that has to be complete first takes places first.
        let mut open = due.iter_mut().filter_map(|d| d.first_entry());
        let mut open = [open.next(), open.next()];
        open.sort_by_key(|o| o.as_ref().map_or(usize::MAX, |o| *o.key()));
        for mut one in open.into_iter().flatten() {
            let found = free.min(*one.get());
            free -= found;
            *one.get_mut() -= found;
            if *one.key() == place && one.remove() > 0 {
                return false;
            }
        }
    }
    true
}

fn entries(r: &mut Cursor) -> Result<()> {
    for _ in 0..r.u16()? {
        r.skip(4)?;
        if r.u32()? != TAG {
            return Err(unknown());
        }
        r.skip(size_of::<Id>() + 4)?;
    }
    Ok(())
}
/// Where the strip of an audio track lists tracks by their identifiers.
pub(super) fn listed(c: &Container, strip: &Block) -> Result<Vec<usize>> {
    let (mut r, end) = behind(c, strip, strip.only(0x200b)?, &[None])?;
    r.skip(6)?;
    let mut out = Vec::new();
    for _ in 0..2 {
        for _ in 0..r.u16()? {
            r.skip(4)?;
            if r.u32()? != TAG {
                return Err(unknown());
            }
            out.push(end - r.rest().len());
            r.skip(size_of::<Id>() + 4)?;
        }
    }
    Ok(out)
}
fn audio(c: &Container, strip: &Block, rows: &mut Rows, out: &mut Vec<Number>) -> Result<bool> {
    let (body, last) = (strip.only(0x261b)?, strip.only(0x200b)?);
    let (mut r, end) = behind(c, strip, body, &[Some(0x200b)])?;
    let more = rows.read(&mut r, end, out)?;
    if r.u16()? != u16::MAX {
        return Err(unknown());
    }
    done(&r)?;
    let (mut r, end) = behind(c, strip, last, &[None])?;
    let value = r.i32()?;
    r.skip(2)?;
    entries(&mut r)?;
    entries(&mut r)?;
    zeros(&mut r, 3)?;
    if r.i32()? != value {
        return Err(unknown());
    }
    out.push(rows.again(&mut r, end)?);
    match r.u8()? {
        1 => Ok(more),
        _ => Err(unknown()),
    }
}
fn instrument(
    c: &Container,
    strip: &Block,
    rows: &mut Rows,
    out: &mut Vec<Number>,
) -> Result<bool> {
    let feeds = strip.of(0x260d).collect::<Vec<_>>();
    let (mut r, end) = behind(c, strip, feeds.last().ok_or_else(unknown)?, &[Some(0x2010)])?;
    // The number of sends sits ahead of the first one.
    r.skip(if feeds.len() == 1 { 4 } else { 2 })?;
    let ids = r.u16()?;
    r.skip(usize::from(ids) * 4)?;
    zeros(&mut r, 8)?;
    let more = rows.read(&mut r, end, out)?;
    if r.u8()? != 1 {
        return Err(unknown());
    }
    done(&r)?;
    let (mut r, end) = behind(c, strip, strip.only(0x2611)?, &[Some(0x4856), None])?;
    if !ENDS.contains(&r.rest().len()) {
        return Err(unknown());
    }
    r.skip(ROW)?;
    out.push(rows.again(&mut r, end)?);
    Ok(more)
}

impl Numbers {
    /// The numbers of a document where they are all right.
    pub fn read(c: &Container, doc: &Document) -> Result<Self> {
        let numbers = Self::find(c, doc)?;
        match numbers.owned && numbers.right() {
            true => Ok(numbers),
            false => Err(unknown()),
        }
    }
    /// A playlist without an owner obscures row offsets only within its own
    /// table. Keep the stricter all-table validation for writes and repairs.
    pub fn for_playlists(c: &Container, doc: &Document) -> Result<Self> {
        let mut numbers = Self::find(c, doc)?;
        if !numbers.right() || numbers.beyond {
            return Err(unknown());
        }
        if !numbers.owned {
            let mixer = doc
                .mixer
                .as_ref()
                .ok()
                .and_then(|m| m.as_ref())
                .ok_or_else(unknown)?;
            for (of, kind, count) in [
                (Of::Audio, Kind::Audio, doc.tracks.len()),
                (Of::Midi, Kind::Instrument, doc.midi_playlists.len()),
            ] {
                let rows = numbers
                    .all
                    .iter()
                    .filter(|n| n.of == of)
                    .map(|n| n.found)
                    .collect::<BTreeSet<_>>();
                if rows.len() != count {
                    numbers
                        .others
                        .retain(|strip, _| mixer.strips[*strip].kind != kind);
                }
            }
        }
        Ok(numbers)
    }

    /// Rows of the playlists that this strip has beside the one that shows.
    pub fn others(&self, strip: usize) -> Vec<usize> {
        self.others.get(&strip).cloned().unwrap_or_default()
    }
    fn right(&self) -> bool {
        self.all.iter().all(|n| n.found == n.old)
    }
    fn find(c: &Container, doc: &Document) -> Result<Self> {
        let mixer = doc.mixer.as_ref().ok().and_then(|m| m.as_ref());
        let mixer = mixer.ok_or_else(unknown)?;
        // Rows can only follow from strips in the same order.
        if !desk::matches(mixer, doc) {
            return Err(unknown());
        }
        let kinds = &mixer.strips;
        let strips = &c.top(0x2624)?.ok_or_else(unknown)?.children;
        if strips.len() != kinds.len() {
            return Err(unknown());
        }
        let rows = |of, kind, all| Rows {
            of,
            tracks: kinds.iter().filter(|s| s.kind == kind).count(),
            all,
            next: 0,
            own: vec![],
            taken: BTreeSet::new(),
        };
        let mut sound = rows(Of::Audio, Kind::Audio, doc.tracks.len());
        let mut notes = rows(Of::Midi, Kind::Instrument, doc.midi_playlists.len());
        let mut out = Self {
            all: vec![],
            several: BTreeSet::new(),
            others: BTreeMap::new(),
            owned: true,
            beyond: false,
            tracks: false,
        };
        for (n, (strip, own)) in strips.iter().zip(kinds).enumerate() {
            let holder = match own.kind {
                Kind::Audio => 0x200b,
                Kind::Auxiliary => 0x200d,
                Kind::Instrument => 0x2010,
                Kind::Master => 0x200c,
                Kind::Folder => 0x4701,
                Kind::Vca => 0x2515,
            };
            let holder = strip.only(holder)?.only(0x200a)?.only(0x2015)?;
            let (mut r, end) = behind(
                c,
                holder,
                holder.only(0x2434)?,
                &[0x2038, 0x203a, 0x203b].map(Some),
            )?;
            out.all.push(number(&mut r, end, Of::Tracks, n)?);
            done(&r)?;
            let ahead = out.all.len();
            let more = match own.kind {
                Kind::Audio => {
                    let more = audio(c, strip, &mut sound, &mut out.all)?;
                    sound.next += 1;
                    more
                }
                Kind::Instrument => {
                    let more = instrument(c, strip, &mut notes, &mut out.all)?;
                    notes.next += 1;
                    more
                }
                _ => false,
            };
            if more {
                out.several.insert(n);
                // The row of the track is there on its own ahead of the list.
                let row = |r: &Number| (r.of != Of::Tracks).then_some(r.found);
                let rows = out.all[ahead..].iter().filter_map(row).collect::<Vec<_>>();
                let own = rows.first().copied();
                let others = rows.into_iter().filter(|r| Some(*r) != own);
                out.others.insert(n, others.collect());
            }
        }
        let places = out.all.iter().filter(|n| n.of == Of::Tracks);
        let single = places.map(|n| n.found).collect::<BTreeSet<_>>();
        let own = [&sound.own[..], &notes.own];
        if single.len() != strips.len() || !explained(&single, own) {
            return Err(unknown());
        }
        for rows in [sound, notes] {
            let (of, tracks, all) = (rows.of, rows.tracks, rows.all);
            out.beyond |= out.all.iter().any(|n| n.of == of && n.found >= all);
            let own = |n: &Number| n.of == Of::Tracks || n.of == of && n.old < tracks;
            out.tracks |= out.all.iter().any(|n| own(n) && n.found != n.old);
            let Some(more) = rows.behind()? else {
                out.owned = false;
                continue;
            };
            let others = out.all.iter_mut();
            for n in others.filter(|n| n.of == of && n.old >= tracks) {
                n.old -= more;
            }
        }
        Ok(out)
    }
    /// The bytes to write and where they go in the old document, with these new
    /// places and rows.
    pub fn renewed(&self, new: impl Fn(Of, usize) -> usize) -> Result<Vec<(usize, [u8; 4])>> {
        let bytes = |n: &Number| {
            let own = u32::try_from(new(n.of, n.old))? + u32::from(n.of == Of::Tracks);
            Ok((n.at, own.to_le_bytes()))
        };
        self.all.iter().map(bytes).collect()
    }
}

/// What the numbers of a document are like.
pub(super) enum State {
    /// Right, or not like anything known here.
    Fine,
    /// Like Bro Tools once left them, as far as anyone can tell. This is the
    /// document with numbers that follow the strips, and whether that changes more
    /// than those of other playlists.
    Mended(Vec<u8>, bool),
    /// Wrong in the same way, but the right ones cannot be told.
    Wrong,
}
/// Whether all numbers are known and right.
pub(super) fn right(raw: &[u8], doc: &Document) -> bool {
    Container::parse(raw).is_ok_and(|c| Numbers::read(&c, doc).is_ok())
}
pub(super) fn state(raw: &[u8], doc: &Document) -> State {
    let Ok(c) = Container::parse(raw) else {
        return State::Fine;
    };
    let Ok(numbers) = Numbers::find(&c, doc) else {
        return State::Fine;
    };
    match (numbers.right() && !numbers.beyond, numbers.owned) {
        (true, _) => return State::Fine,
        (false, false) => return State::Wrong,
        (false, true) => {}
    }
    let Ok(new) = numbers.renewed(|_, old| old) else {
        return State::Fine;
    };
    let mut data = c.into_data();
    for (at, bytes) in new {
        data[at..at + 4].copy_from_slice(&bytes);
    }
    State::Mended(unmask(&data), numbers.tracks)
}
