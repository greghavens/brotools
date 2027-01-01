//! New recordings that go into the list of a session.
use super::super::{
    Before, Clock, Earlier,
    clips::Book,
    document, local_audio,
    order::Order,
    recordings as writer, save,
    tree::{self, Node, Part},
};
use super::*;
use brotools_engine::{Clip, Track, broadcast, inspect_wav};
use hound::SampleFormat::{self, Float, Int};
use std::time::{Duration, UNIX_EPOCH};

pub(super) type Kind = (u16, u16, SampleFormat);
const KINDS: [Kind; 5] = [
    (1, 32, Float),
    (2, 32, Float),
    (1, 24, Int),
    (2, 24, Int),
    (1, 16, Int),
];
const ALONE: &str = "new recording, the session has none of the same kind to go by";

pub(super) fn take(path: &Path, (channels, bits, format): Kind, rate: u32, frames: u32) {
    let spec = hound::WavSpec {
        channels,
        sample_rate: rate,
        bits_per_sample: bits,
        sample_format: format,
    };
    let mut wav = hound::WavWriter::create(path, spec).unwrap();
    for n in 0..frames * u32::from(channels) {
        match format {
            Float => wav.write_sample((n % 100) as f32 / 200.).unwrap(),
            Int => wav.write_sample((n % 100) as i32).unwrap(),
        }
    }
    wav.finalize().unwrap();
}
/// Adds what other programs say about a file.
fn describe(path: &Path, maker: &str, time: u64, umid: &[u8; 32]) {
    let mut raw = fs::read(path).unwrap();
    let mut about = vec![0; 602];
    about[256..256 + maker.len()].copy_from_slice(maker.as_bytes());
    about[338..346].copy_from_slice(&time.to_le_bytes());
    about[346] = 1;
    about[348..380].copy_from_slice(umid);
    raw.extend(b"bext");
    raw.extend(602u32.to_le_bytes());
    raw.extend(about);
    let size = raw.len() as u32 - 8;
    raw[4..8].copy_from_slice(&size.to_le_bytes());
    fs::write(path, raw).unwrap();
}
pub(super) fn clip(media: &str, start: u64, offset: u64, frames: u64) -> Clip {
    Clip {
        muted: false,
        sha256: None,
        media: Path::new("Audio Files").join(media),
        right: None,
        start,
        offset,
        frames,
        gain: 1.,
        fades: None,
        props: Default::default(),
    }
}
fn records(raw: &[u8]) -> Vec<Node> {
    let mut tree = tree::Document::read(raw).unwrap();
    tree.table(0x1004).unwrap().of(0x1003).cloned().collect()
}
fn bytes(node: &Node, part: usize) -> &[u8] {
    match &node.parts[part] {
        Part::Bytes(b) => b,
        Part::Node(_) => panic!("a block in place of bytes"),
    }
}
/// The time of the last change in steps of 100 ns since 1601.
fn stored_date(path: &Path) -> [u8; 8] {
    let at = fs::metadata(path).unwrap().modified().unwrap();
    let since = at.duration_since(UNIX_EPOCH).unwrap() + Duration::from_secs(11_644_473_600);
    ((since.as_nanos() / 100) as u64).to_le_bytes()
}

/// Whether the user cut a clip out of a recording of this kind. Written down
/// apart from the code that looks for one.
fn cut(raw: &[u8], doc: &Document, files: &Path, kind: Kind) -> bool {
    let like = |n: usize| is(&files.join(&doc.media[n].name), kind);
    // One record of the five sessions has another flag there. What it stands for
    // is not known.
    let plain = |r: &Node| bytes(r.of(0x2106).next().unwrap(), 0)[39] == 0;
    let mut all = records(raw).into_iter().enumerate();
    if !all.any(|(n, r)| plain(&r) && like(n)) {
        return false;
    }
    let mut tree = tree::Document::read(raw).unwrap();
    let rows = tree.table(0x262a).unwrap().clone();
    doc.clips.iter().zip(rows.of(0x2629)).any(|(c, row)| {
        let core = row.of(0x2628).next().unwrap();
        let fresh = bytes(core, 0)[4 + c.name.len() + 4] != 8;
        let bent = core.parts.len() > 1 || bytes(row, 1)[39..48] != [0; 9];
        !fresh && !bent && like(c.media)
    })
}
fn is(file: &Path, kind: Kind) -> bool {
    let found = inspect_wav(file).map(|(s, _)| (s.channels, s.bits_per_sample, s.sample_format));
    found.is_ok_and(|k| k == kind)
}
/// What a record says, by its place in a whole one.
#[derive(Debug, PartialEq)]
struct Said {
    number: u32,
    form: [u8; 2],
    frames: u64,
    dates: [[u8; 8]; 2],
    maker: String,
    time: u64,
    material: [u8; 16],
}
fn said(record: &Node) -> Said {
    let form = bytes(record.of(0x1001).next().unwrap(), 0);
    let about = record.of(0x2106).next().unwrap();
    let (head, tail) = (bytes(about, 0), bytes(about, 2));
    let number = |b: &[u8]| b.iter().rev().fold(0u64, |n, b| n << 8 | u64::from(*b));
    // The name of the program stands at the same place in every record. What
    // follows moves with its length.
    let at = 49;
    let size = number(&head[at..at + 4]) as usize;
    let field = at + 4 + size;
    assert_eq!((head[field + 33], head[field + 34] & 15), (1, 0));
    let from = field + 38;
    let end = from + usize::from(head[field + 34] >> 4);
    assert_eq!(head[end], 0);
    let label = tail.windows(4).position(|w| w == [6, 10, 43, 52]).unwrap();
    assert_eq!(form[23..31], tail[label + 16..label + 24]);
    let id = head.last_chunk::<16>().unwrap();
    assert!(id[6] >> 4 == 4 && id[8] >> 6 == 2, "{id:02x?}");
    Said {
        number: number(&bytes(record, 0)[..4]) as u32,
        form: form[4..6].try_into().unwrap(),
        frames: number(&form[6..14]),
        dates: [at - 20, end + 1].map(|at| head[at..at + 8].try_into().unwrap()),
        maker: String::from_utf8(head[at + 4..at + 4 + size].to_vec()).unwrap(),
        time: number(&head[from..end]),
        material: tail[label + 16..label + 32].try_into().unwrap(),
    }
}

