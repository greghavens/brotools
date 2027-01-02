//! Generated control desk frames and simulated ports. No device access.
use brotools_surface::*;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

const ONE: Target = Target::Track(100);
fn simulated() -> Vec<Profile> {
    [
        ("Digidesign Control 24", "control24"),
        ("Digidesign ProControl", "pro_control"),
    ]
    .into_iter()
    .map(|(name, protocol)| {
        Profile::parse(&format!(
            "schema=1\nname='{name}'\nprotocol='{protocol}'\nunits=1\n"
        ))
        .unwrap()
    })
    .collect()
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}
fn hex(text: &str) -> Vec<u8> {
    let digit = |i| u8::from_str_radix(&text[i..i + 2], 16).unwrap();
    (0..text.len()).step_by(2).map(digit).collect()
}
fn tracks(n: u64) -> State {
    let track = |i| Track {
        id: 100 + i,
        name: format!("Track {i}"),
        ..Track::default()
    };
    State {
        tracks: (0..n).map(track).collect(),
        ..State::default()
    }
}
fn has(out: &[u8], bytes: &[u8]) -> bool {
    out.windows(bytes.len()).any(|w| w == bytes)
}
fn frame(kind: u8, counter: u32, ack: u32, retry: u16, count: u8, body: &[u8]) -> Vec<u8> {
    let sum: u16 = body.iter().map(|b| u16::from(*b)).sum();
    let mut out = (16 + body.len() as u16).to_be_bytes().to_vec();
    out.extend(sum.to_be_bytes());
    out.extend(counter.to_be_bytes());
    out.extend(ack.to_be_bytes());
    out.extend(retry.to_be_bytes());
    out.extend([kind, count]);
    out.extend(body);
    out
}
fn announce(kind: u8, name: &[u8], owner: [u8; 6]) -> Vec<u8> {
    let mut body = [0; 34];
    body[..6].copy_from_slice(&owner);
    body[24..24 + name.len()].copy_from_slice(name);
    frame(kind, 1, 0, 0, 1, &body)
}
#[derive(Clone, Debug)]
struct Sent {
    kind: u8,
    counter: u32,
    ack: u32,
    retry: u8,
    count: u8,
    body: Vec<u8>,
}
fn frames(mut bytes: &[u8]) -> Vec<Sent> {
    let mut out = vec![];
    while !bytes.is_empty() {
        let (one, rest) = bytes.split_at(usize::from(bytes[0]) << 8 | usize::from(bytes[1]));
        let word = |at: usize| u32::from_be_bytes(one[at..at + 4].try_into().unwrap());
        let body = one[16..].to_vec();
        assert_eq!(
            one,
            frame(one[14], word(4), word(8), one[13].into(), one[15], &body)
        );
        out.push(Sent {
            kind: one[14],
            counter: word(4),
            ack: word(8),
            retry: one[13],
            count: one[15],
            body,
        });
        bytes = rest;
    }
    out
}
fn surface(name: &str) -> Surface {
    let profile = simulated().into_iter().find(|p| p.name == name);
    Surface::new(&profile.unwrap()).unwrap()
}
/// Answers every frame until nothing more comes. Returns all bodies.
fn settle(s: &mut Surface, state: &State, now: Duration) -> Vec<u8> {
    let mut all = vec![];
    loop {
        let sent = frames(&s.output(0));
        if sent.is_empty() {
            return all;
        }
        assert!(sent.len() == 1, "one frame at a time");
        for f in sent {
            assert_eq!(f.kind, 0);
            assert!(f.count <= 48 && f.body.len() <= 300);
            all.extend(&f.body);
            s.receive(0, &frame(0xa0, 0, f.counter, 0, 0, &[]), now);
        }
        s.show(state, now);
    }
}
fn ready(name: &str, state: &State) -> (Surface, Vec<u8>) {
    let mut s = surface(name);
    s.connect(0, ms(0));
    s.show(state, ms(0));
    assert_eq!(s.output(0), [0u8; 0], "the desk speaks first");
    let own: &[u8] = if name.ends_with("24") {
        b"CNTRL|24"
    } else {
        b"MAINUNIT"
    };
    s.receive(0, &announce(0xe0, own, [0; 6]), ms(0));
    s.show(state, ms(0));
    assert_eq!(s.output(0), hex("0010000000000000000000000000e200"));
    s.show(state, ms(1));
    assert_eq!(s.output(0), [0u8; 0], "it is not awake yet");
    s.receive(0, &frame(0xa0, 0, 0, 0, 0, &[]), ms(1));
    assert_eq!(s.events(), [Event::Link { unit: 0, up: true }]);
    s.show(state, ms(1));
    let drawn = settle(&mut s, state, ms(1));
    (s, drawn)
}
fn step(s: &mut Surface, state: &State, expected: &[u8]) {
    s.show(state, ms(2));
    assert_eq!(settle(s, state, ms(2)), expected);
}

