//! The few interfaces of Audio Units and Core Foundation that Bro Tools needs, written by
//! hand after the public headers of macOS, and safe functions around them.
//!
//! All unsafe code for Audio Units is in here. Nothing can prove that a unit keeps to the
//! rules of its interface, so all this runs only in the helper, a process of its own that
//! has nothing to lose.
use brotools_hosting::{
    Frame, Result,
    clap::MOST,
    wire::{BLOCK, KNOBS, STATE, Spot},
};
use std::{
    ffi::{CStr, CString, c_char, c_void},
    mem::{MaybeUninit, size_of},
    os::unix::ffi::OsStrExt,
    path::Path,
    ptr::{null, null_mut},
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicU32, AtomicU64, Ordering::Relaxed},
    },
};

type Status = i32;
/// An object of Core Foundation.
type Ref = *const c_void;
/// A component, or a unit made of it.
type Handle = *mut c_void;

/// Scopes.
const GLOBAL: u32 = 0;
pub const INPUT: u32 = 1;
pub const OUTPUT: u32 = 2;
/// Properties.
const CLASS_INFO: u32 = 0;
const PARAMETERS: u32 = 3;
const PARAMETER: u32 = 4;
const FORMAT: u32 = 8;
const ELEMENTS: u32 = 11;
const LATENCY: u32 = 12;
const MOST_FRAMES: u32 = 14;
const TAIL: u32 = 20;
const CALLBACK: u32 = 23;
const HOST: u32 = 27;
const PRESET: u32 = 36;
const PRESETS: u32 = 24;
const ELEMENT_NAME: u32 = 30;
/// What a unit can tell that has changed.
pub const FIGURES: u32 = 1;
pub const CONTROLS: u32 = 2;
const HEARD: [(u32, u32); 5] = [
    (LATENCY, FIGURES),
    (TAIL, FIGURES),
    (PARAMETERS, CONTROLS),
    (PARAMETER, CONTROLS),
    (PRESET, CONTROLS),
];
/// Errors.
const NO_PROPERTY: Status = -10879;
const NO_CONNECTION: Status = -10876;
const TOO_MANY: Status = -10874;
const WRONG: Status = -50;
const NOT_NOW: Status = -10863;
/// Flags and kinds of a control.
const CF_RELEASE: u32 = 1 << 4;
const EXPERT: u32 = 1 << 26;
const CF_NAME: u32 = 1 << 27;
const WRITABLE: u32 = 1 << 31;
const INDEXED: u32 = 1;
const BOOLEAN: u32 = 2;
const CUSTOM: u32 = 26;
/// The unit has to be made in another way than here.
pub const ASYNC: u32 = 8;

const UTF8: u32 = 0x0800_0100;
const ROMAN: u32 = 0;
const BINARY: isize = 200;

