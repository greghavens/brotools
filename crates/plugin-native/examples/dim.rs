//! A VST3 plug-in for the tests: it is 32 frames late, and its one control says how loud.
//! It is made of the same tables as the host, see `com`.
#[path = "../src/com.rs"]
#[allow(dead_code, unused_unsafe)]
mod com;
#[cfg(all(unix, not(target_os = "macos")))]
#[path = "../tests/face/mod.rs"]
mod face;
#[path = "../tests/tells/mod.rs"]
mod tells;
use com::*;
use std::{
    ffi::c_void,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
};

const EFFECT: Iid = iid([0x42726F54, 0x6F6F6C73, 0x54657374, 0x44696D31]);
const KNOBS: Iid = iid([0x42726F54, 0x6F6F6C73, 0x54657374, 0x44696D32]);
const LATE: usize = 32;

/// Counted for whoever gets it.
trait Given {
    fn given(self) -> This;
}
impl<G: Give> Given for Ours<G> {
    fn given(self) -> This {
        let this = self.this();
        std::mem::forget(self);
        this
    }
}
/// Somebody has opened the key input.
static SIDE: AtomicBool = AtomicBool::new(false);
struct Maker;
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn about(_: This, _: *mut FactoryInfo) -> i32 {
    NO
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn count(_: This) -> i32 {
    2
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn class(_: This, n: i32, to: *mut Class) -> i32 {
    let (id, category) = match n {
        0 => (EFFECT, "Audio Module Class"),
        _ => (KNOBS, "Component Controller Class"),
    };
    let mut own = Class {
        id,
        many: i32::MAX,
        category: [0; 32],
        name: [0; 64],
    };
    own.category[..category.len()].copy_from_slice(category.as_bytes());
    own.name[..8].copy_from_slice(b"Test Dim");
    unsafe { to.write(own) };
    OK
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn make(_: This, id: *const Iid, _: *const Iid, to: *mut This) -> i32 {
    let own = match unsafe { *id } {
        EFFECT => {
            let level = Arc::new(AtomicU64::new(0.5f64.to_bits()));
            let sound = Sound {
                level: level.clone(),
                line: Mutex::new(vec![[0.; 2]; LATE]),
                keys: Mutex::new(tells::Keys::new()),
            };
            let sound = Ours::new(sound);
            Ours::new(Effect { level, sound }).given()
        }
        KNOBS => Ours::new(Knobs(
            Arc::new(AtomicU64::new(0.5f64.to_bits())),
            Mutex::default(),
        ))
        .given(),
        _ => return NO,
    };
    unsafe { to.write(own) };
    OK
}
impl Give for Maker {
    type Table = Factory;
    const TABLE: &'static Factory = &Factory {
        unknown: unknown::<Self>(),
        about,
        count,
        class,
        make,
    };
}

struct Effect {
    level: Arc<AtomicU64>,
    sound: Ours<Sound>,
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn good(_: This) -> i32 {
    OK
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn begin(_: This, _: This) -> i32 {
    OK
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn controller(_: This, to: *mut Iid) -> i32 {
    unsafe { to.write(KNOBS) };
    OK
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn mode(_: This, _: i32) -> i32 {
    OK
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn how_many(_: This, media: i32, way: i32) -> i32 {
    if tells::plays() {
        // Notes in, sound out.
        return i32::from(media != way);
    }
    i32::from(media == 0) + i32::from(media == 0 && way == 0 && tells::keyed())
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn bus(_: This, media: i32, way: i32, n: i32, to: *mut Bus) -> i32 {
    let own = Bus {
        media,
        way,
        channels: 2,
        name: [0; 128],
        kind: n,
        flags: 1 - n as u32,
    };
    unsafe { to.write(own) };
    OK
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn routing(_: This, _: This, _: This) -> i32 {
    NO
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn open_bus(_: This, _: i32, way: i32, n: i32, on: u8) -> i32 {
    if (way, n) == (0, 1) {
        SIDE.store(on != 0, Relaxed);
    }
    OK
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn switch(_: This, _: u8) -> i32 {
    OK
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe fn read_level(from: This) -> Option<u64> {
    let mut all = [0u8; 8];
    let mut done = 0;
    unsafe {
        let table = *from.cast::<*const StreamTable>();
        ((*table).read)(from, all.as_mut_ptr().cast(), 8, &mut done);
    }
    (done == 8).then(|| u64::from_le_bytes(all))
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn load(this: This, from: This) -> i32 {
    let Some(level) = (unsafe { read_level(from) }) else {
        return NO;
    };
    unsafe { own::<Effect>(this) }.level.store(level, Relaxed);
    OK
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn save(this: This, to: This) -> i32 {
    let level = unsafe { own::<Effect>(this) }.level.load(Relaxed);
    let mut all = level.to_le_bytes();
    unsafe {
        let table = *to.cast::<*const StreamTable>();
        ((*table).write)(to, all.as_mut_ptr().cast(), 8, std::ptr::null_mut())
    }
}
impl Give for Effect {
    type Table = Component;
    const TABLE: &'static Component = &Component {
        unknown: unknown::<Self>(),
        begin,
        end: good,
        controller,
        io_mode: mode,
        buses: how_many,
        bus,
        routing,
        open_bus,
        activate: switch,
        load,
        save,
    };
    fn other(&self, id: &Iid) -> Option<This> {
        (*id == Processor::IID).then(|| self.sound.clone().given())
    }
}

struct Sound {
    level: Arc<AtomicU64>,
    line: Mutex<Vec<[f32; 2]>>,
    keys: Mutex<tells::Keys>,
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn arrange(_: This, _: *mut u64, i: i32, _: *mut u64, o: i32) -> i32 {
    let inputs = match tells::plays() {
        true => 0,
        false => 1 + i32::from(tells::keyed()),
    };
    if (i, o) == (inputs, 1) { OK } else { NO }
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn arrangement(_: This, _: i32, _: i32, to: *mut u64) -> i32 {
    unsafe { to.write(3) };
    OK
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn can(_: This, sample: i32) -> i32 {
    sample
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn latency(_: This) -> u32 {
    LATE as u32
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn setup(_: This, how: *mut Setup) -> i32 {
    i32::from(unsafe { (*how).rate } != 48_000.)
}
/// The controls behind this one are the controllers of each channel.
const WHEELS: u32 = 1000;
const MANY: u32 = 130;
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn control(
    _: This,
    _: i32,
    channel: i16,
    controller: i16,
    to: *mut u32,
) -> i32 {
    // As most, it has no place for the modes of a channel.
    if (120..128).contains(&controller) {
        return NO;
    }
    unsafe { to.write(WHEELS + channel as u32 * MANY + controller as u32) };
    OK
}
struct Map;
impl Give for Map {
    type Table = Mapping;
    const TABLE: &'static Mapping = &Mapping {
        unknown: unknown::<Self>(),
        control,
    };
}
/// As an instrument.
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe fn play(own: &Sound, data: &Data) -> i32 {
    let mut all = vec![];
    unsafe {
        let changes = data.changes[0];
        let table = *changes.cast::<*const ChangesTable>();
        for n in 0..((*table).count)(changes) {
            let queue = ((*table).queue)(changes, n);
            let table = *queue.cast::<*const QueueTable>();
            let Some(id) = ((*table).id)(queue).checked_sub(WHEELS) else {
                continue;
            };
            for n in 0..((*table).count)(queue) {
                let (mut at, mut value) = (0, 0.);
                ((*table).point)(queue, n, &mut at, &mut value);
                let (channel, whole) = ((id / MANY) as u8, (value * 127.).round() as u8);
                let bytes = match id % MANY {
                    128 => [0xd0 | channel, whole, 0],
                    129 => [0xe0 | channel, 0, (value * 128.).min(127.) as u8],
                    n => [0xb0 | channel, n as u8, whole],
                };
                all.push((at, bytes));
            }
        }
        let events = data.events[0];
        let table = *events.cast::<*const EventsTable>();
        for n in 0..((*table).count)(events) {
            let mut event = Event::default();
            assert_eq!(((*table).event)(events, n, &mut event), OK);
            let note = event.body[0].to_ne_bytes();
            let at = if event.kind == Event::ON { 2 } else { 1 };
            let velocity = (f32::from_bits(event.body[at]) * 127.).round() as u8;
            let kind = if event.kind == Event::ON { 0x90 } else { 0x80 };
            all.push((event.at, [kind | note[0], note[2], velocity]));
        }
        all.sort_by_key(|e| e.0);
        let mut all = all.into_iter().peekable();
        let (mut line, mut keys) = (own.line.lock().unwrap(), own.keys.lock().unwrap());
        let out = *(*data.buses[1]).all.cast::<[*mut f32; 2]>();
        for n in 0..data.frames {
            while let Some((_, bytes)) = all.next_if(|e| e.0 <= n) {
                assert!(keys.midi(bytes), "a note ends that has not begun");
            }
            line.push([keys.level(); 2]);
            for (to, x) in out.into_iter().zip(line.remove(0)) {
                *to.add(n as usize) = x;
            }
        }
        assert!(all.next().is_none(), "behind the end");
    }
    OK
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn process(this: This, data: *mut Data) -> i32 {
    unsafe {
        let own = own::<Sound>(this);
        let data = &*data;
        if tells::plays() {
            return play(own, data);
        }
        let changes = data.changes[0];
        let table = *changes.cast::<*const ChangesTable>();
        for n in 0..((*table).count)(changes) {
            let queue = ((*table).queue)(changes, n);
            let table = *queue.cast::<*const QueueTable>();
            let (mut at, mut value) = (0, 0.);
            ((*table).point)(queue, 0, &mut at, &mut value);
            if ((*table).id)(queue) == 9 {
                value = PROGRAMS[program(value)].1;
            }
            own.level.store(value.to_bits(), Relaxed);
        }
        let level = f64::from_bits(own.level.load(Relaxed)) as f32;
        let tells = tells::asked();
        let level = if tells || tells::keyed() { 1. } else { level };
        // All that is valid of the place, or nothing.
        let now = data
            .context
            .as_ref()
            .filter(|c| c.state >> 9 & 0b10111 == 0b10111);
        let now = now.map(|c| tells::Heard {
            frame: c.frame,
            quarter: c.music[0],
            tempo: c.tempo,
            bar: c.music[1],
            // It has no word for them.
            bars: match c.music[1] < 4. {
                true => 0,
                false => 1 + ((c.music[1] - 4.) / 1.5).round() as i64,
            },
            meter: c.meter.map(f64::from),
            plays: c.state & 2 != 0,
            records: c.state & 8 != 0,
            cycle: (c.state & 4 != 0).then_some([c.music[2], c.music[3]]),
        });
        let mut line = own.line.lock().unwrap();
        for n in 0..data.frames as usize {
            let [i, o] = data.buses.map(|b| *(*b).all.cast::<[*mut f32; 2]>());
            let old = line.remove(0);
            line.push(match tells {
                true => [tells::said(now.as_ref(), n as i64); 2],
                false if SIDE.load(Relaxed) => {
                    let side = *(*data.buses[0].add(1)).all.cast::<[*mut f32; 2]>();
                    [0, 1].map(|c| *i[c].add(n) + *side[c].add(n))
                }
                false => i.map(|c| *c.add(n)),
            });
            for (to, x) in o.into_iter().zip(old) {
                *to.add(n) = x * level;
            }
        }
    }
    OK
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn tail(_: This) -> u32 {
    0
}
impl Give for Sound {
    type Table = Processor;
    const TABLE: &'static Processor = &Processor {
        unknown: unknown::<Self>(),
        arrange,
        arrangement,
        can,
        latency,
        setup,
        processing: switch,
        process,
        tail,
    };
}

/// The level, and whoever wants to hear of it.
struct Knobs(Arc<AtomicU64>, Mutex<usize>);
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn handler(this: This, to: This) -> i32 {
    *unsafe { own::<Knobs>(this) }.1.lock().unwrap() = to as usize;
    OK
}
#[cfg(all(unix, not(target_os = "macos")))]
mod window {
    use super::*;
    use std::ffi::c_char;
    struct View {
        level: Arc<AtomicU64>,
        handler: usize,
        /// The window and what it stands in.
        own: Mutex<(Option<face::Face>, usize)>,
        clock: Ours<Clock>,
    }
    /// Turns the window that it leads to.
    struct Clock(Mutex<usize>);
    // SAFETY: only our own host calls it, with pointers as VST3 says.
    #[allow(unsafe_code)]
    unsafe extern "system" fn due(this: This) {
        let view = *unsafe { own::<Clock>(this) }.0.lock().unwrap();
        if view == 0 {
            return;
        }
        let view = unsafe { own::<View>(view as This) };
        let level = f64::from_bits(view.level.load(Relaxed));
        let mut all = view.own.lock().unwrap();
        let Some(face) = &mut all.0 else { return };
        let to = view.handler as This;
        unsafe {
            let table = *to.cast::<*const HandlerTable>();
            for hand in face.turn(level) {
                match hand {
                    face::Hand::On => ((*table).begin)(to, 7),
                    face::Hand::Off => ((*table).end)(to, 7),
                    face::Hand::To(x) => {
                        view.level.store(x.to_bits(), Relaxed);
                        ((*table).perform)(to, 7, x)
                    }
                };
            }
        }
    }
    impl Give for Clock {
        type Table = TimerHandler;
        const TABLE: &'static TimerHandler = &TimerHandler {
            unknown: unknown::<Self>(),
            due,
        };
    }
    // SAFETY: only our own host calls it, with pointers as VST3 says.
    #[allow(unsafe_code)]
    unsafe extern "system" fn fits(_: This, _: *const c_char) -> i32 {
        OK
    }
    // SAFETY: only our own host calls it, with pointers as VST3 says.
    #[allow(unsafe_code)]
    unsafe fn run_loop(frame: usize, on: Option<&Ours<Clock>>, clock: &Ours<Clock>) {
        let frame = frame as This;
        unsafe {
            let table = *frame.cast::<*const Unknown>();
            let mut to = std::ptr::null_mut();
            assert_eq!(((*table).query)(frame, &LoopTable::IID, &mut to), OK);
            let table = *to.cast::<*const LoopTable>();
            let done = match on {
                Some(clock) => ((*table).add_timer)(to, clock.this(), 20),
                None => ((*table).remove_timer)(to, clock.this()),
            };
            assert_eq!(done, OK);
            ((*table).unknown.release)(to);
        }
    }
    // SAFETY: only our own host calls it, with pointers as VST3 says.
    #[allow(unsafe_code)]
    unsafe extern "system" fn attach(this: This, parent: This, _: *const c_char) -> i32 {
        let view = unsafe { own::<View>(this) };
        let mut all = view.own.lock().unwrap();
        all.0 = face::Face::new(parent as usize as u32);
        *view.clock.0.lock().unwrap() = this as usize;
        unsafe { run_loop(all.1, Some(&view.clock), &view.clock) };
        if all.0.is_some() { OK } else { NO }
    }
    // SAFETY: only our own host calls it, with pointers as VST3 says.
    #[allow(unsafe_code)]
    unsafe extern "system" fn remove(this: This) -> i32 {
        let view = unsafe { own::<View>(this) };
        let mut all = view.own.lock().unwrap();
        unsafe { run_loop(all.1, None, &view.clock) };
        *view.clock.0.lock().unwrap() = 0;
        all.0 = None;
        OK
    }
    // SAFETY: only our own host calls it, with pointers as VST3 says.
    #[allow(unsafe_code)]
    unsafe extern "system" fn wheel(_: This, _: f32) -> i32 {
        NO
    }
    // SAFETY: only our own host calls it, with pointers as VST3 says.
    #[allow(unsafe_code)]
    unsafe extern "system" fn press(_: This, _: u16, _: i16, _: i16) -> i32 {
        NO
    }
    // SAFETY: only our own host calls it, with pointers as VST3 says.
    #[allow(unsafe_code)]
    unsafe extern "system" fn size(_: This, to: *mut Area) -> i32 {
        unsafe { to.write(Area::of(face::SIZE)) };
        OK
    }
    // SAFETY: only our own host calls it, with pointers as VST3 says.
    #[allow(unsafe_code)]
    unsafe extern "system" fn resized(_: This, _: *mut Area) -> i32 {
        OK
    }
    // SAFETY: only our own host calls it, with pointers as VST3 says.
    #[allow(unsafe_code)]
    unsafe extern "system" fn frame(this: This, to: This) -> i32 {
        unsafe { own::<View>(this) }.own.lock().unwrap().1 = to as usize;
        OK
    }
    // SAFETY: only our own host calls it, with pointers as VST3 says.
    #[allow(unsafe_code)]
    unsafe extern "system" fn resizes(_: This) -> i32 {
        NO
    }
    impl Give for View {
        type Table = Look;
        const TABLE: &'static Look = &Look {
            unknown: unknown::<Self>(),
            fits,
            attach,
            remove,
            wheel,
            key_down: press,
            key_up: press,
            size,
            resize: resized,
            focus: switch,
            frame,
            resizes,
            check: resized,
        };
    }
    // SAFETY: only our own host calls it, with pointers as VST3 says.
    #[allow(unsafe_code)]
    pub unsafe extern "system" fn view(this: This, _: *const c_char) -> This {
        let knobs = unsafe { own::<Knobs>(this) };
        Ours::new(View {
            level: knobs.0.clone(),
            handler: *knobs.1.lock().unwrap(),
            own: Mutex::default(),
            clock: Ours::new(Clock(Mutex::default())),
        })
        .given()
    }
}
#[cfg(all(unix, not(target_os = "macos")))]
use window::view;
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn hear(this: This, from: This) -> i32 {
    if let Some(level) = unsafe { read_level(from) } {
        unsafe { own::<Knobs>(this) }.0.store(level, Relaxed);
    }
    OK
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn no_state(_: This, _: This) -> i32 {
    NO
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn one(_: This) -> i32 {
    1 + i32::from(tells::programs())
}
/// The second control chooses one of these.
const PROGRAMS: [(&str, f64); 3] = [("Quiet", 0.125), ("Half", 0.5), ("Loud", 1.)];
fn program(value: f64) -> usize {
    (value * 2.).round() as usize % 3
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn info(_: This, n: i32, to: *mut Info) -> i32 {
    let mut title = [0; 128];
    let name = if n == 1 { "Program" } else { "Level" };
    for (to, x) in title.iter_mut().zip(name.encode_utf16()) {
        *to = x;
    }
    let own = Info {
        id: if n == 1 { 9 } else { 7 },
        title,
        short: title,
        units: [0; 128],
        steps: 2 * n,
        start: 0.5,
        unit: 0,
        flags: 1 | n << 15,
    };
    unsafe { to.write(own) };
    OK
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn text(_: This, id: u32, value: f64, to: *mut u16) -> i32 {
    if id != 9 {
        return NO;
    }
    for (n, x) in PROGRAMS[program(value)]
        .0
        .encode_utf16()
        .chain([0])
        .enumerate()
    {
        unsafe { to.add(n).write(x) };
    }
    OK
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn parse(_: This, _: u32, _: *mut u16, _: *mut f64) -> i32 {
    NO
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn same(_: This, _: u32, value: f64) -> f64 {
    value
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn value(this: This, id: u32) -> f64 {
    if id == 9 {
        return 0.5;
    }
    f64::from_bits(unsafe { own::<Knobs>(this) }.0.load(Relaxed))
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn set(this: This, id: u32, value: f64) -> i32 {
    let own = unsafe { own::<Knobs>(this) };
    let value = if id == 9 {
        PROGRAMS[program(value)].1
    } else {
        value
    };
    own.0.store(value.to_bits(), Relaxed);
    OK
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
#[cfg(not(all(unix, not(target_os = "macos"))))]
unsafe extern "system" fn view(_: This, _: *const std::ffi::c_char) -> This {
    std::ptr::null_mut()
}
impl Give for Knobs {
    type Table = Controller;
    const TABLE: &'static Controller = &Controller {
        unknown: unknown::<Self>(),
        begin,
        end: good,
        hear,
        load: no_state,
        save: no_state,
        count: one,
        info,
        text,
        parse,
        plain: same,
        normal: same,
        value,
        set,
        handler,
        view,
    };
    fn other(&self, id: &Iid) -> Option<This> {
        (*id == Mapping::IID && tells::plays()).then(|| Ours::new(Map).given())
    }
}

// SAFETY: a library of its own, which has this name once.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn ModuleEntry(_: *mut c_void) -> bool {
    true
}
// SAFETY: a library of its own, which has this name once.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn bundleEntry(_: *mut c_void) -> bool {
    true
}
// SAFETY: a library of its own, which has this name once.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "system" fn GetPluginFactory() -> This {
    Ours::new(Maker).given()
}
