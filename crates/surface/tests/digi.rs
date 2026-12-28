//! Digi 002 and 003 against bytes written by hand from the published captures,
//! and what the Command|8 shares with them.
use brotools_surface::*;
use std::time::Duration;

const ONE: Target = Target::Track(100);

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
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
fn surface(name: &str) -> Surface {
    let profile = built_in().into_iter().find(|p| p.name == name);
    Surface::new(&profile.unwrap()).unwrap()
}
/// Connected, drawn on and heard from.
fn ready(name: &str, state: &State) -> Surface {
    let mut s = surface(name);
    s.connect(0, ms(0));
    s.show(state, ms(5000));
    // A knob that has not turned.
    s.receive(0, &[0xb0, 0x40, 0x40], ms(5000));
    s.events();
    s.show(state, ms(5000));
    assert!(!s.output(0).is_empty());
    s
}
fn step(s: &mut Surface, state: &State, expected: &[u8]) {
    s.show(state, ms(5001));
    assert_eq!(s.output(0), expected);
}
fn button(button: Button, down: bool) -> Event {
    Event::Button { button, down }
}

#[test]
fn a_002_is_left_alone_until_it_is_awake() {
    let state = tracks(1);
    let mut s = surface("Digidesign Digi 002");
    s.connect(0, ms(0));
    s.show(&state, ms(4999));
    assert_eq!(s.output(0), []);
    s.show(&state, ms(5000));
    assert!(has(&s.output(0), b"\xf0\x13\x00\x40\x00\x78\x00Trc0\xf7"));
    s.show(&state, ms(5001));
    assert_eq!(s.output(0), [], "nothing is sent twice");
}

#[test]
fn a_002_shows_everything_in_its_published_bytes() {
    let mut state = tracks(8);
    let mut s = ready("Digidesign Digi 002", &state);
    s.output(0);
    // Both halves of a position behind one status byte, or it is ignored.
    state.tracks[2].fader = 1.;
    step(&mut s, &state, &[0xb0, 2, 0x7f, 0x22, 0x70]);
    state.tracks[2].fader = 0.;
    step(&mut s, &state, &[0xb0, 2, 0, 0x22, 0]);
    state.tracks[3].select = true;
    step(&mut s, &state, &[0x90, 0, 0x43]);
    state.tracks[3].arm = true;
    step(&mut s, &state, &[0x90, 4, 0x43]);
    state.tracks[4].solo = true;
    state.tracks[4].mute = true;
    step(&mut s, &state, &[0x90, 2, 0x44, 0x90, 3, 0x44]);
    state.lights.insert(Button::ShowPlugin);
    step(&mut s, &state, &[0x90, 0, 0x4e]);
    // Lamps 1 to 7 in the last byte, 8 to 14 before it, 15 with the number.
    for (at, ring) in [(-1., [5, 0, 1]), (0., [5, 1, 0]), (1., [0x25, 0, 0])] {
        state.tracks[5].pot = Pot::Pan(at);
        let [n, high, low] = ring;
        step(&mut s, &state, &[0xf0, 0x13, 0, 0, n, high, low, 0xf7]);
    }
    state.assignment = "Pan".into();
    step(&mut s, &state, b"\xf0\x13\x00\x40\x08\x78\x00Pan \xf7");
}