/// The type, the subtype and the maker. A zero stands for any.
pub type Code = [u32; 3];
#[repr(C)]
#[derive(Clone, Copy)]
struct Description {
    code: Code,
    flags: u32,
    mask: u32,
}
/// How a stream is laid out.
#[repr(C)]
#[derive(Clone, Copy)]
struct Format {
    rate: f64,
    kind: u32,
    flags: u32,
    packet: u32,
    frames: u32,
    frame: u32,
    channels: u32,
    bits: u32,
    none: u32,
}
impl Format {
    /// Numbers with a point, and each channel in memory of its own.
    fn of(rate: u32, channels: u32) -> Self {
        Self {
            rate: rate.into(),
            kind: u32::from_be_bytes(*b"lpcm"),
            flags: 1 | 8 | 32,
            packet: 4,
            frames: 1,
            frame: 4,
            channels,
            bits: 32,
            none: 0,
        }
    }
    /// Whether the numbers lie in memory in the same way. Not every flag matters for that.
    fn is_like(&self, other: &Self) -> bool {
        let own = |f: &Self| {
            (
                f.rate,
                f.kind,
                f.flags & (1 | 2 | 32),
                f.frame,
                f.channels,
                f.bits,
            )
        };
        own(self) == own(other)
    }
}
#[repr(C)]
#[derive(Clone, Copy)]
struct Time {
    sample: f64,
    host: u64,
    scale: f64,
    word: u64,
    /// The time of a film, which nobody needs.
    smpte: [u32; 6],
    flags: u32,
    none: u32,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct Buffer {
    channels: u32,
    /// In bytes.
    long: u32,
    data: *mut c_void,
}
/// There can be more buffers than two in one of the unit.
#[repr(C)]
struct List {
    count: u32,
    all: [Buffer; 2],
}
type Feed = unsafe extern "C" fn(*mut c_void, *mut u32, *const Time, u32, u32, *mut List) -> Status;
#[repr(C)]
#[derive(Clone, Copy)]
struct Callback {
    feed: Feed,
    own: *mut c_void,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct Info {
    name: [u8; 52],
    unit_name: Ref,
    clump: u32,
    cf_name: Ref,
    unit: u32,
    least: f32,
    most: f32,
    start: f32,
    flags: u32,
}
type Hear = unsafe extern "C" fn(*mut c_void, Handle, u32, u32, u32);

// SAFETY: these are declared as in the public headers of macOS, for both processors.
#[allow(unsafe_code)]
#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    fn AudioComponentFindNext(after: Handle, what: *const Description) -> Handle;
    fn AudioComponentCopyName(one: Handle, name: *mut Ref) -> Status;
    fn AudioComponentGetDescription(one: Handle, to: *mut Description) -> Status;
    fn AudioComponentGetVersion(one: Handle, to: *mut u32) -> Status;
    fn AudioComponentInstanceNew(one: Handle, to: *mut Handle) -> Status;
    fn AudioComponentInstanceDispose(unit: Handle) -> Status;
    fn AudioUnitInitialize(unit: Handle) -> Status;
    fn AudioUnitUninitialize(unit: Handle) -> Status;
    fn AudioUnitReset(unit: Handle, scope: u32, element: u32) -> Status;
    fn AudioUnitGetPropertyInfo(
        unit: Handle,
        id: u32,
        scope: u32,
        element: u32,
        size: *mut u32,
        writable: *mut u8,
    ) -> Status;
    fn AudioUnitGetProperty(
        unit: Handle,
        id: u32,
        scope: u32,
        element: u32,
        to: *mut c_void,
        size: *mut u32,
    ) -> Status;
    fn AudioUnitSetProperty(
        unit: Handle,
        id: u32,
        scope: u32,
        element: u32,
        from: *const c_void,
        size: u32,
    ) -> Status;
    fn AudioUnitAddPropertyListener(unit: Handle, id: u32, hear: Hear, own: *mut c_void) -> Status;
    fn AudioUnitRemovePropertyListenerWithUserData(
        unit: Handle,
        id: u32,
        hear: Hear,
        own: *mut c_void,
    ) -> Status;
    fn AudioUnitGetParameter(
        unit: Handle,
        id: u32,
        scope: u32,
        element: u32,
        to: *mut f32,
    ) -> Status;
    fn AudioUnitSetParameter(
        unit: Handle,
        id: u32,
        scope: u32,
        element: u32,
        value: f32,
        frame: u32,
    ) -> Status;
    fn MusicDeviceMIDIEvent(unit: Handle, status: u32, one: u32, two: u32, frame: u32) -> Status;
    fn AudioUnitRender(
        unit: Handle,
        flags: *mut u32,
        time: *const Time,
        bus: u32,
        frames: u32,
        to: *mut List,
    ) -> Status;
}
// SAFETY: the same.
#[allow(unsafe_code)]
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFRunLoopDefaultMode: Ref;
    fn CFRelease(own: Ref);
    fn CFGetTypeID(own: Ref) -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFArrayGetTypeID() -> usize;
    fn CFDictionaryGetTypeID() -> usize;
    fn CFStringCreateWithCString(how: Ref, text: *const c_char, code: u32) -> Ref;
    fn CFStringGetCString(own: Ref, to: *mut c_char, room: isize, code: u32) -> u8;
    fn CFURLCreateFromFileSystemRepresentation(
        how: Ref,
        path: *const u8,
        long: isize,
        folder: u8,
    ) -> Ref;
    fn CFBundleCreate(how: Ref, place: Ref) -> Handle;
    fn CFBundleGetValueForInfoDictionaryKey(own: Ref, key: Ref) -> Ref;
    fn CFArrayGetCount(own: Ref) -> isize;
    fn CFArrayGetValueAtIndex(own: Ref, n: isize) -> Ref;
    fn CFDictionaryGetValue(own: Ref, key: Ref) -> Ref;
    fn CFDataCreate(how: Ref, from: *const u8, long: isize) -> Ref;
    fn CFDataGetLength(own: Ref) -> isize;
    fn CFDataGetBytePtr(own: Ref) -> *const u8;
    fn CFPropertyListCreateData(
        how: Ref,
        own: Ref,
        format: isize,
        options: usize,
        error: *mut Ref,
    ) -> Ref;
    fn CFPropertyListCreateWithData(
        how: Ref,
        data: Ref,
        options: usize,
        format: *mut isize,
        error: *mut Ref,
    ) -> Ref;
    fn CFRunLoopRunInMode(mode: Ref, seconds: f64, one: u8) -> i32;
}

/// An object that was made or copied for us, which is let go of with this.
struct Held(Ref);
impl Held {
    fn new(own: Ref) -> Option<Self> {
        // Made only then, as it lets go of what it has.
        (!own.is_null()).then(|| Self(own))
    }
    fn text(text: &str) -> Option<Self> {
        let text = CString::new(text).ok()?;
        // SAFETY: the text ends with a zero and outlives the call, which copies it.
        #[allow(unsafe_code)]
        Self::new(unsafe { CFStringCreateWithCString(null(), text.as_ptr(), UTF8) })
    }
}
impl Drop for Held {
    fn drop(&mut self) {
        // SAFETY: it is no null, and is let go of once.
        #[allow(unsafe_code)]
        unsafe {
            CFRelease(self.0)
        }
    }
}
/// What is in a text. None if it is none, or a very long one.
///
/// # Safety
/// `own` is null or an object that lives until this is over.
#[allow(unsafe_code)]
unsafe fn words(own: Ref, code: u32) -> Option<Vec<u8>> {
    let mut room = [0u8; 1024];
    // SAFETY: it is a text by then, and the room is as long as is said. A zero ends it.
    unsafe {
        if own.is_null()
            || CFGetTypeID(own) != CFStringGetTypeID()
            || CFStringGetCString(own, room.as_mut_ptr().cast(), room.len() as isize, code) == 0
        {
            return None;
        }
    }
    Some(CStr::from_bytes_until_nul(&room).ok()?.to_bytes().into())
}

