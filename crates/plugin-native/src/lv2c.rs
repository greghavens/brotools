//! The few interfaces of LV2 that Bro Tools needs, written by hand after the published
//! ones, and safe functions around them. LV2 is under the ISC licence.
//!
//! All unsafe code for LV2 is in here. Nothing can prove that a plug-in keeps to its own
//! description, so all this runs only in the helper, a process of its own that has
//! nothing to lose.
use brotools_hosting::{
    Result,
    lv2::{FIXED, KEPT, OPTIONS, URID_MAP, URID_UNMAP, WORKER},
    wire::Spot,
};
use rtrb::{Consumer, Producer, RingBuffer};
use std::{
    cell::{Cell, RefCell},
    ffi::{CStr, CString, c_char, c_void},
    marker::PhantomData,
    mem::MaybeUninit,
    path::Path,
    ptr::{NonNull, null, null_mut},
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, PoisonError,
        atomic::{
            AtomicBool, AtomicPtr, AtomicU64,
            Ordering::{Acquire, Release},
        },
    },
    thread::{self, JoinHandle, Thread},
    time::{Duration, Instant},
};

type This = *mut c_void;
#[repr(C)]
pub struct Feature {
    pub uri: *const c_char,
    pub data: *const c_void,
}
#[repr(C)]
pub struct Descriptor {
    pub uri: *const c_char,
    pub make: Option<
        unsafe extern "C" fn(*const Descriptor, f64, *const c_char, *const *const Feature) -> This,
    >,
    pub connect: Option<unsafe extern "C" fn(This, u32, *mut c_void)>,
    pub activate: Option<unsafe extern "C" fn(This)>,
    pub run: Option<unsafe extern "C" fn(This, u32)>,
    pub deactivate: Option<unsafe extern "C" fn(This)>,
    pub cleanup: Option<unsafe extern "C" fn(This)>,
    pub extension: Option<unsafe extern "C" fn(*const c_char) -> *const c_void>,
}
type Store = unsafe extern "C" fn(This, u32, *const c_void, usize, u32, u32) -> i32;
type Retrieve = unsafe extern "C" fn(This, u32, *mut usize, *mut u32, *mut u32) -> *const c_void;
#[repr(C)]
pub struct StateInterface {
    pub save: Option<unsafe extern "C" fn(This, Store, This, u32, *const *const Feature) -> i32>,
    pub restore:
        Option<unsafe extern "C" fn(This, Retrieve, This, u32, *const *const Feature) -> i32>,
}
#[repr(C)]
pub struct Map {
    pub own: This,
    pub map: unsafe extern "C" fn(This, *const c_char) -> u32,
}
#[repr(C)]
struct Unmap {
    own: This,
    unmap: unsafe extern "C" fn(This, u32) -> *const c_char,
}
type Respond = unsafe extern "C" fn(This, u32, *const c_void) -> i32;
#[repr(C)]
pub struct WorkerInterface {
    pub work: Option<unsafe extern "C" fn(This, Respond, This, u32, *const c_void) -> i32>,
    pub response: Option<unsafe extern "C" fn(This, u32, *const c_void) -> i32>,
    pub end: Option<unsafe extern "C" fn(This) -> i32>,
}
#[repr(C)]
struct Schedule {
    own: This,
    schedule: unsafe extern "C" fn(This, u32, *const c_void) -> i32,
}
#[repr(C)]
pub struct Choice {
    context: i32,
    subject: u32,
    key: u32,
    size: u32,
    kind: u32,
    value: *const c_void,
}
fn lock<T>(own: &Mutex<T>) -> MutexGuard<'_, T> {
    own.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The numbers of addresses, one more than their places. They stay for as long as the
/// helper does.
static NAMES: Mutex<Vec<CString>> = Mutex::new(vec![]);
/// More than this many are no names any more.
const NAMES_MOST: usize = 1 << 16;
pub fn number(name: &CStr) -> u32 {
    let mut all = lock(&NAMES);
    let there = all.iter().position(|n| **n == *name);
    let place = there.or_else(|| {
        (all.len() < NAMES_MOST).then(|| {
            all.push(name.to_owned());
            all.len() - 1
        })
    });
    place.map_or(0, |n| n as u32 + 1)
}
pub fn number_of(name: &str) -> u32 {
    CString::new(name).map_or(0, |n| number(&n))
}
fn name(number: u32) -> Option<String> {
    let place = usize::try_from(number).ok()?.checked_sub(1)?;
    lock(&NAMES).get(place)?.to_str().ok().map(Into::into)
}
// SAFETY: a plug-in calls it with a text of its own, by way of a table of ours.
#[allow(unsafe_code)]
unsafe extern "C" fn map(_: This, name: *const c_char) -> u32 {
    match name.is_null() {
        true => 0,
        false => number(unsafe { CStr::from_ptr(name) }),
    }
}
#[allow(clippy::missing_const_for_fn)]
extern "C" fn unmap(_: This, number: u32) -> *const c_char {
    let place = (number as usize).checked_sub(1);
    let all = lock(&NAMES);
    // The text itself never moves, and none is ever taken out.
    place
        .and_then(|n| all.get(n))
        .map_or(null(), |n| n.as_ptr())
}

