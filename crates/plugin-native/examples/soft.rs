//! An LV2 plug-in for the tests: it is 32 frames late, and its control says how loud. Its
//! state is a number that makes it louder, and that begins with one. In each
//! block it asks its work whether it may be heard, and until it is told it is softer.
use std::{
    ffi::{CStr, c_char, c_void},
    ptr::null,
};

#[cfg(all(unix, not(target_os = "macos")))]
#[path = "../tests/face/mod.rs"]
mod face;
#[path = "../tests/tells/mod.rs"]
mod tells;

type This = *mut c_void;
#[repr(C)]
struct Feature {
    uri: *const c_char,
    data: *const c_void,
}
#[repr(C)]
struct Map {
    own: This,
    map: unsafe extern "C" fn(This, *const c_char) -> u32,
}
#[repr(C)]
pub struct Descriptor {
    uri: *const c_char,
    make:
        unsafe extern "C" fn(*const Descriptor, f64, *const c_char, *const *const Feature) -> This,
    connect: unsafe extern "C" fn(This, u32, *mut f32),
    activate: unsafe extern "C" fn(This),
    run: unsafe extern "C" fn(This, u32),
    deactivate: unsafe extern "C" fn(This),
    cleanup: unsafe extern "C" fn(This),
    extension: unsafe extern "C" fn(*const c_char) -> *const c_void,
}
type Store = unsafe extern "C" fn(This, u32, *const c_void, usize, u32, u32) -> i32;
type Retrieve = unsafe extern "C" fn(This, u32, *mut usize, *mut u32, *mut u32) -> *const c_void;
#[repr(C)]
struct State {
    save: unsafe extern "C" fn(This, Store, This, u32, *const *const Feature) -> i32,
    restore: unsafe extern "C" fn(This, Retrieve, This, u32, *const *const Feature) -> i32,
}
#[repr(C)]
struct Schedule {
    own: This,
    schedule: unsafe extern "C" fn(This, u32, *const c_void) -> i32,
}
type Respond = unsafe extern "C" fn(This, u32, *const c_void) -> i32;
#[repr(C)]
struct Worker {
    work: unsafe extern "C" fn(This, Respond, This, u32, *const c_void) -> i32,
    response: unsafe extern "C" fn(This, u32, *const c_void) -> i32,
    end: unsafe extern "C" fn(This) -> i32,
}
const LATE: usize = 32;
struct Soft {
    /// In, out, the control, how late it is, a list of events, and the key input.
    ports: [*mut f32; 6],
    line: Vec<f32>,
    times: f32,
    names: [u32; 2],
    /// Those of what is said of a place.
    place: [u32; 8],
    midi: u32,
    keys: tells::Keys,
    /// The last place that it was told, and the samples since.
    told: Option<(tells::Heard, i64)>,
    schedule: *const Schedule,
    /// Blocks that have asked, and the last that was answered.
    asked: u32,
    heard: u32,
}
// SAFETY of all of these: only our own host calls them, as LV2 says.
#[allow(unsafe_code)]
unsafe extern "C" fn make(
    _: *const Descriptor,
    _: f64,
    bundle: *const c_char,
    mut all: *const *const Feature,
) -> This {
    unsafe {
        assert!(
            CStr::from_ptr(bundle).to_bytes().last() == Some(&(std::path::MAIN_SEPARATOR as u8))
        );
        let mut schedule = null();
        let mut names = None;
        let (mut place, mut midi) = ([0; 8], 0);
        while !(*all).is_null() {
            let one = &**all;
            if CStr::from_ptr(one.uri) == c"http://lv2plug.in/ns/ext/worker#schedule" {
                schedule = one.data.cast::<Schedule>();
            }
            if CStr::from_ptr(one.uri) == c"http://lv2plug.in/ns/ext/urid#map" {
                let map = &*one.data.cast::<Map>();
                let name = |n: &CStr| (map.map)(map.own, n.as_ptr());
                let own = [
                    name(c"http://example.org/soft#times"),
                    name(c"http://lv2plug.in/ns/ext/atom#Float"),
                ];
                assert_eq!(own[1], name(c"http://lv2plug.in/ns/ext/atom#Float"));
                names = Some(own);
                let time = [
                    c"http://lv2plug.in/ns/ext/time#Position",
                    c"http://lv2plug.in/ns/ext/time#frame",
                    c"http://lv2plug.in/ns/ext/time#speed",
                    c"http://lv2plug.in/ns/ext/time#bar",
                    c"http://lv2plug.in/ns/ext/time#barBeat",
                    c"http://lv2plug.in/ns/ext/time#beatUnit",
                    c"http://lv2plug.in/ns/ext/time#beatsPerBar",
                    c"http://lv2plug.in/ns/ext/time#beatsPerMinute",
                ];
                place = time.map(name);
                midi = name(c"http://lv2plug.in/ns/ext/midi#MidiEvent");
            }
            all = all.add(1);
        }
        let Some(names) = names.filter(|_| !schedule.is_null()) else {
            return std::ptr::null_mut();
        };
        Box::into_raw(Box::new(Soft {
            ports: [null::<f32>().cast_mut(); 6],
            line: vec![0.; LATE],
            times: 1.,
            names,
            place,
            midi,
            keys: tells::Keys::new(),
            told: None,
            schedule,
            asked: 0,
            heard: 0,
        }))
        .cast()
    }
}
#[allow(unsafe_code)]
unsafe extern "C" fn connect(this: This, port: u32, to: *mut f32) {
    unsafe { (&mut *this.cast::<Soft>()).ports[port as usize] = to };
}
#[allow(unsafe_code)]
unsafe extern "C" fn activate(this: This) {
    unsafe { (&mut *this.cast::<Soft>()).line.fill(0.) };
}
/// The place that one event tells of. Its bar counts up from where the last meter began, so
/// the quarter notes up to there are known from the one session that this is for.
#[allow(unsafe_code)]
unsafe fn place(names: &[u32; 8], event: *const u32) -> Option<tells::Heard> {
    unsafe {
        let (long, kind) = (*event.add(2), *event.add(5));
        if kind != names[0] {
            return None;
        }
        let mut own = [0f64; 8];
        let mut at = event.add(6);
        let end = event.add(4 + long as usize / 4);
        while at < end {
            let value = at.add(4);
            let which = names.iter().position(|n| n == &*at).unwrap_or(0);
            own[which] = match which {
                1 | 3 => value.cast::<i64>().read_unaligned() as f64,
                5 => f64::from(*value),
                _ => f64::from(*value.cast::<f32>()),
            };
            at = value.add(2);
        }
        let [_, frame, speed, bars, beat, unit, count, tempo] = own;
        let bar = if bars < 1. {
            0.
        } else {
            4. + (bars - 1.) * 1.5
        };
        Some(tells::Heard {
            frame: frame as i64,
            quarter: bar + beat * 4. / unit,
            tempo: tempo * 4. / unit,
            bar,
            bars: bars as i64,
            meter: [count, unit],
            plays: speed == 1.,
            records: false,
            cycle: None,
        })
    }
}
#[allow(unsafe_code)]
unsafe extern "C" fn run(this: This, frames: u32) {
    unsafe {
        // The answer can come before this is back, so nothing may be borrowed meanwhile.
        let own = this.cast::<Soft>();
        (*own).asked += 1;
        let (to, wanted) = (&*(*own).schedule, [(*own).asked, 2, 3]);
        (to.schedule)(to.own, 12, wanted.as_ptr().cast());
        let [input, output, level, late, events, side] = (*own).ports;
        *late = LATE as f32;
        let list = events.cast::<u32>();
        if tells::plays() {
            let end = (*list as usize + 8) / 4;
            let mut next = 4;
            for n in 0..frames {
                while next < end && list.add(next).cast::<i64>().read_unaligned() <= n.into() {
                    if *list.add(next + 3) == (*own).midi {
                        let bytes = list.add(next + 4).cast::<[u8; 3]>();
                        assert!(
                            (*own).keys.midi(bytes.read()),
                            "a note ends that has not begun"
                        );
                    }
                    next += 4 + (*list.add(next + 2) as usize).div_ceil(8) * 2;
                }
                assert!(next >= end || n + 1 < frames, "behind the end");
                let level = (*own).keys.level();
                (*own).line.push(level);
                *output.add(n as usize) = (*own).line.remove(0);
            }
            return;
        }
        if tells::asked() {
            let end = (*list as usize + 8) / 4;
            let mut next = 4;
            for n in 0..frames {
                while next < end && list.add(next).cast::<i64>().read_unaligned() <= n.into() {
                    (*own).told = place(&(*own).place, list.add(next)).map(|p| (p, 0));
                    next += 4 + (*list.add(next + 2) as usize).div_ceil(8) * 2;
                }
                let told = &(*own).told;
                let told = told.as_ref();
                let said = tells::said(told.map(|t| &t.0), told.map_or(0, |t| t.1));
                (*own).line.push(said);
                *output.add(n as usize) = (*own).line.remove(0);
                if let Some((_, after)) = &mut (*own).told {
                    *after += 1;
                }
            }
            return;
        }
        let heard = match (*own).asked - (*own).heard {
            0 => 1.,
            1..16 => 0.5,
            _ => 0.,
        };
        // Nothing but its own head is in the list.
        assert_eq!(*events.cast::<u32>(), 8);
        // All else can be read meanwhile by whoever saves.
        let (line, times) = (&mut (*own).line, (*own).times);
        for n in 0..frames as usize {
            if tells::keyed() {
                line.push(*input.add(n) + *side.add(n));
                *output.add(n) = line.remove(0);
                continue;
            }
            line.push(*input.add(n));
            *output.add(n) = line.remove(0) * *level * times * heard;
        }
    }
}
#[allow(unsafe_code)]
unsafe extern "C" fn cleanup(this: This) {
    drop(unsafe { Box::from_raw(this.cast::<Soft>()) });
}
#[allow(unsafe_code)]
unsafe extern "C" fn save(
    this: This,
    store: Store,
    to: This,
    _: u32,
    _: *const *const Feature,
) -> i32 {
    unsafe {
        let own = this.cast::<Soft>();
        // Half of it from one time to the next.
        let times = (*own).times / 2.;
        let [key, kind] = (*own).names;
        store(to, key, (&raw const times).cast(), 4, kind, 3)
    }
}
#[allow(unsafe_code)]
unsafe extern "C" fn restore(
    this: This,
    retrieve: Retrieve,
    from: This,
    _: u32,
    _: *const *const Feature,
) -> i32 {
    unsafe {
        let own = &mut *this.cast::<Soft>();
        let (mut size, mut kind, mut flags) = (0, 0, 0);
        let there = retrieve(from, own.names[0], &mut size, &mut kind, &mut flags);
        if there.is_null() || (size, kind) != (4, own.names[1]) {
            return 1;
        }
        own.times = *there.cast::<f32>();
    }
    0
}
#[allow(unsafe_code)]
unsafe extern "C" fn work(_: This, say: Respond, to: This, size: u32, data: *const c_void) -> i32 {
    unsafe {
        // It does not touch the plug-in, whose audio may go on meanwhile.
        let [_, two, three] = *data.cast::<[u32; 3]>();
        assert_eq!((size, two, three), (12, 2, 3));
        say(to, 4, data)
    }
}
#[allow(unsafe_code)]
unsafe extern "C" fn response(this: This, size: u32, data: *const c_void) -> i32 {
    unsafe {
        assert_eq!(size, 4);
        (*this.cast::<Soft>()).heard = *data.cast::<u32>();
    }
    0
}
extern "C" fn end(_: This) -> i32 {
    0
}
static WORKER: Worker = Worker {
    work,
    response,
    end,
};
static STATE: State = State { save, restore };
#[allow(unsafe_code)]
unsafe extern "C" fn extension(name: *const c_char) -> *const c_void {
    let name = unsafe { CStr::from_ptr(name) };
    if name == c"http://lv2plug.in/ns/ext/worker#interface" {
        return (&raw const WORKER).cast();
    }
    match name == c"http://lv2plug.in/ns/ext/state#interface" {
        true => (&raw const STATE).cast(),
        false => null(),
    }
}
// SAFETY: what is in here never changes.
#[allow(unsafe_code)]
unsafe impl Sync for Descriptor {}
static SOFT: Descriptor = Descriptor {
    uri: c"http://example.org/soft".as_ptr(),
    make,
    connect,
    activate,
    run,
    deactivate: activate,
    cleanup,
    extension,
};
// SAFETY: a library of its own, which has this name once.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn lv2_descriptor(n: u32) -> *const Descriptor {
    if n == 0 { &raw const SOFT } else { null() }
}
#[cfg(all(unix, not(target_os = "macos")))]
mod window {
    use super::{Feature, This, face};
    use std::{
        cell::Cell,
        ffi::{CStr, c_char, c_void},
        ptr::null,
    };
    type Write = unsafe extern "C" fn(This, u32, u32, u32, *const c_void);
    #[repr(C)]
    pub struct Descriptor {
        uri: *const c_char,
        make: unsafe extern "C" fn(
            *const Descriptor,
            *const c_char,
            *const c_char,
            Write,
            This,
            *mut This,
            *const *const Feature,
        ) -> This,
        cleanup: unsafe extern "C" fn(This),
        port: unsafe extern "C" fn(This, u32, u32, u32, *const c_void),
        extension: unsafe extern "C" fn(*const c_char) -> *const c_void,
    }
    struct Window {
        face: face::Face,
        level: Cell<f32>,
        write: (Write, This),
    }
    #[repr(C)]
    struct Idle(unsafe extern "C" fn(This) -> i32);
    static IDLE: Idle = Idle(idle);
    // SAFETY of all of these: only our own host calls them, as LV2 says.
    #[allow(unsafe_code)]
    unsafe extern "C" fn make(
        _: *const Descriptor,
        _: *const c_char,
        _: *const c_char,
        write: Write,
        to: This,
        widget: *mut This,
        mut all: *const *const Feature,
    ) -> This {
        unsafe {
            while !(*all).is_null() {
                let one = &**all;
                if CStr::from_ptr(one.uri) == c"http://lv2plug.in/ns/extensions/ui#parent" {
                    let Some(face) = face::Face::new(one.data as usize as u32) else {
                        break;
                    };
                    widget.write(face.own as usize as This);
                    let level = Cell::new(1.);
                    let write = (write, to);
                    return Box::into_raw(Box::new(Window { face, level, write })).cast();
                }
                all = all.add(1);
            }
        }
        std::ptr::null_mut()
    }
    #[allow(unsafe_code)]
    unsafe extern "C" fn cleanup(this: This) {
        drop(unsafe { Box::from_raw(this.cast::<Window>()) });
    }
    #[allow(unsafe_code)]
    unsafe extern "C" fn port(this: This, n: u32, _: u32, _: u32, value: *const c_void) {
        if n == 2 {
            unsafe { (*this.cast::<Window>()).level.set(*value.cast::<f32>()) };
        }
    }
    /// Like most it does not tell when a hand comes or goes.
    #[allow(unsafe_code)]
    unsafe extern "C" fn idle(this: This) -> i32 {
        unsafe {
            let own = &mut *this.cast::<Window>();
            for hand in own.face.turn(f64::from(own.level.get()) / 4.) {
                if let face::Hand::To(x) = hand {
                    let value = x as f32 * 4.;
                    own.level.set(value);
                    (own.write.0)(own.write.1, 2, 4, 0, (&raw const value).cast());
                }
            }
        }
        0
    }
    #[allow(unsafe_code)]
    unsafe extern "C" fn extension(name: *const c_char) -> *const c_void {
        let idle = c"http://lv2plug.in/ns/extensions/ui#idleInterface";
        match unsafe { CStr::from_ptr(name) } == idle {
            true => (&raw const IDLE).cast(),
            false => null(),
        }
    }
    // SAFETY: what is in here never changes.
    #[allow(unsafe_code)]
    unsafe impl Sync for Descriptor {}
    static FACE: Descriptor = Descriptor {
        uri: c"http://example.org/soft#window".as_ptr(),
        make,
        cleanup,
        port,
        extension,
    };
    // SAFETY: a library of its own, which has this name once.
    #[allow(unsafe_code)]
    #[unsafe(no_mangle)]
    pub extern "C" fn lv2ui_descriptor(n: u32) -> *const Descriptor {
        if n == 0 { &raw const FACE } else { null() }
    }
}