/// What the system knows of a unit without loading it.
pub struct About {
    pub code: Code,
    /// The maker, a colon, and the name.
    pub name: String,
    pub version: u32,
    pub flags: u32,
}
fn next(after: Handle, code: Code) -> Handle {
    let what = Description {
        code,
        flags: 0,
        mask: 0,
    };
    // SAFETY: it is null or one that this has given, which stay for as long as the process.
    #[allow(unsafe_code)]
    unsafe {
        AudioComponentFindNext(after, &what)
    }
}
/// All units with this code.
pub fn all(code: Code) -> Vec<About> {
    let first = Some(next(null_mut(), code));
    let all = std::iter::successors(first, |one| Some(next(*one, code)));
    let all = all.take_while(|one| !one.is_null()).take(MOST);
    let about = |one: Handle| {
        let mut what = Description {
            code: [0; 3],
            flags: 0,
            mask: 0,
        };
        let (mut name, mut version) = (null(), 0);
        // SAFETY: the component is one that the system has just given, and all three
        // places outlive the calls.
        #[allow(unsafe_code)]
        unsafe {
            if AudioComponentGetDescription(one, &mut what) != 0 {
                return None;
            }
            AudioComponentGetVersion(one, &mut version);
            AudioComponentCopyName(one, &mut name);
        }
        let name = Held::new(name);
        // SAFETY: it is held.
        #[allow(unsafe_code)]
        let name = name.and_then(|n| unsafe { words(n.0, UTF8) });
        Some(About {
            code: what.code,
            name: String::from_utf8_lossy(&name.unwrap_or_default()).into(),
            version,
            flags: what.flags,
        })
    };
    all.filter_map(about).collect()
}
/// The units that a bundle names. None of its code runs.
pub fn named(bundle: &Path) -> Result<Vec<Code>> {
    let path = bundle.as_os_str().as_bytes();
    // SAFETY: the path outlives the call, which copies it.
    #[allow(unsafe_code)]
    let place = Held::new(unsafe {
        CFURLCreateFromFileSystemRepresentation(null(), path.as_ptr(), path.len() as isize, 1)
    });
    let place = place.ok_or("its path cannot be read")?;
    // SAFETY: the place is held.
    #[allow(unsafe_code)]
    let own = Held::new(unsafe { CFBundleCreate(null(), place.0) }.cast_const());
    let own = own.ok_or("it is no bundle")?;
    let keys = ["AudioComponents", "type", "subtype", "manufacturer"].map(Held::text);
    let [Some(list), Some(kind), Some(sub), Some(maker)] = keys else {
        return Err("there is no memory".into());
    };
    // SAFETY: the bundle is held until the end, and with it all that is in its list. Each
    // object is asked for its kind before it is used as one of that kind.
    #[allow(unsafe_code)]
    unsafe {
        let all = CFBundleGetValueForInfoDictionaryKey(own.0, list.0);
        if all.is_null() || CFGetTypeID(all) != CFArrayGetTypeID() {
            return Ok(vec![]);
        }
        let count = CFArrayGetCount(all).min(MOST as isize);
        let one = |n| {
            let one = CFArrayGetValueAtIndex(all, n);
            if one.is_null() || CFGetTypeID(one) != CFDictionaryGetTypeID() {
                return None;
            }
            let four = |key: &Held| {
                let own = words(CFDictionaryGetValue(one, key.0), ROMAN)?;
                Some(u32::from_be_bytes(own.try_into().ok()?))
            };
            Some([four(&kind)?, four(&sub)?, four(&maker)?])
        };
        Ok((0..count).filter_map(one).collect())
    }
}

/// How many units there are.
static OPEN: AtomicU32 = AtomicU32::new(0);
/// Lets the system and the unit do what they have put off for the main thread. Only that
/// one may call this. Does nothing without a unit.
pub fn turn() {
    if OPEN.load(Relaxed) > 0 {
        // SAFETY: the mode is a constant of the system. It does not wait.
        #[allow(unsafe_code)]
        unsafe {
            CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0., 1);
        }
    }
}

