//! Keyboards made of memory, and on Linux one made by the system.
use brotools_surface::keys::{Found, Gate, Keyboards, Line, MOST, Message, Source, Status, Watch};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Default)]
struct Rack {
    /// Those plugged in, and the open ones.
    here: Vec<String>,
    open: BTreeMap<String, Gate>,
    stuck: bool,
    broken: bool,
    /// The list of ports does not come.
    hangs: bool,
    /// Threads that ask for it now.
    watching: usize,
}
#[derive(Clone, Default)]
struct Fake(Arc<Mutex<Rack>>);
struct Cable(Fake, String);

impl Source for Fake {
    fn names(&self) -> Result<Vec<Found>, String> {
        let found = |name: &String| Found {
            name: name.clone(),
            port: (name.clone(), "1".into()),
            since: 1,
            asked: 1,
        };
        Ok(self.0.lock().unwrap().here.iter().map(found).collect())
    }
    fn expect(&self, _: &[String], _: &[Found]) {}
    fn open(&self, name: &str, gate: Gate) -> Result<Box<dyn Line>, String> {
        let mut rack = self.0.lock().unwrap();
        if rack.broken {
            drop(rack);
            panic!("no more queues");
        }
        if !rack.here.iter().any(|n| n == name) {
            return Err(format!("{name} is not connected"));
        }
        rack.open.insert(name.into(), gate);
        Ok(Box::new(Cable(self.clone(), name.into())))
    }
}
impl Line for Cable {
    fn watch(&self) -> Watch {
        let (fake, name) = (self.0.clone(), self.1.clone());
        Box::new(move || {
            fake.0.lock().unwrap().watching += 1;
            while fake.0.lock().unwrap().hangs {
                std::thread::sleep(Duration::from_millis(5));
            }
            fake.0.lock().unwrap().watching -= 1;
            let here = fake.0.lock().unwrap().here.contains(&name);
            here.then_some(()).ok_or("disconnected".into())
        })
    }
}
impl Drop for Cable {
    fn drop(&mut self) {
        while self.0.0.lock().unwrap().stuck {
            std::thread::sleep(Duration::from_millis(5));
        }
        self.0.0.lock().unwrap().open.remove(&self.1);
    }
}
impl Fake {
    fn with(names: &[&str]) -> Self {
        let fake = Self::default();
        fake.0.lock().unwrap().here = names.iter().map(|n| n.to_string()).collect();
        fake
    }
    fn play(&self, name: &str, bytes: &[u8]) {
        let rack = self.0.lock().unwrap();
        rack.open[name].arrive(0, Instant::now(), bytes);
    }
    fn unplug(&self, name: &str) {
        self.0.lock().unwrap().here.retain(|n| n != name);
    }
}
fn until(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < end, "{what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}
fn started(fake: &Fake, names: &[&str]) -> Keyboards {
    let mut keys = Keyboards::new(fake.clone(), || {});
    let names: Vec<_> = names.iter().map(|n| n.to_string()).collect();
    keys.choose(&names, &[]).unwrap();
    for name in &names {
        until("open", || keys.status(name) == Some(Status::Open));
    }
    keys
}
fn heard(keys: &Keyboards, count: usize) -> Vec<Message> {
    let mut all = vec![];
    until("heard", || {
        all.extend(keys.hear());
        all.len() >= count
    });
    all
}
fn from<'a>(all: &'a [Message], name: &str) -> Vec<&'a [u8]> {
    let own = all.iter().filter(|m| &*m.port == name);
    own.map(|m| m.bytes()).collect()
}