#[test]
fn a_pro_control_has_its_own_addresses() {
    let mut state = tracks(9);
    let (mut s, drawn) = ready("Digidesign ProControl", &state);
    assert!(has(&drawn, b"\xf0\x13\x00\x40\x27\x00Track 7 \xf7"));
    assert!(!has(&drawn, b"Track 8"), "it has eight strips");
    state.tracks[7].value = "-6.0".into();
    step(&mut s, &state, b"\xf0\x13\x00\x40\x07\x00-6.0    \xf7");
    // Automation is in another zone than on the Control|24.
    s.receive(0, &frame(0, 1, 0, 0, 1, &[0x90, 0x17, 0x48]), ms(3));
    let write = |down| Event::Button {
        button: Button::AutoWrite,
        down,
    };
    assert_eq!(s.events(), [write(true)]);
    s.receive(0, &frame(0, 2, 0, 0, 1, &[0x90, 0x17, 8]), ms(3));
    assert_eq!(s.events(), [write(false)]);
    s.receive(0, &frame(0, 3, 0, 0, 1, &[0x90, 9, 0x47]), ms(5));
    assert_eq!(
        s.events(),
        [Event::Touch {
            on: Target::Track(107),
            held: true
        }]
    );
    for mut profile in simulated() {
        profile.strips = Some(32);
        assert!(Surface::new(&profile).is_err());
    }
}

#[test]
fn every_frame_with_state_is_of_the_acknowledged_kind() {
    // Meters in particular. The module says why.
    let mut state = tracks(24);
    for name in ["Digidesign Control 24", "Digidesign ProControl"] {
        let (mut s, _) = ready(name, &state);
        for n in 0..200u16 {
            let level = -f32::from(n % 60);
            state.tracks.iter_mut().for_each(|t| t.peak = [level; 2]);
            s.show(&state, ms(10));
            let sent = frames(&s.output(0));
            assert!(sent.len() <= 1);
            for f in &sent {
                assert_eq!(f.kind, 0);
                assert!(has(&f.body, &[0x10]));
            }
            // Without its answer nothing follows, however often we ask.
            s.show(&state, ms(11));
            assert_eq!(s.output(0), [0u8; 0]);
            for f in sent {
                s.receive(0, &frame(0xa0, 0, f.counter, 0, 0, &[]), ms(12));
            }
            settle(&mut s, &state, ms(12));
        }
    }
}

#[test]
fn other_desks_are_never_woken() {
    for name in [
        &b"D-CMD-M "[..],
        b"D-CMD-F ",
        b"C24",
        b"CNTRL|25",
        b"CNTRL|24X",
        b"MAINUNIT",
        b"",
    ] {
        let mut s = surface("Digidesign Control 24");
        s.connect(0, ms(0));
        s.receive(0, &announce(0xe0, name, [0; 6]), ms(0));
        s.receive(0, &announce(0xe1, name, [1; 6]), ms(0));
        s.show(&tracks(1), ms(0));
        assert_eq!(s.output(0), [0u8; 0]);
    }
    // Nor one that works for another computer.
    let mut s = surface("Digidesign Control 24");
    s.connect(0, ms(0));
    s.receive(0, &announce(0xe1, b"CNTRL|24", [1; 6]), ms(0));
    s.receive(0, &frame(0, 1, 0, 0, 1, &[0x90, 0x10, 0x5c]), ms(0));
    assert_eq!((s.output(0), s.events()), (vec![], vec![]));
}

