//! Changes to many notes at once, through the public session API.
use brotools_engine::{
    Duration, Length, Level, Notes, Pitch, Ramp, Result, Session, Track, Velocity,
    midi::{Event, MidiTrack, Score},
};
use std::{collections::BTreeSet, sync::Arc};

const PPQ: u64 = 480;

fn event(tick: u64, status: u8, data: &[u8]) -> Event {
    Event {
        tick,
        status,
        meta: None,
        data: data.to_vec(),
        was: None,
    }
}
/// A track with these notes, as start, stop, key and velocity, and events that
/// come first at their tick.
fn session(notes: &[(u64, u64, u8, u8)], more: &[Event]) -> Session {
    let mut keys = Track::auxiliary("Keys".into());
    keys.routing.auxiliary = false;
    let mut midi = MidiTrack::empty(PPQ as u16, "Keys");
    let events = Arc::make_mut(&mut midi.events);
    let mut end = events.pop().unwrap();
    let mut all = more.iter().cloned().map(|e| (1, e)).collect::<Vec<_>>();
    for &(start, stop, key, velocity) in notes {
        all.push((2, event(start, 0x90, &[key, velocity])));
        all.push((0, event(stop, 0x80, &[key, 64])));
    }
    all.sort_by_key(|(rank, e)| (e.tick, *rank));
    end.tick = all.last().map_or(0, |(_, e)| e.tick);
    events.extend(all.into_iter().map(|(_, e)| e));
    events.push(end);
    keys.midi = Some(midi);
    Session {
        version: 1,
        sample_rate: 48_000,
        locations: vec![],
        minimum_frames: None,
        tracks: vec![keys],
        grouping: Default::default(),
        timecode: Default::default(),
        pan_depth: Default::default(),
        bit_depth: Default::default(),
        container: Default::default(),
        outputs: vec![],
        loose: vec![],
        video: None,
        song: None,
        split_stereo: false,
        bar_offset: 0,
    }
}
/// Start, stop, key and velocity of every note, in ticks.
fn notes(doc: &Session) -> Vec<(u64, u64, u8, u8)> {
    let score = Score::compile(doc).unwrap();
    let events = &doc.tracks[0].midi.as_ref().unwrap().events;
    let tick = |i: usize| events[i].tick;
    let all = score.notes[0].iter();
    all.map(|n| (tick(n.on), tick(n.off.unwrap()), n.key, n.velocity))
        .collect()
}
fn all(doc: &Session) -> Notes {
    doc.notes_in(&BTreeSet::from([0]), 0..u64::MAX).unwrap()
}
fn velocities(doc: &Session) -> Vec<u8> {
    notes(doc).iter().map(|n| n.3).collect()
}
fn lengths(doc: &Session) -> Vec<u64> {
    notes(doc).iter().map(|n| n.1 - n.0).collect()
}
fn pitches(doc: &Session) -> Vec<u8> {
    notes(doc).iter().map(|n| n.2).collect()
}
fn level(how: Level) -> Velocity {
    Velocity {
        on: true,
        off: false,
        how,
        limit: None,
        random: 0,
    }
}
fn length(how: Length) -> Duration {
    Duration {
        how,
        limit: None,
        random: 0,
    }
}
/// Four quarters of 60, 62, 64 and 65, half as long as they could be.
fn four() -> Session {
    let note = |i: u64, key, velocity| (i * 480, i * 480 + 240, key, velocity);
    session(
        &[
            note(0, 60, 64),
            note(1, 62, 100),
            note(2, 64, 20),
            note(3, 65, 127),
        ],
        &[],
    )
}