/// Puts a take of every kind on the tracks of a copy of a real session.
pub(super) fn survive_saving(song: &Path, audio: &Path, raw: &[u8]) {
    // Beside the audio its copies can share space with it on some drives.
    let near = std::env::var_os("BROTOOLS_PTX_NEAR");
    let dir = near.map_or_else(tempfile::tempdir, tempfile::tempdir_in);
    let dir = dir.unwrap();
    let home = dir.path().join("Song");
    let files = home.join("Audio Files");
    fs::create_dir_all(&files).unwrap();
    for from in super::super::local_audio(audio).unwrap().values().flatten() {
        fs::copy(from, files.join(from.file_name().unwrap())).unwrap();
    }
    let path = home.join(song.file_name().unwrap());
    fs::write(&path, raw).unwrap();
    let fresh = || open(&path, &Choices::default()).unwrap();
    let opened = fresh();
    let (before, mut original) = (opened.session, opened.original.unwrap());
    let doc = Document::decode(raw).unwrap();
    // What the records of the session say is what its files say.
    let mut agreed = 0;
    for (n, (media, record)) in doc.media.iter().zip(records(raw)).enumerate() {
        let file = files.join(&media.name);
        let Ok(Some(b)) = broadcast(&file) else {
            continue;
        };
        let said = said(&record);
        let (spec, frames) = inspect_wav(&file).unwrap();
        assert_eq!(said.number as usize, n + 1);
        let form = [spec.channels as u8, spec.bits_per_sample as u8];
        assert_eq!((said.form, said.frames), (form, frames), "{}", media.name);
        assert_eq!(said.time, b.time_reference, "{}", media.name);
        assert_eq!(Some(said.maker), b.originator, "{}", media.name);
        assert_eq!(said.material, b.umid[16..32], "{}", media.name);
        agreed += 1;
    }
    let end = before.tracks.iter().flat_map(|t| &t.clips);
    let end = end.map(|c| c.start + c.frames).max().unwrap() + 1_000;
    let mono = |c: &Clip| {
        let file = files.join(c.media.file_name().unwrap());
        c.right.is_none() && inspect_wav(&file).is_ok_and(|(s, _)| s.channels == 1)
    };
    let wide = |t: &Track| {
        let row = doc.tracks.iter().find(|r| r.name == t.name);
        row.is_some_and(|r| r.channels.len() == 2)
    };
    let mut both = Vec::new();
    for known in [false, true] {
        let mut now = before.clone();
        let mut names = Vec::new();
        for (n, kind) in (0..).zip(KINDS) {
            if cut(raw, &doc, &files, kind) != known {
                continue;
            }
            let name = format!("Bro take {n}.wav");
            take(&files.join(&name), kind, doc.rate, 4_000);
            let fits = |t: &&mut Track| match kind.0 {
                2 => wide(t),
                _ => !wide(t) && t.clips.iter().any(mono),
            };
            // Two files in one channel each also make a stereo clip.
            if kind.0 == 1
                && let Some(track) = now
                    .tracks
                    .iter_mut()
                    .find(|t| !t.clips.is_empty() && wide(t))
            {
                let sides = ["L", "R"].map(|side| format!("Bro pair {n}.{side}.wav"));
                sides
                    .iter()
                    .for_each(|s| take(&files.join(s), kind, doc.rate, 4_000));
                let mut both = clip(&sides[0], end + n * 10_000, 0, 4_000);
                both.right = Some(brotools_engine::Side {
                    media: Path::new("Audio Files").join(&sides[1]),
                    sha256: None,
                });
                track.clips.push(both);
                names.extend(sides);
            }
            let mut tracks = now.tracks.iter_mut().filter(|t| !t.clips.is_empty());
            let Some(track) = tracks.find(fits) else {
                continue;
            };
            let at = end + n * 10_000;
            track.clips.push(clip(&name, at, 0, 4_000));
            track.clips.push(clip(&name, at + 5_000, 500, 700));
            names.push(name);
        }
        let out = original.rewrite(&now).unwrap();
        if !known {
            for name in &names {
                assert!(out.missing.contains(&format!("{name}: {ALONE}")), "{name}");
            }
            // Nothing else is said but that the clips are missing.
            let mut rest = out.missing.iter().filter(|l| !l.ends_with(ALONE));
            assert!(rest.all(|l| l.ends_with(": clips")), "{:?}", out.missing);
            assert!(out.bytes == raw);
        } else {
            assert_eq!(out.missing, Vec::<String>::new());
            let bytes = out.bytes.clone();
            let (old, new) = (records(raw), records(&bytes));
            assert!(new[..old.len()] == old[..] && new.len() == old.len() + names.len());
            for (n, (name, record)) in names.iter().zip(&new[old.len()..]).enumerate() {
                let said = said(record);
                assert_eq!(said.number as usize, old.len() + n + 1);
                assert_eq!(said.frames, 4_000);
                assert_eq!(said.dates, [stored_date(&files.join(name)); 2]);
                assert_eq!(said.maker, "");
                // The first clip of a take starts where its recording did.
                let clips = now.tracks.iter().flat_map(|t| &t.clips);
                let first = clips.filter(|c| c.files().any(|f| f.0.ends_with(name)));
                let first = first.map(|c| c.start);
                assert_eq!(said.time, first.min().unwrap());
            }
            if !names.is_empty() {
                original.replace(out).unwrap();
            }
            let count = |s: &Session| s.tracks.iter().map(|t| t.clips.len()).sum::<usize>();
            assert_eq!(count(&fresh().session), count(&now));
            let out = tempfile::tempdir().unwrap();
            let folder = out.path().join("New");
            convert(&path, &files, &folder).unwrap();
            check::matches(&bytes, &folder, &files);
        }
        both.push(names.len());
    }
    println!(
        "{agreed} records agree with their files, {} new recordings refused, {} saved",
        both[0], both[1]
    );
}

