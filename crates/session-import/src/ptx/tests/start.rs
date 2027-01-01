//! The documents that an export begins with. Every block is laid out as the newer of five
//! real sessions have it. Names and identities are our own.
use super::super::{
    buses::{Bus, Way, aux, feed, listed, numbered, path},
    container::Container,
    export::BLANK_DATE,
    recordings::filed,
    tree::{Node, Part},
};
use super::{block, text};
use brotools_engine::sha256;
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, UNIX_EPOCH},
};

/// A block as a probe shows real ones: kind, version, and bytes around the blocks in it.
/// What is in braces is filled in.
fn real(form: &str, with: &[(&str, &[u8])]) -> Vec<u8> {
    let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let all = with.iter().fold(form.to_owned(), |all, (name, bytes)| {
        all.replace(&format!("{{{name}}}"), &hex(bytes))
    });
    let all = all.split_whitespace().collect::<String>();
    let (out, rest) = inside(&all);
    assert!(rest.is_empty(), "{rest}");
    out
}
fn inside(mut all: &str) -> (Vec<u8>, &str) {
    let mut out = vec![];
    while !all.is_empty() && !all.starts_with(']') {
        if let Some(rest) = all.strip_prefix('<') {
            let (head, rest) = rest.split_once('>').unwrap();
            let (kind, version) = head.split_once('v').unwrap();
            let (body, rest) = inside(rest.strip_prefix('[').unwrap());
            let kind = u16::from_str_radix(kind, 16).unwrap();
            out.extend(block(kind, version.parse().unwrap(), &body));
            all = rest.strip_prefix(']').unwrap();
        } else {
            out.push(u8::from_str_radix(&all[..2], 16).unwrap());
            all = &all[2..];
        }
    }
    (out, all)
}
fn raw(node: Node) -> Vec<u8> {
    let mut around = Node::new(0, 0, vec![]);
    around.parts = vec![Part::Node(node)];
    around.flat().unwrap().clone()
}
fn id(seed: &str) -> [u8; 8] {
    let hash = sha256(format!("Bro Tools {seed}").as_bytes());
    u64::from_str_radix(&hash[..16], 16).unwrap().to_be_bytes()
}
/// A random one, as far as the format goes.
fn long(seed: &str) -> [u8; 16] {
    let halves = [id(seed), id(&format!("{seed} more"))].concat();
    let mut out: [u8; 16] = halves.try_into().unwrap();
    (out[6], out[8]) = (out[6] & 15 | 0x40, out[8] & 63 | 0x80);
    out
}
fn count(n: usize) -> [u8; 4] {
    (n as u32).to_le_bytes()
}

