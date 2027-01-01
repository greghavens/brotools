//! HUI against bytes written by hand from the published observations.
use brotools_surface::*;
use std::time::Duration;

const PING: [u8; 3] = [0x90, 0, 0];
const REPLY: [u8; 3] = [0x90, 0, 0x7f];
const ONE: Target = Target::Track(100);

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}
fn new(units: u8) -> Surface {
    let text = format!("schema=1\nname=\"T\"\nprotocol=\"hui\"\nunits={units}");
    Surface::new(&Profile::parse(&text).unwrap()).unwrap()
}
fn tracks(n: u64) -> State {
    let track = |i| Track {
        id: 100 + i,
        name: format!("T{i}"),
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
fn ready(state: &State) -> Surface {
    let mut s = new(1);
    s.connect(0, ms(0));
    assert_eq!(s.output(0), PING);
    s.receive(0, &REPLY, ms(0));
    s.show(state, ms(0));
    s.output(0);
    assert_eq!(s.events(), [Event::Link { unit: 0, up: true }]);
    s
}
/// A press as a unit sends it: zone select, then port.
fn press(zone: u8, port: u8) -> [u8; 6] {
    [0xb0, 0x0f, zone, 0xb0, 0x2f, 0x40 | port]
}
fn release(zone: u8, port: u8) -> [u8; 6] {
    [0xb0, 0x0f, zone, 0xb0, 0x2f, port]
}

#[test]
fn function_keys_report_press_and_release_in_order() {
    let mut s = ready(&tracks(1));
    for (port, button) in [
        Button::F1,
        Button::F2,
        Button::F3,
        Button::F4,
        Button::F5,
        Button::F6,
        Button::F7,
        Button::F8,
    ]
    .into_iter()
    .enumerate()
    {
        s.receive(0, &press(27, port as u8), ms(10));
        s.receive(0, &release(27, port as u8), ms(11));
        assert_eq!(
            s.events(),
            [
                Event::Button { button, down: true },
                Event::Button {
                    button,
                    down: false
                }
            ]
        );
    }
}
#[test]
fn pings_every_second_and_draws_after_the_first_reply() {
    let state = tracks(1);
    let mut s = new(1);
    s.connect(0, ms(0));
    s.show(&state, ms(500));
    assert_eq!(s.output(0), PING);
    s.show(&state, ms(1000));
    assert_eq!(s.output(0), PING);
    s.receive(0, &REPLY, ms(1100));
    s.show(&state, ms(1100));
    let out = s.output(0);
    assert!(has(&out, b"\xf0\0\0\x66\x05\x00\x10\x00T0  \xf7"));
    assert!(has(&out, &[0xb0, 0, 0, 0xb0, 0x20, 0]));
    assert!(
        !has(&out, &[0x0c, 0x1d]),
        "never click, beep or switch relays"
    );
}

#[test]
fn silence_means_offline_and_a_reply_restores_everything() {
    let mut state = tracks(1);
    state.tracks[0].fader = 1.;
    let mut s = ready(&state);
    s.receive(0, &press(0, 0), ms(10));
    s.receive(0, &press(0x0e, 1), ms(10));
    s.events();
    s.show(&state, ms(1000));
    s.show(&state, ms(2000));
    assert!(s.events().is_empty());
    s.show(&state, ms(3000));
    let rewind = Event::Button {
        button: Button::Rewind,
        down: false,
    };
    let let_go = Event::Touch {
        on: ONE,
        held: false,
    };
    let gone = Event::Link { unit: 0, up: false };
    assert_eq!(s.events(), [let_go, rewind, gone]);
    assert_eq!(s.output(0), [PING; 3].concat());
    s.receive(0, &REPLY, ms(3100));
    s.show(&state, ms(3100));
    assert!(has(&s.output(0), &[0xb0, 0, 0x7f, 0xb0, 0x20, 0x7f]));
}

#[test]
fn nothing_can_be_held_before_the_first_reply() {
    let state = tracks(1);
    let mut s = ready(&state);
    for at in [1000, 2000, 3000] {
        s.show(&state, ms(at));
    }
    assert_eq!(s.events(), [Event::Link { unit: 0, up: false }]);
    s.receive(0, &press(0, 0), ms(3001));
    s.receive(0, &press(0x0e, 4), ms(3001));
    assert_eq!(s.events(), []);
    s.receive(0, &REPLY, ms(3100));
    s.receive(0, &[0xb0, 0, 0x7f, 0x20, 0x7f], ms(3101));
    // The link is back without a stale hand on the fader.
    assert_eq!(s.events(), [Event::Link { unit: 0, up: true }]);
}

#[test]
fn a_cut_port_ends_only_its_zone() {
    let state = tracks(8);
    let mut s = ready(&state);
    s.receive(0, &press(0, 0), ms(1));
    s.receive(0, &press(0x0e, 4), ms(1));
    let touch = |held| Event::Touch { on: ONE, held };
    let button = Button::Play;
    let play = |down| Event::Button { button, down };
    assert_eq!(s.events(), [touch(true), play(true)]);
    s.receive(0, &[0xb0, 0x2f, 0xb0], ms(2));
    assert_eq!(s.events(), [play(false)]);
    // The zone is still known.
    s.receive(0, &[0x2f, 0x43], ms(3));
    let button = Button::Stop;
    assert_eq!(s.events(), [Event::Button { button, down: true }]);
    // A lost zone could have been any.
    s.receive(0, &[0xb0, 0x0f, 0xb0, 0x2f, 0x44], ms(4));
    let stop = Event::Button {
        button,
        down: false,
    };
    assert_eq!(s.events(), [touch(false), stop]);
}

#[test]
fn a_reset_or_a_long_pause_of_ours_redraws() {
    let state = tracks(1);
    let mut s = ready(&state);
    // Switched off and on.
    s.receive(0, &[0xff], ms(10));
    assert_eq!(s.events(), [Event::Link { unit: 0, up: false }]);
    s.show(&state, ms(20));
    assert_eq!(s.output(0), PING);
    s.receive(0, &REPLY, ms(30));
    s.show(&state, ms(30));
    assert!(has(&s.output(0), b"\x10\x00T0  "));
    // We stalled, so the unit has gone offline by itself.
    s.events();
    s.show(&state, ms(2100));
    assert_eq!(s.events(), [Event::Link { unit: 0, up: false }]);
    assert_eq!(s.output(0), PING);
}

#[test]
fn switches_need_a_zone_and_a_valid_port() {
    let mut s = ready(&tracks(8));
    // A port with no zone, a zone and a port that do not exist, cut messages.
    for bytes in [
        &[0xb0, 0x2f, 0x43][..],
        &press(0x1e, 0),
        &press(0x7f, 0),
        &[0xb0, 0x0f, 0x0e, 0xb0, 0x2f, 0x48, 0xb0, 0x2f, 0x14],
        &press(0x16, 0),
        &[0xb1, 0x0f, 0x0e, 0xb1, 0x2f, 0x44],
        &[0xf0, 0, 0, 0x66, 5, 0, 0xb0, 0x0f],
    ] {
        s.receive(0, bytes, ms(1));
        assert_eq!(s.events(), [], "{bytes:x?}");
    }
    let mut bytes = vec![];
    for port in 1..8 {
        bytes.extend(press(4, port));
        bytes.extend(release(4, port));
    }
    s.receive(0, &bytes, ms(2));
    use StripKey::*;
    let keys = [Select, Mute, Solo, Auto, Pot, Insert, Arm];
    let strip = |key| Event::Strip { track: 104, key };
    assert_eq!(s.events(), keys.map(strip));
    // Stop, play and record in one zone under running status.
    s.receive(
        0,
        &[0xb0, 0x0f, 0x0e, 0x2f, 0x43, 0x2f, 3, 0x2f, 0x44],
        ms(3),
    );
    let button = |button, down| Event::Button { button, down };
    let expected = [
        button(Button::Stop, true),
        button(Button::Stop, false),
        button(Button::Play, true),
    ];
    assert_eq!(s.events(), expected);
    s.receive(0, &press(0x1d, 1), ms(4));
    assert_eq!(s.events(), [button(Button::FootB, true)]);
}

#[test]
fn fader_halves_have_to_arrive_in_order() {
    let mut s = ready(&tracks(8));
    s.receive(0, &press(0, 0), ms(1));
    s.events();
    // A low half alone, then two high halves, then one low half.
    s.receive(0, &[0xb0, 0x20, 5, 0xb0, 0, 1, 0xb0, 0, 0x40], ms(2));
    assert_eq!(s.events(), []);
    s.receive(0, &[0xb0, 0x20], ms(2));
    s.receive(0, &[0], ms(2));
    let position = 8192. / 16383.;
    assert_eq!(s.events(), [Event::Fader { on: ONE, position }]);
    s.receive(0, &[0xb0, 0x20, 0], ms(3));
    assert_eq!(s.events(), [], "the high half is used once");
    // Nine bits, all set, is the top.
    s.receive(0, &[0xb0, 0, 0x7f, 0x20, 0x60], ms(4));
    let position = 1.;
    assert_eq!(s.events(), [Event::Fader { on: ONE, position }]);
}

#[test]
fn a_held_fader_is_never_moved_and_settles_once_when_released() {
    let mut state = tracks(8);
    let mut s = ready(&state);
    s.receive(0, &press(0, 0), ms(1));
    let held = |held| Event::Touch { on: ONE, held };
    assert_eq!(s.events(), [held(true)]);
    for n in 1..1000 {
        state.tracks[0].fader = n as f32 / 1000.;
        s.receive(0, &REPLY, ms(n));
        s.show(&state, ms(n));
        assert!(s.output(0).is_empty(), "fought the hand at {n}");
    }
    s.receive(0, &release(0, 0), ms(999));
    assert_eq!(s.events(), [held(false)]);
    state.tracks[0].fader = 0.;
    s.show(&state, ms(999));
    assert_eq!(s.output(0), [0xb0, 0, 0, 0xb0, 0x20, 0]);
    s.show(&state, ms(999));
    assert!(s.output(0).is_empty());
}

#[test]
fn wheels_turn_the_other_way_round_from_mackie_control() {
    let mut s = ready(&tracks(8));
    let bytes = [
        0xb0, 0x40, 0x41, 0x47, 3, 0x0d, 0x42, 0x0d, 1, 0x4c, 0x41, 0x40, 0x40,
    ];
    s.receive(0, &bytes, ms(1));
    let wheel = Wheel::Jog;
    let expected = [
        Event::Pan {
            track: 100,
            ticks: 1,
        },
        Event::Pan {
            track: 107,
            ticks: -3,
        },
        Event::Jog { wheel, ticks: 2 },
        Event::Jog { wheel, ticks: -1 },
        Event::Parameter { knob: 4, ticks: 1 },
    ];
    assert_eq!(s.events(), expected);
}

#[test]
fn everything_shown_uses_the_published_bytes() {
    let mut state = tracks(8);
    let mut s = ready(&state);
    state.tracks[4].solo = true;
    s.show(&state, ms(1));
    let solo = [0xb0, 0x0c, 4, 0xb0, 0x2c, 0x43];
    let warning = [0xb0, 0x0c, 0x16, 0xb0, 0x2c, 0x43];
    assert_eq!(s.output(0), [solo, warning].concat());
    state.lights.insert(Button::Record);
    s.show(&state, ms(2));
    assert_eq!(s.output(0), [0xb0, 0x0c, 0x0e, 0xb0, 0x2c, 0x45]);
    state.lights.clear();
    s.show(&state, ms(3));
    assert_eq!(s.output(0), [0xb0, 0x0c, 0x0e, 0xb0, 0x2c, 5]);
    state.tracks[1].pot = Pot::Pan(1.);
    s.show(&state, ms(4));
    assert_eq!(s.output(0), [0xb0, 0x11, 0x0b]);
    // Both sides, the right at clip, then repeated while it lasts.
    state.tracks[2].peak = [-60., 0.];
    s.show(&state, ms(5));
    let meters = [0xa0, 2, 1, 0xa0, 2, 0x1c];
    assert_eq!(s.output(0), meters);
    s.show(&state, ms(255));
    assert_eq!(s.output(0), meters);
    state.tracks[2].peak = [-90.; 2];
    s.show(&state, ms(256));
    s.output(0);
    state.counter = Counter::Timecode {
        hours: 12,
        minutes: 34,
        seconds: 56,
        frames: 7,
    };
    s.show(&state, ms(257));
    let light = [0xb0, 0x0c, 0x16, 0xb0, 0x2c, 0x40];
    let digits = [
        0xf0, 0, 0, 0x66, 5, 0, 0x11, 7, 0, 0x16, 5, 0x14, 3, 0x12, 1, 0xf7,
    ];
    assert_eq!(s.output(0), [&light[..], &digits].concat());
    state.assignment = "Pan".into();
    s.show(&state, ms(258));
    assert_eq!(s.output(0), b"\xf0\0\0\x66\x05\x00\x10\x08Pan \xf7");
    // Only the piece of the line that changed.
    state.message[1] = "          0123456789".into();
    s.show(&state, ms(259));
    assert_eq!(s.output(0), b"\xf0\0\0\x66\x05\x00\x12\x050123456789\xf7");
}

#[test]
fn several_units_share_one_bank_and_fail_alone() {
    let state = tracks(40);
    let mut s = new(3);
    for unit in 0..3 {
        s.connect(unit, ms(0));
        s.receive(unit, &REPLY, ms(0));
    }
    s.show(&state, ms(0));
    for (unit, name) in [b"\x10\x00T0  ", b"\x10\x00T8  ", b"\x10\x00T16 "]
        .iter()
        .enumerate()
    {
        assert!(has(&s.output(unit), *name));
    }
    s.events();
    s.receive(2, &press(7, 2), ms(1));
    let key = StripKey::Mute;
    assert_eq!(s.events(), [Event::Strip { track: 123, key }]);
    // Zones are remembered for each unit on its own.
    s.receive(1, &[0xb0, 0x2f, 0x42], ms(1));
    assert_eq!(s.events(), []);
    s.receive(1, &press(0x0a, 3), ms(2));
    assert_eq!(s.events(), [Event::Bank { first: 16 }]);
    for at in [1000, 2000, 3000] {
        s.receive(0, &REPLY, ms(at));
        s.receive(1, &REPLY, ms(at));
        s.show(&state, ms(at));
    }
    assert_eq!(s.events(), [Event::Link { unit: 2, up: false }]);
}

#[test]
fn bars_below_zero_are_blank_without_a_minus() {
    let mut state = tracks(1);
    let mut s = ready(&state);
    let mut show = |bar, at| {
        state.counter = Counter::Bars {
            bar,
            beat: 1,
            tick: 20,
        };
        s.show(&state, ms(at));
        s.output(0)
    };
    // From the right: ticks, the beat with its point, then the bar.
    let zero = [0x11, 0, 2, 0, 0x11, 0x20, 0x10, 0x20, 0x20, 0xf7];
    assert!(has(&show(0, 1), &zero));
    let blank = [0x11, 0, 2, 0, 0x11, 0x20, 0x20, 0x20, 0x20, 0xf7];
    assert!(has(&show(-1, 2), &blank));
    assert!(!has(&show(-1234, 3), &[0x11]), "still blank");
}