fn good(status: Status, what: &str) -> Result<()> {
    match status {
        0 => Ok(()),
        n => Err(format!("{what} (error {n})").into()),
    }
}
/// One block for the unit to take.
#[repr(C, align(64))]
struct Samples([[f32; BLOCK]; 2]);
struct Input {
    samples: Samples,
    /// The frame it begins with.
    start: f64,
}
impl Input {
    const fn new() -> Self {
        Self {
            samples: Samples([[0.; BLOCK]; 2]),
            start: 0.,
        }
    }
    /// One channel gets both sides.
    fn of(audio: &[Frame], channels: u32, start: f64) -> Self {
        let mut own = Self {
            start,
            ..Self::new()
        };
        let to = &mut own.samples.0;
        for (n, [left, right]) in audio.iter().take(BLOCK).enumerate() {
            match channels {
                1 => to[0][n] = (left + right) / 2.,
                _ => (to[0][n], to[1][n]) = (*left, *right),
            }
        }
        own
    }
}
/// A control as the unit tells of it.
pub struct Control {
    pub id: u32,
    pub name: String,
    pub least: f32,
    pub most: f32,
    pub start: f32,
    pub now: f32,
    pub steps: bool,
    pub hidden: bool,
    pub shows: bool,
}
/// Where the session is, for a unit that asks. It can do so from any thread, but only what
/// it hears while it renders has to fit together.
#[derive(Default)]
struct Here {
    /// Whether it is anywhere, plays, records, goes around, and has jumped or turned.
    flags: AtomicU32,
    meter: AtomicU32,
    /// The frame, the quarter note, the tempo, the bar, and both ends of the loop.
    all: [AtomicU64; 6],
    /// Samples to the next quarter note.
    next: AtomicU32,
}
const THERE: u32 = 1;
const PLAYS: u32 = 2;
const RECORDS: u32 = 4;
const LOOPS: u32 = 8;
const TURNS: u32 = 16;
impl Here {
    fn set(&self, spot: Option<&Spot>, rate: u32, goes_on: bool) {
        let Some(spot) = spot else {
            return self.flags.store(0, Relaxed);
        };
        let was = self.flags.load(Relaxed);
        let bits = [
            (spot.plays, PLAYS),
            (spot.records, RECORDS),
            (spot.cycle.is_some(), LOOPS),
        ];
        let bits = bits.iter().filter(|b| b.0).fold(THERE, |all, b| all | b.1);
        let turns = !goes_on || (was ^ bits) & (THERE | PLAYS | RECORDS) != 0;
        let [from, to] = spot.cycle.unwrap_or_default();
        let all = [
            spot.frame as f64,
            spot.quarter,
            spot.tempo,
            spot.bar,
            from.1,
            to.1,
        ];
        for (own, x) in self.all.iter().zip(all) {
            own.store(x.to_bits(), Relaxed);
        }
        let left = (spot.quarter.ceil() - spot.quarter) * 60. / spot.tempo * f64::from(rate);
        self.next.store(left.round() as u32, Relaxed);
        self.meter
            .store(u32::from(spot.count) << 24 | spot.unit, Relaxed);
        self.flags
            .store(bits | if turns { TURNS } else { 0 }, Relaxed);
    }
    fn get(&self, n: usize) -> f64 {
        f64::from_bits(self.all[n].load(Relaxed))
    }
}
// SAFETY: a unit gives a place of its own for what it wants, or null.
#[allow(unsafe_code)]
unsafe fn say<T>(to: *mut T, what: T) {
    if !to.is_null() {
        unsafe { to.write(what) };
    }
}
// SAFETY of these four: the unit calls them with the `Here` that it was given, which lives
// longer than it, and with places as `say` wants them.
#[allow(unsafe_code)]
unsafe extern "C" fn beat(own: *mut c_void, beat: *mut f64, tempo: *mut f64) -> Status {
    let own = unsafe { &*own.cast::<Here>() };
    if own.flags.load(Relaxed) & THERE == 0 {
        return NOT_NOW;
    }
    unsafe {
        say(beat, own.get(1));
        say(tempo, own.get(2));
    }
    0
}
#[allow(unsafe_code)]
unsafe extern "C" fn bar(
    own: *mut c_void,
    next: *mut u32,
    count: *mut f32,
    unit: *mut u32,
    start: *mut f64,
) -> Status {
    let own = unsafe { &*own.cast::<Here>() };
    if own.flags.load(Relaxed) & THERE == 0 {
        return NOT_NOW;
    }
    let meter = own.meter.load(Relaxed);
    unsafe {
        say(next, own.next.load(Relaxed));
        say(count, (meter >> 24) as f32);
        say(unit, meter & 0xff_ffff);
        say(start, own.get(3));
    }
    0
}
#[allow(unsafe_code)]
unsafe extern "C" fn state(
    own: *mut c_void,
    plays: *mut u8,
    turns: *mut u8,
    frame: *mut f64,
    loops: *mut u8,
    from: *mut f64,
    to: *mut f64,
) -> Status {
    unsafe { both(own, plays, null_mut(), turns, frame, loops, from, to) }
}
#[allow(unsafe_code)]
#[allow(clippy::too_many_arguments)]
unsafe extern "C" fn both(
    own: *mut c_void,
    plays: *mut u8,
    records: *mut u8,
    turns: *mut u8,
    frame: *mut f64,
    loops: *mut u8,
    from: *mut f64,
    to: *mut f64,
) -> Status {
    let own = unsafe { &*own.cast::<Here>() };
    let flags = own.flags.load(Relaxed);
    if flags & THERE == 0 {
        return NOT_NOW;
    }
    let is = |flag| u8::from(flags & flag != 0);
    unsafe {
        say(plays, is(PLAYS));
        say(records, is(RECORDS));
        say(turns, is(TURNS));
        say(frame, own.get(0));
        say(loops, is(LOOPS));
        say(from, own.get(4));
        say(to, own.get(5));
    }
    0
}
type Flag = *mut u8;
type Real = *mut f64;
/// A preset of a unit. Those with a number below zero are not its own.
#[repr(C)]
#[derive(Clone, Copy)]
struct Chosen {
    number: i32,
    name: Ref,
}
/// What a unit can ask of its host.
#[repr(C)]
struct Asks {
    own: *mut c_void,
    beat: unsafe extern "C" fn(*mut c_void, Real, Real) -> Status,
    bar: unsafe extern "C" fn(*mut c_void, *mut u32, *mut f32, *mut u32, Real) -> Status,
    state: unsafe extern "C" fn(*mut c_void, Flag, Flag, Real, Flag, Real, Real) -> Status,
    both: unsafe extern "C" fn(*mut c_void, Flag, Flag, Flag, Real, Flag, Real, Real) -> Status,
}
/// A unit. It has to be ended by `end`.
pub struct Instance {
    unit: Handle,
    /// Both lie at their places until the unit has ended, which has their addresses.
    input: *mut Input,
    /// For the key input, and with how many channels that is, or none.
    side: *mut Input,
    sides: AtomicU32,
    heard: *mut AtomicU32,
    here: *mut Here,
    /// The next frame. Whoever has it renders.
    frame: Mutex<f64>,
}
// SAFETY: the rules let a unit be used from any thread. Rendering takes turns by `frame`,
// `au` does on the main thread what belongs there, and `heard` is atomic.
#[allow(unsafe_code)]
unsafe impl Send for Instance {}
// SAFETY: the same.
#[allow(unsafe_code)]
unsafe impl Sync for Instance {}