#[test]
fn ports_that_are_not_for_it_are_refused() {
    struct Plain;
    impl Ports for Plain {
        fn names(&mut self) -> Result<Names, String> {
            Ok(Names::default())
        }
        fn open(&mut self, _: &Pair) -> Result<Box<dyn Port>, String> {
            panic!("opened")
        }
    }
    for profile in simulated() {
        assert_eq!(
            built_in().iter().any(|p| p.protocol == profile.protocol),
            cfg!(target_os = "linux")
        );
        let port = String::from("DigiNet (local desk helper)");
        let pair = Pair {
            input: port.clone(),
            output: port,
        };
        assert_eq!(
            Midi::default().carries(profile.protocol, &pair),
            cfg!(target_os = "linux")
        );
        assert!(!Udp::network().carries(profile.protocol, &pair));
        let refused = Driver::new(Plain, &profile, vec![Pair::default()]);
        assert!(refused.is_err());
        let pair = Pair::default();
        assert!(!Midi::default().carries(profile.protocol, &pair));
        assert!(!Udp::network().carries(profile.protocol, &pair));
    }
}

#[test]
fn a_lost_frame_is_sent_again_and_a_dead_desk_let_go() {
    let mut state = tracks(1);
    let (mut s, _) = ready("Digidesign Control 24", &state);
    state.tracks[0].mute = true;
    s.show(&state, ms(10));
    let first = frames(&s.output(0)).remove(0);
    s.show(&state, ms(109));
    assert_eq!(s.output(0), [0u8; 0]);
    s.show(&state, ms(110));
    let again = frames(&s.output(0)).remove(0);
    assert_eq!((again.counter, again.retry), (first.counter, 1));
    assert_eq!(again.body, first.body);
    // Another frame's answer is not this one's.
    let other = frame(0xa0, 0, first.counter + 1, 0, 0, &[]);
    s.receive(0, &other, ms(111));
    s.receive(0, &frame(0, 7, 0, 0, 1, &[0x90, 9, 0x40]), ms(111));
    s.events();
    for n in 2..=11 {
        s.show(&state, ms(10 + 100 * n));
        s.output(0);
    }
    let touch = Event::Touch {
        on: ONE,
        held: false,
    };
    let down = Event::Link { unit: 0, up: false };
    assert_eq!(s.events(), [touch, down]);
    s.output(0);
    // It comes back by itself and is drawn afresh.
    s.receive(0, &announce(0xe0, b"CNTRL|24", [0; 6]), ms(2000));
    s.show(&state, ms(2000));
    assert_eq!(frames(&s.output(0))[0].kind, 0xe2);
    s.receive(0, &frame(0xa0, 0, 0, 0, 0, &[]), ms(2001));
    s.show(&state, ms(2001));
    assert!(has(&settle(&mut s, &state, ms(2001)), &[0x90, 8, 0x40]));
}

#[test]
fn a_repeated_frame_counts_once_and_a_damaged_one_not_at_all() {
    let (mut s, _) = ready("Digidesign Control 24", &tracks(1));
    let press = |retry| frame(0, 9, 0, retry, 1, &[0x90, 7, 0x40]);
    s.receive(0, &press(0), ms(2));
    s.receive(0, &press(3), ms(3));
    s.receive(0, &press(0), ms(3));
    let key = StripKey::Solo;
    assert_eq!(s.events(), [Event::Strip { track: 100, key }]);
    let acks = frames(&s.output(0));
    assert_eq!(acks.len(), 3, "all are acknowledged, or it goes on");
    assert!(acks.iter().all(|f| (f.kind, f.ack) == (0xa0, 9)));
    let mut bad = frame(0, 10, 0, 0, 1, &[0x90, 7, 0x40]);
    bad[17] ^= 1;
    s.receive(0, &bad, ms(4));
    assert_eq!((s.output(0), s.events()), (vec![], vec![]));
    // Cut anywhere, it is still one frame.
    let whole = frame(0, 11, 0, 0, 1, &[0x90, 7, 0x40]);
    for b in &whole {
        s.receive(0, &[*b], ms(5));
    }
    assert_eq!(s.events().len(), 1);
    // Impossible lengths are thrown away with what follows them.
    s.receive(0, &[0, 3, 1, 2, 3], ms(6));
    s.receive(0, &[0xff, 0xff, 0], ms(6));
    s.receive(0, &frame(0, 12, 0, 0, 1, &[0x90, 7, 0x40]), ms(6));
    assert_eq!(s.events().len(), 1);
}