#[test]
fn a_002_reads_both_halves_of_a_position_and_stays_where_it_was_left() {
    let state = tracks(8);
    let mut s = ready("Digidesign Digi 002", &state);
    s.output(0);
    let fader = |position| Event::Fader { on: ONE, position };
    let touch = |held| Event::Touch { on: ONE, held };
    s.receive(0, &[0x90, 5, 0x40, 0xb0, 0, 0x40], ms(5010));
    assert_eq!(s.events(), [touch(true)]);
    s.receive(0, &[0x20, 0x10], ms(5011));
    assert_eq!(s.events(), [fader(513. / 1023.)]);
    // The motor would take it back, so it is told where the hand left it.
    s.receive(0, &[0x90, 5, 0], ms(5020));
    s.show(&state, ms(5020));
    assert!(has(&s.output(0), &[0xb0, 0, 0x40, 0x20, 0x10]));
    // The sensor flickers.
    s.receive(0, &[0x90, 5, 0x40], ms(5060));
    s.show(&state, ms(5200));
    assert_eq!(s.events(), []);
    s.receive(0, &[0x90, 5, 0], ms(5210));
    s.show(&state, ms(5309));
    assert_eq!(s.events(), []);
    s.show(&state, ms(5310));
    assert_eq!(s.events(), [touch(false)]);
    // A low half on its own is no position, nor behind an older high half.
    s.receive(0, &[0x90, 5, 0x40], ms(5400));
    assert_eq!(s.events(), [touch(true)]);
    for bytes in [
        &[0xb0, 0x20, 0x10][..],
        &[0xb0, 0, 0x7f, 0x90, 0x0a, 0x0e, 0xb0, 0x20, 0x70],
        &[0xb0, 0, 0x7f, 0x20, 0xb0, 0x20, 0x70],
        &[0xb0, 1, 0x7f, 0x20, 0x70],
    ] {
        s.receive(0, bytes, ms(5400));
        assert_eq!(s.events(), [], "{bytes:x?}");
    }
}

#[test]
fn a_motor_that_settles_after_the_release_is_no_hand() {
    let mut state = tracks(1);
    state.tracks[0].fader = 1.;
    let mut s = ready("Digidesign Digi 002", &state);
    s.output(0);
    let touch = |held| Event::Touch { on: ONE, held };
    let fader = |position| Event::Fader { on: ONE, position };
    let top = [0xb0, 0, 0x7f, 0x20, 0x70];
    s.receive(0, &[0x90, 5, 0x40], ms(5010));
    s.receive(0, &top, ms(5011));
    s.receive(0, &[0x90, 5, 0], ms(5020));
    s.receive(0, &[0xb0, 0, 0, 0x20, 0], ms(5030));
    s.show(&state, ms(5200));
    assert_eq!(s.events(), [touch(true), fader(1.), touch(false)]);
    s.output(0);
    // It is not where the next touch ends either.
    s.receive(0, &[0x90, 5, 0x40], ms(5300));
    s.receive(0, &[0x90, 5, 0], ms(5310));
    s.show(&state, ms(5311));
    assert!(!has(&s.output(0), &[0xb0, 0]));
    s.show(&state, ms(5500));
    s.events();
    // But a hand that was there all the time has moved it.
    s.receive(0, &[0x90, 5, 0x40], ms(5600));
    s.receive(0, &[0x90, 5, 0], ms(5610));
    s.receive(0, &top, ms(5620));
    s.receive(0, &[0x90, 5, 0x40], ms(5630));
    assert_eq!(s.events(), [touch(true), fader(1.)]);
}

#[test]
fn a_new_touch_takes_back_the_order_to_stay() {
    let state = tracks(1);
    let mut s = ready("Digidesign 003", &state);
    s.output(0);
    let again = [
        0x90, 3, 0x40, 0xb0, 0x38, 0x7f, 0x90, 3, 0, 3, 0x40, 0xb0, 0, 0,
    ];
    s.receive(0, &again, ms(5001));
    s.show(&state, ms(5001));
    assert!(!has(&s.output(0), &[0xb0]));
    s.receive(0, &[0x90, 3, 0], ms(5002));
    s.show(&state, ms(5002));
    assert!(has(&s.output(0), &[0xb0, 0, 0]));
}

#[cfg(target_os = "linux")]
#[test]
fn a_002_needs_a_port_that_keeps_its_orders_whole() {
    let profile = built_in()
        .into_iter()
        .find(|p| p.protocol == Protocol::Digi002)
        .unwrap();
    let pair = |name: &str| Pair {
        input: name.into(),
        output: name.into(),
    };
    let open = |name| Driver::new(Midi::default(), &profile, vec![pair(name)]);
    assert!(open("Digi 002 MIDI 2").is_err());
    assert!(open("Digi 002 [Digi002] console (direct)").is_ok());
}