/// A record as real sessions have it, with the parts that vary in it.
pub(super) fn record(
    number: u32,
    kind: [u8; 2],
    frames: u64,
    maker: &str,
    time: u32,
    flag: u8,
) -> Vec<u8> {
    padded(number, kind, frames, maker, time, flag, 32)
}
/// The same with this many zeros in the block that has only those.
fn padded(
    number: u32,
    kind: [u8; 2],
    frames: u64,
    maker: &str,
    time: u32,
    flag: u8,
    zeros: usize,
) -> Vec<u8> {
    let material = [number as u8, 7, 7, 7, 7, 7, 7, 0];
    let mut form = 48_000u32.to_le_bytes().to_vec();
    form.extend(kind);
    form.extend(frames.to_le_bytes());
    form.extend([3, 0, 0, 0, 0, 0, 0, 0, 0x2a]);
    form.extend(material);
    let date = [9, 9, 9, 9, 9, 9, 0xda, 1];
    let mut head = vec![0; 29];
    head.extend(date);
    head.extend([1, 0, flag, 4, 0, 0, 0, 0, 0, 0, 0, 1]);
    head.extend(text(maker));
    head.extend([0; 33]);
    head.extend([1, 0x40, 0, 0, 0]);
    head.extend(time.to_le_bytes());
    head.push(0);
    head.extend(date);
    head.extend([kind[1] / 32, 0, 0, kind[0] - 1]);
    head.extend([0; 18]);
    head.extend([
        number as u8,
        1,
        1,
        1,
        1,
        1,
        0x41,
        1,
        0x81,
        1,
        1,
        1,
        1,
        1,
        1,
        1,
    ]);
    let mut tail = vec![0; 17];
    tail.push(kind[0] - 1);
    tail.extend([6, 10, 43, 52, 1, 1, 1, 5, 1, 1, 15, 16, 19, 0, 0, 0]);
    tail.extend(material);
    tail.extend([5; 8]);
    tail.extend([0; 8]);
    let about = [head, block(0x4301, 1, &vec![0; zeros]), tail].concat();
    let body = [
        number.to_le_bytes().to_vec(),
        block(0x1001, 2, &form),
        block(0x1033, 1, &[]),
        block(0x2106, 3, &about),
        vec![0; 4],
    ];
    block(0x1003, 9, &body.concat())
}
/// A clip that was cut from its recording.
pub(super) fn part(name: &str, offset: u32, frames: u32, media: u32, channel: u32) -> Vec<u8> {
    let mut core = text(name);
    core.extend([1, 0x40, 0x40, 0x44, 8]);
    [offset, frames, offset, offset]
        .iter()
        .for_each(|n| core.extend(n.to_le_bytes()));
    core.extend([0xff; 8]);
    let mut body = block(0x2628, 3, &core);
    body.extend(media.to_le_bytes());
    body.extend(channel.to_le_bytes());
    body.extend([0, 0, 0x80, 0x3f, 0, 0, 0x80, 0x3f, 0, 0, 0, 0, 0, 0, 0]);
    body.extend([media as u8, channel as u8, 1, 1, 1, 1, 0x41, 1, 0x81]);
    body.extend([1; 7]);
    body.extend([0; 9]);
    block(0x2629, 7, &body)
}
/// The generated session with records like that.
pub(super) fn blocks(flag: u8) -> Vec<Vec<u8>> {
    let mono = record(1, [1, 16], 96_000, "Pro Tools", 0x1234_5678, flag);
    let wide = record(2, [2, 16], 48_000, "Another", 0x0102_0304, flag);
    listing([mono, wide])
}
fn listing([mono, wide]: [Vec<u8>; 2]) -> Vec<Vec<u8>> {
    let mut names = 5u32.to_le_bytes().to_vec();
    let mut row = |kind: u8, parent: u32, name: &str, end: &[u8; 4]| {
        names.push(kind);
        names.extend(parent.to_le_bytes());
        names.extend(text(name));
        names.extend(end);
    };
    row(1, 4, "Audio Files", &[0; 4]);
    row(2, 0, "Mono.wav", b"EVAW");
    row(2, 0, "Wide.wav", b"EVAW");
    row(0, u32::MAX, "Disk", &[0; 4]);
    row(1, 3, "Song", &[0; 4]);
    let body = [
        2u32.to_le_bytes().to_vec(),
        block(0x103a, 1, &names),
        block(0x103a, 1, &[0; 4]),
        mono,
        wide,
    ];
    let mut all = sample();
    all[0] = block(0x1004, 2, &body.concat());
    all[1] = list(
        0x262a,
        &[
            part("a", 1000, 24_000, 0, 0),
            part("b", 40_000, 10_000, 0, 0),
            part("w.L", 0, 48_000, 1, 0),
            part("w.R", 0, 48_000, 1, 1),
        ],
    );
    all
}
pub(super) struct Song {
    dir: tempfile::TempDir,
    pub(super) raw: Vec<u8>,
    pub(super) now: Session,
    pub(super) original: crate::Original,
}
impl Song {
    pub(super) fn new(blocks: &[Vec<u8>]) -> Self {
        Self::with(blocks, &[("Mono.wav", 1, 96_000), ("Wide.wav", 2, 48_000)])
    }
    /// One that plays these files.
    pub(super) fn with(blocks: &[Vec<u8>], media: &[(&str, u16, u32)]) -> Self {
        Self::of(document(blocks, 0xc5), media)
    }
    pub(super) fn of(raw: Vec<u8>, media: &[(&str, u16, u32)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let files = dir.path().join("Song/Audio Files");
        fs::create_dir_all(&files).unwrap();
        for (name, channels, frames) in media {
            wav(&files.join(name), *channels, *frames);
        }
        let path = dir.path().join("Song/Song.ptx");
        fs::write(&path, &raw).unwrap();
        let opened = open(&path, &Choices::default()).unwrap();
        Self {
            dir,
            raw,
            now: opened.session,
            original: opened.original.unwrap(),
        }
    }
    pub(super) fn dir(&self) -> &Path {
        self.dir.path()
    }
    pub(super) fn file(&self, name: &str) -> std::path::PathBuf {
        self.dir.path().join("Song/Audio Files").join(name)
    }
    pub(super) fn track(&mut self, name: &str) -> &mut Track {
        let mut tracks = self.now.tracks.iter_mut();
        tracks.find(|t| t.name == name).unwrap()
    }
    pub(super) fn save(&self) -> (Vec<u8>, Vec<String>) {
        let out = self.original.rewrite(&self.now).unwrap();
        (out.bytes, out.missing)
    }
    /// The same with this file in its place, which an earlier save left there.
    pub(super) fn save_over(&self, disk: &[u8]) -> (Vec<u8>, Vec<String>) {
        let out = self.after(super::super::Before::File(disk)).unwrap();
        (out.bytes, out.missing)
    }
    /// A save after what is known of an earlier one.
    pub(super) fn after(
        &self,
        last: super::super::Before,
    ) -> brotools_engine::Result<crate::Rewritten> {
        let folder = self.dir.path().join("Song");
        let project = folder.join("Song.brotools");
        super::super::save(&self.raw, &folder, false, &project, &self.now, last.into())
    }
    /// What the app takes for saved from then on.
    pub(super) fn reopened(&self) -> Session {
        self.original.rewrite(&self.now).unwrap().reopened
    }
    /// Puts what can be written in place of the file, as the app does.
    pub(super) fn replace(&mut self) {
        let out = self.original.rewrite(&self.now).unwrap();
        self.original.replace(out).unwrap();
    }
    /// Saves everything and has the separate reading confirm it.
    pub(super) fn kept(&self) -> Vec<u8> {
        self.compared().0
    }
    /// The same, with how much was compared.
    pub(super) fn compared(&self) -> (Vec<u8>, check::Counts) {
        let (saved, lost) = self.save();
        assert_eq!(lost, Vec::<String>::new());
        let song = self.dir.path().join("Song/Again.ptx");
        fs::write(&song, &saved).unwrap();
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path().join("New");
        convert(&song, song.parent().unwrap(), &folder).unwrap();
        let counts = check::matches(&saved, &folder, &self.file(""));
        (saved, counts)
    }
}
pub(super) const MONO: Kind = (1, 16, Int);
const WIDE: Kind = (2, 16, Int);

#[test]
fn takes_are_listed_with_what_their_files_say() {
    let mut song = Song::new(&blocks(0));
    take(&song.file("Vox_01.wav"), MONO, 48_000, 9_000);
    take(&song.file("Room.wav"), WIDE, 48_000, 5_000);
    let umid = |n: u8| {
        let mut id = [n; 32];
        id[..16].copy_from_slice(&[6, 10, 43, 52, 1, 1, 1, 5, 1, 1, 15, 16, 19, 0, 0, 0]);
        id[23] = 0;
        id
    };
    describe(&song.file("Room.wav"), "Somebody Else", 0x55_4433, &umid(9));
    song.track("Mono")
        .clips
        .push(clip("Vox_01.wav", 0x20_0000, 0, 9_000));
    song.track("Mono")
        .clips
        .push(clip("Vox_01.wav", 0x21_0000, 100, 700));
    song.track("Wide")
        .clips
        .push(clip("Room.wav", 0x20_0000, 0, 5_000));
    let saved = song.kept();
    // The same session gives the same file again.
    assert!(song.save().0 == saved);
    let (old, new) = (records(&song.raw), records(&saved));
    assert!(new[..2] == old[..] && new.len() == 4);
    let [room, vox] = [said(&new[2]), said(&new[3])];
    let date = |name: &str| [stored_date(&song.file(name)); 2];
    let expected = Said {
        number: 3,
        form: [2, 16],
        frames: 5_000,
        dates: date("Room.wav"),
        maker: "Somebody Else".into(),
        time: 0x55_4433,
        material: umid(9)[16..].try_into().unwrap(),
    };
    assert_eq!(room, expected);
    let expected = Said {
        number: 4,
        form: [1, 16],
        frames: 9_000,
        dates: date("Vox_01.wav"),
        maker: String::new(),
        time: 0x20_0000,
        ..vox
    };
    assert_eq!(said(&new[3]), expected);
    assert!(vox.material != room.material && vox.material[7] == 0);
    let ids = new.iter().map(|r| {
        let about = bytes(r.of(0x2106).next().unwrap(), 0);
        about[about.len() - 16..].to_vec()
    });
    assert_eq!(ids.collect::<std::collections::HashSet<_>>().len(), 4);
    // The whole takes come first, then the part of one.
    let doc = Document::decode(&saved).unwrap();
    let rows = doc.clips[4..].iter();
    let rows = rows.map(|c| (&*c.name, c.media, c.channel, c.offset, c.frames));
    assert_eq!(
        rows.collect::<Vec<_>>(),
        [
            ("Room.L", 2, 0, 0, 5_000),
            ("Room.R", 2, 1, 0, 5_000),
            ("Vox_01", 3, 0, 0, 9_000),
            ("Vox_01-01", 3, 0, 100, 700),
        ]
    );
    // Folders are named by their row, and two rows went in ahead of them.
    let mut tree = tree::Document::read(&saved).unwrap();
    let names = tree.table(0x1004).unwrap().child(0x103a).unwrap();
    let names = names.flat().unwrap();
    let (mut at, mut found) = (4, Vec::new());
    while at < names.len() {
        let word = |at: usize| u32::from_le_bytes(names[at..at + 4].try_into().unwrap());
        let size = word(at + 5) as usize;
        let name = String::from_utf8(names[at + 9..at + 9 + size].to_vec()).unwrap();
        found.push((names[at], word(at + 1), name));
        at += 13 + size;
    }
    let row = |kind, parent, name: &str| (kind, parent, name.to_owned());
    assert_eq!(names[..4], 7u32.to_le_bytes());
    assert_eq!(
        found,
        [
            row(1, 6, "Audio Files"),
            row(2, 0, "Mono.wav"),
            row(2, 0, "Wide.wav"),
            row(2, 0, "Room.wav"),
            row(2, 0, "Vox_01.wav"),
            row(0, u32::MAX, "Disk"),
            row(1, 5, "Song"),
        ]
    );
}

/// A save holds what the session does, and the file of the take stays.
#[test]
fn a_take_goes_with_its_clip_or_its_track() {
    for whole in [false, true] {
        let mut song = Song::new(&super::order::tables(&[]));
        take(&song.file("Vox_01.wav"), MONO, 48_000, 9_000);
        let new = clip("Vox_01.wav", 0x20_0000, 0, 9_000);
        song.track("Mono").clips.push(new);
        let saved = song.kept();
        assert_eq!(records(&saved).len(), 3);
        let out = song.original.rewrite(&song.now).unwrap();
        song.original.replace(out).unwrap();
        match whole {
            true => song.now.tracks.retain(|t| t.name != "Mono"),
            false => drop(song.track("Mono").clips.pop()),
        }
        let (bytes, lost) = song.save();
        assert_eq!(lost, Vec::<String>::new());
        // Those of the opened file stay without a track as well.
        assert!(records(&bytes) == records(&song.raw));
        assert!(whole || bytes == song.raw);
        assert!(song.file("Vox_01.wav").exists());
    }
}

#[test]
fn a_recording_that_cannot_be_listed_is_named_with_the_reason() {
    type Prepare = fn(&mut Song) -> Clip;
    let cases: [(u8, Prepare, &str); 9] = [
        (
            0,
            |s| {
                take(&s.file("New.wav"), MONO, 48_000, 900);
                describe(&s.file("New.wav"), "X", 5, &[3; 32]);
                clip("New.wav", 900_000, 0, 900)
            },
            "new recording, its material number is of an unknown kind",
        ),
        (
            0,
            |s| {
                take(&s.file("New.wav"), MONO, 48_000, 900);
                describe(&s.file("New.wav"), "Bühne", 5, &[0; 32]);
                clip("New.wav", 900_000, 0, 900)
            },
            "new recording, the name of the program that made it is not plain text",
        ),
        (
            0,
            |s| {
                take(&s.file("New.wav"), (1, 32, Float), 48_000, 900);
                clip("New.wav", 900_000, 0, 900)
            },
            ALONE,
        ),
        // A flag nobody has seen on a plain recording.
        (
            0x10,
            |s| {
                take(&s.file("New.wav"), MONO, 48_000, 900);
                clip("New.wav", 900_000, 0, 900)
            },
            ALONE,
        ),
        (
            0,
            |s| {
                take(&s.file("New.wav"), MONO, 44_100, 900);
                clip("New.wav", 900_000, 0, 900)
            },
            "new recording, at another sample rate",
        ),
        (
            0,
            |s| {
                let far = s.dir.path().join("New.wav");
                take(&far, MONO, 48_000, 900);
                let mut clip = clip("New.wav", 900_000, 0, 900);
                clip.media = far;
                clip
            },
            "new recording, not in the folder with the recordings of the session",
        ),
        (
            0,
            |s| {
                fs::hard_link(s.file("Mono.wav"), s.file("New.wav")).unwrap();
                clip("New.wav", 900_000, 0, 900)
            },
            "new recording, the same file as another one",
        ),
        (
            0,
            |s| {
                fs::write(s.file("New.wav"), b"no sound").unwrap();
                clip("New.wav", 900_000, 0, 900)
            },
            "new recording, not a WAV file that can be described",
        ),
        (
            0,
            |_| clip("New.wav", 900_000, 0, 900),
            "new recording, not in the folder with the recordings of the session",
        ),
    ];
    for (n, (flag, prepare, why)) in cases.into_iter().enumerate() {
        let mut song = Song::new(&blocks(flag));
        let new = prepare(&mut song);
        song.track("Mono").clips.push(new);
        let (saved, lost) = song.save();
        assert_eq!(
            lost,
            ["Mono: clips".into(), format!("New.wav: {why}")],
            "{n}"
        );
        assert!(saved == song.raw, "{n}");
    }
}

#[test]
fn a_track_that_cannot_be_written_adds_no_recording() {
    let mut song = Song::new(&blocks(0));
    for name in ["One.wav", "Two.wav"] {
        take(&song.file(name), WIDE, 48_000, 900);
    }
    take(&song.file("Vox.wav"), MONO, 48_000, 900);
    // The format has no place for the gain of a clip.
    let mut loud = clip("Vox.wav", 900_000, 0, 900);
    loud.gain = 2.;
    song.track("Mono").clips.push(loud);
    song.track("Wide")
        .clips
        .push(clip("One.wav", 900_000, 0, 900));
    song.track("Wide")
        .clips
        .push(clip("Two.wav", 950_000, 0, 900));
    let (saved, lost) = song.save();
    assert_eq!(lost, ["Mono: clips"]);
    let doc = Document::decode(&saved).unwrap();
    let names = doc.media.iter().map(|m| m.name.as_str());
    assert_eq!(
        names.collect::<Vec<_>>(),
        ["Mono.wav", "Wide.wav", "One.wav", "Two.wav"]
    );
    assert_eq!(doc.clips.len(), 4 + 4);
}

#[test]
fn a_save_elsewhere_takes_new_recordings_along() {
    let mut song = Song::new(&blocks(0));
    take(&song.file("Vox.wav"), MONO, 48_000, 900);
    song.track("Mono")
        .clips
        .push(clip("Vox.wav", 900_000, 0, 900));
    let away = song.dir.path().join("Away");
    fs::create_dir(&away).unwrap();
    let far = away.join("Far.ptx");
    let out = song.original.rewrite(&song.now).unwrap();
    assert!(out.missing.is_empty());
    let plan = song.original.plan_copies(&far, &out).unwrap();
    assert!(plan.absent.is_empty());
    song.original.save_as(&far, out, &plan, &song.now).unwrap();
    assert_eq!(
        fs::read(away.join("Audio Files/Vox.wav")).unwrap(),
        fs::read(song.file("Vox.wav")).unwrap()
    );
    let again = open(&far, &Choices::default()).unwrap().session;
    let clips = again.tracks.iter().flat_map(|t| &t.clips);
    assert!(clips.clone().any(|c| c.media.ends_with("Vox.wav")));
}

/// Losses that name a recording although it is there.
fn wrongly_named<'a>(missing: &'a [String], there: &[String]) -> Vec<&'a String> {
    let named = |l: &&String| there.iter().any(|name| l.starts_with(&format!("{name}: ")));
    missing.iter().filter(named).collect()
}
fn listed(raw: &[u8]) -> Vec<String> {
    let doc = Document::decode(raw).unwrap();
    doc.media.into_iter().map(|m| m.name).collect()
}

