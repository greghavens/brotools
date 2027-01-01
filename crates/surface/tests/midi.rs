//! Controllers described message by message, learning, and fixed faders.
use brotools_surface::*;
use std::time::Duration;

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}
fn state(faders: &[f32]) -> State {
    let track = |(id, fader): (u64, &f32)| Track {
        id,
        fader: *fader,
        pot: Pot::Pan(0.),
        ..Track::default()
    };
    State {
        tracks: (100..).zip(faders).map(track).collect(),
        ..State::default()
    }
}
fn profile(head: &str, controls: &str) -> Result<Profile, String> {
    let start = "schema=1\nname=\"T\"\nprotocol=\"midi\"\nunits=1\nstrips=2\n";
    Profile::parse(&format!("{start}{head}\ncontrols=[{controls}]"))
}
fn ready(head: &str, controls: &str, state: &State) -> Surface {
    let mut s = Surface::new(&profile(head, controls).unwrap()).unwrap();
    s.connect(0, ms(0));
    s.show(state, ms(0));
    s
}
const FIXED: &str = "touch=false\nmotor=false";
const FADERS: &str = "{does={fader=1},kind=\"cc\",channel=1,number=7},{does={fader=2},kind=\"cc\",channel=2,number=7},{does={pan=1},kind=\"cc\",channel=1,number=10}";

fn positions(s: &mut Surface) -> Vec<(u64, u8)> {
    let position = |e| match e {
        Event::Fader {
            on: Target::Track(id),
            position,
        } => Some((id, (position * 127.).round() as u8)),
        _ => None,
    };
    s.events().into_iter().filter_map(position).collect()
}

#[test]
fn a_fixed_fader_waits_until_it_meets_the_value() {
    let mut state = state(&[0.5, 0.]);
    let mut s = ready(FIXED, FADERS, &state);
    s.receive(0, &[0xb0, 7, 10, 7, 30], ms(1));
    // Not even a hold is reported, or automation would start writing.
    assert_eq!(s.events(), [Event::Link { unit: 0, up: true }]);
    // It can jump over the value between two messages.
    s.receive(0, &[0xb0, 7, 80, 7, 90], ms(2));
    assert_eq!(positions(&mut s), [(100, 80), (100, 90)]);
    // The session follows. Moving it elsewhere lets go of the fader.
    state.tracks[0].fader = 90. / 127.;
    s.show(&state, ms(3));
    state.tracks[0].fader = 0.1;
    s.show(&state, ms(600));
    s.events();
    s.receive(0, &[0xb0, 7, 91], ms(601));
    assert_eq!(positions(&mut s), []);
    s.receive(0, &[0xb0, 7, 13], ms(602));
    assert_eq!(positions(&mut s), [(100, 13)]);
}

#[test]
fn a_fixed_fader_waits_again_after_a_bank_move() {
    let state = state(&[0.5, 0., 0.9, 0.]);
    let mut s = ready(FIXED, FADERS, &state);
    s.receive(0, &[0xb0, 7, 64], ms(1));
    assert_eq!(positions(&mut s), [(100, 64)]);
    s.view(2);
    s.show(&state, ms(1000));
    s.receive(0, &[0xb0, 7, 70], ms(1001));
    assert_eq!(positions(&mut s), []);
    s.receive(0, &[0xb0, 7, 120], ms(1002));
    assert_eq!(positions(&mut s), [(102, 120)]);
    // A pan knob waits in the same way, here from the center.
    s.receive(0, &[0xb0, 10, 10, 10, 20], ms(1003));
    assert_eq!(s.events(), []);
    s.receive(0, &[0xb0, 10, 127], ms(1004));
    assert_eq!(s.events(), [Event::PanTo { track: 102, at: 1. }]);
}

