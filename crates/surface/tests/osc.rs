//! OSC tablets and mixers, over simulated packets and over loopback.
use brotools_surface::*;
use std::{net::UdpSocket, thread, time::Duration};

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}
fn built(name: &str) -> Profile {
    let mut all = built_in().into_iter();
    all.find(|p| p.name.contains(name)).unwrap()
}
fn state(n: u64) -> State {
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
/// An OSC string by hand.
fn text(s: &str) -> Vec<u8> {
    let mut out = s.as_bytes().to_vec();
    out.push(0);
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
    out
}
fn packet(address: &str, types: &str, args: &[u8]) -> Vec<u8> {
    [text(address), text(types), args.to_vec()].concat()
}
fn float(address: &str, value: f32) -> Vec<u8> {
    packet(address, ",f", &value.to_be_bytes())
}
fn int(address: &str, value: i32) -> Vec<u8> {
    packet(address, ",i", &value.to_be_bytes())
}
fn framed(packet: &[u8]) -> Vec<u8> {
    [&(packet.len() as u32).to_be_bytes(), packet].concat()
}
fn has(out: &[u8], packet: &[u8]) -> bool {
    let framed = framed(packet);
    out.windows(framed.len()).any(|w| w == framed)
}

#[test]
fn a_tablet_works_both_ways_without_hearing_itself() {
    let mut now = state(8);
    let mut s = Surface::new(&built("tablet")).unwrap();
    s.connect(0, ms(0));
    s.show(&now, ms(0));
    assert!(s.output(0).is_empty(), "nobody has spoken yet");
    s.receive(0, &framed(&packet("/refresh", ",", &[])), ms(1));
    s.show(&now, ms(1));
    let out = s.output(0);
    assert!(has(&out, &packet("/strip/3/name", ",s", &text("T2"))));
    assert!(has(&out, &float("/strip/1/fader", 0.)));
    s.events();
    // A finger on the fader, in pieces, and the session following it.
    let bytes = framed(&float("/strip/1/fader", 0.25));
    s.receive(0, &bytes[..9], ms(10));
    s.receive(0, &bytes[9..], ms(10));
    let on = Target::Track(100);
    let position = 0.25;
    let touch = |held| Event::Touch { on, held };
    assert_eq!(s.events(), [touch(true), Event::Fader { on, position }]);
    now.tracks[0].fader = 0.25;
    s.show(&now, ms(20));
    assert!(s.output(0).is_empty(), "not under the finger");
    s.show(&now, ms(600));
    assert_eq!(s.events(), [touch(false)]);
    assert_eq!(s.output(0), framed(&float("/strip/1/fader", 0.25)));
    // A device that repeats what it is told does not start another round.
    s.receive(0, &bytes, ms(620));
    s.show(&now, ms(1200));
    assert_eq!((s.events(), s.output(0)), (vec![], vec![]));
    s.receive(0, &framed(&float("/button/play", 1.)), ms(1300));
    s.receive(0, &framed(&float("/button/play", 0.)), ms(1301));
    s.receive(0, &framed(&packet("/strip/2/mute", ",T", &[])), ms(1302));
    let button = |down| Event::Button {
        button: Button::Play,
        down,
    };
    let (track, key) = (101, StripKey::Mute);
    let expected = [button(true), button(false), Event::Strip { track, key }];
    assert_eq!(s.events(), expected);
    now.counter = Counter::Bars {
        bar: 4,
        beat: 1,
        tick: 20,
    };
    s.show(&now, ms(1400));
    let counter = packet("/counter", ",s", &text("4|1|020"));
    assert_eq!(s.output(0), framed(&counter));
}

#[test]
fn a_tablet_that_repeats_everything_presses_nothing() {
    let mut now = state(8);
    let mut s = Surface::new(&built("tablet")).unwrap();
    s.connect(0, ms(0));
    s.receive(0, &framed(&packet("/refresh", ",", &[])), ms(1));
    now.tracks[0].mute = true;
    now.tracks[1].pot = Pot::Pan(0.5);
    now.tracks[2].fader = 0.7;
    now.master = 0.4;
    now.lights.insert(Button::Record);
    s.show(&now, ms(1));
    s.events();
    let out = s.output(0);
    assert!(has(&out, &float("/strip/1/mute/light", 1.)));
    assert!(has(&out, &float("/button/record/light", 1.)));
    now.tracks[1].pot = Pot::Pan(-0.5);
    now.tracks[2].fader = 0.2;
    s.show(&now, ms(30));
    // The first echo arrives after the values have moved on.
    s.receive(0, &out, ms(40));
    let second = s.output(0);
    s.receive(0, &second, ms(50));
    assert_eq!(s.events(), []);
}

#[test]
fn a_lost_release_ends_by_itself() {
    let now = state(8);
    let mut s = Surface::new(&built("tablet")).unwrap();
    s.connect(0, ms(0));
    s.show(&now, ms(0));
    s.receive(0, &framed(&float("/strip/1/touch", 1.)), ms(1));
    s.receive(0, &framed(&float("/button/record", 1.)), ms(1));
    s.events();
    s.receive(0, &framed(&float("/strip/1/fader", 0.5)), ms(5000));
    s.events();
    // Other packets keep arriving.
    s.receive(0, &framed(&float("/jog", 0.)), ms(10_000));
    s.show(&now, ms(10_001));
    let button = Button::Record;
    let down = false;
    assert_eq!(s.events(), [Event::Button { button, down }]);
    s.show(&now, ms(15_000));
    let on = Target::Track(100);
    assert_eq!(s.events(), [Event::Touch { on, held: false }]);
}

#[test]
fn damaged_and_strange_packets_do_nothing() {
    let mut s = Surface::new(&built("tablet")).unwrap();
    s.connect(0, ms(0));
    s.show(&state(8), ms(0));
    s.receive(0, &framed(&packet("/refresh", ",", &[])), ms(1));
    s.events();
    for bad in [
        &b"/strip/1/fader"[..],
        &float("/strip/1/fader", 0.5)[..21],
        &float("/strip/9/fader", 0.5),
        &float("/strip/1/fader", f32::NAN),
        &packet("/strip/1/fader", ",s", &text("up")),
        &packet("/strip/1/fader", ",", &[]),
        &packet("/button/record", ",h", &[0; 8]),
        &packet("/button/record", ",N", &[]),
        &packet("/button/record", ",b", &[0; 4]),
        &packet("/button/record", ",ff", &[0x3f; 8]),
        &packet("/button/record", ",", &[0; 4]),
        &text("/button/record"),
        b"/jog\0\0\0\x01,i\0\0\0\0\0\x01",
        &[],
    ] {
        s.receive(0, &framed(bad), ms(2));
        assert_eq!(s.events(), [], "{bad:x?}");
    }
    // A length nobody can mean does not wait for its bytes.
    s.receive(0, &[0xff; 9], ms(3));
    s.receive(0, &framed(&float("/jog", -2.)), ms(4));
    let wheel = Wheel::Jog;
    assert_eq!(s.events(), [Event::Jog { wheel, ticks: -2 }]);
}

#[test]
fn a_mixer_is_only_listened_to_until_the_user_agrees() {
    let now = state(32);
    let mut p = built("X32 or");
    let mut s = Surface::new(&p).unwrap();
    s.connect(0, ms(0));
    let remote = framed(&packet("/xremote", ",", &[]));
    let info = framed(&packet("/info", ",", &[]));
    assert_eq!(s.output(0), [&remote[..], &info].concat());
    s.show(&now, ms(0));
    s.receive(0, &framed(&packet("/info", ",s", &text("V2.05"))), ms(5));
    // It asks for the states and sends no value.
    let out = s.output(0);
    assert!(has(&out, &packet("/ch/01/mix/on", ",", &[])));
    assert!(has(&out, &packet("/-stat/solosw/32", ",", &[])));
    s.events();
    s.show(&now, ms(6));
    assert!(s.output(0).is_empty());
    // The first word is where it stands. On means that it can be heard.
    let mut say = |value| {
        s.receive(0, &framed(&int("/ch/02/mix/on", value)), ms(7));
        s.events()
    };
    let (track, key) = (101, StripKey::Mute);
    let set = |on| vec![Event::Set { track, key, on }];
    assert_eq!(
        [say(1), say(1), say(0), say(1)],
        [vec![], vec![], set(true), set(false)]
    );
    // Its faders do not jump the session's.
    s.receive(0, &framed(&float("/ch/01/mix/fader", 0.75)), ms(8));
    assert_eq!(s.events(), []);
    s.show(&now, ms(8000));
    assert_eq!(s.output(0), [&remote[..], &info].concat());
    s.show(&now, ms(30_007));
    assert_eq!(s.events(), [], "it has just been heard");
    s.show(&now, ms(30_008));
    assert_eq!(s.events(), [Event::Link { unit: 0, up: false }]);

    // Channels without a track belong to the console.
    let now = state(8);
    p.osc.as_mut().unwrap().write = true;
    let mut s = Surface::new(&p).unwrap();
    s.connect(0, ms(0));
    s.receive(0, &framed(&packet("/info", ",", &[])), ms(1));
    s.show(&now, ms(1));
    let out = s.output(0);
    assert!(has(&out, &int("/ch/08/mix/on", 1)));
    let text = String::from_utf8_lossy(&out);
    assert!(text.contains("/ch/08/mix/fader") && !text.contains("/ch/09/mix/fader"));
    s.show(&state(7), ms(2));
    assert!(
        s.output(0).is_empty(),
        "a deleted track leaves its channel alone"
    );
    s.show(&now, ms(3));
    assert!(has(&s.output(0), &float("/ch/08/mix/fader", 0.)));
}

#[test]
fn a_knob_can_return_to_where_it_was_sent() {
    let mut now = state(8);
    now.tracks[0].pot = Pot::Pan(0.);
    let mut s = Surface::new(&built("tablet")).unwrap();
    s.connect(0, ms(0));
    s.receive(0, &framed(&packet("/refresh", ",", &[])), ms(0));
    s.show(&now, ms(0));
    s.events();
    for (at, value, pan) in [(2000, 1., 1.), (2100, 0.5, 0.)] {
        s.receive(0, &framed(&float("/strip/1/pan", value)), ms(at));
        assert_eq!(
            s.events(),
            [Event::PanTo {
                track: 100,
                at: pan
            }]
        );
        now.tracks[0].pot = Pot::Pan(pan);
        s.show(&now, ms(at));
    }
}

#[test]
fn a_master_without_touch_counts_as_held_while_it_moves() {
    let mut p = built("tablet");
    p.touch = true;
    let mut s = Surface::new(&p).unwrap();
    s.connect(0, ms(0));
    s.show(&state(8), ms(0));
    s.receive(0, &framed(&float("/master/fader", 0.5)), ms(1));
    let on = Target::Master;
    let position = 0.5;
    let held = Event::Touch { on, held: true };
    let link = Event::Link { unit: 0, up: true };
    assert_eq!(s.events(), [link, held, Event::Fader { on, position }]);
}

#[test]
fn addresses_have_to_make_sense() {
    let start = "schema=1\nname=\"T\"\nprotocol=\"osc\"\nunits=1\nstrips=2\n[osc]\n";
    for (map, reason) in [
        ("fader=\"/f\"", "twice"),
        ("fader=\"f{n}\"", "start with /"),
        ("name=\"n{n}\"", "start with /"),
        ("fader=\"/{n}\"\npan=\"/{n}\"", "twice"),
        (
            "lights=\"/l\"\nmute=\"/{n}\"\nsolo=\"/{n}/l\"",
            "a light and",
        ),
        ("lights=\"/{n}\"", "no strip"),
        ("master=\"/{n}\"", "no strip"),
        ("lights=\"\\u0000/light\"", "cannot have"),
        ("fader=\"/{n} x\"", "cannot have"),
    ] {
        let error = Profile::parse(&format!("{start}{map}")).unwrap_err();
        assert!(error.contains(reason), "{map}: {error}");
    }
}

fn pair(input: &str, output: &str) -> Pair {
    Pair {
        input: input.into(),
        output: output.into(),
    }
}

#[test]
fn the_network_stays_closed_until_it_is_switched_on() {
    let refused = |mut ports: Udp, input, output| ports.open(&pair(input, output)).err().unwrap();
    for (input, output) in [
        ("0.0.0.0:0", ""),
        ("192.0.2.1:0", ""),
        ("127.0.0.1:0", "192.0.2.1:9000"),
    ] {
        let error = refused(Udp::loopback(), input, output);
        assert!(error.contains("switched off"), "{error}");
    }
    assert!(refused(Udp::network(), "127.0.0.1:0", "").contains("name the address"));
    for device in ["0.0.0.0:9", "224.0.0.1:9", "127.0.0.1:0", "desk"] {
        refused(Udp::network(), "127.0.0.1:0", device);
    }
}

#[test]
fn a_program_on_this_computer_is_reached_over_udp() {
    let tablet = UdpSocket::bind("127.0.0.1:0").unwrap();
    tablet
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    // Take a free port, then give it back for the surface.
    let free = UdpSocket::bind("127.0.0.1:0").unwrap();
    let host = free.local_addr().unwrap();
    drop(free);
    let pairs = vec![pair(&host.to_string(), "")];
    let mut driver = Driver::new(Udp::loopback(), &built("tablet"), pairs).unwrap();
    driver.poll(ms(0));
    assert_eq!(driver.error(0), None);
    tablet.send_to(&packet("/refresh", ",", &[]), host).unwrap();
    let mut events = vec![];
    for n in 1..500 {
        events = driver.poll(ms(n));
        if !events.is_empty() {
            break;
        }
        thread::sleep(ms(10));
    }
    assert_eq!(events, [Event::Link { unit: 0, up: true }]);
    driver.show(&state(8), ms(500));
    let mut bytes = [0; 512];
    let size = tablet.recv(&mut bytes).unwrap();
    assert_eq!(bytes[..size], float("/strip/1/fader", 0.));
}

#[test]
fn bars_below_zero_are_sent_in_full() {
    let mut now = state(8);
    let mut s = Surface::new(&built("tablet")).unwrap();
    s.connect(0, ms(0));
    s.receive(0, &framed(&packet("/refresh", ",", &[])), ms(1));
    now.counter = Counter::Bars {
        bar: -999_999,
        beat: 1,
        tick: 20,
    };
    s.show(&now, ms(1));
    let counter = packet("/counter", ",s", &text("-999999|1|020"));
    assert!(has(&s.output(0), &counter));
}