// SAFETY: the unit calls it while it renders, with the `Input` that it was given, which
// nobody else touches meanwhile, and with a list that has as many buffers as it says.
#[allow(unsafe_code)]
unsafe extern "C" fn feed(
    own: *mut c_void,
    _: *mut u32,
    time: *const Time,
    bus: u32,
    frames: u32,
    list: *mut List,
) -> Status {
    let (input, frames) = (own.cast::<Input>(), frames as usize);
    if input.is_null() || list.is_null() {
        return WRONG;
    }
    // Each of the two has an `Input` of its own.
    if bus > 1 {
        return NO_CONNECTION;
    }
    unsafe {
        // It may take the block in parts.
        let at = match time.is_null() || (*time).flags & 1 == 0 {
            true => 0.,
            false => (*time).sample - (*input).start,
        };
        let at = if (0. ..=BLOCK as f64).contains(&at) {
            at as usize
        } else {
            0
        };
        if at + frames > BLOCK {
            return TOO_MANY;
        }
        let samples = (&raw mut (*input).samples).cast::<f32>();
        let all = (&raw mut (*list).all).cast::<Buffer>();
        for n in 0..(*list).count as usize {
            let to = all.add(n);
            let from = samples.add(n.min(1) * BLOCK + at);
            if (*to).data.is_null() {
                (*to).data = from.cast();
                (*to).long = frames as u32 * 4;
            } else {
                let count = frames.min((*to).long as usize / 4);
                std::ptr::copy(from.cast::<u8>(), (*to).data.cast(), count * 4);
                (*to).long = count as u32 * 4;
            }
        }
    }
    0
}
// SAFETY: the unit calls it with the number that it was given, which lives longer than it.
#[allow(unsafe_code)]
unsafe extern "C" fn hear(own: *mut c_void, _: Handle, id: u32, _: u32, _: u32) {
    let bit = HEARD.iter().find(|h| h.0 == id).map_or(0, |h| h.1);
    unsafe { &*own.cast::<AtomicU32>() }.fetch_or(bit, Relaxed);
}

impl Instance {
    /// Loads the unit with this code. Runs its code.
    pub fn make(code: Code) -> Result<Self> {
        let one = next(null_mut(), code);
        if one.is_null() {
            return Err("the system knows no such unit".into());
        }
        let mut unit = null_mut();
        // SAFETY: the system has just given this component, and the place for the unit
        // outlives the call. What it loads is code of others, and nothing can prove that it
        // is sound, see above.
        #[allow(unsafe_code)]
        let status = unsafe { AudioComponentInstanceNew(one, &mut unit) };
        good(status, "it cannot be made")?;
        if unit.is_null() {
            return Err("it cannot be made".into());
        }
        OPEN.fetch_add(1, Relaxed);
        let own = Self {
            unit,
            input: Box::into_raw(Box::new(Input::new())),
            side: Box::into_raw(Box::new(Input::new())),
            sides: AtomicU32::new(0),
            heard: Box::into_raw(Box::new(AtomicU32::new(0))),
            here: Box::into_raw(Box::new(Here::default())),
            frame: Mutex::new(0.),
        };
        for (id, _) in HEARD {
            // SAFETY: the unit is there, and `heard` until it has ended. One that does not
            // tell of this is asked when it is opened only.
            #[allow(unsafe_code)]
            unsafe {
                AudioUnitAddPropertyListener(unit, id, hear, own.heard.cast());
            }
        }
        let asks = Asks {
            own: own.here.cast(),
            beat,
            bar,
            state,
            both,
        };
        // SAFETY: these are the functions that the headers say, and `here` lives until the
        // unit has ended. Many do not take it, as they ask for nothing.
        #[allow(unsafe_code)]
        unsafe {
            own.put(HOST, GLOBAL, &asks)
        };
        Ok(own)
    }
    /// Ends it. Nothing else may use it any more.
    pub fn end(&mut self) {
        let unit = std::mem::replace(&mut self.unit, null_mut());
        if unit.is_null() {
            return;
        }
        // SAFETY: this happens once, as there is no unit after it. The unit is told to hear
        // and call no more, and is gone before what it had the address of.
        #[allow(unsafe_code)]
        unsafe {
            for (id, _) in HEARD {
                AudioUnitRemovePropertyListenerWithUserData(unit, id, hear, self.heard.cast());
            }
            AudioComponentInstanceDispose(unit);
            drop(Box::from_raw(self.input));
            drop(Box::from_raw(self.side));
            drop(Box::from_raw(self.heard));
            drop(Box::from_raw(self.here));
        }
        OPEN.fetch_sub(1, Relaxed);
    }
    /// These are to be looked at later.
    pub fn tell(&self, of: u32) {
        // SAFETY: it lives until `end`, which takes the instance for itself.
        #[allow(unsafe_code)]
        let heard = unsafe { &*self.heard };
        heard.fetch_or(of, Relaxed);
    }
    /// Which of these have changed since the last time.
    pub fn heard(&self, of: u32) -> u32 {
        // SAFETY: it lives until `end`, which takes the instance for itself.
        #[allow(unsafe_code)]
        let heard = unsafe { &*self.heard };
        heard.fetch_and(!of, Relaxed) & of
    }

