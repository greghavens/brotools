//! The dialog and the import, from generated Bro Tools and PTX sessions.
use super::super::{hear::tests::Room, ptx::tests::document};
use super::*;
use brotools_engine::{Take, Track, inspect_wav, midi::MidiTrack};

fn wav(path: &Path, rate: u32, frames: i16) -> Result<()> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut wav = hound::WavWriter::create(path, spec)?;
    for n in 0..frames {
        wav.write_sample(n)?;
    }
    Ok(wav.finalize()?)
}
/// A native session with Voice and Bass, and what else is done to it.
fn native(folder: &Path, change: impl FnOnce(&mut Session)) -> Result<PathBuf> {
    std::fs::create_dir_all(folder)?;
    let files = ["Voice", "Bass"].map(|n| folder.join(format!("{n}.wav")));
    for (n, file) in (1..).zip(&files) {
        wav(file, 48_000, 1000 * n)?;
    }
    let path = folder.join("Source.brotools");
    let mut doc = Session::stems(&path, &files)?;
    doc.bind_media(&path)?;
    change(&mut doc);
    doc.save_new(&path)?;
    Ok(path)
}
/// A PTX session with one clip on one track.
fn foreign(folder: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(folder.join("Audio Files"))?;
    wav(&folder.join("Audio Files/Tone.wav"), 48_000, 1000)?;
    let path = folder.join("Song.ptx");
    std::fs::write(&path, document())?;
    Ok(path)
}
struct Bench {
    studio: Studio,
    ctx: egui::Context,
    dir: tempfile::TempDir,
}
impl Bench {
    /// A saved session with a track named Voice.
    fn new() -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let own = dir.path().join("Own");
        std::fs::create_dir(&own)?;
        wav(&own.join("Voice.wav"), 48_000, 500)?;
        let path = own.join("Own.brotools");
        Session::stems(&path, &[own.join("Voice.wav")])?.save_new(&path)?;
        let mut studio = Studio::default();
        studio.run(Action::Open(path))?;
        Ok(Self {
            studio,
            ctx: egui::Context::default(),
            dir,
        })
    }
    fn at(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }
    fn doc(&self) -> &Session {
        self.studio.doc.as_ref().unwrap()
    }
    fn window(&mut self) -> &mut Window {
        self.studio.session_data.as_mut().unwrap()
    }
    fn frame(&mut self, key: Option<(Key, Modifiers)>) {
        frame(&mut self.studio, &self.ctx, key);
    }
    fn press(&mut self, key: Key) {
        press(&mut self.studio, &self.ctx, key);
    }
    /// Choose a file and give every track of it a new one.
    fn choose(&mut self, path: PathBuf) -> Result<()> {
        self.studio.read_session_data(path)?;
        self.frame(None);
        self.press(Key::A);
        Ok(())
    }
}
fn frame(studio: &mut Studio, ctx: &egui::Context, key: Option<(Key, Modifiers)>) {
    // Down and up again.
    let events = key.into_iter().flat_map(|(key, modifiers)| {
        [true, false].map(|pressed| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        })
    });
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(1280., 800.))),
        modifiers: key.map(|k| k.1).unwrap_or_default(),
        events: events.collect(),
        ..Default::default()
    };
    let _ = ctx.run(input, |ctx| studio.session_data_window(ctx));
}
/// A key, and then all that the worker does because of it.
fn press(studio: &mut Studio, ctx: &egui::Context, key: Key) {
    frame(studio, ctx, Some((key, Modifiers::NONE)));
    let since = Instant::now();
    while studio.fetching() {
        assert!(since.elapsed() < Duration::from_secs(20));
        thread::sleep(Duration::from_millis(1));
        frame(studio, ctx, None);
    }
    // What it has to say is seen.
    frame(studio, ctx, None);
}
fn names(doc: &Session) -> Vec<&str> {
    doc.tracks.iter().map(|t| t.name.as_str()).collect()
}

