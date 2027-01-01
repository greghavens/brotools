use super::super::*;
use super::*;
use brotools_engine::{
    Outlet, Program, Track,
    midi::{Event, MidiTrack},
};
use std::sync::Mutex;

/// A port that notes what it gets, and fails while it is pulled out.
#[derive(Clone, Default)]
struct Port(Arc<Mutex<(Vec<Vec<u8>>, bool)>>);
impl Port {
    fn sink(&self) -> Sink {
        let own = self.clone();
        Box::new(move |bytes| {
            let mut own = own.0.lock().map_err(|e| e.to_string())?;
            if own.1 {
                return Err("it was pulled out".into());
            }
            own.0.push(bytes.to_vec());
            Ok(())
        })
    }
    fn pull(&self, out: bool) {
        self.0.lock().unwrap().1 = out;
    }
    fn got(&self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.0.lock().unwrap().0)
    }
}
/// At 120 beats a minute a beat of 480 ticks is half a second.
fn session() -> Session {
    let event = |tick, status, data: &[u8]| Event {
        tick,
        status,
        meta: None,
        data: data.to_vec(),
        was: None,
    };
    let mut notes = MidiTrack::empty(480, "Synth");
    let mut events = vec![
        event(0, 0xb3, &[64, 127]),
        event(0, 0x93, &[60, 100]),
        event(480, 0x83, &[60, 0]),
        event(480, 0xe3, &[0, 80]),
        event(960, 0x93, &[62, 90]),
        event(1920, 0x83, &[62, 64]),
    ];
    let last = notes.events.last().cloned();
    events.extend(last.map(|e| Event { tick: 1920, ..e }));
    notes.events = Arc::new(events);
    let mut track = Track::auxiliary("Synth".into());
    track.routing.auxiliary = false;
    track.midi = Some(notes);
    track.props.outlets = vec![Outlet {
        port: "Module".into(),
        channel: 5,
    }];
    track.props.program = Some(Program {
        bank: Some(130),
        number: 7,
    });
    let mut doc = blank();
    doc.tracks.push(track);
    doc
}
fn line(run: u64, began: u64, round: Option<Range<u64>>) -> Line {
    Line {
        run,
        began,
        round,
        end: 96_000,
    }
}

