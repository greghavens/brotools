//! Command|8 against bytes written by hand from the published capture notes.
use brotools_surface::*;
use std::time::Duration;

const WAKE: [u8; 3] = [0x90, 0, 0x7f];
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
fn ready(state: &State) -> Surface {
    let profile = built_in();
    let profile = profile.iter().find(|p| p.name == "Digidesign Command 8");
    let mut s = Surface::new(profile.unwrap()).unwrap();
    s.connect(0, ms(0));
    assert_eq!(s.output(0), WAKE);
    s.show(state, ms(0));
    assert_eq!(s.output(0), [], "it ignores everything before it wakes");
    s.receive(0, &WAKE, ms(0));
    assert_eq!(s.events(), [Event::Link { unit: 0, up: true }]);
    s
}

#[test]
fn wake_messages_are_sent_on_a_timer_and_never_answered() {
    let state = tracks(1);
    let mut s = ready(&state);
    s.show(&state, ms(0));
    s.output(0);
    s.receive(0, &WAKE, ms(100));
    s.show(&state, ms(3999));
    assert_eq!(s.output(0), []);
    s.show(&state, ms(4000));
    assert_eq!(s.output(0), WAKE);
    s.receive(0, &WAKE, ms(4001));
    s.receive(0, &[0x90, 5, 0x40, 0x0a, 0x4e], ms(4002));
    s.events();
    s.show(&state, ms(17001));
    s.output(0);
    let button = Button::Play;
    let expected = [
        Event::Touch {
            on: ONE,
            held: false,
        },
        Event::Button {
            button,
            down: false,
        },
        Event::Link { unit: 0, up: false },
    ];
    assert_eq!(s.events(), expected);
    s.receive(0, &WAKE, ms(17500));
    s.show(&state, ms(17500));
    assert!(has(&s.output(0), &[0xb0, 0, 0]), "redraws when it is back");
}

#[test]
fn the_same_number_means_different_things_in_each_bank() {
    let mut s = ready(&tracks(8));
    s.show(&tracks(8), ms(0));
    let strip = |track, key| Event::Strip { track, key };
    s.receive(0, &[0x90, 0, 0x47, 0, 7, 2, 0x43, 3, 0x40], ms(1));
    let keys = [
        strip(107, StripKey::Select),
        strip(103, StripKey::Solo),
        strip(100, StripKey::Mute),
    ];
    assert_eq!(s.events(), keys);
    // Number 5 is a touch, position C and QuickPunch.
    s.receive(0, &[0x90, 5, 0x41, 5, 0x4a, 5, 0x4e, 5, 0x0e], ms(2));
    let on = Target::Track(101);
    let button = |button, down| Event::Button { button, down };
    assert_eq!(
        s.events(),
        [
            Event::Touch { on, held: true },
            button(Button::SendC, true),
            button(Button::QuickPunch, true),
            button(Button::QuickPunch, false)
        ]
    );
    // Fader 2 at 1023 and at 513, a knob both ways.
    s.receive(
        0,
        &[0xb0, 0x39, 0x7f, 0x09, 0x40, 0x40, 0x41, 0x47, 0x3f],
        ms(3),
    );
    let fader = |position| Event::Fader { on, position };
    let pan = |track, ticks| Event::Pan { track, ticks };
    assert_eq!(
        s.events(),
        [fader(1.), fader(513. / 1023.), pan(100, 1), pan(107, -1)]
    );
}

#[test]
fn arrows_do_what_the_lit_button_says() {
    let state = tracks(40);
    let mut s = ready(&state);
    s.show(&state, ms(0));
    s.output(0);
    let right = [0x90, 6, 0x4d, 6, 0x0d];
    s.receive(0, &right, ms(1));
    assert_eq!(s.events(), [Event::Bank { first: 8 }]);
    // Nudge, and its light instead of the one for Bank.
    s.receive(0, &[0x90, 3, 0x4d, 3, 0x0d], ms(2));
    s.receive(0, &right, ms(2));
    assert_eq!(s.events(), [Event::Bank { first: 9 }]);
    s.show(&state, ms(2));
    let out = s.output(0);
    assert!(has(&out, &[0x90, 2, 0x0d]) && has(&out, &[0x90, 3, 0x4d]));
    // A press that began in Zoom ends there.
    s.receive(0, &[0x90, 4, 0x4d, 6, 0x4d, 2, 0x4d, 6, 0x0d], ms(3));
    let button = |down| Event::Button {
        button: Button::Right,
        down,
    };
    assert_eq!(s.events(), [button(true), button(false)]);
    // Also when the press is repeated in between.
    s.receive(
        0,
        &[0x90, 4, 0x4d, 6, 0x4d, 2, 0x4d, 6, 0x4d, 6, 0x0d],
        ms(4),
    );
    assert_eq!(s.events(), [button(true), button(false)]);
}

