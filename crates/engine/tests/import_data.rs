//! Import Session Data, with generated sessions only.
use brotools_engine::{
    AutomationMode, Clip, Destination, GainPoint, Group, HardwareOutput, History, Imported,
    Location, MainPlaylist, MediaPool, MutePoint, Pan, Result, Send, Session, SessionData, Song,
    Take, TimeMap, Track, TrackData, Vca, Watch, midi, plugins::Insert, timecode::Timecode,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
};

const RATE: u32 = 48_000;

fn wav(path: &Path, rate: u32, seed: f32) -> Result<()> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: rate,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut wav = hound::WavWriter::create(path, spec)?;
    for n in 0..4_000 {
        wav.write_sample(seed * (n % 100) as f32 / 100.)?;
    }
    Ok(wav.finalize()?)
}
fn clip(media: &str, start: u64, offset: u64, frames: u64) -> Clip {
    Clip {
        muted: false,
        sha256: None,
        media: media.into(),
        right: None,
        start,
        offset,
        frames,
        gain: 1.,
        fades: None,
        props: Default::default(),
    }
}
fn track(name: &str, clips: Vec<Clip>) -> Track {
    let mut track = Track::auxiliary(name.into());
    track.routing.auxiliary = false;
    track.clips = clips;
    track.pan = Some(Pan {
        left: 0.,
        right: None,
        center: -3.,
    });
    track
}
fn send(bus: &str, gain: f32) -> Send {
    Send {
        bus: bus.into(),
        gain,
        ..Default::default()
    }
}
fn session(tracks: Vec<Track>) -> Session {
    Session {
        version: 1,
        locations: vec![],
        minimum_frames: None,
        sample_rate: RATE,
        tracks,
        grouping: Default::default(),
        timecode: Default::default(),
        pan_depth: Default::default(),
        bit_depth: Default::default(),
        song: None,
        split_stereo: false,
        bar_offset: 0,
        container: Default::default(),
        outputs: vec![],
        loose: vec![],
        video: None,
    }
}
fn event(tick: u64, status: u8, data: &[u8]) -> midi::Event {
    midi::Event {
        tick,
        status,
        meta: None,
        data: data.to_vec(),
        was: None,
    }
}
fn sign(tick: u64, kind: u8, data: &[u8]) -> midi::Event {
    midi::Event {
        meta: Some(kind),
        ..event(tick, 0xff, data)
    }
}
/// A track with one note.
fn keys(name: &str, ppq: u16, on: u64, off: u64) -> Track {
    let mut track = track(name, vec![]);
    let mut sheet = midi::MidiTrack::empty(ppq, name);
    let events = Arc::make_mut(&mut sheet.events);
    events.insert(1, event(on, 0x90, &[60, 100]));
    events.insert(2, event(off, 0x80, &[60, 0]));
    events[3].tick = off;
    track.midi = Some(sheet);
    track
}
fn song(ppq: u16, start: u64, micros: u32) -> Option<Arc<Song>> {
    Some(Arc::new(Song {
        start,
        ppq,
        events: vec![
            sign(0, 0x51, &micros.to_be_bytes()[1..]),
            sign(0, 0x58, &[3, 2, 24, 8]),
        ],
        spread: vec![],
        was: vec![],
    }))
}
fn line(points: &[(u64, f32)]) -> Arc<[GainPoint]> {
    let point = |&(frame, gain)| GainPoint {
        frame,
        gain,
        step: false,
    };
    points.iter().map(point).collect()
}
fn all() -> BTreeSet<TrackData> {
    TrackData::ALL.into()
}
fn every(source: &Session) -> SessionData {
    SessionData {
        to: vec![Destination::New; source.session_rows().len()],
        data: all(),
        ..Default::default()
    }
}
fn names(doc: &Session) -> Vec<&str> {
    doc.tracks.iter().map(|t| t.name.as_str()).collect()
}
fn at<'a>(doc: &'a Session, name: &str) -> &'a Track {
    let found = doc.tracks.iter().find(|t| t.name == name);
    found.unwrap_or_else(|| panic!("{name} in {:?}", names(doc)))
}
fn told(done: &Imported, what: &str) -> bool {
    done.notes.iter().any(|n| n.contains(what))
}

/// Two folders with a session in each.
struct Two {
    dir: tempfile::TempDir,
    here: Session,
    there: Session,
}
impl Two {
    fn path(&self, own: bool) -> PathBuf {
        let folder = if own { "Here" } else { "There" };
        self.dir.path().join(folder).join("Song.brotools")
    }
    fn fetched(&self, what: &SessionData, copy: bool) -> Result<brotools_engine::Fetched> {
        let wanted = self.there.session_media(what);
        let (from, to) = (self.path(false), self.path(true));
        let folder = to.parent().unwrap();
        let folder = copy.then_some(folder);
        let kept = History::default().reserved(&to, &self.here);
        self.there
            .fetch_media((&from, &to), &wanted, folder, (&kept, &Watch::default()))
    }
    /// Fetch, take in, and see that all of it can be played.
    fn import(&mut self, what: &SessionData, copy: bool) -> Result<Imported> {
        let made = self.fetched(what, copy)?;
        let mut what = what.clone();
        what.missing = made.missing.keys().cloned().collect();
        let done = self.here.import_session(&made.session, &what)?;
        self.here
            .compile(&self.path(true), &mut MediaPool::default())?;
        Ok(done)
    }
}
fn two(here: Vec<Track>, there: Vec<Track>) -> Result<Two> {
    let dir = tempfile::tempdir()?;
    for (n, folder) in ["Here", "There"].into_iter().enumerate() {
        std::fs::create_dir(dir.path().join(folder))?;
        for (m, file) in ["A.wav", "B.wav"].into_iter().enumerate() {
            let seed = 0.1 + (n * 2 + m) as f32 / 10.;
            wav(&dir.path().join(folder).join(file), RATE, seed)?;
        }
    }
    let mut two = Two {
        dir,
        here: session(here),
        there: session(there),
    };
    for own in [true, false] {
        let path = two.path(own);
        let doc = if own { &mut two.here } else { &mut two.there };
        doc.bind_media(&path)?;
        doc.save_new(&path)?;
    }
    Ok(two)
}