/// What every plug-in is given, besides what is its own.
struct Given(Vec<*const Feature>);
// SAFETY: it leads only to what is made once, never changed and never let go of.
#[allow(unsafe_code)]
unsafe impl Send for Given {}
// SAFETY: the same.
#[allow(unsafe_code)]
unsafe impl Sync for Given {}
fn given(rate: u32, block: u32) -> &'static [*const Feature] {
    static GIVEN: OnceLock<Given> = OnceLock::new();
    fn keep<T>(own: T) -> *const T {
        Box::leak(Box::new(own))
    }
    let all = GIVEN.get_or_init(|| {
        let map = keep(Map {
            own: null_mut(),
            map,
        });
        let unmap = keep(Unmap {
            own: null_mut(),
            unmap,
        });
        let choices = keep(options_of(block, keep(rate as f32)));
        let one = |uri: &str, data: *const c_void| {
            let uri = CString::new(uri).unwrap_or_default();
            let uri = uri.into_raw().cast_const();
            keep(Feature { uri, data })
        };
        let mut all = vec![
            one(URID_MAP, map.cast()),
            one(URID_UNMAP, unmap.cast()),
            one(OPTIONS, leaked(choices)),
            one(FIXED, null()),
        ];
        all.extend(KEPT.map(|uri| one(uri, null())));
        Given(all)
    });
    &all.0
}
// SAFETY: it was leaked a moment ago, or stays for as long as whoever is given this.
#[allow(unsafe_code)]
pub fn leaked(all: *const Vec<Choice>) -> *const c_void {
    unsafe { (*all).as_ptr().cast() }
}

/// What holds for a plug-in and for its window.
fn options_of(block: u32, rate: *const f32) -> Vec<Choice> {
    let long = Box::leak(Box::new(block as i32));
    let long = (&raw const *long).cast::<c_void>();
    let int = number_of("http://lv2plug.in/ns/ext/atom#Int");
    let sizes = ["minBlockLength", "maxBlockLength", "nominalBlockLength"];
    let sizes = sizes.map(|s| number_of(&format!("http://lv2plug.in/ns/ext/buf-size#{s}")));
    let float = number_of("http://lv2plug.in/ns/ext/atom#Float");
    let speed = number_of("http://lv2plug.in/ns/ext/parameters#sampleRate");
    let mut choices = sizes.map(|s| choice(s, int, long)).into_iter().collect();
    Vec::extend(&mut choices, [choice(speed, float, rate.cast())]);
    choices.push(END);
    choices
}
const fn choice(key: u32, kind: u32, value: *const c_void) -> Choice {
    Choice {
        context: 0,
        subject: 0,
        key,
        size: 4,
        kind,
        value,
    }
}
/// The last one is all zeros.
const END: Choice = Choice {
    context: 0,
    subject: 0,
    key: 0,
    size: 0,
    kind: 0,
    value: null(),
};
/// The same for a window, and one number more.
pub fn options(rate: u32, more: Option<(u32, u32, *const c_void)>) -> Vec<Choice> {
    let rate = Box::leak(Box::new(rate as f32));
    let mut all = options_of(brotools_hosting::wire::BLOCK as u32, rate);
    all.pop();
    all.extend(more.map(|(key, kind, value)| choice(key, kind, value)));
    all.push(END);
    all
}
/// What gives numbers to names, and names to numbers.
pub fn names() -> (*const c_void, *const c_void) {
    let all = given(0, 0);
    // SAFETY: both are made in `given`, and stay.
    #[allow(unsafe_code)]
    unsafe {
        ((*all[0]).data, (*all[1]).data)
    }
}

/// A plug-in that was found in a library, which is never let go of.
#[derive(Clone, Copy)]
pub struct Found(NonNull<Descriptor>);
// SAFETY: it is a table that never changes. Which thread may call what is kept by `lv2.rs`.
#[allow(unsafe_code)]
unsafe impl Send for Found {}
// SAFETY: the same.
#[allow(unsafe_code)]
unsafe impl Sync for Found {}
impl Found {
    // SAFETY: the library that it is in stays for as long as the helper does.
    #[allow(unsafe_code)]
    fn table(&self) -> &'static Descriptor {
        unsafe { &*self.0.as_ptr() }
    }
}
/// Opens a library, which runs its code at once, and finds the plug-in of this name.
pub fn find(library: &Path, uri: &str) -> Result<Found> {
    let told = |e: libloading::Error| format!("{}: {e}", library.display());
    // SAFETY: the file has to be a library for this system that keeps to the LV2
    // interface, and nothing can prove that. This happens only in the helper, for a file
    // from a folder for plug-ins whose header `scan` has looked at.
    #[allow(unsafe_code)]
    unsafe {
        let own = libloading::Library::new(library).map_err(told)?;
        let get = own.get::<unsafe extern "C" fn(u32) -> *const Descriptor>(b"lv2_descriptor\0");
        let get = *get.map_err(told)?;
        std::mem::forget(own);
        for n in 0..brotools_hosting::clap::MOST as u32 {
            let Some(there) = NonNull::new(get(n).cast_mut()) else {
                break;
            };
            let name = (*there.as_ptr()).uri;
            if !name.is_null() && CStr::from_ptr(name).to_bytes() == uri.as_bytes() {
                return Ok(Found(there));
            }
        }
    }
    Err("the library does not have the plug-in".into())
}