#[test]
fn motors_without_touch_do_not_feed_back() {
    let head = "touch=false";
    let controls = "{does={fader=1},kind=\"cc14\",channel=1,number=1,feedback=true}";
    let mut state = state(&[0., 0.]);
    let mut s = ready(head, controls, &state);
    s.receive(0, &[0xb0, 99, 1], ms(1));
    s.events();
    state.tracks[0].fader = 1.;
    s.show(&state, ms(1000));
    assert_eq!(s.output(0).split_off(6), [0xb0, 1, 0x7f, 0xb0, 0x21, 0x7f]);
    // The unit reports the whole journey and then the end of it.
    for (at, step) in [(1050, 20), (1100, 70), (1200, 127), (1900, 127)] {
        s.receive(0, &[0xb0, 1, step, 0x21, 0x7f], ms(at));
        assert_eq!(s.events(), [], "{at}");
        s.show(&state, ms(at));
        assert!(s.output(0).is_empty(), "{at}");
    }
    // A hand is still noticed.
    s.receive(0, &[0xb0, 1, 100, 0x21, 0x7f], ms(1950));
    assert_eq!(positions(&mut s), [(100, 100)]);
}

#[test]
fn a_hand_on_a_motor_without_touch_stops_it() {
    let controls = "{does={fader=1},kind=\"cc\",channel=1,number=1,feedback=true},{does={fader=2},kind=\"cc\",channel=1,number=2}";
    let mut state = state(&[0., 0.]);
    let mut s = ready("touch=false", controls, &state);
    s.receive(0, &[0xb0, 1, 0], ms(1));
    s.events();
    s.show(&state, ms(2));
    state.tracks[0].fader = 1.;
    s.show(&state, ms(2000));
    s.output(0);
    // Caught on the way up and pushed back.
    s.receive(0, &[0xb0, 1, 50, 1, 40], ms(2100));
    assert_eq!(positions(&mut s), [(100, 40)]);
    state.tracks[0].fader = 0.9;
    s.show(&state, ms(2110));
    assert!(s.output(0).is_empty(), "fought the hand");
    // Fader 2 is never sent anywhere, so nothing of it is an echo.
    state.tracks[1].fader = 1.;
    s.show(&state, ms(3000));
    s.receive(0, &[0xb0, 2, 127, 2, 64], ms(3001));
    assert_eq!(positions(&mut s), [(101, 127), (101, 64)]);
}

#[test]
fn a_fixed_fader_lets_go_as_soon_as_the_session_moves() {
    let mut state = state(&[0.8, 0.]);
    let mut s = ready(FIXED, FADERS, &state);
    s.receive(0, &[0xb0, 7, 102], ms(1));
    assert_eq!(positions(&mut s), [(100, 102)]);
    state.tracks[0].fader = 0.1;
    s.show(&state, ms(100));
    s.receive(0, &[0xb0, 7, 103], ms(200));
    assert_eq!(positions(&mut s), []);
}

#[test]
fn repeats_and_resets_leave_nothing_down() {
    let controls = "{does={button=\"play\"},kind=\"note\",channel=1,number=1},{does=\"touch_master\",kind=\"note\",channel=1,number=2},{does=\"master\",kind=\"cc14\",channel=1,number=3,feedback=true}";
    let mut s = ready("", controls, &state(&[0., 0.]));
    s.receive(0, &[0x90, 1, 9, 1, 9, 2, 9, 0xb0, 3, 64], ms(1));
    let button = Button::Play;
    let play = |down| Event::Button { button, down };
    let on = Target::Master;
    let touch = |held| Event::Touch { on, held };
    let link = |up| Event::Link { unit: 0, up };
    assert_eq!(s.events(), [link(true), play(true), touch(true)]);
    s.receive(0, &[0xff], ms(2));
    assert_eq!(s.events(), [touch(false), play(false), link(false)]);
    // The high half from before the reset is forgotten, and all is redrawn.
    s.output(0);
    s.receive(0, &[0x90, 2, 9, 0xb0, 0x23, 1], ms(3));
    assert_eq!(s.events(), [link(true), touch(true)]);
    s.receive(0, &[0x90, 2, 0], ms(4));
    s.show(&state(&[0., 0.]), ms(4));
    assert_eq!(s.output(0), [0xb0, 3, 0, 0xb0, 0x23, 0]);
}

