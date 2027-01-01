//! A mixer that takes MIDI over TCP, played by this test on loopback.
use brotools_surface::*;
use std::{
    io::{ErrorKind, Read, Write},
    net::{TcpListener, TcpStream},
    thread::sleep,
    time::Duration,
};

/// Its first track is number 100.
fn state(fader: f32, mute: bool) -> State {
    let track = |id| Track {
        id,
        fader,
        mute,
        ..Track::default()
    };
    State {
        tracks: (100..140).map(track).collect(),
        ..State::default()
    }
}
struct Room {
    driver: Driver<Tcp>,
    now: Duration,
}
impl Room {
    fn poll(&mut self) -> Vec<Event> {
        sleep(Duration::from_millis(2));
        self.now += Duration::from_millis(100);
        self.driver.poll(self.now)
    }
    /// Until something comes of it.
    fn wait(&mut self, done: impl Fn(&Event) -> bool) -> Vec<Event> {
        let mut all = vec![];
        for _ in 0..500 {
            all.extend(self.poll());
            if all.iter().any(&done) {
                return all;
            }
        }
        panic!("{all:?} {:?}", self.driver.error(0));
    }
}
fn take(mixer: &mut TcpStream) -> Vec<u8> {
    sleep(Duration::from_millis(20));
    mixer.set_nonblocking(true).unwrap();
    let (mut all, mut part) = (vec![], [0; 4096]);
    loop {
        match mixer.read(&mut part) {
            Ok(n) if n > 0 => all.extend(&part[..n]),
            Err(e) if e.kind() == ErrorKind::WouldBlock => return all,
            end => panic!("{end:?}"),
        }
    }
}
#[test]
fn a_mixer_is_followed_and_moved_over_tcp_and_found_again() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let mut all = built_in().into_iter();
    let profile = all.find(|p| p.name.ends_with("Qu-5, 6, 7 over the network"));
    let pair = Pair {
        input: address.clone(),
        output: address,
    };
    let profile = profile.unwrap();
    let tcp = Tcp::new(51325, profile.asks.unwrap());
    let driver = Driver::new(tcp, &profile, vec![pair]).unwrap();
    let now = Duration::ZERO;
    let mut room = Room { driver, now };
    room.poll();
    let (mut mixer, _) = listener.accept().unwrap();
    // The MIDI strips go where the tracks are, all on MIDI channel 2.
    room.driver.show(&state(1., true), room.now);
    let shown = take(&mut mixer);
    for sent in [[0xb1, 0, 127], [0xb1, 31, 127], [0x91, 0, 127]] {
        assert!(shown.chunks(3).any(|m| m == sent), "{sent:x?}");
    }
    assert!(shown.chunks(3).all(|m| matches!(m[0], 0xb1 | 0x91)));
    // A hand pulls a fader down, in messages that arrive in parts, and then come the keys
    // of strip 32.
    room.now += Duration::from_secs(1);
    for part in [&[0xb1, 1, 110][..], &[0xb1, 1, 60], &[0xb1, 1]] {
        mixer.write_all(part).unwrap();
        room.poll();
    }
    mixer.write_all(&[0]).unwrap();
    let down = Event::Fader {
        on: Target::Track(101),
        position: 0.,
    };
    room.wait(|e| *e == down);
    for (note, key) in [
        (31, StripKey::Mute),
        (63, StripKey::Select),
        (95, StripKey::Solo),
    ] {
        mixer.write_all(&[0x91, note, 127, 0x81, note, 0]).unwrap();
        let all = room.wait(|e| matches!(e, Event::Strip { .. }));
        assert_eq!(all, [Event::Strip { track: 131, key }]);
    }
    // Play as MIDI Machine Control, and a Soft Key for the next bank.
    mixer.write_all(&[0xf0, 0x7f, 0x7f, 6, 2, 0xf7]).unwrap();
    let play = Event::Button {
        button: Button::Play,
        down: true,
    };
    room.wait(|e| *e == play);
    mixer.write_all(&[0x91, 97, 127, 0x81, 97, 0]).unwrap();
    room.wait(|e| matches!(e, Event::Bank { first: 1.. }));
    // Switched off and on again, it gets everything once more.
    drop(mixer);
    room.wait(|e| matches!(e, Event::Link { up: false, .. }));
    assert!(room.driver.error(0).is_some());
    while room.driver.error(0).is_some() {
        room.poll();
    }
    let (mut mixer, _) = listener.accept().unwrap();
    room.driver.show(&state(0.5, false), room.now);
    assert!(take(&mut mixer).chunks(3).any(|m| m == [0xb1, 0, 64]));
}
