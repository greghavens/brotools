//! Renamed tracks.
use super::drawn::Desk;
use super::*;

/// The generated track list, with the short list and the second set of rows
/// that real sessions have.
fn listed(strips: &[Strip]) -> Vec<Vec<u8>> {
    let mut all = tables(strips);
    let mut rows = Vec::new();
    let mut short = vec![0; 16];
    short.extend((strips.len() as u32).to_le_bytes());
    let mut every = vec![0; 8];
    every.extend((strips.len() as u32).to_le_bytes());
    for (n, s) in (1..).zip(strips) {
        let mark = [&TAG[..], &id(n)].concat();
        let entry =
            |ahead: &[u8], gap: usize| [ahead, &text(s.name), &vec![0; gap][..], &mark].concat();
        short.extend(entry(&[0, 2], 6));
        short.extend([n, 0, 0]);
        rows.extend(block(0x251a, 1, &entry(&[0, 0], 6)));
        every.extend(block(0x210b, 1, &entry(&[2], 4)));
    }
    let count = (strips.len() as u32).to_le_bytes();
    all[2] = block(0x2519, 1, &[&short[..], &rows, &count, &rows].concat());
    all.push(block(0x2107, 1, &every));
    all
}
fn desk(strips: &[Strip]) -> Desk {
    Desk::of(converted(listed(strips), check::matches))
}
fn times(raw: &[u8], name: &str) -> usize {
    let plain = super::super::super::container::unmask(raw);
    let name = text(name);
    plain.windows(name.len()).filter(|w| *w == name).count()
}

#[test]
fn a_new_name_goes_into_every_table() {
    let hall = aux("Hall", ("Hall", 103), vec![PLAIN_FEED]);
    let [mono, wide, keys] = sources(vec![PLAIN_FEED], vec![PLAIN_FEED]);
    let mut desk = desk(&[mono, wide, hall, keys]);
    let new = [
        ("Mono", "Lead vocal, take two"),
        ("Wide", "Ü"),
        ("Hall", "Room"),
        ("Keys", "Mono"),
    ];
    desk.now.join_sides();
    for track in &mut desk.now.tracks {
        if let Some((_, to)) = new.iter().find(|n| n.0 == track.name) {
            track.name = (*to).into();
        }
    }
    let (raw, again) = desk.kept();
    for (_, name) in new {
        assert!(again.tracks.iter().any(|t| t.name == name), "{name}");
    }
    // Three times in the list, once in the other one, and in its own rows. The
    // strip of an audio track keeps the title it was made with.
    assert_eq!(times(&raw, "Lead vocal, take two"), 4 + 2);
    assert_eq!(times(&raw, "Room"), 4 + 1);
    assert_eq!(times(&raw, "Ü"), 4 + 3);
}

#[test]
fn tracks_cannot_share_a_name() {
    let mut desk = desk(&sources(vec![PLAIN_FEED], vec![PLAIN_FEED]));
    desk.track("Keys").name = "Wide".into();
    desk.track("Mono").name = "Voice".into();
    let (raw, lost) = desk.save();
    assert_eq!(lost, ["Wide: name"]);
    assert_eq!(times(&raw, "Voice"), 4 + 2);
    assert_eq!(times(&raw, "Keys"), times(&desk.raw, "Keys"));
}