#[test]
fn two_controls_for_one_button_hold_it_together() {
    let controls = "{does={button=\"play\"},kind=\"note\",channel=1,number=1},{does={button=\"play\"},kind=\"note\",channel=1,number=2}";
    let mut s = ready("mmc=true", controls, &state(&[0., 0.]));
    let button = Button::Play;
    let play = |down| Event::Button { button, down };
    s.receive(0, &[0x90, 1, 9, 2, 9, 2, 0], ms(1));
    // A Machine Control click changes nothing while a finger is on it.
    s.receive(0, &[0xf0, 0x7f, 0x7f, 6, 2, 0xf7], ms(2));
    assert_eq!(s.events(), [Event::Link { unit: 0, up: true }, play(true)]);
    s.receive(0, &[0x90, 1, 0], ms(3));
    assert_eq!(s.events(), [play(false)]);
}

#[test]
fn a_cut_message_lets_go_of_what_it_may_have_ended() {
    let controls = "{does={button=\"play\"},kind=\"note\",channel=1,number=1},{does={button=\"play\"},kind=\"note\",channel=1,number=2},{does={touch=1},kind=\"note\",channel=1,number=3},{does={fader=1},kind=\"cc\",channel=1,number=1,feedback=true}";
    let mut s = ready("", controls, &state(&[0., 0.]));
    let button = Button::Play;
    let play = |down| Event::Button { button, down };
    let on = Target::Track(100);
    let touch = |held| Event::Touch { on, held };
    s.receive(0, &[0x90, 1, 9, 2, 9, 3, 9], ms(1));
    s.events();
    // The release of note 1 loses its end, or everything but its status.
    s.receive(0, &[0x80, 1, 0x80, 2, 0], ms(2));
    assert_eq!(s.events(), [play(false)], "the touch is another matter");
    s.receive(0, &[0x90, 1, 9, 2, 9, 0x80, 0x80, 2, 0], ms(2));
    assert_eq!(s.events(), [play(true), play(false), touch(false)]);
    s.receive(0, &[0x90, 2, 9, 2, 0], ms(3));
    assert_eq!(s.events(), [play(true), play(false)]);
}

#[test]
fn a_doubtful_touch_outlives_the_release_of_another() {
    let controls = "{does={touch=1},kind=\"note\",channel=1,number=3},{does={touch=1},kind=\"note\",channel=1,number=4},{does={fader=1},kind=\"cc\",channel=1,number=1,feedback=true}";
    let mut state = state(&[0., 0.]);
    let mut s = ready("", controls, &state);
    let on = Target::Track(100);
    let touch = |held| Event::Touch { on, held };
    s.receive(0, &[0x90, 3, 9, 4, 9], ms(1));
    s.show(&state, ms(1));
    s.output(0);
    assert_eq!(s.events()[1..], [touch(true)]);
    s.receive(0, &[0x90, 3, 0x80], ms(2));
    assert_eq!(s.events(), [], "the other one is certain");
    s.receive(0, &[0x80, 4, 0], ms(3));
    assert_eq!(s.events(), [touch(false)]);
    state.tracks[0].fader = 1.;
    s.show(&state, ms(4));
    assert!(s.output(0).is_empty());
    // A move takes hold again, and a second cut ends that too.
    s.receive(0, &[0xb0, 1, 64], ms(5));
    s.receive(0, &[0x80, 3, 0xb0], ms(6));
    let position = 64. / 127.;
    assert_eq!(
        s.events(),
        [touch(true), Event::Fader { on, position }, touch(false)]
    );
    s.show(&state, ms(7));
    assert!(s.output(0).is_empty());
    s.receive(0, &[0x80, 3, 0], ms(8));
    s.show(&state, ms(8));
    assert_eq!(s.output(0), [0xb0, 1, 127]);
    // The press of note 3 is cut. Note 4 does not speak for it.
    state.tracks[0].fader = 0.;
    s.receive(0, &[0x90, 4, 9, 0x90, 3, 0x80, 4, 0], ms(9));
    assert_eq!(s.events(), [touch(true), touch(false)]);
    s.show(&state, ms(10));
    assert!(s.output(0).is_empty());
    // A release that is cut was no press.
    s.receive(0, &[0x90, 3, 9, 3, 0, 4, 9, 0x80, 3, 0x80, 4, 0], ms(11));
    s.show(&state, ms(11));
    assert_eq!(s.output(0), [0xb0, 1, 0]);
}