#[test]
fn alternate_notes_rebuild_the_destination_sheet() -> Result<()> {
    let mut doc = session(&[(0, 240, 60, 80)], &[]);
    let mut other = session(&[(0, 240, 72, 99)], &[event(100, 0xb0, &[1, 48])])
        .tracks
        .remove(0);
    other.name = "Keys.01".into();
    doc.tracks.push(other);
    for i in 0..2 {
        doc.show_note_clips(i, true)?;
    }
    doc.settle_note_clips(None)?;
    let before = doc.clone();
    let choices = doc.matching_alternates((0, 0), Default::default())?;
    assert_eq!(choices.len(), 1);
    let next = choices[0].replacement(std::path::Path::new("unused"))?;
    assert!(
        doc.matching_alternates(
            (0, 0),
            brotools_engine::MatchCriteria {
                family: true,
                ..Default::default()
            }
        )?
        .is_empty()
    );
    doc.tracks[0].clips[0] = next;
    doc.settle_note_clips(Some(&before))?;
    assert_eq!(notes(&doc), [(0, 240, 72, 99)]);
    assert!(
        doc.tracks[0]
            .midi
            .as_ref()
            .unwrap()
            .events
            .iter()
            .any(|e| e.tick == 100 && e.status == 0xb0 && e.data == [1, 48])
    );
    assert_eq!(doc.tracks[1].clips, before.tracks[1].clips);
    assert_eq!(notes(&before), [(0, 240, 60, 80)]);
    // A bar at half speed has twice the samples but the same tick window.
    let mut song = session(&[(0, 240, 60, 80)], &[]);
    let mut slow = session(&[(1920, 2160, 75, 106)], &[event(2020, 0xb0, &[1, 44])])
        .tracks
        .remove(0);
    slow.name = "Slow".into();
    song.tracks.push(slow);
    song.set_tempo(1920, Some(1_000_000))?;
    for i in 0..2 {
        song.show_note_clips(i, true)?;
    }
    song.settle_note_clips(None)?;
    assert_eq!(
        song.tracks[1].clips[0].frames,
        song.tracks[0].clips[0].frames * 2
    );
    assert!(
        song.matching_alternates((0, 0), Default::default())?
            .is_empty()
    );
    let rules = brotools_engine::MatchCriteria {
        time: brotools_engine::MatchTime::Any,
        ..Default::default()
    };
    let project = std::path::Path::new("unused");
    for (t, begin, key) in [(0, 0, 75), (1, 1920, 60)] {
        let mut changed = song.clone();
        let guide = &song.tracks[t].clips[0];
        let choice = song.matching_alternates((t, 0), rules)?;
        assert_eq!(choice.len(), 1);
        let placed = choice[0].replacement(project)?;
        assert_eq!((placed.start, placed.frames), (guide.start, guide.frames));
        changed.tracks[t].clips[0] = placed;
        changed.settle_note_clips(Some(&song))?;
        assert_eq!(changed.tracks[1 - t], song.tracks[1 - t]);
        let events = &changed.tracks[t].midi.as_ref().unwrap().events;
        assert!(
            events
                .iter()
                .any(|e| e.tick == begin && e.status == 0x90 && e.data[0] == key)
        );
        assert!(
            events
                .iter()
                .any(|e| e.tick == begin + 240 && e.status == 0x80 && e.data[0] == key)
        );
        if t == 0 {
            assert!(
                events
                    .iter()
                    .any(|e| e.tick == 100 && e.status == 0xb0 && e.data == [1, 44])
            );
        }
    }
    let original = song.clone();
    song.split(1, 0, song.tracks[1].clips[0].start + 48000)?;
    song.settle_note_clips(Some(&original))?;
    assert!(song.matching_alternates((0, 0), rules)?.is_empty());
    Ok(())
}
#[test]
fn midi_clip_controls_replace_track_controls_before_writing() -> Result<()> {
    let mut live = four();
    live.show_note_clips(0, true)?;
    live.settle_note_clips(None)?;
    let before = live.clone();
    live.split(0, 0, 48000)?;
    live.settle_note_clips(Some(&before))?;
    assert_eq!(live.tracks[0].clips.len(), 2);
    live.tracks[0].props.midi_properties.transpose = 2;
    live.tracks[0].clips[0]
        .props
        .notes
        .as_mut()
        .unwrap()
        .properties = Some(Default::default());
    assert_eq!(pitches(live.heard()?.as_ref()), [60, 62, 66, 67]);
    live.tracks[0].clips[0]
        .props
        .notes
        .as_mut()
        .unwrap()
        .properties = Some(brotools_engine::MidiProperties {
        transpose: -12,
        ..Default::default()
    });
    let mut loaded: Session = serde_json::from_str(&serde_json::to_string(&live)?)?;
    assert_eq!(pitches(loaded.heard()?.as_ref()), [48, 50, 66, 67]);
    assert_eq!(pitches(&loaded), [60, 62, 64, 65]);
    let mut muted = loaded.clone();
    muted.tracks[0].clips[0].muted = true;
    assert!(muted.write_midi_clip_properties(0, 0).is_err());
    muted.write_midi_clip_properties(0, 1)?;
    assert_eq!(pitches(&muted), [60, 62, 66, 67]);
    assert_eq!(pitches(muted.heard()?.as_ref()), [66, 67]);
    let mut single = loaded.clone();
    single.write_midi_clip_properties(0, 0)?;
    assert_eq!(pitches(&single), [48, 50, 64, 65]);
    assert_eq!(pitches(single.heard()?.as_ref()), [48, 50, 66, 67]);
    assert_eq!(single.tracks[0].props.midi_properties.transpose, 2);
    single.write_midi_clip_properties(0, 1)?;
    assert_eq!(pitches(&single), [48, 50, 66, 67]);
    assert_eq!(pitches(single.heard()?.as_ref()), [48, 50, 66, 67]);
    let mut hidden = loaded.clone();
    let mut over = hidden.tracks[0].clips[0].clone();
    over.props.layer += 1;
    over.set_midi_override(None)?;
    hidden.tracks[0].clips.push(over);
    let unchanged = hidden.clone();
    assert!(hidden.write_midi_clip_properties(0, 0).is_err());
    assert!(hidden.write_midi_properties(0).is_err());
    assert_eq!(hidden, unchanged);
    loaded.tracks[0].clips[1].muted = true;
    assert_eq!(pitches(loaded.heard()?.as_ref()), [48, 50]);
    loaded.tracks[0].clips[1].muted = false;
    loaded.tracks[0].clips[0].muted = true;
    assert_eq!(pitches(loaded.heard()?.as_ref()), [66, 67]);
    loaded.write_midi_properties(0)?;
    loaded.tracks[0].clips[0].muted = false;
    assert_eq!(pitches(&loaded), [48, 50, 66, 67]);
    assert!(!loaded.has_midi_properties());
    Ok(())
}
#[test]
fn playback_grid_controls_match_write_and_read_old_settings() -> Result<()> {
    let mut doc = session(&[(80, 120, 60, 90)], &[]);
    let old: brotools_engine::MidiProperties =
        serde_json::from_str(r#"{"grid":16,"duration":100,"delay":0,"velocity":0,"transpose":0}"#)?;
    assert_eq!(old.strength, 100);
    doc.tracks[0].props.midi_properties = old.clone();
    let tick = |d: &Session| -> Result<u64> { Ok(notes(d.heard()?.as_ref())[0].0) };
    assert_eq!(tick(&doc)?, 120);
    doc.tracks[0].props.midi_properties.strength = 50;
    assert_eq!(tick(&doc)?, 100);
    doc.tracks[0].props.midi_properties.include = Some(10);
    assert_eq!(tick(&doc)?, 80);
    doc.tracks[0].props.midi_properties = brotools_engine::MidiProperties {
        tuplet: Some((3, 2)),
        ..old.clone()
    };
    assert_eq!(tick(&doc)?, 80);
    doc.tracks[0].props.midi_properties = brotools_engine::MidiProperties {
        random: 30,
        grid_offset: 12,
        swing: 30,
        ..old
    };
    let target = tick(&doc)?;
    assert_eq!(tick(&doc)?, target);
    let mut clipped = doc.clone();
    clipped.show_note_clips(0, true)?;
    clipped.settle_note_clips(None)?;
    let settings = std::mem::take(&mut clipped.tracks[0].props.midi_properties);
    clipped.tracks[0].clips[0].set_midi_override(Some(settings))?;
    let mut clipped: Session = serde_json::from_slice(&serde_json::to_vec(&clipped)?)?;
    assert_eq!(tick(&clipped)?, target);
    clipped.write_midi_properties(0)?;
    assert_eq!(notes(&clipped)[0].0, target);
    doc.write_midi_properties(0)?;
    assert_eq!(notes(&doc)[0].0, target);
    Ok(())
}
#[test]
fn native_groove_plays_and_writes_after_reload() -> Result<()> {
    let template: brotools_engine::Groove = serde_json::from_value(serde_json::json!({
        "version":1, "bars":1, "beats":4, "unit":4, "step":3840, "comment":"",
        "options":{"timing":[true,100],"duration":[true,100],"velocity":[true,100],"pre":false},
        "hits":[{"offset":100,"duration":200,"velocity":77}]
    }))?;
    for clip in [false, true] {
        let mut doc = session(&[(80, 120, 60, 90)], &[]);
        let settings = brotools_engine::MidiProperties {
            groove: Some(Arc::new(template.clone())),
            ..Default::default()
        };
        if clip {
            doc.show_note_clips(0, true)?;
            doc.settle_note_clips(None)?;
            doc.tracks[0].clips[0].set_midi_override(Some(settings))?;
        } else {
            doc.tracks[0].props.midi_properties = settings;
        }
        let mut doc: Session = serde_json::from_slice(&serde_json::to_vec(&doc)?)?;
        assert_eq!(notes(doc.heard()?.as_ref()), [(50, 150, 60, 77)]);
        assert_eq!(notes(&doc), [(80, 120, 60, 90)]);
        doc.write_midi_properties(0)?;
        assert_eq!(notes(&doc), [(50, 150, 60, 77)]);
        assert!(!doc.has_midi_properties());
    }
    Ok(())
}
#[test]
fn velocity_limits_apply_to_preview_and_write() -> Result<()> {
    let mut doc = session(
        &[
            (0, 20, 60, 2),
            (60, 80, 61, 64),
            (120, 140, 62, 70),
            (180, 190, 63, 125),
        ],
        &[],
    );
    let p = &mut doc.tracks[0].props.midi_properties;
    p.velocity = -4;
    p.dynamics = brotools_engine::MidiDynamics {
        percent: 150,
        minimum: 32,
        maximum: 99,
    };
    let levels = |doc: &Session| notes(doc).into_iter().map(|n| n.3).collect::<Vec<_>>();
    assert_eq!(levels(doc.heard()?.as_ref()), [32, 60, 69, 99]);
    let mut invalid = doc.clone();
    invalid.tracks[0].props.midi_properties.dynamics.minimum = 120;
    assert!(invalid.write_midi_properties(0).is_err());
    doc.write_midi_properties(0)?;
    assert_eq!(levels(&doc), [32, 60, 69, 99]);
    Ok(())
}
#[test]
fn duration_modes_follow_chords_and_limits() -> Result<()> {
    use brotools_engine::MidiLength::*;
    for (mode, expected) in [
        (Scale, 60),
        (Set, 10),
        (Add, 50),
        (Subtract, 30),
        (Gap, 110),
        (Overlap, 130),
    ] {
        let mut doc = session(&[(0, 40, 60, 90), (0, 40, 64, 90), (120, 160, 62, 90)], &[]);
        let p = &mut doc.tracks[0].props.midi_properties;
        p.length_mode = mode;
        p.duration = 150;
        p.length_ticks = 20;
        let preview = notes(doc.heard()?.as_ref());
        assert_eq!((preview[0].1, preview[1].1), (expected, expected));
        doc.write_midi_properties(0)?;
        assert_eq!(notes(&doc), preview);
    }
    let mut doc = session(&[(0, 10, 60, 90), (120, 290, 64, 90)], &[]);
    let p = &mut doc.tracks[0].props.midi_properties;
    p.minimum_ticks = Some(60);
    p.maximum_ticks = Some(120);
    doc.write_midi_properties(0)?;
    assert_eq!(notes(&doc), [(0, 30, 60, 90), (120, 180, 64, 90)]);
    Ok(())
}
#[test]
fn natural_minor_steps_from_a_follow_the_key_signature() -> Result<()> {
    let mut minor = event(0, 0xff, &[0, 1]);
    minor.meta = Some(0x59);
    let mut doc = session(&[(0, 40, 69, 90), (60, 90, 71, 90)], &[minor]);
    doc.tracks[0].props.midi_properties.pitch = brotools_engine::MidiPitch::InKey(1);
    assert_eq!(
        notes(doc.heard()?.as_ref()),
        [(0, 40, 71, 90), (60, 90, 72, 90)]
    );
    Ok(())
}
#[test]
fn pitch_modes_preserve_the_played_keys_until_write() -> Result<()> {
    use brotools_engine::MidiPitch;
    let mut change = event(100, 0xff, &[1, 0]);
    change.meta = Some(0x59);
    let mut doc = session(&[(0, 20, 64, 80), (120, 180, 64, 80)], &[change]);
    doc.tracks[0].props.midi_properties.pitch = MidiPitch::InKey(1);
    assert_eq!(
        notes(doc.heard()?.as_ref()),
        [(0, 20, 65, 80), (120, 180, 66, 80)]
    );
    assert_eq!(notes(&doc)[0].2, 64);
    doc.tracks[0].props.midi_properties.pitch = MidiPitch::To(36);
    doc.write_midi_properties(0)?;
    assert_eq!(notes(&doc), [(0, 20, 36, 80), (120, 180, 36, 80)]);
    Ok(())
}
#[test]
fn milliseconds_follow_the_tempo_clock_and_preserve_controller_order() -> Result<()> {
    let mut doc = session(&[(432, 528, 60, 90)], &[event(444, 0xb0, &[1, 50])]);
    doc.set_tempo(480, Some(1_000_000))?;
    doc.tracks[0].props.midi_properties.delay_ms = Some(100);
    let heard = doc.heard()?;
    assert_eq!(notes(&heard), [(504, 576, 60, 90)]);
    let wheel = |d: &Session| {
        d.tracks[0]
            .midi
            .as_ref()
            .unwrap()
            .events
            .iter()
            .find(|e| e.status == 0xb0)
            .unwrap()
            .tick
    };
    assert_eq!(wheel(&heard), 510);
    doc.write_midi_properties(0)?;
    assert_eq!(notes(&doc), [(504, 576, 60, 90)]);
    assert_eq!(wheel(&doc), 510);
    let mut only = session(&[], &[event(120, 0xb0, &[1, 50])]);
    only.tracks[0].props.midi_properties.delay_ms = Some(-100);
    assert_eq!(wheel(only.heard()?.as_ref()), 24);
    only.tracks[0].props.midi_properties.delay_ms = Some(-500);
    let before = only.clone();
    assert!(only.write_midi_properties(0).is_err());
    assert_eq!(only, before);
    Ok(())
}
#[test]
fn velocities_change_in_every_way() -> Result<()> {
    let mut live = session(&[(119, 219, 65, 110)], &[event(60, 0xb0, &[1, 50])]);
    let original = live.clone();
    live.tracks[0].props.midi_properties = brotools_engine::MidiProperties {
        grid: 16,
        delay: 48,
        duration: 150,
        velocity: 24,
        transpose: -12,
        ..Default::default()
    };
    let json = serde_json::to_string(&live)?;
    let mut read: Session = serde_json::from_str(&json)?;
    let heard = read.heard()?;
    assert_eq!(notes(&heard), [(144, 294, 53, 127)]);
    assert_eq!(notes(&read), notes(&original));
    assert_eq!(read.heard_end(0)?, heard.end()?);
    assert!(!heard.has_midi_properties());
    let heard = notes(&heard);
    read.write_midi_properties(0)?;
    assert!(!read.has_midi_properties());
    assert_eq!(notes(&read), heard);
    live.tracks[0].props.midi_properties.delay = -960;
    let bad = live.clone();
    assert!(live.heard().is_err());
    assert!(live.write_midi_properties(0).is_err());
    assert_eq!(live, bad);
    let mut chord = session(&[(0, 120, 60, 90), (10, 130, 126, 90)], &[]);
    chord.tracks[0].props.midi_properties.transpose = 2;
    let old = chord.clone();
    assert!(chord.write_midi_properties(0).is_err());
    assert_eq!(chord, old);
    let mut doc = session(
        &[(0, 120, 60, 90), (60, 180, 60, 70), (240, 480, 64, 110)],
        &[event(30, 0xb0, &[1, 50])],
    );
    let before = doc.clone();
    let first = Notes::from([*all(&doc).first().unwrap()]);
    let selected = doc.mute_notes(&first, true)?;
    assert_eq!(notes(&doc), notes(&before));
    let heard = doc.heard()?;
    assert_eq!(notes(&heard), [(60, 180, 60, 70), (240, 480, 64, 110)]);
    assert!(
        heard.tracks[0]
            .midi
            .as_ref()
            .unwrap()
            .events
            .iter()
            .any(|e| e.status == 0xb0 && e.data == [1, 50])
    );
    let data = serde_json::to_vec(&doc)?;
    let mut doc: Session = serde_json::from_slice(&data)?;
    doc.mute_notes(&selected, false)?;
    assert_eq!(doc, before);
    doc.show_note_clips(0, true)?;
    doc.settle_note_clips(None)?;
    let before = doc.clone();
    let selection = all(&doc);
    doc.mute_notes(&selection, true)?;
    doc.settle_note_clips(Some(&before))?;
    assert!(notes(doc.heard()?.as_ref()).is_empty());
    assert_eq!(notes(&doc), notes(&before));
    assert_eq!(doc.end()?, before.end()?);
    assert_eq!(doc.tracks[0].clips.len(), before.tracks[0].clips.len());
    let ramp = |from, to| Ramp { from, to, curve: 0 };
    let part = |from, to| Ramp { from, to, curve: 0 };
    for (how, wanted) in [
        (Level::Set(80), [80; 4]),
        (Level::Add(30), [94, 127, 50, 127]),
        (Level::Subtract(30), [34, 70, 1, 97]),
        (Level::Scale(200), [127, 127, 40, 127]),
        (Level::Scale(50), [32, 50, 10, 64]),
        (Level::Smooth(ramp(127, 0)), [127, 85, 42, 1]),
        (Level::SmoothScale(part(100, 10)), [64, 70, 8, 13]),
    ] {
        let mut doc = four();
        let was = doc.clone();
        let now = doc.change_velocity(&all(&was), level(how), 1)?;
        assert_eq!(velocities(&doc), wanted, "{how:?}");
        assert_eq!(now, all(&doc));
        assert_eq!(lengths(&doc), lengths(&was));
    }
    let mut doc = four();
    let mut to = level(Level::Scale(100));
    to.limit = Some((50, 100));
    doc.change_velocity(&all(&doc), to, 1)?;
    assert_eq!(velocities(&doc), [64, 100, 50, 100]);
    to.limit = Some((100, 50));
    assert!(doc.change_velocity(&all(&doc), to, 1).is_err());
    assert!(
        doc.change_velocity(&Notes::new(), level(Level::Set(1)), 1)
            .is_err()
    );
    Ok(())
}
#[test]
fn chance_stays_within_half_the_percentage_and_comes_back() -> Result<()> {
    let mut found = BTreeSet::new();
    for seed in 0..500 {
        let mut doc = four();
        let mut to = level(Level::Set(64));
        to.random = 50;
        doc.change_velocity(&all(&doc), to, seed)?;
        let mut again = four();
        again.change_velocity(&all(&again), to, seed)?;
        assert_eq!(doc, again);
        found.extend(velocities(&doc));
        let mut to = length(Length::Set(960));
        to.random = 50;
        doc.change_duration(&all(&doc), to, seed)?;
        assert!(lengths(&doc).iter().all(|l| (360..=600).contains(l)));
    }
    assert_eq!((found.first(), found.last()), (Some(&48), Some(&80)));
    Ok(())
}
#[test]
fn releases_have_a_velocity_of_their_own() -> Result<()> {
    let mut doc = four();
    // A note on without velocity ends the first note.
    let events = Arc::make_mut(&mut doc.tracks[0].midi.as_mut().unwrap().events);
    let end = events.iter_mut().find(|e| e.status == 0x80).unwrap();
    *end = event(240, 0x90, &[60, 0]);
    let was = doc.clone();
    let mut to = level(Level::Set(90));
    // Untouched, it stays as it is written.
    doc.change_velocity(&all(&was), to, 1)?;
    let events = |doc: &Session| doc.tracks[0].midi.as_ref().unwrap().events.clone();
    assert!(events(&doc).contains(&event(240, 0x90, &[60, 0])));
    let mut doc = was.clone();
    (to.on, to.off) = (false, true);
    doc.change_velocity(&all(&was), to, 1)?;
    assert_eq!(notes(&doc), notes(&was));
    let ends = events(&doc);
    let ends = ends.iter().filter(|e| e.status == 0x80);
    assert_eq!(ends.map(|e| e.data[1]).collect::<Vec<_>>(), [90; 4]);
    to.off = false;
    assert!(doc.change_velocity(&all(&was), to, 1).is_err());
    Ok(())
}
#[test]
fn durations_change_in_every_way() -> Result<()> {
    // Counter ticks are twice as many as those of the session.
    let ramp = Ramp {
        from: 960,
        to: 240,
        curve: 0,
    };
    let part = Ramp {
        from: 100,
        to: 40,
        curve: 0,
    };
    for (how, wanted) in [
        (Length::Set(480), [240; 4]),
        (Length::Set(0), [1; 4]),
        (Length::Add(100), [290; 4]),
        (Length::Subtract(100), [190; 4]),
        (Length::Subtract(9999), [1; 4]),
        (Length::Scale(50), [120; 4]),
        (Length::Scale(200), [480; 4]),
        (Length::Smooth(ramp), [480, 360, 240, 120]),
        (Length::SmoothScale(part), [240, 192, 144, 96]),
        (Length::Legato(0), [480, 480, 480, 240]),
        (Length::Legato(20), [470, 470, 470, 240]),
        (Length::Legato(-20), [490, 490, 490, 240]),
        (Length::Part(0), [240; 4]),
    ] {
        let mut doc = four();
        let was = doc.clone();
        let now = doc.change_duration(&all(&was), length(how), 1)?;
        assert_eq!(lengths(&doc), wanted, "{how:?}");
        assert_eq!(now, all(&doc));
        assert_eq!(
            (pitches(&doc), velocities(&doc)),
            (pitches(&was), velocities(&was))
        );
    }
    let mut doc = four();
    let mut to = length(Length::Scale(400));
    to.limit = Some((100, 1000));
    doc.change_duration(&all(&doc), to, 1)?;
    assert_eq!(lengths(&doc), [500; 4]);
    Ok(())
}
#[test]
fn legato_lets_chords_ring_and_overlaps_end() -> Result<()> {
    // Two notes that are played as one, and the next beat.
    let chord = [(0, 100, 60, 90), (10, 100, 64, 90), (480, 500, 60, 90)];
    let mut doc = session(&chord, &[]);
    doc.change_duration(&all(&doc), length(Length::Legato(0)), 1)?;
    assert_eq!(lengths(&doc), [480, 470, 20]);
    // Only a note that lasts into the next one of its key gets shorter.
    let over = [(0, 600, 60, 90), (0, 900, 64, 90), (480, 700, 60, 90)];
    let mut doc = session(&over, &[]);
    doc.change_duration(&all(&doc), length(Length::Part(40)), 1)?;
    assert_eq!(lengths(&doc), [460, 900, 220]);
    Ok(())
}
#[test]
fn the_pedal_becomes_length() -> Result<()> {
    let pedal = |tick, value| event(tick, 0xb0, &[64, value]);
    let more = [
        pedal(100, 127),
        pedal(150, 90),
        pedal(960, 0),
        pedal(1200, 127),
    ];
    let played = [
        (0, 240, 60, 90),
        (480, 600, 62, 90),
        (1000, 1100, 64, 90),
        (1300, 1400, 65, 90),
    ];
    let was = session(&played, &more);
    let heard = |doc: &Session| {
        let score = Score::compile(doc).unwrap();
        let all = score.notes[0].iter().map(|n| (n.start, n.stop));
        all.collect::<Vec<_>>()
    };
    for delete in [false, true] {
        let mut doc = was.clone();
        doc.change_duration(&all(&was), length(Length::Pedal { delete }), 1)?;
        assert_eq!(
            lengths(&doc),
            [960, 480, 100, 100],
            "to the end of the track"
        );
        assert_eq!(heard(&doc), heard(&was));
        let events = &doc.tracks[0].midi.as_ref().unwrap().events;
        let left = events.iter().filter(|e| e.status == 0xb0).count();
        assert_eq!(left, if delete { 0 } else { 4 });
    }
    // The second note needs the pedal too.
    let mut doc = was.clone();
    let first = all(&was).into_iter().take(1).collect();
    let error = doc.change_duration(&first, length(Length::Pedal { delete: true }), 1);
    assert!(error.unwrap_err().to_string().contains("other notes"));
    assert_eq!(doc, was);
    doc.change_duration(&first, length(Length::Pedal { delete: false }), 1)?;
    assert_eq!(lengths(&doc), [960, 120, 100, 100]);
    Ok(())
}
#[test]
fn notes_go_up_and_down_and_along_the_scale() -> Result<()> {
    let to = |doc: &Session, pitch| -> Result<Vec<u8>> {
        let mut doc = doc.clone();
        let was = notes(&doc);
        doc.transpose_notes(&all(&doc), pitch)?;
        let rest = |all: Vec<(u64, u64, u8, u8)>| {
            let all = all.into_iter().map(|n| (n.0, n.1, n.3));
            all.collect::<Vec<_>>()
        };
        assert_eq!(rest(was), rest(notes(&doc)));
        Ok(pitches(&doc))
    };
    let doc = four();
    assert_eq!(to(&doc, Pitch::By(-12))?, [48, 50, 52, 53]);
    assert_eq!(to(&doc, Pitch::To(42))?, [42; 4]);
    assert_eq!(to(&doc, Pitch::InKey(-2))?, [57, 59, 60, 62]);
    assert_eq!(to(&doc, Pitch::InKey(7))?, [72, 74, 76, 77]);
    for by in [63, -61, 32_767, -32_768] {
        assert!(to(&doc, Pitch::By(by)).is_err());
    }
    // From the third beat on in D, with a note between two steps.
    let key = Event {
        meta: Some(0x59),
        ..event(960, 0xff, &[2, 0])
    };
    let played = [
        (0, 100, 60, 90),
        (960, 1000, 62, 90),
        (1440, 1500, 65, 90),
        (1920, 2000, 66, 90),
    ];
    let doc = session(&played, &[key]);
    assert_eq!(to(&doc, Pitch::InKey(1))?, [62, 64, 67, 67]);
    assert_eq!(to(&doc, Pitch::InKey(-1))?, [59, 61, 63, 64]);
    Ok(())
}
#[test]
fn what_no_file_can_tell_is_refused_whole() -> Result<()> {
    // One key would have a note inside another.
    let was = session(&[(0, 900, 60, 90), (100, 200, 64, 90)], &[]);
    let mut doc = was.clone();
    assert!(doc.transpose_notes(&all(&was), Pitch::To(60)).is_err());
    assert_eq!(doc, was);
    assert!(
        doc.transpose_notes(&Notes::from([(0, 0)]), Pitch::By(1))
            .is_err()
    );
    assert!(
        doc.transpose_notes(&Notes::from([(5, 0)]), Pitch::By(1))
            .is_err()
    );
    assert_eq!(doc, was);
    Ok(())
}
#[test]
fn everything_else_stays_as_it_was() -> Result<()> {
    let mut seed = 7u64;
    let mut roll = |n: u64| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % n
    };
    let mut done = 0;
    for _ in 0..2_000 {
        let count = 1 + roll(12);
        let mut played = Vec::new();
        for _ in 0..count {
            let start = roll(16) * 60;
            played.push((
                start,
                start + 1 + roll(300),
                60 + roll(5) as u8,
                1 + roll(127) as u8,
            ));
        }
        let more = (0..roll(5)).map(|_| {
            event(
                roll(1200),
                0xb0,
                &[[1, 64][roll(2) as usize], roll(128) as u8],
            )
        });
        // The pedal goes up in the end, or the last note would say when.
        let more = more.chain([event(5_000, 0xb0, &[64, 0])]);
        let more = more.collect::<Vec<_>>();
        let was = session(&played, &more);
        let picked = all(&was)
            .into_iter()
            .filter(|_| roll(2) == 0)
            .collect::<Notes>();
        let mut doc = was.clone();
        let result = match roll(6) {
            0 => doc.change_velocity(&picked, level(Level::Add(roll(127) as u8)), 1),
            1 => doc.change_duration(&picked, length(Length::Scale(1 + roll(400) as u16)), 1),
            2 => doc.change_duration(&picked, length(Length::Legato(roll(100) as i64 - 50)), 1),
            3 => doc.change_duration(&picked, length(Length::Part(roll(50))), 1),
            4 => doc.change_duration(&picked, length(Length::Pedal { delete: false }), 1),
            _ => doc.transpose_notes(&picked, Pitch::InKey(roll(9) as i8 - 4)),
        };
        let Ok(now) = result else {
            assert_eq!(doc, was);
            continue;
        };
        done += 1;
        assert_eq!(now.len(), picked.len());
        // The rest, events and notes, is what and where it was.
        let rest = |doc: &Session, picked: &Notes| {
            let score = Score::compile(doc).unwrap();
            let events = &doc.tracks[0].midi.as_ref().unwrap().events;
            let own = score.notes[0]
                .iter()
                .filter(|n| picked.contains(&(0, n.on)));
            let own = own
                .flat_map(|n| [n.on, n.off.unwrap()])
                .collect::<BTreeSet<_>>();
            let rest = events.iter().enumerate().filter(|(i, _)| !own.contains(i));
            let rest = rest.filter(|(_, e)| e.meta != Some(0x2f));
            let mut rest = rest
                .map(|(_, e)| (e.tick, e.status, e.data.clone()))
                .collect::<Vec<_>>();
            rest.sort();
            rest
        };
        assert_eq!(rest(&doc, &now), rest(&was, &picked));
        // It also sounds as it did, whatever the pedal holds.
        let heard = |doc: &Session, picked: &Notes| {
            let score = Score::compile(doc).unwrap();
            let all = score.notes[0].iter();
            let all = all.filter(|n| !picked.contains(&(0, n.on)));
            let mut all = all
                .map(|n| (n.start, n.stop, n.key, n.velocity))
                .collect::<Vec<_>>();
            all.sort();
            all
        };
        assert_eq!(heard(&doc, &now), heard(&was, &picked));
        let again = doc.clone().transpose_notes(&now, Pitch::By(0));
        assert_eq!(again.ok(), Some(now).filter(|n| !n.is_empty()));
        let text = serde_json::to_string(&doc)?;
        assert_eq!(serde_json::from_str::<Session>(&text)?, doc);
    }
    assert!(done > 1_000, "{done}");
    Ok(())
}
#[test]
fn limits_and_percentages_have_bounds() {
    let was = four();
    let mut doc = was.clone();
    let mut to = level(Level::Set(64));
    for limit in [(0, 0), (0, 20), (100, 128), (128, 128)] {
        to.limit = Some(limit);
        assert!(doc.change_velocity(&all(&was), to, 1).is_err(), "{limit:?}");
    }
    for (by, good) in [(0, false), (1, true), (400, true), (401, false)] {
        let ramp = |from, to| Ramp { from, to, curve: 0 };
        for (from, to) in [(by, 100), (100, by)] {
            let mut doc = was.clone();
            let to = ramp(from, to);
            let new = doc.change_velocity(&all(&was), level(Level::SmoothScale(to)), 1);
            assert_eq!(new.is_ok(), good);
            let new = doc.change_duration(&all(&was), length(Length::SmoothScale(to)), 1);
            assert_eq!(new.is_ok(), good);
        }
        let mut doc = was.clone();
        let new = doc.change_velocity(&all(&was), level(Level::Scale(by)), 1);
        assert_eq!(new.is_ok(), good);
        let new = doc.change_duration(&all(&was), length(Length::Scale(by)), 1);
        assert_eq!(new.is_ok(), good);
    }
    assert_eq!(doc, was);
}
#[test]
fn a_note_without_an_end_takes_none_from_others() -> Result<()> {
    let first = event(0, 0x90, &[60, 90]);
    let was = session(&[(0, 100, 61, 90)], &[first]);
    let mut doc = was.clone();
    let second = all(&was);
    assert_eq!(second.len(), 1);
    assert!(doc.transpose_notes(&second, Pitch::To(60)).is_err());
    assert_eq!(doc, was);
    doc.transpose_notes(&second, Pitch::To(62))?;
    // Every track that was chosen has to hold notes.
    let mut two = was.clone();
    let mut audio = Track::auxiliary("Audio".into());
    audio.routing.auxiliary = false;
    two.tracks.push(audio);
    let mut both = second.clone();
    both.insert((1, 0));
    let old = two.clone();
    assert!(two.transpose_notes(&both, Pitch::By(1)).is_err());
    assert!(
        two.transpose_notes(&Notes::from([(1, 0)]), Pitch::By(1))
            .is_err()
    );
    assert_eq!(two, old);
    Ok(())
}
#[test]
fn ends_that_meet_stay_with_their_notes() -> Result<()> {
    let ends = |doc: &Session| {
        let score = Score::compile(doc).unwrap();
        let events = &doc.tracks[0].midi.as_ref().unwrap().events;
        let all = score.notes[0].iter();
        let all = all.map(|n| (n.velocity, events[n.off.unwrap()].data[1]));
        all.collect::<BTreeSet<_>>()
    };
    for start in [0, 50] {
        // The velocity tells the notes apart, and so does that of their ends.
        let mut was = session(&[(0, 100, 60, 80), (start, 200, 60, 90)], &[]);
        let events = Arc::make_mut(&mut was.tracks[0].midi.as_mut().unwrap().events);
        for e in events.iter_mut().filter(|e| e.status == 0x80) {
            e.data[1] = if e.tick == 100 { 10 } else { 20 };
        }
        let second = notes(&was).iter().position(|n| n.3 == 90).unwrap();
        let second = Notes::from([*all(&was).iter().nth(second).unwrap()]);
        // As long as the first one lasts, and then shorter.
        for stop in [100, 90] {
            let mut doc = was.clone();
            let long = length(Length::Set((stop - start) * 2));
            let new = doc.change_duration(&second, long, 1);
            if start == 50 && stop == 90 {
                assert!(new.is_err(), "it would lie inside the first");
                continue;
            }
            new?;
            assert_eq!(
                ends(&doc),
                BTreeSet::from([(80, 10), (90, 20)]),
                "{start} {stop}"
            );
        }
    }
    Ok(())
}
#[test]
fn a_rolled_chord_ends_as_one() -> Result<()> {
    let note = |start, key| (start, start + 2, key, 90);
    let mut doc = session(
        &[note(0, 60), note(10, 64), note(24, 67), note(100, 72)],
        &[],
    );
    doc.change_duration(&all(&doc), length(Length::Legato(0)), 1)?;
    assert_eq!(
        notes(&doc).iter().map(|n| n.1).collect::<Vec<_>>(),
        [24, 24, 100, 102]
    );
    // One tick of 24 is 40 of the counter, too far apart for a chord.
    let mut doc = session(&[(0, 5, 60, 90), (1, 5, 64, 90)], &[]);
    doc.tracks[0].midi.as_mut().unwrap().ppq = 24;
    doc.change_duration(&all(&doc), length(Length::Legato(0)), 1)?;
    assert_eq!(lengths(&doc), [1, 4]);
    Ok(())
}
#[test]
fn a_pedal_holds_the_notes_beside_as_before() -> Result<()> {
    let heard = |doc: &Session| {
        let score = Score::compile(doc).unwrap();
        let first = score.notes[0].iter().find(|n| n.velocity == 80).unwrap();
        (first.start, first.stop)
    };
    // The pedal goes down just ahead of the end of the first note.
    let pedal = |tick, value| event(tick, 0xb0, &[64, value]);
    let played = [(0, 100, 60, 80), (50, 200, 60, 90)];
    let mut was = session(&played, &[pedal(300, 0)]);
    let events = Arc::make_mut(&mut was.tracks[0].midi.as_mut().unwrap().events);
    let end = events.iter().position(|e| e.tick == 100).unwrap();
    events.insert(end, pedal(100, 127));
    let second = notes(&was).iter().position(|n| n.3 == 90).unwrap();
    let second = Notes::from([*all(&was).iter().nth(second).unwrap()]);
    let mut doc = was.clone();
    doc.change_duration(&second, length(Length::Set(100)), 1)?;
    assert_eq!(heard(&doc), heard(&was));
    assert_eq!(lengths(&doc), [100, 50]);
    Ok(())
}
#[test]
fn a_chosen_note_that_does_not_change_keeps_its_pedal() -> Result<()> {
    let on = |tick, key, velocity| event(tick, 0x90, &[key, velocity]);
    let off = |key| event(100, 0x80, &[key, 0]);
    let mut was = session(&[], &[]);
    let events = Arc::make_mut(&mut was.tracks[0].midi.as_mut().unwrap().events);
    let mut end = events.pop().unwrap();
    events.extend([on(0, 60, 70), on(20, 62, 80), on(40, 60, 90)]);
    events.extend([off(62), off(60), event(100, 0xb0, &[64, 127]), off(60)]);
    events.push(event(300, 0xb0, &[64, 0]));
    end.tick = 300;
    events.push(end);
    let heard = |doc: &Session| {
        let score = Score::compile(doc).unwrap();
        let last = score.notes[0].iter().find(|n| n.velocity == 90);
        last.map(|n| (n.start, n.stop))
    };
    assert_eq!(heard(&was), Some((2_000, 15_000)));
    // All but the first.
    let last = all(&was).into_iter().skip(1).collect::<Notes>();
    let mut doc = was.clone();
    doc.transpose_notes(&last, Pitch::To(60))?;
    assert_eq!(pitches(&doc), [60; 3]);
    assert_eq!(heard(&doc), heard(&was));
    Ok(())
}