/// Memory that ports lead to, in places of eight bytes. It stays where it is for as long as
/// this is there. Both sides only ever come to it by this one pointer.
///
/// With events it begins with the head of a list without any.
pub struct Memory(NonNull<u64>, usize, u64);
// SAFETY: it is the only owner of what it leads to.
#[allow(unsafe_code)]
unsafe impl Send for Memory {}
impl Drop for Memory {
    // SAFETY: this is the box that `of` took apart.
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        let all = std::ptr::slice_from_raw_parts_mut(self.0.as_ptr(), self.1);
        drop(unsafe { Box::from_raw(all) });
    }
}
impl Memory {
    pub fn new(bytes: usize) -> Self {
        Self::of(vec![0; bytes.div_ceil(8)].into())
    }
    fn of(all: Box<[u64]>) -> Self {
        let long = all.len();
        Self(NonNull::from(Box::leak(all)).cast(), long, 0)
    }
    /// For a list of events, which a plug-in reads or writes.
    pub fn events(bytes: usize, input: bool) -> Self {
        // Nothing is looked up while it plays.
        words();
        let mut own = Self::new(bytes);
        let kind = if input { "Sequence" } else { "Chunk" };
        let kind = number_of(&format!("http://lv2plug.in/ns/ext/atom#{kind}"));
        // Its size counts the rest of its own head. For a plug-in to write into it says how
        // much room there is.
        let size = if input {
            8
        } else {
            bytes.saturating_sub(8) as u32
        };
        let [a, b, c, d] = size.to_ne_bytes();
        let [e, f, g, h] = kind.to_ne_bytes();
        own.2 = u64::from_ne_bytes([a, b, c, d, e, f, g, h]);
        own
    }
    /// With a copy of these, which lie where any kind of number can be read.
    fn copy(bytes: &[u8]) -> Self {
        let mut own = Self::new(bytes.len());
        for (to, from) in own.places().iter_mut().zip(bytes.chunks(8)) {
            let mut eight = [0; 8];
            eight[..from.len()].copy_from_slice(from);
            *to = u64::from_ne_bytes(eight);
        }
        own
    }
    /// All of it as samples, the first of which is the value of a control.
    // SAFETY: every number is a sound sample, and two of them fit into each place. The
    // plug-in only comes to it while it runs, and nobody has this then.
    #[allow(unsafe_code)]
    pub fn floats(&mut self) -> &mut [f32] {
        unsafe { std::slice::from_raw_parts_mut(self.0.as_ptr().cast(), self.1 * 2) }
    }
    // SAFETY: the same.
    #[allow(unsafe_code)]
    fn places(&mut self) -> &mut [u64] {
        unsafe { std::slice::from_raw_parts_mut(self.0.as_ptr(), self.1) }
    }
    /// Has it be without events.
    pub fn no_events(&mut self) {
        let head = self.2;
        if let [first, second, ..] = self.places() {
            (*first, *second) = (head, 0);
        }
    }
}