#[test]
fn both_kinds_of_session_come_in_as_one_step() -> Result<()> {
    for kind in ["native", "foreign"] {
        let mut b = Bench::new()?;
        let from = b.at("From");
        let (path, wanted) = match kind {
            "native" => (native(&from, |_| {})?, vec!["Voice", "Voice 2", "Bass"]),
            _ => (foreign(&from)?, vec!["Voice", "Tone"]),
        };
        let raw = std::fs::read(&path)?;
        let listed = |at: &Path| -> Result<usize> { Ok(std::fs::read_dir(at)?.count()) };
        let files = listed(&from)?;
        let before = b.doc().clone();
        b.choose(path.clone())?;
        assert!(b.window().what.to.iter().all(|t| *t == Destination::New));
        b.press(Key::Enter);
        if kind == "foreign" {
            // It says what such a file has that is not read, and waits.
            assert_eq!(*b.doc(), before);
            let ready = b.window().ready.as_ref().unwrap();
            assert!(ready.notes.iter().any(|n| n == UNREAD));
            b.press(Key::Enter);
        }
        assert!(b.studio.session_data.is_none(), "{}", b.studio.status);
        assert_eq!(names(b.doc()), wanted);
        assert!(b.studio.status.starts_with("Imported session data"));
        assert!(b.doc().tracks.iter().all(|t| t.origin.is_none()));
        assert_eq!(b.studio.history.done(), 1);
        let after = b.doc().clone();
        b.studio.run(Action::Undo(false))?;
        assert_eq!(*b.doc(), before);
        b.studio.run(Action::Undo(true))?;
        assert_eq!(*b.doc(), after);
        b.studio.run(Action::Save(false))?;
        let own = b.studio.path.clone();
        let mut other = Studio::default();
        other.run(Action::Open(own))?;
        assert_eq!(other.doc.as_ref(), Some(&after));
        // The source is as it was, with nothing beside it.
        assert_eq!(std::fs::read(&path)?, raw);
        assert_eq!(listed(&from)?, files);
    }
    Ok(())
}

#[test]
fn copies_go_where_they_are_told_and_away_with_a_cancelled_import() -> Result<()> {
    let mut b = Bench::new()?;
    let path = native(&b.at("From"), |doc| {
        let mut gone = doc.tracks[1].clone();
        gone.name = "Gone".into();
        gone.clips[0].media = "Gone.wav".into();
        doc.tracks.push(gone);
        for t in &mut doc.tracks {
            t.props.inactive = t.name == "Gone";
        }
    })?;
    let folder = b.at("Own/Audio Files");
    std::fs::create_dir(&folder)?;
    let count = || std::fs::read_dir(&folder).unwrap().count();
    let doc = b.studio.doc.as_mut().unwrap();
    doc.container = brotools_engine::Container::Aiff;
    doc.bit_depth = brotools_engine::Depth::Int24;
    let before = b.doc().clone();
    b.choose(path)?;
    b.window().audio = AudioMedia::Force;
    picker::FOLDER.set(Some(Some(folder.clone())));
    b.press(Key::Enter);
    let ready = b.window().ready.as_ref().ok_or("missing format notice")?;
    assert!(
        ready
            .notes
            .iter()
            .any(|n| n.contains("AIFF, 24-bit") && n.contains("metadata"))
    );
    assert_eq!(count(), 2);
    let made = folder.join("Bass.aif");
    assert!(brotools_engine::holds_aiff(&made)?);
    assert_eq!(inspect_wav(&made)?.0.bits_per_sample, 24);
    assert_eq!(b.doc(), &before);
    b.press(Key::Escape);
    assert_eq!(count(), 0);
    b.window().audio = AudioMedia::Copy;
    // No folder, no import.
    picker::FOLDER.set(Some(None));
    b.press(Key::Enter);
    assert!(b.window().ready.is_none() && count() == 0);
    picker::FOLDER.set(Some(Some(folder.clone())));
    b.press(Key::Enter);
    assert_eq!(count(), 2);
    let notes = &b.window().ready.as_ref().unwrap().notes;
    assert!(
        notes
            .iter()
            .any(|n| n.starts_with("Gone: comes in inactive"))
    );
    b.press(Key::Escape);
    assert!(b.window().ready.is_none() && b.window().error.is_empty());
    assert_eq!((count(), b.doc()), (0, &before));
    picker::FOLDER.set(Some(Some(folder.clone())));
    b.press(Key::Enter);
    b.press(Key::Enter);
    assert_eq!(names(b.doc()), ["Voice", "Voice 2", "Bass", "Gone"]);
    let media = b.doc().tracks[2].clips[0].media.clone();
    assert_eq!(media, Path::new("Audio Files/Bass.wav"));
    // The files stay for Redo.
    b.studio.run(Action::Undo(false))?;
    assert_eq!(count(), 2);
    b.studio.run(Action::Undo(true))?;
    b.studio.run(Action::Save(false))?;
    Ok(())
}