#[test]
fn a_new_track_keeps_everything_but_a_name_that_is_taken() -> Result<()> {
    let mut lead = track("Lead", vec![clip("A.wav", 500, 10, 1_000)]);
    lead.clips[0].gain = 0.5;
    lead.gain = 0.7;
    lead.gain_points = line(&[(0, 1.), (900, 0.5)]);
    lead.pan.as_mut().unwrap().left = 0.4;
    lead.mute_points = [MutePoint {
        frame: 700,
        mute: true,
    }]
    .into();
    lead.props.comments = "second take".into();
    lead.props.color = Some([1, 2, 3]);
    lead.origin = Some(7);
    lead.routing.sends = vec![send("Verb", 0.3)];
    lead.routing.output = Some("Verb".into());
    lead.inserts = vec![Insert::new("comp"), Insert::new("comp")];
    lead.inserts[1].key = Some("Bass".into());
    let there = vec![
        lead,
        track("Bass", vec![clip("B.wav", 0, 0, 100)]),
        Track::auxiliary("Verb".into()),
    ];
    let here = vec![
        track("Lead", vec![clip("A.wav", 0, 0, 50)]),
        Track::auxiliary("Verb".into()),
    ];
    let mut two = two(here, there)?;
    let source = std::fs::read(two.path(false))?;
    let before = two.here.clone();
    let done = two.import(&every(&two.there), false)?;
    assert!(done.notes.is_empty(), "{:?}", done.notes);
    assert_eq!(
        names(&two.here),
        ["Lead", "Verb", "Lead 2", "Bass", "Verb 2"]
    );
    assert_eq!(done.tracks, [2, 3, 4].into());
    assert_eq!(two.here.tracks[..2], before.tracks[..]);
    // It plays its own bus, not the one with the same name.
    let (new, old) = (&two.here.tracks[2], &two.there.tracks[0]);
    assert_eq!(new.routing.sends[0].bus, "Verb 2");
    assert_eq!(new.routing.output.as_deref(), Some("Verb 2"));
    assert_eq!(new.inserts[1].key.as_deref(), Some("Bass"));
    assert_eq!(new.origin, None);
    let mut same = new.clone();
    same.name.clone_from(&old.name);
    same.origin = old.origin;
    same.routing = old.routing.clone();
    same.clips[0].media.clone_from(&old.clips[0].media);
    assert_eq!(same, *old);
    // It leads to the other folder, and nothing there was written to.
    let media = two.here.tracks[2].clips[0].media.clone();
    assert!(media.is_absolute() && media.ends_with("There/A.wav"));
    assert_eq!(std::fs::read(two.path(false))?, source);
    let again: Session = serde_json::from_str(&serde_json::to_string(&two.here)?)?;
    assert_eq!(again, two.here);
    Ok(())
}

#[test]
fn copies_stay_beside_files_of_the_same_name_and_are_made_once() -> Result<()> {
    let there = vec![track(
        "Lead",
        vec![clip("A.wav", 0, 0, 50), clip("A.wav", 90, 0, 50)],
    )];
    let mut two = two(vec![track("Own", vec![clip("A.wav", 0, 0, 9)])], there)?;
    let own = two.path(true).with_file_name("A.wav");
    let before = std::fs::read(&own)?;
    for _ in 0..2 {
        two.import(&every(&two.there), true)?;
    }
    assert_eq!(std::fs::read(&own)?, before);
    assert_eq!(at(&two.here, "Lead").clips[0].media, Path::new("A-02.wav"));
    assert_eq!(
        at(&two.here, "Lead 2").clips[1].media,
        Path::new("A-02.wav")
    );
    assert!(!own.with_file_name("A-03.wav").exists());
    let copied = std::fs::read(own.with_file_name("A-02.wav"))?;
    assert_eq!(
        copied,
        std::fs::read(two.path(false).with_file_name("A.wav"))?
    );
    // Reduce a fresh copy to the used audio and available handles.
    let mut spans = two.there.clone();
    spans.tracks[0].clips = vec![clip("A.wav", 0, 7, 25), clip("A.wav", 50, 3970, 25)];
    spans.tracks[0].clips[1].props.events.insert(3971);
    let what = every(&spans);
    let (from, to) = (two.path(false), two.path(true));
    let folder = two.dir.path().join("Trimmed");
    std::fs::create_dir(&folder)?;
    let kept = History::default().reserved(&to, &two.here);
    let watch = Watch::default();
    let fetch = || {
        spans.fetch_media(
            (&from, &to),
            &spans.session_media(&what),
            Some(&folder),
            (&kept, &watch),
        )
    };
    let original = std::fs::read(from.with_file_name("A.wav"))?;
    let made = fetch()?.consolidate_import(&to, &folder, &what, 10, &kept, &watch)?;
    assert_eq!(made.files.len(), 2);
    assert_eq!(std::fs::read_dir(&folder)?.count(), 2);
    let clips = &made.session.tracks[0].clips;
    assert_eq!((clips[0].offset, clips[1].offset), (7, 10));
    assert!(clips[1].props.events.contains(&11));
    for (clip, frames) in clips.iter().zip([42, 40]) {
        let wav = hound::WavReader::open(to.parent().unwrap().join(&clip.media))?;
        assert_eq!(wav.duration(), frames);
    }
    let mut target = two.here.clone();
    target.import_session(&made.session, &what)?;
    target.compile(&to, &mut MediaPool::default())?;
    let fetched = fetch()?;
    watch.cancel();
    assert!(
        fetched
            .consolidate_import(&to, &folder, &what, 10, &kept, &watch)
            .is_err()
    );
    assert_eq!(std::fs::read_dir(&folder)?.count(), 2);
    assert_eq!(std::fs::read(from.with_file_name("A.wav"))?, original);
    // One that is given up leaves nothing behind.
    let mut other = every(&two.there);
    two.there.tracks[0].clips[1].media = "B.wav".into();
    two.there.tracks[0].clips[1].sha256 = None;
    other.data = all();
    let watch = Watch::default();
    watch.cancel();
    let (from, to) = (two.path(false), two.path(true));
    let kept = History::default().reserved(&to, &two.here);
    let wanted = two.there.session_media(&other);
    let folder = to.parent();
    let failed = two
        .there
        .fetch_media((&from, &to), &wanted, folder, (&kept, &watch));
    assert!(failed.is_err());
    assert_eq!(std::fs::read_dir(folder.unwrap())?.count(), 4);
    for live in [false, true] {
        converted_stretch(live)?;
    }
    converted_format()
}

