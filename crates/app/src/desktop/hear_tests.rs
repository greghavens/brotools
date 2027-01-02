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
pub(in crate::desktop) struct Room {
    pub studio: Studio,
    ctx: egui::Context,
    hardware: Rc<Hardware>,
    now: Duration,
    _dir: tempfile::TempDir,
}
impl Room {
    /// Music on the first two tracks. Kick takes input 1, Keys inputs 3 and 4.
    pub fn new() -> Result<Self> {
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
    pub fn play(&mut self) -> Result<()> {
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
    pub fn step(&mut self, blocks: usize) -> Vec<f32> {
        let mut out = vec![0f32; 2 * BLOCK];
        for _ in 0..blocks {
            self.studio.poll_playback(&self.ctx);
            out = self.stall(1);
        }
        out
    }
    /// The callbacks go on while the window hangs. Returns the last block.
    pub fn stall(&mut self, blocks: usize) -> Vec<f32> {
        let mut out = vec![0f32; 2 * BLOCK];
        for _ in 0..blocks {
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
    /// Both callbacks at a moment that is told, as an interface with one converter has
    /// them. What goes out then is heard 5 ms later.
    pub fn block_at(&mut self, at: Instant, data: &[f32]) -> Vec<f32> {
        let mut out = vec![0f32; data.len() / 2];
        if let Some(input) = &mut *self.hardware.input.borrow_mut() {
            input.push(data, at, Duration::ZERO);
        }
        if let Some(output) = &mut *self.hardware.output.borrow_mut() {
            let callback = StreamInstant::ZERO + self.now;
            let playback = callback + Duration::from_millis(5);
            output.render(&mut out, OutputStreamTimestamp { callback, playback }, at);
        }
        self.now += Duration::from_secs_f64(out.len() as f64 / 2. / f64::from(RATE));
        out
    }
    /// The next seek is followed by a block at once, whatever else belongs to it.
    pub fn play_into_seek(&self) {
        SOUGHT.set(Some(self.block()));
    }
    /// The next take is followed by one before its levels are set.
    pub fn play_into_take(&self) {
        TAKEN.set(Some(self.block()));
    }
    /// The next frame of the window is followed by so many at once, before it
    /// has looked at anything but the cursor.
    pub fn play_into_look(&mut self, blocks: u32) {
        let each = Duration::from_secs_f64(BLOCK as f64 / f64::from(RATE));
        let mut all = Vec::new();
        for _ in 0..blocks {
            all.push(self.block());
            self.now += each;
        }
        let hardware = self.hardware.clone();
        LOOKED.set(Some(Box::new(move || {
            for block in all {
                if let Some(input) = &mut *hardware.input.borrow_mut() {
                    let data = [0.1f32, 0.2, 0.3, 0.4].repeat(BLOCK);
                    input.push(&data, Instant::now(), Duration::ZERO);
                }
                block();
            }
        })));
    }
    fn block(&self) -> Box<dyn FnOnce()> {
        let (hardware, callback) = (self.hardware.clone(), StreamInstant::ZERO + self.now);
        Box::new(move || {
            let playback = callback + Duration::from_millis(5);
            let time = OutputStreamTimestamp { callback, playback };
            let mut output = hardware.output.borrow_mut();
            let output = output.as_mut().unwrap();
            output.render(&mut [0f32; 2 * BLOCK], time, Instant::now());
        })
    }
    pub fn press(&mut self, i: usize, how: fn(arm::Reach) -> arm::Press) {
        self.studio.arm(i, how(arm::Reach::One));
    }
    pub fn level(&self, i: usize) -> [[f32; 2]; 2] {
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

    // With no playback mixer, live input alone drives the activity meter.
    let mut room = Room::new()?;
    room.studio.command(edits::Command::Saturation(
        brotools_engine::saturation::Master {
            enabled: true,
            drive: -100,
            ..Default::default()
        },
    ))?;
    room.press(2, arm::Press::Record);
    let colored = room.step(10);
    let change = ((0.3 - colored[0]).abs() + (0.4 - colored[1]).abs()) * 0.5;
    assert!(change > 0.);
    assert!((room.studio.meters.strips[2].saturation - change).abs() < 1e-5);
    room.press(2, arm::Press::Record);
    room.step(12);
    assert_eq!(room.studio.meters.strips[2].saturation, 0.);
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
fn input_only_comes_back_with_the_session_and_is_no_edit() -> Result<()> {
    let mut room = Room::new()?;
    for track in &mut room.studio.doc.as_mut().unwrap().tracks[..2] {
        track.mute = true;
    }
    room.studio.run(Action::Save(false))?;
    room.press(2, arm::Press::Input);
    room.step(1);
    assert!(room.studio.dirty() && room.studio.history.done() == 0);
    room.studio.run(Action::Save(false))?;
    assert!(!room.studio.dirty());
    // Only the file knows of it now.
    room.studio.arm = Default::default();
    room.studio.run(Action::Open(room.studio.path.clone()))?;
    assert!(room.studio.status.ends_with("Input Monitor is on: Keys"));
    assert!(room.studio.arm.only().contains(&2) && !room.studio.dirty());
    room.step(10);
    assert!(every(&room.step(1), [0.3, 0.4]));
    room.play()?;
    room.step(2);
    assert!(every(&room.step(1), [0.3, 0.4]));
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
    room.studio.run(Action::Pause)?;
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
fn an_input_of_another_device_comes_in_from_silence() -> Result<()> {
    let mut room = Room::new()?;
    room.press(1, arm::Press::Record);
    room.step(12);
    room.studio.io.input = Some("other".into());
    let out = (0..20).flat_map(|_| room.step(1)).collect::<Vec<_>>();
    assert_eq!(room.opened(), [1, 2]);
    let left = out.iter().step_by(2).copied().collect::<Vec<_>>();
    assert_eq!(left.last(), Some(&0.1));
    assert!(left.iter().any(|x| *x < 0.002));
    assert!(left.windows(2).all(|w| w[1] - w[0] < 0.002));
    Ok(())
}
#[test]
fn an_input_behind_a_long_delay_comes_in_from_silence() -> Result<()> {
    use brotools_engine::plugins::Insert;
    for (beside, force) in [(false, true), (true, true), (true, false)] {
        let mut room = Room::new()?;
        if force {
            room.press(2, arm::Press::Timing);
        }
        room.press(2, arm::Press::Record);
        room.step(12);
        let doc = room.studio.doc.as_mut().unwrap();
        // Together they take longer than any fade.
        doc.tracks[1].inserts = vec![Insert::new("limiter"); 8];
        room.studio.ears.stale();
        room.press(1, arm::Press::Record);
        if !beside {
            room.press(2, arm::Press::Record);
        }
        let out = (0..60).flat_map(|_| room.step(1)).collect::<Vec<_>>();
        let sound = room.studio.ears.sound.as_ref().unwrap();
        assert_eq!(sound.kept.1.contains(&2), beside);
        let left = out.iter().step_by(2).copied().collect::<Vec<_>>();
        let wanted = if beside { 0.4 } else { 0.1 };
        assert!((left.last().unwrap() - wanted).abs() < 1e-3);
        assert_eq!(left.iter().any(|x| *x < 0.002), force);
        let steps = left.windows(2).map(|w| (w[1] - w[0]).abs());
        // Its gate and the change may fade it at the same time.
        assert!(steps.fold(0., f32::max) < 0.004, "{beside}");
    }
    Ok(())
}
#[test]
fn a_mute_that_comes_with_other_changes_is_as_fast_as_ever() -> Result<()> {
    use brotools_engine::plugins::Insert;
    // Blocks until it is silent, with nothing else, with strips that are made
    // for it, with some that cannot be made, with some that have to wait, and
    // with others that were sent just before and are not heard yet.
    let run = |how: usize| -> Result<usize> {
        let mut room = Room::new()?;
        room.press(1, arm::Press::Record);
        room.step(12);
        let doc = room.studio.doc.as_mut().unwrap();
        if how == 3 {
            for n in 1..3 {
                let doc = room.studio.doc.as_mut().unwrap();
                doc.tracks[1].inserts = vec![Insert::new("trim"); n];
                room.studio.ears.stale();
                room.studio.poll_playback(&room.ctx.clone());
            }
        } else if how == 1 || how == 2 {
            let name = ["limiter", "gone"][how - 1];
            doc.tracks[1].inserts = vec![Insert::new(name); 8];
        }
        if how == 4 {
            let doc = room.studio.doc.as_mut().unwrap();
            doc.tracks[1].inserts = vec![Insert::new("limiter"); 7];
            room.studio.ears.stale();
            room.studio.poll_playback(&room.ctx.clone());
        }
        let doc = room.studio.doc.as_mut().unwrap();
        if how > 2 {
            doc.tracks[1].inserts = vec![Insert::new("limiter"); 8];
        }
        doc.tracks[1].mute = true;
        match how {
            0 => room.studio.mix(),
            _ => room.studio.ears.stale(),
        }
        room.studio.poll_playback(&room.ctx.clone());
        assert_eq!(room.studio.ears.unmade.is_some(), how == 2);
        assert_eq!(
            room.studio.ears.sound.as_ref().unwrap().stale,
            how == 2 || how == 3
        );
        let sounds = |r: &mut Room| r.stall(1).iter().any(|x| *x != 0.);
        let blocks = (0..60).take_while(|_| sounds(&mut room)).count();
        assert!((0..60).all(|_| !sounds(&mut room)), "{how}");
        Ok(blocks)
    };
    let alone = run(0)?;
    for how in 1..5 {
        assert!(run(how)? <= alone, "{how}");
    }
    Ok(())
}
/// The strip of a bus does not fit any more, as it has fewer sends or another kind of
/// pan, and a new one cannot be made. It follows the fader all the same.
#[test]
fn a_fader_that_comes_with_other_changes_is_as_fast_as_ever() -> Result<()> {
    use brotools_engine::{Pan, plugins::Insert};
    let run = |how: usize| -> Result<usize> {
        let mut room = Room::new()?;
        let doc = room.studio.doc.as_mut().unwrap();
        doc.tracks[1].routing.output = Some("Group".into());
        let mut group = Track::auxiliary("Group".into());
        group.routing.sends = vec![brotools_engine::Send {
            bus: "Hall".into(),
            gain: 1.,
            ..Default::default()
        }];
        doc.tracks.push(group);
        doc.tracks.push(Track::auxiliary("Hall".into()));
        room.press(1, arm::Press::Record);
        assert!(every(&room.step(12), [0.2; 2]));
        let group = &mut room.studio.doc.as_mut().unwrap().tracks[3];
        match how {
            1 => group.routing.sends.clear(),
            2 => {
                group.pan = Some(Pan {
                    left: -1.,
                    right: Some(1.),
                    center: 0.,
                });
            }
            _ => {}
        }
        if how > 0 {
            group.inserts = vec![Insert::new("gone")];
            room.studio.ears.stale();
            assert!(every(&room.step(12), [0.2; 2]));
            assert!(room.studio.ears.unmade.is_some());
        }
        room.studio.doc.as_mut().unwrap().tracks[3].gain = 0.;
        room.studio.mix();
        let sounds = |r: &mut Room| r.step(1).iter().any(|x| *x != 0.);
        Ok((0..60).take_while(|_| sounds(&mut room)).count())
    };
    let alone = run(0)?;
    for how in 1..3 {
        assert_eq!(run(how)?, alone, "{how}");
    }
    Ok(())
}
/// The strip of a bus does not fit any more and a new one cannot be made, so the
/// old one has to do.
#[test]
fn a_bus_that_is_muted_with_other_changes_leaves_the_headphones_alone() -> Result<()> {
    use brotools_engine::{Pan, plugins::Insert};
    // Its sends go on, unless they are taken away too, go elsewhere or
    // leave behind the fader.
    for (how, left) in [0.1, 0., 0., 0., 0.].into_iter().enumerate() {
        let mut room = Room::new()?;
        let doc = room.studio.doc.as_mut().unwrap();
        doc.tracks[1].routing.output = Some("Group".into());
        let mut group = Track::auxiliary("Group".into());
        group.routing.sends = vec![brotools_engine::Send {
            bus: "Phones".into(),
            gain: 1.,
            pre_fader: true,
            ..Default::default()
        }];
        doc.tracks.push(group);
        doc.tracks.push(Track::auxiliary("Phones".into()));
        doc.tracks.push(Track::auxiliary("Other".into()));
        room.press(1, arm::Press::Record);
        assert!(every(&room.step(12), [0.2; 2]));
        let group = &mut room.studio.doc.as_mut().unwrap().tracks[3];
        assert_eq!(group.name, "Group");
        group.pan = Some(Pan {
            left: -1.,
            right: Some(1.),
            center: 0.,
        });
        group.inserts = vec![Insert::new("gone")];
        group.mute = true;
        match how {
            0 => {}
            1 => group.props.inactive = true,
            2 => group.routing.sends.clear(),
            3 => group.routing.sends[0].bus = "Other".into(),
            _ => group.routing.sends[0].pre_fader = false,
        }
        room.studio.ears.stale();
        let heard = room.step(12);
        // What is inactive has no plug-ins that could be missing.
        assert_eq!(room.studio.ears.unmade.is_some(), how != 1);
        assert!(every(&heard, [left; 2]), "{how}: {:?}", &heard[..2]);
        assert!(every(&room.step(60), [left; 2]), "{how}");
    }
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
fn an_input_and_an_output_that_are_missing_are_both_named() -> Result<()> {
    let mut room = Room::new()?;
    let doc = room.studio.doc.as_mut().unwrap();
    doc.tracks[2].input = Some(Input {
        first: 8,
        stereo: false,
    });
    doc.outputs = vec![output_at("Phones", 2)];
    room.press(2, arm::Press::Input);
    room.step(10);
    assert!(room.studio.status.contains("Keys is not heard"));
    let told = room.studio.silent_outputs();
    assert!(told.is_some_and(|t| t.contains("Phones is not heard")));
    Ok(())
}
#[test]
fn a_missing_output_is_told_again_under_its_new_name() -> Result<()> {
    let mut room = Room::new()?;
    room.studio.doc.as_mut().unwrap().outputs = vec![output_at("Phones", 2)];
    assert_eq!(room.studio.silent_outputs(), None);
    room.press(2, arm::Press::Input);
    room.step(10);
    let opened = room.opened();
    // The input stays open. Whatever the status says stays as it is.
    room.studio.status = "Error · something else".into();
    for name in ["Phones", "Cans"] {
        room.studio.doc.as_mut().unwrap().outputs = vec![output_at(name, 2)];
        room.step(5);
        let told = room.studio.silent_outputs().unwrap();
        assert!(told.starts_with(&format!("{name} is not heard")), "{told}");
    }
    assert_eq!(room.studio.status, "Error · something else");
    assert_eq!(room.opened(), opened);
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
    assert!(room.studio.ears.controls(2).is_some_and(|c| c.len() == 1));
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
    room.studio.playback = Some(room.studio.start_after(player, None, Default::default())?);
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
#[test]
fn an_input_is_keyed_where_the_mute_of_the_music_is_open() -> Result<()> {
    use brotools_engine::MutePoint;
    let mut room = Room::new()?;
    let doc = room.studio.doc.as_mut().unwrap();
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
    let point = |frame, mute| MutePoint { frame, mute };
    doc.tracks[0].mute_points = vec![point(0, true)].into();
    room.press(2, arm::Press::Input);
    room.step(12);
    room.play()?;
    assert!(every(&room.step(40), [0.3, 0.4]));
    // What keys hear changes over while it plays.
    room.studio.doc.as_mut().unwrap().tracks[0].mute_points = Default::default();
    room.studio.mix();
    assert!(room.studio.playback.is_some());
    let ducked = room.step(40);
    let left = ducked.iter().step_by(2).fold(0., |a: f32, x| a.max(*x));
    assert!(left > 0. && left < 0.25, "{left}");
    // Any other change of the mix lets it go on.
    room.studio.doc.as_mut().unwrap().tracks[2].gain = 0.5;
    room.studio.mix();
    assert!(room.studio.playback.is_some());
    Ok(())
}
#[test]
fn an_input_follows_the_mute_button_and_not_its_moves() -> Result<()> {
    use brotools_engine::MutePoint;
    for button in [false, true] {
        let mut room = Room::new()?;
        let doc = room.studio.doc.as_mut().unwrap();
        doc.tracks[2].mute = button;
        let point = |frame, mute| MutePoint { frame, mute };
        doc.tracks[2].mute_points = vec![point(0, !button), point(1_000, button)].into();
        let wanted = if button { [0.; 2] } else { [0.3, 0.4] };
        room.press(2, arm::Press::Input);
        assert!(every(&room.step(12), wanted), "{button}");
        // The levels that are set later are the same ones.
        room.studio.mix();
        assert!(every(&room.step(12), wanted), "{button}");
    }
    Ok(())
}
fn nudge(room: &mut Room, by: u32, later: bool) {
    let by = nudge::Value::Samples(by);
    room.studio.nudge_selection(nudge::What::Clips, later, by);
}
/// Moves the clip, which another player has to take over for.
fn nudge_clip(room: &mut Room) {
    let old = room.studio.playback.as_ref().unwrap().ctrl.clone();
    let from = starts(room);
    room.studio.pick_clip(0, 0);
    nudge(room, 100, true);
    assert_eq!(starts(room), from + 100);
    let new = &room.studio.playback.as_ref().unwrap().ctrl;
    assert!(!Arc::ptr_eq(&old, new));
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
    room.studio.run(Action::Pause)?;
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
fn a_nudge_right_after_the_end_leaves_the_cursor_to_the_setting() -> Result<()> {
    for (follows, there) in [(false, 46_000), (true, 48_000)] {
        let mut room = Room::new()?;
        room.studio.preferences.follows = follows;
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
        assert_eq!(room.studio.cursor, there);
    }
    Ok(())
}
/// Selects this on Kick, with so much to play before and after.
fn rolled(room: &mut Room, range: std::ops::Range<u64>, amounts: [u64; 2]) {
    let studio = &mut room.studio;
    studio.span = Some(tools::Span::over(1..=1, &range));
    studio.cursor = range.start;
    studio.rolls.amounts = amounts;
    studio.rolls.on = amounts.map(|n| n > 0);
}
/// What is heard over so many blocks.
fn heard(room: &mut Room, blocks: usize) -> Vec<[f32; 2]> {
    let all = (0..blocks).flat_map(|_| room.step(1));
    all.collect::<Vec<_>>().as_chunks::<2>().0.to_vec()
}
/// Ends a take without keeping it.
fn cancel(room: &mut Room) -> Result<()> {
    room.studio.run(Action::Cancel)?;
    let since = Instant::now();
    while room.studio.tape.live.is_some() {
        assert!(since.elapsed() < Duration::from_secs(20));
        room.step(1);
        thread::sleep(Duration::from_millis(1));
    }
    Ok(())
}
#[test]
fn a_recording_is_heard_around_its_take_and_the_input_within() -> Result<()> {
    use brotools_engine::plugins::Insert;
    let near = |a: f32, b: f32| (a - b).abs() < 1e-5;
    // A plug-in that waits, on the armed track or beside it.
    for (looped, waits) in [
        (false, None),
        (true, None),
        (false, Some(1)),
        (false, Some(0)),
    ] {
        let mut room = Room::new()?;
        let (music, _) = backing(tempfile::tempdir()?.path(), RATE, RATE as usize)?;
        let doc = room.studio.doc.as_mut().unwrap();
        doc.tracks[0].mute = true;
        doc.tracks[1].gain = 0.5;
        if let Some(i) = waits {
            let mut gate = Insert::new("gate");
            // It lets everything through.
            gate.params
                .extend([("look_ahead".into(), 1.), ("range".into(), 0.)]);
            doc.tracks[i].inserts = vec![gate];
        }
        let player = doc.metered(&room.studio.path, &mut MediaPool::default())?;
        let late = player.latency();
        assert_eq!(late > 0, waits.is_some());
        room.press(1, arm::Press::Record);
        room.step(10);
        // A loop needs a second.
        let range = if looped { 4000..52_000 } else { 6000..9000 };
        let from = range.start as usize - 3001;
        if looped {
            room.studio.tape.mode = live::Mode::Loop;
        }
        rolled(&mut room, range, [3001, 2000]);
        room.studio.record()?;
        assert_eq!(room.studio.transport_status, "Pre-roll");
        assert!(!room.studio.tape.live.as_ref().unwrap().records_now());
        let out = heard(&mut room, if looped { 220 } else { 34 });
        // From here on by the timeline.
        let out = &out[late..];
        let old = |n: usize| [0, 1].map(|s| music[from + n][s] * 0.5);
        let is = |n: usize, level: f32, with: [f32; 2]| {
            let same = (0..2).all(|s| near(out[n][s], 0.05 * level + with[s]));
            assert!(same, "{looped} {waits:?} {n}: {:?}", out[n]);
        };
        (240..3001).for_each(|n| is(n, 0., old(n)));
        // The input opens on the first frame of the take, and closes on the
        // last one.
        (0..240).for_each(|n| is(3001 + n, (n + 1) as f32 / 240., [0.; 2]));
        if looped {
            // No later pass has anything before it.
            (3241..out.len()).for_each(|n| is(n, 1., [0.; 2]));
        } else {
            (3241..6001).for_each(|n| is(n, 1., [0.; 2]));
            (0..240).for_each(|n| is(6001 + n, 1. - (n + 1) as f32 / 240., old(6001 + n)));
            (6241..7761).for_each(|n| is(n, 0., old(n)));
            // Nothing of what follows the post-roll is heard.
            let last = |n: usize| old(n).map(|x| x * (8001 - n) as f32 / 240.);
            (7761..8001).for_each(|n| is(n, 0., last(n)));
            (8001..8300).for_each(|n| is(n, 0., [0.; 2]));
        }
        cancel(&mut room)?;
    }
    Ok(())
}
#[test]
fn input_only_opens_the_input_around_a_take_too() -> Result<()> {
    let mut room = Room::new()?;
    room.studio.doc.as_mut().unwrap().tracks[0].mute = true;
    room.press(1, arm::Press::Record);
    room.press(1, arm::Press::Input);
    room.step(10);
    rolled(&mut room, 30_000..40_000, [25_000, 0]);
    room.studio.record()?;
    for _ in 0..10 {
        assert!(every(&room.step(1), [0.1; 2]));
    }
    // The button works on the way, both ways.
    room.press(1, arm::Press::Input);
    room.step(12);
    assert!(!every(&room.step(1), [0.1; 2]));
    room.press(1, arm::Press::Input);
    room.step(12);
    assert!(every(&room.step(1), [0.1; 2]));
    assert_eq!(room.studio.transport_status, "Pre-roll");
    cancel(&mut room)
}
#[test]
fn a_tone_on_an_armed_track_sounds_once_around_a_take() -> Result<()> {
    let mut room = Room::new()?;
    let doc = room.studio.doc.as_mut().unwrap();
    doc.tracks[0].mute = true;
    doc.tracks[1].clips.clear();
    let mut tone = brotools_engine::plugins::Insert::new("signal");
    // Whole periods in each block, so that two of them would add up.
    tone.params.insert("freq".into(), 750.);
    doc.tracks[1].inserts = vec![tone];
    room.studio.end = 48_000;
    room.press(1, arm::Press::Record);
    room.step(20);
    let loudest = |all: &[[f32; 2]]| all.iter().fold(0f32, |most, f| most.max(f[0].abs()));
    let alone = loudest(&heard(&mut room, 9));
    assert!(alone > 0.);
    rolled(&mut room, 20_000..30_000, [15_000, 0]);
    room.studio.record()?;
    room.step(4);
    let both = loudest(&heard(&mut room, 20));
    assert_eq!(room.studio.transport_status, "Pre-roll");
    assert!((both - alone).abs() < 0.01 * alone, "{both} {alone}");
    cancel(&mut room)
}
#[test]
fn a_short_pre_roll_and_a_short_take_still_change_smoothly() -> Result<()> {
    let mut room = Room::new()?;
    let (music, _) = backing(tempfile::tempdir()?.path(), RATE, RATE as usize)?;
    let doc = room.studio.doc.as_mut().unwrap();
    doc.tracks[0].mute = true;
    room.press(1, arm::Press::Record);
    room.step(10);
    rolled(&mut room, 6000..6024, [120, 2000]);
    room.studio.record()?;
    let out = heard(&mut room, 8);
    let input = |n: usize| match n {
        0..120 => 1. - (n + 1) as f32 / 120.,
        120..144 => (n - 119) as f32 / 240.,
        144..384 => 0.1 * (1. - (n - 143) as f32 / 240.),
        _ => 0.,
    };
    for (n, frame) in out.iter().enumerate().take(400) {
        let old = if (120..144).contains(&n) { 0. } else { 1. };
        for (x, music) in frame.iter().zip(music[5880 + n]) {
            let wanted = music * old + 0.1 * input(n);
            assert!((x - wanted).abs() < 1e-5, "{n}: {x} {wanted}");
        }
    }
    cancel(&mut room)
}
#[test]
fn a_generator_that_waits_keeps_its_place_around_a_take() -> Result<()> {
    use brotools_engine::plugins::Insert;
    let mut room = Room::new()?;
    let (music, _) = backing(tempfile::tempdir()?.path(), RATE, RATE as usize)?;
    let doc = room.studio.doc.as_mut().unwrap();
    doc.tracks[0].mute = true;
    let mut tone = Insert::new("signal");
    tone.bypass = true;
    // Four whole periods a block, so that two generators always add up.
    tone.params.insert("freq".into(), 750.);
    let mut trim = Insert::new("trim");
    trim.params.insert("gain".into(), -20.);
    doc.tracks[1].inserts = vec![tone, trim];
    room.press(1, arm::Press::Record);
    room.step(10);
    rolled(&mut room, 40_000..41_000, [39_000, 0]);
    room.studio.record()?;
    room.step(20);
    let near = |room: &mut Room, level: f32| {
        let from = room.studio.playback.as_ref().unwrap().ctrl.cursor() as usize;
        let out = heard(room, 1);
        let off = |(x, y): (&[f32; 2], &[f32; 2])| (x[0] - y[0] * level).abs() > 1e-3;
        assert!(!out.iter().zip(&music[from..]).any(off), "{level}");
    };
    near(&mut room, 0.1);
    // Its gain is found behind the generator, and so is the generator.
    let set = |room: &mut Room, change: fn(&mut Track)| {
        change(&mut room.studio.doc.as_mut().unwrap().tracks[1]);
        room.studio.update_inserts();
        room.step(40);
    };
    set(&mut room, |t| t.inserts[1].params.clear());
    near(&mut room, 1.);
    let loudest = |all: Vec<[f32; 2]>| all.iter().fold(0f32, |most, f| most.max(f[0].abs()));
    set(&mut room, |t| t.inserts[0].bypass = false);
    // At -20 dB, once.
    let tone = loudest(heard(&mut room, 5));
    assert!((tone - 0.1).abs() < 1e-3, "{tone}");
    assert_eq!(room.studio.transport_status, "Pre-roll");
    cancel(&mut room)
}
#[test]
fn a_seek_in_a_selection_goes_there_and_records_nothing() -> Result<()> {
    for tracked in [false, true] {
        let mut room = Room::new()?;
        rolled(&mut room, 9000..40_000, [0; 2]);
        room.play()?;
        room.step(3);
        room.studio.rolls.on = [true; 2];
        room.studio.rolls.amounts = [4000; 2];
        if tracked {
            room.studio.tape.mode = live::Mode::Track;
            room.studio.arm(1, arm::Press::Punch(arm::Reach::One));
        }
        // Even to the start of the selection.
        for to in [20_000, 9000] {
            room.studio.run(Action::Seek(to))?;
            assert!(room.studio.tape.live.is_none() && room.studio.part.is_none());
            assert_eq!(room.studio.playback.as_ref().unwrap().ctrl.cursor(), to);
            room.step(2);
        }
        room.studio.run(Action::Stop)?;
        room.step(10);
        // There is nothing behind the end.
        room.studio.tape.mode = live::Mode::Normal;
        rolled(&mut room, 9000..40_000, [0; 2]);
        room.play()?;
        let end = room.studio.end;
        room.studio.run(Action::Seek(end))?;
        assert!(room.studio.playback.is_none() && room.studio.cursor == end);
    }
    Ok(())
}
#[test]
fn play_ends_with_the_selection_and_returns_to_it() -> Result<()> {
    let mut room = Room::new()?;
    room.studio.doc.as_mut().unwrap().tracks[0].mute = true;
    for amounts in [[0; 2], [2000, 1000]] {
        // As often as it is asked for.
        for _ in 0..2 {
            rolled(&mut room, 9000..12_000, amounts);
            room.play()?;
            let from = 9000 - amounts[0];
            assert_eq!(room.studio.playback.as_ref().unwrap().ctrl.cursor(), from);
            let frames = (3000 + amounts[0] + amounts[1]) as usize;
            let out = heard(&mut room, 40);
            assert!(out[300..frames - 300].iter().any(|f| f[0] != 0.));
            assert!(out[frames..].iter().all(|f| *f == [0.; 2]));
            assert!(room.studio.playback.is_none());
            assert_eq!(room.studio.cursor, 9000);
            assert_eq!(room.studio.transport_status, "End of selection");
        }
    }
    // Stopped on the way it returns too.
    rolled(&mut room, 9000..40_000, [0; 2]);
    room.play()?;
    room.step(5);
    room.play()?;
    assert!(room.studio.playback.is_none() && room.studio.cursor == 9000);
    // Elsewhere, or once it was sent elsewhere, it goes on past the end.
    for ahead in [true, false] {
        rolled(&mut room, 9000..10_000, [0; 2]);
        if !ahead {
            room.play()?;
            room.step(1);
        }
        room.studio.run(Action::Seek(5000))?;
        if ahead {
            room.play()?;
        }
        assert!(room.studio.part.is_none());
        room.step(30);
        assert!(room.studio.playback.is_some() && room.studio.cursor > 11_000);
        room.studio.run(Action::Stop)?;
        room.step(10);
    }
    // A loop is run into from before it.
    room.studio.cycle.recall(Some(20_000..30_000));
    rolled(&mut room, 20_000..30_000, [4000, 4000]);
    room.play()?;
    assert_eq!(room.studio.playback.as_ref().unwrap().ctrl.cursor(), 16_000);
    room.step(80);
    assert!((20_000..30_000).contains(&room.studio.cursor));
    Ok(())
}
#[test]
fn a_nudge_leaves_a_selection_its_end_and_its_start() -> Result<()> {
    let mut room = Room::new()?;
    rolled(&mut room, 10_000..14_000, [4000, 3000]);
    room.play()?;
    room.step(12);
    let part = room.studio.part.clone();
    assert_eq!(part, Some(10_000..17_000));
    // On the way there, and past its own end.
    for blocks in [20, 1] {
        nudge_clip(&mut room);
        assert_eq!(room.studio.part, part);
        room.step(blocks);
    }
    let mut far = 0;
    for _ in 0..100 {
        room.step(1);
        let Some(p) = &room.studio.playback else {
            break;
        };
        far = far.max(p.ctrl.position.load(Relaxed));
    }
    assert_eq!(far, 17_000);
    assert!(room.studio.playback.is_none() && room.studio.part.is_none());
    assert_eq!(room.studio.cursor, 10_000);
    Ok(())
}
#[test]
fn a_nudge_ahead_of_a_loop_does_not_jump_into_it() -> Result<()> {
    let mut room = Room::new()?;
    room.studio.cycle.recall(Some(20_000..30_000));
    rolled(&mut room, 20_000..30_000, [10_000, 0]);
    room.play()?;
    room.step(8);
    nudge_clip(&mut room);
    room.step(4);
    assert!(
        (12_000..14_000).contains(&room.studio.cursor),
        "{}",
        room.studio.cursor
    );
    room.step(200);
    assert!((20_000..30_000).contains(&room.studio.cursor));
    Ok(())
}
/// An instrument, in a session that counts in this clock.
fn instrument(room: &mut Room, ppq: u16) -> Result<usize> {
    let doc = room.studio.doc.as_mut().ok_or("no session")?;
    let mut track = Track::auxiliary("Synth".into());
    track.routing.auxiliary = false;
    track.midi = Some(brotools_engine::midi::MidiTrack::empty(ppq, "Synth"));
    doc.tracks.push(track);
    let tempo = brotools_engine::midi::Event {
        tick: 0,
        status: 255,
        meta: Some(0x51),
        data: vec![7, 161, 32],
        was: None,
    };
    let song = brotools_engine::Song {
        ppq,
        events: vec![tempo],
        start: 0,
        spread: vec![],
        was: vec![],
    };
    doc.song = Some(std::sync::Arc::new(song));
    Ok(doc.tracks.len() - 1)
}
#[test]
fn a_note_that_is_tried_rings_out_and_then_closes_the_output() -> Result<()> {
    for ppq in [480, 960] {
        let mut room = Room::new()?;
        let synth = instrument(&mut room, ppq)?;
        room.studio.sound_note(synth, 60, 100);
        assert_eq!(room.studio.editors.heard, 1, "{}", room.studio.status);
        // A window without transport, frame after frame.
        for _ in 0..20 {
            assert!(room.step(1).iter().any(|x| *x != 0.));
            room.studio.editors.sweep();
            assert_eq!(room.open(), [true, false]);
        }
        for _ in 0..2_000 {
            room.step(1);
            room.studio.editors.sweep();
        }
        assert!(room.studio.editors.ringing.is_empty());
        room.step(1);
        assert_eq!(room.open(), [false; 2]);
    }
    Ok(())
}
#[test]
fn stop_silences_a_note_that_is_tried() -> Result<()> {
    for surface in [false, true] {
        silenced(surface)?;
    }
    Ok(())
}
fn silenced(surface: bool) -> Result<()> {
    let mut room = Room::new()?;
    let synth = instrument(&mut room, 480)?;
    // The input keeps the output open after the note.
    room.press(1, arm::Press::Input);
    room.step(10);
    room.studio.sound_note(synth, 60, 100);
    room.step(4);
    assert!(!every(&room.step(1), [0.1; 2]));
    match surface {
        true => room.studio.button(brotools_surface::Button::Stop),
        false => room.studio.run(Action::Stop)?,
    }
    room.step(12);
    assert!(every(&room.step(1), [0.1; 2]));
    Ok(())
}
#[derive(Clone, Copy)]
enum Tried {
    Note(usize),
    Clip { reverse: bool },
}
/// Hear something beside the transport for a moment.
fn try_out(room: &mut Room, what: Tried) -> Result<()> {
    match what {
        Tried::Note(synth) => {
            room.studio.sound_note(synth, 60, 100);
            room.step(4);
        }
        Tried::Clip { reverse } => {
            room.studio.selection = Some((0, 0));
            room.studio.preview_first(reverse)?;
            let since = Instant::now();
            while room.studio.suites.busy() {
                assert!(since.elapsed() < Duration::from_secs(60));
                thread::sleep(Duration::from_millis(5));
                room.studio.poll_audiosuite(&room.ctx);
            }
            assert!(room.studio.suites.previews(), "{}", room.studio.status);
            // A reverb alone answers a little later.
            assert!(room.step(20).iter().any(|x| *x != 0.));
            room.studio.quiet_audiosuite();
            room.step(4);
        }
    }
    Ok(())
}
#[test]
fn a_pause_goes_on_from_there_after_a_preview() -> Result<()> {
    let clip = |reverse| Tried::Clip { reverse };
    for n in 0..5 {
        let mut room = Room::new()?;
        let note = Tried::Note(instrument(&mut room, 480)?);
        let verb = brotools_engine::plugins::spec("verb").ok_or("no plug-in")?;
        room.studio.open_audiosuite(verb);
        let tries = [
            [note, note],
            [clip(false), clip(false)],
            [clip(true), clip(true)],
            [note, clip(false)],
            [clip(true), note],
        ][n];
        goes_on(&mut room, tries).map_err(|e| format!("case {n}: {e}"))?;
    }
    Ok(())
}
fn goes_on(room: &mut Room, tries: [Tried; 2]) -> Result<()> {
    (room.studio.rolls.amounts, room.studio.rolls.on) = ([4000, 0], [true, false]);
    let at = |room: &Room| room.studio.playback.as_ref().unwrap().ctrl.cursor();
    let pause = |room: &mut Room| -> Result<u64> {
        // No clip is selected, so the cursor alone says where to start.
        room.studio.selection = None;
        room.studio.run(Action::Seek(20_000))?;
        room.play()?;
        assert_eq!(at(room), 16_000);
        room.step(20);
        room.studio.run(Action::Pause)?;
        assert!(room.studio.paused);
        let there = at(room);
        assert!(there > 16_000);
        for what in tries {
            try_out(room, what)?;
        }
        assert!(room.studio.playback.is_none());
        Ok(there)
    };
    let there = pause(room)?;
    room.studio.run(Action::Play)?;
    assert!(at(room).abs_diff(there) <= 512, "{there} {}", at(room));
    // After Stop a start is a new one, with its pre-roll.
    room.studio.run(Action::Stop)?;
    room.step(4);
    pause(room)?;
    room.studio.run(Action::Stop)?;
    room.studio.selection = None;
    room.studio.run(Action::Seek(20_000))?;
    room.studio.run(Action::Play)?;
    assert_eq!(at(room), 16_000);
    Ok(())
}
/// What stands in the way of the transport while something is tried.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Before {
    Stopped,
    Playing,
    Paused,
}
/// The ways in which something is heard beside the transport.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Aside {
    /// Goes round until it is told to end.
    Preview,
    Note,
    /// Ends by itself, as a clip does that is heard from a list.
    Once,
}
/// All that is heard before, during and after that. The bus that the input comes
/// through is silent without `live`.
fn beside(live: bool, before: Before, what: Aside) -> Result<Vec<f32>> {
    let mut room = Room::new()?;
    let synth = instrument(&mut room, 480)?;
    let mut doc = room.studio.doc.clone().ok_or("no session")?;
    let mut bus = Track::auxiliary("Group".into());
    bus.gain = if live { 0.5 } else { 0. };
    doc.tracks.push(bus);
    doc.tracks[2].routing.output = Some("Group".into());
    // All of it together stays below the limit of the output.
    for clip in doc.tracks[..2].iter_mut().flat_map(|t| &mut t.clips) {
        clip.gain = 0.2;
    }
    doc.tracks[synth].gain = 0.2;
    let studio = &mut room.studio;
    studio.refresh(doc, studio.path.clone(), studio.pool.clone())?;
    room.press(2, arm::Press::Input);
    room.step(20);
    let mut out = vec![];
    let mut hear = |room: &mut Room, blocks: usize| {
        (0..blocks).for_each(|_| out.extend(room.step(1)));
    };
    if before != Before::Stopped {
        room.play()?;
        hear(&mut room, 20);
    }
    if before == Before::Paused {
        room.studio.run(Action::Pause)?;
        hear(&mut room, 20);
    }
    match what {
        Aside::Note => room.studio.sound_note(synth, 60, 100),
        Aside::Preview => {
            let verb = brotools_engine::plugins::spec("verb").ok_or("no plug-in")?;
            room.studio.open_audiosuite(verb);
            room.studio.selection = Some((0, 0));
            room.studio.preview_first(false)?;
            let since = Instant::now();
            while room.studio.suites.busy() {
                assert!(since.elapsed() < Duration::from_secs(60));
                thread::sleep(Duration::from_millis(5));
                room.studio.poll_audiosuite(&room.ctx);
            }
            assert!(room.studio.suites.previews(), "{}", room.studio.status);
        }
        Aside::Once => {
            let path = room.studio.path.clone();
            let wav = path.with_file_name("Backing.wav");
            let mut one = Session::stems(&path, &[wav])?;
            one.tracks[0].clips[0].frames = 4_000;
            one.tracks[0].gain = 0.2;
            one.tracks[0].routing.output = Some("Way".into());
            one.tracks.push(Track::auxiliary("Way".into()));
            let player = one.audition(&path, &mut room.studio.pool)?;
            assert!(player.takes_live());
            let play = room.studio.start_audition(player)?;
            room.studio.editors.ringing.push((play, Instant::now()));
        }
    }
    hear(&mut room, 60);
    if what == Aside::Preview {
        room.studio.quiet_audiosuite();
    }
    hear(&mut room, 200);
    let over = |p: &(Playback, Instant)| p.0.ctrl.done.load(Relaxed);
    assert!(room.studio.editors.ringing.iter().all(over), "{what:?}");
    room.play()?;
    hear(&mut room, 20);
    room.studio.run(Action::Stop)?;
    hear(&mut room, 20);
    Ok(out)
}
/// The bus of an input is no bus of what is only tried, which must not take it.
#[test]
fn an_input_on_a_bus_goes_on_beside_what_is_tried() -> Result<()> {
    for before in [Before::Stopped, Before::Playing, Before::Paused] {
        for what in [Aside::Preview, Aside::Note, Aside::Once] {
            let (with, without) = (beside(true, before, what)?, beside(false, before, what)?);
            assert_eq!(with.len(), without.len());
            assert!(without.iter().any(|x| *x != 0.), "{before:?} {what:?}");
            // Every sample of it, also while others come in and go.
            for (n, (a, b)) in with.iter().zip(&without).enumerate() {
                let (own, wanted) = (a - b, [0.15, 0.2][n % 2]);
                let at = n / 2 / BLOCK;
                let near = (own - wanted).abs() < 1e-4;
                assert!(a.abs() < 1. && b.abs() < 1.);
                assert!(near, "{before:?} {what:?}: {own} in block {at}");
            }
        }
    }
    Ok(())
}
/// Plays from there for a while.
fn begun(follows: bool, from: u64) -> Result<Room> {
    let mut room = Room::new()?;
    room.studio.preferences.follows = follows;
    room.studio.run(Action::Seek(from))?;
    room.play()?;
    room.step(12);
    Ok(room)
}
#[test]
fn stop_goes_back_to_where_playback_began_unless_the_cursor_follows() -> Result<()> {
    for follows in [false, true] {
        for how in [Action::Play, Action::Stop, Action::Home] {
            let home = matches!(how, Action::Home);
            for paused in [false, true] {
                // Play goes on from a pause, so that is no way to stop it.
                if paused && matches!(how, Action::Play) {
                    continue;
                }
                let mut room = begun(follows, 5000)?;
                let there = room.studio.playback.as_ref().unwrap().ctrl.cursor();
                assert!(there > 7000);
                if paused {
                    room.studio.run(Action::Pause)?;
                }
                room.studio.run(how.clone())?;
                assert!(room.studio.playback.is_none() && !room.studio.paused);
                let wanted = match (home, follows) {
                    (true, _) => 0,
                    (_, true) => there,
                    _ => 5000,
                };
                assert_eq!(room.studio.cursor, wanted, "{follows} {paused}");
                // Once it has stopped, that moves nothing.
                room.studio.run(Action::Seek(9000))?;
                room.studio.run(Action::Stop)?;
                assert_eq!(room.studio.cursor, 9000);
            }
        }
        // The end of the session is a stop as well.
        let mut room = begun(follows, 46_000)?;
        room.step(30);
        assert!(room.studio.playback.is_none());
        assert_eq!(room.studio.cursor, if follows { 48_000 } else { 46_000 });
    }
    Ok(())
}
#[test]
fn a_pause_keeps_where_playback_began() -> Result<()> {
    type Meddle = fn(&mut Room) -> Result<()>;
    let all: [(&str, u64, Meddle); 5] = [
        ("nothing", 5000, |_| Ok(())),
        ("a preview", 5000, |r| {
            r.studio.lend_output();
            Ok(())
        }),
        ("an edit", 5000, |r| {
            nudge(r, 100, true);
            Ok(())
        }),
        ("another loop", 5000, |r| {
            r.studio.cycle.recall(Some(0..40_000));
            Ok(())
        }),
        ("a seek", 9000, |r| r.studio.run(Action::Seek(9000))),
    ];
    for (name, back, meddle) in all {
        for goes_on in [true, false] {
            let mut room = begun(false, 5000)?;
            room.studio.run(Action::Pause)?;
            assert_eq!(room.studio.transport_status, "Paused");
            let there = room.studio.cursor;
            assert!(there > 7000);
            room.studio.pick_clip(0, 0);
            meddle(&mut room)?;
            if goes_on {
                // Pause itself goes on too.
                room.studio.run(Action::Pause)?;
                assert!(!room.studio.paused && !room.studio.aside, "{name}");
                let from = room.studio.playback.as_ref().unwrap().ctrl.cursor();
                let from = from.abs_diff(if back == 9000 { 9000 } else { there });
                assert!(from <= 256, "{name}");
                room.step(4);
            }
            room.studio.run(Action::Stop)?;
            assert_eq!(room.studio.cursor, back, "{name} {goes_on}");
            assert!(!room.studio.aside);
        }
    }
    Ok(())
}
#[test]
fn a_pause_in_a_selection_still_ends_with_it() -> Result<()> {
    for follows in [false, true] {
        for lent in [false, true] {
            let mut room = Room::new()?;
            room.studio.preferences.follows = follows;
            rolled(&mut room, 9000..14_000, [0, 1000]);
            room.play()?;
            room.step(5);
            room.studio.run(Action::Pause)?;
            assert!(room.studio.paused);
            if lent {
                room.studio.lend_output();
            }
            room.studio.run(Action::Play)?;
            room.step(60);
            assert!(room.studio.playback.is_none());
            assert_eq!(room.studio.transport_status, "End of selection");
            assert_eq!(room.studio.cursor, if follows { 15_000 } else { 9000 });
        }
    }
    // Sent elsewhere in the pause, it goes on past the end.
    let mut room = Room::new()?;
    rolled(&mut room, 9000..10_000, [0; 2]);
    room.play()?;
    room.step(1);
    room.studio.run(Action::Pause)?;
    room.studio.run(Action::Seek(5000))?;
    room.play()?;
    room.step(40);
    assert!(room.studio.playback.is_some() && room.studio.cursor > 11_000);
    Ok(())
}
#[test]
fn going_on_after_a_pause_never_records() -> Result<()> {
    let ways: [fn(&mut Studio); 4] = [
        |s| s.tape.ready = true,
        |s| (s.tape.ready, s.tape.wait.on) = (true, true),
        |s| s.tape.mode = live::Mode::Quick,
        |s| (s.tape.ready, s.span) = (true, Some(tools::Span::over(1..=1, &(1000..9000)))),
    ];
    for (n, way) in ways.into_iter().enumerate() {
        for lent in [false, true] {
            let mut room = begun(false, 5000)?;
            room.studio.arm(1, arm::Press::Record(arm::Reach::One));
            room.studio.run(Action::Pause)?;
            if lent {
                room.studio.lend_output();
            }
            way(&mut room.studio);
            room.studio.run(Action::Pause)?;
            assert!(room.studio.playback.is_some() && !room.studio.paused, "{n}");
            assert!(
                room.studio.tape.live.is_none() && !room.studio.waiting(),
                "{n}"
            );
            // Space stops it like Stop, so that the next one only plays.
            room.studio.run(Action::Play)?;
            assert!(room.studio.playback.is_none() && !room.studio.tape.ready);
            if room.studio.tape.mode == live::Mode::Normal {
                room.studio.run(Action::Play)?;
                assert!(room.studio.playback.is_some() && room.studio.tape.live.is_none());
            }
        }
    }
    Ok(())
}
#[test]
fn a_pause_outlives_an_output_that_does_not_open() -> Result<()> {
    let mut room = Room::new()?;
    rolled(&mut room, 9000..14_000, [0; 2]);
    room.play()?;
    room.step(5);
    room.studio.run(Action::Pause)?;
    let there = room.studio.cursor;
    let own = room.studio.io.block;
    // Another setup needs another stream, and there is no sound to play.
    room.studio.io.block = Some(512);
    let doc = room.studio.doc.clone();
    let good = room.studio.ears.ports.take();
    room.studio.ears.ports = Some(Ports {
        output: Box::new(|_| Err("no such output".into())),
        input: Box::new(|_, _, _| Err("no such input".into())),
    });
    room.studio.ears.shut();
    for _ in 0..2 {
        assert!(room.studio.run(Action::Pause).is_err());
        assert!(room.studio.aside && room.studio.cursor == there);
        assert_eq!(room.studio.part, Some(9000..14_000));
    }
    room.studio.ears.ports = good;
    (room.studio.io.block, room.studio.doc) = (own, doc);
    room.studio.run(Action::Pause)?;
    room.step(60);
    assert_eq!(room.studio.transport_status, "End of selection");
    assert_eq!(room.studio.cursor, 9000);
    Ok(())
}
#[test]
fn a_pause_at_the_end_stays_there_if_the_output_does_not_open() -> Result<()> {
    let mut room = Room::new()?;
    room.studio.preferences.follows = true;
    rolled(&mut room, 9000..14_000, [0; 2]);
    room.play()?;
    room.step(5);
    room.studio.run(Action::Pause)?;
    let end = room.studio.end;
    room.studio.run(Action::Seek(end))?;
    assert!(room.studio.playback.is_none() && room.studio.aside);
    room.studio.ears.ports = Some(Ports {
        output: Box::new(|_| Err("no such output".into())),
        input: Box::new(|_, _, _| Err("no such input".into())),
    });
    room.studio.ears.shut();
    assert!(room.studio.run(Action::Pause).is_err());
    assert_eq!((room.studio.cursor, room.studio.aside), (end, true));
    room.studio.run(Action::Stop)?;
    assert_eq!(room.studio.cursor, end);
    Ok(())
}
#[test]
fn a_seek_out_of_a_loop_is_never_seen_outside() -> Result<()> {
    for how in [Action::Stop, Action::Pause] {
        let mut room = Room::new()?;
        room.studio.preferences.follows = true;
        room.studio.cycle.recall(Some(20_000..30_000));
        room.studio.run(Action::Seek(22_000))?;
        room.play()?;
        room.step(4);
        room.studio.run(Action::Seek(40_000))?;
        // Before the next block.
        room.studio.run(how)?;
        assert_eq!(room.studio.cursor, 20_000);
    }
    // After a preview there is no stream that would fold it.
    let mut room = Room::new()?;
    room.studio.cycle.recall(Some(20_000..30_000));
    room.studio.run(Action::Seek(22_000))?;
    room.play()?;
    room.step(4);
    room.studio.run(Action::Pause)?;
    room.studio.lend_output();
    room.studio.run(Action::Seek(1000))?;
    assert_eq!(room.studio.cursor, 1000);
    room.play()?;
    let from = room.studio.playback.as_ref().unwrap().ctrl.cursor();
    assert_eq!(from, 20_000);
    room.studio.run(Action::Stop)?;
    assert_eq!(room.studio.cursor, 20_000);
    Ok(())
}
/// Nothing opens until this is put back.
fn refuse(room: &mut Room) -> Option<Ports> {
    let bad = Ports {
        output: Box::new(|_| Err("no such output".into())),
        input: Box::new(|_, _, _| Err("no such input".into())),
    };
    room.studio.ears.shut();
    room.studio.ears.ports.replace(bad)
}
#[test]
fn a_moved_pause_stays_moved_through_what_fails() -> Result<()> {
    for take in [false, true] {
        for (looped, edit) in [(true, false), (false, true), (true, true)] {
            for goes_on in [false, true] {
                let mut room = Room::new()?;
                if looped {
                    room.studio.cycle.recall(Some(20_000..30_000));
                    room.studio.run(Action::Seek(22_000))?;
                } else {
                    rolled(&mut room, 9000..14_000, [0; 2]);
                }
                room.play()?;
                room.step(4);
                room.studio.run(Action::Pause)?;
                room.studio.lend_output();
                let to = if looped { 1000 } else { 16_000 };
                match edit {
                    true => room.studio.cursor = to,
                    false => room.studio.run(Action::Seek(to))?,
                }
                room.studio.span = None;
                let good = refuse(&mut room);
                if take {
                    room.studio.arm(1, arm::Press::Record(arm::Reach::One));
                    assert!(room.studio.record().is_err());
                    room.studio.arm(1, arm::Press::Record(arm::Reach::One));
                } else {
                    assert!(room.studio.run(Action::Pause).is_err());
                }
                let name = format!("{take} {looped} {edit} {goes_on}");
                assert!(room.studio.aside && room.studio.cursor == to, "{name}");
                room.studio.ears.ports = good;
                let mut back = to;
                if goes_on {
                    room.studio.run(Action::Pause)?;
                    back = if looped { 20_000 } else { to };
                    let from = room.studio.playback.as_ref().unwrap().ctrl.cursor();
                    assert_eq!(from, back, "{name}");
                    room.step(20);
                    assert!(room.studio.playback.is_some(), "{name}");
                }
                room.studio.run(Action::Stop)?;
                assert_eq!(room.studio.cursor, back, "{name}");
            }
        }
    }
    Ok(())
}
#[test]
fn a_pause_outlives_a_session_without_anything_in_it() -> Result<()> {
    let mut room = begun(false, 5000)?;
    room.studio.run(Action::Pause)?;
    let there = room.studio.cursor;
    room.studio.lend_output();
    let end = std::mem::take(&mut room.studio.end);
    room.studio.run(Action::Pause)?;
    assert!(room.studio.aside && room.studio.playback.is_none());
    room.studio.end = end;
    room.studio.run(Action::Pause)?;
    let from = room.studio.playback.as_ref().unwrap().ctrl.cursor();
    assert_eq!(from, there);
    room.studio.run(Action::Stop)?;
    assert_eq!(room.studio.cursor, 5000);
    Ok(())
}
#[test]
fn another_buffer_or_output_plays_no_pre_roll_again() -> Result<()> {
    for fails in [false, true] {
        for lost in [false, true] {
            let mut room = Room::new()?;
            rolled(&mut room, 9000..14_000, [4000, 0]);
            room.play()?;
            room.step(26);
            room.studio.run(Action::Pause)?;
            let there = room.studio.cursor;
            assert!(there > 9500 && there < 13_000, "{there}");
            if lost {
                room.studio.ears.out.as_ref().unwrap().1.unplug();
                room.step(1);
                let told = &room.studio.transport_status;
                assert_eq!(told, "Output stream error");
                assert!(room.studio.playback.is_none() && room.studio.aside);
            } else {
                room.studio.io.block = Some(512);
            }
            if fails {
                let good = refuse(&mut room);
                assert!(room.studio.run(Action::Pause).is_err());
                room.studio.ears.ports = good;
            }
            room.studio.run(Action::Pause)?;
            let from = room.studio.playback.as_ref().unwrap().ctrl.cursor();
            assert_eq!(from, there, "{fails} {lost}");
            room.step(60);
            assert_eq!(room.studio.transport_status, "End of selection");
            assert_eq!(room.studio.cursor, 9000);
        }
    }
    Ok(())
}
#[test]
fn a_pause_after_a_seek_to_a_selection_has_no_end_of_its_own() -> Result<()> {
    for lent in [false, true] {
        let mut room = Room::new()?;
        rolled(&mut room, 9000..14_000, [4000, 0]);
        room.play()?;
        room.step(20);
        room.studio.run(Action::Seek(9000))?;
        // Before the next block.
        room.studio.run(Action::Pause)?;
        assert!(room.studio.paused && room.studio.part.is_none());
        if lent {
            room.studio.lend_output();
        } else {
            room.studio.io.block = Some(512);
        }
        room.studio.run(Action::Pause)?;
        let from = room.studio.playback.as_ref().unwrap().ctrl.cursor();
        assert_eq!(from, 9000);
        room.step(40);
        assert!(room.studio.playback.is_some() && room.studio.cursor > 15_000);
    }
    Ok(())
}
#[test]
fn a_pause_at_the_end_goes_on_from_the_start() -> Result<()> {
    for lent in [false, true] {
        let mut room = begun(false, 5000)?;
        room.studio.run(Action::Pause)?;
        if lent {
            room.studio.lend_output();
        }
        let end = room.studio.end;
        room.studio.run(Action::Seek(end))?;
        room.studio.run(Action::Pause)?;
        room.step(4);
        assert!(room.studio.playback.is_some() && room.studio.cursor < 4000);
        room.studio.run(Action::Stop)?;
        assert_eq!(room.studio.cursor, 0, "{lent}");
    }
    Ok(())
}
#[test]
fn a_pause_at_the_end_goes_past_a_selection_at_the_start() -> Result<()> {
    for lent in [false, true] {
        let mut room = begun(false, 20_000)?;
        room.studio.span = Some(tools::Span::over(1..=1, &(0..9000)));
        room.studio.run(Action::Pause)?;
        if lent {
            room.studio.lend_output();
        }
        room.studio.run(Action::Seek(room.studio.end))?;
        room.studio.run(Action::Pause)?;
        room.step(60);
        assert!(room.studio.playback.is_some(), "{lent}");
        assert!(room.studio.cursor > 9000);
    }
    Ok(())
}
#[test]
fn a_selection_moved_in_a_pause_plays_alone() -> Result<()> {
    for lent in [false, true] {
        let mut room = begun(false, 20_000)?;
        rolled(&mut room, 9000..14_000, [4000, 0]);
        room.studio.run(Action::Pause)?;
        if lent {
            room.studio.lend_output();
        }
        // As a nudge does it: the cursor moves before the selection.
        room.studio
            .mark(tools::Span::over(1..=1, &(10_000..15_000)))?;
        room.studio.run(Action::Pause)?;
        let from = room.studio.playback.as_ref().unwrap().ctrl.cursor();
        assert_eq!(from, 6000, "{lent}");
        room.step(60);
        assert_eq!(room.studio.transport_status, "End of selection");
        assert_eq!(room.studio.cursor, 10_000);
    }
    Ok(())
}
#[test]
fn an_end_between_two_looks_leaves_the_cursor_there() -> Result<()> {
    let mut room = Room::new()?;
    rolled(&mut room, 9000..14_000, [0; 2]);
    room.studio.preferences.follows = true;
    room.play()?;
    room.step(2);
    room.play_into_look(60);
    for _ in 0..2 {
        room.studio.poll_playback(&room.ctx);
    }
    assert_eq!(room.studio.transport_status, "End of selection");
    assert_eq!(room.studio.cursor, 14_000);
    Ok(())
}
#[test]
fn a_loop_set_in_a_pause_at_the_very_start_keeps_the_place_to_go_back_to() -> Result<()> {
    for lent in [false, true] {
        let mut room = Room::new()?;
        room.studio.run(Action::Seek(5000))?;
        room.play()?;
        // Nothing has played yet, as in a count-off.
        room.studio.run(Action::Pause)?;
        if lent {
            room.studio.lend_output();
        }
        room.studio.cycle.recall(Some(20_000..30_000));
        room.studio.run(Action::Pause)?;
        room.step(4);
        let at = room.studio.cursor;
        assert!(at > 5000 && at < 20_000, "{at}");
        room.studio.run(Action::Stop)?;
        assert_eq!(room.studio.cursor, 5000, "{lent}");
    }
    Ok(())
}
#[test]
fn an_output_lost_between_two_looks_leaves_the_cursor_there() -> Result<()> {
    let mut room = begun(true, 5000)?;
    let ctrl = room.studio.playback.as_ref().unwrap().ctrl.clone();
    let unplug = room.studio.ears.out.as_ref().unwrap().1.plug();
    room.play_into_look(8);
    let blocks = LOOKED.take().unwrap();
    LOOKED.set(Some(Box::new(move || {
        blocks();
        unplug();
    })));
    for _ in 0..2 {
        room.studio.poll_playback(&room.ctx);
    }
    assert_eq!(room.studio.transport_status, "Output stream error");
    assert_eq!(room.studio.cursor, ctrl.cursor());
    Ok(())
}
#[test]
fn a_take_over_between_two_looks_leaves_the_cursor_there() -> Result<()> {
    let mut room = Room::new()?;
    room.press(1, arm::Press::Record);
    room.step(2);
    rolled(&mut room, 9000..14_000, [0; 2]);
    room.studio.preferences.follows = true;
    room.studio.tape.ready = true;
    room.play()?;
    room.step(4);
    assert!(room.studio.tape.live.is_some());
    room.play_into_look(60);
    let blocks = LOOKED.take().unwrap();
    // The files are written by another thread.
    LOOKED.set(Some(Box::new(move || {
        blocks();
        thread::sleep(Duration::from_millis(300));
    })));
    room.studio.poll_live(&room.ctx);
    let since = Instant::now();
    while room.studio.tape.live.is_some() && room.studio.transport_status != "Finishing the take" {
        assert!(since.elapsed() < Duration::from_secs(20));
        room.studio.poll_live(&room.ctx);
    }
    assert_eq!(room.studio.cursor, 14_000);
    Ok(())
}
/// Lets the output hear of a stop, or not yet.
fn ask(ctrl: &Control, on: bool) {
    ctrl.retire.store(on, SeqCst);
    ctrl.halt.store(on, SeqCst);
}
#[test]
fn a_stop_ends_where_the_output_has_heard_of_it() -> Result<()> {
    for how in [Action::Play, Action::Stop] {
        // The block that plays meanwhile goes over the end of the loop.
        let mut room = Room::new()?;
        room.studio.preferences.follows = true;
        room.studio.cycle.recall(Some(20_000..30_000));
        room.studio.run(Action::Seek(20_000))?;
        room.play()?;
        while room.studio.cursor + (BLOCK as u64) < 30_000 {
            room.step(1);
            room.studio.poll_playback(&room.ctx);
        }
        let ctrl = room.studio.playback.as_ref().unwrap().ctrl.clone();
        let seen = room.studio.cursor;
        room.studio.run(how)?;
        assert_eq!(room.studio.cursor, seen);
        // As if one was on its way when it was asked to stop.
        ask(&ctrl, false);
        room.stall(1);
        room.studio.poll_playback(&room.ctx);
        assert_eq!(room.studio.cursor, seen);
        ask(&ctrl, true);
        room.step(2);
        let at = room.studio.cursor;
        assert!((20_000..20_000 + BLOCK as u64).contains(&at), "{at}");
    }
    Ok(())
}
#[test]
fn a_stop_that_the_output_never_answers_ends_where_it_got() -> Result<()> {
    for how in [Action::Play, Action::Stop] {
        for late in [false, true] {
            for lost in [false, true] {
                let mut room = Room::new()?;
                rolled(&mut room, 9000..14_000, [0; 2]);
                room.studio.preferences.follows = true;
                room.play()?;
                room.step(4);
                let ctrl = room.studio.playback.as_ref().unwrap().ctrl.clone();
                let unplug = room.studio.ears.out.as_ref().unwrap().1.plug();
                room.play_into_look(if lost { 3 } else { 60 });
                let blocks = LOOKED.take().unwrap();
                let end = move || {
                    blocks();
                    if lost {
                        unplug();
                    }
                };
                let seen = ctrl.cursor();
                if late {
                    // After it was asked to stop, but before it hears of that.
                    room.studio.run(how.clone())?;
                    ask(&ctrl, false);
                    end();
                } else {
                    LOOKED.set(Some(Box::new(end)));
                    room.studio.run(how.clone())?;
                }
                room.studio.poll_playback(&room.ctx);
                let at = room.studio.cursor;
                assert!(at > seen && at == ctrl.cursor(), "{late} {lost} {at}");
                assert!(lost || at == 14_000);
                assert!(room.studio.landing.is_none());
            }
        }
    }
    Ok(())
}
/// Paused before the end of a loop, with a block that has played past it since.
/// No frame of the window has seen that yet.
fn paused_late() -> Result<(Room, u64)> {
    let mut room = Room::new()?;
    room.press(1, arm::Press::Record);
    room.step(2);
    room.studio.cycle.recall(Some(20_000..30_000));
    room.studio.span = Some(tools::Span::over(1..=1, &(20_000..20_000)));
    room.studio.run(Action::Seek(20_000))?;
    room.play()?;
    while room.studio.cursor + (BLOCK as u64) < 30_000 {
        room.step(1);
        room.studio.poll_playback(&room.ctx);
    }
    let ctrl = room.studio.playback.as_ref().unwrap().ctrl.clone();
    room.studio.run(Action::Pause)?;
    // It hears of the pause one block later.
    ctrl.command.store(0, SeqCst);
    room.stall(1);
    ctrl.command.store(PAUSE, SeqCst);
    room.stall(2);
    let at = ctrl.cursor();
    assert!(room.studio.cursor > 29_000 && at < 21_000, "{at}");
    Ok((room, at))
}
#[test]
fn a_block_that_plays_into_a_pause_takes_the_insertion_point_along() -> Result<()> {
    let (mut room, at) = paused_late()?;
    room.studio.poll_playback(&room.ctx);
    assert!(room.studio.paused && room.studio.cursor == at);
    assert_eq!(room.studio.span.as_ref().unwrap().range(), at..at);
    Ok(())
}
#[test]
fn a_take_right_after_a_pause_begins_where_that_is() -> Result<()> {
    let (mut room, at) = paused_late()?;
    room.studio.tape.ready = true;
    room.play()?;
    assert!(room.studio.tape.live.is_some());
    assert_eq!(room.studio.began, Some(at));
    // A wait for a note.
    let (mut room, at) = paused_late()?;
    room.studio.tape.ready = true;
    room.studio.tape.wait.on = true;
    room.studio.inputs.pretend("Keys");
    room.play()?;
    assert!(room.studio.waiting());
    assert_eq!(room.studio.place().0, at);
    // The recorder of loop passes takes no action to begin.
    let (mut room, at) = paused_late()?;
    room.studio.or_pause(|s| {
        assert_eq!(s.cursor, at);
        Ok(())
    })
}
#[test]
fn a_block_that_plays_into_a_pause_without_a_stream_counts() -> Result<()> {
    for records in [false, true] {
        let mut room = Room::new()?;
        room.press(1, arm::Press::Record);
        room.step(2);
        room.studio.cycle.recall(Some(20_000..30_000));
        room.studio.span = Some(tools::Span::over(1..=1, &(20_000..20_000)));
        room.studio.run(Action::Seek(20_000))?;
        room.play()?;
        while room.studio.cursor + (BLOCK as u64) < 30_000 {
            room.step(1);
            room.studio.poll_playback(&room.ctx);
        }
        let ctrl = room.studio.playback.as_ref().unwrap().ctrl.clone();
        room.studio.run(Action::Pause)?;
        room.studio.lend_output();
        // It plays one more block before it hears of either.
        ctrl.command.store(0, SeqCst);
        ask(&ctrl, false);
        room.stall(1);
        ask(&ctrl, true);
        room.stall(2);
        let at = ctrl.reached();
        assert!(room.studio.cursor > 29_000 && at < 21_000, "{at}");
        room.studio.tape.ready = records;
        room.play()?;
        assert_eq!(room.studio.tape.live.is_some(), records);
        if records {
            assert_eq!(room.studio.began, Some(at));
            continue;
        }
        let play = room.studio.playback.as_ref().unwrap();
        assert_eq!(play.ctrl.cursor(), at);
        // It has not been moved, so Stop still goes back to its beginning.
        assert_eq!(room.studio.began, Some(20_000));
    }
    Ok(())
}
#[test]
fn a_stop_of_a_pause_without_a_stream_waits_for_the_output_too() -> Result<()> {
    for follows in [false, true] {
        let mut room = begun(follows, 5000)?;
        let ctrl = room.studio.playback.as_ref().unwrap().ctrl.clone();
        room.studio.run(Action::Pause)?;
        room.studio.lend_output();
        // One more block before the output hears of any of this.
        ctrl.command.store(0, SeqCst);
        ask(&ctrl, false);
        // Another stop changes nothing.
        for _ in 0..2 {
            room.studio.run(Action::Stop)?;
        }
        let seen = room.studio.cursor;
        room.stall(1);
        ask(&ctrl, true);
        room.step(2);
        let (at, played) = (room.studio.cursor, BLOCK as u64);
        assert_eq!(at, if follows { seen + played } else { 5000 });
        assert!(!room.studio.aside);
    }
    Ok(())
}
#[test]
fn a_pass_without_a_punch_ends_where_the_output_got() -> Result<()> {
    for past in [false, true] {
        let mut room = Room::new()?;
        let end = room.studio.end;
        room.press(1, arm::Press::Record);
        room.studio.preferences.follows = true;
        room.studio.tape.mode = live::Mode::Quick;
        room.play()?;
        room.step(if past { end as usize / BLOCK + 32 } else { 12 });
        if past {
            let input = room.studio.tape.live.as_ref().unwrap().at;
            assert!(input > end, "input {input} end {end}");
        }
        let ctrl = room.studio.playback.as_ref().unwrap().ctrl.clone();
        room.studio.run(Action::Stop)?;
        let command = ctrl.command.swap(0, SeqCst);
        // The window looks before the output has heard of it.
        room.studio.poll_live(&room.ctx);
        room.stall(1);
        ctrl.command.store(command, SeqCst);
        let since = Instant::now();
        while room.studio.tape.live.is_some() {
            assert!(since.elapsed() < Duration::from_secs(20));
            room.step(1);
            thread::sleep(Duration::from_millis(1));
        }
        if past {
            assert!(
                ctrl.reached() >= end,
                "reached {} end {end}",
                ctrl.reached()
            );
        } else {
            assert!(ctrl.reached() < end);
        }
        assert_eq!(room.studio.cursor, ctrl.reached().min(end));
    }
    Ok(())
}
#[test]
fn a_pass_that_loses_its_input_ends_where_the_output_got() -> Result<()> {
    // With a punch and without one. Home and a cancel go where they always do.
    for (punched, how) in [
        (false, None),
        (true, None),
        (false, Some(Action::Home)),
        (false, Some(Action::Cancel)),
    ] {
        let mut room = Room::new()?;
        // A busy computer takes long to put the take away, and the blocks go on.
        let mut doc = room.studio.doc.clone().unwrap();
        doc.minimum_frames = Some(60 * 48_000);
        let (path, pool) = (room.studio.path.clone(), room.studio.pool.clone());
        room.studio.refresh(doc, path, pool)?;
        room.press(1, arm::Press::Record);
        room.studio.preferences.follows = true;
        room.studio.tape.mode = live::Mode::Quick;
        room.studio.cursor = 2000;
        room.play()?;
        room.step(12);
        if punched {
            room.studio.press_record()?;
            room.step(4);
        }
        let ctrl = room.studio.playback.as_ref().unwrap().ctrl.clone();
        let mut input = room.hardware.input.borrow_mut().take().unwrap();
        input.push(&[f32::NAN; 4 * BLOCK], Instant::now(), Duration::ZERO);
        if let Some(how) = &how {
            room.studio.run(how.clone())?;
        }
        // Blocks go on until the output hears of the end, which is only after
        // the take is put away.
        ctrl.command.store(0, SeqCst);
        let since = Instant::now();
        while room.studio.tape.live.is_some() {
            assert!(since.elapsed() < Duration::from_secs(20));
            room.studio.poll_live(&room.ctx);
            ctrl.command.store(0, SeqCst);
            ask(&ctrl, false);
            room.stall(1);
            thread::sleep(Duration::from_millis(1));
        }
        let seen = room.studio.cursor;
        room.stall(2);
        ask(&ctrl, true);
        room.step(2);
        let at = room.studio.cursor;
        match how {
            None => {
                assert!(at > seen, "{punched}: {seen}");
                assert_eq!([at, room.studio.dynamic.at], [ctrl.reached(); 2]);
            }
            Some(Action::Home) => assert_eq!([at, room.studio.dynamic.at], [0; 2]),
            _ => assert_eq!(at, 2000),
        }
    }
    Ok(())
}
#[test]
fn a_step_right_after_a_pause_goes_from_where_that_is() -> Result<()> {
    use brotools_surface::{Button, Event};
    let (mut room, at) = paused_late()?;
    // A bar would go past the end of this session.
    room.studio.units = rulers::Units::Timecode;
    let to = room.studio.nudged(at, true);
    assert!(to < 25_000, "{to}");
    let button = Button::Forward;
    room.studio
        .heed(0, Event::Button { button, down: true }, true);
    assert_eq!(room.studio.cursor, to);
    // The keys and the buttons of the window.
    for keys in [true, false] {
        let (mut room, at) = paused_late()?;
        _ = room.ctx.clone().run(Default::default(), |ctx| {
            if keys {
                room.studio.shortcuts(ctx);
            } else {
                egui::CentralPanel::default().show(ctx, |ui| {
                    room.studio
                        .transport(ui, egui::Pos2::ZERO, toolbar::Form::Full);
                });
            }
        });
        assert_eq!(room.studio.cursor, at, "{keys}");
    }
    Ok(())
}
#[test]
fn an_output_lost_in_a_pause_is_replaced_before_it_goes_on() -> Result<()> {
    for how in [Action::Play, Action::Pause] {
        for fails in [false, true] {
            let mut room = Room::new()?;
            rolled(&mut room, 9000..14_000, [0; 2]);
            room.play()?;
            room.step(6);
            room.studio.run(Action::Pause)?;
            room.stall(2);
            let there = room.studio.playback.as_ref().unwrap().ctrl.cursor();
            room.studio.ears.out.as_ref().unwrap().1.unplug();
            // No frame of the window has seen that yet.
            if fails {
                let none = Ports {
                    output: Box::new(|_| Err("no such output".into())),
                    input: Box::new(|_, _, _| Err("no such input".into())),
                };
                let ports = room.studio.ears.ports.replace(none);
                assert!(room.studio.run(how.clone()).is_err());
                assert!(room.studio.aside && room.studio.cursor == there);
                room.studio.ears.ports = ports;
            }
            room.studio.run(how.clone())?;
            room.step(60);
            assert_eq!(room.studio.transport_status, "End of selection");
            assert_eq!(room.studio.cursor, 9000);
        }
    }
    Ok(())
}
#[test]
fn a_take_begun_while_playing_starts_where_that_got() -> Result<()> {
    for waits in [false, true] {
        let mut room = Room::new()?;
        room.press(1, arm::Press::Record);
        room.play()?;
        room.step(6);
        room.stall(8);
        let at = room.studio.playback.as_ref().unwrap().ctrl.cursor();
        assert!(at > room.studio.cursor);
        room.studio.tape.wait.on = waits;
        room.studio.inputs.pretend("Keys");
        room.studio.record()?;
        assert_eq!(room.studio.waiting(), waits);
        assert_eq!(room.studio.tape.live.is_none(), waits);
        assert_eq!(room.studio.place().0, at);
    }
    Ok(())
}
#[test]
fn an_edit_that_stops_playback_leaves_the_cursor_where_that_got() -> Result<()> {
    let ways: [fn(&mut Studio) -> Result<()>; 3] = [
        |s| s.run(Action::SeparateRange),
        |s| {
            s.interrupt("Stopped to change the mix");
            Ok(())
        },
        |s| {
            s.lend_output();
            Ok(())
        },
    ];
    for way in ways {
        let mut room = Room::new()?;
        rolled(&mut room, 9000..20_000, [0; 2]);
        room.studio.preferences.follows = true;
        room.play()?;
        room.step(6);
        let ctrl = room.studio.playback.as_ref().unwrap().ctrl.clone();
        // The window hangs meanwhile.
        let seen = room.studio.cursor;
        room.stall(8);
        way(&mut room.studio)?;
        assert!(room.studio.playback.is_none());
        let at = room.studio.cursor;
        assert!(at == ctrl.cursor() && at >= seen + 8 * BLOCK as u64, "{at}");
        // One more block before the output hears of it.
        ask(&ctrl, false);
        room.stall(1);
        ask(&ctrl, true);
        room.step(2);
        assert_eq!(room.studio.cursor, at + BLOCK as u64);
    }
    Ok(())
}
#[test]
fn a_late_answer_to_a_stop_moves_nothing_done_since() -> Result<()> {
    type Act = fn(&mut Studio) -> Result<()>;
    let range = |s: &mut Studio| s.mark(tools::Span::over(1..=1, &(7000..9000)));
    let after: [(Act, Option<u64>); 4] = [
        (|s| s.run(Action::Seek(7000)), Some(7000)),
        (|s| s.run(Action::Home), Some(0)),
        (|s| s.run(Action::Seek(s.cursor)), None),
        (range, Some(7000)),
    ];
    for (act, to) in after {
        let mut room = begun(true, 5000)?;
        let ctrl = room.studio.playback.as_ref().unwrap().ctrl.clone();
        room.studio.run(Action::Stop)?;
        let to = to.unwrap_or(room.studio.cursor);
        ask(&ctrl, false);
        room.stall(1);
        ask(&ctrl, true);
        act(&mut room.studio)?;
        room.step(3);
        assert_eq!(room.studio.cursor, to);
    }
    // Home stops as well, also where it goes.
    let mut room = Room::new()?;
    room.studio.preferences.follows = true;
    room.play()?;
    let ctrl = room.studio.playback.as_ref().unwrap().ctrl.clone();
    room.studio.run(Action::Home)?;
    ask(&ctrl, false);
    room.stall(1);
    ask(&ctrl, true);
    room.step(3);
    assert_eq!(room.studio.cursor, 0);
    Ok(())
}
#[test]
fn a_seek_to_the_end_out_of_a_selection_takes_the_insertion_point_along() -> Result<()> {
    let mut room = Room::new()?;
    rolled(&mut room, 9000..14_000, [0; 2]);
    room.play()?;
    room.step(4);
    // As Zoom Toggle does, if it removes the range.
    room.studio.span = Some(tools::Span::over(1..=1, &(9000..9000)));
    let end = room.studio.end;
    room.studio.run(Action::Seek(end))?;
    assert!(room.studio.playback.is_none() && room.studio.cursor == end);
    assert_eq!(room.studio.span.as_ref().unwrap().range(), end..end);
    Ok(())
}
#[test]
fn loop_passes_that_begin_end_the_pause() -> Result<()> {
    for lent in [false, true] {
        for fails in [false, true] {
            let mut room = Room::new()?;
            rolled(&mut room, 9000..14_000, [0; 2]);
            room.play()?;
            room.step(5);
            room.studio.run(Action::Pause)?;
            if lent {
                room.studio.lend_output();
            }
            // They have a stream of their own, not one of the transport.
            let done = room.studio.or_pause(|s| {
                s.make_way();
                if fails {
                    Err("no input".into())
                } else {
                    Ok(())
                }
            });
            assert_eq!(done.is_err(), fails);
            let studio = &room.studio;
            let left = [studio.aside, studio.began.is_some(), studio.part.is_some()];
            assert_eq!(left, [fails; 3], "{lent}");
        }
    }
    Ok(())
}
#[test]
fn loop_passes_that_cannot_begin_leave_the_pause() -> Result<()> {
    for lent in [false, true] {
        let mut room = begun(false, 5000)?;
        room.studio.run(Action::Pause)?;
        let there = room.studio.cursor;
        if lent {
            room.studio.lend_output();
        }
        // Without a loop this fails before it asks for a device.
        let path = room._dir.path().join("Pass.wav");
        let passes = record::Passes {
            frames: 48_000,
            count: 2,
        };
        assert!(room.studio.record_into(path, Some(passes)).is_err());
        assert!(room.studio.aside && room.studio.cursor == there);
        room.studio.run(Action::Pause)?;
        room.studio.run(Action::Stop)?;
        assert_eq!(room.studio.cursor, 5000);
    }
    Ok(())
}
#[test]
fn a_recorded_loop_pass_leaves_the_cursor_as_stop_does() -> Result<()> {
    for follows in [false, true] {
        for fails in [false, true] {
            let mut room = Room::new()?;
            room.studio.preferences.follows = follows;
            room.studio.span = Some(tools::Span::over(1..=1, &(5000..5000)));
            // The last frame of the window came before the last block.
            room.studio.cursor = 8700;
            let path = room._dir.path().join("Backing.wav");
            let take = record::Take {
                path,
                start: 5000,
                rate: RATE,
                passes: None,
                partial: fails,
                cause: String::new(),
                kept: 4000,
                notices: String::new(),
            };
            let done = room.studio.conclude(5000, Ok(take));
            assert_eq!(done.is_err(), fails);
            let at = if follows { 9000 } else { 5000 };
            assert_eq!(room.studio.cursor, at, "{follows} {fails}");
            let point = room.studio.span.as_ref().map(tools::Span::range);
            assert!(point.is_none_or(|r| r == (at..at)));
        }
    }
    Ok(())
}
#[test]
fn a_take_of_passes_ends_in_the_pass_it_has_reached() {
    let end = |kept, passes| {
        let take = record::Take {
            path: PathBuf::new(),
            start: 5000,
            rate: RATE,
            passes,
            partial: false,
            cause: String::new(),
            kept,
            notices: String::new(),
        };
        take.end()
    };
    let three = Some(record::Passes {
        frames: 1000,
        count: 3,
    });
    for (kept, at) in [(400, 5400), (1100, 5100), (2999, 5999), (3000, 6000)] {
        assert_eq!(end(kept, three), at);
    }
    assert_eq!(end(4000, None), 9000);
}
#[test]
fn a_seek_to_a_selection_in_a_pause_plays_it_alone() -> Result<()> {
    for lent in [false, true] {
        let mut room = begun(false, 20_000)?;
        rolled(&mut room, 9000..14_000, [4000, 0]);
        room.studio.run(Action::Pause)?;
        if lent {
            room.studio.lend_output();
        }
        room.studio.run(Action::Seek(9000))?;
        room.studio.run(Action::Pause)?;
        let from = room.studio.playback.as_ref().unwrap().ctrl.cursor();
        assert_eq!(from, 5000, "{lent}");
        room.step(60);
        assert_eq!(room.studio.transport_status, "End of selection");
        assert_eq!(room.studio.cursor, 9000);
    }
    Ok(())
}
#[test]
fn a_location_keeps_a_pause() -> Result<()> {
    let mut room = begun(false, 5000)?;
    room.studio.run(Action::Pause)?;
    let place = brotools_engine::Location {
        number: 1,
        comments: String::new(),
        name: "Verse".into(),
        start: 20_000,
        end: Some(30_000),
        general: Default::default(),
    };
    room.studio.recall(&place);
    assert!(room.studio.aside && room.studio.cursor == 20_000);
    room.studio.run(Action::Pause)?;
    room.step(4);
    assert!(room.studio.playback.is_some());
    room.studio.run(Action::Stop)?;
    assert_eq!(room.studio.cursor, 20_000);
    Ok(())
}
#[test]
fn a_loop_keeps_the_place_to_go_back_to_inside() -> Result<()> {
    for paused in [false, true] {
        for (to, back) in [
            (40_000, 20_000),
            (30_000, 20_000),
            (1000, 20_000),
            (25_000, 25_000),
        ] {
            let mut room = Room::new()?;
            room.studio.cycle.recall(Some(20_000..30_000));
            assert!(room.studio.cycle.active().is_some());
            room.studio.run(Action::Seek(22_000))?;
            room.play()?;
            room.step(4);
            if paused {
                room.studio.run(Action::Pause)?;
            }
            room.studio.run(Action::Seek(to))?;
            if paused {
                room.play()?;
            }
            room.step(4);
            let at = room.studio.cursor;
            assert!((back..back + 3000).contains(&at), "{to} {at}");
            room.studio.run(Action::Stop)?;
            assert_eq!(room.studio.cursor, back, "{to} {paused}");
        }
    }
    // Begun outside, it plays from the start of the loop.
    let mut room = Room::new()?;
    room.studio.cycle.recall(Some(20_000..30_000));
    room.studio.run(Action::Seek(40_000))?;
    room.play()?;
    room.step(4);
    room.studio.run(Action::Stop)?;
    assert_eq!(room.studio.cursor, 20_000);
    Ok(())
}
#[test]
fn an_edit_that_moves_the_cursor_in_a_pause_counts_as_a_seek() -> Result<()> {
    for goes_on in [true, false] {
        let mut room = Room::new()?;
        rolled(&mut room, 9000..14_000, [0; 2]);
        room.play()?;
        room.step(5);
        room.studio.run(Action::Pause)?;
        room.studio.lend_output();
        room.studio.cursor = 20_000;
        if goes_on {
            room.play()?;
            room.step(20);
            assert!(room.studio.playback.is_some() && room.studio.cursor > 22_000);
        }
        room.studio.run(Action::Stop)?;
        assert_eq!(room.studio.cursor, 20_000);
    }
    Ok(())
}
#[test]
fn another_session_has_no_pause_and_no_place_to_go_back_to() -> Result<()> {
    let mut room = begun(false, 5000)?;
    room.studio.run(Action::Pause)?;
    room.studio.lend_output();
    let path = room.studio.path.clone();
    room.studio.run(Action::Open(path))?;
    assert!(!room.studio.aside && room.studio.began.is_none());
    assert_eq!(room.studio.cursor, 0);
    room.studio.run(Action::Stop)?;
    assert_eq!(room.studio.cursor, 0);
    Ok(())
}
#[test]
fn stop_on_a_control_surface_stops_and_ends_a_pause() -> Result<()> {
    use brotools_surface::{Button, Event};
    for paused in [false, true] {
        let mut room = begun(false, 5000)?;
        if paused {
            room.studio.run(Action::Pause)?;
        }
        let button = Button::Stop;
        for down in [true, false] {
            room.studio.heed(0, Event::Button { button, down }, true);
        }
        assert!(room.studio.playback.is_none() && !room.studio.paused);
        assert_eq!(room.studio.cursor, 5000);
    }
    Ok(())
}
#[cfg(test)]
#[path = "thru_tests.rs"]
mod thru_tests;

/// An output of the session at this channel.
fn output_at(name: &str, first: u16) -> brotools_engine::HardwareOutput {
    let name = name.into();
    brotools_engine::HardwareOutput {
        name,
        first,
        stereo: true,
        ..Default::default()
    }
}
#[test]
fn a_device_opens_again_only_for_channels_it_was_not_asked_for() -> Result<()> {
    let mut room = Room::new()?;
    let mut opened = |outputs: &[(&str, u16)]| -> Result<(usize, String)> {
        let all = outputs.iter().map(|(name, first)| output_at(name, *first));
        room.studio.doc.as_mut().unwrap().outputs = all.collect();
        room.studio.open_out(RATE)?;
        let told = room.studio.silent_outputs().unwrap_or_default();
        Ok((room.opened()[0], told))
    };
    assert_eq!(opened(&[])?, (1, String::new()));
    assert_eq!(opened(&[])?, (1, String::new()));
    // The simulated device has two channels.
    let (count, told) = opened(&[("Cans", 2), ("Desk", 0)])?;
    assert_eq!(count, 2);
    assert!(told.contains("Cans is not heard") && told.contains("no output 3–4"));
    assert!(!told.contains("Desk"));
    // Asked for already, or fewer. Another name is still told, for as long as it is so.
    let (count, told) = opened(&[("Phones", 2)])?;
    assert_eq!(count, 2);
    assert!(told.contains("Phones is not heard") && !told.contains("Cans"));
    assert!(opened(&[("Phones", 2)])?.1.contains("Phones"));
    assert_eq!(opened(&[])?, (2, String::new()));
    assert_eq!(opened(&[("Cans", 4)])?.0, 3);
    Ok(())
}

#[test]
fn a_clip_of_the_list_is_heard_while_a_tried_note_rings() -> Result<()> {
    let mut room = Room::new()?;
    let synth = instrument(&mut room, 480)?;
    let doc = room.studio.doc.as_mut().unwrap();
    // Short enough to be over soon.
    let mut clip = doc.tracks[0].clips[0].clone();
    clip.frames = 2_000;
    clip.props.name = Some("Short".into());
    let row = clip.row();
    doc.loose = vec![clip];
    room.studio.hear_listed(&row);
    assert_eq!(room.studio.status, "Playing Short");
    assert!(room.step(4).iter().any(|x| *x != 0.));
    for _ in 0..400 {
        room.step(1);
        room.studio.editors.sweep();
    }
    assert!(room.studio.editors.ringing.is_empty());
    // The note that rings now is not the clip.
    room.studio.sound_note(synth, 60, 100);
    room.step(4);
    room.studio.status.clear();
    room.studio.hear_listed(&row);
    assert_eq!(room.studio.status, "Playing Short");
    // Asked again while it plays, it ends.
    room.studio.status.clear();
    room.studio.hear_listed(&row);
    assert!(room.studio.status.is_empty());
    for _ in 0..400 {
        room.step(1);
        room.studio.editors.sweep();
    }
    assert!(room.studio.editors.ringing.is_empty());
    Ok(())
}

/// A room with two long clips in the list, the second of a file that is not there.
fn two_listed() -> Result<(Room, [brotools_engine::Row; 2])> {
    let mut room = Room::new()?;
    let mut doc = room.studio.doc.clone().unwrap();
    let mut long = doc.tracks[0].clips[0].clone();
    long.props.name = Some("Long".into());
    let mut gone = long.clone();
    gone.props.name = Some("Gone".into());
    (gone.media, gone.sha256) = ("gone.wav".into(), None);
    let rows = [long.row(), gone.row()];
    doc.loose = vec![long, gone];
    room.studio.arrange("", |d| {
        *d = doc;
        Ok(())
    })?;
    Ok((room, rows))
}
fn retired(room: &Room) -> bool {
    let all = room.studio.editors.ringing.iter();
    all.fold(true, |all, (p, _)| all && p.ctrl.retire.load(Relaxed))
}
#[test]
fn a_clip_that_cannot_be_heard_leaves_the_other_playing() -> Result<()> {
    let (mut room, [long, gone]) = two_listed()?;
    room.studio.hear_listed(&long);
    room.step(4);
    room.studio.hear_listed(&gone);
    assert!(room.studio.status.starts_with("Error"));
    assert!(!retired(&room));
    // It still belongs to its row, and ends there.
    room.studio.status.clear();
    room.studio.hear_listed(&long);
    assert!(room.studio.status.is_empty() && retired(&room));
    Ok(())
}
#[test]
fn a_clip_of_the_list_ends_with_its_session() -> Result<()> {
    let (mut room, [long, _]) = two_listed()?;
    room.studio.hear_listed(&long);
    room.step(4);
    assert!(!retired(&room));
    // The saved session comes back, at the same place.
    let (doc, path) = (room.studio.doc.clone().unwrap(), room.studio.path.clone());
    room.studio.editing.replaces = true;
    room.studio.take_up(doc, path, MediaPool::default())?;
    assert!(retired(&room));
    Ok(())
}

/// What was chosen in an earlier run, with the interface switched off at first.
#[test]
fn a_kept_device_is_waited_for_and_never_replaced_for_recording() -> Result<()> {
    use audio_io::Doubt;
    let mut room = Room::new()?;
    let kept = room._dir.path().join("preferences.json");
    let id = Some("alsa:hw:CARD=Box,DEV=0".to_owned());
    let end = |id: &str, name: &str| audio_io::Endpoint {
        id: id.into(),
        name: name.into(),
        input: true,
        output: true,
        width: Default::default(),
        offers: Default::default(),
    };
    let found = |ends| audio_io::Found {
        endpoints: ends,
        defaults: Default::default(),
        usual: Default::default(),
        skipped: 0,
    };
    let seen = |room: &mut Room, ends| room.studio.io.take(Instant::now(), found(ends));
    let own = || end("alsa:hw:CARD=Box,DEV=0", "Interface 8x8");
    let mut earlier = Studio::default();
    earlier.preferences.file = Some(kept.clone());
    earlier.io.take(Instant::now(), found(vec![own()]));
    for input in [true, false] {
        earlier.io.choose(input, id.clone());
    }
    earlier.io.choose_block(Some(128));
    earlier.keep_devices();
    room.studio.preferences.file = Some(kept.clone());
    room.studio.preferences.load_devices(&mut room.studio.io);
    let io = &room.studio.io;
    assert_eq!((&io.input, &io.output, io.block), (&id, &id, Some(128)));
    assert_eq!(io.doubts(true), Some(Doubt::Unsure));

    let ports = room.studio.ears.ports.take().unwrap();
    room.studio.ears.ports = Some(Ports {
        output: ports.output,
        input: Box::new(move |want, list, out| {
            assert!(want.device.is_some());
            (ports.input)(want, list, out)
        }),
    });
    let opened = |room: &Room| {
        let out = room.studio.ears.out.as_ref();
        out.map(|o| o.1.id.clone()).unwrap_or_default()
    };
    seen(&mut room, vec![]);
    room.play()?;
    room.step(2);
    assert_eq!(opened(&room), "None");
    assert_eq!(room.studio.missing_devices().len(), 2);
    // It is back, but what plays goes on where it is.
    seen(&mut room, vec![own()]);
    room.studio.open_out(RATE)?;
    assert_eq!(opened(&room), "None");
    room.studio.run(Action::Stop)?;
    seen(&mut room, vec![]);
    room.press(1, arm::Press::Record);
    room.step(5);
    let told = "Error · inputs are not heard: input Interface 8x8: the chosen device is not there";
    assert_eq!(room.studio.status, told);
    // Something else under the same ID is not it, and neither is one of two alike.
    seen(&mut room, vec![end("alsa:hw:CARD=Box,DEV=0", "Headset")]);
    room.step(5);
    assert_eq!(room.studio.io.doubts(true), Some(Doubt::Other));
    assert_eq!(room.open(), [true, false]);
    seen(&mut room, vec![own()]);
    room.play()?;
    room.step(5);
    assert!(opened(&room).contains("CARD=Box"));
    assert_eq!(room.open(), [true, true]);
    assert_eq!(room.studio.missing_devices(), Vec::<String>::new());

    let whole = std::fs::read_to_string(&kept)?;
    let first = "\"first_channel\": ";
    for (text, doubt) in [
        (whole.replace("\"device\"", "\"devise\""), Doubt::Damaged),
        (
            whole.replace(&format!("{first}null"), &format!("{first}1")),
            Doubt::Channels,
        ),
        ("{".to_owned(), Doubt::Damaged),
    ] {
        std::fs::write(&kept, text)?;
        room.studio.preferences.load_devices(&mut room.studio.io);
        assert_eq!(room.studio.io.doubts(true), Some(doubt));
    }
    std::fs::write(&kept, whole)?;
    room.studio.preferences.load_devices(&mut room.studio.io);
    let twin = end("alsa:hw:CARD=Box_1,DEV=0", "Interface 8x8");
    seen(&mut room, vec![own(), twin]);
    assert_eq!(room.studio.io.doubts(true), Some(Doubt::Alike));
    room.studio.io.choose(true, id);
    assert_eq!(room.studio.io.doubts(true), None);
    Ok(())
}
/// An interface with four channels each way, whose outputs come back on its inputs after
/// `BACK` frames in the equipment. Both directions count time by one converter.
const BACK: usize = 77;
fn looped(room: &mut Room, sent: &mut Vec<[f32; 4]>) -> [f32; 2 * BLOCK] {
    // A block was captured until 32 frames before it is given out, and one that is asked
    // for is heard 240 frames later.
    let (held, ahead) = (BLOCK + 32, 240);
    let from = sent.len();
    let now = *START.get_or_init(Instant::now)
        + Duration::from_nanos(from as u64 * 1_000_000_000 / 48_000);
    let time = |frames: usize| Duration::from_nanos(frames as u64 * 1_000_000_000 / 48_000);
    if let Some(input) = &mut *room.hardware.input.borrow_mut() {
        let back = |n: usize| (from + n).checked_sub(held + ahead + BACK);
        let all = (0..BLOCK).flat_map(|n| back(n).map_or([0.; 4], |w| sent[w]));
        input.push(&all.collect::<Vec<_>>(), now, time(held));
    }
    let mut out = [0f32; 4 * BLOCK];
    if let Some(output) = &mut *room.hardware.output.borrow_mut() {
        let callback = StreamInstant::ZERO + Duration::from_secs(1) + time(from);
        let playback = callback + time(ahead);
        output.render(&mut out, OutputStreamTimestamp { callback, playback }, now);
    }
    sent.extend(out.as_chunks::<4>().0);
    std::array::from_fn(|n| out[n / 2 * 4 + n % 2])
}
static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
#[test]
fn equipment_in_an_insert_is_heard_in_time() -> Result<()> {
    use brotools_engine::{HardwarePath, Mixdown};
    let path = HardwarePath {
        name: "Comp".into(),
        first: 2,
        stereo: true,
        // To the microsecond, 77 frames.
        offset: 1_604,
        ..Default::default()
    };
    // The same music twice, and the second time through the equipment.
    let play = |through: bool, channels: usize| -> Result<(Room, Vec<f32>)> {
        let mut room = Room::new()?;
        let ports = room.studio.ears.ports.as_mut().unwrap();
        let (outs, ins) = (room.hardware.clone(), room.hardware.clone());
        ports.output = Box::new(move |_| {
            let (out, stage) = Out::prepare("one".into(), 4, 0);
            outs.output.replace(Some(stage));
            Ok(out)
        });
        ports.input = Box::new(move |_, list, out| {
            let (ear, intake) = Ear::prepare("one".into(), list, channels, RATE, out)?;
            ins.input.replace(Some(intake));
            Ok(ear)
        });
        let doc = room.studio.doc.as_mut().unwrap();
        doc.set_hardware(vec![], vec![(None, path.clone())])?;
        if through {
            doc.tracks[1].inserts.push(Insert::to_hardware("Comp"));
        }
        room.studio.ears.stale();
        let (mut sent, mut heard) = (vec![], vec![]);
        for n in 0..180 {
            if n == 60 {
                room.play()?;
            }
            room.studio.poll_playback(&room.ctx);
            room.studio.poll_hosts(&room.ctx);
            let out = match channels {
                4 => looped(&mut room, &mut sent),
                // Nothing of this is told apart.
                _ => [0.; 2 * BLOCK],
            };
            heard.extend(out);
        }
        Ok((room, heard))
    };
    let (_, plain) = play(false, 4)?;
    let (mut room, heard) = play(true, 4)?;
    assert!(
        room.studio.gear_words().is_empty(),
        "{:?}",
        room.studio.gear_words()
    );
    let part = &plain[2 * BLOCK * 90..][..2 * BLOCK * 60];
    let at = heard.windows(64).position(|w| {
        let near = |(a, b): (&f32, &f32)| (a - b).abs() < 1e-5;
        w.iter().zip(part).all(near)
    });
    let at = at.expect("both are in time");
    // It went out, and was waited for.
    let trip = room
        .studio
        .ears
        .out
        .as_ref()
        .unwrap()
        .1
        .gear
        .trip()
        .unwrap();
    assert!(trip >= BLOCK + 32 + 240, "{trip}");
    assert_eq!(at - 2 * BLOCK * 90, 2 * (trip + BACK));
    let most = heard[at..].iter().zip(part).map(|(a, b)| (a - b).abs());
    assert!(most.fold(0., f32::max) < 1e-5);
    // No file is written without it, and what has no channels of its own is told.
    let dir = room._dir.path().to_path_buf();
    let doc = room.studio.doc.clone().unwrap();
    let mix = Mixdown {
        flac: false,
        sources: vec![brotools_engine::MixSource::Master],
        range: None,
        name: "Mix".into(),
        folder: dir.clone(),
        format: brotools_engine::Format::Interleaved,
        depth: brotools_engine::Depth::Int24,
        stems: false,
        rate: None,
    };
    let (mut pool, watch) = (Default::default(), Default::default());
    let made = doc.bounce_mix(
        &room.studio.path,
        &mut pool,
        &mix,
        &Default::default(),
        &watch,
    );
    assert!(made.unwrap_err().to_string().contains("real time"));
    let doc = room.studio.doc.as_mut().unwrap();
    doc.tracks[1].frozen = Some(Box::new(brotools_engine::Frozen {
        made: 1,
        inserts: doc.tracks[1].inserts.len(),
        lead: 0,
        shift: 0,
        clips: vec![],
        more: vec![],
    }));
    assert!(doc.hardware_used().is_empty());
    assert!(!room.studio.needs_real_time());
    let doc = room.studio.doc.as_mut().unwrap();
    doc.tracks[1].frozen = None;
    doc.tracks[0].inserts.push(Insert::to_hardware("Comp"));
    doc.outputs = vec![output_at("Phones", 2)];
    let words = room.studio.gear_words().join("\n");
    assert!(
        words.contains("Kick is inactive") && words.contains("with Phones"),
        "{words}"
    );
    let (room, _) = play(true, 2)?;
    assert!(room.studio.gear_words()[0].contains("lacks its channels"));
    Ok(())
}