#[test]
fn an_earlier_take_that_is_gone_is_named() {
    let mut song = Song::new(&blocks(0));
    take(&song.file("A.wav"), MONO, 48_000, 900);
    take(&song.file("B.wav"), MONO, 48_000, 900);
    song.track("Mono")
        .clips
        .push(clip("A.wav", 900_000, 0, 900));
    let out = song.original.rewrite(&song.now).unwrap();
    assert!(out.missing.is_empty());
    song.original.replace(out).unwrap();
    song.track("Mono").clips.pop();
    let mut loud = clip("B.wav", 900_000, 0, 900);
    loud.gain = 2.;
    song.track("Mono").clips.push(loud);
    // With the take still there, the earlier save stands.
    let (saved, lost) = song.save();
    assert_eq!(lost, ["Mono: clips"]);
    assert_eq!(listed(&saved), ["Mono.wav", "Wide.wav", "A.wav"]);
    fs::rename(song.file("A.wav"), song.dir.path().join("A.wav")).unwrap();
    let (saved, lost) = song.save();
    assert_eq!(
        lost,
        [
            "Mono: clips, and what was saved of it before goes back to how it was opened",
            "A.wav: new recording, not in the folder with the recordings of the session",
        ]
    );
    assert_eq!(listed(&saved), ["Mono.wav", "Wide.wav"]);
}