#[test]
fn what_stands_in_the_way_is_told_before_anything_changes() -> Result<()> {
    let mut b = Bench::new()?;
    let before = b.doc().clone();
    let path = native(&b.at("From"), |_| {})?;
    // Another file by now.
    b.choose(path.clone())?;
    let mut text = std::fs::read(&path)?;
    text.push(b'\n');
    std::fs::write(&path, text)?;
    b.press(Key::Enter);
    assert!(b.window().error.contains("has changed since"));
    // It changes while the list of differences is shown.
    let other = foreign(&b.at("Other"))?;
    b.choose(other.clone())?;
    b.press(Key::Enter);
    assert!(b.window().ready.is_some());
    let mut raw = std::fs::read(&other)?;
    raw.push(0);
    std::fs::write(&other, raw)?;
    b.press(Key::Enter);
    assert!(b.window().error.contains("has changed since"));
    // Nothing chosen, and a time that is none.
    b.choose(path)?;
    b.press(Key::C);
    b.press(Key::Enter);
    assert!(b.window().error.contains("choose a destination"));
    b.press(Key::A);
    b.window().what.map = TimeMap::Start(0);
    b.window().start = "soon".into();
    b.press(Key::Enter);
    assert!(b.window().error.contains("no such timecode"));
    b.press(Key::Escape);
    assert!(b.studio.session_data.is_none());
    // Another sample rate is converted, and that is no obstacle.
    let folder = b.at("Slow");
    std::fs::create_dir(&folder)?;
    wav(&folder.join("Slow.wav"), 44_100, 500)?;
    let slow = folder.join("Slow.brotools");
    Session::stems(&slow, &[folder.join("Slow.wav")])?.save_new(&slow)?;
    b.choose(slow)?;
    b.press(Key::Enter);
    assert!(b.studio.session_data.is_none(), "{}", b.studio.status);
    let clip = &b.doc().tracks.last().ok_or("no track")?.clips[0];
    assert_eq!(clip.frames, 544);
    assert_eq!(
        inspect_wav(&b.at("Own").join(&clip.media))?.0.sample_rate,
        48_000
    );
    b.studio.run(Action::Undo(false))?;
    // Recordings that nobody can find.
    let lost = foreign(&b.at("Lost"))?;
    std::fs::rename(b.at("Lost/Audio Files/Tone.wav"), b.at("Tone.wav"))?;
    picker::FOLDER.set(Some(None));
    assert!(b.studio.read_session_data(lost.clone()).is_err());
    picker::FOLDER.set(Some(Some(b.dir.path().to_owned())));
    b.studio.read_session_data(lost)?;
    assert!(b.studio.read_session_data(b.at("Tone.wav")).is_err());
    assert_eq!((b.doc(), b.studio.history.done()), (&before, 0));
    Ok(())
}

#[test]
fn a_ptx_file_takes_an_import_and_names_what_it_cannot_hold() -> Result<()> {
    let mut b = Bench::new()?;
    let own = foreign(&b.at("Mine"))?;
    b.studio = Studio::default();
    b.studio.run(Action::Open(own.clone()))?;
    let path = foreign(&b.at("From"))?;
    b.choose(path)?;
    b.press(Key::Enter);
    b.press(Key::Enter);
    assert_eq!(names(b.doc()), ["Tone", "Tone 2"]);
    // Two tracks from two files, each number the first of its own.
    let origins = b.doc().tracks.iter().map(|t| t.origin.is_some());
    assert_eq!(origins.collect::<Vec<_>>(), [true, false]);
    let raw = std::fs::read(&own)?;
    b.studio.run(Action::Save(false))?;
    assert!(b.studio.unwritten.is_some());
    assert_eq!(std::fs::read(&own)?, raw);
    Ok(())
}