fn converted_format() -> Result<()> {
    use brotools_engine::{
        Container, Depth, Reserved, WavTake, holds_aiff, inspect_wav, stamp, time_reference,
    };
    let pair = two(vec![], vec![])?;
    let (from, to) = (pair.path(false), pair.path(true));
    let file = from.with_file_name("Beat.wav");
    let record = |path: &Path, peak: f32| -> Result<()> {
        let f = std::fs::File::create_new(path)?;
        let mut w = WavTake::new(&f, 1, RATE)?;
        for _ in 0..4000 {
            w.write_sample(peak)?;
        }
        w.finalize()?;
        stamp(&f, 2400)
    };
    record(&file, 0.5)?;
    let bytes = std::fs::read(&file)?;
    let source = Session::stems(&from, std::slice::from_ref(&file))?;
    let what = every(&source);
    let wanted = source.session_media(&what);
    let folder = to.with_file_name("Converted");
    std::fs::create_dir(&folder)?;
    let fetch = |src: &Session, files: &BTreeSet<PathBuf>, format| {
        src.fetch_in_format(
            (&from, &to),
            files,
            Some(&folder),
            (&Reserved::default(), &Watch::default()),
            Some((Some(RATE), Default::default())),
            Some(format),
        )
    };
    for container in Container::ALL {
        for depth in Depth::ALL {
            let batch = fetch(&source, &wanted, (container, depth))?;
            assert_eq!(batch.files.len(), 1);
            let path = &batch.files[0];
            let (spec, frames) = inspect_wav(path)?;
            assert_eq!((spec.sample_rate, frames), (RATE, 4000));
            assert_eq!(u32::from(spec.bits_per_sample), depth.bytes() * 8);
            assert_eq!(holds_aiff(path)?, container == Container::Aiff);
            assert_eq!(time_reference(path)?, Some(2400));
            if (container, depth) == (Container::Wav, Depth::Float) {
                assert_eq!(std::fs::read(path)?, bytes);
            }
        }
    }
    let (scaled, _) = source.at_rate(44_100, &what)?;
    let batch = fetch(&scaled, &wanted, (Container::Aiff, Depth::Int16))?;
    let (spec, frames) = inspect_wav(&batch.files[0])?;
    assert_eq!(
        (spec.sample_rate, spec.bits_per_sample, frames),
        (44_100, 16, 3675)
    );
    assert_eq!(time_reference(&batch.files[0])?, Some(2205));
    let loud = from.with_file_name("Peak.wav");
    record(&loud, 1.25)?;
    let two = Session::stems(&from, &[file.clone(), loud])?;
    let count = || std::fs::read_dir(&folder).unwrap().count();
    let before = count();
    let err = fetch(
        &two,
        &two.session_media(&every(&two)),
        (Container::Wav, Depth::Int24),
    )
    .unwrap_err();
    assert!(err.to_string().contains("exceeds full scale"), "{err}");
    assert_eq!(count(), before);
    assert_eq!(std::fs::read(file)?, bytes);
    Ok(())
}

fn converted_stretch(live: bool) -> Result<()> {
    use brotools_engine::{Elastic, Reserved, Side, WarpEdit};
    let mut pair = two(vec![], vec![track("Beat", vec![clip("A.wav", 0, 0, 4000)])])?;
    let (from, to) = (pair.path(false), pair.path(true));
    let src = &mut pair.there;
    let tracks = [0].into();
    src.set_elastic(&tracks, Some(Elastic::Varispeed))?;
    src.stretch_live(&tracks, live)?;
    let mut pool = MediaPool::default();
    let watch = Watch::default();
    for edit in [
        WarpEdit::Move(1000, 1200),
        WarpEdit::Relocate(1200, 1400),
        WarpEdit::Event(800, true),
    ] {
        src.warp_clips(
            &from,
            &mut pool,
            &[((0, 0), edit)],
            &Reserved::default(),
            &watch,
        )?;
    }
    let what = every(src);
    let initial = src.clone();
    pair.here.sample_rate = 96_000;
    let (scaled, gone) = src.at_rate(pair.here.sample_rate, &what)?;
    assert!(gone.is_empty());
    assert_eq!(src, &initial);
    let wanted = scaled.session_media(&what);
    assert!(wanted.contains(Path::new("A.wav")));
    assert_eq!(wanted.len(), if live { 1 } else { 2 });
    let made = scaled.fetch_converted(
        (&from, &to),
        &wanted,
        to.parent(),
        (&Reserved::default(), &watch),
        Some((Some(RATE), Default::default())),
    )?;
    assert!(made.missing.is_empty());
    pair.here.import_session(&made.session, &what)?;
    let saved = to.with_file_name("Imported.brotools");
    pair.here.save_new(&saved)?;
    let mut reopened = Session::load(&saved)?;
    reopened.compile(&saved, &mut MediaPool::default())?;
    let t = &reopened.tracks[0];
    assert_eq!(t.props.real_time, live);
    let clip = &t.clips[0];
    assert_eq!(clip.frames, 8000);
    assert!(clip.props.events.contains(&1600));
    let w = clip.props.warp.as_ref().unwrap();
    assert!(w.marks.iter().any(|m| (m.source, m.at) == (2000, 2400)));
    assert!(w.handles().iter().any(|m| m.at == 2800));
    assert_eq!(w.live.as_ref().map(|l| l.frames), live.then_some(8000));
    let original = saved.parent().unwrap().join(&w.media);
    assert_ne!(w.media, Path::new("A.wav"));
    assert_eq!(
        brotools_engine::inspect_wav(&original)?.0.sample_rate,
        96_000
    );
    reopened.warp_clips(
        &saved,
        &mut MediaPool::default(),
        &[((0, 0), WarpEdit::Clear)],
        &Reserved::default(),
        &watch,
    )?;
    assert!(reopened.tracks[0].clips[0].props.warp.is_none());
    if live {
        let w = src.tracks[0].clips[0].props.warp.as_mut().unwrap();
        w.cuts = ["A.wav", "B.wav"]
            .map(|m| Side {
                media: m.into(),
                sha256: None,
            })
            .to_vec();
        let overlay = SessionData {
            main: MainPlaylist::Overlay,
            to: vec![Destination::Track(0)],
            missing: ["B.wav".into()].into(),
            ..what.clone()
        };
        let mut here = session(vec![track("Base", vec![])]);
        let before = here.clone();
        assert!(here.import_session(src, &overlay).is_err());
        assert_eq!(here, before);
    }
    let marks = &mut src.tracks[0].clips[0].props.warp.as_mut().unwrap().marks;
    marks[1].source = marks[0].source + 1;
    marks[1].at = marks[0].at + 1;
    assert!(src.at_rate(11_025, &what).is_err());
    Ok(())
}