#[test]
fn oversized_models_and_sessions_take_no_recording() {
    let wide = || record(2, [2, 16], 48_000, "Another", 1, 0);
    let mono = |zeros| padded(1, [1, 16], 96_000, "Pro Tools", 1, 0, zeros);
    for (zeros, fits) in [(8_000, true), (20_000, false)] {
        let mut song = Song::new(&listing([mono(zeros), wide()]));
        take(&song.file("Vox.wav"), MONO, 48_000, 900);
        song.track("Mono")
            .clips
            .push(clip("Vox.wav", 900_000, 0, 900));
        let (saved, lost) = song.save();
        assert_eq!(listed(&saved).len(), if fits { 3 } else { 2 });
        let why = [String::from("Mono: clips"), format!("Vox.wav: {ALONE}")];
        assert_eq!(lost, if fits { &[][..] } else { &why[..] });
    }
    // All takes share the room that is left.
    let song = Song::new(&blocks(0));
    let new = ["One.wav", "Two.wav"].map(|name| {
        take(&song.file(name), MONO, 48_000, 900);
        let new = writer::New {
            sha256: None,
            start: 0,
        };
        (Path::new("Audio Files").join(name), new)
    });
    let new = new.into_iter().collect();
    let shelf = writer::Shelf {
        home: &song.dir.path().join("Song"),
        local: local_audio(&song.file("")).unwrap(),
        times: Default::default(),
        most: usize::MAX,
        held: Default::default(),
        known: Default::default(),
        limits: Default::default(),
        folded: false,
        bare: Default::default(),
    };
    let doc = Document::decode(&song.raw).unwrap();
    let fresh = || tree::Document::read(&song.raw).unwrap();
    let add = |room| {
        let mut tree = fresh();
        let (added, refused) = writer::add(&mut tree, &doc, &new, &shelf, room);
        (added.len(), refused, tree.write().unwrap().len())
    };
    let (all, refused, size) = add(usize::MAX);
    assert!(all == 2 && refused.is_empty());
    let more = size - song.raw.len();
    let (all, refused, size) = add(more - 1);
    assert_eq!((all, refused.len()), (1, 1));
    assert_eq!(
        refused[0],
        (
            "Audio Files/Two.wav".into(),
            "new recording, the session file would get too large"
        )
    );
    assert_eq!(size - song.raw.len(), more / 2);
    assert_eq!(add(more).0, 2);
    // Another attempt of the same save does not open the files of the session.
    fs::write(song.file("Mono.wav"), "").unwrap();
    assert_eq!(add(usize::MAX).0, 2);
    let shelf = writer::Shelf {
        known: Default::default(),
        ..shelf
    };
    let (added, _) = writer::add(&mut fresh(), &doc, &new, &shelf, usize::MAX);
    assert_eq!(added.len(), 0);
}

#[test]
fn a_record_that_is_not_about_its_file_is_no_model() {
    // The format, the length and the rate of the record, one wrong at a time.
    type Case = ([u8; 2], u64, u32, Kind);
    let cases: [(Case, bool); 4] = [
        (([2, 16], 48_000, 48_000, WIDE), true),
        (([2, 16], 48_000, 48_000, MONO), false),
        (([2, 16], 48_001, 48_000, WIDE), false),
        (([2, 16], 48_000, 44_100, WIDE), false),
    ];
    for (n, ((form, frames, rate, kind), fits)) in cases.into_iter().enumerate() {
        let mono = record(1, [1, 16], 96_000, "Pro Tools", 1, 0);
        let song = Song::new(&listing([
            mono,
            record(2, [2, 16], 48_000, "Another", 1, 0),
        ]));
        let raw = document(
            &listing([
                record(1, [1, 16], 96_000, "Pro Tools", 1, 0),
                record(2, form, frames, "Another", 1, 0),
            ]),
            0xc5,
        );
        take(&song.file("Wide.wav"), kind, rate, 48_000);
        take(&song.file("Room.wav"), WIDE, 48_000, 900);
        let new = writer::New {
            sha256: None,
            start: 0,
        };
        let new = [(Path::new("Audio Files/Room.wav").to_owned(), new)];
        let shelf = writer::Shelf {
            home: &song.dir.path().join("Song"),
            local: local_audio(&song.file("")).unwrap(),
            times: Default::default(),
            most: usize::MAX,
            held: Default::default(),
            known: Default::default(),
            limits: Default::default(),
            folded: false,
            bare: Default::default(),
        };
        let doc = Document::decode(&raw).unwrap();
        let mut tree = tree::Document::read(&raw).unwrap();
        let (added, refused) = writer::add(&mut tree, &doc, &new.into(), &shelf, usize::MAX);
        assert_eq!(
            (added.len(), refused.is_empty()),
            (fits.into(), fits),
            "{n}"
        );
    }
}

#[test]
fn a_take_refused_for_a_name_is_not_named_once_it_fits() {
    let mut song = Song::new(&blocks(0));
    take(&song.file("Vox.wav"), MONO, 48_000, 900);
    if song.file("vox.wav").exists() {
        // The disk does not tell the names apart.
        return;
    }
    take(&song.file("vox.wav"), WIDE, 48_000, 900);
    let mut loud = clip("Vox.wav", 900_000, 0, 900);
    loud.gain = 2.;
    song.track("Mono").clips.push(loud);
    song.track("Wide")
        .clips
        .push(clip("vox.wav", 900_000, 0, 900));
    let (saved, lost) = song.save();
    assert_eq!(lost, ["Mono: clips"]);
    assert_eq!(listed(&saved), ["Mono.wav", "Wide.wav", "vox.wav"]);
}

#[test]
fn a_take_keeps_its_time_when_its_clip_moves() {
    let mut song = Song::new(&blocks(0));
    take(&song.file("Vox.wav"), MONO, 48_000, 900);
    song.track("Mono")
        .clips
        .push(clip("Vox.wav", 100_000, 0, 900));
    for start in [100_000, 200_000, 300_000] {
        song.track("Mono").clips.last_mut().unwrap().start = start;
        let out = song.original.rewrite(&song.now).unwrap();
        assert!(out.missing.is_empty());
        assert_eq!(said(&records(&out.bytes)[2]).time, 100_000);
        song.original.replace(out).unwrap();
    }
    // Another recording under the same name has a time of its own.
    take(&song.file("Vox.wav"), MONO, 48_000, 901);
    let vox = song.track("Mono").clips.last_mut().unwrap();
    vox.sha256 = None;
    let out = song.original.rewrite(&song.now).unwrap();
    assert_eq!(said(&records(&out.bytes)[2]).time, 300_000);
}

#[test]
fn a_save_elsewhere_lists_the_dates_of_the_copies() {
    let mut song = Song::new(&blocks(0));
    let old = UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    let file = |path: &Path| fs::File::options().write(true).open(path).unwrap();
    for name in ["Vox.wav", "Room.wav"] {
        let kind = if name == "Vox.wav" { MONO } else { WIDE };
        take(&song.file(name), kind, 48_000, 900);
        file(&song.file(name)).set_modified(old).unwrap();
    }
    song.track("Mono")
        .clips
        .push(clip("Vox.wav", 900_000, 0, 900));
    song.track("Wide")
        .clips
        .push(clip("Room.wav", 900_000, 0, 900));
    let away = song.dir.path().join("Away");
    fs::create_dir_all(away.join("Audio Files")).unwrap();
    // One of them is there already, with a date of its own.
    let there = away.join("Audio Files/Room.wav");
    fs::copy(song.file("Room.wav"), &there).unwrap();
    let other = old + Duration::from_secs(86_400);
    file(&there).set_modified(other).unwrap();
    let far = away.join("Far.ptx");
    let out = song.original.rewrite(&song.now).unwrap();
    let plan = song.original.plan_copies(&far, &out).unwrap();
    song.original.save_as(&far, out, &plan, &song.now).unwrap();
    let raw = fs::read(&far).unwrap();
    assert_eq!(listed(&raw)[2..], ["Room.wav", "Vox.wav"]);
    for (record, (name, at)) in records(&raw)[2..]
        .iter()
        .zip([("Room.wav", other), ("Vox.wav", old)])
    {
        let copy = away.join("Audio Files").join(name);
        assert_eq!(fs::metadata(&copy).unwrap().modified().unwrap(), at);
        assert_eq!(said(record).dates, [stored_date(&copy); 2]);
    }
    assert!(records(&raw)[..2] == records(&song.raw)[..]);
}

