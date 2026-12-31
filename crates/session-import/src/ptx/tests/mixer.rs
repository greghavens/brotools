//! Mixer tables written byte by byte, then opened like any session.
use super::*;
use brotools_engine::{Pan, Track};
use serde_json::json;

mod drawn;
pub(super) mod names;
pub(super) mod seconds;

const TAG: [u8; 4] = [0x2a, 0, 0, 0];

pub(super) fn id(n: u8) -> [u8; 8] {
    [n, 1, 2, 3, 4, 5, 6, 7]
}
/// Each point starts a segment of its own, or all share the first one.
fn lane(kind: u16, points: &[(u64, i32)], packed: bool) -> Vec<u8> {
    let wide = kind == 0x260b || points.iter().any(|p| i16::try_from(p.1).is_err());
    let value = |v: i32| {
        let bytes = v.to_le_bytes();
        bytes[..if wide { 4 } else { 2 }].to_vec()
    };
    let packed = packed && !points.is_empty();
    let more = if packed { points.len() as u16 - 1 } else { 0 };
    let mut rest = vec![0, 0];
    rest.extend((points.len() as u32).to_le_bytes());
    rest.extend(if wide { 4u16 } else { 2 }.to_le_bytes());
    rest.extend(more.to_le_bytes());
    if packed {
        rest.extend(points[0].0.to_le_bytes());
        rest.extend(value(points[0].1));
        for (at, v) in &points[1..] {
            rest.extend(((at - points[0].0) as u32).to_le_bytes());
            rest.extend(value(*v));
        }
        rest.extend([0; 2]);
    } else {
        for (at, v) in points {
            rest.extend(at.to_le_bytes());
            rest.extend(value(*v));
            rest.extend([0; 2]);
        }
    }
    let mut body = vec![0; 4];
    body.extend((rest.len() as u32 - 2).to_le_bytes());
    body.extend(rest);
    block(kind, 1, &body)
}
fn path(name: &str, n: u8, channels: &[u16], hardware: bool) -> Vec<u8> {
    let mut body = vec![0, 0];
    body.extend(text(name));
    body.extend((channels.len() as u32).to_le_bytes());
    channels.iter().for_each(|c| body.extend(c.to_le_bytes()));
    body.extend([0; 8]);
    body.extend(TAG);
    body.extend(id(n));
    let real = if hardware {
        block(0x2600, 1, &[0; 4])
    } else {
        vec![]
    };
    body.extend(block(0x2601, 1, &real));
    block(0x2602, 1, &body)
}
fn to(target: Option<(&str, u8)>) -> Vec<u8> {
    let (name, n) = target.unwrap_or_default();
    let mut body = if target.is_some() {
        vec![n, 0, 1, 1]
    } else {
        vec![0xff, 0xff, 1, 1]
    };
    body.extend([0; 4]);
    body.extend(TAG);
    body.extend(id(n));
    body.extend([0; 16]);
    body.extend(text(name));
    block(0x260e, 1, &body)
}
#[derive(Clone)]
struct Feed<'a> {
    to: (&'a str, u8),
    post: bool,
    volume: i32,
    /// What VCA masters add to that volume.
    vca: i32,
    mute: bool,
    pans: &'a [i32],
    follows: bool,
    volumes: &'a [(u64, i32)],
    mutes: &'a [(u64, i32)],
    /// Moves of the left panner.
    drift: &'a [(u64, i32)],
    base: Base,
}
/// How the lanes of a feed count time.
#[derive(Clone, Copy, PartialEq)]
enum Base {
    Samples,
    Musical,
    /// There are no lanes for volume and mutes.
    Missing,
}
const MAIN: (&str, u8) = ("Main", 100);
const PLAIN_FEED: Feed = Feed {
    to: MAIN,
    post: true,
    volume: 0,
    vca: 0,
    mute: false,
    pans: &[-100, 100],
    follows: false,
    volumes: &[(0, 0)],
    mutes: &[(0, 0)],
    drift: &[],
    base: Base::Samples,
};
impl Feed<'_> {
    fn bytes(&self) -> Vec<u8> {
        let mut values = vec![u8::from(self.post)];
        values.extend(self.volume.to_le_bytes());
        values.extend(i32::from(self.mute).to_le_bytes());
        values.resize(13, 0);
        values.extend(self.pans.first().unwrap_or(&0).to_le_bytes());
        values.resize(41, 0);
        values.extend(self.pans.get(1).unwrap_or(&0).to_le_bytes());
        values.resize(78, 0);
        values.push(u8::from(self.follows));
        values.resize(86, 0);
        let again = values[..79].to_vec();
        values.extend(again);
        let own = self.volume - self.vca;
        values[87..91].copy_from_slice(&own.to_le_bytes());
        values.resize(172, 0);
        let mut body = block(0x1029, 1, &values);
        if self.base != Base::Missing {
            let mut volumes = match self.volumes {
                // A lane that rests holds the volume without the masters.
                [(0, _)] => lane(0x260a, &[(0, own)], true),
                moves => lane(0x260a, moves, true),
            };
            // Behind the block's own nine bytes and the size of the lane.
            volumes[17] = u8::from(self.base == Base::Musical);
            body.extend(volumes);
            let mut mutes = lane(0x260a, self.mutes, false);
            mutes[17] = u8::from(self.base == Base::Musical);
            body.extend(mutes);
        }
        for n in 0..2 {
            let at = self.pans.get(n).map(|p| match self.drift {
                [_, ..] if n == 0 => lane(0x260a, self.drift, false),
                _ => lane(0x260a, &[(0, *p)], false),
            });
            body.extend(block(0x260c, 1, &at.unwrap_or_default()));
        }
        body.extend(to(Some(self.to)));
        block(0x260d, 1, &body)
    }
}
/// A plug-in row, its key input and its named controls.
fn insert(row: u16, key: Option<(&str, u8)>, controls: &[(&str, i32)]) -> Vec<u8> {
    let core = [to(key), vec![1]].concat();
    let mut holder = block(0x2626, 1, &[]);
    holder.extend(row.to_le_bytes());
    holder.extend(block(0x2613, 1, &core));
    let mut set = Vec::new();
    for (name, value) in controls {
        let mut body = vec![0];
        body.extend(lane(0x260b, &[(0, *value)], false));
        body.extend(text(name));
        body.extend([0; 12]);
        body.extend(text(name));
        set.extend(block(0x260f, 1, &body));
    }
    let body = [block(0x2615, 1, &holder), block(0x2614, 1, &set)].concat();
    block(0x2616, 1, &body)
}
#[derive(Clone)]
struct Strip<'a> {
    kind: u16,
    /// 0 is mono and 1 is stereo.
    format: u8,
    name: &'a str,
    active: bool,
    input: Option<(&'a str, u8)>,
    inserts: Vec<Vec<u8>>,
    feeds: Vec<Feed<'a>>,
    /// Rows of its other playlists.
    others: Vec<u32>,
}
fn strip<'a>(kind: u16, name: &'a str, feeds: Vec<Feed<'a>>) -> Strip<'a> {
    Strip {
        kind,
        format: 1,
        name,
        active: true,
        input: None,
        inserts: vec![],
        feeds,
        others: vec![],
    }
}
/// Another track, or that a strip has none.
fn listed_ids(ids: &[u8]) -> Vec<u8> {
    let own = |n: &u8| [&[0; 4][..], &TAG, &id(*n), &[0; 4]].concat();
    let ids_of = ids.iter().map(own).collect::<Vec<_>>().concat();
    [&(ids.len() as u16).to_le_bytes()[..], &ids_of].concat()
}
impl Strip<'_> {
    /// The place of its track, from 1.
    fn place(&self, n: u8) -> Vec<u8> {
        let holder = match self.kind {
            0x261c => 0x200b,
            0x2621 => 0x2010,
            0x261d => 0x200c,
            _ => 0x200d,
        };
        let mark = |size: usize| block(0x2434, 1, &vec![7; size]);
        let place = u32::from(n).to_le_bytes();
        let last = [block(0x2038, 1, &[6; 5]), held(u16::MAX, u16::MAX)].concat();
        let own = [&[5; 6][..], &mark(4), &place, &last, &[0; 8]].concat();
        block(holder, 1, &block(0x200a, 1, &block(0x2015, 1, &own)))
    }
    /// Its row in the list of its kind, and those of all its playlists.
    fn rows(&self, row: u32) -> Vec<u8> {
        let all = self.others.iter().chain([&row]);
        let all = all.flat_map(|n| n.to_le_bytes()).collect::<Vec<_>>();
        let count = self.others.len() as u16 + 1;
        [&row.to_le_bytes()[..], &count.to_le_bytes(), &all].concat()
    }
    fn bytes(&self, n: u8, row: u32) -> Vec<u8> {
        let mut title = text(self.name);
        title.extend([0; 7]);
        title.extend(TAG);
        title.extend(id(n));
        let mut body = block(0x102d, 1, &block(0x2619, 1, &title));
        body.push(self.format);
        body.extend(if self.input.is_some() {
            [1, 0]
        } else {
            [0xff, 0xff]
        });
        body.push(u8::from(self.active));
        body.extend(block(0x2627, 1, &self.inserts.concat()));
        body.extend(self.feeds[0].bytes());
        body.extend([0; 2]);
        for send in &self.feeds[1..] {
            body.extend(send.bytes());
        }
        if let Some((name, n)) = self.input {
            body.extend([1, 1, 2, 0]);
            body.extend([0; 8 + 9]);
            body.extend(text(name));
            body.extend([0; 4]);
            body.extend(TAG);
            body.extend(id(n));
        }
        let own = row.to_le_bytes();
        match self.kind {
            0x2621 => {
                body.extend([0, 0, 1, 0, 9, 9, 9, 9]);
                body.extend([0; 8]);
                body.extend(self.rows(row));
                body.push(1);
                body.extend(self.place(n));
                body.extend(block(0x2611, 1, &[3; 20]));
                body.extend([&[4; 199][..], &own, &[1, 0]].concat());
                block(0x2621, 1, &body)
            }
            0x261c => {
                let value = (-20 - i32::from(n)).to_le_bytes();
                // Some have identifiers in two lists here.
                let some: &[u8] = if n.is_multiple_of(2) { &[n, 90] } else { &[] };
                let mut all = block(0x261b, 1, &body);
                all.extend(self.rows(row));
                all.extend([0xff; 2]);
                all.extend(self.place(n));
                all.extend([&value[..], &[2, 0], &listed_ids(some)].concat());
                all.extend([&listed_ids(&[]), &[0; 3][..], &value, &own, &[1]].concat());
                block(0x261c, 1, &all)
            }
            kind => {
                let own = [block(0x261b, 1, &body), self.place(n)].concat();
                block(kind, 1, &own)
            }
        }
    }
}
fn plugin(name: &str, codes: &[u8; 12]) -> Vec<u8> {
    let mut body = vec![0];
    body.extend(text(name));
    for code in codes.as_chunks::<4>().0 {
        body.extend(code.iter().rev());
    }
    body.extend([0; 7]);
    body.extend(text("com.example.plugin"));
    block(0x1017, 1, &body)
}
fn tables(strips: &[Strip]) -> Vec<Vec<u8>> {
    let mut names = vec![0; 16];
    let mut listed = (strips.len() as u32).to_le_bytes().to_vec();
    let mut rows = Vec::new();
    for (n, s) in (1..).zip(strips) {
        let mut row = vec![0, 0];
        row.extend(text(s.name));
        row.extend([0; 6]);
        row.extend(TAG);
        row.extend(id(n));
        listed.extend(block(0x251a, 1, &row));
        let same = strips[..usize::from(n) - 1].iter();
        let row = same.filter(|t| t.kind == s.kind).count();
        rows.push(s.bytes(n, row as u32));
    }
    // All tracks are in there twice.
    names.extend([&listed[..], &listed].concat());
    vec![
        list(
            0x2603,
            &[
                path("Main", 100, &[1, 2], true),
                path("Band", 101, &[3, 4], false),
                path("Band.L", 102, &[3], false),
                path("Band.R", 106, &[4], false),
                path("Hall", 103, &[5, 6], false),
                path("Nowhere", 104, &[7, 8], false),
                path("Trigger", 105, &[9], false),
            ],
        ),
        list(
            0x1018,
            &[
                plugin("Compressor/Limiter Dyn 3", b"Digidn3cmono"),
                plugin("Mystery", b"Abcdmystmono"),
                plugin("Black Op Distortion", b"DigiBkOpmono"),
                plugin("De-Esser Dyn 3", b"Digidn3dmono"),
                plugin("Pro Compressor", b"AVIDPrCmmono"),
            ],
        ),
        block(0x2519, 1, &names),
        list(0x2624, &rows),
    ]
}
fn opened(strips: &[Strip]) -> (Session, Vec<serde_json::Value>) {
    opened_with(tables(strips))
}
fn opened_with(tables: Vec<Vec<u8>>) -> (Session, Vec<serde_json::Value>) {
    read_back(converted(tables, check::matches).1)
}
fn opened_without_mixer(tables: Vec<Vec<u8>>) -> (Session, Vec<serde_json::Value>) {
    read_back(converted(tables, check::matches_without_mixer).1)
}
fn read_back(dir: tempfile::TempDir) -> (Session, Vec<serde_json::Value>) {
    let out = dir.path().join("New");
    let doc = Session::load(&out.join("Session.brotools")).unwrap();
    let report = fs::read(out.join("Import.json")).unwrap();
    let mut report: serde_json::Value = serde_json::from_slice(&report).unwrap();
    let serde_json::Value::Array(warnings) = report["warnings"].take() else {
        panic!("no warnings list")
    };
    (doc, warnings)
}
type Check = fn(&[u8], &Path, &Path) -> check::Counts;
fn converted(tables: Vec<Vec<u8>>, compare: Check) -> (Vec<u8>, tempfile::TempDir) {
    let mut blocks = sample();
    blocks.extend(tables);
    let dir = tempfile::tempdir().unwrap();
    let song = dir.path().join("Song.ptx");
    let raw = document(&blocks, 9);
    fs::write(&song, &raw).unwrap();
    wav(&dir.path().join("Mono.wav"), 1, 96_000);
    wav(&dir.path().join("Wide.wav"), 2, 48_000);
    let out = dir.path().join("New");
    let project = convert(&song, dir.path(), &out).unwrap();
    let doc = Session::load(&project).unwrap();
    doc.prepare(&project).unwrap();
    compare(&raw, &out, dir.path());
    (raw, dir)
}

