//! A Bro Tools session as a new Pro Tools session.
use super::super::export::{BLANK, BLANKS, export};
use super::add::{grouped_as, sending};
use super::newcomers::one_sided;
use super::order::layout_with;
use super::recordings::{Song, part, record};
use super::*;
use brotools_engine::{FadeShape, Fades, Pan, Track};

/// No track of a user is called like this.
const TRACKS: [&str; 2] = ["Blank \u{2020} mono", "Blank \u{2020} stereo"];
/// The document that an export begins with. The file in the source is this.
fn skeleton() -> Vec<u8> {
    let frames = u64::from(BLANK);
    let mut names = 3u32.to_le_bytes().to_vec();
    let mut row = |kind: u8, parent: u32, name: &str, end: &[u8; 4]| {
        names.push(kind);
        names.extend(parent.to_le_bytes());
        names.extend(text(name));
        names.extend(end);
    };
    row(1, u32::MAX, "Audio Files", &[0; 4]);
    row(2, 0, BLANKS[0].0, b"EVAW");
    row(2, 0, BLANKS[1].0, b"EVAW");
    let media = [
        2u32.to_le_bytes().to_vec(),
        block(0x103a, 1, &names),
        block(0x103a, 1, &[0; 4]),
        record(1, [1, 16], frames, "Bro Tools", 0, 0),
        record(2, [2, 16], frames, "Bro Tools", 0, 0),
    ];
    let clips = [
        part("Blank mono", 0, BLANK, 0, 0),
        part("Blank stereo.L", 0, BLANK, 1, 0),
        part("Blank stereo.R", 0, BLANK, 1, 1),
    ];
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
    let kept = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ptx/skeleton.dat");
    assert!(fs::read(kept).unwrap() == skeleton());
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("Own");
    fs::create_dir_all(home.join("More")).unwrap();
    wav(&home.join("Voice.wav"), 1, 20_000);
    wav(&home.join("More/voice.wav"), 2, 30_000);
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
    let made = export(&now, &project, &to).unwrap();
    let missing = [
        "Verb: aux input",
        "Quiet: output to Verb, so it plays into the main output",
    ];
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
    // Nothing is ever replaced.
    assert!(export(&now, &project, &to).is_err());
    now.sample_rate = 44_100;
    now.tracks.iter_mut().for_each(|t| t.clips.clear());
    let slow = export(&now, &project, &dir.path().join("Slow")).unwrap();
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