#[test]
fn trimmed_clips_share_the_room_as_well() {
    let mut song = Song::new(&blocks(0));
    take(&song.file("Vox.wav"), MONO, 48_000, 9_000);
    let cuts = 50;
    for n in 0..cuts {
        let vox = clip("Vox.wav", 900_000 + n * 1_000, n * 10, 100 + n);
        song.track("Mono").clips.push(vox);
    }
    let folder = song.file("");
    let project = song.original.project();
    let save = |most| {
        let earlier = Earlier {
            most,
            ..Before::Nothing.into()
        };
        super::super::save(&song.raw, &folder, false, project, &song.now, earlier).unwrap()
    };
    let all = save(1 << 20);
    assert!(all.missing.is_empty());
    let rows = |raw: &[u8]| Document::decode(raw).unwrap().clips.len();
    assert_eq!(rows(&all.bytes), 4 + 1 + cuts as usize);
    // Room for the take and a few of its cuts, but not for all. The track stays
    // as it was then, and the take has no place in the list.
    let none = save(song.raw.len() + 5_000);
    assert_eq!(none.missing, ["Mono: clips"]);
    assert!(none.bytes == song.raw);
}
/// A clip that brings far more than it needs.
fn heavy(mut row: Vec<u8>) -> Vec<u8> {
    row.extend([0; 15_000]);
    let size = row.len() as u32 - 7;
    row[3..7].copy_from_slice(&size.to_le_bytes());
    row
}
/// Every new row is paid for before it is made.
#[test]
fn padded_clips_run_out_of_room_before_they_are_made() {
    let mut raw = blocks(0);
    let heavy = heavy(part("b", 40_000, 10_000, 0, 0));
    raw[1] = list(
        0x262a,
        &[
            part("a", 1000, 24_000, 0, 0),
            heavy,
            part("w.L", 0, 48_000, 1, 0),
            part("w.R", 0, 48_000, 1, 1),
        ],
    );
    let mut song = Song::new(&raw);
    let old = song.track("Mono").clips.last().unwrap().clone();
    assert_eq!((old.offset, old.frames), (40_000, 10_000));
    for n in 1..=100 {
        let mut cut = old.clone();
        cut.start += n * 20_000;
        cut.frames -= n;
        song.track("Mono").clips.push(cut);
    }
    let folder = song.file("");
    let project = song.original.project();
    let save = |most| {
        let earlier = Earlier {
            most,
            ..Before::Nothing.into()
        };
        super::super::save(&song.raw, &folder, false, project, &song.now, earlier).unwrap()
    };
    assert!(save(4 << 20).missing.is_empty());
    let none = save(1 << 20);
    assert_eq!(none.missing, ["Mono: clips"]);
    assert!(none.bytes == song.raw);
}

#[test]
fn a_take_that_the_earlier_save_brings_back_is_not_named() {
    let mut song = Song::new(&blocks(0));
    take(&song.file("vox.wav"), MONO, 48_000, 900);
    if song.file("Vox.wav").exists() {
        // The disk does not tell the names apart.
        return;
    }
    song.track("Mono")
        .clips
        .push(clip("vox.wav", 900_000, 0, 900));
    let out = song.original.rewrite(&song.now).unwrap();
    assert!(out.missing.is_empty());
    song.original.replace(out).unwrap();
    take(&song.file("Vox.wav"), (1, 32, Float), 48_000, 900);
    song.track("Mono")
        .clips
        .push(clip("Vox.wav", 950_000, 0, 900));
    let (saved, lost) = song.save();
    assert_eq!(lost, ["Mono: clips".into(), format!("Vox.wav: {ALONE}")]);
    assert_eq!(listed(&saved), ["Mono.wav", "Wide.wav", "vox.wav"]);
}

#[test]
fn absolute_paths_lead_to_the_same_recordings() {
    let mut song = Song::new(&blocks(0));
    take(&song.file("vox.wav"), MONO, 48_000, 900);
    let far = |song: &Song, name: &str, start| {
        let mut clip = clip(name, start, 0, 900);
        clip.media = song.file(name);
        clip
    };
    let vox = far(&song, "vox.wav", 900_000);
    song.track("Mono").clips.push(vox);
    let out = song.original.rewrite(&song.now).unwrap();
    assert_eq!(out.missing, Vec::<String>::new());
    assert_eq!(listed(&out.bytes), ["Mono.wav", "Wide.wav", "vox.wav"]);
    song.original.replace(out).unwrap();
    if song.file("Vox.wav").exists() {
        return;
    }
    take(&song.file("Vox.wav"), (1, 32, Float), 48_000, 900);
    let odd = far(&song, "Vox.wav", 950_000);
    song.track("Mono").clips.push(odd);
    let (saved, lost) = song.save();
    assert_eq!(lost, ["Mono: clips".into(), format!("Vox.wav: {ALONE}")]);
    assert_eq!(listed(&saved), ["Mono.wav", "Wide.wav", "vox.wav"]);
}

#[test]
fn fades_are_paid_for_before_they_are_made() {
    let raw = document(&blocks(0), 0xc5);
    let doc = Document::decode(&raw).unwrap();
    let held = Default::default();
    let mut book = Book::new(&doc, &held, vec![], 3, 1_000);
    let made = (0..10).map_while(|_| book.fade(document::FadeKind::In, 0, 10));
    assert_eq!(made.collect::<Vec<_>>(), [3, 4, 5]);
}

#[test]
fn a_take_that_has_no_room_leaves_it_to_the_others() {
    let mut song = Song::new(&blocks(0));
    take(&song.file("A.wav"), MONO, 48_000, 900);
    take(&song.file("B.wav"), WIDE, 48_000, 900);
    song.track("Mono")
        .clips
        .push(clip("A.wav", 900_000, 0, 900));
    song.track("Wide")
        .clips
        .push(clip("B.wav", 900_000, 0, 900));
    let folder = song.file("");
    let project = song.original.project();
    let mut last = 0;
    // More room never saves less.
    for more in (0..6_000).step_by(50) {
        let earlier = Earlier {
            most: song.raw.len() + more,
            ..Before::Nothing.into()
        };
        let out = super::super::save(&song.raw, &folder, false, project, &song.now, earlier);
        let out = out.unwrap();
        let there = listed(&out.bytes);
        let takes = there.len() - 2;
        let gone = |name: &str| usize::from(!there.iter().any(|t| t == name));
        assert!(takes >= last, "{more}: {takes}");
        let named = ["Mono: clips", "Wide · L: clips", "Wide · R: clips"];
        let tracks = out.missing.iter().filter(|l| named.contains(&l.as_str()));
        assert_eq!(
            tracks.count(),
            gone("A.wav") + 2 * gone("B.wav"),
            "{more}: {:?}",
            out.missing
        );
        last = takes;
    }
    assert_eq!(last, 2);
}

#[test]
fn a_track_that_cannot_be_written_costs_the_others_nothing() {
    let mono = padded(1, [1, 16], 96_000, "Pro Tools", 1, 0, 8_000);
    let wide = record(2, [2, 16], 48_000, "Another", 1, 0);
    let mut song = Song::new(&listing([mono, wide]));
    take(&song.file("A.wav"), MONO, 48_000, 900);
    take(&song.file("B.wav"), WIDE, 48_000, 900);
    let mut faded = clip("A.wav", 900_000, 0, 900);
    faded.fades = Some(brotools_engine::Fades {
        in_shape: Default::default(),
        out_shape: Default::default(),
        first: 0,
        end: 900,
        fade_in: 10,
        fade_out: 10,
    });
    let mut loud = clip("A.wav", 910_000, 0, 900);
    loud.gain = 2.;
    song.track("Mono").clips.extend([faded, loud]);
    song.track("Wide")
        .clips
        .push(clip("B.wav", 900_000, 0, 900));
    let folder = song.file("");
    let project = song.original.project();
    let mut fits = false;
    // Once there is room for the take that can be written, it stays.
    for more in (0..12_000).step_by(50) {
        let earlier = Earlier {
            most: song.raw.len() + more,
            ..Before::Nothing.into()
        };
        let out = super::super::save(&song.raw, &folder, false, project, &song.now, earlier);
        let out = out.unwrap();
        let there = listed(&out.bytes);
        assert!(!there.contains(&"A.wav".into()));
        let wrong = wrongly_named(&out.missing, &there);
        assert!(wrong.is_empty(), "{more}: {wrong:?}");
        let now = there.contains(&"B.wav".into());
        assert!(now || !fits, "{more}");
        fits = now;
    }
    assert!(fits);
}