#[test]
fn a_fader_stays_where_the_hand_left_it() {
    let mut state = tracks(1);
    let (mut s, _) = ready("Digidesign Control 24", &state);
    let before = state.clone();
    let hand = |s: &mut Surface, n, body: &[u8], at| {
        s.receive(0, &frame(0, n, 0, 0, 1, body), ms(at));
        s.show(&before, ms(at));
        let sent = frames(&s.output(0));
        sent.into_iter().filter(|f| f.kind == 0).collect::<Vec<_>>()
    };
    let touch = |held| Event::Touch { on: ONE, held };
    hand(&mut s, 1, &[0x90, 9, 0x40], 10);
    hand(&mut s, 2, &[0xb0, 0, 0x7f, 0x20, 0x70], 20);
    let moved = Event::Fader {
        on: ONE,
        position: 1.,
    };
    assert_eq!(s.events(), [touch(true), moved]);
    state.tracks[0].fader = 1.;
    s.show(&state, ms(20));
    assert_eq!(settle(&mut s, &state, ms(20)), [0u8; 0], "the motor is off");
    // At once, before the session has even heard of the release.
    let stay = hand(&mut s, 3, &[0x90, 9, 0], 30).remove(0);
    assert_eq!(stay.body, [0xb0, 0, 0x7f, 0x20, 0x70]);
    s.receive(0, &frame(0xa0, 0, stay.counter, 0, 0, &[]), ms(31));
    hand(&mut s, 4, &[0x90, 9, 0x40], 200);
    s.show(&state, ms(300));
    assert_eq!(s.events(), [], "the sensor only flickered");
    hand(&mut s, 5, &[0x90, 9, 0], 310);
    s.show(&state, ms(559));
    assert_eq!(s.events(), []);
    s.show(&state, ms(560));
    assert_eq!(s.events(), [touch(false)]);
}

#[test]
fn an_idle_desk_is_kept_awake_and_a_new_owner_ends_the_session() {
    let state = tracks(1);
    let (mut s, _) = ready("Digidesign Control 24", &state);
    // Acknowledgments alone do not count.
    s.receive(0, &frame(0, 1, 0, 0, 1, &[0x90, 0, 0x5f]), ms(4000));
    s.output(0);
    s.show(&state, ms(5001));
    let alive = frames(&s.output(0)).remove(0);
    assert_eq!((alive.kind, alive.count, &*alive.body), (0, 1, &[0][..]));
    s.receive(0, &frame(0xa0, 0, alive.counter, 0, 0, &[]), ms(5002));
    for owner in [1, 1] {
        s.receive(0, &announce(0xe1, b"CNTRL|24", [owner; 6]), ms(5003));
    }
    assert_eq!(s.events(), []);
    s.receive(0, &announce(0xe1, b"CNTRL|24", [2; 6]), ms(5004));
    assert_eq!(s.events(), [Event::Link { unit: 0, up: false }]);
    s.show(&state, ms(5005));
    assert_eq!(s.output(0), [0u8; 0]);
}

#[test]
fn nudge_moves_the_banks_by_one() {
    let state = tracks(60);
    let (mut s, _) = ready("Digidesign Control 24", &state);
    let press = |s: &mut Surface, n, body: &[u8]| {
        s.receive(0, &frame(0, n, 0, 0, 1, body), ms(2));
        s.events()
    };
    let right = [0x90, 0x0c, 0x5b, 0x0c, 0x1b];
    assert_eq!(press(&mut s, 1, &right), [Event::Bank { first: 24 }]);
    assert_eq!(press(&mut s, 2, &[0x90, 0x0b, 0x5b, 0x0b, 0x1b]), []);
    assert_eq!(press(&mut s, 3, &right), [Event::Bank { first: 25 }]);
}

#[test]
fn a_frame_leaves_only_after_the_answer_to_the_last_one() {
    let mut state = tracks(24);
    let mut s = surface("Digidesign Control 24");
    s.connect(0, ms(0));
    s.receive(0, &announce(0xe0, b"CNTRL|24", [0; 6]), ms(0));
    s.show(&state, ms(0));
    s.output(0);
    s.receive(0, &frame(0xa0, 0, 0, 0, 0, &[]), ms(1));
    s.show(&state, ms(1));
    assert_eq!(frames(&s.output(0)).len(), 1);
    // One of these is an answer to something that was never sent.
    for counter in [48, 96, 144] {
        s.receive(0, &frame(0xa0, 0, counter, 0, 0, &[]), ms(2));
    }
    state.tracks[0].mute = true;
    s.show(&state, ms(2));
    let next = frames(&s.output(0));
    assert_eq!((next.len(), next[0].counter), (1, 96));
}

