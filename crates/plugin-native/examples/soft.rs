//! An LV2 plug-in for the tests: it is 32 frames late, and its control says how loud. Its
//! state is a number that makes it louder, and that begins with one.
use std::{
    ffi::{CStr, c_char, c_void},
    ptr::null,
};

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
                return Box::into_raw(Box::new(Soft {
                    ports: [null::<f32>().cast_mut(); 5],
                    line: vec![0.; LATE],
                    times: 1.,
                    names,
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
#[allow(unsafe_code)]
unsafe extern "C" fn run(this: This, frames: u32) {
    unsafe {
        let own = &mut *this.cast::<Soft>();
        let [input, output, level, late, events] = own.ports;
        *late = LATE as f32;
        // Nothing but its own head is in the list.
        assert_eq!(*events.cast::<u32>(), 8);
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