#[test]
fn a_track_with_two_takes_does_not_push_out_another() {
    let mono = padded(1, [1, 16], 96_000, "Pro Tools", 1, 0, 8_000);
    let wide = padded(2, [2, 16], 48_000, "Another", 1, 0, 8_000);
    let mut song = Song::new(&listing([mono, wide]));
    for name in ["A.wav", "BB.wav"] {
        take(&song.file(name), MONO, 48_000, 2_000);
    }
    take(&song.file("Z.wav"), WIDE, 48_000, 2_000);
    for n in 0..100 {
        let cut = clip("BB.wav", 900_000 + n * 3_000, n, 1_000 + n);
        song.track("Mono").clips.push(cut);
    }
    song.track("Mono")
        .clips
        .push(clip("A.wav", 2_000_000, 0, 2_000));
    song.track("Wide")
        .clips
        .push(clip("Z.wav", 900_000, 0, 2_000));
    let folder = song.file("");
    let project = song.original.project();
    let mut last = 0;
    for more in (0..100_000).step_by(691) {
        let earlier = Earlier {
            most: song.raw.len() + more,
            ..Before::Nothing.into()
        };
        let out = super::super::save(&song.raw, &folder, false, project, &song.now, earlier);
        let out = out.unwrap();
        let there = listed(&out.bytes)[2..].to_vec();
        // Whole tracks only, and never fewer of them with more room.
        let tracks = match &there.iter().map(String::as_str).collect::<Vec<_>>()[..] {
            [] => 0,
            ["Z.wav"] | ["A.wav", "BB.wav"] => 1,
            ["A.wav", "BB.wav", "Z.wav"] => 2,
            other => panic!("{more}: {other:?}"),
        };
        assert!(tracks >= last, "{more}: {there:?}");
        // What is not there is named, and nothing else.
        let tracks_named = |name: &str| out.missing.iter().any(|l| l.starts_with(name));
        let has = |name: &str| there.iter().any(|t| t == name);
        assert_eq!(tracks_named("Mono: clips"), !has("A.wav"), "{more}");
        assert_eq!(tracks_named("Wide "), !has("Z.wav"), "{more}");
        let wrong = wrongly_named(&out.missing, &there);
        assert!(wrong.is_empty(), "{more}: {wrong:?}");
        last = tracks;
    }
    assert_eq!(last, 2);
}

#[test]
fn a_take_that_fits_is_not_named_for_one_that_does_not() {
    let mono = padded(1, [1, 16], 96_000, "Pro Tools", 1, 0, 8_000);
    let wide = padded(2, [2, 16], 48_000, "Another", 1, 0, 8_000);
    let mut song = Song::new(&listing([mono, wide]));
    take(&song.file("A.wav"), MONO, 48_000, 900);
    take(&song.file("Z.wav"), WIDE, 48_000, 900);
    song.track("Mono")
        .clips
        .push(clip("A.wav", 900_000, 0, 900));
    song.track("Wide")
        .clips
        .push(clip("Z.wav", 900_000, 0, 900));
    let earlier = Earlier {
        most: song.raw.len() + 10_000,
        ..Before::Nothing.into()
    };
    let folder = song.file("");
    let project = song.original.project();
    let out = super::super::save(&song.raw, &folder, false, project, &song.now, earlier);
    let out = out.unwrap();
    assert_eq!(listed(&out.bytes), ["Mono.wav", "Wide.wav", "Z.wav"]);
    assert_eq!(out.missing, ["Mono: clips"]);
}

#[test]
fn a_take_of_the_recorder_brings_its_own_time() {
    let mono = record(1, [1, 32], 96_000, "Pro Tools", 1, 0);
    let wide = record(2, [2, 16], 48_000, "Another", 1, 0);
    let mut song = Song::new(&listing([mono, wide]));
    take(&song.file("Mono.wav"), (1, 32, Float), 48_000, 96_000);
    let path = song.dir.path().join("Song/Song.ptx");
    let opened = open(&path, &Choices::default()).unwrap();
    (song.now, song.original) = (opened.session, opened.original.unwrap());
    let vox = song.file("Vox.wav");
    let mut file = fs::File::options();
    let mut file = file
        .read(true)
        .write(true)
        .create_new(true)
        .open(&vox)
        .unwrap();
    let mut wav = brotools_engine::WavTake::new(&mut file, 1, 48_000).unwrap();
    (0..900).for_each(|n| wav.write_sample(n as f32 / 1_000.).unwrap());
    wav.finalize().unwrap();
    drop(wav);
    brotools_engine::stamp(&file, 123_456).unwrap();
    drop(file);
    // The clip went elsewhere before the first save.
    song.track("Mono")
        .clips
        .push(clip("Vox.wav", 900_000, 0, 900));
    let saved = song.kept();
    let vox = said(&records(&saved)[2]);
    assert_eq!((vox.time, vox.frames, &*vox.maker), (123_456, 900, ""));
}

#[test]
fn an_aiff_is_refused_whatever_it_is_called() {
    use brotools_engine::{Container, Depth, WavTake};
    for name in ["Vox.wav", "Vox.aif"] {
        let mut song = Song::new(&blocks(0));
        let out = fs::File::create_new(song.file(name)).unwrap();
        let mut take = WavTake::within(Container::Aiff, out, 1, 48_000, Depth::Float).unwrap();
        (0..900).for_each(|n| take.write_sample(n as f32 / 1_000.).unwrap());
        take.finalize().unwrap();
        song.track("Mono").clips.push(clip(name, 900_000, 0, 900));
        let out = song.original.rewrite(&song.now).unwrap();
        let told = "new recording, not a WAV file that can be described";
        assert!(
            out.missing.iter().any(|m| m.contains(told)),
            "{:?}",
            out.missing
        );
    }
}

#[test]
fn a_date_that_changes_during_a_save_elsewhere_stops_it() {
    let mut song = Song::new(&blocks(0));
    take(&song.file("Vox.wav"), MONO, 48_000, 900);
    song.track("Mono")
        .clips
        .push(clip("Vox.wav", 900_000, 0, 900));
    let away = song.dir.path().join("Away");
    fs::create_dir(&away).unwrap();
    let far = away.join("Far.ptx");
    let save = |meanwhile: &dyn Fn()| {
        let out = song.original.rewrite(&song.now).unwrap();
        let plan = song.original.plan_copies(&far, &out).unwrap();
        let original = &song.original;
        original.save_as_while(&far, out, &plan, &song.now, meanwhile)
    };
    let touch = || {
        let copy = away.join("Audio Files/Vox.wav");
        let copy = fs::File::options().write(true).open(copy).unwrap();
        let old = UNIX_EPOCH + Duration::from_secs(1_500_000_000);
        copy.set_modified(old).unwrap();
    };
    assert!(save(&touch).is_err());
    assert!(!far.exists());
    save(&|| ()).unwrap();
    let raw = fs::read(&far).unwrap();
    let copy = away.join("Audio Files/Vox.wav");
    assert_eq!(said(&records(&raw)[2]).dates, [stored_date(&copy); 2]);
}

#[test]
fn a_track_that_is_not_written_gives_its_room_back() {
    let mut raw = blocks(0);
    raw[1] = list(
        0x262a,
        &[
            part("a", 1000, 24_000, 0, 0),
            part("b", 40_000, 10_000, 0, 0),
            heavy(part("w.L", 0, 48_000, 1, 0)),
            part("w.R", 0, 48_000, 1, 1),
        ],
    );
    let mut song = Song::new(&raw);
    // Stereo tracks are written first.
    let old = song.track("Wide").clips[0].clone();
    for n in 1..=100 {
        let mut cut = old.clone();
        cut.start += n * 100_000;
        cut.frames -= n;
        song.track("Wide").clips.push(cut);
    }
    song.track("Mono").clips.last_mut().unwrap().frames -= 1_000;
    let folder = song.file("");
    // It runs out with a different rest every time.
    for n in 0..64 {
        let earlier = Earlier {
            most: (1 << 20) + n * 250,
            ..Before::Nothing.into()
        };
        let project = song.original.project();
        let now = &song.now;
        let out = super::super::save(&song.raw, &folder, false, project, now, earlier).unwrap();
        assert!(
            !out.missing.iter().any(|l| l.starts_with("Mono")),
            "{n}: {:?}",
            out.missing
        );
        assert!(out.missing.iter().any(|l| l.ends_with(": clips")), "{n}");
        assert_eq!(Document::decode(&out.bytes).unwrap().clips.len(), 4 + 1);
    }
}