#[test]
fn everything_shown_uses_the_published_bytes() {
    let mut state = tracks(8);
    let mut s = ready(&state);
    s.show(&state, ms(0));
    let out = s.output(0);
    assert!(has(&out, b"\xf0\x13\x01\x40\x10\x7f\x00Track 0\xf7"));
    assert!(has(&out, b"\xf0\x13\x01\x40\x07\x7f\x00       \xf7"));
    let mut step = |change: &dyn Fn(&mut State), expected: &[u8]| {
        change(&mut state);
        s.show(&state, ms(1));
        assert_eq!(s.output(0), expected);
    };
    step(&|s| s.tracks[2].fader = 1., &[0xb0, 2, 0x7f]);
    // Select is lit through another number than it is read from.
    step(&|s| s.tracks[3].select = true, &[0x90, 1, 0x43]);
    step(&|s| s.tracks[3].arm = true, &[0x90, 4, 0x43]);
    step(&|s| s.tracks[3].arm = false, &[0x90, 4, 3]);
    step(&|s| s.lights.extend([Button::Play]), &[0x90, 10, 0x4e]);
    let center = [0xf0, 0x13, 1, 0, 5, 0x20, 0xf7];
    step(&|s| s.tracks[5].pot = Pot::Pan(0.), &center);
    // The eleventh lamp is bit 10, carried beside the strip number.
    let right = [0xf0, 0x13, 1, 0, 0x45, 0, 0xf7];
    step(&|s| s.tracks[5].pot = Pot::Pan(1.), &right);
    // Two rows, lit from the bottom, which is the high end.
    step(&|s| s.tracks[1].peak = [-30.; 2], &[0x90, 0x70, 1]);
    step(&|s| s.tracks[1].peak = [-99.; 2], &[0x90, 0x40, 1]);
}

#[test]
fn a_reset_lets_go_and_wakes_it_again() {
    let state = tracks(1);
    let mut s = ready(&state);
    s.show(&state, ms(0));
    s.output(0);
    s.receive(0, &[0x90, 5, 0x40, 0xff], ms(1));
    let touch = |held| Event::Touch { on: ONE, held };
    let link = |up| Event::Link { unit: 0, up };
    assert_eq!(s.events(), [touch(true), touch(false), link(false)]);
    s.show(&state, ms(2));
    assert_eq!(s.output(0), WAKE);
    s.receive(0, &[0x90, 5, 0x40], ms(3));
    assert_eq!(s.events(), [], "nothing counts before it answers");
    s.receive(0, &WAKE, ms(4));
    assert_eq!(s.events(), [link(true)]);
}

#[test]
fn a_cut_note_ends_only_what_has_its_number() {
    let state = tracks(8);
    let mut s = ready(&state);
    s.show(&state, ms(0));
    let touch = |held| Event::Touch { on: ONE, held };
    let button = Button::Play;
    let play = |down| Event::Button { button, down };
    s.receive(0, &[0x90, 5, 0x40, 0x0a, 0x4e, 0x90, 1, 0xb0], ms(1));
    assert_eq!(s.events(), [touch(true), play(true)]);
    s.receive(0, &[0x90, 0x0a, 0xb0], ms(2));
    assert_eq!(s.events(), [play(false)]);
    s.receive(0, &[0x90, 5, 0xb0], ms(3));
    assert_eq!(s.events(), [touch(false)]);
}

#[test]
fn damaged_input_does_nothing() {
    let mut s = ready(&tracks(8));
    s.show(&tracks(8), ms(0));
    for bytes in [
        &[0x90, 5][..],
        &[0xb0, 0x48, 1, 0xb0, 0x7f, 1],
        &[0x90, 0x20, 0x4e, 0x90, 1, 0x47],
        &[0x91, 0, 0x40, 0xb1, 0, 1],
        &[0xf0, 0x13, 1, 0x90],
        &[0x90, 0x0a, 0x0e],
    ] {
        s.receive(0, bytes, ms(1));
        assert_eq!(s.events(), [], "{bytes:x?}");
    }
}