#[test]
fn the_separate_reading_notices_an_altered_mixer() {
    let [mut mono, wide, keys] = sources(
        vec![
            Feed {
                to: ("Band", 101),
                volume: -60,
                pans: &[50],
                ..PLAIN_FEED
            },
            Feed {
                to: ("Hall", 103),
                volume: -200,
                pans: &[0],
                follows: true,
                ..PLAIN_FEED
            },
        ],
        vec![Feed {
            to: ("Band", 101),
            volumes: &[(0, 0), (48_000, -60)],
            ..PLAIN_FEED
        }],
    );
    mono.inserts = vec![
        insert(1, None, &[]),
        insert(0, None, &[("MasterBypassID", 1)]),
    ];
    let quieter = Feed {
        volume: -30,
        ..PLAIN_FEED
    };
    let mut band = strip(0x261e, "Band", vec![quieter]);
    band.input = Some(("Band", 101));
    let mut hall = strip(0x261e, "Hall", vec![PLAIN_FEED]);
    hall.input = Some(("Hall", 103));
    let (raw, dir) = converted(tables(&[mono, band, wide, hall, keys]), check::matches);
    let altered = [
        ("/tracks/0/gain", json!(0.6)),
        ("/tracks/0/pan/left", json!(0.4)),
        ("/tracks/0/mute", json!(true)),
        ("/tracks/0/routing/output", json!("Hall")),
        ("/tracks/0/routing/sends/0/gain", json!(0.2)),
        ("/tracks/0/routing/sends/0/pre_fader", json!(true)),
        ("/tracks/0/inserts", json!([])),
        ("/tracks/0/inserts/1/bypass", json!(false)),
        ("/tracks/1/gain", json!(0.9)),
        ("/tracks/2/gain_points/1/gain", json!(0.9)),
        ("/tracks/3/routing/output", json!("Hall")),
    ];
    all_noticed(&raw, dir.path(), &altered);
}
fn sources<'a>(mono: Vec<Feed<'a>>, wide: Vec<Feed<'a>>) -> [Strip<'a>; 3] {
    [
        Strip {
            format: 0,
            ..strip(0x261c, "Mono", mono)
        },
        strip(0x261c, "Wide", wide),
        strip(0x2621, "Keys", vec![PLAIN_FEED]),
    ]
}
fn find<'a>(doc: &'a Session, name: &str) -> &'a Track {
    let mut found = doc.tracks.iter().filter(|t| t.name == name);
    found.next().unwrap_or_else(|| panic!("no track {name}"))
}
fn near(a: f32, b: f32) {
    assert!((a - b).abs() < 1e-3, "{a} is not {b}");
}

