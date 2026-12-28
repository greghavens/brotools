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

#[test]
fn a_new_driver_gives_a_002_time_to_fall_asleep() {
    let (devices, mut driver) = desk("digi002", 1);
    let opened = |at: u64, driver: &mut Driver<Desk>| {
        driver.poll(ms(at));
        devices[0].lock().unwrap().opened
    };
    // An earlier one may have closed the port a moment ago.
    assert_eq!(opened(60_000, &mut driver), 0);
    assert_eq!(opened(69_999, &mut driver), 0);
    assert_eq!(opened(70_000, &mut driver), 1);
    driver.reconnect(0, ms(77_000));
    // Closing it took three seconds.
    assert_eq!(opened(80_000, &mut driver), 1);
    assert_eq!(opened(89_999, &mut driver), 1);
    assert_eq!(opened(90_000, &mut driver), 2);
}

#[test]
fn a_002_rests_after_a_failed_connection() {
    let (devices, mut driver) = desk("digi002", 1);
    driver.poll(ms(0));
    devices[0].lock().unwrap().attached = false;
    driver.poll(ms(10_000));
    assert!(driver.error(0).is_some());
    devices[0].lock().unwrap().attached = true;
    // The attempt itself took three seconds.
    for (at, opened) in [(13_000, 0), (22_999, 0), (23_000, 1)] {
        driver.poll(ms(at));
        assert_eq!(devices[0].lock().unwrap().opened, opened, "{at}");
    }
    // So did this one, and the desk wakes up from there.
    let mut drawn = |at| {
        driver.poll(ms(at));
        driver.show(&state(), ms(at));
        !devices[0].lock().unwrap().from_host.is_empty()
    };
    assert!(!drawn(26_000));
    assert!(!drawn(30_999));
    assert!(drawn(31_000));
}
