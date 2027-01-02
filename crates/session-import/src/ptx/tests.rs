//! Generated documents only. No reference application content.
use super::{
    super::{Choices, Trouble, convert, open},
    container::Container,
    document::Document,
    inspect,
};
use brotools_engine::Session;
use std::{fs, path::Path};

mod add;
pub(super) mod check;
mod export;
mod gain;
mod index;
mod levels;
mod links;
mod mixer;
mod newcomers;
mod numbers;
mod order;
mod original;
mod recordings;
mod remove;
mod save;
mod seen;
mod sides;
mod stale;
mod start;

thread_local! {
    /// Rows can move in most tests, unlike in a build.
    static ROWS_STAY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
pub(super) fn rows_stay() -> bool {
    ROWS_STAY.get()
}
/// Runs this the way a build does.
fn as_built<T>(run: impl FnOnce() -> T) -> T {
    ROWS_STAY.set(true);
    let out = run();
    ROWS_STAY.set(false);
    out
}

const ORIGIN: u64 = 1_000_000_000_000;
const MUSICAL: u64 = 1 << 62;

fn block(kind: u16, version: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![0x5a, version, 0];
    out.extend((body.len() as u32 + 2).to_le_bytes());
    out.extend(kind.to_le_bytes());
    out.extend(body);
    out
}
fn text(s: &str) -> Vec<u8> {
    [&(s.len() as u32).to_le_bytes()[..], s.as_bytes()].concat()
}
/// A block of a strip with two numbers that may be rows of tracks.
fn held(one: u16, two: u16) -> Vec<u8> {
    let end = block(0x203b, 1, &[0; 4]);
    let (one, two) = (one.to_le_bytes(), two.to_le_bytes());
    let last = [0, 0, 0xff, 0xff, 0xff, 0xff];
    let rows = [&one[..], &[0; 2], &two, &[0; 2], &last].concat();
    block(0x2580, 1, &[&[0][..], &end, &rows, &end].concat())
}
fn list(kind: u16, items: &[Vec<u8>]) -> Vec<u8> {
    let mut body = (items.len() as u32).to_le_bytes().to_vec();
    body.extend(items.concat());
    block(kind, 1, &body)
}
fn span(name: &str, offset: u64, length: u64) -> Vec<u8> {
    let mut body = text(name);
    body.extend([0, 0x80, 0x80, 0, 0]);
    body.extend(offset.to_le_bytes());
    body.extend(length.to_le_bytes());
    block(0x2628, 3, &body)
}
fn clip(name: &str, offset: u64, frames: u64, media: u32, channel: u32) -> Vec<u8> {
    let mut body = span(name, offset, frames);
    body.extend(media.to_le_bytes());
    body.extend(channel.to_le_bytes());
    body.extend([0; 40]);
    block(0x2629, 7, &body)
}
fn fade(kind: u8, before: u64, length: u64) -> Vec<u8> {
    let mut body = vec![0, 0, 0, 0, 0, if before == 0 { 0x40 } else { 0x44 }, 0, 0];
    if before != 0 {
        body.extend((before as u32).to_le_bytes());
    }
    body.extend((length as u32).to_le_bytes());
    body.extend([kind, 2, 0, 0, 0, 0, 0, 0, 0, 0]);
    block(0x262f, 2, &body)
}
struct At(u32, u64, [u8; 3]);
const PLAIN: [u8; 3] = [0, 1, 1];
const FADE: [u8; 3] = [1, 1, 1];
const MUTED: [u8; 3] = [0, 0, 1];
fn playlist(outer: u16, inner: u16, name: &str, events: &[At]) -> Vec<u8> {
    let mut body = text(name);
    body.extend((events.len() as u32).to_le_bytes());
    for At(index, position, flags) in events {
        let mut core = vec![0, 0];
        core.extend(index.to_le_bytes());
        core.push(0);
        core.extend(position.to_le_bytes());
        core.extend([0; 20]);
        let mut row = block(0x104f, 10, &core);
        if inner == 0x1050 {
            row.extend(flags);
        }
        body.extend(block(inner, 1, &row));
    }
    block(outer, 3, &body)
}
fn track(name: &str, channels: &[u16]) -> Vec<u8> {
    let mut body = text(name);
    body.push(u8::from(channels.len() > 1));
    body.extend((channels.len() as u32).to_le_bytes());
    channels.iter().for_each(|c| body.extend(c.to_le_bytes()));
    body.extend([0, 0, 0, 0, 0x2a, 0, 0, 0]);
    body.extend([name.len() as u8; 8]);
    let wide = u8::from(channels.len() > 1);
    body.extend([wide, 0, wide, 0, 0, 0, 0]);
    // Newer sessions have the playlists twice.
    let again = channels.iter().map(|c| u32::from(*c).to_le_bytes());
    body.extend(again.flatten());
    body.extend([wide, 0, 0, 0, 0]);
    block(0x1014, 6, &body)
}
fn media(files: &[(&str, u8, u64)]) -> Vec<u8> {
    let mut names = (files.len() as u32 + 1).to_le_bytes().to_vec();
    names.push(1);
    names.extend([0; 4]);
    names.extend(text("Audio Files"));
    names.extend([0; 4]);
    let mut records = Vec::new();
    for (name, channels, frames) in files {
        names.push(2);
        names.extend([0; 4]);
        names.extend(text(name));
        names.extend(b"EVAW");
        let mut info = 48_000u32.to_le_bytes().to_vec();
        info.extend([*channels, 16]);
        info.extend(frames.to_le_bytes());
        info.extend([0; 17]);
        records.extend(block(0x1003, 9, &block(0x1001, 2, &info)));
    }
    let mut body = (files.len() as u32).to_le_bytes().to_vec();
    body.extend(block(0x103a, 1, &names));
    body.extend(block(0x103a, 1, &[0; 4]));
    body.extend(records);
    block(0x1004, 2, &body)
}
fn tempo(events: &[(u64, f64)]) -> Vec<u8> {
    let mut body = b"Tempo".to_vec();
    for (tick, bpm) in events {
        body.extend(b"TMS\x01\0");
        body.extend([0; 14]);
        body.extend((ORIGIN + tick).to_le_bytes());
        body.extend([0; 2]);
        body.extend(bpm.to_le_bytes());
        body.extend([0; 8]);
    }
    block(0x2028, 3, &body)
}
type NoteRow = (u64, u64, u8, u8, u8);
fn notes(chunks: &[&[NoteRow]]) -> Vec<u8> {
    let mut body = (chunks.len() as u32).to_le_bytes().to_vec();
    for chunk in chunks {
        let mut inner = b"MdNLB\x03\0\0\0\0\0".to_vec();
        inner.extend((chunk.len() as u32).to_le_bytes());
        for (at, ticks, key, velocity, release) in *chunk {
            inner.extend((MUSICAL | (ORIGIN + at)).to_le_bytes());
            inner.push(*key);
            inner.extend((MUSICAL | ticks).to_le_bytes());
            inner.extend([*velocity, *release]);
            inner.extend([0; 16]);
        }
        body.extend(b"MdChun\x01\0");
        body.extend((inner.len() as u32).to_le_bytes());
        body.extend(inner);
    }
    block(0x2000, 1, &body)
}
fn marker(number: u16, name: &str, position: u64, kind: u8) -> Vec<u8> {
    let mut body = number.to_le_bytes().to_vec();
    body.extend([1, kind, 0, 0]);
    body.extend(text(name));
    body.extend(position.to_le_bytes());
    block(0x2077, 14, &body)
}
/// Lists the blocks in PTX order: every table, the rows of some, and
/// blocks further down behind the row they belong to.
fn add_index(raw: &mut Vec<u8>) {
    let level = |kind: u16, around: Option<usize>, list: bool, row: usize| {
        let around = around.map_or(u32::MAX, |a| a as u32);
        let mut out = kind.to_le_bytes().to_vec();
        out.extend(around.to_le_bytes());
        out.push(u8::from(list));
        out.extend((row as u32).to_le_bytes());
        out
    };
    let item = |starts: &[usize]| {
        let mut out = vec![1];
        out.extend((starts.len() as u16 * 4).to_le_bytes());
        out.extend((starts.len() as u16).to_le_bytes());
        out.extend(starts.iter().flat_map(|s| (*s as u32).to_le_bytes()));
        out.extend([0; 6]);
        out
    };
    let entry = |levels: &[Vec<u8>], items: &[Vec<u8>]| {
        let mut out = (levels.len() as u32).to_le_bytes().to_vec();
        out.extend(levels.concat());
        out.extend((items.len() as u32).to_le_bytes());
        out.extend(items.concat());
        out
    };
    let start = |b: &(u16, check::Span)| b.1.0 - 9;
    let mut entries = Vec::new();
    for table in check::blocks(raw, (20, raw.len())).iter().skip(1) {
        let (kind, own) = (table.0, start(table));
        if ![0x1015, 0x1054, 0x1058, 0x2519, 0x2624].contains(&kind) {
            entries.push(entry(&[level(kind, None, false, 0)], &[item(&[own])]));
            continue;
        }
        let inside = check::blocks(raw, table.1);
        // All tracks are listed twice. The list is the second time.
        let twice = inside.windows(2).position(|w| w[0].1.1 != start(&w[1]));
        let (rest, rows) = inside.split_at(twice.map_or(0, |n| n + 1));
        let starts = [own].into_iter().chain(rows.iter().map(start));
        let items = starts.map(|s| item(&[s])).collect::<Vec<_>>();
        entries.push(entry(&[level(kind, None, true, 0)], &items));
        for (n, row) in rows.iter().enumerate() {
            if let Some(inner) = check::blocks(raw, row.1).first().filter(|_| kind == 0x2624) {
                let levels = [
                    level(kind, None, true, n + 1),
                    level(row.0, Some(own), false, 0),
                    level(inner.0, Some(start(row)), false, 0),
                ];
                entries.push(entry(&levels, &[item(&[start(inner)])]));
            }
        }
        if let Some(first) = rest.first() {
            let levels = [
                level(kind, None, false, 0),
                level(first.0, Some(own), false, 0),
            ];
            let same = rest.iter().filter(|b| b.0 == first.0);
            entries.push(entry(
                &levels,
                &[item(&same.map(start).collect::<Vec<_>>())],
            ));
        }
    }
    let at = raw.len() as u32;
    raw[27..31].copy_from_slice(&at.to_le_bytes());
    raw.extend(list(2, &entries));
}
fn document(blocks: &[Vec<u8>], seed: u8) -> Vec<u8> {
    let mut raw = b"\x030010111100101011\0\x05".to_vec();
    raw.push(seed);
    raw.extend(block(0x5501, 1, &[0, 0]));
    // Padding pushes records across mask pages.
    raw.extend(block(0x7000, 1, &[0; 5000]));
    let mut format = vec![3, 24];
    format.extend(48_000u32.to_le_bytes());
    format.extend([0; 20]);
    raw.extend(block(0x1028, 10, &format));
    raw.extend(blocks.concat());
    add_index(&mut raw);
    let step = (0..=255u8)
        .find(|s| s.wrapping_mul(11) == seed.wrapping_neg())
        .unwrap();
    for (i, b) in raw.iter_mut().enumerate() {
        *b ^= ((i / 4096) as u8).wrapping_mul(step);
    }
    raw
}
fn wav(path: &Path, channels: u16, frames: u32) {
    let spec = hound::WavSpec {
        channels,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(path, spec).unwrap();
    for n in 0..frames {
        for c in 0..channels {
            w.write_sample(if c == 0 { 8192i16 } else { -(n as i16 % 100) })
                .unwrap();
        }
    }
    w.finalize().unwrap();
}
/// Quarter note at 120 BPM and 48 kHz.
const BEAT: u64 = 960_000;
fn sample() -> Vec<Vec<u8>> {
    vec![
        media(&[("Mono.wav", 1, 96_000), ("Wide.wav", 2, 48_000)]),
        list(
            0x262a,
            &[
                clip("a", 1000, 24_000, 0, 0),
                clip("b", 40_000, 10_000, 0, 0),
                clip("w.L", 0, 48_000, 1, 0),
                clip("w.R", 0, 48_000, 1, 1),
            ],
        ),
        list(
            0x2630,
            &[fade(3, 0, 480), fade(2, 960, 960), fade(1, 100, 300)],
        ),
        list(
            0x1054,
            &[
                playlist(
                    0x1052,
                    0x1050,
                    "Mono",
                    &[
                        At(0, 0, FADE),
                        At(0, 0, PLAIN),
                        At(2, 24_000, FADE),
                        At(1, 24_000, PLAIN),
                        At(1, 34_000, FADE),
                        At(1, 60_000, MUTED),
                    ],
                ),
                playlist(
                    0x1052,
                    0x1050,
                    "Wide",
                    &[At(2, MUSICAL | (ORIGIN + 2 * BEAT), PLAIN)],
                ),
                playlist(
                    0x1052,
                    0x1050,
                    "Wide",
                    &[At(3, MUSICAL | (ORIGIN + 2 * BEAT), PLAIN)],
                ),
            ],
        ),
        list(0x1015, &[track("Mono", &[0]), track("Wide", &[1, 2])]),
        tempo(&[(0, 120.), (4 * BEAT, 60.)]),
        notes(&[&[
            (0, BEAT, 60, 100, 0),
            (BEAT, 9 * BEAT, 64, 90, 0),
            (3 * BEAT, BEAT, 67, 80, 0),
        ]]),
        list(
            0x2634,
            &[block(
                0x2633,
                1,
                &[span("m", ORIGIN + BEAT, 2 * BEAT), vec![0; 4]].concat(),
            )],
        ),
        list(
            0x1058,
            &[playlist(
                0x1057,
                0x1056,
                "Keys",
                &[At(0, MUSICAL | (ORIGIN + 4 * BEAT), PLAIN)],
            )],
        ),
        list(
            0x2030,
            &[
                marker(1, "Layout", 0, 8),
                marker(2, "Verse", 96, 9),
                marker(3, "Chorus", MUSICAL | (ORIGIN + 5 * BEAT), 9),
            ],
        ),
    ]
}
fn converted(raw: &[u8], prepare: impl FnOnce(&Path)) -> brotools_engine::Result<Session> {
    let dir = tempfile::tempdir()?;
    let song = dir.path().join("Song.ptx");
    fs::write(&song, raw)?;
    let audio = dir.path().join("Audio Files");
    fs::create_dir(&audio)?;
    wav(&audio.join("Mono.wav"), 1, 96_000);
    wav(&audio.join("Wide.wav"), 2, 48_000);
    prepare(&audio);
    let out = dir.path().join("New");
    let project = convert(&song, dir.path(), &out)?;
    assert_eq!(fs::read(out.join("Source.ptx"))?, raw);
    let doc = Session::load(&project)?;
    doc.prepare(&project)?;
    check::matches(raw, &out, &audio);
    Ok(doc)
}

/// Reads real sessions listed in a file, one "session|audio folder" a line:
/// BROTOOLS_PTX_LIST=... cargo test --release -p brotools-session-import -- --ignored
#[test]
#[ignore = "needs sessions that cannot be shared"]
fn listed_sessions_match_a_separate_reading() {
    let list = std::env::var("BROTOOLS_PTX_LIST").expect("BROTOOLS_PTX_LIST names a file");
    let lines = fs::read_to_string(list).unwrap();
    let real = lines.lines().map(|l| l.split_once('|').unwrap().0);
    let real = real.map(|song| fs::read(song).unwrap());
    start::are_like_real(&super::export::SKELETONS, &real.collect::<Vec<_>>());
    for line in lines.lines() {
        let (song, audio) = line.split_once('|').expect("session|audio folder");
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("New");
        convert(Path::new(song), Path::new(audio), &out).unwrap();
        let raw = fs::read(song).unwrap();
        println!("{:?}", check::matches(&raw, &out, Path::new(audio)));
        // Every check from here on makes copies of its own.
        drop(dir);
        assert!(rewritten(&raw) == raw, "{song} changed");
        index::is_rebuilt(&raw);
        export::is_laid_out_as_real(&raw);
        gain::is_read(&raw);
        gain::is_told(Path::new(song), Path::new(audio), &raw);
        stale::is_told_only_if_it_is_there(&raw);
        stereo_tracks_join(Path::new(song), Path::new(audio), &raw);
        faders_survive_saving(Path::new(song), Path::new(audio), &raw);
        markers_survive_saving(Path::new(song), Path::new(audio), &raw);
        names_survive_saving(Path::new(song), Path::new(audio), &raw);
        remove::rows_stay(Path::new(song), Path::new(audio), &raw);
        order::survives_saving(Path::new(song), Path::new(audio), &raw);
        remove::survives_saving(Path::new(song), Path::new(audio), &raw);
        automation_survives_saving(Path::new(song), Path::new(audio), &raw);
        save::clips_survive_saving(Path::new(song), Path::new(audio), &raw);
        mixer::seconds::survive_saving(Path::new(song), Path::new(audio), &raw);
        original::survives_in_place(Path::new(song), Path::new(audio), &raw);
        recordings::survive_saving(Path::new(song), Path::new(audio), &raw);
    }
}

/// Joining the sides of a real session changes neither its sound nor its file.
fn stereo_tracks_join(song: &Path, audio: &Path, raw: &[u8]) {
    let project = song.with_extension("brotools");
    let (before, _) = super::open(raw, audio, true, &project).unwrap();
    let mut now = before.clone();
    now.join_sides();
    let sides = |s: &Session| s.tracks.iter().filter(|t| t.balance == -1.).count();
    println!(
        "{} tracks became {}, {} of {} pairs left apart",
        before.tracks.len(),
        now.tracks.len(),
        sides(&now),
        sides(&before)
    );
    assert!(
        now.part_sides(&before) == before,
        "sides differ after parting"
    );
    let (bytes, lost) = saved(raw, audio, &project, &now);
    assert!(bytes == raw && lost.is_empty(), "{lost:?}");
    let mut pool = brotools_engine::MediaPool::default();
    let mut a = before.audition(&project, &mut pool).unwrap();
    let mut b = now.audition(&project, &mut pool).unwrap();
    let (mut worst, mut loudest) = (0f32, 0f32);
    for part in 1..8 {
        let mut out = [vec![[0f32; 2]; 48_000], vec![[0f32; 2]; 48_000]];
        for (p, out) in [&mut a, &mut b].into_iter().zip(&mut out) {
            p.seek(p.end() * part / 8);
            p.play();
            out.chunks_mut(512).for_each(|block| p.render(block));
        }
        for (a, b) in out[0].iter().flatten().zip(out[1].iter().flatten()) {
            worst = worst.max((a - b).abs());
            loudest = loudest.max(a.abs());
        }
    }
    println!("largest difference {worst:e} at peaks of {loudest}");
    assert!(worst < 1e-4 && loudest > 0.01);
}

/// Moves every resting fader and toggles each available mute.
fn faders_survive_saving(song: &Path, audio: &Path, raw: &[u8]) {
    let project = song.with_extension("brotools");
    let doc = Document::decode(raw).unwrap();
    let opened = super::assemble(&doc, audio, true, super::Place::Keep(&project)).unwrap();
    let mut now = opened.session;
    now.bind_media(&project).unwrap();
    let strips = &doc.mixer.as_ref().unwrap().as_ref().unwrap().strips;
    let mut moved = 0;
    for home in &opened.homes {
        // Basic folders have no audio fader. The reader preserves their
        // membership but cannot map a mixer feed or mute to them.
        if strips[home.strip].kind == super::mixer::Kind::Folder {
            let t = now
                .tracks
                .iter()
                .find(|t| t.origin == Some(home.origin))
                .unwrap();
            assert!(t.props.folder.is_some() && !t.routing.auxiliary);
            continue;
        }
        let mut tracks = now.tracks.iter_mut();
        let t = tracks.find(|t| t.origin == Some(home.origin)).unwrap();
        if t.gain_points.is_empty() {
            // Down, since a strip with two different volumes may have no room above.
            t.gain = if t.gain > 1e-5 { t.gain * 0.5 } else { 1. };
            // Native Master Faders have no mute. Adding one would force
            // the reader to treat the strip as an auxiliary on reload.
            if !t.is_master() {
                t.mute = !t.mute;
            }
            moved += 1;
        }
    }
    let (bytes, lost) = saved(raw, audio, &project, &now);
    println!("{moved} strips saved, {} differences", lost.len());
    lost.iter().take(12).for_each(|l| println!("  {l}"));
    // An inactive strip is silent whatever its mute says. All else has to go in.
    for line in &lost {
        let name = line.strip_suffix(": mute");
        let off = |name: &str| strips.iter().any(|s| s.name == name && !s.active);
        assert!(name.is_some_and(off), "{line}");
    }
    assert_eq!(bytes.len(), raw.len());
    let (again, _) = super::open(&bytes, audio, true, &project).unwrap();
    for master in now.tracks.iter().filter(|t| t.is_master()) {
        let after = again
            .tracks
            .iter()
            .find(|t| t.origin == master.origin)
            .unwrap();
        assert!(after.is_master());
        assert_eq!(after.routing, master.routing);
        assert!(!after.mute);
    }
}
/// Moves and renames every marker, and adds one.
fn markers_survive_saving(song: &Path, audio: &Path, raw: &[u8]) {
    let project = song.with_extension("brotools");
    let (mut now, _) = super::open(raw, audio, true, &project).unwrap();
    let Some(last) = now.locations.last().cloned() else {
        return;
    };
    for place in &mut now.locations {
        place.start += 12_345;
        place.name.push('+');
    }
    now.locations.push(brotools_engine::Location {
        number: 999,
        start: last.start + 48_000,
        ..last
    });
    let (bytes, lost) = saved(raw, audio, &project, &now);
    println!("{} markers changed", now.locations.len());
    assert_eq!(lost, Vec::<String>::new());
    let out = tempfile::tempdir().unwrap();
    let again = out.path().join("Again.ptx");
    fs::write(&again, &bytes).unwrap();
    let folder = out.path().join("New");
    convert(&again, audio, &folder).unwrap();
    check::matches(&bytes, &folder, audio);
}
/// Gives every track a new name, longer or shorter than the one it had.
fn names_survive_saving(song: &Path, audio: &Path, raw: &[u8]) {
    let project = song.with_extension("brotools");
    let doc = Document::decode(raw).unwrap();
    let opened = super::assemble(&doc, audio, true, super::Place::Keep(&project)).unwrap();
    let mut now = opened.session;
    now.bind_media(&project).unwrap();
    now.join_sides();
    let homes = opened.homes.iter().map(|h| h.origin).collect::<Vec<_>>();
    let mut names = std::collections::HashMap::new();
    for (n, t) in now.tracks.iter_mut().enumerate() {
        if t.origin.is_some_and(|o| homes.contains(&o)) {
            let new = format!("{n}{}", "é".repeat(n % 40));
            names.insert(std::mem::replace(&mut t.name, new.clone()), new);
        }
    }
    for t in &mut now.tracks {
        let sends = t.routing.sends.iter_mut().map(|s| &mut s.bus);
        let keys = t.inserts.iter_mut().filter_map(|i| i.key.as_mut());
        for to in t.routing.output.iter_mut().chain(sends).chain(keys) {
            if let Some(new) = names.get(to) {
                to.clone_from(new);
            }
        }
    }
    let (bytes, lost) = saved(raw, audio, &project, &now);
    println!("{} tracks renamed", names.len());
    assert_eq!(lost, Vec::<String>::new());
    let (mut again, _) = super::open(&bytes, audio, true, &project).unwrap();
    again.join_sides();
    for t in now
        .tracks
        .iter()
        .filter(|t| t.props.folder.is_some() && !t.routing.auxiliary)
    {
        let after = again.tracks.iter().find(|o| o.origin == t.origin).unwrap();
        assert_eq!(after.name, t.name);
        assert_eq!(after.props.folder, t.props.folder);
        assert_eq!(after.props.within, t.props.within);
        let members = |doc: &Session| {
            doc.tracks
                .iter()
                .filter(|c| c.props.within == t.props.folder.as_ref().map(|f| f.id))
                .map(|c| c.origin)
                .collect::<Vec<_>>()
        };
        assert_eq!(members(&now), members(&again));
    }
    let out = tempfile::tempdir().unwrap();
    let again = out.path().join("Again.ptx");
    fs::write(&again, &bytes).unwrap();
    let folder = out.path().join("New");
    convert(&again, audio, &folder).unwrap();
    check::matches(&bytes, &folder, audio);
}
/// Draws on every strip that rests, and lowers one point of those that move.
fn automation_survives_saving(song: &Path, audio: &Path, raw: &[u8]) {
    let project = song.with_extension("brotools");
    let doc = Document::decode(raw).unwrap();
    let opened = super::assemble(&doc, audio, true, super::Place::Keep(&project)).unwrap();
    let mut now = opened.session;
    now.bind_media(&project).unwrap();
    let (mut drawn, mut changed) = (0, 0);
    let mut lowered = Vec::new();
    let strips = &doc.mixer.as_ref().unwrap().as_ref().unwrap().strips;
    let homes = opened
        .homes
        .iter()
        .filter(|h| strips[h.strip].kind != super::mixer::Kind::Folder)
        .map(|h| h.origin)
        .collect::<Vec<_>>();
    let tracks = now.tracks.iter_mut();
    let tracks = tracks.filter(|t| t.origin.is_some_and(|o| homes.contains(&o)));
    // Ramps are close to the source, not equal. Each strip gets a time of its
    // own, or the small errors of a track, its bus and its master would add up.
    for (at, t) in (0..).step_by(400_000).zip(tracks) {
        let mut points = t.gain_points.to_vec();
        if points.is_empty() {
            let point = |frame, gain, step| brotools_engine::GainPoint { frame, gain, step };
            points = vec![
                point(at + 1_000, 1., false),
                point(at + 100_000, 0.25, true),
                point(at + 200_001, 0.7, false),
                point(at + 300_000, 0., false),
            ];
            if t.gain > 1. {
                t.gain = 1.;
                lowered.push(format!("{}: fader", t.name));
            }
            drawn += 1;
        } else {
            let middle = points.len() / 2;
            // Half of a silent point would be no edit.
            points[middle].gain = match points[middle].gain {
                0. => 0.5,
                gain => gain * 0.5,
            };
            changed += 1;
        }
        t.gain_points = points.into();
    }
    let (bytes, lost) = saved(raw, audio, &project, &now);
    let count = lost.len();
    println!("{drawn} lanes drawn, {changed} changed, {count} differences");
    // The lane of a resting strip whose two volumes differ has no place for the
    // difference. All else has to go in.
    let mixer = doc.mixer.as_ref().unwrap().as_ref().unwrap();
    let apart = |s: &&super::mixer::Strip| {
        let main = s.main.as_ref();
        main.is_some_and(|m| !m.volumes.moves() && m.own != Some(m.volume))
    };
    let apart = mixer.strips.iter().filter(apart).map(|s| s.name.as_str());
    let apart = apart.collect::<Vec<_>>();
    println!("{} resting strips have two different volumes", apart.len());
    for line in &lost {
        // A level that was lowered for the drawing stays out along with it.
        let level = line.strip_suffix(": fader");
        let level = level.filter(|_| lowered.contains(line));
        let name = level.or(line.strip_suffix(": volume automation"));
        assert!(name.is_some_and(|n| apart.contains(&n)), "{line}");
    }
    for name in apart {
        let told = lost.contains(&format!("{name}: volume automation"));
        assert!(told, "{name}");
    }
    let out = tempfile::tempdir().unwrap();
    let again = out.path().join("Again.ptx");
    fs::write(&again, &bytes).unwrap();
    let folder = out.path().join("New");
    convert(&again, audio, &folder).unwrap();
    check::matches(&bytes, &folder, audio);
}
/// The document with these edits, and those it could not take.
fn saved(raw: &[u8], audio: &Path, project: &Path, now: &Session) -> (Vec<u8>, Vec<String>) {
    let out = super::save(
        raw,
        audio,
        true,
        project,
        now,
        super::Before::Nothing.into(),
    )
    .unwrap();
    check::indexed(&out.bytes).unwrap();
    (out.bytes, out.missing)
}
fn rewritten(raw: &[u8]) -> Vec<u8> {
    super::tree::Document::read(raw).unwrap().write().unwrap()
}
#[test]
fn an_untouched_document_is_written_back_byte_for_byte() {
    for seed in [0, 1, 0xc5, 0xff] {
        // Long enough for several differently masked pages.
        let mut parts = sample();
        parts.push(block(0x7777, 4, &[0x5a; 20_000]));
        let raw = document(&parts, seed);
        assert_eq!(rewritten(&raw), raw);
    }
}

#[test]
fn edits_survive_every_mask_seed() {
    for seed in [0, 1, 0xc5, 0xff] {
        let doc = converted(&document(&sample(), seed), |_| {}).unwrap();
        let names = doc
            .tracks
            .iter()
            .map(|t| t.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, ["Mono", "Wide · L", "Wide · R", "Keys"]);
    }
}
#[test]
fn clips_fades_and_mutes_land_on_their_samples() {
    let doc = converted(&document(&sample(), 7), |_| {}).unwrap();
    let mono = &doc.tracks[0].clips;
    // The crossfade spans [23900, 24200) and borrows handles on both sides.
    assert_eq!(
        (mono[0].start, mono[0].offset, mono[0].frames),
        (0, 1000, 24_200)
    );
    assert_eq!(
        (mono[1].start, mono[1].offset, mono[1].frames),
        (23_900, 39_900, 10_100)
    );
    let (a, b) = (mono[0].fades.unwrap(), mono[1].fades.unwrap());
    assert_eq!(
        (a.first, a.end, a.fade_in, a.fade_out),
        (1000, 25_200, 480, 300)
    );
    assert_eq!(
        (b.first, b.end, b.fade_in, b.fade_out),
        (39_900, 50_000, 300, 960)
    );
    assert_eq!(
        mono.iter().map(|c| c.muted).collect::<Vec<_>>(),
        [false, false, true]
    );
    let (l, r) = (&doc.tracks[1], &doc.tracks[2]);
    assert_eq!((l.balance, r.balance), (-1., 1.));
    assert_eq!((l.clips[0].start, r.clips[0].start), (48_000, 48_000));
    assert_eq!(l.clips[0].media, r.clips[0].media);
    assert_eq!((l.take.unwrap().side, r.take.unwrap().side), (1, 2));
}
#[test]
fn tempo_notes_and_markers_follow_the_session_clock() {
    let doc = converted(&document(&sample(), 9), |_| {}).unwrap();
    // Four beats at 120, then one second per beat.
    let cues = doc
        .locations
        .iter()
        .map(|l| (l.number, l.start))
        .collect::<Vec<_>>();
    assert_eq!(cues, [(2, 96), (3, 144_000)]);
    let events = &doc.tracks[3].midi.as_ref().unwrap().events;
    let keys = events
        .iter()
        .filter(|e| e.status < 0xf0)
        .map(|e| (e.tick, e.status, e.data[0]))
        .collect::<Vec<_>>();
    // The clip hides the first and last notes and cuts the held one at its end.
    assert_eq!(keys, [(4 * 32_000, 0x90, 64), (6 * 32_000, 0x80, 64)]);
}
#[test]
fn damaged_or_unresolved_documents_create_nothing() {
    let good = document(&sample(), 3);
    for (cut, seed) in [(good.len() - 1, 0), (good.len() - 400, 0), (19, 0), (0, 0)] {
        assert!(converted(&good[..cut], |_| {}).is_err(), "{cut} {seed}");
    }
    let mut older = good.clone();
    older[18] = 1;
    assert!(Container::parse(&older).is_err());
    let mut bad = sample();
    bad[1] = list(0x262a, &[clip("a", 90_000, 24_000, 0, 0)]);
    assert!(Document::decode(&document(&bad, 3)).is_err());
    let mut bad = sample();
    bad[4] = list(0x1015, &[track("Mono", &[9])]);
    assert!(Document::decode(&document(&bad, 3)).is_err());
    let mut bad = sample();
    bad[1][9] = 99;
    assert!(Document::decode(&document(&bad, 3)).is_err());
}
#[test]
fn audio_must_match_the_session_record() {
    let raw = document(&sample(), 3);
    let error = converted(&raw, |d| fs::remove_file(d.join("Mono.wav")).unwrap())
        .unwrap_err()
        .to_string();
    assert!(error.contains("missing audio file Mono.wav"), "{error}");
    let error = converted(&raw, |d| wav(&d.join("Mono.wav"), 1, 95_999))
        .unwrap_err()
        .to_string();
    assert!(error.contains("does not match"), "{error}");
}
#[test]
fn inspection_needs_no_media() {
    let dir = tempfile::tempdir().unwrap();
    let song = dir.path().join("Song.ptx");
    fs::write(&song, document(&sample(), 3)).unwrap();
    let info = inspect(&song).unwrap();
    assert_eq!(info["sample_rate"], 48_000);
    assert_eq!(info["notes"], 3);
    assert_eq!(info["audio_files"].as_array().unwrap().len(), 2);
}

#[test]
fn opening_leaves_the_session_and_audio_where_they_are() {
    let dir = tempfile::tempdir().unwrap();
    let song = dir.path().join("Song.ptx");
    let raw = document(&sample(), 5);
    fs::write(&song, &raw).unwrap();
    let audio = dir.path().join("Audio Files");
    fs::create_dir(&audio).unwrap();
    wav(&audio.join("Mono.wav"), 1, 96_000);
    let error = open(&song, &Choices::default()).err().unwrap().to_string();
    assert!(error.contains("missing audio file Wide.wav"), "{error}");
    wav(&audio.join("Wide.wav"), 2, 48_000);
    let opened = open(&song, &Choices::default()).unwrap();
    assert!(!opened.saved && opened.project == dir.path().join("Song.brotools"));
    assert_eq!(
        opened.session.tracks[0].clips[0].media,
        Path::new("Audio Files").join("Mono.wav")
    );
    opened.session.prepare(&opened.project).unwrap();
    // Nothing is written until the user saves.
    let names = fs::read_dir(dir.path()).unwrap().count();
    assert_eq!((names, fs::read(&song).unwrap()), (2, raw));
}
/// The sample with its audio playlists and fades replaced.
fn edited(fades: &[Vec<u8>], events: &[At], clips: &[Vec<u8>]) -> Vec<u8> {
    let mut parts = sample();
    parts[1] = list(0x262a, clips);
    parts[2] = list(0x2630, fades);
    parts[3] = list(0x1054, &[playlist(0x1052, 0x1050, "Mono", events)]);
    parts[4] = list(0x1015, &[track("Mono", &[0])]);
    document(&parts, 3)
}
#[test]
fn a_crossfade_applies_to_both_clips_or_neither() {
    let events = [At(0, 0, PLAIN), At(0, 1000, FADE), At(1, 1000, PLAIN)];
    // The incoming clip is too short for the ramp even with its handle.
    let raw = edited(
        &[fade(1, 100, 300)],
        &events,
        &[clip("a", 0, 1000, 0, 0), clip("b", 5000, 50, 0, 0)],
    );
    let doc = converted(&raw, |_| {}).unwrap();
    for (c, want) in doc.tracks[0]
        .clips
        .iter()
        .zip([(0, 0, 1000), (1000, 5000, 50)])
    {
        assert_eq!((c.start, c.offset, c.frames), want);
        assert!(c.fades.is_none());
    }
    // Rounded edges overlap by one sample around a ramp that ends at the cut.
    let raw = edited(
        &[fade(1, 300, 300)],
        &events,
        &[clip("a", 0, 1001, 0, 0), clip("b", 5000, 900, 0, 0)],
    );
    let doc = converted(&raw, |_| {}).unwrap();
    let c = &doc.tracks[0].clips;
    assert_eq!((c[0].frames, c[1].start, c[1].offset), (1000, 700, 4700));
    assert_eq!(
        (c[0].fades.unwrap().fade_out, c[1].fades.unwrap().fade_in),
        (300, 300)
    );
}
#[test]
fn extreme_positions_and_unknown_flags_are_refused() {
    let clips = [clip("a", 0, 1000, 0, 0)];
    let far = [At(0, (1 << 60) - 1, PLAIN)];
    assert!(converted(&edited(&[], &far, &clips), |_| {}).is_err());
    let late = [At(0, MUSICAL | (MUSICAL - 1), PLAIN)];
    assert!(converted(&edited(&[], &late, &clips), |_| {}).is_err());
    let odd = [At(0, 0, [2, 1, 1])];
    assert!(converted(&edited(&[], &odd, &clips), |_| {}).is_err());
}
#[test]
fn repeated_tables_and_shared_recordings_are_refused() {
    let mut twice = sample();
    twice.push(twice[8].clone());
    let error = Document::decode(&document(&twice, 3)).err().unwrap();
    assert!(error.to_string().contains("repeats table"), "{error}");
    let mut parts = sample();
    parts[0] = media(&[("Mono.wav", 1, 96_000), ("mono.wav", 1, 96_000)]);
    parts[1] = list(0x262a, &[clip("a", 0, 9, 0, 0), clip("b", 0, 9, 1, 0)]);
    parts[2] = list(0x2630, &[]);
    parts[3] = list(
        0x1054,
        &[playlist(
            0x1052,
            0x1050,
            "M",
            &[At(0, 0, PLAIN), At(1, 9, PLAIN)],
        )],
    );
    parts[4] = list(0x1015, &[track("M", &[0])]);
    let error = converted(&document(&parts, 3), |_| {}).unwrap_err();
    assert!(
        error.to_string().contains("only one matching file"),
        "{error}"
    );
}
#[test]
fn dense_repeated_references_stop_early() {
    let chunk = vec![(0u64, 10u64, 60u8, 100u8, 0); 3000];
    let mut parts = sample();
    parts[6] = notes(&[&chunk]);
    let many = (0..1000).map(|n| At(0, MUSICAL | (ORIGIN + n * BEAT), PLAIN));
    parts[7] = list(
        0x2634,
        &[block(
            0x2633,
            1,
            &[span("m", ORIGIN, BEAT), vec![0; 4]].concat(),
        )],
    );
    parts[8] = list(
        0x1058,
        &[playlist(0x1057, 0x1056, "Keys", &many.collect::<Vec<_>>())],
    );
    let error = converted(&document(&parts, 3), |_| {}).unwrap_err();
    assert!(error.to_string().contains("too many events"), "{error}");
    let nested = block(0x7000, 1, &[0x5a, 1, 0, 2, 0, 0, 0, 1, 0].repeat(2_100_000));
    let error = Container::parse(&document(&[nested], 3)).err().unwrap();
    assert!(error.to_string().contains("too many blocks"), "{error}");
}
#[test]
fn nested_and_tiny_notes_keep_their_own_lengths() {
    let mut parts = sample();
    parts[6] = notes(&[&[
        (0, 100 * 30, 60, 100, 128),
        (20 * 30, 20 * 30, 60, 40, 37),
        (BEAT, BEAT + 1, 67, 80, 65),
        (BEAT, BEAT, 69, 80, 66),
        (2 * BEAT - 10, 10, 72, 90, 0),
    ]]);
    parts[7] = list(
        0x2634,
        &[block(
            0x2633,
            1,
            &[span("m", ORIGIN, 2 * BEAT), vec![0; 4]].concat(),
        )],
    );
    parts[8] = list(
        0x1058,
        &[playlist(
            0x1057,
            0x1056,
            "Keys",
            &[At(0, MUSICAL | ORIGIN, PLAIN)],
        )],
    );
    let doc = converted(&document(&parts, 3), |_| {}).unwrap();
    let events = &doc.tracks[3].midi.as_ref().unwrap().events;
    let keys = events
        .iter()
        .filter(|e| e.status < 0xf0)
        .map(|e| (e.tick, e.status, e.data[0], e.data[1]))
        .collect::<Vec<_>>();
    // The final note is shorter than a tick at the clip edge, so it is reported.
    // The invalid release and the one clipped by a single source tick become zero.
    assert_eq!(
        keys,
        [
            (0, 0x90, 60, 100),
            (20, 0x91, 60, 40),
            (40, 0x81, 60, 37),
            (100, 0x80, 60, 0),
            (32000, 0x90, 67, 80),
            (32000, 0x90, 69, 80),
            (64000, 0x80, 67, 0),
            (64000, 0x80, 69, 66)
        ]
    );
}
#[test]
fn audio_only_sessions_keep_their_tempo() {
    let mut parts = sample();
    parts.truncate(6);
    let doc = converted(&document(&parts, 3), |_| {}).unwrap();
    let last = doc.tracks.last().unwrap();
    assert_eq!(last.name, "Tempo");
    let map = last.midi.as_ref().unwrap();
    assert_eq!(
        map.events.iter().filter(|e| e.meta == Some(0x51)).count(),
        2
    );
}

#[test]
fn a_lost_tempo_map_is_noticed() {
    let mut parts = sample();
    parts.truncate(6);
    let (raw, dir) = opened(&parts);
    let project = dir.path().join("New/Session.brotools");
    let mut bad: serde_json::Value = serde_json::from_slice(&fs::read(&project).unwrap()).unwrap();
    let tracks = bad["tracks"].as_array_mut().unwrap();
    assert_eq!(tracks.pop().unwrap()["name"], "Tempo");
    fs::write(&project, bad.to_string()).unwrap();
    let out = dir.path().join("New");
    let passed = std::panic::catch_unwind(|| check::matches(&raw, &out, dir.path()));
    assert!(passed.is_err());
}
#[test]
fn musical_places_without_a_tempo_run_at_120() {
    let mut parts = sample();
    parts.truncate(5);
    opened(&parts);
}
/// Converts these tables and compares the result.
fn opened(parts: &[Vec<u8>]) -> (Vec<u8>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let raw = document(parts, 3);
    let song = dir.path().join("Song.ptx");
    fs::write(&song, &raw).unwrap();
    // Copies can differ in letter case, and backups are none of our business.
    wav(&dir.path().join("mono.WAV"), 1, 96_000);
    wav(&dir.path().join("Wide.wav"), 2, 48_000);
    fs::create_dir(dir.path().join("Backup")).unwrap();
    wav(&dir.path().join("Backup/Wide.wav"), 2, 100);
    let out = dir.path().join("New");
    convert(&song, dir.path(), &out).unwrap();
    check::matches(&raw, &out, dir.path());
    (raw, dir)
}

#[test]
fn letter_case_needs_a_chosen_folder_and_omissions_are_listed() {
    let dir = tempfile::tempdir().unwrap();
    let song = dir.path().join("Song.ptx");
    let events = [At(0, 0, PLAIN), At(0, 1000, FADE), At(1, 1000, PLAIN)];
    let clips = [clip("a", 0, 1000, 0, 0), clip("b", 5000, 50, 0, 0)];
    fs::write(&song, edited(&[fade(1, 100, 300)], &events, &clips)).unwrap();
    wav(&dir.path().join("mono.WAV"), 1, 96_000);
    let error = open(&song, &Choices::default()).err().unwrap();
    assert!(matches!(
        error.downcast_ref::<Trouble>(),
        Some(Trouble::Audio(_))
    ));
    let choices = Choices {
        audio: Some(dir.path().to_owned()),
        ..Default::default()
    };
    let opened = open(&song, &choices).unwrap();
    let all = opened.left_out.join("|");
    assert!(all.contains("mono.WAV was used for Mono.wav"), "{all}");
    assert!(
        all.contains("cross fade at sample 1000 not applied"),
        "{all}"
    );
}
#[test]
fn uneven_pairs_stay_editable_and_inactive_fades_do_nothing() {
    let mut parts = sample();
    parts[1] = list(
        0x262a,
        &[clip("w.L", 0, 1001, 1, 0), clip("w.R", 0, 1000, 1, 1)],
    );
    parts[2] = list(0x2630, &[fade(3, 0, 480)]);
    parts[3] = list(
        0x1054,
        &[
            playlist(0x1052, 0x1050, "W", &[At(0, 0, [1, 0, 1]), At(0, 0, PLAIN)]),
            playlist(0x1052, 0x1050, "W", &[At(1, 0, PLAIN)]),
        ],
    );
    parts[4] = list(0x1015, &[track("W", &[0, 1])]);
    let doc = converted(&document(&parts, 3), |_| {}).unwrap();
    assert!(doc.tracks[0].take.is_none() && doc.tracks[1].take.is_none());
    assert!(doc.tracks[0].clips[0].fades.is_none());
}
#[test]
fn repeated_lanes_and_nested_tables_are_refused() {
    let mut parts = sample();
    let wide = track("Many", &[0; 64]);
    parts[4] = list(0x1015, &vec![wide; 200]);
    let error = converted(&document(&parts, 3), |_| {}).unwrap_err();
    assert!(error.to_string().contains("too many events"), "{error}");
    let mut parts = sample();
    let core = span("a", 0, 10);
    let body = [core.clone(), core, vec![0; 48]].concat();
    parts[1] = list(0x262a, &[block(0x2629, 7, &body)]);
    let error = Document::decode(&document(&parts, 3)).err().unwrap();
    assert!(error.to_string().contains("repeats 0x2628"), "{error}");
    let mut parts = sample();
    let names = [
        &1u32.to_le_bytes()[..],
        &[2, 0, 0, 0, 0],
        &text("X"),
        b"EVAW",
    ]
    .concat();
    let mut table = parts[0][9..].to_vec();
    table.extend(block(0x103a, 1, &names));
    parts[0] = block(0x1004, 2, &table);
    let error = Document::decode(&document(&parts, 3)).err().unwrap();
    assert!(
        error.to_string().contains("repeats its audio names"),
        "{error}"
    );
}

#[test]
fn empty_clips_need_no_recording_and_aliases_are_one_file() {
    let mut parts = sample();
    parts[1] = list(0x262a, &[clip("a", 0, 9, 0, 0), clip("none", 0, 0, 1, 0)]);
    parts[2] = list(0x2630, &[]);
    let lane = playlist(0x1052, 0x1050, "M", &[At(0, 0, PLAIN), At(1, 9, PLAIN)]);
    parts[3] = list(0x1054, &[lane]);
    parts[4] = list(0x1015, &[track("M", &[0])]);
    converted(&document(&parts, 3), |d| {
        fs::remove_file(d.join("Wide.wav")).unwrap()
    })
    .unwrap();
    parts[0] = media(&[("Mono.wav", 1, 96_000), ("Alias.wav", 1, 96_000)]);
    parts[1] = list(0x262a, &[clip("a", 0, 9, 0, 0), clip("b", 0, 9, 1, 0)]);
    let linked = |d: &Path| fs::hard_link(d.join("Mono.wav"), d.join("Alias.wav")).unwrap();
    // Volumes without hard links cannot raise the question.
    let probe = tempfile::tempdir().unwrap();
    fs::write(probe.path().join("a"), "").unwrap();
    if fs::hard_link(probe.path().join("a"), probe.path().join("b")).is_ok() {
        let error = converted(&document(&parts, 3), linked).unwrap_err();
        assert!(
            error.to_string().contains("only one matching file"),
            "{error}"
        );
    }
}
#[test]
fn harmless_notices_cannot_hide_refusals() {
    let mut w = super::Warnings::default();
    for n in 0..6000 {
        w.push(serde_json::json!({"track":"A","applied":"linear","at":n}));
    }
    w.push(serde_json::json!({"track":"A","applied":"no","at":1}));
    let all = w.finish();
    assert!(all.iter().any(|v| v["applied"] == "no"));
    assert_eq!(all.last().unwrap()["count"], 1000);
    let mut w = super::Warnings::default();
    for _ in 0..5001 {
        w.push(serde_json::json!({"midi_track":"A","omitted_notes":10}));
    }
    let last = w.finish().pop().unwrap();
    assert_eq!((&last["count"], &last["affected"]), (&1.into(), &10.into()));
}

#[test]
fn the_separate_reading_notices_altered_projects() {
    let dir = tempfile::tempdir().unwrap();
    let raw = document(&sample(), 7);
    let song = dir.path().join("Song.ptx");
    fs::write(&song, &raw).unwrap();
    wav(&dir.path().join("Mono.wav"), 1, 96_000);
    wav(&dir.path().join("Wide.wav"), 2, 48_000);
    let out = dir.path().join("New");
    convert(&song, dir.path(), &out).unwrap();
    let counts = check::matches(&raw, &out, dir.path());
    assert!(counts["clips"] > 0 && counts["fades"] > 0 && counts["notes"] > 0);
    let altered = [
        ("/tracks/0/clips/0/start", 7),
        ("/tracks/0/clips/0/offset", 1001),
        ("/tracks/0/clips/0/fades/fade_in", 479),
        ("/tracks/3/midi/events/0/tick", 1),
        ("/tracks/3/midi/events/1/data/2", 33),
        ("/tracks/3/midi/events/2/tick", 128_002),
        ("/tracks/3/midi/events/3/tick", 128_002),
        ("/tracks/3/midi/events/3/data/1", 91),
        ("/tracks/3/midi/events/4/tick", 191_998),
        ("/locations/0/start", 9),
        ("/sample_rate", 44_100),
        ("/tracks/2/balance", -1),
    ];
    let altered = altered.map(|(path, value)| (path, value.into()));
    all_noticed(&raw, dir.path(), &altered);
}
/// Changes one value at a time in the project under `New` in this folder.
fn all_noticed(raw: &[u8], dir: &Path, altered: &[(&str, serde_json::Value)]) {
    let out = dir.join("New");
    let project = out.join("Session.brotools");
    let good = fs::read(&project).unwrap();
    for (path, value) in altered {
        let mut bad: serde_json::Value = serde_json::from_slice(&good).unwrap();
        // Fields at their default are left out of the file, so add those.
        let (parent, field) = path.rsplit_once('/').unwrap();
        if let Some(serde_json::Value::Object(o)) = bad.pointer_mut(parent) {
            o.entry(field).or_insert(serde_json::Value::Null);
        }
        let place = bad.pointer_mut(path).unwrap_or_else(|| panic!("no {path}"));
        assert_ne!(place, value, "{path}");
        *place = value.clone();
        fs::write(&project, bad.to_string()).unwrap();
        let passed = std::panic::catch_unwind(|| check::matches(raw, &out, dir));
        assert!(passed.is_err(), "{path} went unnoticed");
    }
    fs::write(&project, good).unwrap();
    check::matches(raw, &out, dir);
}
