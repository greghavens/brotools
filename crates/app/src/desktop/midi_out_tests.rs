use super::*;
use brotools_engine::midi::{Event, MidiTrack, Score};

type Log = Arc<Mutex<Vec<(u64, String, Vec<u8>)>>>;
/// Ports that note what they get, and when by the clock of the test. Some are not there.
struct Rig {
    worker: Worker,
    board: Mutex<Board>,
    log: Log,
    gone: Arc<Mutex<BTreeSet<String>>>,
    start: Instant,
    now: Arc<Mutex<u64>>,
}
const HZ: u32 = 48_000;
impl Rig {
    fn new() -> Self {
        let (log, gone) = (
            Log::default(),
            Arc::new(Mutex::new(BTreeSet::<String>::new())),
        );
        let now = Arc::new(Mutex::new(0));
        let (to, away, at) = (log.clone(), gone.clone(), now.clone());
        let open = move |name: &str| -> Opened {
            if lock(&away).contains(name) {
                return Err(format!("{name} is not there"));
            }
            let (to, away, at, name) = (to.clone(), away.clone(), at.clone(), name.to_owned());
            Ok(Box::new(move |bytes| {
                if lock(&away).contains(&name) {
                    return Err("it was pulled out".into());
                }
                lock(&to).push((*lock(&at), name.clone(), bytes.to_vec()));
                Ok(())
            }))
        };
        let wall = Wall {
            open: Box::new(open),
            names: Arc::new(|| Err("nobody asks".into())),
        };
        Self {
            worker: Worker::new(wall),
            board: Default::default(),
            log,
            gone,
            start: Instant::now(),
            now,
        }
    }
    /// So many milliseconds, one after the other.
    fn run(&mut self, ms: u64) {
        for _ in 0..ms {
            let now = *lock(&self.now);
            self.worker
                .turn(&self.board, self.start + Duration::from_millis(now));
            *lock(&self.now) += 1;
        }
    }
    fn play(&mut self, from: u64, round: Option<Range<u64>>) {
        let (zero, begun) = (*lock(&self.now), self.start);
        let clock = move |now: Instant| {
            let ms = now.duration_since(begun).as_secs_f64() * 1000. - zero as f64;
            Some(Heard {
                at: from as f64 + ms * 48.,
                turns: 0,
                began: from,
            })
        };
        lock(&self.board).source = Some(Source {
            clock: Arc::new(clock),
            id: zero as usize + 1,
            hz: HZ,
            round,
            later: 0,
        });
    }
    /// What the port has got since the last time, without the pulses of the clock.
    fn got(&self, port: &str) -> Vec<(u64, Vec<u8>)> {
        let all = std::mem::take(&mut *lock(&self.log)).into_iter();
        let all = all.filter(|l| l.1 == port && l.2 != [0xf8]);
        all.map(|l| (l.0, l.2)).collect()
    }
}
/// At 120 beats a minute one tick of 480 is a hundredth of a beat, and a beat half a second.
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
        event(1920, 0x83, &[62, 0]),
    ];
    events.extend(notes.events.last().map(|e| Event {
        tick: 1920,
        ..e.clone()
    }));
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