#[test]
fn recordings_that_are_gone_or_changed_make_their_track_inactive() -> Result<()> {
    let there = vec![
        track("Gone", vec![clip("A.wav", 0, 0, 50)]),
        track("Changed", vec![clip("B.wav", 0, 0, 50)]),
        track("Empty", vec![]),
    ];
    let mut two = two(vec![], there)?;
    let file = |name| two.path(false).with_file_name(name);
    std::fs::remove_file(file("A.wav"))?;
    wav(&file("B.wav"), RATE, 0.9)?;
    let what = every(&two.there);
    let found = two.fetched(&what, false)?;
    let why = found
        .missing
        .values()
        .map(String::as_str)
        .collect::<Vec<_>>();
    assert_eq!(
        why,
        ["missing", "changed since the source session was saved"]
    );
    let done = two.import(&what, true)?;
    let off = two.here.tracks.iter().map(|t| t.props.inactive);
    assert_eq!(off.collect::<Vec<_>>(), [true, true, false]);
    assert!(told(&done, "Gone: comes in inactive") && told(&done, "A.wav"));
    // The clips still say what they need.
    let kept = &two.here.tracks[0].clips[0];
    assert_eq!(kept.sha256, two.there.tracks[0].clips[0].sha256);
    assert!(kept.media.ends_with("There/A.wav"));
    two.here
        .save_new(&two.path(true).with_file_name("New.brotools"))?;
    // Save As goes on saying where they were.
    let (from, to) = (two.path(true), two.dir.path().join("Moved.brotools"));
    let moved = two.here.rebase(&from, &to)?;
    moved.save_new(&to)?;
    assert_eq!(moved.tracks[0].clips[0].media, Path::new("There/A.wav"));
    two.here.tracks[0].props.inactive = false;
    assert!(two.here.rebase(&from, &to).is_err());
    two.here.tracks[0].props.inactive = true;
    // Another rate is no different, and one of the whole session is refused.
    wav(&two.path(false).with_file_name("B.wav"), 44_100, 0.9)?;
    let found = two.fetched(&what, false)?;
    assert!(found.missing.values().any(|w| w == "has 44100 Hz"));
    let before = two.here.clone();
    let mut other = two.there.clone();
    other.sample_rate = 44_100;
    let refused = two.here.import_session(&other, &what).unwrap_err();
    assert!(refused.to_string().contains("44100 Hz"));
    assert_eq!(two.here, before);
    Ok(())
}

/// Lead and its other take, both of two sides if `wide`.
fn takes(name: &str, wide: bool, group: u32, heard: u32) -> Vec<Track> {
    let mut out = vec![];
    for lane in 0..2 {
        for side in if wide { 1..3 } else { 0..1 } {
            let of = ["", " · L", " · R"][usize::from(side)];
            let take = if lane == 0 { "" } else { " Take 1" };
            let start = u64::from(lane) * 100;
            let mut t = track(
                &format!("{name}{take}{of}"),
                vec![clip("A.wav", start, 0, 50)],
            );
            t.take = Some(Take { group, lane, side });
            t.mute = lane != heard;
            t.props.chosen = lane == heard && heard != 0;
            out.push(t);
        }
    }
    out
}

#[test]
fn pairs_and_takes_stay_together() -> Result<()> {
    for wide in [false, true] {
        for heard in [0, 1] {
            let mut two = two(takes("Vox", wide, 1, 0), takes("Vox", wide, 1, heard))?;
            let count = two.there.tracks.len();
            let mut what = every(&two.there);
            assert_eq!(what.to.len(), 1);
            two.import(&what, false)?;
            assert_eq!(two.here.tracks.len(), 2 * count);
            let new = &two.here.tracks[count..];
            assert!(new.iter().all(|t| t.take.unwrap().group == 2));
            assert_eq!(new[0].name, if wide { "Vox 2 · L" } else { "Vox 2" });
            let chosen = two.here.chosen();
            for (n, t) in new.iter().enumerate() {
                assert_eq!(chosen[count + n], t.take.unwrap().lane == heard);
            }

            // Without the others the heard take is all there is.
            what.data.remove(&TrackData::Alternates);
            two.import(&what, false)?;
            let new = &two.here.tracks[2 * count..];
            assert_eq!(new.len(), if wide { 2 } else { 1 });
            assert_eq!(new[0].clips[0].start, u64::from(heard) * 100);
            assert!(!new[0].mute && new[0].take.is_some() == wide);
            assert_eq!(new[0].name, if wide { "Vox 3 · L" } else { "Vox 3" });

            // And others join those of a track that is here.
            what.data.insert(TrackData::Alternates);
            what.to = vec![Destination::Track(0)];
            two.import(&what, false)?;
            let own = two.here.tracks.iter().enumerate();
            let own = own.filter(|(_, t)| t.take.is_some_and(|t| t.group == 1));
            let own = own.map(|(i, _)| i).collect::<Vec<_>>();
            assert_eq!(own.len(), count + if wide { 2 } else { 1 });
            let chosen = two.here.chosen();
            for i in own {
                let lane = two.here.tracks[i].take.unwrap().lane;
                assert_eq!(chosen[i], lane == 0);
                if lane == 0 {
                    let start = two.here.tracks[i].clips[0].start;
                    assert_eq!(start, u64::from(heard) * 100);
                }
            }
        }
    }
    Ok(())
}

