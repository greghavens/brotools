//! A desk of 24 faders behind a program that makes three units of it, with devices
//! made of memory.
use brotools_surface::*;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};

/// What went to the computer and what came from it, by the names of the ports.
#[derive(Default)]
struct Cables {
    to_host: BTreeMap<String, Vec<u8>>,
    from_host: BTreeMap<String, Vec<u8>>,
}
#[derive(Clone)]
struct Program(Arc<Mutex<Cables>>);
struct Cable(Program, Pair);
/// All that the program shows, in no order. The last two are no units.
const PORTS: [&str; 6] = [
    "V-Control XT3",
    "V-Control MIDI Mode",
    "V-Control",
    "V-Control XT-4",
    "V-Pan",
    "V-Control XT-2",
];
impl Ports for Program {
    fn names(&mut self) -> Result<Names, String> {
        let all = PORTS.map(String::from).to_vec();
        Ok(Names {
            inputs: all.clone(),
            outputs: all,
        })
    }
    fn open(&mut self, pair: &Pair) -> Result<Box<dyn Port>, String> {
        Ok(Box::new(Cable(self.clone(), pair.clone())))
    }
}
impl Port for Cable {
    fn read(&mut self, into: &mut Vec<u8>) -> Result<(), String> {
        let mut all = self.0.0.lock().unwrap();
        into.append(all.to_host.entry(self.1.input.clone()).or_default());
        Ok(())
    }
    fn write(&mut self, bytes: &[u8]) -> Result<(), String> {
        let mut all = self.0.0.lock().unwrap();
        let to = all.from_host.entry(self.1.output.clone()).or_default();
        to.extend(bytes);
        Ok(())
    }
    fn check(&mut self) -> Result<(), String> {
        Ok(())
    }
}
fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}
fn has(all: &[u8], bytes: &[u8]) -> bool {
    all.windows(bytes.len()).any(|w| w == bytes)
}

#[test]
fn one_choice_sets_up_all_units_of_a_desk() {
    let all = built_in();
    let profile = |name: &str| {
        let name = format!("Digidesign {name} through a bridge");
        all.iter().find(|p| p.name == name).unwrap()
    };
    for (name, units) in [
        ("Control 24", 3),
        ("C24", 3),
        ("ProControl", 1),
        ("D-Command", 1),
        ("D-Command with a Fader Module", 3),
        ("003", 1),
    ] {
        assert_eq!(profile(name).units, units, "{name}");
    }
    let mut program = Program(Arc::default());
    let names = program.names().unwrap();
    let desk = profile("Control 24");
    let pairs = (0..3).map(|n| desk.find(n, &names)).collect::<Vec<_>>();
    let own = ["V-Control", "V-Control XT-2", "V-Control XT3"];
    assert_eq!(pairs.iter().map(|p| &p.input).collect::<Vec<_>>(), own);
    assert_eq!(pairs.iter().map(|p| &p.output).collect::<Vec<_>>(), own);
    // Without the program nothing is taken in its place.
    assert_eq!(desk.find(0, &Names::default()), Pair::default());

    let mut driver = Driver::new(program.clone(), desk, pairs).unwrap();
    driver.poll(ms(0));
    let say = |port: &str, bytes: &[u8]| {
        let mut all = program.0.lock().unwrap();
        all.to_host.entry(port.into()).or_default().extend(bytes);
    };
    // The first unit has the transport, the others are extenders.
    for (port, model) in own.into_iter().zip([0x14, 0x15, 0x15]) {
        say(
            port,
            &[0xf0, 0, 0, 0x66, model, 3, 1, 2, 3, 4, 5, 6, 7, 0xf7],
        );
    }
    let track = |i: u64| Track {
        id: 100 + i,
        name: format!("T{i}"),
        fader: if i == 23 { 1. } else { 0. },
        ..Track::default()
    };
    let state = State {
        tracks: (0..30).map(track).collect(),
        ..State::default()
    };
    assert_eq!(driver.poll(ms(10)).len(), 3);
    driver.show(&state, ms(10));
    // The motor of the last fader goes up, on its own unit alone.
    let up = [0xe7, 0x7f, 0x7f];
    let sent = |port: &str| program.0.lock().unwrap().from_host[port].clone();
    let rises = own.map(|port| has(&sent(port), &up));
    assert_eq!(rises, [false, false, true]);
    assert!(has(&sent(own[2]), b"T23"));
    // Hands on the last strip, and on Play.
    say(own[2], &[0x90, 0x6f, 0x7f, 0xe7, 0, 0x20]);
    say(own[0], &[0x90, 0x5e, 0x7f]);
    let events = driver.poll(ms(20));
    let last = Target::Track(123);
    assert!(events.contains(&Event::Touch {
        on: last,
        held: true
    }));
    let moved = |e: &Event| matches!(e, Event::Fader { on, .. } if *on == last);
    assert!(events.iter().any(moved), "{events:?}");
    let play = |e: &Event| {
        matches!(
            e,
            Event::Button {
                button: Button::Play,
                down: true,
                ..
            }
        )
    };
    assert!(events.iter().any(play), "{events:?}");
}