#[test]
fn strips_take_their_faders_pans_buses_and_sends() {
    let [mut mono, wide, keys] = sources(
        vec![
            Feed {
                to: ("Band.L", 102),
                volume: -60,
                pans: &[50],
                ..PLAIN_FEED
            },
            Feed {
                to: ("Hall", 103),
                volume: -200,
                pans: &[0],
                follows: true,
                ..PLAIN_FEED
            },
            Feed {
                to: ("Nowhere", 104),
                pans: &[0],
                post: false,
                ..PLAIN_FEED
            },
        ],
        vec![Feed {
            to: ("Band", 101),
            volumes: &[(0, 0), (48_000, -60)],
            mutes: &[(0, 0), (96_000, 1)],
            ..PLAIN_FEED
        }],
    );
    mono.inserts = vec![
        insert(1, None, &[]),
        insert(0, None, &[("MasterBypassID", 1)]),
    ];
    let mut band = strip(0x261e, "Band", vec![PLAIN_FEED]);
    band.input = Some(("Band", 101));
    let mut hall = strip(0x261e, "Hall", vec![PLAIN_FEED]);
    hall.input = Some(("Hall", 103));
    let (doc, warnings) = opened(&[keys, band, mono, wide, hall]);
    let names = doc.tracks.iter().map(|t| t.name.as_str());
    assert_eq!(
        names.collect::<Vec<_>>(),
        [
            "Keys",
            "Band",
            "Mono",
            "Wide",
            "Wide · L",
            "Wide · R",
            "Hall"
        ],
        "mixer order"
    );
    let mono = find(&doc, "Mono");
    near(mono.gain, 0.5012);
    assert_eq!(mono.routing.output.as_deref(), Some("Band"));
    // A mono path into the left of a stereo bus overrides the panner.
    assert_eq!(
        (mono.pan.unwrap().left, mono.pan.unwrap().right),
        (-1., None)
    );
    let [send] = &mono.routing.sends[..] else {
        panic!("one send has a listener")
    };
    assert_eq!((send.bus.as_str(), send.pre_fader), ("Hall", false));
    near(send.gain, 0.1);
    near(send.pan.unwrap().left, 0.5);
    assert!(mono.inserts[1].bypass && !mono.inserts[0].bypass);
    assert_eq!(
        mono.inserts[0].compatibility.as_ref().unwrap().name,
        "Mystery"
    );
    let wide = find(&doc, "Wide");
    assert!(wide.routing.auxiliary && wide.gain == 1.);
    let at = |frame| {
        wide.gain_points
            .iter()
            .rfind(|p| p.frame <= frame)
            .unwrap()
            .gain
    };
    near(at(0), 1.);
    near(at(48_000), 0.5012);
    let mutes = wide.mute_points.iter().map(|p| (p.frame, p.mute));
    assert_eq!(mutes.collect::<Vec<_>>(), [(0, false), (96_000, true)]);
    for (side, balance) in [("Wide · L", -1.), ("Wide · R", 1.)] {
        let lane = find(&doc, side);
        assert_eq!(lane.routing.output.as_deref(), Some("Wide"));
        assert_eq!(lane.balance, balance);
    }
    assert!(
        warnings
            .iter()
            .any(|w| w["sends_without_listener"][0] == "Nowhere")
    );
    assert!(
        warnings
            .iter()
            .any(|w| w["plugin_without_counterpart"] == "Mystery")
    );
    assert!(
        !warnings
            .iter()
            .any(|w| w.get("mixer_not_applied").is_some())
    );
}
#[test]
fn masters_keys_and_several_listeners_keep_the_signal_flow() {
    let [mono, mut wide, keys] = sources(
        vec![Feed {
            to: ("Trigger", 105),
            pans: &[],
            ..PLAIN_FEED
        }],
        vec![PLAIN_FEED],
    );
    wide.inserts = vec![insert(0, Some(("Trigger", 105)), &[])];
    let mut first = strip(0x261e, "First", vec![PLAIN_FEED]);
    first.input = Some(("Band", 101));
    let mut second = strip(0x261e, "Second", vec![PLAIN_FEED]);
    second.input = Some(("Band", 101));
    second.active = false;
    let mut third = strip(0x261e, "Third", vec![PLAIN_FEED]);
    third.input = Some(("Band", 101));
    let mut keys = Strip {
        feeds: vec![Feed {
            to: ("Band", 101),
            ..PLAIN_FEED
        }],
        ..keys
    };
    keys.name = "Keys";
    let mut top = strip(
        0x261d,
        "Top",
        vec![Feed {
            volume: -60,
            pans: &[],
            ..PLAIN_FEED
        }],
    );
    top.inserts = vec![insert(1, None, &[])];
    let (doc, warnings) = opened(&[mono, wide, keys, first, second, third, top]);
    // The fader comes first and the inserts of a master fader after it.
    let top = find(&doc, "Top");
    near(top.gain, 0.5012);
    assert!(top.inserts.is_empty());
    assert_eq!(top.routing.output.as_deref(), Some("Top inserts"));
    let rack = find(&doc, "Top inserts");
    assert_eq!(
        (rack.inserts.len(), rack.routing.output.as_deref()),
        (1, None)
    );
    assert_eq!(find(&doc, "Wide").routing.output.as_deref(), Some("Top"));
    let keys = find(&doc, "Keys");
    assert_eq!(keys.routing.output.as_deref(), Some("First"));
    let others = keys.routing.sends.iter().map(|s| (s.bus.as_str(), s.gain));
    assert_eq!(
        others.collect::<Vec<_>>(),
        [("Third", 1.)],
        "inactive strips hear nothing"
    );
    let second = find(&doc, "Second");
    assert!(second.props.inactive && !second.mute);
    assert!(warnings.iter().any(|w| w["inactive_tracks"][0] == "Second"));
    // The trigger is only heard by the compressor.
    assert_eq!(
        find(&doc, "Wide").inserts[0].key.as_deref(),
        Some("Trigger key")
    );
    assert_eq!(
        find(&doc, "Mono").routing.output.as_deref(),
        Some("Trigger key")
    );
    let trigger = find(&doc, "Trigger key");
    assert!(find(&doc, trigger.routing.output.as_deref().unwrap()).mute);
}
#[test]
fn feedback_opens_at_a_send_and_is_listed() {
    let tracks = sources(vec![PLAIN_FEED], vec![PLAIN_FEED]);
    let mut echo = strip(
        0x261e,
        "Echo",
        vec![
            PLAIN_FEED,
            Feed {
                to: ("Hall", 103),
                ..PLAIN_FEED
            },
        ],
    );
    echo.input = Some(("Hall", 103));
    let (doc, warnings) = opened(&[&tracks[..], &[echo]].concat());
    assert!(find(&doc, "Echo").routing.sends.is_empty());
    assert!(warnings.iter().any(|w| w["feedback_send"] == "Echo"));
}
#[test]
fn a_loop_stays_silent_while_its_mute_moves() {
    let mut a = strip(
        0x261e,
        "A",
        vec![Feed {
            to: ("To B", 104),
            mutes: &[(0, 0), (48_000, 1), (50_000, 0)],
            ..PLAIN_FEED
        }],
    );
    a.input = Some(("To A", 103));
    let mut b = strip(
        0x261e,
        "B",
        vec![Feed {
            to: ("To A", 103),
            ..PLAIN_FEED
        }],
    );
    b.input = Some(("To B", 104));
    let feed = Feed {
        to: ("To A", 103),
        ..PLAIN_FEED
    };
    let tracks = sources(vec![feed], vec![PLAIN_FEED]);
    // The separate reading takes no loops.
    let tables = tables(&[&tracks[..], &[a, b]].concat());
    let (doc, warnings) = read_back(converted(tables, |_, _, _| Default::default()).1);
    let cut = warnings.iter().find(|w| w.get("feedback_output").is_some());
    let cut = find(&doc, cut.unwrap()["track"].as_str().unwrap());
    let end = find(&doc, cut.routing.output.as_deref().unwrap());
    assert!(end.mute && end.mute_points.is_empty() && end.routing.sends.is_empty());
}
#[test]
fn mutes_that_run_backwards_are_named() {
    let odd = || Feed {
        mutes: &[(0, 0), (48_000, 1), (24_000, 0)],
        ..PLAIN_FEED
    };
    // The separate reading does not take such a lane.
    let strips = sources(
        vec![
            odd(),
            Feed {
                to: ("Hall", 103),
                ..odd()
            },
        ],
        vec![PLAIN_FEED],
    );
    let (_, warnings) = read_back(converted(tables(&strips), |_, _, _| Default::default()).1);
    let named = warnings
        .iter()
        .filter(|w| w.get("mute_automation_runs_backwards").is_some());
    assert_eq!(named.count(), 2);
    // Two musical places can be the same frame. They count from far below zero.
    const FIRST: u64 = 1_000_000_000_000;
    let near = Feed {
        mutes: &[(FIRST, 0), (FIRST + 960_001, 0), (FIRST + 960_000, 1)],
        base: Base::Musical,
        ..PLAIN_FEED
    };
    let strips = sources(vec![near], vec![PLAIN_FEED]);
    let (_, warnings) = read_back(converted(tables(&strips), |_, _, _| Default::default()).1);
    let mut all = warnings.iter();
    assert!(all.any(|w| w.get("mute_automation_runs_backwards").is_some()));
}
#[test]
fn a_mute_that_jumps_at_its_first_point_keeps_the_time_ahead_of_it() {
    let late = Feed {
        mutes: &[(48_000, 0), (48_000, 1), (96_000, 0)],
        ..PLAIN_FEED
    };
    let (doc, _) = opened(&sources(vec![late], vec![PLAIN_FEED]));
    let points = find(&doc, "Mono")
        .mute_points
        .iter()
        .map(|p| (p.frame, p.mute));
    assert_eq!(
        points.collect::<Vec<_>>(),
        [(0, false), (48_000, true), (96_000, false)]
    );
}
#[test]
fn playlists_without_a_strip_open_muted() {
    let [mono, _, keys] = sources(vec![PLAIN_FEED], vec![]);
    let (doc, warnings) = opened(&[mono, keys]);
    let muted = doc
        .tracks
        .iter()
        .filter(|t| t.mute)
        .map(|t| t.name.as_str());
    assert_eq!(muted.collect::<Vec<_>>(), ["Wide · L", "Wide · R"]);
    assert!(
        warnings
            .iter()
            .any(|w| w.get("alternate_playlists").is_some())
    );
}
#[test]
fn moving_pans_and_sends_follow_the_source() {
    let [mono, wide, keys] = sources(
        vec![
            Feed {
                pans: &[0],
                // A ramp, a jump and a move that lasts two samples.
                drift: &[
                    (0, -100),
                    (40_000, 50),
                    (40_000, 0),
                    (60_000, 0),
                    (60_002, 100),
                ],
                ..PLAIN_FEED
            },
            Feed {
                to: ("Hall", 103),
                pans: &[0],
                follows: true,
                volume: -100,
                volumes: &[(0, -100), (100, 0), (102, -60), (9_000, 60), (9_000, -1440)],
                ..PLAIN_FEED
            },
            Feed {
                to: ("Hall", 103),
                pans: &[0],
                post: false,
                mutes: &[(0, 1), (24_000, 0)],
                drift: &[(0, 100), (90_000, -100)],
                ..PLAIN_FEED
            },
        ],
        vec![Feed {
            drift: &[(0, -100), (48_000, 100)],
            ..PLAIN_FEED
        }],
    );
    let mut hall = strip(0x261e, "Hall", vec![PLAIN_FEED]);
    hall.input = Some(("Hall", 103));
    let (raw, dir) = converted(tables(&[mono, wide, hall, keys]), check::matches);
    let altered = [
        ("/tracks/0/pan_points/1/left", json!(0.3)),
        ("/tracks/0/routing/sends/0/gain_points/0/gain", json!(1.)),
        ("/tracks/0/routing/sends/1/mute_points", json!([])),
        ("/tracks/0/routing/sends/1/pan_points", json!([])),
        ("/tracks/1/pan_points/1/right", json!(-1.)),
    ];
    all_noticed(&raw, dir.path(), &altered);
}
#[test]
fn altered_keys_and_processors_are_noticed() {
    let [mono, mut wide, keys] = sources(
        vec![Feed {
            to: ("Trigger", 105),
            pans: &[],
            ..PLAIN_FEED
        }],
        vec![PLAIN_FEED],
    );
    wide.inserts = vec![insert(0, Some(("Trigger", 105)), &[]), insert(2, None, &[])];
    let (raw, dir) = converted(tables(&[mono, wide, keys]), check::matches);
    let altered = [
        ("/tracks/0/gain", json!(0.5)),
        ("/tracks/0/routing/output", json!("Wide")),
        ("/tracks/1/inserts/0/key", json!(null)),
        ("/tracks/1/inserts/0/key", json!("Keys")),
        ("/tracks/1/inserts/0/plugin", json!("gate")),
        ("/tracks/1/inserts/1/plugin", json!("")),
        ("/tracks/1/inserts/1/params", json!({})),
    ];
    all_noticed(&raw, dir.path(), &altered);
}
#[test]
fn changed_faders_mutes_and_pans_are_saved_into_the_session() {
    let feed = Feed {
        volume: -60,
        volumes: &[(0, -60)],
        pans: &[50],
        ..PLAIN_FEED
    };
    let strips = sources(vec![feed], vec![PLAIN_FEED]);
    let (raw, dir) = converted(tables(&strips), check::matches);
    let project = dir.path().join("Song.brotools");
    let save = |now: &Session| saved(&raw, dir.path(), &project, now);
    let (mut now, _) = super::super::open(&raw, dir.path(), true, &project).unwrap();
    // Without edits not a byte changes.
    assert_eq!(save(&now), (raw.clone(), vec![]));

    let place = |doc: &Session, name: &str| {
        let mut found = doc.tracks.iter();
        found.position(|t| t.name == name).unwrap()
    };
    let (mono, wide, keys) = (
        place(&now, "Mono"),
        place(&now, "Wide"),
        place(&now, "Keys"),
    );
    now.tracks[mono].gain = 0.25;
    now.tracks[mono].pan.as_mut().unwrap().left = -0.3;
    now.tracks[wide].mute = true;
    now.tracks[wide].pan.as_mut().unwrap().right = Some(0.2);
    now.tracks[keys].gain = 0.;
    let (saved, lost) = save(&now);
    assert_eq!(lost, Vec::<String>::new());
    assert_eq!(saved.len(), raw.len(), "only values changed");
    // The separate reading agrees with what a fresh conversion makes of it.
    let song = dir.path().join("Song.ptx");
    fs::write(&song, &saved).unwrap();
    let out = dir.path().join("Again");
    convert(&song, dir.path(), &out).unwrap();
    check::matches(&saved, &out, dir.path());
    let again = Session::load(&out.join("Session.brotools")).unwrap();
    // The nearest tenth of a decibel.
    near(again.tracks[mono].gain, 0.2512);
    near(again.tracks[mono].pan.unwrap().left, -0.3);
    assert!(again.tracks[wide].mute);
    assert_eq!(again.tracks[keys].gain, 0.);

    // The document has no place for the clock and the depth of the pans. That
    // is said once, and the pans go in by their positions as before.
    let mut deep = now.clone();
    deep.set_pan_depth(brotools_engine::PanDepth::Mono);
    deep.timecode.start = 108_000;
    assert_ne!(deep.tracks[mono].pan, now.tracks[mono].pan);
    let told = ["Timecode rate and session start", "Pan depth"];
    assert_eq!(save(&deep), (saved, told.map(String::from).into()));

    // Levels just past either end of the fader are not rounded onto it.
    let top = 10f64.powf(0.6) as f32;
    for gain in [4., top.next_up(), 6.2e-8] {
        let mut far = now.clone();
        far.tracks[mono].gain = gain;
        let (same, lost) = save(&far);
        assert_eq!(lost, ["Mono: fader"], "{gain}");
        assert_eq!(same.len(), raw.len());
    }
    now.tracks[mono].gain = top;
    let (loud, lost) = save(&now);
    assert_eq!(lost, Vec::<String>::new());
    let doc = Document::decode(&loud).unwrap();
    let mixer = doc.mixer.unwrap().unwrap();
    let strip = mixer.strips.iter().find(|s| s.name == "Mono").unwrap();
    assert_eq!(strip.main.as_ref().unwrap().volume, 120);

    // Whatever has no record yet is named, never dropped in silence.
    now.tracks[mono].clips[0].gain = 0.5;
    now.tracks[keys].name = "Piano".into();
    let (_, lost) = save(&now);
    assert_eq!(lost, ["Mono: clips", "Piano: name"]);
}
#[test]
fn a_send_keeps_the_moves_its_track_cannot_carry() {
    let sweep: &[(u64, i32)] = &[(0, -100), (2, 100), (2, 0), (50_000, 100)];
    let hall = Feed {
        to: ("Hall", 103),
        pans: &[0],
        follows: true,
        ..PLAIN_FEED
    };
    for main in [("Band.L", 102), ("Nowhere", 104)] {
        let mono = Feed {
            to: main,
            pans: &[-100],
            drift: sweep,
            ..PLAIN_FEED
        };
        let [mono, wide, keys] = sources(vec![mono, hall.clone()], vec![PLAIN_FEED]);
        let band = aux("Band", ("Band", 101), vec![PLAIN_FEED]);
        let hall = aux("Hall", ("Hall", 103), vec![PLAIN_FEED]);
        let (raw, dir) = converted(tables(&[mono, wide, band, hall, keys]), check::matches);
        if main.0 == "Band.L" {
            let altered = [("/tracks/0/routing/sends/0/pan_points", json!([]))];
            all_noticed(&raw, dir.path(), &altered);
        }
    }
}
#[test]
fn a_short_trigger_is_followed_to_the_detector() {
    let trigger = Feed {
        to: ("Trigger", 105),
        pans: &[],
        mutes: &[(0, 1), (100, 0), (200, 1)],
        ..PLAIN_FEED
    };
    let [mono, mut wide, keys] = sources(vec![PLAIN_FEED, trigger], vec![PLAIN_FEED]);
    // The third processor detects on its own, whatever it is wired to.
    wide.inserts = vec![
        insert(0, Some(("Trigger", 105)), &[]),
        insert(0, None, &[]),
        insert(3, Some(("Trigger", 105)), &[]),
    ];
    let (raw, dir) = converted(tables(&[mono, wide, keys]), check::matches);
    let altered = [
        ("/tracks/0/routing/sends", json!([])),
        ("/tracks/0/routing/sends/0/gain", json!(0.)),
        ("/tracks/1/inserts/1/key", json!("Trigger key")),
        ("/tracks/1/inserts/2/key", json!("Trigger key")),
    ];
    all_noticed(&raw, dir.path(), &altered);
}
#[test]
fn an_unreadable_mixer_still_opens_the_edits() {
    let tracks = sources(vec![PLAIN_FEED], vec![PLAIN_FEED]);
    let mut wrong = tracks;
    wrong[0].name = "Other";
    let (doc, warnings) = opened_without_mixer(tables(&wrong));
    assert_eq!(doc.tracks.len(), 4);
    assert!(
        warnings
            .iter()
            .any(|w| w.get("mixer_not_applied").is_some())
    );
}

