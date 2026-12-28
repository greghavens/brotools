//! Questions raised by Open, using generated files only.
use brotools_engine::Result;
use brotools_session_import::{Choices, Trouble, open};
use std::fs;

#[test]
fn session_text_asks_for_audio_and_bad_text_is_not_an_audio_problem() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let text = dir.path().join("Edits.txt");
    fs::write(&text, "not a session")?;
    let first = open(&text, &Choices::default()).err().unwrap();
    assert!(matches!(first.downcast_ref(), Some(Trouble::Audio(_))));
    let picked = Choices {
        audio: Some(dir.path().to_owned()),
        ..Default::default()
    };
    let second = open(&text, &picked).err().unwrap();
    assert!(second.downcast_ref::<Trouble>().is_none(), "{second}");
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    Ok(())
}

fn stereo(path: &std::path::Path) -> Result<()> {
    let mut w = hound::WavWriter::create(
        path,
        hound::WavSpec {
            channels: 2,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for n in 0..200i16 {
        w.write_sample(n)?;
    }
    w.finalize()?;
    Ok(())
}
/// Stereo main playlist, and an alternate mixing paired and interleaved events.
fn snapshot() -> serde_json::Value {
    let at = |n: u64| serde_json::json!({"location": n, "time_type": 1});
    let pos = |n: u64| serde_json::json!({"position": n, "time_type": 1});
    let clip = serde_json::json!({"clip_id": "c"});
    let item = |start: u64, clips: Vec<&serde_json::Value>| {
        serde_json::json!({
            "start_time": at(start), "end_time": at(start + 100), "channel_clips": clips
        })
    };
    serde_json::json!({
        "schema": "brotools.ptsl/1",
        "source_sha256": "0".repeat(64),
        "sample_rate": 48_000,
        "warnings": [],
        "files": [{"file_id": "f", "path": "/Audio/Main.wav"}],
        "clips": [{"clip_id": "c", "file_id": "f", "clip_type": 1,
            "src_start_point": pos(0), "src_end_point": pos(100)}],
        "tracks": [{"id": "t", "name": "Keys", "type": 2, "format": 2}],
        "playlists": {"t": [
            {"playlist_id": "m", "playlist_name": "Keys", "playlist_type": 1},
            {"playlist_id": "a", "playlist_name": "Keys.01", "playlist_type": 2},
        ]},
        "elements": {
            "m": [item(0, vec![&clip])],
            "a": [item(0, vec![&clip, &clip]), item(100, vec![&clip])],
        },
    })
}

#[test]
fn a_bad_alternate_offers_the_main_playlist_and_a_bad_folder_can_be_corrected() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let source = dir.path().join("Song.ptbridge");
    fs::write(&source, serde_json::to_vec(&snapshot())?)?;
    let (wrong, right) = (dir.path().join("Wrong"), dir.path().join("Right"));
    fs::create_dir(&wrong)?;
    fs::create_dir(&right)?;
    // Listed, but not a readable recording.
    fs::write(wrong.join("Main.wav"), "damaged")?;
    stereo(&right.join("Main.wav"))?;
    let mut choices = Choices {
        audio: Some(wrong),
        main_only: false,
    };
    let first = open(&source, &choices).err().unwrap();
    assert!(
        matches!(first.downcast_ref(), Some(Trouble::Audio(_))),
        "{first}"
    );
    choices.audio = Some(dir.path().join("Absent"));
    let absent = open(&source, &choices).err().unwrap();
    assert!(
        matches!(absent.downcast_ref(), Some(Trouble::Audio(_))),
        "{absent}"
    );
    choices.audio = Some(right);
    let second = open(&source, &choices).err().unwrap();
    assert!(
        matches!(second.downcast_ref(), Some(Trouble::Takes(_))),
        "{second}"
    );
    choices.main_only = true;
    let opened = open(&source, &choices)?;
    assert_eq!(opened.session.tracks.len(), 1);
    assert_eq!(opened.session.tracks[0].clips[0].frames, 100);
    Ok(())
}