#[test]
fn buttons_with_one_function_hold_it_together() {
    let text = "schema=1\nname=\"T\"\nprotocol=\"mackie_control\"\nunits=2\n[remap]\nf1=\"play\"";
    let mut s = Surface::new(&Profile::parse(text).unwrap()).unwrap();
    let button = Button::Play;
    let play = |down| Event::Button { button, down };
    for unit in [0, 1] {
        s.connect(unit, ms(0));
        // Play, then F1 down and up.
        s.receive(unit, &[0x90, 0x5e, 9, 0x36, 9, 0x36, 0], ms(1));
    }
    let link = |unit, up| Event::Link { unit, up };
    assert_eq!(s.events(), [link(0, true), play(true), link(1, true)]);
    s.disconnect(0);
    assert_eq!(s.events(), [link(0, false)]);
    s.disconnect(1);
    assert_eq!(s.events(), [play(false), link(1, false)]);
}

#[test]
fn fine_pan_moves_are_not_echoes() {
    let controls = "{does={pan=1},kind=\"pitch\",channel=1,feedback=true}";
    let mut s = ready("", controls, &state(&[0., 0.]));
    assert_eq!(s.output(0), [0xe0, 0, 0x40]);
    s.receive(0, &[0xe0, 0, 0x40, 1, 0x40], ms(1000));
    assert_eq!(s.events().len(), 2, "the link and one move");
}

#[test]
fn a_rounded_pan_echo_changes_nothing() {
    let controls = "{does={pan=1},kind=\"cc\",channel=1,number=1,feedback=true}";
    let state = state(&[0., 0.]);
    let mut s = ready("", controls, &state);
    assert_eq!(s.output(0), [0xb0, 1, 64]);
    s.receive(0, &[0xb0, 1, 64], ms(1));
    assert_eq!(s.events(), [Event::Link { unit: 0, up: true }]);
    s.receive(0, &[0xb0, 1, 65, 1, 63], ms(2));
    assert_eq!(s.events().len(), 2);
}

#[test]
fn every_kind_of_message_is_understood() {
    let controls = "\
        {does=\"master\",kind=\"pitch\",channel=9},\
        {does={touch=1},kind=\"note\",channel=1,number=1},\
        {does={mute=2},kind=\"note\",channel=1,number=2,feedback=true},\
        {does={solo=2},kind=\"cc\",channel=1,number=3,mode=\"latch\"},\
        {does={turn=1},kind=\"cc\",channel=1,number=4,mode=\"offset\"},\
        {does={turn=2},kind=\"cc\",channel=1,number=5,mode=\"sign_bit\"},\
        {does=\"jog\",kind=\"cc\",channel=1,number=6,mode=\"twos_complement\"},\
        {does={button=\"play\"},kind=\"cc\",channel=1,number=7,mode=\"latch\",feedback=true}";
    let mut state = state(&[0., 0.]);
    let mut s = ready("mmc=true", controls, &state);
    s.receive(0, &[0x90, 1, 5, 0x80, 1, 5], ms(1));
    let touch = |held| Event::Touch {
        on: Target::Track(100),
        held,
    };
    let up = Event::Link { unit: 0, up: true };
    assert_eq!(s.events(), [up, touch(true), touch(false)]);
    s.receive(0, &[0x90, 2, 1, 2, 0, 0xb0, 3, 127, 3, 0], ms(2));
    let strip = |key| Event::Strip { track: 101, key };
    let (mute, solo) = (strip(StripKey::Mute), strip(StripKey::Solo));
    assert_eq!(s.events(), [mute, solo, solo]);
    s.receive(0, &[0xb0, 4, 0x3e, 5, 0x43, 5, 3, 6, 0x7f, 6, 1], ms(3));
    let pan = |track, ticks| Event::Pan { track, ticks };
    let wheel = Wheel::Jog;
    let jog = |ticks| Event::Jog { wheel, ticks };
    let expected = [pan(100, -2), pan(101, -3), pan(101, 3), jog(-1), jog(1)];
    assert_eq!(s.events(), expected);
    let click = |button| [true, false].map(|down| Event::Button { button, down });
    s.receive(0, &[0xb0, 7, 0], ms(4));
    assert_eq!(s.events(), click(Button::Play));
    // Machine Control record strobe, as the specification numbers it.
    s.receive(0, &[0xf0, 0x7f, 0x7f, 6, 6, 0xf7], ms(4));
    assert_eq!(s.events(), click(Button::Record));
    s.receive(
        0,
        &[0xf0, 0x7f, 0x7f, 6, 0xf7, 0xf0, 0x7e, 0, 6, 1, 0xf7],
        ms(4),
    );
    assert_eq!(s.events(), []);
    // The master has no motor, so it waits at the bottom, then counts as held.
    s.receive(0, &[0xe8, 0x7f, 0x7f], ms(5));
    assert_eq!(s.events(), []);
    s.receive(0, &[0xe8, 0, 0], ms(5));
    let on = Target::Master;
    let position = 0.;
    let held = Event::Touch { on, held: true };
    assert_eq!(s.events(), [held, Event::Fader { on, position }]);
    s.show(&state, ms(6));
    s.output(0);
    state.tracks[1].mute = true;
    state.lights.insert(Button::Play);
    s.show(&state, ms(7));
    assert_eq!(s.output(0), [0x90, 2, 0x7f, 0xb0, 7, 0x7f]);
}

