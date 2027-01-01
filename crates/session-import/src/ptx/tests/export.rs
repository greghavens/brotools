//! A Bro Tools session as a new Pro Tools session.
use super::super::export::{BLANK, SKELETONS, blanks, export};
use super::super::lanes;
use super::add::{grouped_as, sending};
use super::newcomers::one_sided;
use super::order::layout_with;
use super::recordings::{Song, part, record};
use super::*;
use brotools_engine::{FadeShape, Fades, MediaPool, Pan, Track};

/// No track of a user is called like this.
const TRACKS: [&str; 2] = ["Blank \u{2020} mono", "Blank \u{2020} stereo"];
/// The document that an export begins with. The files in the source are these.
fn skeleton(depths: usize) -> Vec<u8> {
    let own = blanks(depths);
    let count = own.len() as u32;
    let mut names = (count + 1).to_le_bytes().to_vec();
    let mut row = |kind: u8, parent: u32, name: &str, end: &[u8; 4]| {
        names.push(kind);
        names.extend(parent.to_le_bytes());
        names.extend(text(name));
        names.extend(end);
    };
    row(1, u32::MAX, "Audio Files", &[0; 4]);
    own.iter().for_each(|b| row(2, 0, &b.0, b"EVAW"));
    let mut media = vec![
        count.to_le_bytes().to_vec(),
        block(0x103a, 1, &names),
        block(0x103a, 1, &[0; 4]),
    ];
    let mut clips = vec![];
    for (n, (name, channels, bits)) in (0..).zip(&own) {
        let kind = [*channels as u8, *bits as u8];
        media.push(record(n + 1, kind, BLANK.into(), "Bro Tools", 0, 0));
        let stem = name.trim_end_matches(".wav");
        match channels {
            1 => clips.push(part(stem, 0, BLANK, n, 0)),
            _ => {
                clips.push(part(&format!("{stem}.L"), 0, BLANK, n, 0));
                clips.push(part(&format!("{stem}.R"), 0, BLANK, n, 1));
            }
        }
    }
    let lists = [TRACKS[0], TRACKS[1], TRACKS[1]].map(|n| playlist(0x1052, 0x1050, n, &[]));
    let mut blocks = vec![
        block(0x1004, 2, &media.concat()),
        list(0x262a, &clips),
        list(0x2630, &[]),
        list(0x1054, &lists),
        list(0x1015, &[track(TRACKS[0], &[0]), track(TRACKS[1], &[1, 2])]),
        tempo(&[(0, 120.)]),
        list(0x2030, &[]),
    ];
    blocks.extend(mixer::names::two(TRACKS));
    blocks.push(grouped_as(&[0, 1]));
    blocks.push(layout_with(&[0, 1]));
    blocks.push(block(0x210c, 1, &[0; 4]));
    one_sided(&sending(&document(&blocks, 0xc5), false))
}

