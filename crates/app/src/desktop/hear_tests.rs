//! Listening on simulated streams in virtual time. No device is ever opened.
use super::*;
use brotools_engine::{Input, Track};
use cpal::{OutputStreamTimestamp, StreamInstant};
use listen::Intake;
use multitrack::tests::backing;
use stage::Stage;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

const RATE: u32 = 48000;
const BLOCK: usize = 256;
/// The callbacks of the streams now open, and how many were opened.
#[derive(Default)]
struct Hardware {
    output: RefCell<Option<Stage>>,
    input: RefCell<Option<Intake>>,
    opened: Cell<[usize; 2]>,
    fail: Cell<bool>,
}
struct Room {
    studio: Studio,
    ctx: egui::Context,
    hardware: Rc<Hardware>,
    now: Duration,
    _dir: tempfile::TempDir,
}
impl Room {
    /// Music on the first two tracks. Kick takes input 1, Keys inputs 3 and 4.
    fn new() -> Result<Self> {
        let dir = tempfile::tempdir()?;
        backing(dir.path(), RATE, RATE as usize)?;
        let path = dir.path().join("Room.brotools");
        let wav = dir.path().join("Backing.wav");
        let mut doc = Session::stems(&path, &[wav.clone(), wav])?;
        doc.tracks[1].name = "Kick".into();
        let input = |first, stereo| Some(Input { first, stereo });
        doc.tracks[1].input = input(0, false);
        let mut keys = Track::auxiliary("Keys".into());
        keys.routing.auxiliary = false;
        keys.input = input(2, true);
        doc.tracks.push(keys);
        doc.save_new(&path)?;
        let mut studio = Studio::default();
        studio.run(Action::Open(path))?;
        let hardware = Rc::<Hardware>::default();
        let (outs, ins) = (hardware.clone(), hardware.clone());
        let output = move |route: &Route| {
            let (out, stage) = Out::prepare(format!("{:?}", route.device), 2, 0);
            outs.output.replace(Some(stage));
            let [n, other] = outs.opened.get();
            outs.opened.set([n + 1, other]);
            Ok(out)
        };
        let input = move |_: &Want, list: &[Inputs], out: &mut Out| {
            let [other, n] = ins.opened.get();
            ins.opened.set([other, n + 1]);
            if ins.fail.get() {
                return Err("no such input".into());
            }
            let (ear, intake) = Ear::prepare("one".into(), list, 4, RATE, out)?;
            ins.input.replace(Some(intake));
            Ok(ear)
        };
        studio.ears.ports = Some(Ports {
            output: Box::new(output),
            input: Box::new(input),
        });
        Ok(Self {
            studio,
            ctx: egui::Context::default(),
            hardware,
            now: Duration::from_secs(1),
            _dir: dir,
        })
    }
    fn play(&mut self) -> Result<()> {
        self.studio.run(Action::Play)
    }
    fn opened(&self) -> [usize; 2] {
        self.hardware.opened.get()
    }
    fn open(&self) -> [bool; 2] {
        let ears = &self.studio.ears;
        [ears.out.is_some(), ears.ear.is_some()]
    }
    /// A frame of the window, then both callbacks. Input n is n + 1 tenths.
    fn step(&mut self, blocks: usize) -> Vec<f32> {
        let mut out = vec![0f32; 2 * BLOCK];
        for _ in 0..blocks {
            self.studio.poll_playback(&self.ctx);
            if let Some(input) = &mut *self.hardware.input.borrow_mut() {
                let data = [0.1f32, 0.2, 0.3, 0.4].repeat(BLOCK);
                input.push(&data, Instant::now(), Duration::ZERO);
            }
            out.fill(0.);
            if let Some(output) = &mut *self.hardware.output.borrow_mut() {
                let callback = StreamInstant::ZERO + self.now;
                let playback = callback + Duration::from_millis(5);
                let time = OutputStreamTimestamp { callback, playback };
                output.render(&mut out, time, Instant::now());
            }
            self.now += Duration::from_secs_f64(BLOCK as f64 / f64::from(RATE));
        }
        out
    }
    fn press(&mut self, i: usize, how: fn(arm::Reach) -> arm::Press) {
        self.studio.arm(i, how(arm::Reach::One));
    }
    fn level(&self, i: usize) -> [[f32; 2]; 2] {
        self.studio.meters.strips[i].level
    }
}
fn every(out: &[f32], wanted: [f32; 2]) -> bool {
    let near = |f: &[f32; 2]| (0..2).all(|s| (f[s] - wanted[s]).abs() < 1e-6);
    out.as_chunks::<2>().0.iter().all(near)
}