/// The numbers of all that is said of a place.
struct Words {
    object: u32,
    position: u32,
    long: u32,
    int: u32,
    float: u32,
    double: u32,
    frame: u32,
    speed: u32,
    bar: u32,
    bar_beat: u32,
    beat: u32,
    unit: u32,
    count: u32,
    tempo: u32,
    rate: u32,
    midi: u32,
}
fn words() -> &'static Words {
    static WORDS: OnceLock<Words> = OnceLock::new();
    WORDS.get_or_init(|| {
        let atom = |name: &str| number_of(&format!("http://lv2plug.in/ns/ext/atom#{name}"));
        let time = |name: &str| number_of(&format!("http://lv2plug.in/ns/ext/time#{name}"));
        Words {
            object: atom("Object"),
            position: time("Position"),
            long: atom("Long"),
            int: atom("Int"),
            float: atom("Float"),
            double: atom("Double"),
            frame: time("frame"),
            speed: time("speed"),
            bar: time("bar"),
            bar_beat: time("barBeat"),
            beat: time("beat"),
            unit: time("beatUnit"),
            count: time("beatsPerBar"),
            tempo: time("beatsPerMinute"),
            rate: time("framesPerSecond"),
            midi: number_of("http://lv2plug.in/ns/ext/midi#MidiEvent"),
        }
    })
}
/// Two numbers in one place, in the order in which they lie there.
fn pair(a: u32, b: u32) -> u64 {
    let ([a, b, c, d], [e, f, g, h]) = (a.to_ne_bytes(), b.to_ne_bytes());
    u64::from_ne_bytes([a, b, c, d, e, f, g, h])
}
impl Memory {
    /// Adds to a list of events that the session is here from this sample on. Call it in
    /// the order of these. What has no room is left out.
    pub fn place(&mut self, at: u32, spot: &Spot, rate: f32) {
        let w = words();
        let float = |x: f64| (4, w.float, pair((x as f32).to_bits(), 0));
        // LV2 counts in the beats of the meter.
        let beats = f64::from(spot.unit) / 4.;
        let all = [
            (w.frame, (8, w.long, spot.frame as u64)),
            (w.speed, float(if spot.plays { 1. } else { 0. })),
            (w.bar, (8, w.long, spot.bars as u64)),
            (w.bar_beat, float((spot.quarter - spot.bar) * beats)),
            (w.beat, (8, w.double, (spot.quarter * beats).to_bits())),
            (w.unit, (4, w.int, pair(spot.unit, 0))),
            (w.count, float(spot.count.into())),
            (w.tempo, float(spot.tempo * beats)),
            (w.rate, float(rate.into())),
        ];
        let said = all
            .into_iter()
            .flat_map(|(key, (size, kind, value))| [pair(key, 0), pair(size, kind), value]);
        // Its kind, and three places for each property.
        let long = 8 + all.len() * 24;
        self.event(
            at,
            w.object,
            long,
            [pair(0, w.position)].into_iter().chain(said),
        );
    }
    /// Adds what MIDI says at this sample, in the same way.
    pub fn midi(&mut self, at: u32, (bytes, count): ([u8; 3], usize)) {
        let [a, b, c] = bytes;
        let own = u64::from_ne_bytes([a, b, c, 0, 0, 0, 0, 0]);
        self.event(at, words().midi, count, [own].into_iter());
    }
    /// An event of so many bytes, which lie in these places.
    fn event(&mut self, at: u32, kind: u32, long: usize, own: impl Iterator<Item = u64>) {
        let full = long.div_ceil(8);
        let places = self.places();
        let Some(used) = places.first().map(|head| {
            let [a, b, c, d, ..] = head.to_ne_bytes();
            u32::from_ne_bytes([a, b, c, d]) as usize
        }) else {
            return;
        };
        let from = 1 + used.div_ceil(8);
        let Some(room) = places.get_mut(from..from + 2 + full) else {
            return;
        };
        let head = [at.into(), pair(long as u32, kind)];
        for (to, x) in room.iter_mut().zip(head.into_iter().chain(own)) {
            *to = x;
        }
        let kind = (self.2.to_ne_bytes()).split_at(4).1.try_into();
        let kind = kind.map_or(0, u32::from_ne_bytes);
        self.places()[0] = pair((used + 16 + full * 8) as u32, kind);
    }
}

/// One property of a state: what it is called, of what kind it is, its flags and itself.
pub type Property = (String, String, u32, Vec<u8>);
/// Values of these kinds hold numbers of addresses, which are others in the next helper.
const NUMBERS: [&str; 10] = [
    "URID", "Property", "Object", "Sequence", "Tuple", "Vector", "Literal", "Event", "Resource",
    "Blank",
];
/// Whether this can be kept, and be given back later.
pub fn check((key, kind, flags, bytes): &Property) -> Result<()> {
    // Whole addresses: a scheme, and nothing that cannot stand in one.
    let names = |s: &String| {
        let scheme = |s: &str| {
            s.starts_with(|c: char| c.is_ascii_alphabetic())
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
        };
        // What RFC 3986 allows. Brackets stand only around a numeric host.
        let fits = |c: char| c.is_ascii_alphanumeric() || "-._~:/?#@!$&'()*+,;=%".contains(c);
        let hex = |s: &str| {
            let two = s.as_bytes().get(..2);
            two.is_some_and(|t| t.iter().all(u8::is_ascii_hexdigit))
        };
        let host = s.split_once("://[").and_then(|(a, rest)| {
            let (host, rest) = rest.split_once(']')?;
            host.parse::<std::net::Ipv6Addr>().ok()?;
            let ends = rest.is_empty() || rest.starts_with([':', '/', '?', '#']);
            (ends && scheme(a)).then(|| format!("{a}://{rest}"))
        });
        let s = host.as_deref().unwrap_or(s);
        let parts = s.split_once(':');
        parts.is_some_and(|(a, b)| scheme(a) && !b.is_empty())
            && s.chars().all(fits)
            && s.split('%').skip(1).all(hex)
            && s.matches('#').count() < 2
    };
    let atom = kind.strip_prefix("http://lv2plug.in/ns/ext/atom#");
    if atom.is_some_and(|k| NUMBERS.contains(&k)) {
        return Err(format!("its state has a value of the kind {kind}, which is not kept").into());
    }
    // Others lead to places in the memory of the plug-in.
    match names(key) && names(kind) && flags & POD != 0 && !bytes.is_empty() {
        true => Ok(()),
        false => Err("a value of its state makes no sense".into()),
    }
}
#[derive(Default)]
struct Kept {
    all: Vec<Property>,
    bytes: usize,
    most: usize,
    /// Why something could not be kept, whatever the plug-in makes of that.
    failed: Option<String>,
}
const POD: u32 = 1;
// SAFETY: a plug-in calls it while it saves, with the handle that came with it and as many
// bytes as it says.
#[allow(unsafe_code)]
unsafe extern "C" fn store(
    this: This,
    key: u32,
    value: *const c_void,
    size: usize,
    kind: u32,
    flags: u32,
) -> i32 {
    let own = lock(unsafe { &*this.cast::<Mutex<Kept>>() });
    let mut own = own;
    let (key, kind) = (
        name(key).unwrap_or_default(),
        name(kind).unwrap_or_default(),
    );
    own.bytes = own.bytes.saturating_add(size);
    own.bytes = own.bytes.saturating_add(key.len() + kind.len() + 32);
    if own.bytes > own.most {
        own.failed = Some("its state is too large".into());
        return 6;
    }
    let all = match value.is_null() {
        true => vec![],
        false => unsafe { std::slice::from_raw_parts(value.cast::<u8>(), size) }.into(),
    };
    let one = (key, kind, flags, all);
    if let Err(e) = check(&one) {
        own.failed = Some(e.to_string());
        return 2;
    }
    own.all.retain(|p| p.0 != one.0);
    own.all.push(one);
    0
}
/// A state to be given back. Its bytes lie where any kind of number can be read.
struct Back(Vec<(u32, u32, u32, usize, Memory)>);
// SAFETY: a plug-in calls it while it takes a state back, with the handle that came with
// it. Where it writes is null or its own.
#[allow(unsafe_code)]
unsafe extern "C" fn retrieve(
    this: This,
    key: u32,
    size: *mut usize,
    kind: *mut u32,
    flags: *mut u32,
) -> *const c_void {
    let own = unsafe { &*this.cast::<Back>() };
    let Some(one) = own.0.iter().find(|p| p.0 == key) else {
        return null();
    };
    unsafe {
        if !size.is_null() {
            size.write(one.3);
        }
        if !kind.is_null() {
            kind.write(one.1);
        }
        if !flags.is_null() {
            flags.write(one.2);
        }
    }
    one.4.0.as_ptr().cast::<c_void>().cast_const()
}

