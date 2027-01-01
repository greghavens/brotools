//! An LV2 plug-in for the tests: it is 32 frames late, and its control says how loud. Its
//! state is a number that makes it louder, and that begins with one.
use std::{
    ffi::{CStr, c_char, c_void},
    ptr::null,
};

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
const LATE: usize = 32;
struct Soft {
    /// In, out, the control, how late it is, and a list of events.
    ports: [*mut f32; 5],
    line: Vec<f32>,
    times: f32,
    names: [u32; 2],
    /// Those of what is said of a place.
    place: [u32; 8],
    /// The last place that it was told, and the samples since.
    told: Option<(tells::Heard, i64)>,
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
        while !(*all).is_null() {
            let one = &**all;
            if CStr::from_ptr(one.uri) == c"http://lv2plug.in/ns/ext/urid#map" {
                let map = &*one.data.cast::<Map>();
                let name = |n: &CStr| (map.map)(map.own, n.as_ptr());
                let names = [
                    name(c"http://example.org/soft#times"),
                    name(c"http://lv2plug.in/ns/ext/atom#Float"),
                ];
                assert_eq!(names[1], name(c"http://lv2plug.in/ns/ext/atom#Float"));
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
                return Box::into_raw(Box::new(Soft {
                    ports: [null::<f32>().cast_mut(); 5],
                    line: vec![0.; LATE],
                    times: 1.,
                    names,
                    place: time.map(name),
                    told: None,
                }))
                .cast();
            }
            all = all.add(1);
        }
    }
    std::ptr::null_mut()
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
        let own = &mut *this.cast::<Soft>();
        let [input, output, level, late, events] = own.ports;
        *late = LATE as f32;
        let list = events.cast::<u32>();
        if tells::asked() {
            let end = (*list as usize + 8) / 4;
            let mut next = 4;
            for n in 0..frames {
                while next < end && list.add(next).cast::<i64>().read_unaligned() <= n.into() {
                    own.told = place(&own.place, list.add(next)).map(|p| (p, 0));
                    next += 4 + (*list.add(next + 2) as usize).div_ceil(8) * 2;
                }
                let told = own.told.as_ref();
                let said = tells::said(told.map(|t| &t.0), told.map_or(0, |t| t.1));
                own.line.push(said);
                *output.add(n as usize) = own.line.remove(0);
                if let Some((_, after)) = &mut own.told {
                    *after += 1;
                }
            }
            return;
        }
        // Nothing but its own head is in the list.
        assert_eq!(*list, 8);
        for n in 0..frames as usize {
            own.line.push(*input.add(n));
            *output.add(n) = own.line.remove(0) * *level * own.times;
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
        let own = &*this.cast::<Soft>();
        // Half of it from one time to the next.
        let times = own.times / 2.;
        let [key, kind] = own.names;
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
static STATE: State = State { save, restore };
#[allow(unsafe_code)]
unsafe extern "C" fn extension(name: *const c_char) -> *const c_void {
    let name = unsafe { CStr::from_ptr(name) };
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