    /// Reads a property.
    ///
    /// # Safety
    /// `T` is what the property has by the headers, and all zeros are one of it.
    #[allow(unsafe_code)]
    unsafe fn get<T: Copy>(
        &self,
        id: u32,
        scope: u32,
        element: u32,
    ) -> std::result::Result<T, Status> {
        let mut own = MaybeUninit::<T>::zeroed();
        let mut size = size_of::<T>() as u32;
        let to = own.as_mut_ptr().cast();
        // SAFETY: there is room for as much as is said.
        match unsafe { AudioUnitGetProperty(self.unit, id, scope, element, to, &mut size) } {
            // SAFETY: it was all zeros, and the unit has written one of its own over it.
            0 if size as usize == size_of::<T>() => Ok(unsafe { own.assume_init() }),
            0 => Err(WRONG),
            status => Err(status),
        }
    }
    /// Sets a property.
    ///
    /// # Safety
    /// `T` is what the property has by the headers.
    #[allow(unsafe_code)]
    unsafe fn put<T>(&self, id: u32, scope: u32, own: &T) -> Status {
        // SAFETY: the same.
        unsafe { self.put_at(id, scope, 0, own) }
    }
    /// The same for one of several inputs.
    ///
    /// # Safety
    /// `T` is what the property has by the headers.
    #[allow(unsafe_code)]
    unsafe fn put_at<T>(&self, id: u32, scope: u32, element: u32, own: &T) -> Status {
        let from = std::ptr::from_ref(own).cast();
        // SAFETY: there is as much as is said, and it is copied.
        unsafe { AudioUnitSetProperty(self.unit, id, scope, element, from, size_of::<T>() as u32) }
    }
    /// What its key input is called, if it has one, which is its second input. It can be
    /// nothing.
    pub fn key(&self) -> Option<String> {
        if self.elements(INPUT) < 2 {
            return None;
        }
        // SAFETY: the unit gives a text, which is ours then, or nothing.
        #[allow(unsafe_code)]
        let name = unsafe {
            let own = self.get::<Ref>(ELEMENT_NAME, INPUT, 1).ok();
            let own = own.and_then(Held::new);
            own.and_then(|own| words(own.0, UTF8))
        };
        Some(String::from_utf8_lossy(&name.unwrap_or_default()).into())
    }
    /// How many inputs or outputs it has.
    pub fn elements(&self, scope: u32) -> u32 {
        // SAFETY: a number.
        #[allow(unsafe_code)]
        unsafe { self.get(ELEMENTS, scope, 0) }.unwrap_or(0)
    }
    /// Starts it with so many channels in and out. It has to be stopped before, and is so
    /// after an error too. Whether it has them then is what `plays` tells. `key` is how many
    /// its key input gets. Without any that is left alone, as some go by what comes in there.
    pub fn begin(&self, rate: u32, channels: [u32; 2], key: u32) -> Result<()> {
        let ways = [INPUT, OUTPUT].into_iter().zip(channels);
        // An instrument has no input.
        let ways = ways.filter(|(_, n)| *n > 0);
        let ways = ways.map(|(scope, n)| (scope, Format::of(rate, n)));
        let from = Callback {
            feed,
            own: self.input.cast(),
        };
        // SAFETY: each is what the headers say. The callback and what it is given live
        // until the unit has ended.
        #[allow(unsafe_code)]
        unsafe {
            for (scope, format) in ways {
                let status = self.put(FORMAT, scope, &format);
                good(status, "it does not play with these channels at this rate")?;
            }
            let status = self.put(MOST_FRAMES, GLOBAL, &(BLOCK as u32));
            good(status, "it does not take blocks of this length")?;
            if channels[0] > 0 {
                good(self.put(CALLBACK, INPUT, &from), "it takes no audio")?;
            }
            if key > 0 {
                let from = Callback {
                    feed,
                    own: self.side.cast(),
                };
                let why = "its key input does not play with these channels";
                let format = Format::of(rate, key);
                good(self.put_at(FORMAT, INPUT, 1, &format), why)?;
                good(self.put_at(CALLBACK, INPUT, 1, &from), why)?;
            }
            good(AudioUnitInitialize(self.unit), "it does not start")?;
        }
        Ok(())
    }
    /// Whether it plays with so many channels in and out, and into its key input with one or
    /// two if that is open. Those that it has by then are what it gets.
    pub fn plays(&self, rate: u32, channels: [u32; 2], keyed: bool) -> bool {
        let has = |scope, element, n| {
            // SAFETY: a format.
            #[allow(unsafe_code)]
            let now = unsafe { self.get::<Format>(FORMAT, scope, element) };
            now.is_ok_and(|now| now.is_like(&Format::of(rate, n)))
        };
        let key = [2, 1].into_iter().find(|n| keyed && has(INPUT, 1, *n));
        self.sides.store(key.unwrap_or(0), Relaxed);
        let mut ways = [INPUT, OUTPUT].into_iter().zip(channels);
        ways.all(|(scope, n)| n == 0 || has(scope, 0, n)) && key.is_some() == keyed
    }
    /// Only after `begin`. After an error it may still be started.
    pub fn stop(&self) -> Result<()> {
        // SAFETY: the unit is there, and nothing renders, as `au` waits for this.
        #[allow(unsafe_code)]
        let status = unsafe { AudioUnitUninitialize(self.unit) };
        good(status, "it does not stop")
    }
    /// Forgets all that it has heard.
    pub fn reset(&self) -> Result<()> {
        // SAFETY: the same.
        #[allow(unsafe_code)]
        let status = unsafe { AudioUnitReset(self.unit, GLOBAL, 0) };
        good(status, "it does not begin anew")
    }
    /// Its delay and how long it rings on, in seconds.
    pub fn figures(&self) -> [f64; 2] {
        // SAFETY: a number each.
        #[allow(unsafe_code)]
        [LATENCY, TAIL].map(|id| unsafe { self.get(id, GLOBAL, 0) }.unwrap_or(0.))
    }

