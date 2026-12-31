//! Generated sessions with all that a new track is made from.
use super::super::mixer as mixer_of;
use super::order::{group, table, tables};
use super::*;

/// The generated session with groups as real ones have them. Only that of all tracks
/// says so.
pub(super) fn grouped(folders: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let mut blocks = tables(folders);
    let mut two = group("Two", &[1, 4]);
    let every = [0xfe, 0xff, 0x10, 0x80, 1, 0];
    let at = two.windows(6).position(|w| w == every).unwrap();
    two[at + 2..at + 5].fill(0);
    let own = blocks.iter_mut().find(|b| b[7..9] == [0x2b, 0x20]);
    *own.unwrap() = table(&[group("All", &[0, 1, 2, 3, 4, 5]), two]);
    blocks
}
/// The session with what each real strip has for itself: ten numbers and random
/// identifiers, one for each send there can be. A block can follow them.
pub(super) fn sending(raw: &[u8], block_behind: bool) -> Vec<u8> {
    use super::super::tree::{self, Node, Part};
    let mut tree = tree::Document::read(raw).unwrap();
    let rows = tree.table(0x2624).unwrap().nodes();
    for (n, row) in (0..).zip(rows.filter(|r| r.kind != 0x2621)) {
        let numbers = (0..10).flat_map(|k: u32| (100 + 10 * n + k).to_le_bytes());
        let ids = (0..10).flat_map(|k: u8| {
            let mut id = [0xe0; 16];
            (id[0], id[1], id[6], id[8]) = (0xc0 + k, 0xd0 + n as u8, 0x4f, 0x8f);
            id
        });
        let numbers = numbers.collect::<Vec<_>>();
        let ids = ids.collect::<Vec<_>>();
        let own = [&[0, 0, 10, 0][..], &numbers, &[0; 59], &ids, &[0; 11]].concat();
        let body = row.child(0x261b).unwrap();
        // Eleven slots for inserts, and those without one are empty.
        let rack = body.child(0x2627).unwrap();
        while rack.nodes().count() < 11 {
            let mut slot = Node::new(0x2625, 1, vec![]);
            slot.parts = vec![Part::Node(Node::new(0x2626, 1, vec![]))];
            rack.parts.push(Part::Node(slot));
        }
        body.parts.push(Part::Bytes(own));
        if block_behind {
            body.parts
                .push(Part::Node(Node::new(0x4820, 1, vec![0; 3])));
        }
    }
    tree.write().unwrap()
}
pub(super) fn strips(raw: &[u8]) -> Vec<mixer_of::Strip> {
    let doc = Document::decode(raw).unwrap();
    doc.mixer.unwrap().unwrap().strips
}
/// One group with all of these tracks.
pub(super) fn grouped_as(tracks: &[u16]) -> Vec<u8> {
    table(&[group("All", tracks)])
}
