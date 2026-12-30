//! Which clip gain a clip has. Opening a session does not apply it yet, so the
//! clips of a session do not say. A save must not give a clip that of another.
//!
//! That the list holds clip gain is inferred: the values fit in five real
//! sessions, and so do the clips that name them.
use super::{
    container::{Block, Container, Cursor},
    document::{AudioClip, Document},
};
use brotools_engine::Result;
use std::collections::{BTreeMap, HashMap};

/// What a clip says about its gain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Named {
    None,
    Row(u32),
    /// Its end has an unknown layout.
    Unread,
}
/// The list of gains of a session.
#[derive(Debug, PartialEq)]
pub(super) enum Gains {
    None,
    Rows(Vec<Vec<u8>>),
    Unread,
}

/// The gain a clip names, from its core.
pub(super) fn named(c: &Container, core: &Block) -> Named {
    let read = || -> Result<Named> {
        let mut r = c.read(core);
        // A stretched clip has a block ahead of the end.
        let end = match core.of(0x2636).last() {
            Some(child) => c.after(core, child).rest(),
            None => {
                r.text()?;
                let widths = r.take(5)?;
                let sizes = widths[1..].iter().map(|w| (w >> 4) + (w & 15));
                // Two bytes of color and two more follow the numbers.
                r.skip(sizes.map(usize::from).sum::<usize>() + 4)?;
                r.rest()
            }
        };
        // One or two bytes follow, and then an identity in newer sessions.
        if !matches!(end.len(), 34 | 35 | 51) {
            return Ok(Named::Unread);
        }
        Ok(match Cursor::new(&end[29..]).u32()? {
            u32::MAX => Named::None,
            row => Named::Row(row),
        })
    };
    read().unwrap_or(Named::Unread)
}
/// The rows of the list, each with its size ahead of it. Clips that name one
/// need a list that has it.
pub(super) fn gains(c: &Container, clips: &[AudioClip]) -> Gains {
    let read = || -> Result<Gains> {
        let Some(list) = c.top(0x2637)? else {
            return Ok(Gains::None);
        };
        let mut r = c.read(list);
        let mut rows = Vec::new();
        for _ in 0..r.u32()? {
            let mut row = r.take(8)?.to_vec();
            let size = u32::from_le_bytes([row[4], row[5], row[6], row[7]]);
            row.extend(r.take(size as usize)?);
            rows.push(row);
        }
        Ok(match (r.rest().is_empty(), rows.is_empty()) {
            (false, _) => Gains::Unread,
            (_, true) => Gains::None,
            _ => Gains::Rows(rows),
        })
    };
    let named = clips.iter().any(|c| matches!(c.gain, Named::Row(_)));
    match read() {
        Ok(Gains::None) if named => Gains::Unread,
        read => read.unwrap_or(Gains::Unread),
    }
}
impl Document {
    /// A number for each clip record. Two that have the same surely have the
    /// same gain.
    fn levels(&self) -> Vec<usize> {
        let mut known = HashMap::new();
        let rows = match &self.gains {
            Gains::Rows(rows) => &rows[..],
            _ => &[],
        };
        let mut alike = HashMap::<&[u8], usize>::new();
        let rows = rows.iter().enumerate();
        let rows = rows.map(|(n, row)| *alike.entry(row).or_insert(n));
        let rows = rows.collect::<Vec<_>>();
        let clips = self.clips.iter().enumerate();
        let number = clips.map(|(n, c)| {
            let which = match c.gain {
                Named::None => (0, 0),
                Named::Row(row) => match rows.get(row as usize) {
                    Some(&first) => (1, first),
                    None => (2, row as usize),
                },
                // A session without gains needs no more than that.
                Named::Unread if self.gains == Gains::None => (0, 0),
                Named::Unread => (3, n),
            };
            let next = known.len();
            *known.entry(which).or_insert(next)
        });
        number.collect()
    }
    /// Whether a clip made from this record gets no gain with it.
    pub(super) fn is_level(&self, clip: usize) -> bool {
        let gain = self.clips.get(clip).map(|c| c.gain);
        self.gains == Gains::None || gain == Some(Named::None)
    }
}