#[test]
fn the_shortcut_opens_the_dialog_and_leaves_input_monitoring_alone() -> Result<()> {
    let mut b = Bench::new()?;
    let path = native(&b.at("From"), |_| {})?;
    b.studio.pick(0);
    let strike = |b: &mut Bench, modifiers| {
        let event = egui::Event::Key {
            key: Key::I,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        let input = egui::RawInput {
            events: vec![event],
            modifiers,
            ..Default::default()
        };
        let _ = b.ctx.run(input, |ctx| b.studio.shortcuts(ctx));
    };
    picker::FOLDER.set(Some(Some(path)));
    strike(&mut b, Modifiers::SHIFT);
    assert!(b.studio.session_data.is_none());
    strike(&mut b, Modifiers::SHIFT | Modifiers::ALT);
    assert!(b.studio.session_data.is_some(), "{}", b.studio.status);
    Ok(())
}

#[test]
fn keys_and_names_find_destinations() -> Result<()> {
    let mut b = Bench::new()?;
    let path = native(&b.at("From"), |doc| {
        doc.tracks[1].name = "VOICE".into();
        let mut keys = Track::auxiliary("Keys".into());
        keys.routing.auxiliary = false;
        keys.midi = Some(MidiTrack::empty(480, "Keys"));
        doc.tracks.push(keys);
        let mut other = doc.tracks[0].clone();
        other.name = "Voice take".into();
        let take = |lane| {
            Some(Take {
                group: 1,
                lane,
                side: 0,
            })
        };
        (other.take, other.mute, doc.tracks[0].take) = (take(1), true, take(0));
        doc.tracks.push(other);
    })?;
    use Destination::{New, None as Not, Track as To};
    b.studio.read_session_data(path)?;
    assert_eq!(b.window().rows.len(), 3);
    b.press(Key::M);
    // Each track is matched once, and the exact name comes first.
    assert_eq!(b.window().what.to, [To(0), Not, Not]);
    b.press(Key::B);
    b.window().filter = "VOI".into();
    b.window().rows[0].name = "Lead".into();
    b.press(Key::E);
    b.press(Key::M);
    assert_eq!(b.window().what.to, [Not; 3]);
    b.press(Key::E);
    b.press(Key::M);
    assert_eq!(b.window().what.to, [Not, To(0), Not]);
    b.window().filter.clear();
    b.press(Key::N);
    assert_eq!(b.window().what.to, [New; 3]);
    b.window().press(1, Modifiers::COMMAND);
    assert_eq!(b.window().what.to, [Not, New, Not]);
    b.press(Key::U);
    b.window().press(2, Modifiers::NONE);
    assert_eq!(b.window().what.to, [Not, New, Not]);
    b.press(Key::A);
    assert_eq!(b.window().what.to, [Not, New, New]);
    b.press(Key::U);
    b.frame(Some((Key::A, Modifiers::COMMAND)));
    assert_eq!(b.window().what.to, [New; 3]);
    b.frame(Some((Key::A, Modifiers::COMMAND)));
    assert_eq!(b.window().what.to, [Not; 3]);

    // What was chosen before stays after Cancel.
    b.window().choosing = Some(b.window().what.data.clone());
    b.window().what.data.clear();
    b.press(Key::Escape);
    assert_eq!(b.window().what.data.len(), TrackData::ALL.len());
    let listed = DATA.iter().filter_map(|d| d.0).collect::<Vec<_>>();
    assert_eq!(listed.len(), TrackData::ALL.len());
    assert!(TrackData::ALL.iter().all(|d| listed.contains(d)));
    b.window().markers_tab = true;
    b.frame(None);
    Ok(())
}

#[test]
fn an_import_ends_playback_and_waits_for_a_take() -> Result<()> {
    let mut room = Room::new()?;
    let dir = tempfile::tempdir()?;
    let ctx = egui::Context::default();
    let path = native(&dir.path().join("From"), |_| {})?;
    room.play()?;
    room.step(4);
    let before = room.studio.doc.clone();
    room.studio.read_session_data(path.clone())?;
    room.step(4);
    assert!(room.studio.playback.is_some() && room.studio.taken());
    press(&mut room.studio, &ctx, Key::A);
    press(&mut room.studio, &ctx, Key::Enter);
    let doc = room.studio.doc.as_ref().unwrap();
    assert_eq!(names(doc)[3..], ["Voice", "Bass"]);
    assert!(room.studio.playback.is_none());
    room.studio.run(Action::Undo(false))?;
    assert_eq!(room.studio.doc, before);

    room.press(1, arm::Press::Record);
    room.studio.record()?;
    room.step(4);
    assert!(room.studio.tape.live.is_some());
    assert!(room.studio.read_session_data(path.clone()).is_err());
    room.studio.ask_session_data();
    assert!(room.studio.status.contains(live::BUSY));
    assert!(room.studio.session_data.is_none());
    // Even one that was about to be done does not touch the take.
    let source = Source::read(path)?;
    let doc = room.studio.doc.clone().unwrap();
    let mut w = Window::new(source, &doc, None);
    w.what.to.fill(Destination::New);
    let made = w.source.session.fetch_media(
        (&w.source.project, &room.studio.path),
        &BTreeSet::new(),
        None,
        (&Default::default(), &Watch::default()),
    )?;
    let notes = vec![];
    let refused = room.studio.import_session_data(
        &w,
        &Ready {
            made,
            notes,
            shown: true,
        },
    );
    assert_eq!(refused.unwrap_err().to_string(), live::BUSY);
    assert!(room.studio.tape.live.is_some());
    assert_eq!(room.studio.doc, Some(doc));
    Ok(())
}