/// Recordings with these names, channels and depths, as long as each other.
fn recordings(files: &[(String, u16, u16)], frames: u32) -> [Vec<u8>; 2] {
    let mut names = count(files.len() + 1).to_vec();
    let mut row = |kind: u8, parent: u32, name: &str, end: &[u8; 4]| {
        names.push(kind);
        names.extend(parent.to_le_bytes());
        names.extend(text(name));
        names.extend(end);
    };
    row(1, u32::MAX, "Audio Files", &[0; 4]);
    files.iter().for_each(|f| row(2, 0, &f.0, b"EVAW"));
    let date = UNIX_EPOCH + Duration::from_secs(BLANK_DATE);
    let date = filed(date).unwrap();
    let (mut records, mut clips, mut total) = (vec![], vec![], 0);
    for (n, (name, channels, bits)) in files.iter().enumerate() {
        let mut material = [id(&format!("{name} material")), id(&format!("{name} end"))];
        material[0][7] = 0;
        let wide = [*channels as u8 - 1];
        records.extend(real(
            "<1003v9>[{number}
                <1001v2>[80bb0000 {form} {frames} 00000000 03 00000000000000 2a {material}]
                <1033v2>[]
                <2106v35>[{29} {date} 01000004 0000000000000001 {maker}
                    {33} 01 00000000 00 {date}
                    {float} 0000 {wide} {18} {id}
                    <4301v1>[{32}]
                    {17} {wide} 060a2b34010101050101 0f10130000 00 {material} {end}
                    00000000000000 {wide}]
                00000000]",
            &[
                ("number", &count(n + 1)),
                ("form", &[*channels as u8, *bits as u8]),
                ("frames", &frames.to_le_bytes()),
                ("material", &material[0]),
                ("end", &material[1]),
                ("date", &date),
                ("maker", &text("Bro Tools")),
                ("float", &[u8::from(*bits == 32)]),
                ("wide", &wide),
                ("17", &[0; 17]),
                ("18", &[0; 18]),
                ("29", &[0; 29]),
                ("32", &[0; 32]),
                ("33", &[0; 33]),
                ("id", &long(name)),
            ],
        ));
        let stem = name.trim_end_matches(".wav");
        for side in 0..*channels {
            let end = match (channels, side) {
                (1, _) => "",
                (_, 0) => ".L",
                _ => ".R",
            };
            let name = format!("{stem}{end}");
            // Cut by a user, and not what came with the recording.
            clips.extend(real(
                "<2629v11>[
                    <2628v4>[{name} 01 00 20 00 08 {frames} ffffffffffffffff
                        feff00000000ffff 04000400 {21} ffffffff 0000]
                    {media} {side} 0000803f 0000803f 0000000000000000 ff {id} 000000000000000000
                    <4403v1>[<1000v0>[000000000000000000000000000000000000] 00]
                    000001007f 4d644368756e 01004f000000 4d644e4c42 03001600000000000000
                    000000000b00000000000000 01000100000000000000 4d64455301000f000000
                    4d6454454c 01000400000000000000000000002a000000 {all} 01 {media} 00000000]",
                &[
                    ("name", &text(&name)),
                    ("frames", &(frames as u16).to_le_bytes()),
                    ("21", &[0; 21]),
                    ("media", &count(n)),
                    ("side", &side.to_le_bytes()),
                    ("id", &long(&format!("clip {name}"))),
                    ("all", &id("clips")),
                ],
            ));
            total += 1;
        }
    }
    let list = [
        count(files.len()).to_vec(),
        block(0x103a, 1, &names),
        records,
        vec![0; 4],
        block(0x103a, 1, &[0; 4]),
    ];
    [
        block(0x1004, 3, &list.concat()),
        block(0x262a, 1, &[count(total).to_vec(), clips].concat()),
    ]
}

/// The strip of an audio track, which counts in samples, without inserts and sends.
/// `place` is that among all tracks and `row` that among those with clips, both from 0.
fn audio(name: &str, (place, row): (usize, usize), stereo: bool, main: &Bus) -> Vec<u8> {
    let way = Way {
        post: true,
        follows: false,
        stereo,
        musical: false,
    };
    let numbers = (0..10).flat_map(|n| count(100 + 10 * place + n));
    let sends = (0..10).flat_map(|n| long(&format!("{name} send {n}")));
    let wide = u8::from(stereo);
    let own = [&[0x2a, 0, 0, 0][..], &id(name)].concat();
    let none = "<2037v1>[]";
    let (a, b) = (
        format!("<203bv1>[{none} 01000000]"),
        format!("<2038v1>[{none} 00]"),
    );
    let form = "<261cv4>[
        <261bv13>[
            <102dv3>[<2619v9>[{name} 01000100000000 {own} 00000000 {own} 0000000000000000 01
                {36} <4301v1>[{32}] 00000000 {own} 0000] 00010000000100]
            {wide} ffff 01
            <2627v1>[0b00 SLOTS]
            {feed}
            0000 0101 0a00 {numbers} 00000000 08 {31} ffffffff 00 ff7f 0a00
            {sends} 00 {wide} 00 00 {one} 00 {wide} {20}]
        {row} 0100 {row} ffff
        <200bv10>[<200av10>[
            <2015v21>[OTHER 0001000000002400 00000000 00411004411004e13f01
                <2104v2>[<2103v1>[] 00000000000000000000000000000000000000000000000000000000]
                01feff 010003000000012b0000000300000050c3 {11} 07 00000000000000 01
                <2434v1>[040000000000003c00] {place} OTHER 0001000000
                <2580v3>[00 ONE ffff0000ffff00000000ffffffff ONE] 0000000000000000]
            0000 OTHER 130000d430001700ffffffff OTHER 02000000 OTHER OTHER]
            00000000 00000000 00000000 00000000000000000000000000]
        00000000 0200 {11} {row} 010000]";
    let form = form.replace("SLOTS", &"<2625v1>[<2626v1>[]]".repeat(11));
    let form = form.replace("OTHER", &b).replace("ONE", &a);
    real(
        &form,
        &[
            ("name", &text(name)),
            ("own", &own),
            ("wide", &[wide]),
            ("one", &[1]),
            ("feed", &raw(feed(main, way))),
            ("numbers", &numbers.collect::<Vec<_>>()),
            ("sends", &sends.collect::<Vec<_>>()),
            ("row", &count(row)),
            ("place", &count(place + 1)),
            ("11", &[0; 11]),
            ("20", &[0; 20]),
            ("31", &[0; 31]),
            ("32", &[0; 32]),
            ("36", &[0; 36]),
        ],
    )
}