#[test]
fn a_touch_takes_back_every_order_for_its_motor() {
    let mut state = tracks(24);
    let (mut s, _) = ready("Digidesign Control 24", &state);
    let order = [0xb0, 0, 0x7f];
    // Lost on its way to the desk, so it has to go again.
    state.tracks[0].fader = 1.;
    state.tracks[1].fader = 1.;
    s.show(&state, ms(10));
    assert!(has(&s.output(0), &order));
    s.receive(0, &frame(0, 1, 0, 0, 1, &[0x90, 9, 0x40]), ms(20));
    s.show(&state, ms(110));
    let sent = frames(&s.output(0));
    let again = sent.iter().find(|f| f.kind == 0).unwrap();
    assert_eq!((again.retry, again.count), (1, 2));
    assert!(!has(&again.body, &order[..2]));
    assert!(has(&again.body, &[0xb0, 1, 0x7f]));
    // Waiting behind other frames.
    let mut s = surface("Digidesign Control 24");
    s.connect(0, ms(0));
    s.receive(0, &announce(0xe0, b"CNTRL|24", [0; 6]), ms(0));
    s.show(&state, ms(0));
    s.output(0);
    s.receive(0, &frame(0xa0, 0, 0, 0, 0, &[]), ms(1));
    s.show(&state, ms(1));
    s.receive(0, &frame(0, 1, 0, 0, 1, &[0x90, 9, 0x40]), ms(1));
    let sent = frames(&s.output(0));
    s.receive(0, &frame(0xa0, 0, sent[0].counter, 0, 0, &[]), ms(1));
    let mut all = vec![];
    for n in 2..40 {
        s.show(&state, ms(n));
        for f in frames(&s.output(0)).into_iter().filter(|f| f.kind == 0) {
            s.receive(0, &frame(0xa0, 0, f.counter, 0, 0, &[]), ms(n));
            all.extend(f.body);
        }
    }
    assert!(!has(&all, &order[..2]));
    assert!(has(&all, &[0xb0, 1, 0x7f]));
}

#[test]
fn a_busy_hand_does_not_keep_the_desk_from_being_drawn() {
    let mut state = tracks(24);
    let (mut s, _) = ready("Digidesign Control 24", &state);
    let (mut n, mut meters) = (0, 0);
    for round in 0..100u64 {
        let now = ms(10 + 20 * round);
        for _ in 0..2 {
            let taps = [
                &[0x90, 9, 0x40][..],
                &[0xb0, 0, 0x7f, 0x20, 0x70],
                &[0x90, 9, 0],
            ];
            for body in taps {
                n += 1;
                s.receive(0, &frame(0, n, 0, 0, 1, body), now);
            }
        }
        state.tracks[5].peak = [-((round % 50) as f32); 2];
        s.show(&state, now);
        for f in frames(&s.output(0)).into_iter().filter(|f| f.kind == 0) {
            meters += usize::from(has(&f.body, &[0xf0, 0x13, 1, 0x10, 5]));
            s.receive(0, &frame(0xa0, 0, f.counter, 0, 0, &[]), now);
        }
    }
    assert!(meters > 20, "{meters}");
}

#[test]
fn a_cut_command_or_a_reset_ends_every_hold() {
    for damage in [&[0x90, 0x10][..], &[0x90], &[0xff]] {
        let state = tracks(1);
        let (mut s, _) = ready("Digidesign Control 24", &state);
        let down = [0x90, 9, 0x40, 0x10, 0x5c];
        s.receive(0, &frame(0, 2, 0, 0, 2, &down), ms(2));
        s.receive(0, &frame(0, 3, 0, 0, 1, damage), ms(3));
        let touch = |held| Event::Touch { on: ONE, held };
        let play = |down| Event::Button {
            button: Button::Play,
            down,
        };
        let ends = [touch(true), play(true), touch(false), play(false)];
        assert_eq!(s.events(), ends, "{damage:x?}");
    }
}

