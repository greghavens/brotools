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
    assert_eq!(original.replace(same.bytes).unwrap(), None);
    assert!(song.backups().is_empty());

    nudge(&mut now, 10);
    let out = original.rewrite(&now).unwrap();
    assert!(out.missing.is_empty());
    let first = out.bytes.clone();
    let backup = original.replace(out.bytes).unwrap().unwrap();
    assert!(backup.extension().is_some_and(|e| e == "ptx"));
    assert!(fs::read(backup).unwrap() == song.raw);
    assert!(song.open().0 == now);

    // The next save starts from the document as it was opened.
    nudge(&mut now, 25);
    let out = original.rewrite(&now).unwrap();
    assert!(out.missing.is_empty());
    original.replace(out.bytes).unwrap();
    assert!(song.open().0 == now);
    assert!(song.backups().contains(&first) && song.backups().len() == 2);
}

#[test]
fn a_file_someone_else_changed_is_never_replaced() {
    let song = Song::new();
    let (mut now, mut original) = song.open();
    nudge(&mut now, 10);
    let out = original.rewrite(&now).unwrap();
    fs::write(&song.path, b"theirs").unwrap();
    assert!(original.replace(out.bytes.clone()).is_err());
    // Neither when only the edits are gone again.
    assert!(original.replace(song.raw.clone()).is_err());
    assert!(fs::read(&song.path).unwrap() == b"theirs");
    assert!(song.backups().is_empty());
    // Another name still works.
    let next = song.path.with_file_name("Mine.ptx");
    original.save_as(&next, out, &now).unwrap();
    assert!(opened(&next).0 == now);
}

#[test]
fn a_new_name_keeps_the_recordings_and_a_new_folder_takes_them_along() {
    let song = Song::new();
    let (mut now, original) = song.open();
    nudge(&mut now, 10);
    let out = || original.rewrite(&now).unwrap();
    let near = song.path.with_file_name("Mix 2.ptx");
    let moved = original.save_as(&near, out(), &now).unwrap();
    assert!(moved.session == now && moved.absent.is_empty());
    assert!(original.save_as(&near, out(), &now).is_err());
    assert!(fs::read(&song.path).unwrap() == song.raw);

    let away = song.dir.path().join("Away");
    fs::create_dir(&away).unwrap();
    let far = away.join("Song.ptx");
    let mut moved = original.save_as(&far, out(), &now).unwrap();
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
    moved.original.replace(out.bytes).unwrap();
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
        let error = original
            .save_as(&far, original.rewrite(&now).unwrap(), &now)
            .err();
        assert!(error.unwrap().to_string().contains("another Mono.wav"));
        assert!(!far.exists() && !away.join("Audio Files").exists());
        fs::remove_file(there).unwrap();
    }
    // The same recording is not in the way.
    let files = song.path.parent().unwrap().join("Audio Files");
    fs::copy(files.join("Mono.wav"), away.join("Mono.wav")).unwrap();
    let far = away.join("Song.ptx");
    let moved = original
        .save_as(&far, original.rewrite(&now).unwrap(), &now)
        .unwrap();
    assert!(opened(&far).0 == moved.session);
    assert!(!away.join("Audio Files/Mono.wav").exists());
}

#[test]
fn an_autosave_remembers_its_file() {
    let song = Song::new();
    let (mut now, mut original) = song.open();
    nudge(&mut now, 10);
    let out = original.rewrite(&now).unwrap();
    original.replace(out.bytes).unwrap();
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
    again.replace(out.bytes).unwrap();
    assert!(song.open().0 == now);

    // The file moved on since the autosave, so it cannot be replaced.
    let mut late = Original::of_snapshot(&snapshot).unwrap().unwrap();
    let out = late.rewrite(&now).unwrap();
    assert!(late.replace(out.bytes).is_err());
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
    let moved = original
        .save_as(&far, original.rewrite(&now).unwrap(), &now)
        .unwrap();
    assert_eq!(moved.absent, ["Gone.wav"]);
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
        let backup = original.replace(out.bytes).unwrap().unwrap();
        assert!(fs::read(backup).unwrap() == known && fs::read(&path).unwrap() == bytes);
        let again = fresh();
        assert!(again.session == next, "round {n} of {}", song.display());
        (now, known) = (next, bytes);
    }
}