    /// The numbers of its controls.
    fn ids(&self) -> Vec<u32> {
        let (mut size, mut writable) = (0, 0);
        // SAFETY: both places outlive the call.
        #[allow(unsafe_code)]
        let status = unsafe {
            AudioUnitGetPropertyInfo(self.unit, PARAMETERS, GLOBAL, 0, &mut size, &mut writable)
        };
        let count = size as usize / 4;
        // One with this many is none that can be shown.
        if status != 0 || count == 0 || count > 16 * KNOBS {
            return vec![];
        }
        let mut all = vec![0u32; count];
        size = count as u32 * 4;
        let to = all.as_mut_ptr().cast();
        // SAFETY: there is room for as much as is said.
        #[allow(unsafe_code)]
        let status =
            unsafe { AudioUnitGetProperty(self.unit, PARAMETERS, GLOBAL, 0, to, &mut size) };
        if status != 0 {
            return vec![];
        }
        all.truncate(size as usize / 4);
        all
    }
    fn control(&self, id: u32) -> Option<Control> {
        // SAFETY: what the headers say. All zeros are one without names.
        #[allow(unsafe_code)]
        let info = unsafe { self.get::<Info>(PARAMETER, GLOBAL, id) }.ok()?;
        let is = |flag| info.flags & flag != 0;
        let cf_name = if is(CF_NAME) { info.cf_name } else { null() };
        // SAFETY: the unit keeps the text for as long as we do, or gives it to us.
        #[allow(unsafe_code)]
        let name = unsafe { words(cf_name, UTF8) };
        if is(CF_RELEASE) {
            // By the headers these are ours then.
            drop(Held::new(cf_name));
            if info.unit == CUSTOM {
                drop(Held::new(info.unit_name));
            }
        }
        let own = || info.name.split(|b| *b == 0).next().map(Into::into);
        let name = name.or_else(own).unwrap_or_default();
        let mut now = info.start;
        // SAFETY: the place outlives the call.
        #[allow(unsafe_code)]
        let status = unsafe { AudioUnitGetParameter(self.unit, id, GLOBAL, 0, &mut now) };
        Some(Control {
            id,
            name: String::from_utf8_lossy(&name).into(),
            least: info.least,
            most: info.most,
            start: info.start,
            now: if status == 0 { now } else { info.start },
            steps: matches!(info.unit, INDEXED | BOOLEAN),
            hidden: is(EXPERT),
            shows: !is(WRITABLE),
        })
    }
    /// Its controls, and how many it has.
    pub fn controls(&self) -> (Vec<Control>, u32) {
        let ids = self.ids();
        let all = ids.iter().take(KNOBS);
        (
            all.filter_map(|&id| self.control(id)).collect(),
            ids.len() as u32,
        )
    }
    /// Sets a control, from this frame of the next block on.
    pub fn set(&self, id: u32, value: f32, at: u32) -> Result<()> {
        // SAFETY: the unit is there. This may be called from any thread.
        #[allow(unsafe_code)]
        let status = unsafe { AudioUnitSetParameter(self.unit, id, GLOBAL, 0, value, at) };
        good(status, "a control cannot be set")
    }