#[test]
fn beat_clock_tracks_tempo_loops_and_transport_without_notes() -> Result<()> {
    let mut doc = session();
    doc.set_tempo(480, Some(1_000_000))?;
    let clock = brotools_engine::midi::Score::compile(&doc)?.beat_clock(48000);
    let (port, mut heart) = (Port::default(), Heart::new("Module"));
    heart.take(View {
        beat: Some((Arc::new(clock), 100)),
        hz: 48000,
        ..Default::default()
    })?;
    heart.open(port.sink(), None)?;
    let run = line(1, 0, Some(0..72000));
    heart.turn(Some((run.clone(), 99.)))?;
    assert!(port.got().is_empty());
    for t in (0..24000).step_by(100) {
        heart.turn(Some((run.clone(), f64::from(t + 100))))?;
    }
    let sent = port.got();
    assert_eq!(sent[0], [0xfa]);
    assert_eq!(sent[1..], vec![vec![0xf8]; 24]);
    for t in (24000..72000).step_by(100) {
        heart.turn(Some((run.clone(), f64::from(t + 100))))?;
    }
    assert_eq!(port.got(), vec![vec![0xf8]; 24]);
    heart.turn(Some((run, 72100.)))?;
    assert_eq!(port.got(), [vec![0xf8]]);
    heart.turn(Some((line(2, 2000, None), 100.)))?;
    assert_eq!(port.got(), [vec![0xfc], vec![0xfa], vec![0xf8]]);
    heart.turn(Some((line(2, 2000, None), 5100.)))?;
    assert_eq!(port.got(), vec![vec![0xf8]; 5]);
    heart.turn(Some((line(2, 1000, None), 100.)))?;
    assert_eq!(port.got(), [vec![0xfc], vec![0xfa], vec![0xf8]]);
    heart.turn(None)?;
    heart.turn(None)?;
    assert_eq!(port.got(), [vec![0xfc]]);
    Ok(())
}
/// A track plays equipment at its time, and nothing goes on sounding, whatever ends it.
#[test]
fn notes_reach_a_port_in_time_and_none_hangs() -> Result<()> {
    let doc = session();
    assert!(doc.tracks[0].speaks_alone());
    let view = |doc: &Session, on| -> Result<View> {
        let spoken = Arc::new(doc.spoken()?.remove(0));
        Ok(View {
            lanes: vec![Lane {
                mark: 1,
                spoken,
                on,
                later: 480,
            }],
            hears: vec![(Listen::default(), 1, Default::default())],
            echo: vec!["Module".into()],
            hz: 48_000,
            beat: None,
        })
    };
    {
        let (port, mut heart) = (Port::default(), Heart::new("Module"));
        let mut lane = view(&doc, true)?;
        lane.lanes[0].later = -48;
        heart.take(lane)?;
        let place = Some((line(1, 0, None), 48.));
        heart.open(port.sink(), place.clone())?;
        heart.turn(place)?;
        assert!(port.got().contains(&vec![0x95, 60, 100]));
    }
    let (port, mut heart) = (Port::default(), Heart::new("Module"));
    heart.take(view(&doc, true)?)?;
    heart.open(port.sink(), None)?;
    let sound = [vec![0xb5, 0, 1], vec![0xb5, 32, 2], vec![0xc5, 7]];
    assert_eq!(port.got(), sound);
    // The first look comes late, and nothing is missed. Each is ten milliseconds later.
    let (on, off) = (vec![0x95, 62, 90], vec![0x85, 62, 64]);
    let (down, up) = (vec![0xb5, 64, 127], vec![0xb5, 64, 0]);
    heart.turn(Some((line(1, 0, None), 479.)))?;
    assert_eq!(port.got(), sound);
    heart.turn(Some((line(1, 0, None), 500.)))?;
    assert_eq!(port.got(), [down.clone(), vec![0x95, 60, 100]]);
    heart.turn(Some((line(1, 0, None), 24_479.)))?;
    assert!(port.got().is_empty());
    heart.turn(Some((line(1, 0, None), 48_480.)))?;
    let wheel = vec![0xe5, 0, 80];
    assert_eq!(port.got(), [vec![0x85, 60, 0], wheel.clone(), on.clone()]);

    // An edit of something else cuts nothing, and a mute, a stop and a seek end it all.
    let mut other = doc.clone();
    let notes = other.tracks[0].midi.as_mut().ok_or("no notes")?;
    Arc::make_mut(&mut notes.events)[2].data[0] = 61;
    heart.take(view(&other, true)?)?;
    assert!(port.got().is_empty());
    heart.take(view(&doc, false)?)?;
    let ended = port.got();
    assert!(ended.contains(&off) && ended.contains(&up), "{ended:?}");
    heart.take(view(&doc, true)?)?;
    heart.turn(Some((line(2, 48_000, None), 480.)))?;
    assert_eq!(port.got().last(), Some(&on));
    heart.turn(None)?;
    assert!(port.got().contains(&off) && !heart.owes());

    // Round a loop the note that crosses its end is over, and comes again.
    let round = Some(47_000..52_000);
    heart.turn(Some((line(3, 47_000, round.clone()), 12_000.)))?;
    let notes = port.got().into_iter().filter(|b| b[0] >> 4 < 0xa);
    assert_eq!(
        notes.collect::<Vec<_>>(),
        [on.clone(), off.clone(), on.clone(), off.clone(), on.clone()]
    );

    {
        let (port, mut heart) = (Port::default(), Heart::new("Module"));
        heart.take(view(&doc, true)?)?;
        heart.open(port.sink(), None)?;
        let play = line(3, 47_000, round.clone());
        heart.turn(Some((play.clone(), 2000.)))?;
        let keys = Arc::from("Keys");
        heart.play(&keys, Some([0x90, 70, 80]))?;
        heart.play(&keys, Some([0xb0, 64, 127]))?;
        port.got();
        heart.turn(Some((play, 6000.)))?;
        let messages = port.got();
        assert!(
            messages.contains(&up) && messages.iter().any(|b| b.starts_with(&[0x85, 70])),
            "{messages:?}"
        );
    }
    {
        let (port, mut heart) = (Port::default(), Heart::new("Module"));
        let mut lane = view(&doc, true)?;
        lane.hears[0].2 = brotools_engine::MidiProperties {
            transpose: -12,
            velocity: -90,
            ..Default::default()
        }
        .into();
        heart.take(lane)?;
        heart.open(port.sink(), None)?;
        port.got();
        let keys = Arc::from("Keys");
        heart.play(&keys, Some([0x90, 70, 80]))?;
        assert_eq!(port.got(), [vec![0x95, 58, 1]]);
        heart.take(view(&doc, true)?)?;
        heart.play(&keys, Some([0x80, 70, 9]))?;
        assert!(port.got().contains(&vec![0x85, 58, 9]));
    }
    {
        let (port, mut heart) = (Port::default(), Heart::new("Module"));
        let mut source = doc.clone();
        source.tracks[0].props.midi_properties.transpose = 12;
        source.tracks[0].props.midi_properties.velocity = -10;
        let mut lane = view(&source, true)?;
        lane.hears.clear();
        heart.take(lane)?;
        heart.open(port.sink(), None)?;
        heart.turn(Some((line(1, 0, None), 500.)))?;
        assert!(port.got().contains(&vec![0x95, 72, 90]));
    }
    // Pulled out while it sounds: the end is owed, and goes first once the port is back.
    port.pull(true);
    assert!(heart.turn(None).is_err());
    assert!(heart.owes() && !heart.is_open());
    port.pull(false);
    heart.open(port.sink(), None)?;
    assert_eq!(port.got()[..2], [off, up]);
    assert!(!heart.owes());

    // What is played goes through, but not back to its own keyboard, and each strike ends.
    for (keys, heard) in [("Keys", true), ("Module", false)] {
        let keys = Arc::from(keys);
        for channel in [0, 1] {
            heart.play(&keys, Some([0x90 | channel, 70, 80]))?;
        }
        heart.play(&keys, Some([0xb0, 64, 127]))?;
        heart.play(&keys, Some([0x80, 70, 9]))?;
        assert_eq!(port.got().len(), if heard { 4 } else { 0 });
        heart.play(&keys, None)?;
        let all = port.got();
        assert_eq!(all.len(), if heard { 2 } else { 0 }, "{all:?}");
    }
    assert!(!heart.owes());
    Ok(())
}