#[test]
fn a_session_becomes_a_new_pro_tools_session() {
    for (n, kept) in (1..).zip(SKELETONS) {
        if let Ok(to) = std::env::var("MAKE_SKELETON") {
            fs::write(
                Path::new(&to).join(format!("skeleton-{n}.dat")),
                skeleton(n),
            )
            .unwrap();
            continue;
        }
        assert!(kept == skeleton(n));
    }
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("Own");
    fs::create_dir_all(home.join("More")).unwrap();
    wav(&home.join("Voice.wav"), 1, 20_000);
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 48_000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut float = hound::WavWriter::create(home.join("More/voice.wav"), spec).unwrap();
    (0..60_000).for_each(|n| float.write_sample(n as f32 / 60_000.).unwrap());
    float.finalize().unwrap();
    let project = home.join("Own.brotools");
    let files = ["Voice.wav", "More/voice.wav"].map(|f| home.join(f));
    let mut now = Session::stems(&project, &files).unwrap();
    now.tracks[1].name = "Wide".into();
    let faded = Fades {
        in_shape: FadeShape::Linear,
        out_shape: FadeShape::Linear,
        first: 1_000,
        end: 9_000,
        fade_in: 300,
        fade_out: 70,
    };
    let clip = &mut now.tracks[0].clips[0];
    (clip.start, clip.offset, clip.frames) = (4_000, 1_000, 8_000);
    clip.fades = Some(faded);
    let mut third = now.tracks[0].clone();
    third.name = "Quiet".into();
    (third.gain, third.mute) = (0.5011872, true);
    third.pan = Some(Pan {
        left: -0.5,
        right: None,
        center: -3.,
    });
    third.routing.output = Some("Verb".into());
    now.tracks.extend([third, Track::auxiliary("Verb".into())]);
    now.bind_media(&project).unwrap();

    let to = dir.path().join("Song v1.2");
    let made = as_built(|| export(&now, (&project, &MediaPool::default()), &to)).unwrap();
    let missing = [
        ("Quiet", "its output to Verb. It plays into the main output"),
        ("Verb", "the whole track, as it is an Aux Input"),
    ];
    let missing = missing.map(|(track, what)| (track.to_owned(), vec![what.to_owned()]));
    assert_eq!(made.missing, missing);
    assert!(!to.exists());
    let path = made.finish().unwrap();
    assert_eq!(path, to.join("Song v1.2.ptx"));
    let raw = fs::read(&path).unwrap();
    check::indexed(&raw).unwrap();
    let there = open(&path, &Choices::default()).unwrap().session;
    let names = there.tracks.iter().map(|t| t.name.as_str());
    assert_eq!(names.collect::<Vec<_>>(), ["Voice", "Wide", "Quiet"]);
    let clips = |n: usize| &there.tracks[n].clips[0];
    assert_eq!(
        (clips(0).start, clips(0).offset, clips(0).frames),
        (4_000, 1_000, 8_000)
    );
    assert_eq!(clips(0).fades, Some(faded));
    assert_eq!(clips(1).frames, 30_000);
    assert_eq!(clips(1).media, Path::new("Audio Files/voice-02.wav"));
    let quiet = &there.tracks[2];
    assert!(quiet.mute && (quiet.gain - 0.5011872).abs() < 1e-4);
    assert!((quiet.pan.unwrap().left + 0.5).abs() < 0.006);
    // Without a pan it was three decibels louder than one in the center.
    assert!((there.tracks[0].gain - 1.4125).abs() < 0.01);
    let empty = Session {
        tracks: vec![],
        ..now.clone()
    };
    let e = as_built(|| {
        export(
            &empty,
            (&project, &MediaPool::default()),
            &dir.path().join("Empty"),
        )
    })
    .unwrap();
    let empty = "No audio track goes along, so the new session has an empty one";
    assert_eq!(e.missing, [("Session".to_owned(), vec![empty.to_owned()])]);
    // Nothing is ever replaced.
    assert!(export(&now, (&project, &MediaPool::default()), &to).is_err());
    now.sample_rate = 44_100;
    now.tracks.iter_mut().for_each(|t| t.clips.clear());
    let slow = export(
        &now,
        (&project, &MediaPool::default()),
        &dir.path().join("Slow"),
    )
    .unwrap();
    let slow = open(&slow.finish().unwrap(), &Choices::default()).unwrap();
    assert_eq!(
        (slow.session.sample_rate, slow.session.tracks.len()),
        (44_100, 3)
    );

    // The other way round, a track comes with its playlists and goes back with them.
    let mut blocks = super::order::several(&[("Mono", 2)]);
    let mut put = |kind: u16, rows: &[Vec<u8>]| {
        let own = blocks.iter_mut().find(|b| b[7..9] == kind.to_le_bytes());
        *own.unwrap() = list(kind, rows);
    };
    let lists = [
        ("Mono", 0, 0),
        ("Wide", 2, 0),
        ("Wide", 3, 0),
        ("Old take", 1, 9_000),
    ];
    let lists = lists.map(|(n, clip, at)| playlist(0x1052, 0x1050, n, &[At(clip, at, PLAIN)]));
    put(0x1054, &lists);
    let rows = [("Mono", &[0][..]), ("Wide", &[1, 2]), ("Old take", &[3])];
    put(0x1015, &rows.map(|(n, channels)| track(n, channels)));
    let raw = document(&blocks, 0xc5);
    let mut song = Song::of(
        raw.clone(),
        &[("Mono.wav", 1, 96_000), ("Wide.wav", 2, 48_000)],
    );
    let main = song
        .now
        .tracks
        .iter()
        .position(|t| t.name == "Mono")
        .unwrap();
    let lists = |s: &Session| {
        let all = s.playlists(main).into_iter();
        all.map(|l| (l.name, l.aside)).collect::<Vec<_>>()
    };
    let is = |name: &str, aside| (name.to_owned(), aside);
    assert_eq!(lists(&song.now), [is("Mono", false), is("Old take", true)]);
    assert_eq!(song.save(), (raw, vec![]));
    // The other one shows now, and the first is moved while it does not.
    let other = song.now.playlists(main)[1].lane;
    song.now.choose_playlist(main, other).unwrap();
    song.now.tracks[other].clips[0].start = 7;
    let (bytes, lost) = song.save();
    // Rows of other playlists keep their names, and that is said.
    assert_eq!(lost, ["Mono: name"]);
    fs::write(song.dir().join("Song/Again.ptx"), bytes).unwrap();
    let again = open(&song.dir().join("Song/Again.ptx"), &Choices::default());
    let again = again.unwrap().session;
    let other = again.playlists(main).iter().find(|l| l.aside).unwrap().lane;
    let starts = [main, other].map(|i| again.tracks[i].clips[0].start);
    assert_eq!(starts, [9_000, 7]);
}