fn aux<'a>(name: &'a str, input: (&'a str, u8), feeds: Vec<Feed<'a>>) -> Strip<'a> {
    Strip {
        input: Some(input),
        ..strip(0x261e, name, feeds)
    }
}
/// Levels at the speakers when both sides of `name` hold these levels.
fn speakers(doc: &Session, name: &str, at: [f32; 2]) -> [f32; 2] {
    let track = find(doc, name);
    if track.mute {
        return [0.; 2];
    }
    let base = at.map(|x| x * track.gain);
    let place = |pan: Option<Pan>| match pan {
        Some(pan) => {
            let one = |x: f32| match x {
                -1. => [1., 0.],
                1. => [0., 1.],
                _ => [10f32.powf(pan.center / 20.); 2],
            };
            let (l, r) = (one(pan.left), pan.right.map_or([0.; 2], one));
            [0, 1].map(|n| base[0] * l[n] + base[1] * r[n])
        }
        None => [
            base[0] * (1. - track.balance.max(0.)),
            base[1] * (1. + track.balance.min(0.)),
        ],
    };
    let mut out = match &track.routing.output {
        Some(bus) => speakers(doc, bus, place(track.pan)),
        None => place(track.pan),
    };
    for send in &track.routing.sends {
        assert!(!send.pre_fader);
        let sent = place(send.pan.or(track.pan)).map(|x| x * send.gain);
        let got = speakers(doc, &send.bus, sent);
        out = [out[0] + got[0], out[1] + got[1]];
    }
    out
}
#[test]
fn each_side_of_a_bus_runs_through_its_own_master() {
    let half = |name, to, volume| Strip {
        format: 0,
        ..strip(
            0x261d,
            name,
            vec![Feed {
                to,
                volume,
                pans: &[],
                ..PLAIN_FEED
            }],
        )
    };
    let left = half("Left", ("Band.L", 102), -60);
    let right = half("Right", ("Band.R", 106), -200);
    for (masters, want) in [
        (vec![left.clone(), right.clone()], [0.5012, 0.1]),
        (vec![right.clone(), left.clone()], [0.5012, 0.1]),
        // Without a fader of its own, a side reaches its listener directly.
        (vec![left], [0.5012, 1.]),
        (vec![right], [1., 0.1]),
        (vec![], [1., 1.]),
    ] {
        let feed = Feed {
            to: ("Band", 101),
            ..PLAIN_FEED
        };
        let [mono, wide, keys] = sources(vec![PLAIN_FEED], vec![feed]);
        let band = aux("Return", ("Band", 101), vec![PLAIN_FEED]);
        let strips = [&[mono, wide, keys, band][..], &masters].concat();
        let (doc, _) = opened(&strips);
        for at in [[1., 0.], [0., 1.]] {
            let got = speakers(&doc, "Wide", at);
            near(got[0], want[0] * at[0]);
            near(got[1], want[1] * at[1]);
        }
    }
}
/// What the strip after `name` hears when left and right of `name` hold these levels.
fn follow(doc: &Session, name: &str, stop: &str, mut at: [f32; 2]) -> [f32; 2] {
    let mut track = find(doc, name);
    while track.name != stop {
        at = match track.pan {
            Some(pan) => {
                let place = |x: f32| match x {
                    -1. => [1., 0.],
                    1. => [0., 1.],
                    _ => [10f32.powf(pan.center / 20.); 2],
                };
                let (l, r) = (place(pan.left), pan.right.map_or([0.; 2], place));
                [0, 1].map(|n| at[0] * l[n] + at[1] * r[n])
            }
            None => [
                at[0] * (1. - track.balance.max(0.)),
                at[1] * (1. + track.balance.min(0.)),
            ],
        };
        at = at.map(|x| x * track.gain);
        track = find(doc, track.routing.output.as_deref().unwrap());
    }
    at
}
#[test]
fn a_mono_listener_hears_only_its_side_of_a_stereo_bus() {
    for (input, heard) in [(("Band.L", 102), 0.25), (("Band.R", 106), 0.5)] {
        let [mono, wide, keys] = sources(
            vec![PLAIN_FEED],
            vec![Feed {
                to: ("Band", 101),
                ..PLAIN_FEED
            }],
        );
        let mut half = aux(
            "Half",
            input,
            vec![Feed {
                pans: &[0],
                ..PLAIN_FEED
            }],
        );
        half.format = 0;
        let (doc, _) = opened(&[mono, wide, keys, half]);
        assert_eq!(follow(&doc, "Wide", "Half", [0.25, 0.5]), [heard; 2]);
    }
}
#[test]
fn a_mono_strip_without_a_panner_keeps_its_level() {
    for (to, heard) in [(("Band.L", 102), [0.5, 0.]), (("Band.R", 106), [0., 0.5])] {
        let feed = Feed {
            to,
            pans: &[],
            ..PLAIN_FEED
        };
        let [mono, wide, keys] = sources(vec![feed], vec![PLAIN_FEED]);
        let band = aux("Band", ("Band", 101), vec![PLAIN_FEED]);
        let (doc, _) = opened(&[mono, wide, keys, band]);
        assert_eq!(follow(&doc, "Mono", "Band", [0.5; 2]), heard);
    }
}
#[test]
fn a_key_input_never_hears_the_inserts_of_another_listener() {
    let hall = Feed {
        to: ("Hall", 103),
        ..PLAIN_FEED
    };
    let [mono, mut wide, keys] = sources(vec![hall], vec![PLAIN_FEED]);
    wide.inserts = vec![insert(0, Some(("Hall", 103)), &[])];
    let mut verb = aux("Verb", ("Hall", 103), vec![PLAIN_FEED]);
    verb.inserts = vec![insert(1, None, &[])];
    let (doc, _) = opened(&[verb, mono, wide, keys]);
    let key = find(&doc, "Wide").inserts[0].key.as_deref();
    assert_eq!(key, Some("Hall key"));
    let tap = find(&doc, "Hall key");
    assert!(tap.inserts.is_empty() && tap.gain == 1. && tap.pan.is_none());
    let mono = find(&doc, "Mono");
    assert_eq!(mono.routing.output.as_deref(), Some("Verb"));
    assert_eq!(mono.routing.sends[0].bus, "Hall key");
}
#[test]
fn only_connections_inside_a_loop_are_opened() {
    let [mono, wide, keys] = sources(vec![PLAIN_FEED], vec![PLAIN_FEED]);
    let send = |to| Feed { to, ..PLAIN_FEED };
    let echo = aux(
        "Echo",
        ("Band", 101),
        vec![PLAIN_FEED, send(("Hall", 103)), send(("Band", 101))],
    );
    let hall = aux("Hall", ("Hall", 103), vec![PLAIN_FEED]);
    let (doc, warnings) = opened(&[mono, wide, keys, echo, hall]);
    let left = &find(&doc, "Echo").routing.sends;
    assert_eq!(
        left.iter().map(|s| s.bus.as_str()).collect::<Vec<_>>(),
        ["Hall"]
    );
    assert!(!find(&doc, "Hall").mute);
    let lost = warnings.iter().filter(|w| w.get("feedback_send").is_some());
    assert_eq!(lost.count(), 1);
}
#[test]
fn moving_mutes_keep_a_fader_that_never_moved() {
    let feed = Feed {
        volume: -60,
        volumes: &[],
        // The last one of several at one place counts.
        mutes: &[(0, 0), (5_000, 1), (5_000, 0), (48_000, 1)],
        ..PLAIN_FEED
    };
    let [mono, wide, keys] = sources(vec![feed], vec![PLAIN_FEED]);
    let (doc, _) = opened(&[mono, wide, keys]);
    let mono = find(&doc, "Mono");
    near(mono.gain, 0.5012);
    assert!(mono.gain_points.is_empty() && !mono.mute);
    let points = mono.mute_points.iter().map(|p| (p.frame, p.mute));
    assert_eq!(points.collect::<Vec<_>>(), [(0, false), (48_000, true)]);
}
#[test]
fn inserts_of_a_master_stay_behind_a_mute_that_moves() {
    let feed = Feed {
        volume: 0,
        volumes: &[],
        mutes: &[(0, 0), (48_000, 1)],
        pans: &[],
        ..PLAIN_FEED
    };
    let mut top = strip(0x261d, "Top", vec![feed]);
    top.inserts = vec![insert(1, None, &[])];
    let [mono, wide, keys] = sources(vec![PLAIN_FEED], vec![PLAIN_FEED]);
    let (doc, _) = opened(&[mono, wide, keys, top]);
    let top = find(&doc, "Top");
    assert!(top.gain == 1. && !top.mute_points.is_empty() && top.inserts.is_empty());
    assert_eq!(find(&doc, "Top inserts").inserts.len(), 1);
}
#[test]
fn muted_sends_open_muted_with_their_level_and_moves() {
    let send = |to| Feed {
        to,
        mute: true,
        volume: -60,
        ..PLAIN_FEED
    };
    let still = send(("Hall", 103));
    let moving = Feed {
        volumes: &[(0, 0), (48_000, -60)],
        ..send(("Echo", 104))
    };
    // What its mute does over time counts, and the button only for live inputs.
    let switched = Feed {
        mutes: &[(0, 1), (48_000, 0)],
        ..send(("Room", 105))
    };
    let [mono, wide, keys] = sources(vec![PLAIN_FEED, still, moving, switched], vec![PLAIN_FEED]);
    let returns = [("Hall", 103), ("Echo", 104), ("Room", 105)].map(|input| {
        let mut strip = strip(0x261e, input.0, vec![PLAIN_FEED]);
        strip.input = Some(input);
        strip
    });
    let [hall, echo, room] = returns;
    let strips = [mono, wide, keys, hall, echo, room];
    let (doc, warnings) = opened(&strips);
    let [still, moving, switched] = &find(&doc, "Mono").routing.sends[..] else {
        panic!("three sends")
    };
    assert!(still.mute && moving.mute && switched.mute);
    near(still.gain, 0.5012);
    near(moving.gain * moving.gain_points[0].gain, 1.);
    near(
        moving.gain * moving.gain_points.last().unwrap().gain,
        0.5012,
    );
    near(switched.gain, 0.5012);
    let points = switched.mute_points.iter().map(|p| (p.frame, p.mute));
    assert_eq!(points.collect::<Vec<_>>(), [(0, true), (48_000, false)]);
    assert!(warnings.iter().all(|w| w.get("muted_send").is_none()));
    let (raw, dir) = converted(tables(&strips), check::matches);
    let altered = [
        ("/tracks/0/routing/sends/0/mute", json!(false)),
        ("/tracks/0/routing/sends/1/mute", json!(false)),
        ("/tracks/0/routing/sends/2/mute_points/1/mute", json!(true)),
    ];
    all_noticed(&raw, dir.path(), &altered);
}
#[test]
fn a_damaged_plugin_table_still_opens_the_edits() {
    let mut tables = tables(&sources(vec![PLAIN_FEED], vec![PLAIN_FEED]));
    tables[1] = list(
        0x1018,
        &[block(0x1017, 1, &[&[0][..], &text("Cut")].concat())],
    );
    let (doc, warnings) = opened_without_mixer(tables);
    assert_eq!(doc.tracks.len(), 4);
    assert!(
        warnings
            .iter()
            .any(|w| w.get("mixer_not_applied").is_some())
    );
}
