//! Clips of notes under the commands for audio clips.
use super::*;
use brotools_engine::{
    Track,
    midi::{Event, MidiTrack},
};
use edits::{Command, Cut};

#[test]
fn a_property_batch_affects_only_the_chosen_tracks_in_one_step() -> Result<()> {
    let mut s = Studio::default();
    for _ in 0..3 {
        s.add_midi(None)?;
    }
    s.choose([0, 2].into_iter().collect());
    let before = s.doc.clone();
    s.batch_properties(
        false,
        midi_properties::Batch::Apply(brotools_engine::MidiProperties {
            transpose: -5,
            ..Default::default()
        }),
    )?;
    let values = s
        .doc
        .as_ref()
        .unwrap()
        .tracks
        .iter()
        .map(|t| t.props.midi_properties.transpose)
        .collect::<Vec<_>>();
    assert_eq!(values, [-5, 0, -5]);
    s.run(Action::Undo(false))?;
    assert_eq!(s.doc, before);
    Ok(())
}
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
    use midi_properties::Batch;
    let initial = s.doc.clone();
    s.batch_properties(
        true,
        Batch::Apply(brotools_engine::MidiProperties {
            transpose: 3,
            ..Default::default()
        }),
    )?;
    assert!(track(&s).clips.iter().all(|c| {
        c.props
            .notes
            .as_ref()
            .unwrap()
            .properties
            .as_ref()
            .unwrap()
            .transpose
            == 3
    }));
    s.batch_properties(true, Batch::Clear)?;
    assert_eq!(s.doc, initial);
    s.batch_properties(
        true,
        Batch::Apply(brotools_engine::MidiProperties {
            transpose: 3,
            ..Default::default()
        }),
    )?;
    s.doc.as_mut().unwrap().tracks[0].clips[1].muted = true;
    let muted = s.doc.clone();
    let rev = s.history.revision();
    assert!(s.batch_properties(true, Batch::Write).is_err());
    assert_eq!(s.doc, muted);
    assert_eq!(s.history.revision(), rev);
    s.doc.as_mut().unwrap().tracks[0].clips[1].muted = false;
    s.batch_properties(true, Batch::Write)?;
    assert_eq!(notes(&s), [(192, 63), (216, 64), (240, 65), (264, 66)]);
    s.run(Action::Undo(false))?;
    s.run(Action::Undo(false))?;
    assert_eq!(s.doc, initial);
    (s.selection, s.span) = (None, Some(tools::Span::over(0..=0, &(192_000..288_000))));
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

