//! Connection and reconnection over ports made of memory.
use brotools_surface::*;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

/// One device and the cable to it.
#[derive(Default)]
struct Device {
    attached: bool,
    /// The system has noticed, which can be later than the fact.
    listed: bool,
    opened: usize,
    to_host: Vec<u8>,
    from_host: Vec<u8>,
}
type Shared = Arc<Mutex<Device>>;
struct Desk(Vec<Shared>);
struct Cable(Shared);

impl Ports for Desk {
    fn names(&mut self) -> Result<Names, String> {
        let names: Vec<_> = (0..self.0.len()).map(|i| i.to_string()).collect();
        Ok(Names {
            inputs: names.clone(),
            outputs: names,
        })
    }
    fn open(&mut self, pair: &Pair) -> Result<Box<dyn Port>, String> {
        let at: usize = pair.input.parse().map_err(|_| "no such port")?;
        let mut device = self.0[at].lock().unwrap();
        if !device.attached {
            return Err("not connected".into());
        }
        device.opened += 1;
        device.to_host.clear();
        Ok(Box::new(Cable(self.0[at].clone())))
    }
}
impl Port for Cable {
    fn read(&mut self, into: &mut Vec<u8>) -> Result<(), String> {
        into.append(&mut self.0.lock().unwrap().to_host);
        Ok(())
    }
    fn write(&mut self, bytes: &[u8]) -> Result<(), String> {
        let mut device = self.0.lock().unwrap();
        if !device.attached {
            return Err("write failed".into());
        }
        device.from_host.extend(bytes);
        Ok(())
    }
    fn check(&mut self) -> Result<(), String> {
        let listed = self.0.lock().unwrap().listed;
        listed.then_some(()).ok_or("unplugged".into())
    }
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}
fn profile(protocol: &str, units: usize) -> Profile {
    let text = format!("schema=1\nname=\"T\"\nprotocol=\"{protocol}\"\nunits={units}");
    Profile::parse(&text).unwrap()
}
fn desk(protocol: &str, units: usize) -> (Vec<Shared>, Driver<Desk>) {
    let device = || Device {
        attached: true,
        listed: true,
        ..Device::default()
    };
    let devices: Vec<_> = (0..units).map(|_| Arc::new(Mutex::new(device()))).collect();
    let mut ports = Desk(devices.clone());
    let names = ports.names().unwrap();
    let pairs = names.inputs.into_iter().zip(names.outputs);
    let pairs = pairs.map(|(input, output)| Pair { input, output });
    let driver = Driver::new(ports, &profile(protocol, units), pairs.collect());
    (devices, driver.unwrap())
}
fn state() -> State {
    State {
        tracks: vec![Track {
            id: 7,
            fader: 1.,
            ..Track::default()
        }],
        ..State::default()
    }
}
fn link(up: bool) -> Event {
    Event::Link { unit: 0, up }
}

#[test]
fn a_replugged_unit_is_found_and_redrawn() {
    let (devices, mut driver) = desk("mackie_control", 1);
    assert_eq!(driver.poll(ms(0)), []);
    let answer = b"\xf0\0\0\x66\x14\x03ABCDEFG\xf7\x90\x68\x7f";
    devices[0].lock().unwrap().to_host.extend(answer);
    driver.show(&state(), ms(0));
    let on = Target::Track(7);
    let touch = |held| Event::Touch { on, held };
    assert_eq!(driver.poll(ms(10)), [link(true), touch(true)]);
    driver.show(&state(), ms(10));
    {
        let mut device = devices[0].lock().unwrap();
        (device.attached, device.listed) = (false, false);
    }
    // Nothing to send, so only the check can notice.
    driver.show(&state(), ms(20));
    assert_eq!(driver.poll(ms(4999)), []);
    assert_eq!(driver.poll(ms(5000)), [touch(false), link(false)]);
    assert_eq!(driver.error(0), Some("unplugged"));
    assert_eq!(driver.poll(ms(5001)), []);
    assert_eq!(driver.error(0), Some("not connected"));
    {
        let mut device = devices[0].lock().unwrap();
        (device.attached, device.listed) = (true, true);
        device.from_host.clear();
    }
    driver.poll(ms(6000));
    assert_eq!(devices[0].lock().unwrap().opened, 1, "waits between tries");
    driver.poll(ms(7001));
    assert_eq!(
        (driver.error(0), devices[0].lock().unwrap().opened),
        (None, 2)
    );
    devices[0].lock().unwrap().to_host.extend(answer);
    assert_eq!(driver.poll(ms(7100))[0], link(true));
    devices[0].lock().unwrap().to_host.extend([0x90, 0x68, 0]);
    driver.poll(ms(7200));
    driver.show(&state(), ms(7200));
    let sent = &devices[0].lock().unwrap().from_host;
    assert!(sent.windows(3).any(|w| w == [0xe0, 0x7f, 0x7f]));
}

