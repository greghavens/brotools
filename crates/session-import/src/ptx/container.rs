//! Bounded reader for the block container used by version 10+ session documents.
//!
//! Layout observed in session files: a 20 byte header, a page-constant byte
//! mask, then nested blocks of `5A, version u16, size u32, kind u16, payload`.
use brotools_engine::Result;
use std::ops::Range;

const SIGNATURE: &[u8] = b"\x030010111100101011";
pub(super) const HEADER: usize = 20;
const PAGE: usize = 4096;
/// Tag, version and size. The size counts the kind field and the payload.
const PREFIX: usize = 7;
pub(super) const MAX_NAME: usize = 4096;
const MAX_DEPTH: usize = 24;
/// The largest local session holds well under a tenth of this.
pub(super) const MAX_BLOCKS: usize = 2_000_000;
pub(super) const MAX_BYTES: u64 = 512 << 20;

pub(super) struct Block {
    pub kind: u16,
    /// Payload after the kind field, including any child blocks.
    pub body: Range<usize>,
    pub children: Vec<Block>,
    /// It has blocks that are not among its children, as they are too deep.
    pub cut: bool,
}

impl Block {
    pub fn of(&self, kind: u16) -> impl Iterator<Item = &Block> {
        self.children.iter().filter(move |b| b.kind == kind)
    }
    /// The only child of this kind. Conflicting copies are never chosen between.
    pub fn only(&self, kind: u16) -> Result<&Block> {
        let mut found = self.of(kind);
        let first = found
            .next()
            .ok_or_else(|| format!("session block {:#x} lacks {kind:#x}", self.kind))?;
        if found.next().is_some() {
            return Err(format!("session block {:#x} repeats {kind:#x}", self.kind).into());
        }
        Ok(first)
    }
}

pub(super) struct Container {
    data: Vec<u8>,
    pub blocks: Vec<Block>,
}

impl Container {
    pub fn parse(raw: &[u8]) -> Result<Self> {
        if raw.len() as u64 > MAX_BYTES {
            return Err("session document exceeds 512 MiB".into());
        }
        if raw.len() <= HEADER || !raw.starts_with(SIGNATURE) {
            return Err("not a recognized PTX session document".into());
        }
        if raw[17] != 0 || raw[18] != 5 {
            return Err("unsupported session generation. Only little-endian PTX (version 10 and later) is readable".into());
        }
        Self::plain(unmask(raw))
    }
    /// How many blocks it has, with those inside of others.
    pub fn count(&self) -> usize {
        fn all(blocks: &[Block]) -> usize {
            blocks.iter().map(|b| 1 + all(&b.children)).sum()
        }
        all(&self.blocks)
    }
    /// A document without its mask. The first page never has one.
    pub fn plain(data: Vec<u8>) -> Result<Self> {
        let mut blocks = Vec::new();
        let mut at = HEADER;
        let mut budget = MAX_BLOCKS;
        while at < data.len() {
            // Top-level blocks are contiguous. A gap means damage or a layout
            // we do not understand, so stop before presenting partial edits.
            let block = block(&data, at, data.len(), 0, &mut budget)
                .ok_or_else(|| format!("damaged session block at byte {at}"))?;
            if budget == 0 {
                return Err("session document holds too many blocks".into());
            }
            at = block.body.end;
            blocks.push(block);
        }
        // The first block holds the place of the last one instead of a kind.
        if let Some(first) = blocks
            .first_mut()
            .filter(|b| b.body.end == HEADER + PREFIX + 4)
        {
            first.kind = 0;
        }
        Ok(Self { data, blocks })
    }
    /// The only table of this kind. A second one would mean edits we cannot place.
    pub fn top(&self, kind: u16) -> Result<Option<&Block>> {
        let mut found = self.blocks.iter().filter(|b| b.kind == kind);
        let first = found.next();
        if found.next().is_some() {
            return Err(format!("session repeats table {kind:#x}").into());
        }
        Ok(first)
    }
    pub fn data(&self) -> &[u8] {
        &self.data
    }
    pub fn into_data(self) -> Vec<u8> {
        self.data
    }
    pub fn cursor(&self, range: Range<usize>) -> Cursor<'_> {
        Cursor {
            data: &self.data[range],
            at: 0,
        }
    }
    pub fn read(&self, block: &Block) -> Cursor<'_> {
        self.cursor(block.body.clone())
    }
    /// What follows a child inside its parent.
    pub fn after(&self, parent: &Block, child: &Block) -> Cursor<'_> {
        self.cursor(child.body.end..parent.body.end)
    }
    /// What lies between two neighbours, without the header of the second.
    pub fn between(&self, first: &Block, second: &Block) -> Result<Cursor<'_>> {
        let end = second.body.start.checked_sub(PREFIX + 2);
        match end {
            Some(end) if end >= first.body.end => Ok(self.cursor(first.body.end..end)),
            _ => Err("session blocks are out of order".into()),
        }
    }
    /// Children of a counted list. The stored count must agree.
    pub fn list<'a>(&self, parent: &'a Block, kind: u16) -> Result<Vec<&'a Block>> {
        let count = self.read(parent).u32()? as usize;
        let items = parent.of(kind).collect::<Vec<_>>();
        if count != items.len() {
            return Err(format!(
                "session list {:#x} declares {count} entries but holds {}",
                parent.kind,
                items.len()
            )
            .into());
        }
        Ok(items)
    }
}