/// The most bytes of a question to the worker of a plug-in and of its answer, and how many
/// of each can wait. What does not fit is refused, and the plug-in is told so.
const LONG: usize = 8 << 10;
const MANY: usize = 64;
/// How many answers a block gives back. The rest comes with the next one. For a file all
/// come back at once: so many questions and answers fit into a block, and so many questions
/// can come out of one another. More than that is the end of the file.
const ANSWERS: u32 = 16;
const OFFLINE: u32 = 1024;
const DEEP: u32 = 8;
/// As long as one piece of work may take, and for how long it is waited for.
const HANGS: Duration = Duration::from_secs(10);
pub const WAITS: Duration = Duration::from_secs(1);
/// Bytes of a plug-in. Nobody reads them here, as some of them may mean nothing.
struct Parcel {
    size: u32,
    data: [MaybeUninit<u64>; LONG / 8],
}
impl Parcel {
    /// What a plug-in is told if that does not go.
    fn fits(size: u32, data: *const c_void) -> std::result::Result<(), i32> {
        match size as usize {
            0 => Ok(()),
            _ if data.is_null() => Err(FAILED),
            long if long > LONG => Err(FULL),
            _ => Ok(()),
        }
    }
    // SAFETY: there are as many bytes, and they fit.
    #[allow(unsafe_code)]
    unsafe fn copy(size: u32, data: *const c_void) -> Self {
        let mut own = Self {
            size,
            data: [MaybeUninit::uninit(); LONG / 8],
        };
        if size > 0 {
            let to = own.data.as_mut_ptr().cast::<u8>();
            unsafe { std::ptr::copy_nonoverlapping(data.cast(), to, size as usize) };
        }
        own
    }
    fn data(&self) -> *const c_void {
        match self.size {
            0 => null(),
            _ => self.data.as_ptr().cast(),
        }
    }
}
/// What a plug-in is told.
const DONE: i32 = 0;
const FAILED: i32 = 1;
const FULL: i32 = 2;

