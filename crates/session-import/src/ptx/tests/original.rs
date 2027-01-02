//! The file an open session came from and is saved to.
use super::*;
use crate::{Opened, Original};
use std::path::PathBuf;

struct Song {
    dir: tempfile::TempDir,
    path: PathBuf,
    raw: Vec<u8>,
}
impl Song {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("Song");
        fs::create_dir_all(home.join("Audio Files")).unwrap();
        wav(&home.join("Audio Files/Mono.wav"), 1, 96_000);
        wav(&home.join("Audio Files/Wide.wav"), 2, 48_000);
        let raw = document(&sample(), 0xc5);
        let path = home.join("Song.ptx");
        fs::write(&path, &raw).unwrap();
        Self { dir, path, raw }
    }
    fn open(&self) -> (Session, Original) {
        opened(&self.path)
    }
    fn backups(&self) -> Vec<Vec<u8>> {
        let files = fs::read_dir(self.path.parent().unwrap()).unwrap();
        let names = files.map(|f| f.unwrap().path());
        let backups = names.filter(|p| p.to_string_lossy().contains("brotools-backup-"));
        backups.map(|p| fs::read(p).unwrap()).collect()
    }
}
fn opened(path: &Path) -> (Session, Original) {
    let Opened {
        session, original, ..
    } = open(path, &Choices::default()).unwrap();
    (session, original.unwrap())
}
fn elsewhere(
    original: &Original,
    path: &Path,
    now: &Session,
) -> brotools_engine::Result<crate::Moved> {
    let out = original.rewrite(now)?;
    let plan = original.plan_copies(path, &out)?;
    original.save_as(path, out, &plan, now)
}
/// Moves the first clip of the first track with audio.
fn nudge(session: &mut Session, by: u64) {
    let track = session.tracks.iter_mut().find(|t| t.name == "Wide");
    track.unwrap().clips[0].start += by;
}

#[test]
fn saving_replaces_the_file_and_keeps_the_previous_one() {
    let song = Song::new();
    let (mut now, mut original) = song.open();
    // Nothing changed, so nothing is written.
    let same = original.rewrite(&now).unwrap();
    assert!(same.bytes == song.raw && same.missing.is_empty() && same.reopened == now);
    assert_eq!(original.replace(same).unwrap(), None);
    assert!(song.backups().is_empty());

    // Note events stay identical while the native layout changes. Neither
    // the open session nor its recovery copy can be called fully saved.
    let mut layout = now.clone();
    let row = layout.tracks.iter().position(|t| t.midi.is_some()).unwrap();
    layout.show_note_clips(row, true).unwrap();
    layout.settle(None).unwrap();
    for _ in 0..2 {
        let shown = original.rewrite(&layout).unwrap();
        assert_eq!(shown.edits, 0);
        assert!(shown.missing.is_empty());
        assert_eq!(shown.bytes, song.raw);
        layout.settle(None).unwrap();
    }
    layout.show_note_clips(row, false).unwrap();
    for case in 0..4 {
        let mut edited = layout.clone();
        let track = &mut edited.tracks[row];
        match case {
            0 => track.clips[0].muted = true,
            1 => track.clips[0].props.name = Some("Unused take".into()),
            2 => track.clips[0].start += 1200,
            _ => track.props.notes_end = Some(42),
        }
        assert_eq!(track.midi, now.tracks[row].midi);
        let written = original.rewrite(&edited).unwrap();
        assert_eq!(written.edits, 1);
        assert_eq!(written.missing.len(), 1);
        let reason = if case == 3 {
            "original MIDI end"
        } else {
            "Native MIDI clip positions"
        };
        assert!(written.missing[0].contains(reason), "{:?}", written.missing);
        assert_eq!(written.bytes, song.raw);
        assert_eq!(written.reopened, now);
    }
    let clip = layout.tracks[row].clips.pop().unwrap();
    layout.loose.push(clip);
    let written = original.rewrite(&layout).unwrap();
    assert_eq!(written.edits, 1);
    assert_eq!(written.missing.len(), 1);
    assert!(written.missing[0].contains("Unplaced MIDI clips"));
    assert!(written.bytes == song.raw);
    assert_eq!(fs::read(&song.path).unwrap(), song.raw);

    nudge(&mut now, 10);
    let out = original.rewrite(&now).unwrap();
    assert!(out.missing.is_empty());
    let first = out.bytes.clone();
    let backup = original.replace(out).unwrap().unwrap();
    assert!(backup.extension().is_some_and(|e| e == "ptx"));
    assert!(fs::read(backup).unwrap() == song.raw);
    assert!(song.open().0 == now);

    // The next save starts from the document as it was opened.
    nudge(&mut now, 25);
    let out = original.rewrite(&now).unwrap();
    assert!(out.missing.is_empty());
    original.replace(out).unwrap();
    assert!(song.open().0 == now);
    assert!(song.backups().contains(&first) && song.backups().len() == 2);
}

