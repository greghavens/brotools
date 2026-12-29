//! The numbers in strips of the mixer that follow the order of the tracks.
//!
//! Each strip has the place of its track, from 1. Those of audio and instrument
//! tracks also have the row of the track in the list of its kind, and the rows of
//! all its playlists there. The others of those lie behind the rows of the tracks,
//! and each belongs to one of them.
//! This is how all strips of five real sessions are. Any other layout is an error,
//! and keeps the tracks where they are.
use super::{
    container::{Block, Container, Cursor},
    document::Document,
    mixer::{Id, Kind, TAG},
    order::{unknown, whole},
};
use brotools_engine::Result;
use std::collections::BTreeSet;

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
    old: usize,
}
pub(super) struct Numbers {
    all: Vec<Number>,
    /// Strips with other playlists than their own.
    pub several: BTreeSet<usize>,
}
/// Sizes of what follows an instrument, with its row at one place in all of them.
const ENDS: [usize; 4] = [205, 210, 226, 235];
const ROW: usize = 199;

/// A number that has to be there, with its place in the document.
fn known(r: &mut Cursor, end: usize, of: Of, old: usize) -> Result<Number> {
    let at = end - r.rest().len();
    let first = u32::from(of == Of::Tracks);
    match r.u32()? == u32::try_from(old)? + first {
        true => Ok(Number { at, of, old }),
        false => Err(unknown()),
    }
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
    /// Playlists that a track was found for.
    taken: BTreeSet<usize>,
}
impl Rows {
    /// A row, then the number of playlists and their rows, with its own among them.
    fn read(&mut self, r: &mut Cursor, end: usize, out: &mut Vec<Number>) -> Result<bool> {
        out.push(known(r, end, self.of, self.next)?);
        let count = r.u16()?;
        let mut own = 0;
        for _ in 0..count {
            let at = end - r.rest().len();
            let old = r.u32()? as usize;
            let other = (self.tracks..self.all).contains(&old) && self.taken.insert(old);
            own += usize::from(old == self.next);
            if old != self.next && !other {
                return Err(unknown());
            }
            out.push(Number {
                at,
                of: self.of,
                old,
            });
        }
        match own {
            1 => Ok(count > 1),
            _ => Err(unknown()),
        }
    }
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
    out.push(known(&mut r, end, rows.of, rows.next)?);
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
    out.push(known(&mut r, end, rows.of, rows.next)?);
    Ok(more)
}

impl Numbers {
    pub fn read(c: &Container, doc: &Document) -> Result<Self> {
        let mixer = doc.mixer.as_ref().ok().and_then(|m| m.as_ref());
        let kinds = &mixer.ok_or_else(unknown)?.strips;
        let strips = &c.top(0x2624)?.ok_or_else(unknown)?.children;
        if strips.len() != kinds.len() {
            return Err(unknown());
        }
        let rows = |of, kind, all| Rows {
            of,
            tracks: kinds.iter().filter(|s| s.kind == kind).count(),
            all,
            next: 0,
            taken: BTreeSet::new(),
        };
        let mut sound = rows(Of::Audio, Kind::Audio, doc.tracks.len());
        let mut notes = rows(Of::Midi, Kind::Instrument, doc.midi_playlists.len());
        let mut out = Self {
            all: vec![],
            several: BTreeSet::new(),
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
            out.all.push(known(&mut r, end, Of::Tracks, n)?);
            done(&r)?;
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
            }
        }
        // Playlists of nobody could be left behind without a word.
        for rows in [sound, notes] {
            if rows.tracks + rows.taken.len() != rows.all {
                return Err(unknown());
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