/// Both lists of all tracks.
fn track_lists(tracks: &[(&str, u8)]) -> [Vec<u8>; 2] {
    let (mut short, mut rows, mut every) = (vec![], vec![], vec![]);
    for (n, (name, kind)) in tracks.iter().enumerate() {
        let sound = [u8::from(*kind == 0)];
        let with = [
            ("name", &text(name)[..]),
            ("kind", &[*kind]),
            ("sound", &sound),
            (
                "own",
                &[&[0, 0, 0, 0, 0x2a, 0, 0, 0][..], &id(name)].concat(),
            ),
            ("place", &count(n + 1)),
            ("n", &[n as u8 + 1]),
        ];
        short.extend(real("{kind} 00 {name} 0000 {own} {n} 00 00", &with));
        rows.extend(real(
            "<251av10>[{kind} 00 {name} 0000 {own} {place} 0000 {own} 0000
                <4420v1>[0000] 0000000001 01 {sound} 0000 feff]",
            &with,
        ));
        every.extend(real(
            "<210bv1>[000000 {kind} {name} {own} 00000000000000000000000000000000]",
            &with,
        ));
    }
    let features = [
        ("FCTP", 0, "ClipFX"),
        ("d7TP", 0, "7.1.2 Formats"),
        ("mATP", 0, "Ambisonics Formats"),
        ("2TTP", 2, "TestTwoFeat"),
        ("2ATP", 0, "Ambisonics Formats 4th-7th"),
        ("tATP", 0, "Atmos Formats 5.x.y and 7.x.y"),
        ("9ATP", 0, "Atmos Formats 9.x.y"),
    ];
    let features = features.map(|(code, kind, name)| {
        let code = [code.as_bytes(), &[1, 0, 0, 0, kind]].concat();
        block(0x4421, 1, &[code, text(name)].concat())
    });
    let sets = (0..5).map(|n| {
        let on = [u8::from(n == 0)];
        real(
            "<251cv2>[{n} 0000000000 {on} {n} 000000]",
            &[("n", &[n]), ("on", &on)],
        )
    });
    let all = count(tracks.len());
    let long = real(
        "<2519v8>[01000000 00000000 00000100 00000300 {all} {short} {rows} {all} {rows}
            000118000100000018000200000001000200
            <2716v1>[00000000] <4422v1>[0700 {features}] <4420v1>[0000]
            <251bv1>[05000000 {sets}]]",
        &[
            ("all", &all),
            ("short", &short),
            ("rows", &rows),
            ("features", &features.concat()),
            ("sets", &sets.flatten().collect::<Vec<_>>()),
        ],
    );
    let every = [&[0, 0, 0, 0, 0, 0, 0, 0, 1][..], &all, &every].concat();
    [long, block(0x2107, 5, &every)]
}
/// A list of blocks that says how many there are, and what real ones have behind them.
fn rows(kind: u16, version: u8, rows: &[Vec<u8>], behind: &[u8]) -> Vec<u8> {
    let all = [&count(rows.len())[..], &rows.concat(), behind].concat();
    block(kind, version, &all)
}