#[test]
fn a_file_someone_else_changed_is_never_replaced() {
    let song = Song::new();
    let (mut now, mut original) = song.open();
    nudge(&mut now, 10);
    let out = original.rewrite(&now).unwrap();
    let same = original.rewrite(&song.open().0).unwrap();
    fs::write(&song.path, b"theirs").unwrap();
    assert!(original.replace(out).is_err());
    // Neither when only the edits are gone again.
    assert!(same.bytes == song.raw && original.replace(same).is_err());
    assert!(fs::read(&song.path).unwrap() == b"theirs");
    assert!(song.backups().is_empty());
    // Another name still works.
    let next = song.path.with_file_name("Mine.ptx");
    elsewhere(&original, &next, &now).unwrap();
    assert!(opened(&next).0 == now);
}

#[test]
fn a_new_name_keeps_the_recordings_and_a_new_folder_takes_them_along() {
    let song = Song::new();
    let (mut now, original) = song.open();
    nudge(&mut now, 10);
    let near = song.path.with_file_name("Mix 2.ptx");
    let moved = elsewhere(&original, &near, &now).unwrap();
    assert!(moved.session == now && !moved.left_folder());
    assert!(elsewhere(&original, &near, &now).is_err());
    assert!(fs::read(&song.path).unwrap() == song.raw);

    let away = song.dir.path().join("Away");
    fs::create_dir(&away).unwrap();
    let far = away.join("Song.ptx");
    let mut moved = elsewhere(&original, &far, &now).unwrap();
    for name in ["Mono.wav", "Wide.wav"] {
        let [a, b] = [song.path.parent().unwrap(), &away].map(|p| {
            let file = p.join("Audio Files").join(name);
            fs::read(file).unwrap()
        });
        assert!(a == b, "{name}");
    }
    // The new file opens alone, and saving goes on there.
    assert!(opened(&far).0 == moved.session && moved.reopened == moved.session);
    nudge(&mut moved.session, 7);
    let out = moved.original.rewrite(&moved.session).unwrap();
    assert!(out.missing.is_empty());
    moved.original.replace(out).unwrap();
    assert!(opened(&far).0 == moved.session);
    assert!(fs::read(&song.path).unwrap() == song.raw);
}

#[test]
fn a_recording_in_the_way_stops_a_save_elsewhere() {
    let song = Song::new();
    let (now, original) = song.open();
    let away = song.dir.path().join("Away");
    fs::create_dir(&away).unwrap();
    for name in ["Mono.wav", "MONO.WAV"] {
        let there = away.join(name);
        wav(&there, 1, 5);
        let far = away.join("Song.ptx");
        let error = elsewhere(&original, &far, &now).err();
        assert!(error.unwrap().to_string().contains("another Mono.wav"));
        assert!(!far.exists() && !away.join("Audio Files").exists());
        fs::remove_file(there).unwrap();
    }
    // The same recording is not in the way.
    let files = song.path.parent().unwrap().join("Audio Files");
    fs::copy(files.join("Mono.wav"), away.join("Mono.wav")).unwrap();
    let far = away.join("Song.ptx");
    let moved = elsewhere(&original, &far, &now).unwrap();
    assert!(opened(&far).0 == moved.session);
    assert!(!away.join("Audio Files/Mono.wav").exists());
}