/// Where a thread is in a plug-in right now, for what it may ask for from there.
#[derive(Clone, Copy, PartialEq)]
enum In {
    Run,
    /// Like in a block, but nothing new may be asked for.
    Settle,
    Restore,
    Work,
}
thread_local! {
    static HERE: Cell<Option<(*const Work, In)>> = const { Cell::new(None) };
}
/// Is there for as long as the thread is in there.
struct Stay(Option<(*const Work, In)>);
impl Stay {
    fn new(own: &Work, place: In) -> Self {
        Self(HERE.replace(Some((own, place))))
    }
}
impl Drop for Stay {
    fn drop(&mut self) {
        HERE.set(self.0);
    }
}
/// The way between the audio of a plug-in and its work. All room is made ahead. Live, a
/// thread of its own does the work, and for a file the audio does it at once.
struct Work {
    plugin: NonNull<c_void>,
    table: &'static WorkerInterface,
    offline: bool,
    audio: Ahead,
    /// Only for whoever does the work, which is never the audio while that is live.
    behind: Mutex<(Consumer<Parcel>, Producer<Parcel>)>,
    worker: OnceLock<Thread>,
    /// How many questions are answered.
    done: AtomicU64,
    /// Since when it works on one, in milliseconds from `first`, or zero.
    since: AtomicU64,
    first: Instant,
    ends: AtomicBool,
}
/// What only the thread of the audio comes to, or the main one while that waits for it.
struct Ahead {
    ways: RefCell<(Producer<Parcel>, Consumer<Parcel>)>,
    asked: Cell<u64>,
    left: Cell<u32>,
    deep: Cell<u32>,
    /// Something of a block for a file did not fit.
    spent: Cell<bool>,
}
// SAFETY: two never have `audio` at once: `schedule` refuses everybody but the thread that
// is in `run` or `restore`, and `lv2.rs` keeps to one of these at a time. What it leads to
// may go from thread to thread.
#[allow(unsafe_code)]
unsafe impl Send for Work {}
// SAFETY: the same.
#[allow(unsafe_code)]
unsafe impl Sync for Work {}
impl Work {
    fn new(plugin: NonNull<c_void>, table: &'static WorkerInterface, offline: bool) -> Self {
        let (ask, asked) = RingBuffer::new(MANY);
        let room = if offline { OFFLINE as usize } else { MANY };
        let (answer, answers) = RingBuffer::new(room);
        Self {
            plugin,
            table,
            offline,
            audio: Ahead {
                ways: RefCell::new((ask, answers)),
                asked: Cell::new(0),
                left: Cell::new(0),
                deep: Cell::new(0),
                spent: Cell::new(false),
            },
            behind: Mutex::new((asked, answer)),
            worker: OnceLock::new(),
            done: AtomicU64::new(0),
            since: AtomicU64::new(0),
            first: Instant::now(),
            ends: AtomicBool::new(false),
        }
    }
    fn now(&self) -> u64 {
        self.first.elapsed().as_millis() as u64 + 1
    }
    /// Never two at once: live only its own thread comes here, and the main one while that
    /// has nothing to do yet.
    fn work(&self, size: u32, data: *const c_void) -> i32 {
        let Some(work) = self.table.work else {
            return FAILED;
        };
        let _stay = Stay::new(self, In::Work);
        let own = (&raw const *self).cast_mut().cast();
        // SAFETY: the plug-in is there for longer than this, and so are the bytes.
        #[allow(unsafe_code)]
        unsafe {
            work(self.plugin.as_ptr(), respond, own, size, data)
        }
    }
    /// The thread that works live. It ends once all is done.
    fn serve(&self) {
        loop {
            let next = lock(&self.behind).0.pop();
            match next {
                Ok(next) => {
                    self.since.store(self.now(), Release);
                    self.work(next.size, next.data());
                    self.since.store(0, Release);
                    self.done.fetch_add(1, Release);
                }
                Err(_) if self.ends.load(Acquire) => return,
                Err(_) => thread::park(),
            }
        }
    }
    /// Counts a question or an answer for a file, if it still fits into the block.
    fn spend(&self) -> bool {
        let left = self.audio.left.get().checked_sub(1);
        self.audio.left.set(left.unwrap_or(0));
        self.audio
            .spent
            .set(self.audio.spent.get() || left.is_none());
        left.is_some()
    }
    /// Gives back what is answered by now, as far as this block may. For a file all of it
    /// has counted already.
    fn answer(&self) {
        let Some(response) = self.table.response else {
            return;
        };
        while self.offline || self.audio.left.get() > 0 {
            let next = self.audio.ways.borrow_mut().1.pop();
            let Ok(next) = next else { break };
            if !self.offline {
                self.audio.left.update(|n| n - 1);
            }
            // SAFETY: the same.
            #[allow(unsafe_code)]
            unsafe {
                response(self.plugin.as_ptr(), next.size, next.data());
            }
        }
    }
    /// Has the audio do this, with so many answers at most before and behind it.
    fn around(&self, place: In, most: u32, run: impl FnOnce()) {
        let _stay = Stay::new(self, place);
        self.audio.left.set(most);
        self.answer();
        run();
        self.answer();
        if let Some(end) = self.table.end {
            // SAFETY: the same.
            #[allow(unsafe_code)]
            unsafe {
                end(self.plugin.as_ptr());
            }
        }
    }
    /// Whether so many questions are answered. If so, all of that is given back.
    fn is_done(&self, asked: u64, place: In) -> bool {
        let done = self.done.load(Acquire) >= asked;
        if done {
            self.around(place, MANY as u32, || {});
        }
        done
    }
    fn hangs(&self) -> bool {
        let since = self.since.load(Acquire);
        since > 0 && self.now().saturating_sub(since) > HANGS.as_millis() as u64
    }
}
// SAFETY: a plug-in calls it in `work` with the handle that came with that, and as many
// bytes as it says. Any other call is refused before the handle is looked at.
#[allow(unsafe_code)]
unsafe extern "C" fn respond(this: This, size: u32, data: *const c_void) -> i32 {
    let own = this.cast_const().cast::<Work>();
    if HERE.get() != Some((own, In::Work)) {
        return FAILED;
    }
    if let Err(why) = Parcel::fits(size, data) {
        return why;
    }
    let (own, next) = unsafe { (&*own, Parcel::copy(size, data)) };
    // Here the thread of the audio does the work.
    if own.offline && !own.spend() {
        return FULL;
    }
    let sent = lock(&own.behind).1.push(next);
    sent.map_or(FULL, |()| DONE)
}
// SAFETY: the same, in `run` or `restore`. The handle leads to where the work is, which is
// null if the plug-in cannot do any.
#[allow(unsafe_code)]
unsafe extern "C" fn schedule(this: This, size: u32, data: *const c_void) -> i32 {
    let place = HERE.get();
    let Some((own, place)) = place.filter(|p| p.1 != In::Work) else {
        return FAILED;
    };
    // Only its own, and not that of another instance.
    let handle = unsafe { (*this.cast_const().cast::<AtomicPtr<Work>>()).load(Acquire) };
    if !std::ptr::eq(own, handle) {
        return FAILED;
    }
    if let Err(why) = Parcel::fits(size, data) {
        return why;
    }
    let own = unsafe { &*own };
    // Ahead of the first block, which gives back what comes of it.
    if place == In::Restore {
        return own.work(size, data);
    }
    let audio = &own.audio;
    if place == In::Settle {
        return FULL;
    }
    if own.offline {
        let deep = audio.deep.get();
        if deep == DEEP {
            audio.spent.set(true);
        }
        if deep == DEEP || !own.spend() {
            return FULL;
        }
        audio.deep.set(deep + 1);
        let done = own.work(size, data);
        own.answer();
        audio.deep.set(deep);
        return done;
    }
    let next = unsafe { Parcel::copy(size, data) };
    if audio.ways.borrow_mut().0.push(next).is_err() {
        return FULL;
    }
    audio.asked.set(audio.asked.get() + 1);
    own.worker.get().into_iter().for_each(Thread::unpark);
    DONE
}