#[test]
fn an_armed_track_hears_its_input_while_stopped() -> Result<()> {
    let mut room = Room::new()?;
    room.step(3);
    assert_eq!(room.opened(), [0; 2]);
    room.press(2, arm::Press::Record);
    let out = room.step(10);
    assert!(every(&out, [0.3, 0.4]), "{:?}", &out[..4]);
    assert_eq!(room.level(2), [[0.3, 0.4]; 2]);
    // Another one opens nothing anew. A fader is followed.
    room.press(1, arm::Press::Record);
    let mut next = room.studio.doc.as_ref().unwrap().tracks[2].clone();
    next.gain = 0.5;
    room.studio.answer(2, tracks::Ask::Mix(Box::new(next)));
    assert!(every(&room.step(10), [0.25, 0.3]));
    assert_eq!(room.opened(), [1; 2]);
    // The last one off closes both streams.
    room.press(1, arm::Press::Record);
    room.press(2, arm::Press::Record);
    room.step(3);
    assert!(every(&room.step(1), [0.; 2]));
    thread::sleep(REST);
    room.step(2);
    assert_eq!(room.open(), [false; 2]);
    Ok(())
}
#[test]
fn an_armed_track_plays_its_recording_unless_in_input_only() -> Result<()> {
    let mut room = Room::new()?;
    room.press(1, arm::Press::Record);
    room.step(5);
    room.play()?;
    let both = room.step(4);
    // Neither stream was opened anew, and both stay for the next stop.
    assert_eq!((room.opened(), room.open()), ([1; 2], [true; 2]));
    assert!(both.iter().any(|x| *x != 0.));
    // The button works while playing, both ways.
    room.studio.doc.as_mut().unwrap().tracks[0].mute = true;
    room.studio.mix();
    room.step(10);
    assert_ne!(room.level(1)[0][0], 0.1);
    room.press(1, arm::Press::Input);
    assert!(every(&room.step(12), [0.1; 2]));
    thread::sleep(REST);
    room.step(80);
    assert_eq!(room.level(1), [[0.1; 2]; 2]);
    room.press(1, arm::Press::Input);
    let out = room.step(12);
    assert!(!every(&out, [0.1; 2]) && out.iter().any(|x| *x != 0.));
    assert_eq!(room.opened(), [1; 2]);
    Ok(())
}
#[test]
fn an_input_in_input_only_goes_on_through_play_and_stop() -> Result<()> {
    let mut room = Room::new()?;
    // Nothing else sounds, so every block has to be the input alone.
    for track in &mut room.studio.doc.as_mut().unwrap().tracks[..1] {
        track.mute = true;
    }
    room.press(1, arm::Press::Input);
    room.step(10);
    for _ in 0..3 {
        room.play()?;
        for _ in 0..5 {
            assert!(every(&room.step(1), [0.1; 2]));
        }
        room.studio.run(Action::Stop)?;
        for _ in 0..5 {
            assert!(every(&room.step(1), [0.1; 2]));
        }
    }
    assert_eq!(room.opened(), [1; 2]);
    // The input closes a while after the button goes out, playback or not.
    room.play()?;
    room.press(1, arm::Press::Input);
    room.step(5);
    thread::sleep(REST);
    room.step(2);
    assert_eq!(room.open(), [true, false]);
    room.studio.run(Action::Stop)?;
    room.step(10);
    room.studio.retiring = None;
    room.step(1);
    assert_eq!(room.open(), [false; 2]);
    Ok(())
}
#[test]
fn a_performer_is_heard_from_before_a_take_until_after_it() -> Result<()> {
    let mut room = Room::new()?;
    for track in &mut room.studio.doc.as_mut().unwrap().tracks[..2] {
        track.mute = true;
    }
    room.press(2, arm::Press::Record);
    room.step(10);
    for count in 1..3 {
        room.studio.record()?;
        for _ in 0..30 {
            assert!(every(&room.step(1), [0.3, 0.4]));
        }
        assert_eq!(room.level(2), [[0.3, 0.4]; 2]);
        room.studio.run(Action::Stop)?;
        let since = Instant::now();
        while room.studio.tape.live.is_some() {
            assert!(since.elapsed() < Duration::from_secs(20));
            assert!(every(&room.step(1), [0.3, 0.4]));
            thread::sleep(Duration::from_millis(1));
        }
        for _ in 0..30 {
            assert!(every(&room.step(1), [0.3, 0.4]));
        }
        let folder = room._dir.path().join("Audio Files");
        assert_eq!(std::fs::read_dir(folder)?.count(), count);
    }
    assert_eq!(room.opened(), [1; 2]);
    Ok(())
}
#[test]
fn every_missing_input_is_named_during_a_take_too() -> Result<()> {
    let mut room = Room::new()?;
    let missing = |first| {
        Some(Input {
            first,
            stereo: false,
        })
    };
    let doc = room.studio.doc.as_mut().unwrap();
    (doc.tracks[0].input, doc.tracks[1].input) = (missing(8), missing(9));
    doc.tracks[0].name = "Bass".into();
    room.press(2, arm::Press::Record);
    room.press(0, arm::Press::Input);
    room.press(1, arm::Press::Input);
    room.studio.record()?;
    room.step(2);
    assert_eq!(
        room.studio.status,
        "Error · Bass is not heard: the default input has no input 9 \
         · Kick is not heard: the default input has no input 10"
    );
    Ok(())
}
#[test]
fn a_pause_lets_armed_tracks_hear_again() -> Result<()> {
    let mut room = Room::new()?;
    room.press(1, arm::Press::Record);
    room.play()?;
    room.step(4);
    room.studio.run(Action::Play)?;
    assert!(room.studio.paused);
    assert!(every(&room.step(12), [0.1; 2]));
    room.studio.run(Action::Play)?;
    assert!(!room.studio.paused);
    assert!(!every(&room.step(12), [0.1; 2]));
    assert_eq!(room.opened(), [1; 2]);
    Ok(())
}
#[test]
fn a_device_that_fails_is_told_once_and_tried_after_a_change() -> Result<()> {
    let mut room = Room::new()?;
    room.hardware.fail.set(true);
    room.press(1, arm::Press::Record);
    room.step(5);
    assert_eq!(room.opened(), [1; 2]);
    let status = &room.studio.status;
    assert_eq!(
        status,
        "Error · inputs are not heard: the default input: no such input"
    );
    assert_eq!(room.open(), [false; 2]);
    room.hardware.fail.set(false);
    room.press(2, arm::Press::Record);
    room.step(5);
    assert_eq!(room.opened(), [2; 2]);
    // Unplugged.
    room.studio.ears.ear.as_ref().unwrap().1.unplug();
    room.step(5);
    assert_eq!(room.opened(), [2; 2]);
    assert_eq!(
        room.studio.status,
        "Error · inputs are not heard: the default input stopped"
    );
    // Plugged in again, and the devices refreshed.
    room.studio.io.scans += 1;
    assert!(every(&room.step(10), [0.4, 0.5]));
    assert_eq!(room.opened(), [3; 2]);
    Ok(())
}
#[test]
fn another_input_or_device_opens_only_what_changed() -> Result<()> {
    let mut room = Room::new()?;
    room.press(1, arm::Press::Record);
    room.step(5);
    let choice = arm::Choice::Input(Some(Input {
        first: 3,
        stereo: false,
    }));
    room.studio.choose_source(1, choice);
    assert!(every(&room.step(12), [0.4; 2]));
    // The open input reaches that one as well.
    assert_eq!(room.opened(), [1; 2]);
    room.studio.io.input = Some("other".into());
    room.step(5);
    // The output is none of its concern, until that changes too.
    assert_eq!(room.opened(), [1, 2]);
    room.studio.io.output = Some("other".into());
    assert!(every(&room.step(12), [0.4; 2]));
    assert_eq!(room.opened(), [2, 3]);
    Ok(())
}
#[test]
fn an_input_the_device_lacks_costs_no_other() -> Result<()> {
    let mut room = Room::new()?;
    room.studio.doc.as_mut().unwrap().tracks[2].input = Some(Input {
        first: 8,
        stereo: false,
    });
    room.press(1, arm::Press::Record);
    room.step(5);
    room.studio.status.clear();
    room.press(2, arm::Press::Input);
    assert!(every(&room.step(10), [0.1; 2]));
    assert_eq!(room.opened(), [1; 2]);
    let status = std::mem::take(&mut room.studio.status);
    assert_eq!(
        status,
        "Error · Keys is not heard: the default input has no input 9"
    );
    // Said once.
    room.step(5);
    assert!(room.studio.status.is_empty());
    Ok(())
}
#[test]
fn a_lost_input_leaves_playback_alone() -> Result<()> {
    let mut room = Room::new()?;
    room.press(2, arm::Press::Record);
    room.step(5);
    room.play()?;
    room.step(5);
    room.studio.ears.unplug();
    let at = room.studio.cursor;
    let out = room.step(5);
    assert!(room.studio.cursor > at && out.iter().any(|x| *x != 0.));
    assert!(room.studio.playback.is_some());
    assert_eq!((room.open(), room.opened()), ([true, false], [1; 2]));
    assert!(room.studio.status.ends_with("the default input stopped"));
    // Found again, while the same playback goes on.
    room.studio.io.scans += 1;
    room.press(2, arm::Press::Input);
    room.studio.doc.as_mut().unwrap().tracks[0].mute = true;
    room.studio.doc.as_mut().unwrap().tracks[1].mute = true;
    room.studio.mix();
    assert!(every(&room.step(12), [0.3, 0.4]));
    assert_eq!(room.opened(), [1, 2]);
    assert!(room.studio.playback.is_some());
    Ok(())
}
#[test]
fn a_failure_names_the_device_it_happened_to() -> Result<()> {
    let mut room = Room::new()?;
    room.press(2, arm::Press::Record);
    room.step(5);
    room.play()?;
    room.step(5);
    // Chosen meanwhile, for the next playback.
    room.studio.io.output = Some("other".into());
    room.step(2);
    room.studio.ears.out.as_ref().unwrap().1.unplug();
    room.step(1);
    let status = &room.studio.status;
    assert!(!status.contains("other"), "{status}");
    // The other one is not to blame, and opens by itself.
    room.studio.retiring = None;
    assert!(every(&room.step(12), [0.3, 0.4]));
    assert_eq!(room.opened()[0], 2);
    Ok(())
}
#[test]
fn a_performer_is_heard_while_loop_takes_find_their_place() -> Result<()> {
    let mut room = Room::new()?;
    for track in &mut room.studio.doc.as_mut().unwrap().tracks[..2] {
        track.mute = true;
    }
    room.press(2, arm::Press::Record);
    room.step(10);
    let mut span = tools::Span::new(2, 0);
    span.extend(2, u64::from(RATE));
    room.studio.span = Some(span);
    room.studio.tape.mode = live::Mode::Loop;
    room.studio.record()?;
    let near = |out: &[f32]| every(out, [0.3, 0.4]);
    for _ in 0..500 {
        assert!(near(&room.step(1)));
    }
    room.studio.run(Action::Stop)?;
    let since = Instant::now();
    while room.studio.tape.live.is_some() {
        assert!(since.elapsed() < Duration::from_secs(20));
        assert!(near(&room.step(1)));
        thread::sleep(Duration::from_millis(1));
    }
    for _ in 0..30 {
        assert!(near(&room.step(1)));
    }
    let tracks = &room.studio.doc.as_ref().unwrap().tracks;
    assert!(tracks.len() > 3, "{}", room.studio.status);
    assert_eq!(room.opened(), [1; 2]);
    Ok(())
}
#[test]
fn an_input_is_heard_through_the_inserts_and_sends_of_its_track() -> Result<()> {
    use brotools_engine::{Send, plugins::Insert};
    let mut room = Room::new()?;
    let doc = room.studio.doc.as_mut().unwrap();
    let mut bus = Track::auxiliary("Verb".into());
    bus.gain = 0.5;
    doc.tracks.push(bus);
    doc.tracks[2].routing.sends = vec![Send {
        bus: "Verb".into(),
        gain: 1.,
        ..Default::default()
    }];
    room.press(2, arm::Press::Record);
    // Once dry, and once through a bus at half its level.
    assert!(every(&room.step(12), [0.45, 0.6]));
    assert_eq!(room.level(3)[1], [0.15, 0.2]);
    // Faders move without new strips, also on the bus.
    let moved = |room: &mut Room, i: usize, gain| {
        let mut next = room.studio.doc.as_ref().unwrap().tracks[i].clone();
        next.gain = gain;
        room.studio.answer(i, tracks::Ask::Mix(Box::new(next)));
    };
    let made = |room: &Room| {
        let sound = room.studio.ears.sound.as_ref().unwrap();
        Arc::as_ptr(&sound.gates).cast::<u8>()
    };
    let first = made(&room);
    moved(&mut room, 3, 0.);
    assert!(every(&room.step(12), [0.3, 0.4]));
    // Another edit does not cost the tail of a reverb either.
    room.studio.ears.stale();
    room.step(5);
    assert_eq!(made(&room), first);
    // A plug-in does.
    room.studio.doc.as_mut().unwrap().tracks[2].inserts = vec![Insert::new("hall")];
    room.studio.ears.stale();
    room.step(40);
    assert_ne!(made(&room), first);
    assert!(!every(&room.step(1), [0.3, 0.4]));
    assert!(room.studio.ears.controls().is_some_and(|c| c[2].len() == 1));
    assert_eq!(room.opened(), [1; 2]);
    Ok(())
}
#[test]
fn strips_that_cannot_be_made_silence_only_what_changed() -> Result<()> {
    use brotools_engine::plugins::Insert;
    let mut room = Room::new()?;
    room.press(1, arm::Press::Input);
    assert!(every(&room.step(12), [0.1; 2]));
    // A plug-in no version of the app has.
    room.studio.doc.as_mut().unwrap().tracks[2].inserts = vec![Insert::new("gone")];
    room.press(2, arm::Press::Input);
    assert!(every(&room.step(12), [0.1; 2]));
    let status = std::mem::take(&mut room.studio.status);
    assert!(status.contains("not heard as they are mixed"), "{status}");
    // Said once, and the one still heard can be turned off and followed.
    room.step(3);
    assert!(room.studio.status.is_empty());
    let mut next = room.studio.doc.as_ref().unwrap().tracks[1].clone();
    next.gain = 0.5;
    room.studio.answer(1, tracks::Ask::Mix(Box::new(next)));
    assert!(every(&room.step(12), [0.05; 2]));
    room.press(1, arm::Press::Input);
    assert!(every(&room.step(12), [0.; 2]));
    // An armed track gives way to its recording all the same.
    room.press(1, arm::Press::Record);
    assert!(every(&room.step(12), [0.05; 2]));
    for track in &mut room.studio.doc.as_mut().unwrap().tracks[..2] {
        track.mute = true;
    }
    // The plug-in is there for playback, but was not for the strips.
    let mut doc = room.studio.doc.clone().unwrap();
    doc.tracks[2].inserts.clear();
    let player = room.studio.player(&doc)?;
    room.studio.playback = Some(room.studio.start(player, None)?);
    room.studio.paused = false;
    assert!(every(&room.step(12), [0.; 2]));
    room.studio.end_playback("Stopped");
    assert!(every(&room.step(12), [0.05; 2]));
    room.press(1, arm::Press::Record);
    assert!(every(&room.step(12), [0.; 2]));
    // Mended, and heard after any fader moves.
    room.studio.doc.as_mut().unwrap().tracks[2].inserts.clear();
    room.step(3);
    thread::sleep(AGAIN);
    assert!(every(&room.step(3), [0.; 2]));
    room.studio.mix();
    assert!(every(&room.step(12), [0.3, 0.4]));
    Ok(())
}
#[test]
fn arming_a_track_again_tries_its_strips_again() -> Result<()> {
    use brotools_engine::plugins::Insert;
    for other in [true, false] {
        let mut room = Room::new()?;
        if other {
            room.press(1, arm::Press::Record);
            room.step(12);
        }
        room.studio.doc.as_mut().unwrap().tracks[2].inserts = vec![Insert::new("gone")];
        room.studio.ears.stale();
        room.press(2, arm::Press::Record);
        room.step(12);
        assert!(room.studio.ears.unmade.is_some());
        // What was missing is back, which nothing tells the app.
        room.press(2, arm::Press::Record);
        room.step(1);
        room.studio.doc.as_mut().unwrap().tracks[2].inserts.clear();
        room.press(2, arm::Press::Record);
        let sum = if other { [0.4, 0.5] } else { [0.3, 0.4] };
        assert!(every(&room.step(12), sum), "{other}");
    }
    Ok(())
}
#[test]
fn an_input_on_a_shared_bus_goes_on_through_play_and_stop() -> Result<()> {
    use brotools_engine::plugins::Insert;
    for insert in [None, Some("signal")] {
        let mut room = Room::new()?;
        let doc = room.studio.doc.as_mut().unwrap();
        let mut bus = Track::auxiliary("Group".into());
        bus.gain = 0.5;
        doc.tracks.push(bus);
        for track in &mut doc.tracks[..3] {
            track.routing.output = Some("Group".into());
        }
        // The backing leads to the bus as well, but is silent.
        for track in &mut doc.tracks[..2] {
            track.gain = 0.;
        }
        room.press(2, arm::Press::Record);
        room.press(2, arm::Press::Input);
        assert!(every(&room.step(12), [0.15, 0.2]));
        if let Some(insert) = insert {
            let doc = room.studio.doc.as_mut().unwrap();
            doc.tracks[3].inserts = vec![Insert::new(insert)];
            room.studio.ears.stale();
            room.step(12);
        }
        let loudest = |out: Vec<f32>| out.iter().fold(0f32, |a, x| a.max(x.abs()));
        let alone = (0..40).map(|_| loudest(room.step(1))).fold(0., f32::max);
        for take in [false, true, false] {
            match take {
                true => room.studio.record()?,
                false => room.play()?,
            }
            // The generator on the bus sounds once, but for the few
            // milliseconds in which one bus gives way to the other.
            let check = |out: Vec<f32>, most: f32| match insert {
                None => assert!(every(&out, [0.15, 0.2]), "{:?}", &out[..4]),
                Some(_) => assert!(loudest(out) < alone * most),
            };
            check(room.step(1), 2.05);
            // To the end of the session and past it, for the take.
            for _ in 0..if take { 220 } else { 30 } {
                check(room.step(1), 1.05);
            }
            room.studio.run(Action::Stop)?;
            let since = Instant::now();
            while room.studio.tape.live.is_some() {
                assert!(since.elapsed() < Duration::from_secs(20));
                check(room.step(1), 2.05);
                thread::sleep(Duration::from_millis(1));
            }
            check(room.step(1), 2.05);
            for _ in 0..30 {
                check(room.step(1), 1.05);
            }
        }
        assert_eq!(room.opened(), [1; 2]);
    }
    Ok(())
}
#[test]
fn a_channel_never_asked_for_is_tried() -> Result<()> {
    let mut room = Room::new()?;
    let set = |room: &mut Room, first| {
        room.studio.doc.as_mut().unwrap().tracks[2].input = Some(Input {
            first,
            stereo: false,
        });
        room.step(5);
        room.opened()[1]
    };
    room.press(1, arm::Press::Record);
    assert_eq!(set(&mut room, 8), 1);
    // The simulated input has four, so this one is new to it.
    assert_eq!(set(&mut room, 5), 2);
    assert_eq!([set(&mut room, 5), set(&mut room, 3)], [2, 2]);
    Ok(())
}
#[test]
fn an_input_follows_its_vca_and_the_folder_around_it() -> Result<()> {
    use brotools_engine::Group;
    let mut room = Room::new()?;
    let doc = room.studio.doc.as_mut().unwrap();
    let folder = doc.add_folder("Folder", 3, false)?;
    doc.tracks[2].props.within = doc.tracks[folder].props.folder.map(|f| f.id);
    doc.add_vca("VCA", 4)?;
    let at = |doc: &Session, name: &str| doc.tracks.iter().position(|t| t.name == name).unwrap();
    let [keys, folder, vca] = ["Keys", "Folder", "VCA"].map(|n| at(doc, n));
    let members = [keys].into_iter().collect();
    doc.put_group(Group::new(1, "Band"), &members, Some(vca), false)?;
    doc.tracks[vca].gain = 0.5;
    room.studio.ears.stale();
    room.press(keys, arm::Press::Input);
    assert!(every(&room.step(12), [0.15, 0.2]));
    let turn = |room: &mut Room, i: usize, change: fn(&mut Track)| {
        let mut next = room.studio.doc.as_ref().unwrap().tracks[i].clone();
        change(&mut next);
        room.studio.answer(i, tracks::Ask::Mix(Box::new(next)));
        room.step(12)
    };
    assert!(every(
        &turn(&mut room, vca, |t| t.gain = 0.25),
        [0.075, 0.1]
    ));
    // Automation moves recordings only, also where it is louder than a lane allows.
    let doc = room.studio.doc.as_mut().unwrap();
    for i in [keys, vca] {
        let point = serde_json::json!([{"frame": 0, "gain": 4.0}]);
        doc.tracks[i].gain_points = serde_json::from_value(point)?;
    }
    assert!(doc.heard()?.tracks[keys].gain > 0.25);
    room.studio.mix();
    assert!(every(&room.step(12), [0.075, 0.1]));
    room.studio.ears.stale();
    assert!(every(&room.step(12), [0.075, 0.1]));
    assert!(every(&turn(&mut room, folder, |t| t.mute = true), [0.; 2]));
    assert!(every(
        &turn(&mut room, folder, |t| t.mute = false),
        [0.075, 0.1]
    ));
    Ok(())
}
#[test]
fn a_track_that_plays_drives_the_plug_ins_of_an_input() -> Result<()> {
    let mut room = Room::new()?;
    let doc = room.studio.doc.as_mut().unwrap();
    // Keys are ducked by the music, which nobody hears of itself.
    let mut comp = brotools_engine::plugins::Insert::new("comp");
    let spec = brotools_engine::plugins::spec("comp").unwrap();
    for (id, value) in [("threshold", -60.), ("ratio", 10.)] {
        let param = spec.params.iter().find(|p| p.id == id).unwrap();
        comp.set(param, value);
    }
    comp.key = Some("Backing".into());
    doc.tracks[2].inserts = vec![comp];
    doc.tracks[0].gain = 0.;
    doc.tracks[1].mute = true;
    room.press(2, arm::Press::Input);
    assert!(every(&room.step(12), [0.3, 0.4]));
    room.play()?;
    let ducked = room.step(40);
    let left = ducked.iter().step_by(2).fold(0., |a: f32, x| a.max(*x));
    assert!(left > 0. && left < 0.25, "{left}");
    // It comes back once the music has stopped, and nothing opened anew.
    room.studio.run(Action::Stop)?;
    let out = room.step(400);
    assert!((out[0] - 0.3).abs() < 0.01, "{}", out[0]);
    assert_eq!(room.opened(), [1, 1]);
    // During a take on the track as well.
    room.press(2, arm::Press::Input);
    room.press(2, arm::Press::Record);
    room.step(12);
    room.studio.record()?;
    let ducked = room.step(40);
    let left = ducked.iter().step_by(2).fold(0., |a: f32, x| a.max(*x));
    assert!(left > 0. && left < 0.25, "{left}");
    Ok(())
}
fn nudge(room: &mut Room, by: u32, later: bool) {
    let by = nudge::Value::Samples(by);
    room.studio.nudge_selection(nudge::What::Clips, later, by);
}
fn starts(room: &Room) -> u64 {
    room.studio.doc.as_ref().unwrap().tracks[0].clips[0].start
}
#[test]
fn a_nudge_lets_the_session_play_on() -> Result<()> {
    let mut room = Room::new()?;
    room.press(1, arm::Press::Record);
    room.studio.pick_clip(0, 0);
    // As many steps as can be undone, and more.
    for i in 0..132 {
        nudge(&mut room, 10, i % 2 == 0);
    }
    room.play()?;
    room.step(20);
    // Punching was turned on since. A nudge starts no recording.
    room.studio.tape.mode = live::Mode::Quick;
    let before = room.studio.cursor;
    assert!(before > 0);
    nudge(&mut room, 100, true);
    assert_eq!(starts(&room), 100);
    assert!(room.studio.playback.is_some() && !room.studio.paused);
    assert!(room.studio.tape.live.is_none());
    assert!(room.studio.cursor >= before);
    room.step(20);
    assert!(room.studio.cursor > before);
    // The same for a locked clip, once the user allows it.
    room.studio.action(edits::Command::EditLock.into());
    assert!(room.studio.playback.is_none());
    room.studio.tape.mode = live::Mode::Normal;
    room.play()?;
    room.step(10);
    nudge(&mut room, 100, true);
    assert_eq!(starts(&room), 100);
    let Some(edit_dialogs::Dialog::Locked(edit)) = room.studio.editing.dialog.take() else {
        panic!("{}", room.studio.status);
    };
    room.step(10);
    let before = room.studio.cursor;
    room.studio.allow(*edit);
    assert_eq!(starts(&room), 200);
    assert!(room.studio.playback.is_some());
    assert!(room.studio.cursor >= before);
    // One that is paused stays where it is, and does not go on.
    room.play()?;
    assert!(room.studio.paused);
    room.studio.action(edits::Command::EditLock.into());
    nudge(&mut room, 100, true);
    assert_eq!(starts(&room), 300);
    assert!(room.studio.playback.is_none());
    Ok(())
}
#[test]
fn playback_stops_where_a_nudge_ends_the_session() -> Result<()> {
    let mut room = Room::new()?;
    room.studio.span = Some(tools::Span::over(0..=1, &(0..RATE.into())));
    nudge(&mut room, 20_000, true);
    assert_eq!(room.studio.end, 68_000);
    room.studio.run(Action::Seek(60_000))?;
    room.play()?;
    room.step(2);
    nudge(&mut room, 20_000, false);
    assert_eq!(room.studio.end, 48_000);
    assert!(room.studio.playback.is_none());
    assert_eq!(room.studio.cursor, 48_000);
    Ok(())
}
/// The window learns of the end only later.
#[test]
fn a_nudge_right_after_the_end_leaves_the_cursor_there() -> Result<()> {
    let mut room = Room::new()?;
    room.studio.pick_clip(0, 0);
    room.studio.run(Action::Seek(46_000))?;
    room.play()?;
    let over = |s: &Studio| {
        s.playback
            .as_ref()
            .is_none_or(|p| p.ctrl.done.load(Relaxed))
    };
    for _ in 0..200 {
        if !over(&room.studio) {
            room.step(1);
        }
    }
    assert!(room.studio.playback.is_some() && over(&room.studio));
    nudge(&mut room, 100, true);
    assert_eq!(room.studio.end, 48_100);
    assert!(room.studio.playback.is_none());
    assert_eq!(room.studio.cursor, 48_000);
    Ok(())
}
