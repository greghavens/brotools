//! The few interfaces of LV2 that Bro Tools needs, written by hand after the published
//! ones, and safe functions around them. LV2 is under the ISC licence.
//!
//! All unsafe code for LV2 is in here. Nothing can prove that a plug-in keeps to its own
//! description, so all this runs only in the helper, a process of its own that has
//! nothing to lose.
use brotools_hosting::{
    Result,
    lv2::{FIXED, KEPT, OPTIONS, URID_MAP, URID_UNMAP, WORKER},
};
use std::{
    collections::VecDeque,
    ffi::{CStr, CString, c_char, c_void},
    marker::PhantomData,
    path::Path,
    ptr::{NonNull, null, null_mut},
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, PoisonError,
        atomic::{
            AtomicPtr, AtomicUsize,
            Ordering::{AcqRel, Acquire, Release},
        },
        mpsc::sync_channel,
    },
    thread::{self, ThreadId},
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
struct Choice {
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
fn number_of(name: &str) -> u32 {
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
        let int = number_of("http://lv2plug.in/ns/ext/atom#Int");
        let float = number_of("http://lv2plug.in/ns/ext/atom#Float");
        let choice = |key: &str, kind, value: *const c_void| Choice {
            context: 0,
            subject: 0,
            key: number_of(key),
            size: 4,
            kind,
            value,
        };
        let long = keep(block as i32).cast::<c_void>();
        let sizes = ["minBlockLength", "maxBlockLength", "nominalBlockLength"];
        let sizes = sizes.map(|s| format!("http://lv2plug.in/ns/ext/buf-size#{s}"));
        let mut choices = sizes
            .map(|s| choice(&s, int, long))
            .into_iter()
            .collect::<Vec<_>>();
        let key = "http://lv2plug.in/ns/ext/parameters#sampleRate";
        choices.push(choice(key, float, keep(rate as f32).cast()));
        // The last one is all zeros.
        choices.push(Choice {
            context: 0,
            subject: 0,
            key: 0,
            size: 0,
            kind: 0,
            value: null(),
        });
        let choices = keep(choices);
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
// SAFETY: it was leaked a moment ago, so it is there for good.
#[allow(unsafe_code)]
fn leaked(all: *const Vec<Choice>) -> *const c_void {
    unsafe { (*all).as_ptr().cast() }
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

/// Has something done on the main thread, behind all that it was given before.
pub type Main = Box<dyn Fn(Box<dyn FnOnce() + Send>) + Send + Sync>;
/// The most bytes of work and answers that may wait at once.
const WORK: usize = 16 << 20;
/// What a plug-in has done outside of its audio. It is always the main thread that does
/// it, so nothing else that belongs there happens meanwhile. For a file the audio waits
/// until it is done.
struct Work {
    plugin: AtomicPtr<c_void>,
    table: OnceLock<&'static WorkerInterface>,
    main: Main,
    /// Which thread that is.
    here: ThreadId,
    offline: bool,
    answers: Mutex<VecDeque<(usize, Memory)>>,
    /// Bytes that wait, on the way there and on the way back.
    waits: AtomicUsize,
}
/// What the plug-in is told of it.
const DONE: i32 = 0;
const FAILED: i32 = 1;
const FULL: i32 = 2;
impl Work {
    /// Whether there is room for so many more bytes, which then count.
    fn takes(&self, bytes: usize) -> bool {
        // Each costs something, also an empty one.
        let bytes = bytes + 64;
        let before = self.waits.fetch_add(bytes, AcqRel);
        let fits = before + bytes <= WORK;
        if !fits {
            self.gives(bytes - 64);
        }
        fits
    }
    fn gives(&self, bytes: usize) {
        self.waits.fetch_sub(bytes + 64, AcqRel);
    }
    fn work(&self, size: usize, data: &Memory) -> i32 {
        let plugin = self.plugin.load(Acquire);
        let work = self.table.get().and_then(|t| t.work);
        let done = match work.filter(|_| !plugin.is_null()) {
            None => FAILED,
            // SAFETY: only the main thread comes here, which ends the plug-in as well, and
            // this does not go away meanwhile.
            #[allow(unsafe_code)]
            Some(work) => unsafe {
                let own = (&raw const *self).cast_mut().cast();
                let data = data.0.as_ptr().cast::<c_void>().cast_const();
                work(plugin, respond, own, size as u32, data)
            },
        };
        self.gives(size);
        done
    }
}
// SAFETY: a plug-in calls these two with the handle that came with them, which is there for
// longer than the plug-in is, and with as many bytes as it says.
#[allow(unsafe_code)]
unsafe fn bytes(size: u32, data: *const c_void) -> Memory {
    match data.is_null() {
        true => Memory::new(size as usize),
        false => Memory::copy(unsafe { std::slice::from_raw_parts(data.cast(), size as usize) }),
    }
}
#[allow(unsafe_code)]
unsafe extern "C" fn respond(this: This, size: u32, data: *const c_void) -> i32 {
    let own = unsafe { &*this.cast_const().cast::<Work>() };
    if !own.takes(size as usize) {
        return FULL;
    }
    let data = unsafe { bytes(size, data) };
    lock(&own.answers).push_back((size as usize, data));
    DONE
}
#[allow(unsafe_code)]
unsafe extern "C" fn schedule(this: This, size: u32, data: *const c_void) -> i32 {
    let own = this.cast_const().cast::<Work>();
    // SAFETY: the handle is that of an `Arc`, which has one more owner from here on.
    let own = unsafe {
        Arc::increment_strong_count(own);
        Arc::from_raw(own)
    };
    if own.table.get().is_none() {
        return FAILED;
    }
    let size = size as usize;
    if !own.takes(size) {
        return FULL;
    }
    let data = unsafe { bytes(size as u32, data) };
    if thread::current().id() == own.here {
        return own.work(size, &data);
    }
    let (say, said) = sync_channel(1);
    let (work, offline) = (own.clone(), own.offline);
    (own.main)(Box::new(move || {
        let _ = say.send(work.work(size, &data));
    }));
    match offline {
        true => said.recv().unwrap_or(FAILED),
        false => DONE,
    }
}

/// A plug-in that was made. Whoever has it says when what is called, and ends it last.
pub struct Instance {
    found: Found,
    this: NonNull<c_void>,
    /// Ended by a null.
    given: Vec<*const Feature>,
    work: Arc<Work>,
    /// What the last of `given` leads to.
    _schedule: Box<(Feature, Schedule)>,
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
    /// On the main thread, which `main` leads to.
    pub fn make(
        found: Found,
        (rate, block): (u32, usize),
        bundle: &Path,
        main: Main,
        offline: bool,
    ) -> Result<Self> {
        let work = Arc::new(Work {
            plugin: AtomicPtr::default(),
            table: OnceLock::new(),
            main,
            here: thread::current().id(),
            offline,
            answers: Mutex::default(),
            waits: AtomicUsize::new(0),
        });
        let own = Schedule {
            own: Arc::as_ptr(&work).cast_mut().cast(),
            schedule,
        };
        static NAME: OnceLock<CString> = OnceLock::new();
        let uri = NAME.get_or_init(|| CString::new(WORKER).unwrap_or_default());
        let uri = uri.as_ptr();
        let mut own = Box::new((Feature { uri, data: null() }, own));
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
        let made = Self {
            found,
            this,
            given,
            work,
            _schedule: own,
            _own: PhantomData,
        };
        if let Some(table) = made.worker() {
            made.work.plugin.store(this.as_ptr(), Release);
            let _ = made.work.table.set(table);
        }
        Ok(made)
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
    pub fn run(&self, frames: usize) {
        self.answer();
        call!(self, run, frames as u32);
        self.answer();
        if let Some(end) = self.work.table.get().and_then(|t| t.end) {
            // SAFETY: the plug-in is there, and this is where LV2 wants it called.
            #[allow(unsafe_code)]
            unsafe {
                end(self.this.as_ptr());
            }
        }
    }
    /// Gives back what its work has answered by now.
    fn answer(&self) {
        let Some(response) = self.work.table.get().and_then(|t| t.response) else {
            return;
        };
        loop {
            let next = lock(&self.work.answers).pop_front();
            let Some((size, data)) = next else { break };
            self.work.gives(size);
            // SAFETY: the same, and the bytes are there for longer than the call.
            #[allow(unsafe_code)]
            unsafe {
                response(
                    self.this.as_ptr(),
                    size as u32,
                    data.0.as_ptr().cast::<c_void>().cast_const(),
                );
            }
        }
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
        // SAFETY: `back` is there for longer than the call.
        #[allow(unsafe_code)]
        let done = unsafe { restore(self.this.as_ptr(), retrieve, from, 0, self.given.as_ptr()) };
        match done {
            0 => Ok(()),
            _ => Err("it does not take back its state".into()),
        }
    }
    /// The last that is called.
    pub fn end(&self) {
        self.work.plugin.store(null_mut(), Release);
        call!(self, cleanup);
    }
}