/// Blocks that are the same in all five real sessions, which four people made: lists of
/// nothing, names that the program gives, and switches that none of them touched.
const FIRST: &str = "<1006v2>[00000000 <103av1>[00000000]]
    <104dv3>[000000000000000000010000000000000000000000000000e03f000000000000e03f]
    <207ev3>[00010100] <2047v2>[0001000000000001] <2073v2>[000000000000000000000000]
    <2511v1>[30000000 {snaps}] <2632v1>[00000000]";
const LAST: &str = "<208fv3>[01000000000100000000010000000001000000000100000000]
    <230av1>[{count} 00 {customs}] <2305v1>[00000000]
    <242ev1>[<1058v1>[00000000]] <2430v1>[<1055v1>[00000000]]
    <2516v24>[0000000000000000000000000000000000000000000000000000000000000000]";

/// A mono and a stereo audio track and an Aux Input with these names, and nothing else.
pub(super) fn start(names: [&str; 3], files: &[(String, u16, u16)], frames: u32) -> Vec<u8> {
    let [mono, wide, bus] = names;
    let main = Bus {
        row: 0,
        id: id("Main"),
        name: "Main".into(),
    };
    // It goes before anybody sees it, or becomes one that has a bus.
    let none = Bus {
        row: u16::MAX,
        id: [0; 8],
        name: String::new(),
    };
    let channels = [(mono, 0..1), (wide, 1..3)];
    let tracks = channels.map(|(name, all)| {
        let stereo = all.len() == 2;
        let wide = [u8::from(stereo)];
        real(
            "<1014v8>[{name} {wide} {count} {short} 000000002a000000 {id}
                {wide} 00 {wide} 00000000 {long} {wide} 00000000]",
            &[
                ("name", &text(name)),
                ("wide", &wide),
                ("count", &count(all.len())),
                ("id", &id(&format!("{name} playlist"))),
                (
                    "short",
                    &all.clone().flat_map(u16::to_le_bytes).collect::<Vec<_>>(),
                ),
                (
                    "long",
                    &all.map(u32::from)
                        .flat_map(u32::to_le_bytes)
                        .collect::<Vec<_>>(),
                ),
            ],
        )
    });
    // The last two bytes say that it counts in samples.
    let list = |name| real("<1052v3>[{name} 00000000 0100]", &[("name", &text(name))]);
    let sends = std::array::from_fn(|n| long(&format!("{bus} send {n}")));
    let strips = [
        audio(mono, (0, 0), false, &main),
        audio(wide, (1, 1), true, &main),
        raw(aux((bus, &id(bus)), (3, 120), &sends, [&none, &main])),
    ];
    let mut output = path(&main.name, &main.id, 1);
    // Out of the program, and not to a bus.
    // Every real one names outputs of devices. This one stands for any.
    let device = real(
        "{device} 00000000 2a000000 {id} {name}
            0101000000000101010101000000000001010000000001000000000000",
        &[
            ("device", &id("device")),
            ("id", &id("device output")),
            ("name", &text(&main.name)),
        ],
    );
    let wires = output.child(0x2601).unwrap();
    wires.parts = vec![
        Part::Bytes(count(1).to_vec()),
        Part::Node(Node::new(0x2600, 10, device)),
    ];
    let kind = 2 + text(&main.name).len() + 4 + 4 + 2;
    output.head(kind + 2).unwrap()[kind + 1] = 1;
    let listed = listed(&main.name, &main.id, 1);
    let group = real(
        "<202av5>[{name} 02 ffffffff 0000 {count} 0000 0100 0200
            feff 1080 010000000000 ffff <258ev5>[0101000000000000 01 {53}]]",
        &[
            ("name", &text("<ALL>")),
            ("count", &count(3)),
            ("53", &[0; 53]),
        ],
    );
    let snaps = (1..=48)
        .map(|n| text(&format!("Snap{n}")))
        .collect::<Vec<_>>();
    let customs = (1..=48).map(|n| text(&format!("Custom {n}")));
    let customs = customs.map(|name| block(0x230b, 1, &[name, vec![0; 2]].concat()));
    let customs = customs.collect::<Vec<_>>();
    let [long, every] = track_lists(&[(mono, 0), (wide, 0), (bus, 2)]);
    let [records, clips] = recordings(files, frames);
    let blocks = [
        long,
        real(
            "<1028v10>[03 18 80bb0000 000000000000000000000000000000 02020001 18 00000000 01]",
            &[],
        ),
        records,
        real(FIRST, &[("snaps", &snaps.concat())]),
        clips,
        real("<2721v1>[00000000] <2504v1>[00000000]", &[]),
        rows(0x2630, 1, &[], &[]),
        rows(0x262e, 1, &[], &[]),
        rows(0x1018, 1, &[], &[]),
        rows(0x2603, 2, &[raw(output)], &[]),
        raw(numbered(vec![listed]).unwrap()),
        super::tempo(&[(0, 120.)]),
        // No meter, so there are four quarters to the bar.
        real(
            "<2029v1>[4d65746572 0200 0c000000 00000000 0010a5d4e8000000]",
            &[],
        ),
        rows(0x2437, 1, &[], &[]),
        rows(
            0x1054,
            2,
            &[list(mono), list(wide), list(wide)],
            &real("<4828v2>[00000000]", &[]),
        ),
        rows(0x1015, 2, &tracks, &real("<4829v2>[00000000]", &[])),
        rows(0x1055, 1, &[], &[]),
        rows(0x210c, 1, &[], &[]),
        every,
        rows(0x2624, 1, &strips, &[]),
        block(
            0x202b,
            4,
            &[&count(1)[..], &group, &count(1), &group, &[0; 2]].concat(),
        ),
        real("<4300v1>[0202] <2595v1>[01] <242fv1>[00000000]", &[]),
        rows(0x2030, 5, &[], &[0; 8]),
        real(LAST, &[("count", &[48]), ("customs", &customs.concat())]),
    ];
    let mut raw = b"\x030010111100101011\0\x05\xc5".to_vec();
    raw.extend(block(0, 1, &[0; 2]));
    raw.extend(blocks.concat());
    index(&mut raw);
    super::super::container::unmask(&raw)
}
/// The index at the end, with the entries that real ones have, sorted by kinds.
fn index(raw: &mut Vec<u8>) {
    type Found = (u16, super::check::Span);
    let start = |b: &Found| b.1.0 - 9;
    /// A kind, what is around it, and the row if it is a list.
    type Level = (u16, Option<usize>, Option<usize>);
    let entry = |levels: &[Level], items: &[Vec<usize>]| {
        let mut out = count(levels.len()).to_vec();
        for (kind, around, row) in levels {
            out.extend(kind.to_le_bytes());
            out.extend(around.map_or([0xff; 4], count));
            out.push(u8::from(row.is_some()));
            out.extend(count(row.unwrap_or(0)));
        }
        out.extend(count(items.len()));
        for starts in items {
            out.push(1);
            out.extend((starts.len() as u16 * 4).to_le_bytes());
            out.extend((starts.len() as u16).to_le_bytes());
            out.extend(starts.iter().flat_map(|s| count(*s)));
            out.extend([0; 6]);
        }
        out
    };
    let each = |own: usize, rows: &[Found]| {
        let all = [own].into_iter().chain(rows.iter().map(start));
        all.map(|s| vec![s]).collect::<Vec<_>>()
    };
    let inside = |b: &Found, kind: u16| {
        let all = super::check::blocks(raw, b.1).into_iter();
        all.filter(|k| k.0 == kind).collect::<Vec<_>>()
    };
    let mut tables = super::check::blocks(raw, (20, raw.len()));
    tables.remove(0);
    tables.sort_by_key(|t| t.0);
    let mut all = vec![];
    for table in &tables {
        let (kind, own) = (table.0, start(table));
        let top = |row| (kind, None, row);
        match kind {
            0x1015 | 0x1054 => {
                let (row, behind) = match kind {
                    0x1015 => (0x1014, 0x4829),
                    _ => (0x1052, 0x4828),
                };
                all.push(entry(&[top(Some(0))], &each(own, &inside(table, row))));
                let last = start(&inside(table, behind)[0]);
                let levels = [top(Some(0)), (behind, Some(own), Some(0))];
                all.push(entry(&levels, &[vec![last]]));
            }
            0x2519 => {
                let twice = inside(table, 0x251a);
                let (first, second) = twice.split_at(twice.len() / 2);
                all.push(entry(&[top(Some(0))], &each(own, second)));
                let row = |row| [top(row), (0x251a, Some(own), None)];
                all.push(entry(&row(None), &[first.iter().map(start).collect()]));
                for (n, b) in second.iter().enumerate() {
                    all.push(entry(&row(Some(n + 1)), &[vec![start(b)]]));
                }
                let last = top(Some(second.len()));
                let set = &inside(table, 0x251b)[0];
                let sets = inside(set, 0x251c);
                let around = |row| [last, (0x251b, Some(own), Some(row))];
                all.push(entry(&around(0), &each(start(set), &sets)));
                for (n, b) in sets.iter().enumerate() {
                    let levels = [&around(n + 1)[..], &[(0x251c, Some(start(set)), None)]];
                    all.push(entry(&levels.concat(), &[vec![start(b)]]));
                }
                let other = start(&inside(table, 0x2716)[0]);
                all.push(entry(&[last, (0x2716, Some(own), None)], &[vec![other]]));
            }
            0x2624 => {
                let strips = super::check::blocks(raw, table.1);
                all.push(entry(&[top(Some(0))], &each(own, &strips)));
                for (n, strip) in strips.iter().enumerate() {
                    let body = &inside(strip, 0x261b)[0];
                    let rack = start(&inside(body, 0x2627)[0]);
                    let levels = [
                        top(Some(n + 1)),
                        (strip.0, Some(own), None),
                        (0x261b, Some(start(strip)), None),
                        (0x2627, Some(start(body)), None),
                    ];
                    all.push(entry(&levels, &[vec![rack]]));
                }
            }
            0x1055 => all.push(entry(&[top(Some(0))], &[vec![own]])),
            _ => all.push(entry(&[top(None)], &[vec![own]])),
        }
        if let (0x242e | 0x2430, [b]) = (kind, &*super::check::blocks(raw, table.1)) {
            let levels = [top(None), (b.0, Some(own), Some(0))];
            all.push(entry(&levels, &[vec![start(b)]]));
        }
    }
    let at = raw.len();
    raw[27..31].copy_from_slice(&count(at));
    raw.extend(rows(2, 2, &all, &[]));
}