#[test]
fn a_002_shows_a_value_while_its_control_is_used() {
    let mut state = tracks(2);
    state.tracks[1].value = "-6.0".into();
    let mut s = ready("Digidesign Digi 002", &state);
    s.output(0);
    s.receive(0, &[0xb0, 0x41, 0x43, 0x47, 0x3d], ms(6000));
    let pan = Event::Pan {
        track: 101,
        ticks: 3,
    };
    assert_eq!(s.events(), [pan]);
    s.show(&state, ms(6000));
    assert_eq!(s.output(0), b"\xf0\x13\x00\x40\x01\x78\x00-6.0\xf7");
    s.show(&state, ms(7500));
    assert_eq!(s.output(0), b"\xf0\x13\x00\x40\x01\x78\x00Trc1\xf7");
}

#[test]
fn a_002_draws_levels_on_its_rings() {
    let mut state = tracks(1);
    let mut s = ready("Digidesign Digi 002", &state);
    s.output(0);
    state.tracks[0].peak = [-18., -50.];
    step(&mut s, &state, &[]);
    s.receive(0, &[0x90, 4, 0x4c, 4, 0x0c], ms(5001));
    assert_eq!(s.events(), []);
    s.show(&state, ms(5001));
    let out = s.output(0);
    assert!(has(&out, &[0x90, 4, 0x4c]));
    assert!(has(&out, &[0xf0, 0x13, 0, 0, 0, 0, 0x7f, 0xf7]));
    state.tracks[0].peak = [0.; 2];
    state.tracks[0].clip = true;
    let full = [0xf0, 0x13, 0, 0, 0x40, 0x7f, 0x7f, 0xf7];
    step(&mut s, &state, &full);
}

#[test]
fn a_003_reads_every_captured_control() {
    let mut s = ready("Digidesign 003", &tracks(8));
    let read = |s: &mut Surface, bytes: &[u8]| {
        s.receive(0, bytes, ms(5001));
        s.events()
    };
    let strip = |track, key| Event::Strip { track, key };
    let keys = [
        strip(107, StripKey::Select),
        strip(101, StripKey::Solo),
        strip(100, StripKey::Mute),
    ];
    let bytes = [0x90, 0, 0x47, 0, 7, 1, 0x41, 1, 1, 2, 0x40, 2, 0];
    assert_eq!(read(&mut s, &bytes), keys);
    // Touch and its release, which looks like a note that ends.
    let touch = |held| Event::Touch { on: ONE, held };
    let bytes = [0x90, 3, 0x40, 0x90, 3, 0];
    assert_eq!(read(&mut s, &bytes), [touch(true), touch(false)]);
    for (bytes, name) in [
        ([0x90, 0x00, 0x4a], Button::AssignPan),
        ([0x90, 0x07, 0x4a], Button::SendE),
        ([0x90, 0x0b, 0x4a], Button::Command),
        // Marked Input. The monitor section has bank 15.
        ([0x90, 0x0d, 0x4a], Button::Monitor),
        ([0x90, 0x02, 0x4b], Button::ChannelInserts),
        ([0x90, 0x08, 0x4b], Button::NameValue),
        ([0x90, 0x01, 0x4d], Button::MasterFaders),
        ([0x90, 0x06, 0x4e], Button::ToStart),
        ([0x90, 0x0a, 0x4e], Button::Play),
        ([0x90, 0x0c, 0x4e], Button::MemoryLocations),
    ] {
        assert_eq!(read(&mut s, &bytes), [button(name, true)]);
        let release = [0x90, bytes[1], bytes[2] & 0x3f];
        assert_eq!(read(&mut s, &release), [button(name, false)]);
    }
    let jog = |wheel, ticks| Event::Jog { wheel, ticks };
    let bytes = [0xb0, 0x4e, 0x3e, 0x4e, 0x41];
    let turned = [jog(Wheel::Jog, -2), jog(Wheel::Jog, 1)];
    assert_eq!(read(&mut s, &bytes), turned);
    // The monitor section works inside the unit.
    assert_eq!(read(&mut s, &[0x90, 0x0a, 0x4f, 0x0a, 0x0f]), []);
}