#[test]
fn playlists_that_do_not_show_stay_with_their_track() -> Result<()> {
    for wide in [false, true] {
        let main = |name: &str| {
            let mut all = takes(name, wide, 1, 0);
            all.truncate(if wide { 2 } else { 1 });
            for t in &mut all {
                t.take = t.take.filter(|_| wide);
            }
            all
        };
        let mut two = two(main("Vox"), main("Vox"))?;
        let sides = two.here.tracks.len();
        two.there.new_playlists(&[0].into(), None, false)?;
        for t in &mut two.there.tracks[..sides] {
            t.clips = vec![clip("B.wav", 700, 0, 50)];
        }
        two.there.bind_media(&two.path(false))?;
        let start = two.here.clone();
        let mut what = every(&two.there);
        assert_eq!((what.to.len(), two.there.playlists(0).len()), (1, 2));
        let clips = |doc: &Session, i: usize| {
            let start = |i: usize| doc.tracks[i].clips.first().map(|c| c.start);
            let all = doc.playlists(i).into_iter();
            all.map(|l| (l.aside, start(l.lane))).collect::<Vec<_>>()
        };
        assert_eq!(clips(&two.there, 0), [(true, Some(0)), (false, Some(700))]);
        let done = two.import(&what, false)?;
        let new = *done.tracks.first().unwrap();
        assert_eq!(clips(&two.here, new), clips(&two.there, 0));
        assert_eq!(two.here.rows().count(), 2 * sides);

        // They join those of a track that is here, behind its own.
        two.here = start.clone();
        two.here.new_playlists(&[0].into(), None, false)?;
        what.to = vec![Destination::Track(0)];
        two.import(&what, false)?;
        let wanted = [(true, Some(0)), (false, Some(700)), (true, Some(0))];
        assert_eq!(clips(&two.here, 0), wanted);
        assert_eq!(two.here.rows().count(), sides);
        let again: Session = serde_json::from_str(&serde_json::to_string(&two.here)?)?;
        assert_eq!(again, two.here);

        // Not asked for, or with a playlist that stays behind.
        for (data, main) in [
            (TrackData::Pan, MainPlaylist::Replace),
            (TrackData::Alternates, MainPlaylist::Leave),
        ] {
            two.here = start.clone();
            let mut less = SessionData {
                data: [data, TrackData::Volume].into(),
                main,
                ..what.clone()
            };
            two.import(&less, false)?;
            assert_eq!(two.here.tracks.len(), sides);
            less.to = vec![Destination::New];
            two.import(&less, false)?;
            assert_eq!(two.here.tracks.len(), 2 * sides);
        }
    }
    Ok(())
}

#[test]
fn buses_and_outputs_that_are_not_here_are_named() -> Result<()> {
    let mut lead = track("Lead", vec![]);
    lead.routing.sends = vec![send("Far", 0.1), send("Verb", 0.2), send("Phones", 0.3)];
    let mut led = track("Led", vec![]);
    led.routing.output = Some("Far".into());
    led.inserts = vec![Insert::new("comp")];
    led.inserts[0].key = Some("Away".into());
    let there = vec![
        lead,
        led,
        track("Away", vec![]),
        Track::auxiliary("Far".into()),
        Track::auxiliary("Verb".into()),
    ];
    let mut two = two(vec![], vec![])?;
    let phones = HardwareOutput {
        name: "Phones".into(),
        first: 2,
        stereo: true,
        ..Default::default()
    };
    two.there = session(there);
    two.there.outputs = vec![phones.clone()];
    two.here = session(vec![Track::auxiliary("Verb".into())]);
    two.here.outputs = vec![phones];
    let mut what = every(&two.there);
    what.to[2..].fill(Destination::None);
    let done = two.import(&what, false)?;
    let sends = &at(&two.here, "Lead").routing.sends;
    let sends = sends.iter().map(|s| (s.bus.as_str(), s.gain));
    assert_eq!(sends.collect::<Vec<_>>(), [("Verb", 0.2), ("Phones", 0.3)]);
    let led = at(&two.here, "Led");
    assert!(led.props.inactive && led.routing.output.is_none() && led.inserts[0].key.is_none());
    assert!(told(&done, "Lead: the send to Far"));
    assert!(told(&done, "Led: comes in inactive, as its output Far"));
    assert!(told(&done, "side-chain input from Away"));
    // A track that is here keeps playing where it did.
    two.here.tracks.push(track("Own", vec![]));
    two.here.tracks.last_mut().unwrap().routing.output = Some("Verb".into());
    let row = two.here.session_rows().len() - 1;
    what.to[0] = Destination::None;
    what.to[1] = Destination::Track(row);
    let done = two.import(&what, false)?;
    let own = at(&two.here, "Own");
    assert_eq!(own.routing.output.as_deref(), Some("Verb"));
    assert!(!own.props.inactive && told(&done, "Own: keeps its output"));
    Ok(())
}

