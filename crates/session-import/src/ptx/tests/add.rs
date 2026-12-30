//! New tracks made from others.
use super::super::{add, mixer as mixer_of, remove};
use super::order::{folder, group, table, tables};
use super::*;
use std::collections::BTreeSet;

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
const SEED: &str = "0123456789abcdef0123";
pub(super) fn strips(raw: &[u8]) -> Vec<mixer_of::Strip> {
    let doc = Document::decode(raw).unwrap();
    doc.mixer.unwrap().unwrap().strips
}

/// A copy goes behind all others, and leaves the first bytes when it goes.
pub(super) fn comes_and_goes(raw: &[u8], model: usize) -> brotools_engine::Result<()> {
    let doc = Document::decode(raw)?;
    let long = add::copied(raw, &doc, model, SEED)?;
    let (old, new) = (strips(raw), strips(&long));
    assert_eq!(new.len(), old.len() + 1);
    let ids = |s: &[mixer_of::Strip]| s.iter().map(|s| s.id).collect::<Vec<_>>();
    assert_eq!(ids(&new)[..old.len()], ids(&old));
    assert!(!ids(&old).contains(&new[old.len()].id));
    let doc = Document::decode(&long)?;
    let c = super::super::container::Container::parse(&long)?;
    let short = remove::without(&c, &doc, &BTreeSet::from([old.len()]))?;
    assert!(short == raw, "other bytes than before");
    Ok(())
}
#[test]
fn a_copy_of_a_track_comes_and_goes() {
    for (folders, behind) in [
        (&[][..], false),
        (&[][..], true),
        (&[folder(1, &[2])], false),
    ] {
        let raw = sending(&document(&grouped(folders), 0xc5), behind);
        let mut done = 0;
        for (n, strip) in strips(&raw).iter().enumerate() {
            match strip.kind {
                mixer_of::Kind::Audio => {
                    comes_and_goes(&raw, n).unwrap();
                    done += 1;
                }
                _ => assert!(comes_and_goes(&raw, n).is_err()),
            }
        }
        assert_eq!(done, 2);
    }
}
#[test]
fn a_group_of_all_tracks_has_to_have_them_all() {
    let raw = sending(&document(&tables(&[]), 0xc5), false);
    let audio = |s: &mixer_of::Strip| s.kind == mixer_of::Kind::Audio;
    let model = strips(&raw).iter().position(audio).unwrap();
    assert!(comes_and_goes(&raw, model).is_err());
}