#[test]
fn a_shuttle_ring_adds_up_to_where_it_stands() {
    let mut s = ready("Digidesign 003", &tracks(1));
    let jog = |ticks| Event::Jog {
        wheel: Wheel::Shuttle,
        ticks,
    };
    s.receive(0, &[0xb0, 0x5e, 9, 0x5e, 9, 0x5e, 0], ms(5001));
    assert_eq!(s.events(), [jog(1), jog(-8)]);
    s.receive(0, &[0xb0, 0x5e, 8], ms(5002));
    assert_eq!(s.events(), [jog(7)]);
    s.receive(0, &[0xb0, 0x5e, 15], ms(5003));
    s.events();
    s.disconnect(0);
    assert_eq!(s.events()[0], jog(-7), "a lost unit stops shuttling");
}

#[test]
fn a_003_shows_everything_in_its_published_bytes() {
    let mut state = tracks(8);
    let mut s = surface("Digidesign 003");
    s.connect(0, ms(0));
    s.show(&state, ms(0));
    let out = s.output(0);
    assert!(has(&out, b"\xf0\x13\x02\x40\x10\x7f\x00Track 0\xf7"));
    assert!(has(&out, b"\xf0\x13\x02\x40\x07\x7f\x00       \xf7"));
    assert!(has(&out, &[0x90, 2, 0x2d]), "the arrows move by banks");
    // The three positions worked out in the notes.
    state.tracks[0].fader = 512. / 1023.;
    step(&mut s, &state, &[0xb0, 0, 0x40]);
    state.tracks[0].fader = 1.;
    step(&mut s, &state, &[0xb0, 0x38, 0x7f]);
    state.tracks[0].fader = 0.;
    step(&mut s, &state, &[0xb0, 0, 0]);
    state.tracks[3].select = true;
    step(&mut s, &state, &[0x90, 0, 0x23]);
    state.tracks[3].mute = true;
    step(&mut s, &state, &[0x90, 2, 0x23]);
    state.tracks[3].mute = false;
    step(&mut s, &state, &[0x90, 2, 3]);
    // Bit 10 is the lamp on the left.
    for (at, [n, low]) in [(-1., [0x41, 0]), (0., [1, 0x20]), (1., [1, 1])] {
        state.tracks[1].pot = Pot::Pan(at);
        step(&mut s, &state, &[0xf0, 0x13, 2, 0, n, low, 0xf7]);
    }
    // Lamps for -42 and -12, then all four and the clip lamp.
    state.tracks[2].peak = [-12.; 2];
    step(&mut s, &state, &[0xf0, 0x13, 2, 0x10, 2, 0x60, 0xf7]);
    state.tracks[2].peak = [-1.; 2];
    state.tracks[2].clip = true;
    step(&mut s, &state, &[0xf0, 0x13, 2, 0x10, 0x32, 0x78, 0xf7]);
}

#[test]
fn rec_arm_turns_select_into_record_enable() {
    let mut state = tracks(8);
    state.tracks[1].arm = true;
    state.tracks[2].select = true;
    for (name, row, armed, plain) in [
        ("Digidesign 003", 5, vec![[0x90, 0, 0x41]], [0x90, 0, 0x22]),
        (
            "Digidesign Digi 002",
            3,
            vec![[0x90, 1, 0x41]],
            [0x90, 0, 0x42],
        ),
    ] {
        let mut s = ready(name, &state);
        s.output(0);
        s.receive(0, &[0x90, row, 0x4c, row, 0x0c, 0, 0x45], ms(5001));
        let key = StripKey::Arm;
        assert_eq!(s.events(), [Event::Strip { track: 105, key }]);
        s.show(&state, ms(5001));
        let out = s.output(0);
        assert!(armed.iter().all(|b| has(&out, b)), "{name} {out:x?}");
        assert!(has(&out, &[0x90, 0, 2]), "{name}");
        s.receive(0, &[0x90, row, 0x4c, row, 0x0c, 0, 0x45], ms(5002));
        let key = StripKey::Select;
        assert_eq!(s.events(), [Event::Strip { track: 105, key }]);
        s.show(&state, ms(5002));
        assert!(has(&s.output(0), &plain), "{name}");
    }
}

