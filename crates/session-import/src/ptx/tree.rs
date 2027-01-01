//! A session document taken apart so that single records can be replaced.
//! Everything left alone is written back byte for byte.
use super::container::{Block, Container};
use brotools_engine::Result;

#[derive(Clone, PartialEq)]
pub(super) enum Part {
    Bytes(Vec<u8>),
    Node(Node),
}
#[derive(Clone, PartialEq)]
pub(super) struct Node {
    pub kind: u16,
    pub version: u16,
    pub parts: Vec<Part>,
}
impl Part {
    pub fn is(&self, kind: u16) -> bool {
        matches!(self, Self::Node(n) if n.kind == kind)
    }
}
impl Node {
    pub fn new(kind: u16, version: u16, body: Vec<u8>) -> Self {
        Self {
            kind,
            version,
            parts: vec![Part::Bytes(body)],
        }
    }
    pub fn child(&mut self, kind: u16) -> Result<&mut Self> {
        let own = self.kind;
        let mut found = self.nodes().filter(|n| n.kind == kind);
        found
            .next()
            .ok_or_else(|| format!("session block {own:#x} lacks {kind:#x}").into())
    }
    pub fn nodes(&mut self) -> impl Iterator<Item = &mut Self> {
        self.parts.iter_mut().filter_map(|p| match p {
            Part::Node(n) => Some(n),
            Part::Bytes(_) => None,
        })
    }
    pub fn of(&self, kind: u16) -> impl Iterator<Item = &Self> {
        self.parts.iter().filter_map(move |p| match p {
            Part::Node(n) if n.kind == kind => Some(n),
            _ => None,
        })
    }
    /// The bytes ahead of any child, long enough to hold `size`.
    pub fn head(&mut self, size: usize) -> Result<&mut Vec<u8>> {
        match self.parts.first_mut() {
            Some(Part::Bytes(b)) if b.len() >= size => Ok(b),
            _ => Err(format!("session block {:#x} is too short", self.kind).into()),
        }
    }
    /// All of the contents as bytes. Numbers can look like the start of a child.
    pub fn flat(&mut self) -> Result<&mut Vec<u8>> {
        let mut all = Vec::new();
        for part in &self.parts {
            match part {
                Part::Bytes(bytes) => all.extend(bytes),
                Part::Node(node) => node.write(&mut all)?,
            }
        }
        self.parts = vec![Part::Bytes(all)];
        self.head(0)
    }
    /// Adds rows to a list, or puts them in place of the ones there. The list
    /// says how many it has at `count`, with the rows right behind.
    pub fn refill(&mut self, count: usize, kind: u16, rows: Vec<Self>, anew: bool) -> Result<()> {
        let start = count + 4;
        let tail = self.head(start)?.split_off(start);
        if !tail.is_empty() {
            self.parts.insert(1, Part::Bytes(tail));
        }
        let first = 1;
        let had = self.parts[first..]
            .iter()
            .take_while(|p| p.is(kind))
            .count();
        if had != self.of(kind).count() {
            return Err(format!("session block {:#x} has an unknown layout", self.kind).into());
        }
        let total = u32::try_from(rows.len() + if anew { 0 } else { had })?;
        let keep = if anew { first } else { first + had };
        self.parts
            .splice(keep..first + had, rows.into_iter().map(Part::Node));
        self.head(start)?[count..].copy_from_slice(&total.to_le_bytes());
        Ok(())
    }
    /// Bytes it takes in the document.
    pub fn size(&self) -> usize {
        let part = |p: &Part| match p {
            Part::Bytes(bytes) => bytes.len(),
            Part::Node(node) => node.size(),
        };
        9 + self.parts.iter().map(part).sum::<usize>()
    }
    fn read(data: &[u8], block: &Block) -> Self {
        let version = block.body.start - 8;
        let mut at = block.body.start;
        let mut parts = Vec::new();
        for child in &block.children {
            let start = child.body.start - 9;
            if at < start {
                parts.push(Part::Bytes(data[at..start].to_vec()));
            }
            parts.push(Part::Node(Self::read(data, child)));
            at = child.body.end;
        }
        if at < block.body.end {
            parts.push(Part::Bytes(data[at..block.body.end].to_vec()));
        }
        Self {
            kind: block.kind,
            version: u16::from_le_bytes([data[version], data[version + 1]]),
            parts,
        }
    }
    fn write(&self, out: &mut Vec<u8>) -> Result<()> {
        out.push(0x5a);
        out.extend(self.version.to_le_bytes());
        let size = out.len();
        out.extend([0; 4]);
        out.extend(self.kind.to_le_bytes());
        for part in &self.parts {
            match part {
                Part::Bytes(bytes) => out.extend(bytes),
                Part::Node(node) => node.write(out)?,
            }
        }
        // Counts everything behind the size itself.
        let length = u32::try_from(out.len() - size - 4)?;
        out[size..size + 4].copy_from_slice(&length.to_le_bytes());
        Ok(())
    }
}

#[derive(Clone)]
pub(super) struct Document {
    head: Vec<u8>,
    /// Where the original has its index.
    pointer: Option<u32>,
    /// Bytes it may take.
    pub most: usize,
    pub tables: Vec<Node>,
}
impl Document {
    pub fn read(raw: &[u8]) -> Result<Self> {
        let c = Container::parse(raw)?;
        let read = |b| Node::read(c.data(), b);
        Ok(Self {
            head: raw[..super::container::HEADER].to_vec(),
            pointer: super::index::pointer(c.data()),
            most: super::container::MAX_BYTES as usize,
            tables: c.blocks.iter().map(read).collect(),
        })
    }
    pub fn table(&mut self, kind: u16) -> Result<&mut Node> {
        let table = self.tables.iter_mut().find(|t| t.kind == kind);
        table.ok_or_else(|| format!("the session has no block {kind:#x}").into())
    }
    /// Puts new tables behind another one.
    pub fn behind(&mut self, kind: u16, new: Vec<Node>) -> Result<()> {
        let at = self.tables.iter().position(|t| t.kind == kind);
        let at = at.ok_or_else(|| format!("the session has no block {kind:#x}"))? + 1;
        self.tables.splice(at..at, new);
        Ok(())
    }
    /// The document with an index of its own. That is only for one that we made, as only
    /// its blocks are known to need no more.
    pub fn anew(&self) -> Result<Vec<u8>> {
        let mut out = self.head.clone();
        if self.room().is_none() {
            return Err("the session document gets too large".into());
        }
        let mut tables = self.tables.iter().filter(|t| t.kind != 2);
        tables.try_for_each(|t| t.write(&mut out))?;
        Ok(super::container::unmask(&super::index::anew(out)?))
    }
    /// Bytes that can be added before the document gets too large to open. None
    /// if it is already.
    pub fn room(&self) -> Option<usize> {
        let used = self.tables.iter().map(Node::size).sum::<usize>() + self.head.len();
        self.most.checked_sub(used)
    }
    pub fn write(&self) -> Result<Vec<u8>> {
        let mut out = self.head.clone();
        if self.room().is_none() {
            return Err("the session document gets too large".into());
        }
        for table in &self.tables {
            table.write(&mut out)?;
        }
        #[cfg(test)]
        let old = out.clone();
        let out = super::index::refresh(out, self.pointer)?;
        #[cfg(test)]
        super::tests::check::written(old, &out, self.pointer);
        // The mask undoes itself. The first page has none, so the header stays.
        Ok(super::container::unmask(&out))
    }
}
