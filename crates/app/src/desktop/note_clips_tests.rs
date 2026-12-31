//! Clips of notes under the commands for audio clips.
use super::*;
use brotools_engine::{
    Track,
    midi::{Event, MidiTrack},
};
use edits::{Command, Cut};

#[test]
fn midi_clips_take_the_commands_of_audio_clips() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("Notes.brotools");
    let mut s = Studio {
        path: path.clone(),
        ..Default::default()
    };
    s.add_midi(None)?;
    let mut doc = s.doc.clone().unwrap();
    // Four beats of a second bar at 120 BPM, a quarter of a beat long each.
    let mut events = MidiTrack::empty(480, "Keys").events.to_vec();
    let mut end = events.pop().unwrap();
    for n in 0..4u64 {
        for (at, velocity) in [(0, 100), (120, 0)] {
            events.push(Event {
                tick: 1_920 + n * 480 + at,
                status: 0x90,
                meta: None,
                data: vec![60 + n as u8, velocity],
                was: None,
            });
        }
    }
    end.tick = 3_840;
    events.push(end);
    doc.tracks[0].midi.as_mut().unwrap().events = std::sync::Arc::new(events);
    doc.save_new(&path)?;
    let mut s = Studio::default();
    s.run(Action::Open(path.clone()))?;
    let sheet = |s: &Studio| s.doc.as_ref().unwrap().tracks[0].midi.clone();
    let before = sheet(&s);
    let notes = |s: &Studio| {
        let all = s.score.notes[0].iter();
        let mut all = all.map(|n| (n.start / 1_000, n.key)).collect::<Vec<_>>();
        all.sort_unstable();
        all
    };
    fn track(s: &Studio) -> &Track {
        &s.doc.as_ref().unwrap().tracks[0]
    }
    s.board.pick(0);
    s.track_do_on(0, board::Do::NoteClips(true));
    // One clip from bar to bar, and nothing on the sheet has changed.
    let clip = track(&s).clips[0].clone();
    assert_eq!(
        (clip.start, clip.frames, track(&s).clips.len()),
        (96_000, 96_000, 1),
        "{}",
        s.status
    );
    assert_eq!(sheet(&s), before);
    assert_eq!(notes(&s), [(96, 60), (120, 61), (144, 62), (168, 63)]);
    // A bar later the notes are, too.
    s.selection = Some((0, 0));
    s.run(Action::Move(0, 0, 192_000))?;
    assert_eq!(notes(&s), [(192, 60), (216, 61), (240, 62), (264, 63)]);
    // Cut in the middle, and the first half trimmed to its first note and back.
    (s.selection, s.cursor) = (Some((0, 0)), 240_000);
    s.run(Action::Split)?;
    assert_eq!(track(&s).clips.len(), 2);
    assert_eq!(notes(&s).len(), 4);
    (s.selection, s.cursor) = (Some((0, 0)), 216_000);
    s.run(Action::Command(Command::Trim(Cut::EndToInsertion)))?;
    assert_eq!(notes(&s), [(192, 60), (240, 62), (264, 63)], "{}", s.status);
    s.run(Action::Edge(0, 0, tools::Zone::TrimEnd, 240_000))?;
    assert_eq!(notes(&s), [(192, 60), (216, 61), (240, 62), (264, 63)]);
    let mut span = tools::Span::new(0, 192_000);
    span.extend(0, 288_000);
    (s.selection, s.span) = (None, Some(span));
    s.run(Action::Command(Command::Heal))?;
    assert_eq!(track(&s).clips.len(), 1);
    // A copy at the start of the session, and the first one deleted.
    (s.selection, s.span) = (Some((0, 0)), None);
    s.run(Action::Copy(false))?;
    (s.selection, s.paste_target, s.cursor) = (None, Some(0), 0);
    s.run(Action::Paste)?;
    assert_eq!(notes(&s).len(), 8, "{}", s.status);
    s.selection = Some((0, 0));
    s.run(Action::Delete)?;
    assert_eq!(notes(&s), [(0, 60), (24, 61), (48, 62), (72, 63)]);
    // Muted it is silent. The notes stay.
    s.selection = Some((0, 0));
    let heard = |s: &mut Studio| -> Result<f32> {
        let doc = s.doc.clone().unwrap();
        let mut player = doc.audition(&s.path, &mut s.pool)?;
        player.play();
        let mut out = vec![[0.; 2]; 4_000];
        player.render(&mut out);
        Ok(out.iter().fold(0., |most, x| x[0].abs().max(most)))
    };
    assert!(heard(&mut s)? > 0.);
    s.run(Action::ToggleClipMute)?;
    assert_eq!((heard(&mut s)?, notes(&s).len()), (0., 4));
    s.run(Action::Undo(false))?;
    assert!(heard(&mut s)? > 0.);
    // What is written among the notes gets into the clip, and all of it is saved.
    let doc = s.doc.clone().unwrap();
    let mut next = doc.clone();
    next.clear_notes(&[0].into(), 0..24_000, brotools_engine::Close::Leave)?;
    s.refresh(next, path.clone(), s.pool.clone())?;
    s.selection = Some((0, 0));
    s.run(Action::Move(0, 0, 96_000))?;
    assert_eq!(notes(&s), [(120, 61), (144, 62), (168, 63)]);
    // One that is laid over it hides what is below, and gives it back.
    s.selection = Some((0, 0));
    s.run(Action::Copy(false))?;
    (s.selection, s.paste_target, s.cursor) = (None, Some(0), 144_000);
    s.run(Action::Paste)?;
    assert_eq!(notes(&s), [(120, 61), (168, 61), (192, 62), (216, 63)]);
    s.selection = Some((0, 1));
    s.run(Action::Delete)?;
    assert_eq!(notes(&s), [(120, 61), (144, 62), (168, 63)]);
    s.run(Action::Save(false))?;
    assert_eq!(
        Session::load(&path)?.tracks,
        s.doc.as_ref().unwrap().tracks,
        "{}",
        s.status
    );
    Ok(())
}