pub(super) fn unmask(raw: &[u8]) -> Vec<u8> {
    // The page step satisfies step * 11 = -seed (mod 256). 163 inverts 11.
    let step = raw[19].wrapping_neg().wrapping_mul(163);
    let mut data = raw.to_vec();
    for (page, chunk) in data.chunks_mut(PAGE).enumerate() {
        let mask = (page as u8).wrapping_mul(step);
        chunk.iter_mut().for_each(|b| *b ^= mask);
    }
    data
}

/// The kind and the body of what looks like a block here.
fn head(data: &[u8], at: usize, limit: usize) -> Option<(u16, Range<usize>)> {
    let head = data.get(at..limit)?.get(..PREFIX + 2)?;
    // Version numbers stay below 256, which rejects most stray 5A bytes.
    if head[0] != 0x5a || head[2] != 0 {
        return None;
    }
    let size = u32::from_le_bytes(head[3..7].try_into().ok()?) as usize;
    let kind = u16::from_le_bytes(head[7..9].try_into().ok()?);
    let end = (at + PREFIX).checked_add(size)?;
    (size >= 2 && end <= limit).then_some((kind, at + PREFIX + 2..end))
}
/// How long a marker is ahead of its blocks. Its name and place can look like one.
fn marker_head(body: &[u8]) -> Result<usize> {
    let mut r = Cursor::new(body);
    r.skip(6)?;
    r.text()?;
    r.skip(66)?;
    let tracks = r.u32()?;
    r.skip(tracks as usize)?;
    // The first byte tells if there is one more position.
    let more = if r.u8()? == 9 { 24 } else { 16 };
    r.skip(more + 34)?;
    match r.u32()? == tracks {
        true => Ok(body.len() - r.rest().len()),
        false => Err("a marker has an unknown layout".into()),
    }
}
fn block(data: &[u8], at: usize, limit: usize, depth: usize, budget: &mut usize) -> Option<Block> {
    let (kind, Range { start, end }) = head(data, at, limit)?;
    *budget = budget.saturating_sub(1);
    let mut children = Vec::new();
    let mut cut = false;
    if depth == MAX_DEPTH {
        cut = (start..end).any(|at| head(data, at, end).is_some());
    } else {
        let mut next = start;
        // Notes can look like anything, and have no blocks.
        if kind == 0x2000 {
            next = end;
        }
        if kind == 0x2077 && [14, 18].contains(&data[at + 1]) {
            next += marker_head(&data[start..end]).unwrap_or(0);
        }
        while next < end && *budget > 0 {
            match block(data, next, end, depth + 1, budget) {
                Some(child) => {
                    next = child.body.end;
                    if kind == 0x2015 && children.is_empty() {
                        next += super::looks::text(&data[next..end]);
                    }
                    children.push(child);
                }
                None => next += 1,
            }
        }
    }
    Some(Block {
        kind,
        body: start..end,
        children,
        cut,
    })
}

pub(super) struct Cursor<'a> {
    data: &'a [u8],
    at: usize,
}
impl<'a> Cursor<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }
    pub fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let bytes = self
            .at
            .checked_add(n)
            .and_then(|end| self.data.get(self.at..end))
            .ok_or("truncated session record")?;
        self.at += n;
        Ok(bytes)
    }
    pub fn skip(&mut self, n: usize) -> Result<()> {
        self.take(n).map(|_| ())
    }
    pub fn rest(&self) -> &'a [u8] {
        &self.data[self.at..]
    }
    /// Little-endian unsigned value of zero to eight bytes.
    pub fn uint(&mut self, width: usize) -> Result<u64> {
        if width > 8 {
            return Err("oversized session integer".into());
        }
        Ok(self
            .take(width)?
            .iter()
            .rev()
            .fold(0, |n, b| n << 8 | u64::from(*b)))
    }
    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    pub fn u16(&mut self) -> Result<u16> {
        Ok(self.uint(2)? as u16)
    }
    pub fn u32(&mut self) -> Result<u32> {
        Ok(self.uint(4)? as u32)
    }
    pub fn i32(&mut self) -> Result<i32> {
        Ok(self.u32()?.cast_signed())
    }
    pub fn u64(&mut self) -> Result<u64> {
        self.uint(8)
    }
    pub fn text(&mut self) -> Result<String> {
        let len = self.u32()? as usize;
        if len > MAX_NAME {
            return Err("oversized session name".into());
        }
        Ok(String::from_utf8_lossy(self.take(len)?).into_owned())
    }
}