/// A track plays equipment at its time, and nothing goes on sounding, whatever ends it.
#[test]
fn notes_reach_a_port_in_time_and_none_hangs() -> Result<()> {
    let doc = session();
    assert!(doc.tracks[0].speaks_alone());
    let score = Score::compile(&doc)?;
    let spoken = Arc::new(doc.spoken()?.remove(0));
    let mut rig = Rig::new();
    {
        let mut board = lock(&rig.board);
        board.lanes = vec![Lane {
            mark: 1,
            spoken,
            on: true,
        }];
        board.pulses = Pulses::new(&score, HZ);
        board.hears = vec![(Listen::default(), 1)];
        board.setup.insert(
            "Drums".into(),
            Own {
                beats: true,
                ..Default::default()
            },
        );
        board.setup.insert(
            "Module".into(),
            Own {
                later: 480,
                ..Default::default()
            },
        );
    }
    rig.run(5);
    rig.play(0, None);
    rig.run(1_200);
    // The sound comes first, then each at its time and ten milliseconds later.
    let all = rig.got("Module");
    let bytes = all.iter().map(|m| &m.1[..]).collect::<Vec<_>>();
    assert_eq!(bytes[..3], [&[0xb5, 0, 1][..], &[0xb5, 32, 2], &[0xc5, 7]]);
    assert_eq!(
        bytes[3..],
        [
            &[0xb5, 64, 127][..],
            &[0x95, 60, 100],
            &[0x85, 60, 0],
            &[0xe5, 0, 80],
            &[0x95, 62, 90],
        ]
    );
    let times = all[4..].iter().map(|m| m.0 - 5).collect::<Vec<_>>();
    assert_eq!(times, [10, 510, 510, 1_010]);

    // A pause, a mute, other notes and a port that goes: each ends the note and its pedal.
    let ends = |rig: &Rig| {
        let all = rig.got("Module");
        let has = |bytes: &[u8]| all.iter().any(|m| m.1 == bytes);
        assert!(has(&[0x85, 62, 64]) && has(&[0xb5, 64, 0]), "{all:?}");
    };
    lock(&rig.board).source = None;
    rig.run(2);
    ends(&rig);
    rig.play(47_000, None);
    rig.run(50);
    // It knows where the pedal and the wheel are by then.
    let all = rig
        .got("Module")
        .into_iter()
        .map(|m| m.1)
        .collect::<Vec<_>>();
    assert_eq!(all, [vec![0xb5, 64, 127], vec![0x95, 62, 90]]);
    lock(&rig.board).lanes[0].on = false;
    rig.run(1);
    ends(&rig);
    lock(&rig.board).lanes[0].on = true;
    rig.play(47_000, None);
    rig.run(50);
    lock(&rig.board).stop = true;
    rig.got("Module");
    rig.run(1);
    ends(&rig);
    lock(&rig.board).stop = false;

    // Round a loop the note that crosses its end is over, and comes again.
    rig.play(47_000, Some(47_000..52_000));
    rig.got("Module");
    rig.run(250);
    let all = rig.got("Module").into_iter().map(|m| m.1);
    let notes = all.filter(|b| b[0] >> 4 < 0xa).collect::<Vec<_>>();
    let (on, off) = (vec![0x95, 62, 90], vec![0x85, 62, 64]);
    assert_eq!(
        notes,
        [on.clone(), off.clone(), on.clone(), off, on.clone()]
    );

    // Pulled out and back again.
    lock(&rig.gone).insert("Module".into());
    rig.play(47_000, None);
    rig.run(50);
    assert!(lock(&rig.board).errors.contains_key("Module"));
    lock(&rig.gone).clear();
    rig.run(1_100);
    let all = rig.got("Module");
    assert!(all.iter().any(|m| m.1 == [0xc5, 7]), "{all:?}");
    assert!(!lock(&rig.board).errors.contains_key("Module"));

    // What is played goes through on the channel of the track, but not back to its keyboard.
    lock(&rig.board).source = None;
    rig.run(2);
    rig.got("Module");
    for (port, heard) in [("Keys", true), ("Module", false)] {
        let now = Instant::now();
        rig.worker.play(&port.into(), Some([0x90, 70, 80]), now);
        let all = rig
            .got("Module")
            .into_iter()
            .map(|m| m.1)
            .collect::<Vec<_>>();
        assert_eq!(
            all,
            if heard {
                vec![vec![0x95, 70, 80]]
            } else {
                vec![]
            }
        );
        rig.worker.play(&port.into(), None, now);
        assert_eq!(rig.got("Module").len(), usize::from(heard));
    }

    // The clock begins in the middle, 24 pulses in each half second.
    lock(&rig.log).clear();
    rig.play(48_000, None);
    rig.run(1_001);
    lock(&rig.board).source = None;
    rig.run(1);
    let all = std::mem::take(&mut *lock(&rig.log)).into_iter();
    let all = all
        .filter(|l| l.1 == "Drums")
        .map(|l| l.2)
        .collect::<Vec<_>>();
    assert_eq!(all[..3], [vec![0xf2, 8, 0], vec![0xfb], vec![0xf8]]);
    assert_eq!(all.iter().filter(|m| m[..] == [0xf8]).count(), 49);
    assert_eq!(all.last(), Some(&vec![0xfc]));
    Ok(())
}