/// A plug-in that was made. Whoever has it says when what is called, and ends it last.
pub struct Instance {
    found: Found,
    this: NonNull<c_void>,
    /// Ended by a null.
    given: Vec<*const Feature>,
    /// None if it has no work.
    work: Option<Arc<Work>>,
    worker: Mutex<Option<JoinHandle<()>>>,
    /// What the last of `given` leads to, the last of which is the handle.
    _schedule: Box<(Feature, Schedule, AtomicPtr<Work>)>,
    _own: PhantomData<*mut c_void>,
}
// SAFETY: it may be used from any thread by the rules of LV2, as long as not two call what
// may not run beside each other, which is kept by `lv2.rs`.
#[allow(unsafe_code)]
unsafe impl Send for Instance {}
// SAFETY: the same.
#[allow(unsafe_code)]
unsafe impl Sync for Instance {}
/// Calls a function of the plug-in, if it has it.
macro_rules! call {
    ($own:expr, $f:ident $(, $a:expr)*) => {{
        // SAFETY: the instance was made by this table and has not been ended.
        #[allow(unsafe_code)]
        if let Some(f) = $own.found.table().$f {
            unsafe { f($own.this.as_ptr() $(, $a)*) }
        }
    }};
}
impl Instance {
    /// With `offline` nobody waits for its audio.
    pub fn make(
        found: Found,
        (rate, block): (u32, usize),
        bundle: &Path,
        offline: bool,
    ) -> Result<Self> {
        static NAME: OnceLock<CString> = OnceLock::new();
        let uri = NAME.get_or_init(|| CString::new(WORKER).unwrap_or_default());
        let uri = uri.as_ptr();
        let own = null_mut();
        let own = (Feature { uri, data: null() }, Schedule { own, schedule });
        let mut own = Box::new((own.0, own.1, AtomicPtr::default()));
        own.1.own = (&raw const own.2).cast_mut().cast();
        own.0.data = (&raw const own.1).cast();
        let mut given = given(rate, block as u32).to_vec();
        given.extend([&raw const own.0, null()]);
        // It has to end with a slash.
        let bundle = bundle.join("");
        let bundle = bundle
            .to_str()
            .ok_or("the path of the plug-in is no text")?;
        let bundle = CString::new(bundle)?;
        let make = found.table().make.ok_or("it cannot be made")?;
        // SAFETY: this is how LV2 wants it, with what it is given ended by a null.
        #[allow(unsafe_code)]
        let this = unsafe {
            make(
                found.0.as_ptr(),
                rate.into(),
                bundle.as_ptr(),
                given.as_ptr(),
            )
        };
        let this = NonNull::new(this).ok_or("it does not begin")?;
        let mut made = Self {
            found,
            this,
            given,
            work: None,
            worker: Mutex::default(),
            _schedule: own,
            _own: PhantomData,
        };
        if let Some(table) = made.worker() {
            let work = Arc::new(Work::new(this, table, offline));
            made._schedule
                .2
                .store(Arc::as_ptr(&work).cast_mut(), Release);
            made.work = Some(work);
        }
        Ok(made)
    }
    /// Its work has a thread of its own from now on, unless nobody waits for the audio.
    pub fn employ(&self) -> Result<()> {
        let Some(work) = self.work.as_ref().filter(|w| !w.offline) else {
            return Ok(());
        };
        let own = work.clone();
        let worker = thread::Builder::new().name("plug-in work".into());
        let worker = worker.spawn(move || own.serve())?;
        let _ = work.worker.set(worker.thread().clone());
        *lock(&self.worker) = Some(worker);
        Ok(())
    }
    /// The plug-in reads and writes there from now on. `None` leaves the port alone. The
    /// memory has to stay for as long as it plays.
    pub fn connect(&self, port: u32, to: Option<&mut Memory>) {
        let to = to.map_or(null_mut(), |m| m.0.as_ptr().cast());
        call!(self, connect, port, to);
    }
    pub fn activate(&self) {
        call!(self, activate);
    }
    pub fn deactivate(&self) {
        call!(self, deactivate);
    }
    /// An error if its work does not come to an end, or not all of it got into a file.
    pub fn run(&self, frames: usize) -> Result<()> {
        let run = || call!(self, run, frames as u32);
        match &self.work {
            Some(work) if work.hangs() => return Err("its work does not end".into()),
            Some(work) if work.offline => {
                work.around(In::Run, OFFLINE, run);
                if work.audio.spent.take() {
                    return Err("its work asks for too much more work at once".into());
                }
            }
            Some(work) => work.around(In::Run, ANSWERS, run),
            None => run(),
        }
        Ok(())
    }
    /// The work that it has asked for so far, for `is_done`. Both belong to the audio.
    pub fn asked(&self) -> u64 {
        self.work.as_ref().map_or(0, |w| w.audio.asked.get())
    }
    /// Whether that is done, and given back as in a block.
    pub fn is_done(&self, asked: u64) -> bool {
        let own = self.work.as_ref();
        own.is_none_or(|w| w.is_done(asked, In::Run))
    }
    /// Waits until all work is done and given back, but not for ever.
    pub fn settle(&self) -> Result<()> {
        let Some(work) = &self.work else {
            return Ok(());
        };
        let until = Instant::now() + WAITS;
        while !work.is_done(self.asked(), In::Settle) {
            if Instant::now() >= until {
                return Err("its work does not end in time".into());
            }
            thread::sleep(Duration::from_millis(1));
        }
        Ok(())
    }
    // SAFETY: what is at this name is a table of this kind, and stays.
    #[allow(unsafe_code)]
    fn worker(&self) -> Option<&'static WorkerInterface> {
        let get = self.found.table().extension?;
        let own = unsafe { get(c"http://lv2plug.in/ns/ext/worker#interface".as_ptr()) };
        unsafe { own.cast::<WorkerInterface>().as_ref() }
    }
    // SAFETY: what is at this name is a table of this kind, and stays.
    #[allow(unsafe_code)]
    fn state(&self) -> Option<&'static StateInterface> {
        let get = self.found.table().extension?;
        let own = unsafe { get(c"http://lv2plug.in/ns/ext/state#interface".as_ptr()) };
        unsafe { own.cast::<StateInterface>().as_ref() }
    }
    /// All that it wants to be given back, up to so many bytes.
    pub fn save(&self, most: usize) -> Result<Vec<Property>> {
        let Some(save) = self.state().and_then(|s| s.save) else {
            return Ok(vec![]);
        };
        let kept = Mutex::new(Kept {
            most,
            ..Kept::default()
        });
        let to = (&raw const kept).cast_mut().cast();
        // SAFETY: `kept` is there for longer than the call.
        #[allow(unsafe_code)]
        let done = unsafe { save(self.this.as_ptr(), store, to, 1 | 2, self.given.as_ptr()) };
        let kept = kept.into_inner().unwrap_or_else(PoisonError::into_inner);
        match (kept.failed, done) {
            (Some(why), _) => Err(why.into()),
            (None, 0) => Ok(kept.all),
            _ => Err("it does not say its state".into()),
        }
    }
    pub fn restore(&self, all: &[Property]) -> Result<()> {
        let restore = self.state().and_then(|s| s.restore);
        let restore = restore.ok_or("the plug-in takes back no state")?;
        let back = all.iter().map(|(key, kind, flags, bytes)| {
            let own = Memory::copy(bytes);
            (number_of(key), number_of(kind), *flags, bytes.len(), own)
        });
        let back = Back(back.collect());
        if back.0.iter().any(|p| p.0 == 0 || p.1 == 0) {
            return Err("there are too many names".into());
        }
        let from = (&raw const back).cast_mut().cast();
        let _stay = self.work.as_ref().map(|w| {
            w.audio.left.set(OFFLINE);
            Stay::new(w, In::Restore)
        });
        // SAFETY: `back` is there for longer than the call.
        #[allow(unsafe_code)]
        let done = unsafe { restore(self.this.as_ptr(), retrieve, from, 0, self.given.as_ptr()) };
        match done {
            0 => Ok(()),
            _ => Err("it does not take back its state".into()),
        }
    }
    /// Ends its work, which it may not be stopped ahead of. If that hangs, this helper has
    /// nothing more to do.
    pub fn retire(&self) {
        let Some(worker) = lock(&self.worker).take() else {
            return;
        };
        if let Some(work) = &self.work {
            work.ends.store(true, Release);
        }
        worker.thread().unpark();
        let until = Instant::now() + WAITS;
        while !worker.is_finished() {
            if Instant::now() >= until {
                eprintln!("brotools-plugin-helper: the work of the plug-in does not end");
                std::process::exit(1);
            }
            thread::sleep(Duration::from_millis(1));
        }
        let _ = worker.join();
    }
    /// The last that is called.
    pub fn end(&self) {
        call!(self, cleanup);
    }
}