/// The versions of the blocks on each path, and the sizes of those without others inside.
fn forms(raw: &[u8]) -> BTreeMap<Vec<u16>, [BTreeSet<usize>; 2]> {
    let c = Container::parse(raw).unwrap();
    let mut out = BTreeMap::<_, [BTreeSet<_>; 2]>::new();
    let mut next = c.blocks.iter().map(|b| (b, vec![])).collect::<Vec<_>>();
    while let Some((block, around)) = next.pop() {
        let path = [&around[..], &[block.kind]].concat();
        let own = out.entry(path.clone()).or_default();
        own[0].insert(c.data()[block.body.start - 8].into());
        if block.children.is_empty() {
            own[1].insert(block.body.len());
        }
        next.extend(block.children.iter().map(|b| (b, path.clone())));
    }
    out
}
/// Whether these documents have no block that real sessions do not have in that place, in
/// that version, and in that size if all of them have the same.
pub(super) fn are_like_real(ours: &[&[u8]], real: &[Vec<u8>]) {
    let mut all = BTreeMap::<_, [BTreeSet<_>; 2]>::new();
    for (path, form) in real.iter().flat_map(|r| forms(r)) {
        let own = all.entry(path).or_default();
        own.iter_mut().zip(form).for_each(|(a, b)| a.extend(b));
    }
    for (path, [versions, sizes]) in ours.iter().flat_map(|o| forms(o)) {
        let real = all.get(&path);
        let [known, lengths] = real.unwrap_or_else(|| panic!("no real one has {path:x?}"));
        assert!(versions.is_subset(known), "{path:x?} {versions:?}");
        let right = lengths.len() != 1 || sizes.is_subset(lengths);
        // There was never a session without any plug-in.
        assert!(right || path == [0x1018], "{path:x?} {sizes:?}");
    }
}
