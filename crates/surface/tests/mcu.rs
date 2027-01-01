//! Mackie Control against bytes written by hand from the published table.
use brotools_surface::*;
use std::time::Duration;

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}
fn profile(extra: &str) -> Profile {
    let text = "schema=1\nname=\"T\"\nprotocol=\"mackie_control\"\n";
    Profile::parse(&format!("{text}{extra}")).unwrap()
}
fn tracks(n: u64) -> State {
    let track = |i| Track {
        id: 100 + i,
        name: format!("Tr {i}"),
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
/// A single unit that has answered and shows `state`.
fn ready(extra: &str, state: &State) -> Surface {
    let mut s = Surface::new(&profile(extra)).unwrap();
    s.connect(0, ms(0));
    s.receive(
        0,
        &[0xf0, 0, 0, 0x66, 0x14, 3, 1, 2, 3, 4, 5, 6, 7, 0xf7],
        ms(0),
    );
    s.show(state, ms(0));
    s.output(0);
    assert_eq!(s.events(), [Event::Link { unit: 0, up: true }]);
    s
}
const ONE: Target = Target::Track(100);

#[test]
fn handshake_answers_the_challenge_then_draws() {
    let mut s = Surface::new(&profile("units=1")).unwrap();
    s.connect(0, ms(0));
    assert_eq!(s.output(0), [0xf0, 0, 0, 0x66, 0x14, 0, 0xf7]);
    // Nothing is drawn before the unit is ready.
    s.show(&tracks(8), ms(10));
    assert!(s.output(0).is_empty());
    // An original Logic Control: its model number is used from here on.
    let query = b"\xf0\0\0\x66\x10\x01ABCDEFG\x01\x02\x03\x04\xf7";
    s.receive(0, query, ms(20));
    let reply = b"\xf0\0\0\x66\x10\x02ABCDEFG\x05\x05\x7b\x2f\xf7";
    assert_eq!(s.output(0), reply);
    assert!(s.events().is_empty() && !s.answered(0));
    s.receive(0, b"\xf0\0\0\x66\x10\x03ABCDEFG\xf7", ms(30));
    assert_eq!(s.events(), [Event::Link { unit: 0, up: true }]);
    s.show(&tracks(8), ms(40));
    let out = s.output(0);
    assert!(has(&out, b"\xf0\0\0\x66\x10\x12\x00Tr 0   \xf7"));
    assert!(has(&out, b"\xf0\0\0\x66\x10\x12\x31Tr 7   \xf7"));
    assert!(has(&out, &[0xe0, 0, 0]) && has(&out, &[0xe8, 0, 0]));
}

#[test]
fn a_unit_that_never_answers_is_driven_but_not_reported() {
    let mut s = Surface::new(&profile("units=1")).unwrap();
    s.connect(0, ms(0));
    s.show(&tracks(1), ms(999));
    s.output(0);
    s.show(&tracks(1), ms(1000));
    assert!(has(&s.output(0), &[0xe0, 0, 0]));
    assert!(s.events().is_empty());
    // The first thing it says proves it is there, and earns a fresh picture.
    s.receive(0, &[0x90, 0x5e, 0x7f], ms(1100));
    let play = Event::Button {
        button: Button::Play,
        down: true,
    };
    assert_eq!(s.events(), [Event::Link { unit: 0, up: true }, play]);
    s.show(&tracks(1), ms(1100));
    assert!(has(&s.output(0), &[0xe0, 0, 0]));
}

#[test]
fn controls_decode_with_running_status_and_split_reads() {
    let mut s = ready("units=1", &tracks(9));
    // Arm 1, solo 2, mute 3, select 8, V-Pot 1, all in one running status.
    let bytes = [
        0x90, 0, 0x7f, 0, 0, 9, 0x7f, 0x12, 0x7f, 0x1f, 0x7f, 0x20, 0x7f, 0x20, 0,
    ];
    for b in bytes {
        s.receive(0, &[b], ms(1));
    }
    let strip = |track, key| Event::Strip { track, key };
    assert_eq!(
        s.events(),
        [
            strip(100, StripKey::Arm),
            strip(101, StripKey::Solo),
            strip(102, StripKey::Mute),
            strip(107, StripKey::Select),
            strip(100, StripKey::Pot)
        ]
    );
    // V-Pot 1 one click right, V-Pot 8 seven left, jog both ways.
    let bytes = [0xb0, 0x10, 1, 0x17, 0x47, 0x3c, 1, 0x3c, 0x41, 0x3c, 0];
    s.receive(0, &bytes, ms(2));
    let jog = |ticks| Event::Jog {
        wheel: Wheel::Jog,
        ticks,
    };
    let pan = |track, ticks| Event::Pan { track, ticks };
    assert_eq!(s.events(), [pan(100, 1), pan(107, -7), jog(1), jog(-1)]);
    // Rewind is held, then let go with a real note-off.
    s.receive(0, &[0x90, 0x5b, 0x7f, 0x80, 0x5b, 0x40], ms(3));
    let rewind = |down| Event::Button {
        button: Button::Rewind,
        down,
    };
    assert_eq!(s.events(), [rewind(true), rewind(false)]);
}

#[test]
fn damaged_input_does_nothing() {
    let mut s = ready("units=1", &tracks(8));
    for bytes in [
        &[1, 2, 3, 0x7f][..],                     // data with no status
        &[0x90, 0x5e],                            // cut short
        &[0xe0, 0x10],                            // cut short by the next status
        &[0xe9, 1, 1, 0xef, 1, 1],                // faders that do not exist
        &[0x90, 0x74, 0x7f, 0x90, 0x7f, 0x7f],    // switches that do not exist
        &[0x91, 0x5e, 0x7f, 0xb1, 0x10, 1],       // other channels
        &[0xf0, 0, 0, 0x66, 0x14, 1, 1, 2, 0xf7], // challenge too short
        &[0xf0, 0, 0, 0x66, 0x14, 0xf7],          // no command
        &[0xf0, 0, 0, 0x66, 0x17, 3, 0xf7],       // another product
        &[0xf0, 0xf7, 0xf7, 0xf0, 0x7e],          // empty and unfinished
        &[0xf4, 0x90],                            // undefined status
    ] {
        s.receive(0, bytes, ms(1));
        assert_eq!(s.events(), [], "{bytes:x?}");
        assert!(s.output(0).is_empty(), "{bytes:x?}");
    }
    // And the next good message is still understood.
    s.receive(0, &[0x90, 0x18, 0x7f], ms(2));
    assert_eq!(s.events().len(), 1);
}

#[test]
fn a_held_fader_is_never_moved_and_settles_once_when_released() {
    let mut state = tracks(8);
    let mut s = ready("units=1", &state);
    s.receive(0, &[0x90, 0x68, 0x7f, 0xe0, 0x7f, 0x7f], ms(10));
    let held = |held| Event::Touch { on: ONE, held };
    let full = Event::Fader {
        on: ONE,
        position: 1.,
    };
    assert_eq!(s.events(), [held(true), full]);
    // Automation pulls the other way while the hand is on it.
    for n in 0..5000 {
        state.tracks[0].fader = (n % 100) as f32 / 100.;
        state.tracks[1].fader = 0.5;
        s.show(&state, ms(10 + n));
        let out = s.output(0);
        assert!(!out.contains(&0xe0), "fought the hand at {n}");
        // Its neighbour moves, once.
        assert_eq!(has(&out, &[0xe1, 0, 0x40]), n == 0);
    }
    s.receive(0, &[0x90, 0x68, 0], ms(6000));
    assert_eq!(s.events(), [held(false)]);
    state.tracks[0].fader = 1.;
    s.show(&state, ms(6001));
    assert_eq!(s.output(0), [0xe0, 0x7f, 0x7f]);
    s.show(&state, ms(6002));
    assert!(s.output(0).is_empty());
}

#[test]
fn fader_bits_are_least_significant_first() {
    let mut state = tracks(1);
    let mut s = ready("units=1", &state);
    s.receive(0, &[0x90, 0x68, 0x7f, 0xe0, 0x40, 0x55], ms(1));
    let raw = f32::from(0x55u16 << 7 | 0x40);
    let Event::Fader { position, .. } = s.events()[1] else {
        panic!()
    };
    assert_eq!(position, raw / 16383.);
    // The same value goes back out as the same bytes.
    s.receive(0, &[0x90, 0x68, 0], ms(2));
    state.tracks[0].fader = position;
    s.show(&state, ms(3));
    assert_eq!(s.output(0), [0xe0, 0x40, 0x55]);
}

#[test]
fn a_bank_move_under_the_hand_does_not_grab_the_new_track() {
    let state = tracks(20);
    let mut s = ready("units=1", &state);
    s.receive(0, &[0x90, 0x68, 0x7f, 0x90, 0x2f, 0x7f, 0x2f, 0], ms(1));
    let held = |held| Event::Touch { on: ONE, held };
    let bank = |first| Event::Bank { first };
    assert_eq!(s.events(), [held(true), bank(8), held(false)]);
    // The hand is still moving, but the strip is now track 108.
    s.receive(0, &[0xe0, 0, 0x20], ms(2));
    s.show(&state, ms(2));
    assert!(s.events().is_empty() && !s.output(0).contains(&0xe0));
    s.receive(0, &[0x90, 0x68, 0], ms(3));
    assert!(s.events().is_empty());
    s.show(&state, ms(4));
    assert_eq!(s.output(0), [0xe0, 0, 0]);
    s.receive(0, &[0x90, 0x68, 0x7f], ms(5));
    let on = Target::Track(108);
    assert_eq!(s.events(), [Event::Touch { on, held: true }]);
    // Channel and bank moves stop at the last full view.
    let press = |s: &mut Surface, id| {
        s.receive(0, &[0x90, id, 0x7f, id, 0], ms(6));
        s.events().retain(|e| matches!(e, Event::Bank { .. }));
        s.first()
    };
    let moves = [0x31, 0x2f, 0x2f, 0x31, 0x30, 0x2e, 0x2e, 0x2e];
    assert_eq!(
        moves.map(|id| press(&mut s, id)),
        [9, 12, 12, 12, 11, 3, 0, 0]
    );
}

#[test]
fn a_deleted_track_lets_go_of_its_fader() {
    let mut state = tracks(3);
    let mut s = ready("units=1", &state);
    s.receive(0, &[0x90, 0x68, 0x7f], ms(1));
    s.events();
    state.tracks.remove(0);
    s.show(&state, ms(2));
    assert_eq!(
        s.events(),
        [Event::Touch {
            on: ONE,
            held: false
        }]
    );
    s.receive(0, &[0xe0, 1, 1, 0x90, 0x17, 0x7f], ms(3));
    assert!(s.events().is_empty(), "strip 8 is empty");
}

#[test]
fn faders_without_touch_are_held_while_they_move() {
    let mut state = tracks(2);
    let mut s = ready("units=1\ntouch=false", &state);
    s.receive(0, &[0xe0, 0, 0x40], ms(600));
    s.receive(0, &[0xe0, 0, 0x60], ms(900));
    let events = s.events();
    let held = |held| Event::Touch { on: ONE, held };
    assert_eq!((events.len(), events[0]), (3, held(true)));
    state.tracks[0].fader = 0.1;
    s.show(&state, ms(1399));
    assert!(s.events().is_empty() && s.output(0).is_empty());
    s.show(&state, ms(1400));
    assert_eq!(s.events(), [held(false)]);
    assert_eq!(s.output(0)[0], 0xe0);
    // With touch, movement nobody caused is the motor's own.
    let mut s = ready("units=1", &state);
    s.receive(0, &[0xe0, 0, 0x40], ms(1));
    assert!(s.events().is_empty());
}

#[test]
fn lights_rings_meters_and_digits_send_only_changes() {
    let mut state = tracks(8);
    let mut s = ready("units=1", &state);
    s.show(&state, ms(1));
    assert!(s.output(0).is_empty());
    state.tracks[2].mute = true;
    state.lights.insert(Button::Play);
    s.show(&state, ms(2));
    assert_eq!(s.output(0), [0x90, 0x12, 0x7f, 0x90, 0x5e, 0x7f]);
    state.tracks[0].pot = Pot::Pan(0.);
    state.tracks[1].pot = Pot::Pan(-1.);
    state.tracks[2].pot = Pot::Level(1.);
    state.tracks[3].pot = Pot::Width(1.);
    s.show(&state, ms(3));
    let rings = [
        0xb0, 0x30, 0x46, 0xb0, 0x31, 1, 0xb0, 0x32, 0x2b, 0xb0, 0x33, 0x36,
    ];
    assert_eq!(s.output(0), rings);
    state.tracks[1].solo = true;
    s.show(&state, ms(4));
    // The solo button and the light that warns of any solo.
    assert_eq!(s.output(0), [0x90, 9, 0x7f, 0x90, 0x73, 0x7f]);
    // Louder side, repeated because the unit lets it fall.
    state.tracks[7].peak = [-30., -9.];
    s.show(&state, ms(5));
    assert_eq!(s.output(0), [0xd0, 0x77]);
    s.show(&state, ms(200));
    assert!(s.output(0).is_empty());
    s.show(&state, ms(255));
    assert_eq!(s.output(0), [0xd0, 0x77]);
    state.tracks[7].peak = [f32::NAN; 2];
    state.tracks[7].clip = true;
    s.show(&state, ms(256));
    assert_eq!(s.output(0), [0xd0, 0x70, 0xd0, 0x7e]);
    s.show(&state, ms(9000));
    assert!(s.output(0).is_empty(), "silence is not repeated");
    let code = |frames| Counter::Timecode {
        hours: 1,
        minutes: 0,
        seconds: 0,
        frames,
    };
    state.counter = code(9);
    s.show(&state, ms(9001));
    let out = s.output(0);
    assert!(has(&out, &[0x90, 0x71, 0x7f]) && has(&out, &[0xb0, 0x47, 0x71]));
    state.counter = code(8);
    s.show(&state, ms(9002));
    assert_eq!(s.output(0), [0xb0, 0x40, 0x38], "one digit changed");
    state.assignment = "Pn".into();
    s.show(&state, ms(9003));
    assert_eq!(s.output(0), [0xb0, 0x4a, 0x0e, 0xb0, 0x4b, 0x10]);
}

#[test]
fn text_waits_for_meters_in_the_display() {
    let state = tracks(1);
    let mut s = ready("units=1\nlcd_meters=true", &state);
    s.show(&state, ms(599));
    assert!(s.output(0).is_empty());
    s.show(&state, ms(600));
    assert!(has(&s.output(0), b"\x12\x00Tr 0   \xf7"));
}

#[test]
fn extenders_continue_the_bank_and_have_no_transport() {
    let mut state = tracks(30);
    state.lights.insert(Button::Play);
    let mut s = Surface::new(&profile("units=3\nmain=1")).unwrap();
    for unit in 0..3 {
        s.connect(unit, ms(0));
        let model = if unit == 1 { 0x14 } else { 0x15 };
        assert_eq!(s.output(unit)[4], model);
    }
    s.show(&state, ms(1000));
    let out = [0, 1, 2].map(|unit| s.output(unit));
    assert!(has(&out[0], b"\x15\x12\x00Tr 0 "));
    assert!(has(&out[1], b"\x14\x12\x00Tr 8 "));
    assert!(has(&out[2], b"\x15\x12\x00Tr 16"));
    let play = [0x90, 0x5e, 0x7f];
    assert_eq!([0, 1, 2].map(|i| has(&out[i], &play)), [false, true, false]);
    assert_eq!(
        [0, 1, 2].map(|i| out[i].contains(&0xe8)),
        [false, true, false]
    );
    s.receive(2, &[0x90, 0x10, 0x7f], ms(1001));
    s.receive(1, &[0x90, 0x70, 0x7f, 0x2f, 0x7f], ms(1001));
    let events = s.events();
    let mute = Event::Strip {
        track: 116,
        key: StripKey::Mute,
    };
    assert!(events.contains(&mute));
    let master = Event::Touch {
        on: Target::Master,
        held: true,
    };
    assert!(events.contains(&master));
    assert!(events.contains(&Event::Bank { first: 6 }));
}

#[test]
fn losing_a_unit_lets_go_and_its_return_restores_everything() {
    let mut state = tracks(8);
    state.tracks[0].fader = 1.;
    let mut s = ready("units=1", &state);
    s.receive(0, &[0x90, 0x68, 0x7f, 0x5b, 0x7f, 0xe0, 1], ms(1));
    s.events();
    s.disconnect(0);
    let rewind = Event::Button {
        button: Button::Rewind,
        down: false,
    };
    let gone = Event::Link { unit: 0, up: false };
    let let_go = Event::Touch {
        on: ONE,
        held: false,
    };
    assert_eq!(s.events(), [let_go, rewind, gone]);
    s.show(&state, ms(2));
    assert!(s.output(0).is_empty());
    s.connect(0, ms(3));
    // The half message from before does not join up with this one.
    s.receive(0, &[0x7f], ms(4));
    assert!(s.events().is_empty());
    s.receive(0, b"\xf0\0\0\x66\x14\x03ABCDEFG\xf7", ms(5));
    s.output(0);
    s.show(&state, ms(6));
    let out = s.output(0);
    assert!(has(&out, &[0xe0, 0x7f, 0x7f]) && has(&out, b"\x12\x00Tr 0 "));
    // A unit switched off and on introduces itself again on the same port.
    s.events();
    s.receive(0, b"\xf0\0\0\x66\x14\x01ABCDEFG\0\0\0\0\xf7", ms(7));
    assert_eq!(s.events(), [gone]);
    assert!(has(&s.output(0), b"\x02ABCDEFG\x0a\x00\x00\x70\xf7"));
    s.receive(0, b"\xf0\0\0\x66\x14\x03ABCDEFG\xf7", ms(8));
    s.show(&state, ms(9));
    assert!(has(&s.output(0), &[0xe0, 0x7f, 0x7f]));
}

#[test]
fn a_reset_lets_go_and_redraws() {
    let state = tracks(1);
    let mut s = ready("units=1", &state);
    let button = Button::Rewind;
    let press = |down| Event::Button { button, down };
    let touch = |held| Event::Touch { on: ONE, held };
    s.receive(0, &[0x90, 0x68, 0x7f, 0x5b, 0x7f, 0x5b, 0x7f], ms(1));
    assert_eq!(s.events(), [touch(true), press(true)], "one press");
    s.receive(0, &[0xff], ms(2));
    let gone = Event::Link { unit: 0, up: false };
    assert_eq!(s.events(), [touch(false), press(false), gone]);
    assert_eq!(s.output(0), [0xf0, 0, 0, 0x66, 0x14, 0, 0xf7]);
    let answer = [0xf0, 0, 0, 0x66, 0x14, 3, 1, 2, 3, 4, 5, 6, 7, 0xf7];
    s.receive(0, &answer, ms(3));
    s.show(&state, ms(3));
    let out = s.output(0);
    assert!(has(&out, &[0xe0, 0, 0]) && has(&out, b"\x12\x00Tr 0   \xf7"));
}

#[test]
fn a_cut_message_never_drives_a_fader_that_may_be_held() {
    let mut state = tracks(2);
    let mut s = ready("units=1", &state);
    let touch = |held| Event::Touch { on: ONE, held };
    let button = Button::Play;
    let play = |down| Event::Button { button, down };
    s.receive(0, &[0x90, 0x68, 0x7f], ms(1));
    // A cut fader message ends nothing, a cut button only itself.
    s.receive(
        0,
        &[0xe0, 0x10, 0x90, 0x5e, 0x7f, 0x90, 0x5e, 0x90, 0x5b],
        ms(2),
    );
    assert_eq!(s.events(), [touch(true), play(true), play(false)]);
    // This may have been the release. The session's move waits all the same.
    s.receive(0, &[0x90, 0x68, 0xb0], ms(3));
    assert_eq!(s.events(), [touch(false)]);
    state.tracks[0].fader = 1.;
    s.show(&state, ms(4));
    assert!(s.output(0).is_empty());
    // It was not: the hand moves on, and then lets go.
    s.receive(0, &[0xe0, 0, 0], ms(5));
    let position = 0.;
    assert_eq!(
        s.events(),
        [touch(true), Event::Fader { on: ONE, position }]
    );
    s.receive(0, &[0x90, 0x68, 0], ms(6));
    assert_eq!(s.events(), [touch(false)]);
    s.show(&state, ms(6));
    assert_eq!(s.output(0), [0xe0, 0x7f, 0x7f]);
    // Doubt also ends with a release that arrives.
    s.receive(0, &[0x90, 0x68, 0x7f, 0x90, 0x90, 0x68, 0], ms(7));
    assert_eq!(s.events(), [touch(true), touch(false)]);
    s.show(&state, ms(8));
    assert_eq!(s.output(0), [0xe0, 0x7f, 0x7f]);
}

#[test]
fn doubt_does_not_carry_a_hand_to_another_track() {
    let state = tracks(16);
    // The bank moves before the cut, or after it.
    for early in [true, false] {
        let mut s = ready("units=1", &state);
        s.receive(0, &[0x90, 0x68, 0x7f], ms(1));
        if early {
            s.view(8);
        }
        s.receive(0, &[0x90, 0x68, 0xb0], ms(2));
        s.view(8);
        s.events();
        s.receive(0, &[0xe0, 0, 0x20], ms(3));
        assert_eq!(s.events(), []);
        s.show(&state, ms(3));
        assert!(!has(&s.output(0), &[0xe0, 0, 0]));
        s.receive(0, &[0x90, 0x68, 0x7f], ms(4));
        let on = Target::Track(108);
        assert_eq!(s.events(), [Event::Touch { on, held: true }]);
    }
}

#[test]
fn remapped_buttons_act_and_light_as_their_new_selves() {
    let mut state = tracks(20);
    state.lights.insert(Button::Loop);
    let remap = "units=1\n[remap]\nf1=\"loop\"\nf2=\"bank_right\"\nplay=\"nothing\"";
    let mut s = Surface::new(&profile(remap)).unwrap();
    s.connect(0, ms(0));
    s.show(&state, ms(1000));
    let out = s.output(0);
    assert!(has(&out, &[0x90, 0x36, 0x7f]) && has(&out, &[0x90, 0x56, 0x7f]));
    s.receive(0, &[0x90, 0x36, 0x7f, 0x37, 0x7f, 0x5e, 0x7f], ms(1001));
    let looped = Event::Button {
        button: Button::Loop,
        down: true,
    };
    let bank = Event::Bank { first: 8 };
    assert_eq!(s.events()[1..], [looped, bank]);
}

#[test]
fn scrub_changes_what_the_wheel_does() {
    let state = tracks(1);
    let mut s = ready("units=1", &state);
    s.receive(0, &[0x90, 0x65, 0x7f, 0x65, 0, 0xb0, 0x3c, 2], ms(1));
    let wheel = Wheel::Scrub;
    assert_eq!(s.events(), [Event::Jog { wheel, ticks: 2 }]);
    s.show(&state, ms(2));
    assert_eq!(s.output(0), [0x90, 0x65, 0x7f]);
    s.receive(0, &[0x90, 0x65, 0x7f, 0x65, 0, 0xb0, 0x3c, 2], ms(3));
    let wheel = Wheel::Jog;
    assert_eq!(s.events(), [Event::Jog { wheel, ticks: 2 }]);
}

#[test]
fn bars_below_zero_have_a_minus() {
    let mut state = tracks(1);
    let mut s = ready("units=1", &state);
    let mut show = |bar, at| {
        state.counter = Counter::Bars {
            bar,
            beat: 1,
            tick: 0,
        };
        s.show(&state, ms(at));
        s.output(0)
    };
    // Digits count from the right. The bar has the last three.
    let out = show(-12, 9000);
    for digit in [[0xb0, 0x49, 0x2d], [0xb0, 0x48, 0x31], [0xb0, 0x47, 0x72]] {
        assert!(has(&out, &digit), "{digit:x?} in {out:x?}");
    }
    // Too long for its field, it is no other number.
    let out = show(-1234, 9001);
    assert_eq!(out, [0xb0, 0x47, 0x6d, 0xb0, 0x48, 0x2d]);
}