#[test]
fn a_failed_write_closes_the_port() {
    let (devices, mut driver) = desk("mackie_control", 1);
    driver.poll(ms(0));
    devices[0].lock().unwrap().attached = false;
    driver.show(&state(), ms(1000));
    assert_eq!(driver.error(0), Some("write failed"));
    devices[0].lock().unwrap().attached = true;
    driver.poll(ms(2999));
    assert_eq!(devices[0].lock().unwrap().opened, 1);
    driver.poll(ms(3000));
    assert_eq!(devices[0].lock().unwrap().opened, 2);
}

#[test]
fn a_silent_hui_gets_a_new_port_and_a_silent_mackie_does_not() {
    for (protocol, opened) in [("hui", 3), ("mackie_control", 1)] {
        let (devices, mut driver) = desk(protocol, 1);
        for at in (0..=12_500).step_by(250) {
            driver.poll(ms(at));
            driver.show(&state(), ms(at));
        }
        assert_eq!(devices[0].lock().unwrap().opened, opened, "{protocol}");
    }
}

#[test]
fn one_lost_unit_leaves_the_others_working() {
    let (devices, mut driver) = desk("hui", 2);
    devices[1].lock().unwrap().attached = false;
    driver.poll(ms(0));
    assert!(driver.error(0).is_none() && driver.error(1).is_some());
    devices[0].lock().unwrap().to_host.extend([0x90, 0, 0x7f]);
    assert_eq!(driver.poll(ms(1)), [link(true)]);
    assert!(driver.surface().answered(0) && !driver.surface().answered(1));
    let wrong = Driver::new(Desk(vec![]), &profile("hui", 2), vec![Pair::default()]);
    assert!(wrong.is_err());
}