#[test]
fn several_keyboards_play_at_once() {
    let fake = Fake::with(&["Upper", "Lower", "Drums"]);
    let keys = started(&fake, &["Upper", "Lower"]);
    assert_eq!(keys.status("Drums"), None);
    for key in 0..100 {
        fake.play("Upper", &[0x90, key, 100]);
        fake.play("Lower", &[0x91, key, 90]);
    }
    fake.play("Upper", &[0xf8]);
    fake.play("Upper", &[0xc3, 7]);
    let all = heard(&keys, 201);
    let upper = from(&all, "Upper");
    assert_eq!((all.len(), upper.len()), (201, 101));
    assert!((0..100).all(|k| *upper[k] == [0x90, k as u8, 100]));
    assert_eq!(upper[100], [0xc3, 7]);
}
#[test]
fn an_unplugged_keyboard_ends_its_notes_and_comes_back() {
    let fake = Fake::with(&["Upper", "Lower"]);
    let keys = started(&fake, &["Upper", "Lower"]);
    for bytes in [
        [0x90, 60, 100],
        [0x90, 64, 100],
        [0x90, 64, 0],
        [0x95, 127, 1],
        [0xb0, 64, 127],
        [0xb0, 7, 100],
    ] {
        fake.play("Upper", &bytes);
    }
    fake.play("Lower", &[0x90, 60, 100]);
    heard(&keys, 7);
    // Closing a port that is gone can hang. The notes must not wait for it.
    fake.0.lock().unwrap().stuck = true;
    fake.unplug("Upper");
    let ends = heard(&keys, 3);
    let own: [&[u8]; 3] = [&[0x80, 60, 64], &[0xb0, 64, 0], &[0x85, 127, 64]];
    assert_eq!(from(&ends, "Upper"), own);
    fake.play("Lower", &[0x90, 62, 100]);
    assert_eq!(from(&heard(&keys, 1), "Lower"), [[0x90, 62, 100]]);
    fake.0.lock().unwrap().stuck = false;
    let lost = |s| matches!(s, Some(Status::Lost(why)) if why.contains("connected"));
    until("lost", || lost(keys.status("Upper")));
    fake.0.lock().unwrap().here.push("Upper".into());
    until("back", || keys.status("Upper") == Some(Status::Open));
    fake.play("Upper", &[0x90, 60, 100]);
    assert_eq!(heard(&keys, 1).len(), 1);
}
#[test]
fn switching_a_keyboard_off_ends_its_notes() {
    let fake = Fake::with(&["Upper", "Lower"]);
    let mut keys = started(&fake, &["Upper", "Lower"]);
    fake.play("Upper", &[0x90, 60, 100]);
    fake.play("Lower", &[0x90, 61, 100]);
    heard(&keys, 2);
    keys.choose(&["Lower".into()], &[]).unwrap();
    assert_eq!(keys.status("Upper"), None);
    let ends = heard(&keys, 1);
    assert_eq!(from(&ends, "Upper"), [[0x80, 60, 64]]);
    assert!(from(&ends, "Lower").is_empty());
    until("closed", || {
        !fake.0.lock().unwrap().open.contains_key("Upper")
    });
    drop(keys);
    until("all closed", || fake.0.lock().unwrap().open.is_empty());
}
#[test]
fn a_flood_leaves_no_note_behind() {
    let fake = Fake::with(&["Upper"]);
    let keys = started(&fake, &["Upper"]);
    let mut held = [false; 128];
    for _ in 0..8 {
        // Nobody listens, so far more arrives than there is room for.
        for n in 0..30_000u32 {
            let key = (n / 2 % 128) as u8;
            let on = if n % 2 == 0 { 0x90 } else { 0x80 };
            fake.play("Upper", &[on, key, 100]);
        }
        let mut quiet = Instant::now();
        until("all notes ended", || {
            for m in keys.hear() {
                held[usize::from(m.bytes()[1])] = m.bytes()[0] == 0x90;
                quiet = Instant::now();
            }
            quiet.elapsed() > Duration::from_millis(150) && held.iter().all(|h| !h)
        });
    }
    fake.play("Upper", &[0x90, 60, 100]);
    assert_eq!(heard(&keys, 1)[0].bytes(), [0x90, 60, 100]);
}
#[test]
fn notes_end_although_the_system_hangs() {
    let fake = Fake::with(&["Upper"]);
    let mut keys = started(&fake, &["Upper"]);
    fake.play("Upper", &[0x90, 60, 100]);
    heard(&keys, 1);
    fake.0.lock().unwrap().hangs = true;
    fake.unplug("Upper");
    assert_eq!(heard(&keys, 1)[0].bytes(), [0x80, 60, 64]);
    let hangs = |s| matches!(s, Some(Status::Lost(why)) if why.contains("not answer"));
    until("hangs", || hangs(keys.status("Upper")));
    fake.0.lock().unwrap().hangs = false;
    fake.0.lock().unwrap().here.push("Upper".into());
    until("back", || keys.status("Upper") == Some(Status::Open));
    // Switching it off does not wait either.
    fake.play("Upper", &[0x90, 61, 100]);
    heard(&keys, 1);
    fake.0.lock().unwrap().hangs = true;
    std::thread::sleep(Duration::from_millis(400));
    keys.choose(&[], &[]).unwrap();
    assert_eq!(heard(&keys, 1)[0].bytes(), [0x80, 61, 64]);
    until("closed", || fake.0.lock().unwrap().open.is_empty());
    // Nor do threads pile up when somebody tries again and again.
    for _ in 0..5 {
        keys.choose(&["Upper".into()], &[]).unwrap();
        std::thread::sleep(Duration::from_millis(400));
        assert!(fake.0.lock().unwrap().open.is_empty());
        keys.choose(&[], &[]).unwrap();
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(fake.0.lock().unwrap().watching, 1);
    keys.choose(&["Upper".into()], &[]).unwrap();
    fake.0.lock().unwrap().hangs = false;
    until("on again", || keys.status("Upper") == Some(Status::Open));
}
#[test]
fn a_full_queue_and_a_stuck_port_leave_no_note() {
    let fake = Fake::with(&["Upper"]);
    let keys = started(&fake, &["Upper"]);
    // More than the application is ever given at once.
    for _ in 0..10 {
        for n in 0..1000u32 {
            fake.play("Upper", &[0x90, (n % 128) as u8, 100]);
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    fake.0.lock().unwrap().stuck = true;
    fake.unplug("Upper");
    std::thread::sleep(Duration::from_millis(600));
    let (mut held, mut most) = (0, 0);
    let mut quiet = Instant::now();
    until("all ended while it is stuck", || {
        for m in keys.hear() {
            held += if m.bytes()[0] == 0x90 { 1 } else { -1 };
            most = most.max(held);
            quiet = Instant::now();
        }
        quiet.elapsed() > Duration::from_millis(200) && held == 0
    });
    assert!(most > 5000, "the queue was full");
    fake.0.lock().unwrap().stuck = false;
}
#[test]
fn a_failing_system_is_reported() {
    let fake = Fake::with(&["Upper"]);
    fake.0.lock().unwrap().broken = true;
    let mut keys = Keyboards::new(fake.clone(), || {});
    keys.choose(&["Upper".into()], &[]).unwrap();
    let failed = |s| matches!(s, Some(Status::Lost(why)) if why.contains("failed"));
    until("failed", || failed(keys.status("Upper")));
    let many: Vec<_> = (0..=MOST).map(|n| n.to_string()).collect();
    assert!(keys.choose(&many, &[]).unwrap_err().contains("At most"));
    assert!(keys.status("Upper").is_some());
}

/// A port made by the system itself. It is not connected to any instrument.
#[cfg(target_os = "linux")]
#[test]
fn a_virtual_port_is_heard_and_missed() {
    use midir::os::unix::VirtualOutput;
    let make = || {
        midir::MidiOutput::new("Keys under test")
            .ok()?
            .create_virtual("out")
            .ok()
    };
    let Some(mut port) = make() else {
        println!("no MIDI system here");
        return;
    };
    let mut keys = Keyboards::new(brotools_surface::MidiKeys, || {});
    let names = keys.names().recv().unwrap().unwrap();
    let own = |n: &&Found| n.name.contains("Keys under test");
    let name = &names.iter().find(own).unwrap().name;
    keys.choose(std::slice::from_ref(name), &names).unwrap();
    until("open", || keys.status(name) == Some(Status::Open));
    let sent = Instant::now();
    port.send(&[0x90, 60, 100]).unwrap();
    let all = heard(&keys, 1);
    assert_eq!(all[0].bytes(), [0x90, 60, 100]);
    assert!(all[0].at >= sent && all[0].at <= Instant::now());
    drop(port);
    assert_eq!(heard(&keys, 1)[0].bytes(), [0x80, 60, 64]);
    until("lost", || {
        matches!(keys.status(name), Some(Status::Lost(_)))
    });
}
/// Whoever listens on the keyboard's own thread hears it also while the window
/// takes nothing, and hears its end.
#[test]
fn a_tap_hears_all_while_nobody_else_listens() {
    type Heard = Vec<(String, Option<[u8; 3]>)>;
    let fake = Fake::with(&["Upper"]);
    let all = Arc::<Mutex<Heard>>::default();
    let into = all.clone();
    let tap = Arc::new(move |port: &Arc<str>, bytes| {
        into.lock().unwrap().push((port.to_string(), bytes));
    });
    let mut keys = Keyboards::tapped(fake.clone(), || {}, tap);
    keys.choose(&["Upper".into()], &[]).unwrap();
    until("open", || keys.status("Upper") == Some(Status::Open));
    let count = || all.lock().unwrap().len();
    let before = count();
    for n in 0..10_000 {
        fake.play("Upper", &[0x90, 60, 100]);
        // Its own way there is short, so it gets time.
        if n % 100 == 99 {
            until("heard", || count() == before + n + 1);
        }
    }
    let note = ("Upper".into(), Some([0x90, 60, 100]));
    assert!(all.lock().unwrap()[before..].iter().all(|m| *m == note));
    fake.unplug("Upper");
    let last = || all.lock().unwrap().last().cloned();
    until("ended", || last() == Some(("Upper".into(), None)));
}