/// Like the guitars of the demo song: crossfades with a curve, and a balance.
#[test]
fn crossfaded_guitars_go_along_in_an_export() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("Own");
    fs::create_dir_all(&home).unwrap();
    wav(&home.join("Guitar.wav"), 1, 60_000);
    let project = home.join("Own.brotools");
    let mut now = Session::stems(&project, &[home.join("Guitar.wav")]).unwrap();
    let mut left = now.tracks.remove(0);
    let whole = left.clips.remove(0);
    left.clips.extend(
        [
            (0, 20_000),
            (18_000, 20_000),
            (40_000, 9_000),
            (45_000, 9_000),
        ]
        .map(|(at, frames)| {
            let mut clip = whole.clone();
            (clip.start, clip.offset, clip.frames) = (at, at, frames);
            clip
        }),
    );
    left.crossfade(Some(19_000), FadeShape::EqualPower).unwrap();
    // A silent clip on a higher layer keeps what is under it silent.
    let mut silent = whole.clone();
    (silent.start, silent.offset, silent.frames) = (5_000, 5_000, 3_000);
    (silent.muted, silent.props.layer) = (true, 1);
    left.clips.push(silent);
    (left.name, left.gain, left.balance) = ("Guitar L".into(), 0.82, -0.72);
    let mut right = left.clone();
    (right.name, right.balance) = ("Guitar R".into(), 0.72);
    now.tracks = vec![left, right];
    now.bind_media(&project).unwrap();

    let to = dir.path().join("Song");
    let made = export(&now, (&project, &MediaPool::default()), &to).unwrap();
    let lost = ["Guitar L", "Guitar R"].map(|t| {
        let overlap = "overlaps without a crossfade, where one clip ends and the next begins (2)";
        let curves = "fades with a curve, which are straight there (2)";
        (
            t.to_owned(),
            [curves, overlap].map(|l| format!("its {l}")).to_vec(),
        )
    });
    assert_eq!(made.missing, lost);
    let there = open(&made.finish().unwrap(), &Choices::default());
    let there = there.unwrap().session;
    assert_eq!(there.tracks.len(), 2);
    for (own, track) in now.tracks.iter().zip(&there.tracks) {
        assert_eq!(own.name, track.name);
        let clips = track.clips.iter().map(|c| {
            let fades = c.fades.map_or((0, 0), |f| (f.fade_in, f.fade_out));
            assert_eq!(c.start, c.offset);
            (c.start, c.frames, c.muted, fades)
        });
        let want = [
            (0, 5_000, false, (0, 0)),
            (5_000, 3_000, true, (0, 0)),
            (8_000, 12_000, false, (0, 2_000)),
            (18_000, 20_000, false, (2_000, 0)),
            (40_000, 7_000, false, (0, 0)),
            (47_000, 7_000, false, (0, 0)),
        ];
        assert_eq!(clips.collect::<Vec<_>>(), want);
        // Each side is as loud as the balance made it.
        let sides = track.pan.unwrap().spread()[0].map(|side| side * track.gain);
        let plain = [1. - own.balance.max(0.), 1. + own.balance.min(0.)];
        for (side, plain) in sides.into_iter().zip(plain) {
            assert!(
                (side / (plain * own.gain) - 1.).abs() < 0.02,
                "{side} {plain}"
            );
        }
    }
}

/// Whether the tempos and markers of a real session come out as they are in it, byte
/// for byte, if they are of the kinds that an export has.
pub fn is_laid_out_as_real(raw: &[u8]) {
    use super::super::{container::Container, fresh, tree};
    let c = Container::parse(raw).unwrap();
    let doc = Document::decode(raw).unwrap();
    let own = doc.tempos.iter().map(|t| (t.at as u64, t.bpm));
    let own = own.collect::<Vec<_>>();
    if own[0].0 == 0 {
        let table = c.read(c.top(0x2028).unwrap().unwrap()).rest();
        assert!(table == fresh::tempo_table(&own).unwrap());
    }
    let strips = doc.mixer.as_ref().unwrap().as_ref().unwrap().strips.len();
    let plain = |n: &tree::Node| n.clone().flat().unwrap().clone();
    let mut tree = tree::Document::read(raw).unwrap();
    let mut same = 0;
    // Others have colors, or are at samples.
    let known = |b: &[u8]| b[2..4] == [1, 9] && b.ends_with(&[0xff; 8]);
    for row in tree.table(0x2030).unwrap().nodes() {
        let real = plain(row);
        if !known(&real) {
            continue;
        }
        let (name, rest) = real[10..].split_at(doc.markers.iter().fold(0, |n, m| {
            let own = m.number == u32::from(u16::from_le_bytes([real[0], real[1]]));
            if own { m.name.len() } else { n }
        }));
        let name = std::str::from_utf8(name).unwrap();
        let at = u64::from_le_bytes(rest[..8].try_into().unwrap());
        let id = real[real.len() - 24..real.len() - 8].try_into().unwrap();
        let number = u16::from_le_bytes([real[0], real[1]]);
        assert!(plain(&fresh::marker(number, name, at, strips, id)) == real);
        same += 1;
    }
    println!(
        "{} tempos and {same} markers are laid out as here",
        own.len()
    );
}

