//! A session document taken apart so that single records can be replaced.
//! Everything left alone is written back byte for byte.
use super::container::{Block, Container};
use brotools_engine::Result;

pub(super) enum Part {
    Bytes(Vec<u8>),
    Node(Node),
}
pub(super) struct Node {
    pub kind: u16,
    version: u16,
    pub parts: Vec<Part>,
}
impl Node {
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

pub(super) struct Document {
    head: Vec<u8>,
    pub tables: Vec<Node>,
}
impl Document {
    pub fn read(raw: &[u8]) -> Result<Self> {
        let c = Container::parse(raw)?;
        let read = |b| Node::read(c.data(), b);
        Ok(Self {
            head: raw[..super::container::HEADER].to_vec(),
            tables: c.blocks.iter().map(read).collect(),
        })
    }
    pub fn write(&self) -> Result<Vec<u8>> {
        let mut out = self.head.clone();
        for table in &self.tables {
            table.write(&mut out)?;
        }
        if out.len() as u64 > super::container::MAX_BYTES {
            return Err("session document exceeds 512 MiB".into());
        }
        // The mask undoes itself. The first page has none, so the header stays.
        Ok(super::container::unmask(&out))
    }
}