#[test]
fn an_autosave_remembers_its_file() {
    let song = Song::new();
    let (mut now, mut original) = song.open();
    nudge(&mut now, 10);
    let out = original.rewrite(&now).unwrap();
    original.replace(out).unwrap();
    let snapshot = song.dir.path().join("1-Song.autosave.brotools");
    assert!(Original::of_snapshot(&snapshot).unwrap().is_none());
    let kept = original.keep_beside(&snapshot).unwrap();
    assert_eq!(kept.len(), 2);

    // Tracks still count in the document as it was first opened.
    nudge(&mut now, 5);
    let mut again = Original::of_snapshot(&snapshot).unwrap().unwrap();
    assert_eq!(
        (again.path(), again.project()),
        (original.path(), original.project())
    );
    let out = again.rewrite(&now).unwrap();
    assert!(out.missing.is_empty());
    again.replace(out).unwrap();
    assert!(song.open().0 == now);

    // The file moved on since the autosave, so it cannot be replaced.
    let mut late = Original::of_snapshot(&snapshot).unwrap().unwrap();
    let out = late.rewrite(&now).unwrap();
    assert!(late.replace(out).is_err());
    fs::write(&kept[0], &song.raw[1..]).unwrap();
    assert!(Original::of_snapshot(&snapshot).is_err());
}

#[test]
fn recordings_nobody_has_are_named() {
    let mut blocks = sample();
    blocks[0] = media(&[
        ("Mono.wav", 1, 96_000),
        ("Wide.wav", 2, 48_000),
        ("Gone.wav", 1, 10),
    ]);
    let mut song = Song::new();
    song.raw = document(&blocks, 0xc5);
    fs::write(&song.path, &song.raw).unwrap();
    let (now, original) = song.open();
    let away = song.dir.path().join("Away");
    fs::create_dir(&away).unwrap();
    let far = away.join("Song.ptx");
    let out = original.rewrite(&now).unwrap();
    let plan = original.plan_copies(&far, &out).unwrap();
    assert_eq!(plan.absent, ["missing audio file Gone.wav, not copied"]);
    // Asking leaves nothing behind.
    assert!(!far.exists() && !away.join("Audio Files").exists());
    original.save_as(&far, out, &plan, &now).unwrap();
}

#[test]
fn only_the_recordings_that_were_reviewed_are_copied() {
    let song = Song::new();
    let (now, original) = song.open();
    let files = song.path.parent().unwrap().join("Audio Files");
    let good = fs::read(files.join("Mono.wav")).unwrap();
    let mut other = good.clone();
    *other.last_mut().unwrap() ^= 1;
    let away = song.dir.path().join("Away");
    fs::create_dir(&away).unwrap();
    let away = away.canonicalize().unwrap();
    let far = away.join("Song.ptx");
    let out = original.rewrite(&now).unwrap();
    let plan = original.plan_copies(&far, &out).unwrap();
    // Swapped while the question was open.
    fs::write(files.join("Mono.wav"), &other).unwrap();
    assert!(original.plan_copies(&far, &out).is_err());
    assert!(original.save_as(&far, out, &plan, &now).is_err());
    let there = away.join("Audio Files/Mono.wav");
    assert!(!far.exists() && !there.exists());
    fs::write(files.join("Mono.wav"), &good).unwrap();
    // Another recording that turned up at the destination.
    let out = original.rewrite(&now).unwrap();
    fs::write(&there, &other).unwrap();
    let error = original.save_as(&far, out, &plan, &now).err().unwrap();
    assert!(error.to_string().contains("not the recording"), "{error}");
    assert!(!far.exists() && fs::read(&there).unwrap() == other);
    // One that changes, or gets a namesake, while others are still copied.
    fs::write(&there, &good).unwrap();
    plan.carry_out(&away).unwrap();
    plan.confirm(&away).unwrap();
    fs::write(&there, &other).unwrap();
    assert!(plan.confirm(&away).is_err());
    fs::write(&there, &good).unwrap();
    // Even with its contents back, a file that was touched is looked at again.
    let stamps = plan.confirm(&away).unwrap();
    plan.unchanged(&away, &stamps).unwrap();
    fs::write(&there, &other).unwrap();
    assert!(plan.unchanged(&away, &stamps).is_err());
    fs::write(&there, &good).unwrap();
    let stamps = plan.confirm(&away).unwrap();
    fs::write(away.join("Mono.wav"), &good).unwrap();
    assert!(plan.unchanged(&away, &stamps).is_err());
    assert!(plan.confirm(&away).is_err());
}