/// Against bytes written by hand from the published tables of messages.
#[test]
fn a_digi_002_and_a_003_are_read_and_drawn_on() {
    let has = |out: &[u8], bytes: &[u8]| out.windows(bytes.len()).any(|w| w == bytes);
    let button = |button, down| Event::Button { button, down };
    let touch = |held| Event::Touch {
        on: Target::Track(7),
        held,
    };
    let fader = |position| Event::Fader {
        on: Target::Track(7),
        position,
    };
    let mut state = state();
    state.tracks[0].name = "Track 1".into();
    state.tracks[0].pot = Pot::Pan(0.);
    state.tracks[0].solo = true;
    state.lights.insert(Button::Play);

    let (devices, mut driver) = desk("digi002", 1);
    let drawn = |driver: &mut Driver<Desk>, state: &State, at| {
        driver.show(state, ms(at));
        std::mem::take(&mut devices[0].lock().unwrap().from_host)
    };
    let hear = |driver: &mut Driver<Desk>, bytes: &[u8], at| {
        devices[0].lock().unwrap().to_host.extend(bytes);
        driver.poll(ms(at))
    };
    // It may still fall asleep, and then takes a while to wake up.
    for at in [0, 9999, 10_000, 10_001, 15_000] {
        driver.poll(ms(at));
        assert_eq!(devices[0].lock().unwrap().opened, usize::from(at >= 10_000));
        assert!(drawn(&mut driver, &state, at).is_empty());
    }
    let out = drawn(&mut driver, &state, 15_001);
    // Both halves of a position behind one status byte, or it is ignored.
    for bytes in [
        &[0xb0, 0, 0x7f, 0x20, 0x70][..],
        b"\xf0\x13\x00\x40\x00\x78\x00Trc1\xf7",
        &[0xf0, 0x13, 0, 0, 0, 1, 0, 0xf7],
        &[0x90, 2, 0x40],
        &[0x90, 10, 0x4e],
    ] {
        assert!(has(&out, bytes), "{bytes:x?} in {out:x?}");
    }
    assert!(drawn(&mut driver, &state, 15_002).is_empty());
    let events = hear(
        &mut driver,
        &[0x90, 5, 0x40, 0xb0, 0, 0x40, 0x20, 0x10],
        15_010,
    );
    assert_eq!(events, [link(true), touch(true), fader(513. / 1023.)]);
    // The motor would take it back, so it is told where the hand left it.
    assert!(hear(&mut driver, &[0x90, 5, 0], 15_020).is_empty());
    let out = std::mem::take(&mut devices[0].lock().unwrap().from_host);
    assert_eq!(out, [0xb0, 0, 0x40, 0x20, 0x10]);
    drawn(&mut driver, &state, 15_200);
    assert_eq!(hear(&mut driver, &[], 15_201), [touch(false)]);
    let switches = [
        (2, 11, Button::ChannelInsert),
        (3, 11, Button::ChannelPanSend),
        (1, 13, Button::MasterFaders),
        (0, 14, Button::PluginWindow),
    ];
    for (number, bank, key) in switches {
        let bytes = [0x90, number, bank | 0x40, number, bank];
        assert_eq!(
            hear(&mut driver, &bytes, 15_220),
            [button(key, true), button(key, false)]
        );
        state.lights.insert(key);
    }
    let out = drawn(&mut driver, &state, 15_225);
    for (number, bank, _) in switches {
        assert!(has(&out, &[0x90, number, bank | 0x40]));
    }
    // Halves that do not belong together are no position.
    let halves = [0x90, 5, 0x40, 0xb0, 0, 0x7f, 0xf6, 0xb0, 0x20, 0x70];
    assert_eq!(hear(&mut driver, &halves, 15_300), [touch(true)]);

    let (devices, mut driver) = desk("digi003", 1);
    driver.poll(ms(0));
    driver.show(&state, ms(0));
    let out = std::mem::take(&mut devices[0].lock().unwrap().from_host);
    for bytes in [
        &[0xb0, 0x38, 0x7f][..],
        b"\xf0\x13\x02\x40\x10\x7f\x00Track 1\xf7",
        &[0xf0, 0x13, 2, 0, 0, 0x20, 0xf7],
        &[0x90, 1, 0x20],
        &[0x90, 10, 0x2e],
    ] {
        assert!(has(&out, bytes), "{bytes:x?} in {out:x?}");
    }
    for (number, bank, _) in switches {
        assert!(has(&out, &[0x90, number, bank | 0x20]));
    }
    // A fader, Play, and the sprung ring to the right and back, with Fast Forward
    // pressed and let go meanwhile.
    let bytes = [
        0x90, 3, 0x40, 0xb0, 0x38, 0x7f, 0x90, 3, 0, 10, 0x4e, 10, 0x0e, 0xb0, 0x5e, 9, 0x90, 8,
        0x4e, 8, 0x0e, 0xb0, 0x5e, 8,
    ];
    devices[0].lock().unwrap().to_host.extend(bytes);
    let events = driver.poll(ms(1));
    let wanted = [
        link(true),
        touch(true),
        fader(1.),
        touch(false),
        button(Button::Play, true),
        button(Button::Play, false),
        button(Button::Forward, true),
        button(Button::Forward, false),
    ];
    assert_eq!(events, wanted);
    for (number, bank, key) in switches {
        devices[0]
            .lock()
            .unwrap()
            .to_host
            .extend([0x90, number, bank | 0x40, number, bank]);
        assert_eq!(driver.poll(ms(2)), [button(key, true), button(key, false)]);
    }
}