#[test]
fn only_what_was_asked_for_reaches_a_track_that_is_here() -> Result<()> {
    let mut from = track("New", vec![clip("B.wav", 100, 0, 200)]);
    from.clips[0].gain = 0.5;
    let effects = Some(Box::new(brotools_engine::ClipEffects {
        bypass: true,
        controls: Default::default(),
    }));
    from.clips[0].props.effects = effects.clone();
    (from.gain, from.mute) = (0.25, true);
    from.gain_points = line(&[(5, 0.5)]);
    from.pan.as_mut().unwrap().left = -1.;
    from.inserts = vec![Insert::new("click")];
    from.routing.sends = vec![send("Verb", 0.25)];
    from.props.comments = "new".into();
    let mut own = track("Own", vec![clip("A.wav", 0, 0, 1_000)]);
    own.gain = 0.75;
    own.origin = Some(3);
    own.props.comments = "own".into();
    own.routing.sends = vec![send("Verb", 0.75), send("Echo", 0.5)];
    let buses = || ["Verb", "Echo"].map(|n| Track::auxiliary(n.into()));
    let here = std::iter::once(own).chain(buses()).collect();
    let there = std::iter::once(from).chain(buses()).collect();
    let mut two = two(here, there)?;
    let start = two.here.clone();
    let mut what = SessionData {
        to: vec![Destination::Track(0), Destination::None, Destination::None],
        main: MainPlaylist::Leave,
        ..Default::default()
    };
    two.import(&what, false)?;
    assert_eq!(two.here, start);
    what.data = [TrackData::Volume, TrackData::SendVolume].into();
    two.import(&what, false)?;
    let now = &two.here.tracks[0];
    assert_eq!((now.gain, now.gain_points.len()), (0.25, 1));
    let gains = |t: &Track| t.routing.sends.iter().map(|s| s.gain).collect::<Vec<_>>();
    assert_eq!(gains(now), [0.25, 0.5]);
    let mut same = now.clone();
    (same.gain, same.gain_points) = (0.75, Default::default());
    same.routing.sends[0].gain = 0.75;
    assert_eq!(same, start.tracks[0]);

    // Over what is there: the middle goes, both ends stay.
    two.here = start.clone();
    what.data = all();
    what.main = MainPlaylist::Overlay;
    two.import(&what, false)?;
    let now = &two.here.tracks[0];
    let mut spans = now.clips.iter().map(|c| (c.start, c.frames, c.gain));
    let mut spans = spans.by_ref().collect::<Vec<_>>();
    spans.sort_by_key(|s| s.0);
    assert_eq!(spans, [(0, 100, 1.), (100, 200, 0.5), (300, 700, 1.)]);
    assert_eq!((now.name.as_str(), now.origin), ("Own", Some(3)));
    assert_eq!((gains(now), now.inserts.len()), (vec![0.25], 1));
    assert!(now.mute && now.props.comments == "new");
    what.main = MainPlaylist::Replace;
    what.data.remove(&TrackData::ClipGain);
    two.import(&what, false)?;
    let clips = &two.here.tracks[0].clips;
    assert_eq!((clips.len(), clips[0].gain), (1, 1.));

    assert_eq!(clips[0].props.effects, effects);
    what.data.remove(&TrackData::ClipEffects);
    two.import(&what, false)?;
    assert!(two.here.tracks[0].clips[0].props.effects.is_none());

    // Only the recordings, for the Clip List.
    two.here = start.clone();
    what.main = MainPlaylist::Leave;
    what.data = [TrackData::Media].into();
    two.import(&what, false)?;
    assert_eq!(two.here.tracks, start.tracks);
    assert_eq!(two.here.loose.len(), 1);
    assert!(two.here.loose[0].props.effects.is_none());
    two.here = start.clone();
    what.data.insert(TrackData::ClipEffects);
    two.import(&what, false)?;
    assert_eq!(two.here.loose[0].props.effects, effects);
    // Automation that is off stays off, with the new values behind it.
    two.here = start.clone();
    two.here.set_automation(0, AutomationMode::Off, 0)?;
    what.data = [TrackData::Volume].into();
    two.import(&what, false)?;
    let now = &two.here.tracks[0];
    assert!(now.is_automation_off() && now.level() == 0.125);
    Ok(())
}

#[test]
fn different_tracks_do_not_take_each_other() -> Result<()> {
    let wide = || {
        let mut t = track("Wide", vec![]);
        t.pan.as_mut().unwrap().right = Some(1.);
        t
    };
    let there = vec![track("Mono", vec![]), wide(), keys("Keys", 480, 0, 480)];
    let here = vec![
        wide(),
        Track::auxiliary("Aux".into()),
        keys("Keys", 480, 0, 9),
    ];
    let mut two = two(here, there)?;
    let start = two.here.clone();
    let mut what = every(&two.there);
    for (row, to) in [(0, 0), (0, 1), (1, 2), (2, 0), (0, 9)] {
        what.to.fill(Destination::None);
        what.to[row] = Destination::Track(to);
        assert!(two.import(&what, false).is_err(), "{row} {to}");
    }
    what.to.fill(Destination::None);
    assert!(two.import(&what, false).is_err());
    what.to[2] = Destination::Track(2);
    what.main = MainPlaylist::Overlay;
    assert!(two.import(&what, false).is_err());
    assert_eq!(two.here, start);
    what.main = MainPlaylist::Replace;
    two.import(&what, false)?;
    let sheet = two.here.tracks[2].midi.as_ref().unwrap();
    let ticks = sheet.events.iter().map(|e| e.tick).collect::<Vec<_>>();
    assert_eq!(ticks, [0, 0, 480, 480]);
    Ok(())
}