#[test]
fn names_that_differ_in_capitals_are_two_recordings() {
    let mut blocks = sample();
    blocks[0] = media(&[("Mono.wav", 1, 96_000), ("mono.wav", 2, 48_000)]);
    let mut song = Song::new();
    let files = song.path.parent().unwrap().join("Audio Files");
    if files.join("mono.wav").exists() {
        // This disk takes them for one.
        return;
    }
    wav(&files.join("mono.wav"), 2, 48_000);
    song.raw = document(&blocks, 0xc5);
    fs::write(&song.path, &song.raw).unwrap();
    let (now, original) = song.open();
    let away = song.dir.path().join("Away");
    fs::create_dir(&away).unwrap();
    for name in ["Song.ptx", "Again.ptx"] {
        let moved = elsewhere(&original, &away.join(name), &now).unwrap();
        assert!(opened(&away.join(name)).0 == moved.session);
    }
}

#[test]
fn a_save_never_undoes_the_one_before_it() {
    let song = Song::new();
    let (mut now, mut original) = song.open();
    let fresh = now.clone();
    nudge(&mut now, 10);
    let out = original.rewrite(&now).unwrap();
    original.replace(out).unwrap();
    let saved = now.clone();
    let snapshot = song.dir.path().join("1-Song.autosave.brotools");
    original.keep_beside(&snapshot).unwrap();
    let mut other = Original::of_snapshot(&snapshot).unwrap().unwrap();
    let wide = |s: &mut Session| s.tracks.iter().position(|t| t.name == "Wide").unwrap();
    let at = wide(&mut now);
    // A clip name has no place, a track without its original has none either.
    let mut named = saved.clone();
    named.tracks[at].clips[0].props.name = Some("Verse".into());
    let mut gone = saved.clone();
    gone.tracks.remove(at);
    for now in [named, gone] {
        for original in [&mut original, &mut other] {
            let out = original.rewrite(&now).unwrap();
            assert!(!out.missing.is_empty() && out.reopened == saved);
            assert!(!out.missing.iter().any(|l| l.contains("goes back")));
            assert_eq!(original.replace(out).unwrap(), None);
        }
    }
    assert!(song.open().0 == saved && saved != fresh);
}

#[test]
fn of_two_saves_at_once_one_is_refused() {
    let song = Song::new();
    let (now, original) = song.open();
    let start = std::sync::Barrier::new(8);
    let done = std::thread::scope(|s| {
        let all = (1..=8).map(|by| {
            let (mut now, mut original) = (now.clone(), original.clone());
            nudge(&mut now, by);
            let out = original.rewrite(&now).unwrap();
            let start = &start;
            s.spawn(move || {
                start.wait();
                original.replace(out).is_ok()
            })
        });
        let all = all.collect::<Vec<_>>();
        let done = all.into_iter().map(|t| t.join().unwrap());
        done.filter(|ok| *ok).count()
    });
    assert_eq!(done, 1);
    assert!(song.backups() == std::slice::from_ref(&song.raw));
}

/// Saves an edit into a copy of a real session, twice, and opens it again.
pub(super) fn survives_in_place(song: &Path, audio: &Path, raw: &[u8]) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(song.file_name().unwrap());
    fs::write(&path, raw).unwrap();
    let choices = Choices {
        audio: Some(audio.to_owned()),
        main_only: false,
    };
    let fresh = || open(&path, &choices).unwrap();
    let opened = fresh();
    let (mut now, mut original) = (opened.session, opened.original.unwrap());
    let same = original.rewrite(&now).unwrap();
    assert!(same.bytes == raw && same.missing.is_empty() && same.reopened == now);
    // A mute is an edit every strip can take that does not carry automation.
    let mut known = raw.to_vec();
    for n in 0..2 {
        let edits = (0..now.tracks.len()).find_map(|t| {
            let mut next = now.clone();
            next.tracks[t].mute ^= true;
            let out = original.rewrite(&next).unwrap();
            (out.missing.is_empty() && out.bytes != known).then_some((next, out))
        });
        let (next, out) = edits.expect("a strip that can be muted");
        let bytes = out.bytes.clone();
        let backup = original.replace(out).unwrap().unwrap();
        assert!(fs::read(backup).unwrap() == known && fs::read(&path).unwrap() == bytes);
        let again = fresh();
        assert!(again.session == next, "round {n} of {}", song.display());
        (now, known) = (next, bytes);
    }
}