#[test]
fn learning_finds_the_control_that_was_moved() {
    let mut learn = Learn::default();
    let fader = Action::Fader(1);
    assert_eq!(learn.finish(fader, Mode::Absolute), None);
    // A touch note, then a fader in two halves, cut in the middle.
    learn.feed(&[0x92, 60, 127, 0xb2, 3, 10, 35]);
    learn.feed(&[1, 3, 11, 35, 2, 0x92, 60, 0]);
    let found = learn.finish(fader, Mode::Absolute).unwrap();
    assert_eq!(
        (found.kind, found.channel, found.number),
        (Kind::Cc14, 3, 3)
    );
    let found = learn.finish(Action::Mute(1), Mode::Absolute).unwrap();
    assert_eq!(
        (found.kind, found.channel, found.number),
        (Kind::Note, 3, 60)
    );
    // Only a message that suits the control is offered.
    let latch = learn.finish(Action::Button(Button::Play), Mode::Latch);
    assert_eq!(latch.unwrap().kind, Kind::Cc);
    let mut learn = Learn::default();
    learn.feed(&[0x90, 1, 1]);
    assert_eq!(learn.finish(fader, Mode::Absolute), None);
    assert_eq!(learn.finish(Action::Mute(1), Mode::Latch), None);
    learn.feed(&[0xb0, 1, 1]);
    for (does, mode) in [
        (Action::Touch(1), Mode::Latch),
        (fader, Mode::Latch),
        (Action::Jog, Mode::Absolute),
        (Action::Button(Button::Play), Mode::Offset),
    ] {
        assert_eq!(learn.finish(does, mode), None, "{does:?}");
    }
    let mut learn = Learn::default();
    learn.feed(&[0xe4, 0, 1, 0xe4, 0, 2]);
    let pitch = learn.finish(fader, Mode::Absolute).unwrap();
    assert_eq!((pitch.kind, pitch.channel), (Kind::Pitch, 5));

    // A new lesson replaces both the old message and the old meaning.
    let mut p = Profile::learned("Mine", 8);
    p.teach(pitch);
    p.teach(found);
    p.teach(Control {
        does: Action::Mute(2),
        ..found
    });
    p.teach(Control {
        channel: 6,
        ..pitch
    });
    assert_eq!(p.controls.len(), 2);
    assert_eq!(Profile::parse(&p.to_toml().unwrap()).unwrap(), p);
    assert!(Surface::new(&p).is_ok());
}

