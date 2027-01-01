//! A VST3 plug-in for the tests: it is 32 frames late, and its one control says how loud.
//! It is made of the same tables as the host, see `com`.
#[path = "../src/com.rs"]
#[allow(dead_code, unused_unsafe)]
mod com;
#[path = "../tests/tells/mod.rs"]
mod tells;
use com::*;
use std::{
    ffi::c_void,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering::Relaxed},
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
            };
            let sound = Ours::new(sound);
            Ours::new(Effect { level, sound }).given()
        }
        KNOBS => Ours::new(Knobs(AtomicU64::new(0.5f64.to_bits()))).given(),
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
unsafe extern "system" fn how_many(_: This, media: i32, _: i32) -> i32 {
    i32::from(media == 0)
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn bus(_: This, media: i32, way: i32, _: i32, to: *mut Bus) -> i32 {
    let own = Bus {
        media,
        way,
        channels: 2,
        name: [0; 128],
        kind: 0,
        flags: 1,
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
unsafe extern "system" fn open_bus(_: This, _: i32, _: i32, _: i32, _: u8) -> i32 {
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
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn arrange(_: This, _: *mut u64, i: i32, _: *mut u64, o: i32) -> i32 {
    if (i, o) == (1, 1) { OK } else { NO }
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
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn process(this: This, data: *mut Data) -> i32 {
    unsafe {
        let own = own::<Sound>(this);
        let data = &*data;
        let changes = data.changes[0];
        let table = *changes.cast::<*const ChangesTable>();
        for n in 0..((*table).count)(changes) {
            let queue = ((*table).queue)(changes, n);
            let table = *queue.cast::<*const QueueTable>();
            let (mut at, mut value) = (0, 0.);
            ((*table).point)(queue, 0, &mut at, &mut value);
            own.level.store(value.to_bits(), Relaxed);
        }
        let level = f64::from_bits(own.level.load(Relaxed)) as f32;
        let tells = tells::asked();
        let level = if tells { 1. } else { level };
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

struct Knobs(AtomicU64);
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
    1
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn info(_: This, _: i32, to: *mut Info) -> i32 {
    let mut title = [0; 128];
    for (to, x) in title.iter_mut().zip("Level".encode_utf16()) {
        *to = x;
    }
    let own = Info {
        id: 7,
        title,
        short: title,
        units: [0; 128],
        steps: 0,
        start: 0.5,
        unit: 0,
        flags: 1,
    };
    unsafe { to.write(own) };
    OK
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn text(_: This, _: u32, _: f64, _: *mut u16) -> i32 {
    NO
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
unsafe extern "system" fn value(this: This, _: u32) -> f64 {
    f64::from_bits(unsafe { own::<Knobs>(this) }.0.load(Relaxed))
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn set(this: This, _: u32, value: f64) -> i32 {
    let own = unsafe { own::<Knobs>(this) };
    own.0.store(value.to_bits(), Relaxed);
    OK
}
// SAFETY: only our own host calls it, with pointers as VST3 says.
#[allow(unsafe_code)]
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
        handler: no_state,
        view,
    };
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