/// The whole path with a desk that answers for itself.
#[derive(Default)]
struct Desk {
    out: Vec<u8>,
    log: Vec<Sent>,
}
struct Wire(Arc<Mutex<Desk>>);
struct Cable(Arc<Mutex<Desk>>);
impl Ports for Wire {
    fn carries(&self, protocol: Protocol, _: &Pair) -> bool {
        protocol == Protocol::Control24
    }
    fn names(&mut self) -> Result<Names, String> {
        Ok(Names::default())
    }
    fn open(&mut self, _: &Pair) -> Result<Box<dyn Port>, String> {
        self.0.lock().unwrap().out = announce(0xe0, b"CNTRL|24", [0; 6]);
        Ok(Box::new(Cable(self.0.clone())))
    }
}
impl Port for Cable {
    fn read(&mut self, into: &mut Vec<u8>) -> Result<(), String> {
        into.append(&mut self.0.lock().unwrap().out);
        Ok(())
    }
    fn write(&mut self, bytes: &[u8]) -> Result<(), String> {
        let mut desk = self.0.lock().unwrap();
        for f in frames(bytes) {
            if f.kind != 0xa0 {
                desk.out.extend(frame(0xa0, 0, f.counter, 0, 0, &[]));
            }
            desk.log.push(f);
        }
        Ok(())
    }
    fn check(&mut self) -> Result<(), String> {
        Ok(())
    }
}
#[test]
fn a_simulated_desk_is_driven_from_end_to_end() {
    let desk = Arc::new(Mutex::new(Desk::default()));
    let profile = simulated().into_iter().find(|p| p.name.ends_with("24"));
    let ports = Wire(desk.clone());
    let mut d = Driver::new(ports, &profile.unwrap(), vec![Pair::default()]).unwrap();
    let state = tracks(24);
    let mut events = vec![];
    for n in 0..60 {
        events.extend(d.poll(ms(20 * n)));
        d.show(&state, ms(20 * n));
    }
    assert_eq!(events, [Event::Link { unit: 0, up: true }]);
    let desk = desk.lock().unwrap();
    let mut counter = 0;
    for f in desk.log.iter().filter(|f| f.kind == 0) {
        counter += u32::from(f.count);
        assert_eq!((f.counter, f.retry), (counter, 0));
    }
    let bodies: Vec<u8> = desk.log.iter().flat_map(|f| f.body.clone()).collect();
    for n in 0..24 {
        assert!(has(&bodies, &[0xf0, 0x13, 1, 0x40, n, 0]), "{n}");
    }
}

#[test]
fn a_frame_that_has_not_left_cannot_be_answered() {
    let state = tracks(24);
    let mut s = surface("Digidesign Control 24");
    s.connect(0, ms(0));
    s.receive(0, &announce(0xe0, b"CNTRL|24", [0; 6]), ms(0));
    s.show(&state, ms(0));
    s.output(0);
    s.receive(0, &frame(0xa0, 0, 0, 0, 0, &[]), ms(1));
    s.show(&state, ms(1));
    s.receive(0, &frame(0xa0, 0, 48, 0, 0, &[]), ms(2));
    s.show(&state, ms(200));
    assert_eq!(frames(&s.output(0)).len(), 1);
}

#[test]
fn another_desk_on_the_port_takes_back_the_wake_frame() {
    let mut s = surface("Digidesign Control 24");
    s.connect(0, ms(0));
    s.receive(0, &announce(0xe0, b"CNTRL|24", [0; 6]), ms(0));
    s.receive(0, &announce(0xe0, b"C24", [0; 6]), ms(0));
    s.show(&tracks(1), ms(0));
    assert_eq!(s.output(0), [0u8; 0]);
}

#[test]
fn halves_and_repeats_from_long_ago_do_nothing() {
    let state = tracks(1);
    let (mut s, _) = ready("Digidesign Control 24", &state);
    let play = |down| Event::Button {
        button: Button::Play,
        down,
    };
    s.receive(0, &frame(0, 9, 0, 0, 1, &[0x90, 0x10, 0x5c]), ms(2));
    s.receive(0, &frame(0, 10, 0, 0, 1, &[0x90, 0x10, 0x1c]), ms(2));
    assert_eq!(s.events(), [play(true), play(false)]);
    for n in 11..100 {
        s.receive(0, &frame(0, n, 0, 0, 1, &[0xb0, 0x40, 0x40]), ms(3));
    }
    s.receive(0, &frame(0, 9, 0, 1, 1, &[0x90, 0x10, 0x5c]), ms(4));
    assert_eq!(s.events(), []);
    // Two halves from two frames are no position but damage.
    let touch = |held| Event::Touch { on: ONE, held };
    let bodies = [&[0x90, 9, 0x40][..], &[0xb0, 0, 0x7f], &[0xb0, 0x20, 0]];
    for (n, body) in (100..).zip(bodies) {
        s.receive(0, &frame(0, n, 0, 0, 1, body), ms(5));
    }
    assert_eq!(s.events(), [touch(true), touch(false)]);
}