/// A clip on a track: its record, and the part of the recording that the user
/// can see of it. A crossfade shows more than the record has.
#[derive(Clone, Copy)]
pub(super) struct Shown {
    pub record: usize,
    pub offset: u64,
    pub frames: u64,
}
/// Which gain the clips on the tracks have that show a part of a recording.
pub(super) struct Levels {
    levels: Vec<usize>,
    /// By recording and channel.
    parts: HashMap<(usize, u32), Parts>,
}
#[derive(Default)]
struct Parts {
    /// Start, end and run of each stretch that something shows, in order.
    shown: Vec<(u64, u64, usize)>,
    /// Neighbours with one gain are a run, by a record that has it. None if the
    /// gains differ.
    runs: Vec<Option<usize>>,
}
impl Parts {
    fn new(clips: &[(u64, u64, usize)], levels: &[usize]) -> Self {
        let mut edges = Vec::with_capacity(clips.len() * 2);
        for &(from, to, record) in clips {
            edges.extend([(from, 1, record), (to, -1, record)]);
        }
        edges.sort_unstable();
        let mut out = Self::default();
        let mut first = HashMap::new();
        let mut open = BTreeMap::<usize, i64>::new();
        let mut last = None;
        for (n, &(at, step, record)) in edges.iter().enumerate() {
            let level = levels[record];
            first.entry(level).or_insert(record);
            let count = open.entry(level).or_default();
            *count += step;
            if *count == 0 {
                open.remove(&level);
            }
            let end = edges.get(n + 1).map_or(at, |e| e.0);
            if end == at {
                continue;
            }
            let run = match open.len() {
                0 => continue,
                1 => open.keys().next().copied(),
                _ => None,
            };
            if last != Some(run) {
                last = Some(run);
                out.runs.push(run.map(|level| first[&level]));
            }
            out.shown.push((at, end, out.runs.len() - 1));
        }
        out
    }
    /// The run that shows this part. An error if its gains differ.
    fn find(&self, from: u64, to: u64) -> std::result::Result<Option<usize>, ()> {
        let first = self.shown.partition_point(|s| s.1 <= from);
        let last = self.shown.partition_point(|s| s.0 < to);
        let Some(shown) = self.shown.get(first..last).filter(|s| !s.is_empty()) else {
            return Ok(None);
        };
        let run = shown[0].2;
        match shown[shown.len() - 1].2 == run {
            true => self.runs[run].map(Some).ok_or(()),
            false => Err(()),
        }
    }
}
impl Levels {
    pub fn new(doc: &Document, shown: impl Iterator<Item = Shown>) -> Self {
        let levels = doc.levels();
        let mut found = HashMap::<_, Vec<_>>::new();
        for s in shown {
            let c = &doc.clips[s.record];
            // What the record has and what the user sees, in one.
            let from = s.offset.min(c.offset);
            let end = |offset: u64, frames| offset.saturating_add(frames);
            let to = end(s.offset, s.frames).max(end(c.offset, c.frames));
            let key = (c.media, c.channel);
            found.entry(key).or_default().push((from, to, s.record));
        }
        let parts = found.into_iter();
        let parts = parts.map(|(key, clips)| (key, Parts::new(&clips, &levels)));
        Self {
            parts: parts.collect(),
            levels,
        }
    }
    /// The record to make a clip of this part from: the wanted one, or another
    /// of the same recording that has the gain the clip had. None if that is
    /// not clear, as clips with other gains show some of the part as well.
    pub fn base(&self, doc: &Document, wanted: usize, offset: u64, frames: u64) -> Option<usize> {
        let clip = doc.clips.get(wanted)?;
        let Some(parts) = self.parts.get(&(clip.media, clip.channel)) else {
            // The recording is new, so no clip had a gain.
            return doc.is_level(wanted).then_some(wanted);
        };
        let first = match (
            parts.find(offset, offset.checked_add(frames)?),
            &*parts.runs,
        ) {
            (Ok(Some(first)), _) => first,
            // Nothing showed this part, but there is only one gain to have.
            (Ok(None), [Some(first)]) => *first,
            _ => return None,
        };
        // The clip the user cut looks most like the new one.
        Some(match self.levels[first] == self.levels[wanted] {
            true => wanted,
            false => first,
        })
    }
    /// Whether none of these clips shows some of this one with another gain.
    pub fn is_alone(&self, doc: &Document, s: Shown) -> bool {
        let clip = &doc.clips[s.record];
        let parts = self.parts.get(&(clip.media, clip.channel));
        let to = s.offset.saturating_add(s.frames);
        parts.is_none_or(|p| match p.find(s.offset, to) {
            Ok(found) => found.is_none_or(|f| self.levels[f] == self.levels[s.record]),
            Err(()) => false,
        })
    }
}