#[test]
fn imported_harmony_skips_audio_tracks_and_refuses_unknown_chords() -> Result<()> {
    let mut pair = two(
        vec![track("Audio", vec![]), keys("Keys", 480, 0, 480)],
        vec![keys("Source", 480, 0, 480)],
    )?;
    pair.there
        .set_harmony(0, true, Some(midi::Harmony::Chord("Dm".into())))?;
    let mut what = every(&pair.there);
    what.to.fill(Destination::None);
    what.harmony = true;
    pair.here.import_session(&pair.there, &what)?;
    assert_eq!(pair.here.harmony(true), pair.there.harmony(true));
    let old = pair.here.clone();
    let sheet = pair.there.tracks[0].midi.as_mut().unwrap();
    Arc::make_mut(&mut sheet.events).insert(0, sign(0, 1, b"Bro Tools chord: "));
    assert!(pair.here.import_session(&pair.there, &what).is_err());
    assert_eq!(old, pair.here);
    Ok(())
}
#[test]
fn imported_window_configurations_reconnect_marker_recalls() -> Result<()> {
    let mut pair = two(
        vec![keys("Here", 480, 0, 480)],
        vec![keys("There", 960, 0, 960)],
    )?;
    let window = |name: &str| brotools_engine::Configuration {
        number: 1,
        name: name.into(),
        ..Default::default()
    };
    pair.here.grouping.configurations.push(window("Local"));
    pair.there.grouping.configurations.push(window("Other"));
    let mut marker = Location {
        number: 1,
        name: "Recall".into(),
        start: 120,
        ..Default::default()
    };
    marker.general.windows = Some(1);
    pair.there.locations.push(marker);
    let mut what = every(&pair.there);
    what.to.fill(Destination::None);
    what.windows = true;
    what.markers = true;
    pair.import(&what, false)?;
    assert_eq!(pair.here.grouping.configurations[0], window("Local"));
    let other = &pair.here.grouping.configurations[1];
    assert_eq!((other.name.as_str(), other.number), ("Other", 2));
    assert_eq!(pair.here.locations[0].general.windows, Some(2));
    Ok(())
}
#[test]
fn importing_harmony_scales_ticks_without_replacing_notes() -> Result<()> {
    use midi::Harmony;
    let mut pair = two(
        vec![keys("Here", 480, 0, 480)],
        vec![keys("There", 960, 0, 960)],
    )?;
    pair.here
        .set_harmony(0, true, Some(Harmony::Chord("Old".into())))?;
    let key = Harmony::Key {
        sharps: -2,
        minor: true,
    };
    let chord = Harmony::Chord("F7".into());
    pair.there.set_harmony(960, false, Some(key.clone()))?;
    pair.there.set_harmony(960, true, Some(chord.clone()))?;
    let old = pair.here.clone();
    let mut what = every(&pair.there);
    pair.import(&what, false)?;
    assert_eq!(pair.here.harmony(true), old.harmony(true));
    assert!(pair.here.harmony(false).is_empty());
    pair.here = old.clone();
    what.to.fill(Destination::None);
    what.harmony = true;
    pair.import(&what, false)?;
    assert_eq!(pair.here.harmony(false), [(480, key)].into());
    assert_eq!(pair.here.harmony(true), [(480, chord)].into());
    assert_eq!(pair.here.tracks.len(), 1);
    let notes = |d: &Session| {
        d.tracks[0]
            .midi
            .as_ref()
            .unwrap()
            .events
            .iter()
            .filter(|e| e.status != 255)
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(notes(&old), notes(&pair.here));
    pair.there
        .set_harmony(959, true, Some(Harmony::Chord("G".into())))?;
    pair.here = old.clone();
    assert!(pair.import(&what, false).is_err());
    assert_eq!(pair.here, old);
    Ok(())
}
#[test]
fn bars_go_along_only_if_asked_for() -> Result<()> {
    // One second a beat there, half a second here.
    let there = vec![
        keys("Keys", 960, 960, 1920),
        track("Audio", vec![clip("A.wav", 48_000, 0, 50)]),
    ];
    let mut two = two(vec![keys("Own", 480, 480, 960)], there)?;
    two.there.song = song(960, 0, 1_000_000);
    let start = two.here.clone();
    let notes = |doc: &Session, name: &str| {
        let score = midi::Score::compile(doc).unwrap();
        let i = doc.tracks.iter().position(|t| t.name == name).unwrap();
        score.notes[i]
            .iter()
            .map(|n| (n.start, n.stop))
            .collect::<Vec<_>>()
    };
    let mut what = every(&two.there);
    let done = two.import(&what, false)?;
    assert!(told(&done, "The tempos differ"));
    assert_eq!(notes(&two.here, "Keys"), notes(&two.here, "Own"));
    assert_eq!(at(&two.here, "Keys").midi.as_ref().unwrap().ppq, 480);
    assert_eq!(at(&two.here, "Audio").clips[0].start, 48_000);
    assert_eq!(two.here.song, start.song);

    two.here = start.clone();
    what.tempo = true;
    two.here.set_manual_tempo(Some(600_000))?;
    let fixed = two.here.clone();
    assert!(two.import(&what, false).is_err());
    assert_eq!(two.here, fixed);
    two.here = start.clone();
    let source = two.there.clone();
    two.there.set_manual_tempo(Some(600_000))?;
    assert!(two.import(&what, false).is_err());
    assert_eq!(two.here, start);
    two.there = source;
    let done = two.import(&what, false)?;
    assert!(done.notes.is_empty(), "{:?}", done.notes);
    assert_eq!(notes(&two.here, "Keys"), notes(&two.there, "Keys"));
    assert_eq!(notes(&two.here, "Own"), notes(&two.there, "Keys"));
    assert_eq!(two.here.song.as_ref().unwrap().events.len(), 2);

    let original = two.there.clone();
    two.here = start.clone();
    two.there.set_tempo(1920, Some(500_000))?;
    two.there.connect_tempo(0, true)?;
    two.import(&what, false)?;
    assert_eq!(two.here.grouping.tempo_links, [[0, 960]]);
    assert_eq!(
        midi::Score::compile(&two.here)?.frame_at_tick(480)?,
        midi::Score::compile(&two.there)?.frame_at_tick(960)?
    );
    two.here = start.clone();
    two.there.set_tempo(1919, Some(400_000))?;
    two.there.connect_tempo(1919, false)?;
    assert_eq!(two.there.grouping.tempo_links, [[0, 1919]]);
    let error = two.import(&what, false).expect_err("collapsed endpoint");
    assert!(error.to_string().contains("continuous tempo endpoint"));
    assert_eq!(two.here, start);
    two.there = original;

    // The same a second later, with notes on the ticks that are heard then.
    two.here = start.clone();
    two.here.timecode = Timecode::default();
    two.there.timecode.start = 30;
    two.import(&what, false)?;
    let later = |all: Vec<(u64, u64)>| all.into_iter().map(|(a, b)| (a + 48_000, b + 48_000));
    let moved = later(notes(&two.there, "Keys")).collect::<Vec<_>>();
    assert_eq!(notes(&two.here, "Keys"), moved);
    assert_eq!(at(&two.here, "Audio").clips[0].start, 96_000);
    two.here = start.clone();
    what.tempo = false;
    two.import(&what, false)?;
    assert_eq!(notes(&two.here, "Keys"), [(72_000, 96_000)]);

    // What is frozen here was made for the bars that are here.
    let mut keyed = two.there.clone();
    keyed.tracks[0].midi.as_mut().unwrap().events = {
        let mut events = at(&two.there, "Keys")
            .midi
            .as_ref()
            .unwrap()
            .events
            .to_vec();
        events.insert(0, sign(0, 0x59, &[2, 0]));
        Arc::new(events)
    };
    two.here = start;
    let done = two.here.import_session(
        &keyed,
        &SessionData {
            map: TimeMap::Relative,
            ..what
        },
    )?;
    assert!(told(&done, "Key signatures"));
    Ok(())
}

#[test]
fn timecode_says_where_everything_goes() -> Result<()> {
    let mut lead = track("Lead", vec![clip("A.wav", 3_200, 0, 50)]);
    lead.gain_points = line(&[(1_600, 1.), (4_800, 0.5)]);
    let mut two = two(vec![], vec![lead])?;
    let spot = |number, start, end| Location {
        number,
        name: format!("M{number}"),
        start,
        end,
        comments: String::new(),
        general: Default::default(),
    };
    // A frame has 1600 samples.
    two.there.timecode.start = 100;
    two.there.locations = vec![
        spot(1, 0, None),
        spot(2, 4_000, None),
        spot(9, 3_200, Some(4_800)),
    ];
    two.here.timecode.start = 98;
    two.here.locations = vec![spot(4, 10, None)];
    let start = two.here.clone();
    let mut what = every(&two.there);
    (what.markers, what.memory) = (true, true);
    let places = |doc: &Session| {
        let lead = at(doc, "Lead");
        let points = lead.gain_points.iter().map(|p| (p.frame, p.gain));
        (lead.clips[0].start, points.collect::<Vec<_>>())
    };
    for (map, lag) in [
        (TimeMap::Absolute, 3_200),
        (TimeMap::Relative, 0),
        (TimeMap::Start(99), 1_600),
    ] {
        two.here = start.clone();
        what.map = map;
        two.import(&what, false)?;
        let (clip, points) = places(&two.here);
        assert_eq!(clip, 3_200 + lag);
        assert!(points.contains(&(1_600 + lag, 1.)) && points.contains(&(4_800 + lag, 0.5)));
        let spots = two
            .here
            .locations
            .iter()
            .map(|l| (l.number, l.start, l.end));
        let end = Some(4_800 + lag);
        let wanted = [
            (4, 10, None),
            (5, lag, None),
            (6, 4_000 + lag, None),
            (7, 3_200 + lag, end),
        ];
        assert_eq!(spots.collect::<Vec<_>>(), wanted);
    }
    // Two frames before the start of this session, where the clip just fits.
    two.here = start.clone();
    what.map = TimeMap::Start(96);
    let done = two.import(&what, false)?;
    assert_eq!(at(&two.here, "Lead").clips[0].start, 0);
    let first = at(&two.here, "Lead").level_at(0);
    assert!((first - 0.75).abs() < 1e-3, "{first}");
    assert!(told(&done, "Marker 1 (M1)"));
    two.here = start.clone();
    what.map = TimeMap::Start(95);
    let refused = two.import(&what, false).unwrap_err();
    assert!(refused.to_string().contains("before the start"));
    assert_eq!(two.here, start);
    Ok(())
}

#[test]
fn groups_masters_and_folders_find_each_other() -> Result<()> {
    let mut there = vec![
        track("Folder", vec![]),
        track("Kick", vec![]),
        track("Drums", vec![]),
    ];
    there[0].pan = None;
    there[0].props.folder = Some(brotools_engine::Folder {
        id: 1,
        closed: false,
    });
    there[1].props.within = Some(1);
    there[1].props.groups = [1].into();
    there[2].pan = None;
    there[2].props.vca = Some(Vca { group: Some(1) });
    there[2].gain = 0.5;
    let mut here = there.clone();
    here[0].name = "Mine".into();
    here[1].name = "Snare".into();
    here[2].name = "Own".into();
    let mut two = two(vec![], vec![])?;
    (two.here, two.there) = (session(here), session(there));
    two.here.grouping.groups = vec![Group::new(1, "Own")];
    two.there.grouping.groups = vec![Group::new(1, "Kit")];
    let start = two.here.clone();
    let mut what = every(&two.there);
    let done = two.import(&what, false)?;
    assert!(done.notes.is_empty(), "{:?}", done.notes);
    let doc = &two.here;
    assert_eq!(doc.group(2).unwrap().name, "Kit");
    assert_eq!(doc.group_members(1), start.group_members(1));
    let kick = doc.tracks.iter().position(|t| t.name == "Kick").unwrap();
    assert_eq!(
        doc.tracks[kick].props.within,
        at(doc, "Folder").props.folder.map(|f| f.id)
    );
    assert_eq!(at(doc, "Folder").props.folder.unwrap().id, 2);
    assert_eq!(doc.fader(kick), 0.5);

    // The track alone: it says what it was led by, and goes into the open folder.
    two.here = start;
    what.to = vec![Destination::None, Destination::New, Destination::None];
    what.after = Some(0);
    let done = two.import(&what, false)?;
    assert!(told(&done, "Kick: Drums controls it"));
    assert_eq!(names(&two.here), ["Mine", "Kick", "Snare", "Own"]);
    assert_eq!(two.here.tracks[1].props.within, Some(1));
    assert_eq!(two.here.fader(1), 1.);
    Ok(())
}

#[test]
fn a_frozen_track_comes_in_unfrozen() -> Result<()> {
    let mut frozen = track("Pad", vec![clip("A.wav", 0, 0, 50)]);
    frozen.frozen = Some(Box::new(brotools_engine::Frozen {
        more: vec![],
        made: 1,
        lead: 0,
        shift: 0,
        inserts: 0,
        clips: vec![clip("B.wav", 0, 0, 90)],
    }));
    let mut two = two(vec![track("Pad", vec![]), frozen.clone()], vec![frozen])?;
    let mut what = every(&two.there);
    let missing = BTreeMap::from([(PathBuf::from("B.wav"), ())]);
    assert!(
        !two.there
            .session_media(&what)
            .contains(missing.keys().next().unwrap())
    );
    let done = two.import(&what, false)?;
    assert!(told(&done, "unfrozen") && two.here.tracks[2].frozen.is_none());
    // One that is here has to be unfrozen first.
    what.to = vec![Destination::Track(1)];
    let refused = two.import(&what, false).unwrap_err();
    assert!(refused.to_string().contains("frozen"));
    Ok(())
}