#[test]
fn two_recordings_in_one_stored_file_stop_a_save_elsewhere() {
    let mut blocks = sample();
    let mono = |name| (name, 1, 96_000);
    blocks[0] = media(&[mono("Mono.wav"), ("Wide.wav", 2, 48_000), mono("mono.wav")]);
    let mut song = Song::new();
    let files = song.path.parent().unwrap().join("Audio Files");
    if files.join("mono.wav").exists() {
        return;
    }
    // Equal bytes in two files are fine, one file with two names is not.
    fs::copy(files.join("Mono.wav"), files.join("mono.wav")).unwrap();
    song.raw = document(&blocks, 0xc5);
    fs::write(&song.path, &song.raw).unwrap();
    let (now, original) = song.open();
    let away = song.dir.path().join("Away");
    let there = away.join("Audio Files");
    fs::create_dir_all(&there).unwrap();
    let far = away.join("Song.ptx");
    let out = || original.rewrite(&now).unwrap();
    let plan = original.plan_copies(&far, &out()).unwrap();
    fs::copy(files.join("Mono.wav"), there.join("Mono.wav")).unwrap();
    fs::hard_link(there.join("Mono.wav"), there.join("mono.wav")).unwrap();
    // Refused while planning, and if the link turns up after that.
    let error = original.plan_copies(&far, &out()).err().unwrap();
    assert!(error.to_string().contains("are one file"), "{error}");
    let error = original.save_as(&far, out(), &plan, &now).err().unwrap();
    assert!(error.to_string().contains("are one file"), "{error}");
    assert!(!far.exists());
}

#[test]
fn the_last_check_comes_after_everything_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let [file, other] = ["Song.ptx", "Mono.wav"].map(|n| dir.path().join(n));
    use super::super::original::publish;
    fs::write(&other, b"ours").unwrap();
    let check = || match fs::read(&other)? == b"ours" {
        true => Ok(()),
        false => Err("changed".into()),
    };
    // Something changes while the file is being written.
    let write = |f: &mut tempfile::NamedTempFile| {
        fs::write(f.path(), b"song")?;
        Ok(fs::write(&other, b"theirs")?)
    };
    assert!(publish(&file, write, check).is_err() && !file.exists());
    fs::write(&other, b"ours").unwrap();
    publish(&file, |f| Ok(fs::write(f.path(), b"song")?), check).unwrap();
    assert!(fs::read(&file).unwrap() == b"song");
}

#[test]
fn a_replaced_recording_shows_with_the_same_size_and_time() {
    let song = Song::new();
    let (now, original) = song.open();
    let away = song.dir.path().join("Away");
    fs::create_dir(&away).unwrap();
    let away = away.canonicalize().unwrap();
    let out = original.rewrite(&now).unwrap();
    let plan = original.plan_copies(&away.join("Song.ptx"), &out).unwrap();
    plan.carry_out(&away).unwrap();
    let stamps = plan.confirm(&away).unwrap();
    let there = away.join("Audio Files/Mono.wav");
    let mut bytes = fs::read(&there).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    let time = fs::metadata(&there).unwrap().modified().unwrap();
    let next = away.join("next");
    fs::write(&next, &bytes).unwrap();
    let file = fs::File::options().write(true).open(&next).unwrap();
    file.set_modified(time).unwrap();
    drop(file);
    fs::rename(&next, &there).unwrap();
    assert_eq!(fs::metadata(&there).unwrap().modified().unwrap(), time);
    assert!(plan.unchanged(&away, &stamps).is_err());
}