#[test]
fn tempos_markers_and_moves_go_along_in_an_export() {
    use brotools_engine::{GainPoint, Location, MutePoint, PanPoint, Song, midi::Event};
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("Own");
    fs::create_dir_all(&home).unwrap();
    wav(&home.join("Voice.wav"), 1, 400_000);
    let project = home.join("Own.brotools");
    let mut now = Session::stems(&project, &[home.join("Voice.wav")]).unwrap();
    let mut other = now.tracks[0].clone();
    other.name = "Other".into();
    now.tracks.push(other);
    let sign = |tick, meta, data: &[u8]| Event {
        tick,
        status: 0xff,
        meta: Some(meta),
        data: data.into(),
        was: None,
    };
    now.song = Some(std::sync::Arc::new(Song {
        start: 0,
        ppq: 480,
        events: vec![
            sign(0, 0x51, &[0x09, 0x27, 0xc0]),
            sign(3_840, 0x51, &[0x06, 0xf0, 0x3d]),
            sign(3_840, 0x58, &[3, 2, 24, 8]),
        ],
        spread: vec![],
        was: vec![],
    }));
    let place = |number, name: &str, start| Location {
        number,
        name: name.into(),
        start,
        end: None,
        comments: String::new(),
    };
    now.locations = vec![place(7, "Refrain é", 234_567), place(2, "Verse", 1)];
    now.locations.push(Location {
        end: Some(900),
        ..place(3, "Loop", 100)
    });
    now.locations[1].comments = "softly".into();
    let gain = |(frame, gain, step)| GainPoint { frame, gain, step };
    let track = &mut now.tracks[0];
    track.gain = 0.7;
    let moves = [(0, 1., false), (48_000, 0.25, true), (96_000, 1., false)];
    track.gain_points = moves.map(gain).to_vec().into();
    let mute = |(frame, mute)| MutePoint { frame, mute };
    let moves = [(0, false), (50_000, true), (60_000, false)];
    track.mute_points = moves.map(mute).to_vec().into();
    track.pan = Some(Pan {
        left: 0.,
        right: None,
        center: -3.,
    });
    let pan = |(frame, left)| PanPoint {
        frame,
        left,
        right: None,
        step: false,
    };
    track.pan_points = [(0, -1.), (100_000, 0.5)].map(pan).to_vec().into();
    now.bind_media(&project).unwrap();

    let to = dir.path().join("Song");
    let made = export(&now, (&project, &MediaPool::default()), &to).unwrap();
    let missing = [
        "Meters",
        "Comments of marker Verse",
        "Memory location Loop, as it has a selection",
    ];
    let missing = missing.map(str::to_owned).to_vec();
    assert_eq!(made.missing, [("Session".to_owned(), missing)]);
    let path = made.finish().unwrap();
    let raw = fs::read(&path).unwrap();
    check::indexed(&raw).unwrap();
    is_laid_out_as_real(&raw);
    let tempos = Document::decode(&raw).unwrap().tempos;
    let tempos = tempos.iter().map(|t| (t.at, (60e6 / t.bpm).round()));
    let want = [(0, 600_000.), (7_680_000, 454_717.)];
    assert_eq!(tempos.collect::<Vec<_>>(), want);
    let there = open(&path, &Choices::default()).unwrap().session;
    let want = [place(2, "Verse", 1), place(7, "Refrain é", 234_567)];
    assert_eq!(there.locations, want);
    let (own, track) = (&now.tracks[0], &there.tracks[0]);
    assert!(lanes::alike(own, track) && lanes::alike_pans(own, track));
    assert!(!track.gain_points.is_empty() && !track.pan_points.is_empty());
    assert!(there.tracks[1].gain_points.is_empty());
    assert_eq!(lanes::switches(own), lanes::switches(track));
}