    /// The presets that it brings, by their numbers.
    pub fn presets(&self) -> Vec<(i32, String)> {
        // SAFETY: the unit gives a list, which is ours then. Each entry leads to one of these
        // for as long as the unit is there, by the headers.
        #[allow(unsafe_code)]
        unsafe {
            let own = self.get::<Ref>(PRESETS, GLOBAL, 0).ok().and_then(Held::new);
            let Some(own) = own.filter(|o| CFGetTypeID(o.0) == CFArrayGetTypeID()) else {
                return vec![];
            };
            let count = CFArrayGetCount(own.0).min(brotools_hosting::presets::MOST as isize);
            let one = |n| {
                let one = CFArrayGetValueAtIndex(own.0, n).cast::<Chosen>().as_ref()?;
                let name = words(one.name, UTF8)?;
                Some((one.number, String::from_utf8_lossy(&name).into_owned()))
            };
            (0..count).filter_map(one).collect()
        }
    }
    /// Has it take one of those.
    pub fn choose(&self, number: i32) -> Result<()> {
        let name = Held::text("").ok_or("there is no memory")?;
        let own = Chosen {
            number,
            name: name.0,
        };
        // SAFETY: that is what the headers say, and the name is held until behind the call.
        #[allow(unsafe_code)]
        let status = unsafe { self.put(PRESET, GLOBAL, &own) };
        good(status, "it does not take its own preset")
    }
    /// Its state, as a property list. None if it has none.
    pub fn save(&self) -> Result<Option<Vec<u8>>> {
        // SAFETY: the unit gives an object, which is ours then.
        #[allow(unsafe_code)]
        let own = match unsafe { self.get::<Ref>(CLASS_INFO, GLOBAL, 0) } {
            Err(NO_PROPERTY) => return Ok(None),
            Err(n) => return Err(format!("it does not say its state (error {n})").into()),
            Ok(own) => Held::new(own).ok_or("it does not say its state")?,
        };
        // SAFETY: the state is held. Whatever is in it that has no place in such a list
        // makes this fail.
        #[allow(unsafe_code)]
        let data =
            Held::new(unsafe { CFPropertyListCreateData(null(), own.0, BINARY, 0, null_mut()) });
        let data = data.ok_or("its state cannot be written")?;
        // SAFETY: the data is held, and as long as it says.
        #[allow(unsafe_code)]
        unsafe {
            let long = usize::try_from(CFDataGetLength(data.0))?;
            if long > STATE {
                return Err("its state is too large".into());
            }
            let from = CFDataGetBytePtr(data.0);
            if from.is_null() || long == 0 {
                return Err("its state is empty".into());
            }
            Ok(Some(std::slice::from_raw_parts(from, long).into()))
        }
    }
    pub fn load(&self, state: &[u8]) -> Result<()> {
        // SAFETY: the bytes outlive the call, which copies them.
        #[allow(unsafe_code)]
        let data = Held::new(unsafe { CFDataCreate(null(), state.as_ptr(), state.len() as isize) });
        let data = data.ok_or("there is no memory for its state")?;
        // SAFETY: the data is held. What makes no sense gives null.
        #[allow(unsafe_code)]
        let own = Held::new(unsafe {
            CFPropertyListCreateWithData(null(), data.0, 0, null_mut(), null_mut())
        });
        let own = own.ok_or("its state is damaged")?;
        // SAFETY: the list is held, and is what the unit wants if it is of this kind.
        #[allow(unsafe_code)]
        let status = unsafe {
            if CFGetTypeID(own.0) != CFDictionaryGetTypeID() {
                return Err("its state is damaged".into());
            }
            self.put::<Ref>(CLASS_INFO, GLOBAL, &own.0)
        };
        good(status, "it does not take back its state")
    }

    /// The next samples lie here in the session, and go on from the last ones or not.
    pub fn place(&self, spot: Option<&Spot>, rate: u32, goes_on: bool) {
        // SAFETY: it lives until `end`, which takes the instance for itself.
        #[allow(unsafe_code)]
        unsafe { &*self.here }.set(spot, rate, goes_on);
    }
    /// A note or a controller as MIDI, for this frame of the next part that is played.
    pub fn midi(&self, [status, one, two]: [u8; 3], at: u32) -> Result<()> {
        // SAFETY: the unit is there, and nothing renders meanwhile.
        #[allow(unsafe_code)]
        let status =
            unsafe { MusicDeviceMIDIEvent(self.unit, status.into(), one.into(), two.into(), at) };
        good(status, "it does not take a note")
    }
    /// Plays a block or a part of one, with as many channels in and out as it was started
    /// with. What comes into its key input is as long.
    pub fn render(
        &self,
        audio: &mut [Frame],
        key: Option<&[Frame]>,
        channels: [u32; 2],
    ) -> Result<()> {
        let count = audio.len().min(BLOCK);
        let mut frame = self.frame.lock().unwrap_or_else(PoisonError::into_inner);
        let input = Input::of(audio, channels[0], *frame);
        let side = Input::of(key.unwrap_or_default(), self.sides.load(Relaxed), *frame);
        let time = Time {
            sample: *frame,
            host: 0,
            scale: 1.,
            word: 0,
            smpte: [0; 6],
            flags: 1,
            none: 0,
        };
        *frame += count as f64;
        let long = count * 4;
        let mut out = Samples([[0.; BLOCK]; 2]);
        let [left, right] = &mut out.0;
        let mut list = List {
            count: channels[1],
            all: [left, right].map(|side| Buffer {
                channels: 1,
                long: long as u32,
                data: side.as_mut_ptr().cast(),
            }),
        };
        let mut flags = 0;
        let mut heard = [[0f32; BLOCK]; 2];
        // SAFETY: nobody else renders, so the input is ours until the unit takes it from
        // `feed`. All places outlive the call, and there are as many buffers as is said, no
        // more than two. The unit may put memory of its own in their place, which stays
        // until the next block, and tells how long it is. Any bytes make a number.
        #[allow(unsafe_code)]
        unsafe {
            self.input.write(input);
            self.side.write(side);
            let block = count as u32;
            let status = AudioUnitRender(self.unit, &mut flags, &time, 0, block, &mut list);
            good(status, "it does not play")?;
            if list.count != channels[1] {
                return Err("it plays with other channels than it was told".into());
            }
            for (to, from) in heard.iter_mut().zip(&list.all).take(channels[1] as usize) {
                if from.data.is_null() || (from.long as usize) < long {
                    return Err("it plays less than a block".into());
                }
                let to = to.as_mut_ptr().cast::<u8>();
                std::ptr::copy_nonoverlapping(from.data.cast(), to, long);
            }
        }
        if channels[1] == 1 {
            heard[1] = heard[0];
        }
        for (n, own) in audio.iter_mut().take(count).enumerate() {
            *own = [heard[0][n], heard[1][n]];
        }
        Ok(())
    }
}