#[test]
fn contradictions_in_a_profile_are_named() {
    for (controls, reason) in [
        (
            "{does={pan=1},kind=\"cc\",channel=1,feedback=true},{does={pan=1},kind=\"pitch\",channel=1,feedback=true}",
            "already sent",
        ),
        ("{does={fader=3},kind=\"cc\",channel=1}", "strip"),
        ("{does={fader=0},kind=\"cc\",channel=1}", "strip"),
        ("{does={fader=1},kind=\"cc\",channel=17}", "range"),
        ("{does={fader=1},kind=\"cc\",channel=1,number=128}", "range"),
        (
            "{does={fader=1},kind=\"cc14\",channel=1,number=32}",
            "14-bit",
        ),
        ("{does={turn=1},kind=\"cc\",channel=1}", "mode"),
        (
            "{does={mute=1},kind=\"note\",channel=1,mode=\"latch\"}",
            "mode",
        ),
        (
            "{does={fader=1},kind=\"cc\",channel=1,mode=\"latch\"}",
            "mode",
        ),
        (
            "{does={fader=1},kind=\"cc14\",channel=1},{does={pan=1},kind=\"cc\",channel=1,number=32}",
            "another",
        ),
    ] {
        let error = profile("", controls).unwrap_err();
        assert!(error.contains(reason), "{controls}: {error}");
    }
    let hui = "schema=1\nname=\"T\"\nprotocol=\"hui\"\nunits=1\n";
    for extra in ["strips=8", "mmc=true", "[osc]\nwrite=true"] {
        assert!(Profile::parse(&format!("{hui}{extra}")).is_err(), "{extra}");
    }
    assert!(Profile::parse(&hui.replace("hui", "osc")).is_err());
}

#[test]
fn the_003_follows_its_printed_map() {
    let all = built_in();
    let find = |name: &str| all.iter().find(|p| p.name.contains(name)).unwrap();
    let mut s = Surface::new(find("003 in MIDI")).unwrap();
    s.connect(0, ms(0));
    s.show(&state(&[0.; 8]), ms(0));
    // Channel 8: volume from the bottom, mute on 14 and solo on 15.
    s.receive(0, &[0xb7, 7, 0, 7, 127, 14, 127, 15, 0], ms(1));
    let on = Target::Track(107);
    let fader = |position| Event::Fader { on, position };
    let key = |key| Event::Strip { track: 107, key };
    let expected = [
        Event::Link { unit: 0, up: true },
        Event::Touch { on, held: true },
        fader(0.),
        fader(1.),
        key(StripKey::Mute),
        key(StripKey::Solo),
    ];
    assert_eq!(s.events(), expected);
    let s = Surface::new(find("Command 8 in stand-alone")).unwrap();
    assert_eq!(s.strips(), 16);
}

#[test]
fn every_mackie_and_hui_profile_drives_a_surface() {
    // These four models use the EuControl bridge.
    let eucontrol =
        |p: &&Profile| matches!(p.name.as_str(), "Artist series" | "S1" | "S3" | "Dock");
    assert_eq!(built_in().iter().filter(eucontrol).count(), 4);
    for p in built_in() {
        let (touch, fader): (&[u8], &[u8]) = match p.protocol {
            Protocol::MackieControl => (&[0x90, 0x68, 0x7f], &[0xe0, 0x7f, 0x7f]),
            Protocol::Hui => (
                &[0x90, 0, 0x7f, 0xb0, 0x0f, 0, 0x2f, 0x40],
                &[0xb0, 0, 0x7f, 0x20, 0x7f],
            ),
            _ => continue,
        };
        let mut s = Surface::new(&p).unwrap();
        s.connect(0, ms(0));
        s.show(&state(&[0.; 8]), ms(1000));
        s.receive(0, touch, ms(2000));
        s.receive(0, fader, ms(2001));
        let on = Target::Track(100);
        let position = 1.;
        let events = s.events();
        let moved = events.contains(&Event::Fader { on, position });
        assert!(moved, "{}: {events:?}", p.name);
    }
}