#[test]
fn damage_after_a_release_does_not_bring_the_hand_back() {
    let state = tracks(1);
    let (mut s, _) = ready("Digidesign Control 24", &state);
    let touch = |held| Event::Touch { on: ONE, held };
    let bodies = [
        &[0x90, 9, 0x40][..],
        &[0x90, 9, 0],
        &[0xff],
        &[0xb0, 0, 0x7f, 0x20, 0],
    ];
    for (n, body) in (1..).zip(bodies) {
        s.receive(0, &frame(0, n, 0, 0, 1, body), ms(5));
    }
    assert_eq!(s.events(), [touch(true), touch(false)]);
}

#[test]
fn nothing_is_sent_that_was_taken_back_in_time() {
    let mut state = tracks(24);
    let (mut s, _) = ready("Digidesign Control 24", &state);
    // A touch after the drawing.
    state.tracks[0].fader = 1.;
    s.show(&state, ms(10));
    s.receive(0, &frame(0, 1, 0, 0, 1, &[0x90, 9, 0x40]), ms(10));
    let sent = frames(&s.output(0));
    assert!(sent.iter().all(|f| !has(&f.body, &[0xb0, 0])));
    // An answer after the repetition.
    let last = sent.iter().find(|f| f.kind == 0).unwrap().counter;
    state.tracks[1].mute = true;
    s.show(&state, ms(200));
    s.receive(0, &frame(0xa0, 0, last, 0, 0, &[]), ms(200));
    s.show(&state, ms(200));
    let sent = frames(&s.output(0));
    assert_eq!((sent.len(), sent[0].retry), (1, 0));
    assert!(sent[0].counter > last);
    // Another desk after the wake frame.
    let mut s = surface("Digidesign Control 24");
    s.connect(0, ms(0));
    s.receive(0, &announce(0xe0, b"CNTRL|24", [0; 6]), ms(0));
    s.show(&state, ms(0));
    s.receive(0, &announce(0xe0, b"C24", [0; 6]), ms(0));
    assert_eq!(s.output(0), [0u8; 0]);
}

#[test]
fn a_frame_that_lacks_a_command_ends_every_hold() {
    let play = |down| Event::Button {
        button: Button::Play,
        down,
    };
    let press = [0x90, 0x10, 0x5c];
    for (count, body) in [
        (1, &[][..]),
        (2, &press),
        (2, &[0xb0, 0, 0x7f]),
        (2, &[0xb0, 0x40, 0x40, 0, 0x7f]),
        (1, &[0xb0, 0, 0x7f, 0x21, 0x70]),
        (1, &[0x10, 0x1c]),
        (1, &[0xf0, 0x10, 0x1c]),
    ] {
        let (mut s, _) = ready("Digidesign Control 24", &tracks(1));
        s.receive(0, &frame(0, 2, 0, 0, 1, &press), ms(2));
        s.receive(0, &frame(0, 4, 0, 0, count, body), ms(2));
        assert_eq!(s.events(), [play(true), play(false)], "{body:x?}");
    }
    // More commands than a frame can declare are no trouble either.
    let (mut s, _) = ready("Digidesign Control 24", &tracks(1));
    let many = [&[0xc0][..], &[0; 256]].concat();
    s.receive(0, &frame(0, 2, 0, 0, 1, &many), ms(2));
    assert_eq!(s.events(), []);
}

#[test]
fn an_old_number_is_a_repetition_or_the_end_of_the_session() {
    let state = tracks(1);
    let (mut s, _) = ready("Digidesign Control 24", &state);
    let key = StripKey::Solo;
    let solo = Event::Strip { track: 100, key };
    let press = |n, retry| frame(0, n, 0, retry, 1, &[0x90, 7, 0x40]);
    for n in 9..100 {
        s.receive(0, &press(n, 0), ms(2));
        assert_eq!(s.events(), [solo]);
    }
    s.output(0);
    for (n, retry) in [(9, 1), (99, 0), (99, 1), (50, 2)] {
        s.receive(0, &press(n, retry), ms(2));
        assert_eq!(frames(&s.output(0)).len(), 1, "it is answered");
        assert_eq!(s.events(), []);
    }
    // The desk has started its numbers again without a word.
    s.receive(0, &press(1, 0), ms(3));
    assert_eq!(s.events(), [Event::Link { unit: 0, up: false }]);
    s.show(&state, ms(3));
    assert_eq!(s.output(0), [0u8; 0], "no answer, so that it gives us up");
    // Nor does a remembered number hide that.
    let mut s = ready("Digidesign Control 24", &state).0;
    s.receive(0, &press(1, 0), ms(2));
    s.receive(0, &frame(0, 1, 0, 0, 1, &[0x90, 9, 0x40]), ms(3));
    assert_eq!(s.events(), [solo, Event::Link { unit: 0, up: false }]);
    let mut s = ready("Digidesign Control 24", &state).0;
    for count in [1, 2] {
        s.receive(0, &frame(0, 1, 0, 0, count, &[0x90, 7, 0x40]), ms(3));
    }
    assert_eq!(s.events(), [solo, Event::Link { unit: 0, up: false }]);
    // Numbers may also run over the end.
    let mut s = ready("Digidesign Control 24", &state).0;
    for n in [u32::MAX, 0, 1] {
        s.receive(0, &press(n, 0), ms(2));
        assert_eq!(s.events(), [solo]);
    }
}