/// What the notes, the groups and the seams of MIDI clips do when something around or in
/// them changes.
#[test]
fn midi_clips_keep_their_notes_through_edits_and_time() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("Notes.brotools");
    let mut s = Studio {
        path: path.clone(),
        ..Default::default()
    };
    s.add_midi(None)?;
    let mut doc = s.doc.clone().unwrap();
    // A note a bit behind each beat of two bars.
    let mut events = MidiTrack::empty(480, "Keys").events.to_vec();
    let mut end = events.pop().unwrap();
    for n in 0..8u64 {
        for (at, velocity) in [(20, 100), (200, 0)] {
            events.push(Event {
                tick: n * 480 + at,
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
    s.board.pick(0);
    s.track_do_on(0, board::Do::NoteClips(true));
    let clips = |s: &Studio| {
        let all = s.doc.as_ref().unwrap().tracks[0].clips.iter();
        let mut all = all.map(|c| (c.start, c.frames)).collect::<Vec<_>>();
        all.sort_unstable();
        all
    };
    let ticks = |s: &Studio| {
        let events = &s.doc.as_ref().unwrap().tracks[0]
            .midi
            .as_ref()
            .unwrap()
            .events;
        let all = events
            .iter()
            .filter(|e| e.status >> 4 == 9 && e.data[1] > 0);
        all.map(|e| e.tick).collect::<Vec<_>>()
    };
    let beats = |from: u64, late: &[u64]| {
        let all = late.iter().zip(from..);
        all.map(|(late, n)| n * 480 + late).collect::<Vec<_>>()
    };
    assert_eq!(
        (clips(&s), ticks(&s)),
        (vec![(0, 192_000)], beats(0, &[20; 8]))
    );
    (s.selection, s.cursor) = (Some((0, 0)), 96_000);
    s.run(Action::Split)?;
    let halves = vec![(0, 96_000), (96_000, 96_000)];
    assert_eq!(clips(&s), halves);

    // Quantize is for the notes of the clip that is selected, and for nothing else.
    let to = brotools_engine::Quantize {
        starts: true,
        ends: false,
        keep: true,
        lines: brotools_engine::Lines {
            note: 4,
            kind: brotools_engine::Shape::Straight,
            tuplet: None,
            offset: 0,
            swing: 0,
        },
        include: None,
        exclude: None,
        strength: 100,
        random: 0,
    };
    s.selection = Some((0, 0));
    let change = midi_ops::Change::Quantize(midi_ops::Quantizing {
        to,
        groove: None,
        audio: true,
        seed: 0,
    });
    s.run(Action::Command(Command::Notes(change)))?;
    let quantized = beats(0, &[0, 0, 0, 0, 20, 20, 20, 20]);
    assert_eq!((clips(&s), ticks(&s)), (halves.clone(), quantized.clone()));
    // The cut heals all the same.
    let select = |s: &mut Studio, from, to| {
        let mut span = tools::Span::new(0, from);
        span.extend(0, to);
        (s.selection, s.span) = (None, Some(span));
    };
    select(&mut s, 0, 192_000);
    s.run(Action::Command(Command::Heal))?;
    assert_eq!(
        (clips(&s), ticks(&s)),
        (vec![(0, 192_000)], quantized.clone())
    );

    // A group keeps together over another tempo, and where time is cut out of it.
    (s.selection, s.span, s.cursor) = (Some((0, 0)), None, 96_000);
    s.run(Action::Split)?;
    select(&mut s, 0, 192_000);
    s.run(Action::Command(Command::Group))?;
    let group = |s: &Studio| {
        let doc = s.doc.as_ref().unwrap();
        let all = doc.whole_clips(&[(0, 0)].into()).unwrap();
        let spans = all.iter().map(|&(t, c)| doc.tracks[t].clips[c].span());
        let mut spans = spans.collect::<Vec<_>>();
        spans.dedup();
        assert_eq!(spans.len(), 1);
        (all.len(), spans.remove(0))
    };
    assert_eq!(group(&s), (2, 0..192_000));
    let mut next = s.doc.clone().unwrap();
    // The second bar plays at half the speed.
    next.set_tempo(1_920, Some(1_000_000))?;
    s.refresh(next, path.clone(), s.pool.clone())?;
    assert_eq!(clips(&s), [(0, 96_000), (96_000, 192_000)]);
    assert_eq!((group(&s), ticks(&s)), ((2, 0..288_000), quantized));
    let beat = |bar, beat| brotools_engine::Place { bar, beat, tick: 0 };
    let along = brotools_engine::Realign::Bars { samples: true };
    s.run(Action::Command(Command::CutTime(
        beat(1, 2),
        beat(1, 3),
        along,
    )))?;
    assert_eq!(group(&s), (3, 0..264_000), "{}", s.status);
    let left = [0, 480, 960, 1_460, 1_940, 2_420, 2_900];
    assert_eq!(ticks(&s), left);

    // A range takes what begins in it, wherever the clips are cut.
    select(&mut s, 24_000, 120_000);
    s.run(Action::Copy(false))?;
    (s.span, s.paste_target, s.cursor) = (None, Some(0), 264_000);
    s.run(Action::Paste)?;
    // At half the speed they take twice as long, and none covers another.
    assert_eq!(ticks(&s), [&left[..], &[3_360, 3_840, 4_340]].concat());
    s.run(Action::Undo(false))?;
    assert_eq!(ticks(&s), left);
    select(&mut s, 24_000, 72_000);
    s.run(Action::Duplicate)?;
    assert_eq!(ticks(&s), [0, 480, 960, 1_440, 1_920, 2_420, 2_900]);
    s.run(Action::Undo(false))?;
    // Behind this the copies are half as long, and the second one cuts nothing off.
    let mut next = s.doc.clone().unwrap();
    next.set_tempo(3_360, Some(500_000))?;
    s.refresh(next, path.clone(), s.pool.clone())?;
    select(&mut s, 168_000, 264_000);
    s.run(Action::Command(Command::Repeat(2)))?;
    assert_eq!(
        ticks(&s),
        [&left[..], &[3_380, 3_860, 4_340, 4_820]].concat()
    );
    s.run(Action::Undo(false))?;
    select(&mut s, 24_000, 72_000);
    s.run(Action::Copy(true))?;
    assert_eq!(ticks(&s), [0, 1_460, 1_940, 2_420, 2_900]);
    Ok(())
}