#[test]
fn a_take_with_a_file_for_each_side_is_kept() {
    let mut song = Song::new(&blocks(0));
    for name in ["Vox.L.wav", "Vox.R.wav"] {
        take(&song.file(name), MONO, 48_000, 900);
    }
    let mut both = clip("Vox.L.wav", 900_000, 0, 900);
    both.right = Some(brotools_engine::Side {
        media: clip("Vox.R.wav", 0, 0, 1).media,
        sha256: None,
    });
    song.track("Wide").clips.push(both);
    let saved = song.kept();
    let names = listed(&saved);
    assert!(
        names.ends_with(&["Vox.L.wav".into(), "Vox.R.wav".into()]),
        "{names:?}"
    );
}
/// Each of them makes way for the next one of the same name or file, but not for ever.
#[test]
fn many_takes_that_shut_each_other_out_are_given_up() {
    // One file by a hundred paths, which every disk can have.
    let mut song = Song::new(&blocks(0));
    take(&song.file("Vox.wav"), MONO, 48_000, 90);
    for folder in ["a", "b"] {
        fs::create_dir(song.file(folder)).unwrap();
    }
    for n in 0..100_u8 {
        let steps = (0..7).map(|bit| ["a/../", "b/../"][usize::from(n >> bit & 1)]);
        let path = steps.collect::<String>() + "Vox.wav";
        let start = 900_000 + u64::from(n) * 1_000;
        song.track("Mono").clips.push(clip(&path, start, 0, 90));
    }
    let home = song.dir.path().join("Song");
    let project = home.join("Song.brotools");
    let doc = Document::decode(&song.raw).unwrap();
    let place = super::super::Place::Keep(&project);
    let mut before = super::super::assemble(&doc, &home, false, place).unwrap();
    before.session.bind_media(&project).unwrap();
    let now = song.now.part_sides(&before.session);
    let budget = writer::Budget::new();
    let shelf = writer::Shelf {
        home: &home,
        local: local_audio(&home).unwrap(),
        times: Default::default(),
        most: usize::MAX,
        held: Default::default(),
        known: Default::default(),
        limits: writer::Limits {
            budget: Some(&budget),
            ..Default::default()
        },
        folded: false,
        bare: Default::default(),
    };
    save::rewrite(
        &song.raw,
        &doc,
        &Clock::new(doc.rate, &doc.tempos),
        (&before.homes, &before.lanes),
        &before.session,
        (&now, &Order::of(&now), &Default::default()),
        &shelf,
    )
    .unwrap();
    // All 64 attempts of the 128 that a save has are used up, and the save knows it.
    assert!(shelf.limits.met.get());
    assert_eq!((0..200).filter(|_| shelf.limits.take()).count(), 64);
    'kind: for linked in [true, false] {
        let mut song = Song::new(&blocks(0));
        let mut other = song.track("Wide").clips[0].clone();
        other.start += 9_000_000;
        song.track("Wide").clips.push(other);
        let (first, lost) = song.save();
        assert_eq!(lost, Vec::<String>::new());
        take(&song.file("abcdefg.wav"), MONO, 48_000, 90);
        if !linked && song.file("Abcdefg.wav").exists() {
            // The disk does not tell the names apart.
            continue;
        }
        for n in 0..100_u8 {
            let letters = "abcdefg".chars().enumerate();
            let name = letters.map(|(bit, c)| match n >> bit & 1 {
                0 => c,
                _ => c.to_ascii_uppercase(),
            });
            let mut name = name.collect::<String>() + ".wav";
            if linked {
                name = format!("take{n}.wav");
                if fs::hard_link(song.file("abcdefg.wav"), song.file(&name)).is_err() {
                    // The disk has none, or not so many.
                    continue 'kind;
                }
            } else {
                take(&song.file(&name), MONO, 48_000, 90);
            }
            let start = 900_000 + u64::from(n) * 1_000;
            song.track("Mono").clips.push(clip(&name, start, 0, 90));
        }
        song.track("Mono").clips.last_mut().unwrap().gain = 0.;
        let (saved, lost) = song.save();
        assert!(lost.iter().any(|l| l == "Mono: clips"), "{lost:?}");
        assert!(!lost.iter().any(|l| l.starts_with("Wide")), "{lost:?}");
        assert_eq!(listed(&saved).len(), 2);
        // Clip edits that are in the file stay there.
        let out = song.after(super::super::Before::File(&first)).unwrap();
        assert_eq!(out.missing[0], "Mono: clips");
        let events = |raw: &[u8], list: usize| {
            let doc = Document::decode(raw).unwrap();
            doc.playlists[list].events.len()
        };
        for list in 0..3 {
            assert_eq!(events(&out.bytes, list), events(&first, list));
        }
    }
}
/// The clip of a new recording has a name as well.
#[test]
fn a_cut_gets_no_name_of_a_new_recording() {
    let mut song = Song::new(&blocks(0));
    let index = Document::decode(&song.raw).unwrap().playlists[0].events[0].index;
    let name = Document::decode(&song.raw).unwrap().clips[index]
        .name
        .clone();
    let file = format!("{name}-01.wav");
    take(&song.file(&file), MONO, 48_000, 900);
    let mut cut = song.track("Mono").clips[0].clone();
    (cut.start, cut.fades) = (5_000_000, None);
    cut.frames -= 10;
    song.track("Mono").clips.push(cut);
    song.track("Mono").clips.push(clip(&file, 900_000, 0, 900));
    let doc = Document::decode(&song.kept()).unwrap();
    let new = doc.clips.iter().map(|c| c.name.as_str());
    let new = new.filter(|n| n.starts_with(&format!("{name}-0")));
    let new = new.collect::<std::collections::BTreeSet<_>>();
    assert!(new.contains(format!("{name}-01").as_str()), "{new:?}");
    assert!(new.contains(format!("{name}-02").as_str()), "{new:?}");
}

/// A saved take that is not in the session any more can have another file by now. Then
/// its track cannot go back to the last save, which is said, and all else is saved.
#[test]
fn a_save_that_cannot_go_back_to_the_last_one_says_so() {
    let mut song = Song::new(&blocks(0));
    take(&song.file("Vox.wav"), MONO, 48_000, 9_000);
    song.track("Mono")
        .clips
        .push(clip("Vox.wav", 900_000, 0, 9_000));
    let (_, lost) = song.save();
    assert_eq!(lost, Vec::<String>::new());
    song.replace();
    fs::remove_file(song.file("Vox.wav")).unwrap();
    take(&song.file("Vox.wav"), MONO, 48_000, 4_000);
    song.track("Mono").clips.pop();
    song.track("Mono")
        .clips
        .push(clip("Gone.wav", 900_000, 0, 9_000));
    song.track("Wide").clips[0].start += 500;
    let start = song.track("Wide").clips[0].start;
    let (saved, lost) = song.save();
    assert_eq!(lost.len(), 3, "{lost:?}");
    assert!(lost[0].starts_with("Mono: clips, and what was saved of it before goes back"));
    assert!(lost[1].starts_with("Gone.wav: "));
    assert!(lost[2].starts_with("What was saved before cannot be written again: "));
    assert!(lost[2].ends_with("It has recordings that this session lacks: Vox.wav"));
    let moved = song.reopened();
    let wide = moved.tracks.iter().find(|t| t.name.starts_with("Wide"));
    assert_eq!(wide.unwrap().clips[0].start, start);
    assert_eq!(listed(&saved).len(), 2);
}
