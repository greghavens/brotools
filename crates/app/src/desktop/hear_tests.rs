//! Listening on simulated streams in virtual time. No device is ever opened.
use super::*;
use brotools_engine::{Input, Track};
use cpal::{OutputStreamTimestamp, StreamInstant};
use listen::Monitor;
use multitrack::tests::backing;

const RATE: u32 = 48000;
const BLOCK: usize = 256;
struct Room {
    studio: Studio,
    ctx: egui::Context,
    /// The output stream now open, and how many were opened.
    output: Option<Renderer>,
    input: Option<Monitor>,
    opened: [usize; 2],
    fail: bool,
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
        Ok(Self {
            studio,
            ctx: egui::Context::default(),
            output: None,
            input: None,
            opened: [0; 2],
            fail: false,
            now: Duration::from_secs(1),
            _dir: dir,
        })
    }
    fn stream(player: Player) -> (Playback, Renderer) {
        let (plug, socket) = overdub::socket();
        let (mixer, inserts) = (player.mixer(), player.controls());
        let renderer = Renderer::new(player, 2, 0, None, socket);
        let playback = Playback {
            stream: None,
            plug,
            ctrl: renderer.ctrl.clone(),
            mixer,
            inserts,
        };
        (playback, renderer)
    }
    /// What the Play button does, on a simulated output.
    fn play(&mut self) -> Result<()> {
        let doc = self.studio.doc.clone().unwrap();
        let player = self.studio.player(&doc)?;
        self.studio.ears.close();
        let (playback, renderer) = Self::stream(player);
        (self.studio.playback, self.output) = (Some(playback), Some(renderer));
        self.studio.paused = false;
        self.studio.prepared = self.studio.setup();
        Ok(())
    }
    fn poll(&mut self) {
        let (output, input) = (&mut self.output, &mut self.input);
        let [outputs, inputs] = &mut self.opened;
        let fail = self.fail;
        self.studio.poll_playback(&self.ctx);
        self.studio.listen_with(
            &self.ctx,
            |player, _| {
                let (playback, renderer) = Self::stream(player);
                *output = Some(renderer);
                *outputs += 1;
                Ok(playback)
            },
            |want, out| {
                *inputs += 1;
                if fail {
                    return Err("no such input".into());
                }
                let (ear, monitor) = Ear::prepare(&want.list, 4, out);
                *input = Some(monitor);
                Ok(ear)
            },
        );
    }
    /// A frame of the window, then both callbacks. Input n is n + 1 tenths.
    fn step(&mut self, blocks: usize) -> Vec<f32> {
        let mut out = vec![0f32; 2 * BLOCK];
        for _ in 0..blocks {
            self.poll();
            if let Some(input) = &mut self.input {
                input.hear(&[0.1f32, 0.2, 0.3, 0.4].repeat(BLOCK));
            }
            out.fill(0.);
            if let Some(output) = &mut self.output {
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
    assert_eq!(room.opened, [0; 2]);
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
    assert_eq!(room.opened, [1; 2]);
    // The last one off closes both streams.
    room.press(1, arm::Press::Record);
    room.press(2, arm::Press::Record);
    room.step(3);
    assert!(every(&room.step(1), [0.; 2]));
    thread::sleep(REST);
    room.step(2);
    assert!(room.studio.ears.ear.is_none() && room.studio.ears.idle.is_none());
    Ok(())
}
#[test]
fn an_armed_track_plays_its_recording_unless_in_input_only() -> Result<()> {
    let mut room = Room::new()?;
    room.press(1, arm::Press::Record);
    room.step(5);
    room.play()?;
    let both = room.step(4);
    // Auto Input opens no input for ordinary playback.
    assert!(room.studio.ears.ear.is_none() && room.studio.ears.idle.is_none());
    assert_eq!(room.opened, [1; 2]);
    assert!(both.iter().any(|x| *x != 0.));
    // The button works while playing, both ways, in the same output stream.
    room.studio.doc.as_mut().unwrap().tracks[0].mute = true;
    room.studio.mix();
    room.step(10);
    assert_ne!(room.level(1)[0][0], 0.1);
    room.press(1, arm::Press::Input);
    assert!(every(&room.step(12), [0.1; 2]));
    assert_eq!(room.opened, [1, 2]);
    thread::sleep(REST);
    room.step(80);
    assert_eq!(room.level(1), [[0.1; 2]; 2]);
    room.press(1, arm::Press::Input);
    let out = room.step(12);
    assert!(!every(&out, [0.1; 2]) && out.iter().any(|x| *x != 0.));
    // It opens once more after it was closed.
    thread::sleep(REST);
    room.step(2);
    assert!(room.studio.ears.ear.is_none());
    room.press(1, arm::Press::Input);
    assert!(every(&room.step(12), [0.1; 2]));
    assert_eq!(room.opened, [1, 3]);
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
    assert_eq!(room.opened, [0, 1]);
    Ok(())
}
#[test]
fn a_device_that_fails_is_told_once_and_tried_after_a_change() -> Result<()> {
    let mut room = Room::new()?;
    room.fail = true;
    room.press(1, arm::Press::Record);
    room.step(5);
    assert_eq!(room.opened, [1; 2]);
    let status = &room.studio.status;
    assert_eq!(
        status,
        "Error · inputs are not heard: the default input: no such input"
    );
    assert!(room.studio.ears.idle.is_none());
    room.fail = false;
    room.press(2, arm::Press::Record);
    room.step(5);
    assert_eq!(room.opened, [2; 2]);
    // Unplugged.
    let ear = room.studio.ears.ear.as_ref().unwrap();
    ear.failed.store(true, Relaxed);
    room.step(5);
    assert_eq!(room.opened, [2; 2]);
    assert_eq!(
        room.studio.status,
        "Error · inputs are not heard: the default input stopped"
    );
    // Plugged in again, and the devices refreshed.
    room.studio.io.scans += 1;
    assert!(every(&room.step(10), [0.4, 0.5]));
    assert_eq!(room.opened, [3; 2]);
    Ok(())
}
#[test]
fn another_input_or_device_opens_anew() -> Result<()> {
    let mut room = Room::new()?;
    room.press(1, arm::Press::Record);
    room.step(5);
    let choice = arm::Choice::Input(Some(Input {
        first: 3,
        stereo: false,
    }));
    room.studio.choose_source(1, choice);
    assert!(every(&room.step(12), [0.4; 2]));
    room.studio.io.input = Some("other".into());
    room.step(5);
    assert_eq!(room.opened, [3; 2]);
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
    assert_eq!(room.opened, [1; 2]);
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