#[test]
fn the_meter_button_picks_a_side() {
    let mut state = tracks(1);
    state.tracks[0].peak = [-12., -3.];
    let mut s = ready("Digidesign 003", &state);
    let out = s.output(0);
    let meter = |low| [0xf0, 0x13, 2, 0x10, 0x10 * (low == 0x68) as u8, low, 0xf7];
    let _ = out;
    let press = [0x90, 6, 0x4c, 6, 0x0c];
    for (now, bytes) in [
        (5001, [0xf0, 0x13, 2, 0x10, 0, 0x60, 0xf7]),
        (5002, [0xf0, 0x13, 2, 0x10, 0x30, 0x68, 0xf7]),
    ] {
        s.receive(0, &press, ms(now));
        s.show(&state, ms(now));
        let out = s.output(0);
        assert!(has(&out, &bytes), "{out:x?} {:x?}", meter(0x68));
    }
}

#[test]
fn a_cut_touch_can_still_be_taken_and_let_go() {
    for (name, touch) in [("Digidesign Digi 002", 5), ("Digidesign 003", 3)] {
        let state = tracks(1);
        let mut s = ready(name, &state);
        let event = |held| Event::Touch { on: ONE, held };
        s.receive(0, &[0x90, touch, 0x40, 0x90, touch, 0xb0], ms(5001));
        assert_eq!(s.events(), [event(true), event(false)], "{name}");
        s.receive(0, &[0x90, touch, 0x40], ms(5002));
        s.receive(0, &[0x90, touch, 0], ms(5003));
        s.show(&state, ms(5200));
        assert_eq!(s.events(), [event(true), event(false)], "{name}");
    }
}

#[test]
fn damaged_input_does_nothing() {
    for name in ["Digidesign Digi 002", "Digidesign 003"] {
        let mut s = ready(name, &tracks(8));
        for bytes in [
            &[0x90, 1][..],
            &[0xb0, 0x60, 1, 0x7f, 1],
            &[0x90, 0x1f, 0x4e, 0x1f, 0x7f],
            &[0x91, 0, 0x40, 0xb1, 0, 1],
            &[0xf0, 0x13, 2, 0x90],
        ] {
            s.receive(0, bytes, ms(5001));
            assert_eq!(s.events(), [], "{name} {bytes:x?}");
        }
    }
}

#[test]
fn a_touch_after_the_calm_is_a_new_one() {
    let state = tracks(1);
    let mut s = ready("Digidesign Digi 002", &state);
    let touch = |held| Event::Touch { on: ONE, held };
    s.receive(0, &[0x90, 5, 0x40, 0x90, 5, 0], ms(5010));
    s.receive(0, &[0xb0, 0, 0x7f, 0x20, 0], ms(5030));
    // Nothing was shown in between.
    s.receive(0, &[0x90, 5, 0x40], ms(5111));
    assert_eq!(s.events(), [touch(true), touch(false), touch(true)]);
}

#[test]
fn a_002_gets_no_order_before_it_is_awake() {
    let state = tracks(1);
    let mut s = surface("Digidesign Digi 002");
    s.connect(0, ms(0));
    s.show(&state, ms(0));
    let gesture = [0x90, 5, 0x40, 0xb0, 0, 0x7f, 0x20, 0x70, 0x90, 5, 0];
    s.receive(0, &gesture, ms(1000));
    s.show(&state, ms(1000));
    assert_eq!(s.output(0), []);
    s.show(&state, ms(5000));
    assert!(!s.output(0).is_empty());
}

#[test]
fn a_whole_drawing_fits_the_system_buffer_twice() {
    for name in ["Digidesign Digi 002", "Digidesign 003"] {
        let mut s = surface(name);
        s.connect(0, ms(0));
        s.show(&tracks(8), ms(0));
        s.show(&tracks(8), ms(5000));
        assert!(s.output(0).len() < 2048);
    }
}
