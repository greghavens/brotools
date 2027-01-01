//! Renamed tracks.
use super::drawn::Desk;
use super::*;

/// The generated track list, with the short list and the second set of rows
/// that real sessions have.
fn listed(strips: &[Strip]) -> Vec<Vec<u8>> {
    listed_as(strips, false)
}
/// The same with Aux Inputs marked as such, like in real ones.
fn listed_as(strips: &[Strip], marked: bool) -> Vec<Vec<u8>> {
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
        let aux = marked && s.kind == 0x261e;
        short.extend(entry(if aux { &[2, 0] } else { &[0, 2] }, 6));
        short.extend([n, 0, 0]);
        let row = [
            entry(&[if aux { 2 } else { 0 }, 0], 6),
            u32::from(n).to_le_bytes().to_vec(),
        ]
        .concat();
        rows.extend(block(0x251a, 1, &row));
        every.extend(block(0x210b, 1, &entry(&[0, 0, 0, 2], 4)));
    }
    let count = (strips.len() as u32).to_le_bytes();
    all[2] = block(0x2519, 1, &[&short[..], &rows, &count, &rows].concat());
    all.push(block(0x2107, 1, &every));
    all
}
/// Tables of four tracks, for the generated session.
pub(in super::super) fn four() -> Vec<Vec<u8>> {
    let hall = aux("Hall", ("Hall", 103), vec![PLAIN_FEED]);
    let [mono, wide, keys] = sources(vec![PLAIN_FEED], vec![PLAIN_FEED]);
    listed(&[mono, wide, hall, keys])
}
/// Tables of a mono and a stereo track and an Aux Input that play into the main output,
/// and nothing else.
pub(in super::super) fn three(names: [&str; 3]) -> Vec<Vec<u8>> {
    let mono = Feed {
        pans: &[0],
        ..PLAIN_FEED
    };
    let [mut mono, mut wide, _] = sources(vec![mono], vec![PLAIN_FEED]);
    [mono.name, wide.name, _] = names;
    let bus = strip(0x261e, names[2], vec![PLAIN_FEED]);
    let mut all = listed_as(&[mono, wide, bus], true);
    all[0] = list(0x2603, &[path("Main", 100, &[1, 2], true)]);
    all[1] = list(0x1018, &[]);
    all
}
fn desk(strips: &[Strip]) -> Desk {
    desk_of(listed(strips))
}
fn desk_of(blocks: Vec<Vec<u8>>) -> Desk {
    Desk::of(converted(blocks, check::matches))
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

#[test]
fn a_name_that_is_not_given_up_is_not_taken() {
    let mut desk = desk(&sources(vec![PLAIN_FEED], vec![PLAIN_FEED]));
    // The playlist of Mono has a name of its own, so Mono cannot be renamed.
    let mut tree = super::super::super::tree::Document::read(&desk.raw).unwrap();
    let lists = tree.table(0x1054).unwrap();
    let name = lists.nodes().next().unwrap().head(8).unwrap();
    assert!(name[..8] == text("Mono"));
    name[4..8].copy_from_slice(b"Solo");
    desk.raw = tree.write().unwrap();
    desk.track("Mono").name = "Voice".into();
    desk.track("Keys").name = "Mono".into();
    let (raw, lost) = desk.save();
    assert!(raw == desk.raw);
    assert_eq!(lost, ["Voice: name", "Mono: name"]);
}

#[test]
fn tracks_can_swap_names() {
    let hall = aux("Hall", ("Hall", 103), vec![PLAIN_FEED]);
    let [mono, wide, keys] = sources(vec![PLAIN_FEED], vec![PLAIN_FEED]);
    let mut desk = desk(&[mono, wide, hall, keys]);
    desk.track("Hall").name = "Swap".into();
    desk.track("Mono").name = "Hall".into();
    desk.track("Swap").name = "Mono".into();
    desk.kept();
}

#[test]
fn a_second_list_of_all_tracks_stops_new_names() {
    let mut blocks = listed(&sources(vec![PLAIN_FEED], vec![PLAIN_FEED]));
    blocks.push(block(0x2107, 1, b"something else"));
    let mut desk = desk_of(blocks);
    desk.track("Mono").name = "Voice".into();
    let (raw, lost) = desk.save();
    assert!(raw == desk.raw);
    assert_eq!(lost, ["Voice: name"]);
}

#[test]
fn a_title_of_its_own_is_an_edit() {
    use std::sync::Arc;
    let mut desk = desk(&sources(vec![PLAIN_FEED], vec![PLAIN_FEED]));
    let before = desk.track("Keys").midi.clone();
    let events = |desk: &mut Desk, edit: fn(&mut Vec<brotools_engine::midi::Event>)| {
        let midi = desk.track("Keys").midi.as_mut().unwrap();
        edit(Arc::make_mut(&mut midi.events));
        desk.save().1
    };
    let none = Vec::<String>::new();
    assert_eq!(desk.save().1, none);
    assert_eq!(
        events(&mut desk, |e| e[0].data = b"Other".to_vec()),
        ["Keys: notes"]
    );
    desk.track("Keys").midi.clone_from(&before);
    assert_eq!(events(&mut desk, |e| drop(e.remove(0))), ["Keys: notes"]);
    desk.track("Keys").midi.clone_from(&before);
    let later = |e: &mut Vec<brotools_engine::midi::Event>| {
        let mut title = e[0].clone();
        title.tick = e.last().unwrap().tick;
        let end = e.len() - 1;
        e.insert(end, title);
    };
    assert_eq!(events(&mut desk, later), ["Keys: notes"]);
    // How notes were played is told apart from what they are.
    desk.track("Keys").midi.clone_from(&before);
    let played = |e: &mut Vec<brotools_engine::midi::Event>| {
        let on = e.iter_mut().find(|e| e.status >> 4 == 9).unwrap();
        let was = brotools_engine::midi::Played {
            key: Some(2),
            ..Default::default()
        };
        on.was = Some(Box::new(was));
    };
    assert_eq!(events(&mut desk, played), ["Keys: performance to restore"]);
}

#[test]
fn the_deleted_inserts_of_a_master_are_missed() {
    let quiet = Feed {
        volume: -60,
        pans: &[],
        ..PLAIN_FEED
    };
    let mut top = strip(0x261d, "Top", vec![quiet]);
    top.inserts = vec![insert(1, None, &[])];
    let [mono, wide, keys] = sources(vec![PLAIN_FEED], vec![PLAIN_FEED]);
    let mut desk = desk(&[mono, wide, keys, top]);
    assert_eq!(desk.save().1, Vec::<String>::new());
    desk.track("Top").routing.output = None;
    desk.now.tracks.retain(|t| t.name != "Top inserts");
    let (_, lost) = desk.save();
    assert_eq!(
        lost,
        ["Top: output and sends", "Top inserts: removed track"]
    );
}
/// The mixer of a session with these tracks in this order. The identifier of
/// each stands behind its name.
pub(in super::super) fn with(order: &[(&str, u8)]) -> Vec<Vec<u8>> {
    made(order, PLAIN_FEED, &[])
}
/// The same with Mono on the bus that every auxiliary listens to.
pub(in super::super) fn with_bus(order: &[(&str, u8)]) -> Vec<Vec<u8>> {
    let to = ("Hall", 103);
    made(order, Feed { to, ..PLAIN_FEED }, &[])
}
/// The same with rows of other playlists for some tracks.
pub(in super::super) fn with_more(order: &[(&str, u8)], more: &[(&str, u32)]) -> Vec<Vec<u8>> {
    made(order, PLAIN_FEED, more)
}
fn made(order: &[(&str, u8)], mono: Feed, more: &[(&str, u32)]) -> Vec<Vec<u8>> {
    let [mono, wide, keys] = sources(vec![mono], vec![PLAIN_FEED]);
    let strips = order.iter().map(|(name, _)| match *name {
        "Mono" => mono.clone(),
        "Wide" => wide.clone(),
        "Keys" => keys.clone(),
        "Solo" => Strip {
            name: "Solo",
            ..mono.clone()
        },
        "Bass" => Strip {
            name: "Bass",
            ..keys.clone()
        },
        "Master" => {
            let quiet = Feed {
                volume: -60,
                ..PLAIN_FEED
            };
            let mut master = strip(0x261d, "Master", vec![quiet]);
            master.inserts = vec![insert(1, None, &[])];
            master
        }
        name => aux(name, ("Hall", 103), vec![PLAIN_FEED]),
    });
    let strips = strips.map(|s| {
        let own = more.iter().filter(|m| m.0 == s.name);
        let others = own.map(|m| m.1).collect();
        Strip { others, ..s }
    });
    let mut all = listed(&strips.collect::<Vec<_>>());
    // They were numbered by their place.
    for table in &mut all {
        for at in 0..table.len().saturating_sub(7) {
            let n = usize::from(table[at]);
            if (1..=order.len()).contains(&n) && table[at..at + 8] == id(n as u8) {
                table[at] = order[n - 1].1;
            }
        }
    }
    all
}