#[test]
fn an_order_to_stay_is_not_repeated_after_the_hold() {
    let mut state = tracks(1);
    let (mut s, _) = ready("Digidesign Control 24", &state);
    let top = [0xb0, 0, 0x7f, 0x20, 0x70];
    for (n, body) in (1..).zip([&[0x90, 9, 0x40][..], &top, &[0x90, 9, 0]]) {
        s.receive(0, &frame(0, n, 0, 0, 1, body), ms(10));
    }
    s.show(&state, ms(10));
    assert!(has(&s.output(0), &top));
    // That one was lost, and the session has moved on.
    state.tracks[0].fader = 0.;
    s.show(&state, ms(300));
    let again = s.output(0);
    assert_eq!(frames(&again)[0].retry, 1);
    assert!(!has(&again, &top[..3]));
}

#[test]
fn a_motor_that_settles_after_a_cut_release_is_no_hand() {
    let (mut s, _) = ready("Digidesign Control 24", &tracks(1));
    let touch = |held| Event::Touch { on: ONE, held };
    let settle = [0xb0, 0, 0x7f, 0x20, 0];
    let bodies = [&[0x90, 9, 0x40][..], &[0x90, 9], &settle, &[0x90, 9, 0x40]];
    for (n, body) in (1..).zip(bodies) {
        s.receive(0, &frame(0, n, 0, 0, 1, body), ms(5));
    }
    assert_eq!(s.events(), [touch(true), touch(false), touch(true)]);
}

#[test]
fn damage_takes_back_an_order_to_stay() {
    let mut state = tracks(1);
    let (mut s, _) = ready("Digidesign Control 24", &state);
    let top = [0xb0, 0, 0x7f, 0x20, 0x70];
    for (n, body) in (1..).zip([&[0x90, 9, 0x40][..], &top, &[0x90, 9, 0]]) {
        s.receive(0, &frame(0, n, 0, 0, 1, body), ms(10));
    }
    s.show(&state, ms(10));
    assert!(has(&s.output(0), &top));
    s.receive(0, &frame(0, 4, 0, 0, 1, &[0xff]), ms(50));
    s.output(0);
    state.tracks[0].fader = 0.;
    s.show(&state, ms(300));
    assert!(!has(&s.output(0), &top[..3]));
}

#[test]
fn an_answer_with_anything_in_it_is_none() {
    let mut state = tracks(1);
    let (mut s, _) = ready("Digidesign Control 24", &state);
    state.tracks[0].mute = true;
    s.show(&state, ms(10));
    let counter = frames(&s.output(0))[0].counter;
    s.receive(
        0,
        &frame(0xa0, 0, counter, 0, 1, &[0x90, 0x10, 0x5c]),
        ms(11),
    );
    state.tracks[0].solo = true;
    s.show(&state, ms(12));
    assert_eq!(s.output(0), [0u8; 0]);
}

#[test]
fn a_quick_new_touch_does_not_take_over_what_the_motor_did() {
    let (mut s, _) = ready("Digidesign Control 24", &tracks(1));
    let top = [0xb0, 0, 0x7f, 0x20, 0x70];
    let zero = [0xb0, 0, 0, 0x20, 0];
    let bodies = [
        &[0x90, 9, 0x40][..],
        &top,
        &[0x90, 9, 0],
        &zero,
        &[0x90, 9, 0x40],
    ];
    for (n, body) in (1..).zip(bodies) {
        s.receive(0, &frame(0, n, 0, 0, 1, body), ms(10));
    }
    let on = ONE;
    let position = 1.;
    let events = [
        Event::Touch { on, held: true },
        Event::Fader { on, position },
    ];
    assert_eq!(s.events(), events);
}
