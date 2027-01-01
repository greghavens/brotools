//! The few interfaces of VST3 that Bro Tools needs, written by hand after the published
//! ones, and safe functions around them. VST3 is under the MIT licence since 3.8.
//!
//! All unsafe code for VST3 is in here. An object of VST3 is a pointer to a pointer to a
//! table of functions, which begins with the three of `Unknown`. `tables!` writes these
//! down. Nothing can prove that a plug-in keeps to them, so all this runs only in the
//! helper, a process of its own that has nothing to lose.
use brotools_hosting::wire::HandMove;
use std::{
    collections::{BTreeMap, HashMap},
    ffi::{CStr, CString, c_char, c_void},
    ops::Deref,
    path::Path,
    ptr::{NonNull, null, null_mut},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{
            AtomicBool, AtomicI32, AtomicU32, AtomicU64, AtomicUsize,
            Ordering::{self, Relaxed},
        },
    },
    time::{Duration, Instant},
};

pub type Iid = [u8; 16];
pub type This = *mut c_void;
type Failed = Box<dyn std::error::Error + Send + Sync>;

pub const OK: i32 = 0;
pub const NO: i32 = 1;
const WRONG: i32 = if cfg!(windows) {
    0x8007_0057_u32 as i32
} else {
    2
};
const NOT_THERE: i32 = if cfg!(windows) {
    0x8000_4001_u32 as i32
} else {
    3
};
const NO_INTERFACE: i32 = if cfg!(windows) {
    0x8000_4002_u32 as i32
} else {
    -1
};

/// Windows writes the first half of these the other way round.
pub const fn iid(all: [u32; 4]) -> Iid {
    let mut own = [0; 16];
    let mut n = 0;
    while n < 4 {
        let four = all[n].to_be_bytes();
        let mut m = 0;
        while m < 4 {
            own[place(n * 4 + m)] = four[m];
            m += 1;
        }
        n += 1;
    }
    own
}
const fn place(n: usize) -> usize {
    if cfg!(windows) && n < 8 {
        [3, 2, 1, 0, 5, 4, 7, 6][n]
    } else {
        n
    }
}
/// The same text on every system.
pub fn id_text(id: &Iid) -> String {
    (0..16).map(|n| format!("{:02X}", id[place(n)])).collect()
}
pub fn text_id(text: &str) -> Option<Iid> {
    let mut id = [0; 16];
    if text.len() != 32 || !text.is_ascii() {
        return None;
    }
    for n in 0..16 {
        id[place(n)] = u8::from_str_radix(&text[n * 2..n * 2 + 2], 16).ok()?;
    }
    Some(id)
}
const UNKNOWN: Iid = iid([0, 0, 0xC000_0000, 0x46]);

#[repr(C)]
pub struct Unknown {
    pub query: unsafe extern "system" fn(This, *const Iid, *mut This) -> i32,
    pub add: unsafe extern "system" fn(This) -> u32,
    pub release: unsafe extern "system" fn(This) -> u32,
}
/// # Safety
/// It is laid out as in C and begins with `Unknown`, and the id is that of an interface
/// with just these functions.
// SAFETY: whoever calls it passes on what a plug-in has given.
#[allow(unsafe_code)]
pub unsafe trait Table: 'static {
    const IID: Iid;
}
macro_rules! tables {
    ($($name:ident $a:literal $b:literal $c:literal $d:literal {
        $($f:ident($($t:ty),*) $(-> $r:ty)?;)*
    })*) => {$(
        #[repr(C)]
        pub struct $name {
            pub unknown: Unknown,
            $(pub $f: unsafe extern "system" fn(This $(, $t)*) $(-> $r)?,)*
        }
        // SAFETY: see the macro, and the published headers for the order.
        #[allow(unsafe_code)]
        unsafe impl Table for $name {
            const IID: Iid = iid([$a, $b, $c, $d]);
        }
    )*};
}
tables! {
    Factory 0x7A4D811C 0x52114A1F 0xAED9D2EE 0x0B43BF9F {
        about(*mut FactoryInfo) -> i32;
        count() -> i32;
        class(i32, *mut Class) -> i32;
        make(*const Iid, *const Iid, *mut This) -> i32;
    }
    Factory2 0x0007B650 0xF24B4C0B 0xA464EDB9 0xF00B2ABB {
        about(*mut FactoryInfo) -> i32;
        count() -> i32;
        class(i32, *mut Class) -> i32;
        make(*const Iid, *const Iid, *mut This) -> i32;
        class2(i32, *mut Class2) -> i32;
    }
    Factory3 0x4555A2AB 0xC1234E57 0x9B122910 0x36878931 {
        about(*mut FactoryInfo) -> i32;
        count() -> i32;
        class(i32, *mut Class) -> i32;
        make(*const Iid, *const Iid, *mut This) -> i32;
        class2(i32, *mut Class2) -> i32;
        class_wide(i32, This) -> i32;
        host(This) -> i32;
    }
    Component 0xE831FF31 0xF2D54301 0x928EBBEE 0x25697802 {
        begin(This) -> i32;
        end() -> i32;
        controller(*mut Iid) -> i32;
        io_mode(i32) -> i32;
        buses(i32, i32) -> i32;
        bus(i32, i32, i32, *mut Bus) -> i32;
        routing(This, This) -> i32;
        open_bus(i32, i32, i32, u8) -> i32;
        activate(u8) -> i32;
        load(This) -> i32;
        save(This) -> i32;
    }
    Processor 0x42043F99 0xB7DA453C 0xA569E79D 0x9AAEC33D {
        arrange(*mut u64, i32, *mut u64, i32) -> i32;
        arrangement(i32, i32, *mut u64) -> i32;
        can(i32) -> i32;
        latency() -> u32;
        setup(*mut Setup) -> i32;
        processing(u8) -> i32;
        process(*mut Data) -> i32;
        tail() -> u32;
    }
    Controller 0xDCD7BBE3 0x7742448D 0xA874AACC 0x979C759E {
        begin(This) -> i32;
        end() -> i32;
        hear(This) -> i32;
        load(This) -> i32;
        save(This) -> i32;
        count() -> i32;
        info(i32, *mut Info) -> i32;
        text(u32, f64, *mut u16) -> i32;
        parse(u32, *mut u16, *mut f64) -> i32;
        plain(u32, f64) -> f64;
        normal(u32, f64) -> f64;
        value(u32) -> f64;
        set(u32, f64) -> i32;
        handler(This) -> i32;
        view(*const c_char) -> This;
    }
    Point 0x70A4156F 0x6E6E4026 0x989148BF 0xAA60D8D1 {
        connect(This) -> i32;
        disconnect(This) -> i32;
        notify(This) -> i32;
    }
    HandlerTable 0x93A0BEA3 0x0BD045DB 0x8E890B0C 0xC1E46AC6 {
        begin(u32) -> i32;
        perform(u32, f64) -> i32;
        end(u32) -> i32;
        restart(i32) -> i32;
    }
    HostTable 0x58E595CC 0xDB2D4969 0x8B6AAF8C 0x36A664E5 {
        name(*mut u16) -> i32;
        make(*const Iid, *const Iid, *mut This) -> i32;
    }
    Look 0x5BC32507 0xD06049EA 0xA6151B52 0x2B755B29 {
        fits(*const c_char) -> i32;
        attach(This, *const c_char) -> i32;
        remove() -> i32;
        wheel(f32) -> i32;
        key_down(u16, i16, i16) -> i32;
        key_up(u16, i16, i16) -> i32;
        size(*mut Area) -> i32;
        resize(*mut Area) -> i32;
        focus(u8) -> i32;
        frame(This) -> i32;
        resizes() -> i32;
        check(*mut Area) -> i32;
    }
    Scaled 0x65ED9690 0x8AC44525 0x8AADEF7A 0x72EA703F {
        scale(f32) -> i32;
    }
    FrameTable 0x367FAF01 0xAFA94693 0x8D4DA2A0 0xED0882A3 {
        resize(This, *mut Area) -> i32;
    }
    LoopTable 0x18C35366 0x97764F1A 0x9C5B8385 0x7A871389 {
        add_file(This, i32) -> i32;
        remove_file(This) -> i32;
        add_timer(This, u64) -> i32;
        remove_timer(This) -> i32;
    }
    FileHandler 0x561E65C9 0x13A0496F 0x813A2C35 0x654D7983 {
        ready(i32);
    }
    TimerHandler 0x10BDD94F 0x41424774 0x821FAD8F 0xECA72CA9 {
        due();
    }
    StreamTable 0xC3BF6EA2 0x30994752 0x9B6BF990 0x1EE33E9B {
        read(This, i32, *mut i32) -> i32;
        write(This, i32, *mut i32) -> i32;
        seek(i64, i32, *mut i64) -> i32;
        tell(*mut i64) -> i32;
    }
    MessageTable 0x936F033B 0xC6C047DB 0xBB0882F8 0x13C1E613 {
        id() -> *const c_char;
        set_id(*const c_char);
        attributes() -> This;
    }
    AttributesTable 0x1E5F0AEB 0xCC7F4533 0xA2544011 0x38AD5EE4 {
        set_int(*const c_char, i64) -> i32;
        int(*const c_char, *mut i64) -> i32;
        set_float(*const c_char, f64) -> i32;
        float(*const c_char, *mut f64) -> i32;
        set_text(*const c_char, *const u16) -> i32;
        text(*const c_char, *mut u16, u32) -> i32;
        set_bytes(*const c_char, *const u8, u32) -> i32;
        bytes(*const c_char, *mut *const u8, *mut u32) -> i32;
    }
    ChangesTable 0xA4779663 0x0BB64A56 0xB44384A8 0x466FEB9D {
        count() -> i32;
        queue(i32) -> This;
        add(*const u32, *mut i32) -> This;
    }
    // Which control a controller of MIDI moves.
    Mapping 0xDF0FF9F7 0x49B74669 0xB63AB732 0x7ADBF5E5 {
        control(i32, i16, i16, *mut u32) -> i32;
    }
    // Which part of a plug-in plays which channel.
    Units 0x3D4BD6B5 0x913A4FD2 0xA886E768 0xA5EB92C1 {
        count() -> i32;
        unit(i32, This) -> i32;
        lists() -> i32;
        list(i32, This) -> i32;
        name(i32, i32, *mut u16) -> i32;
        about(i32, i32, *const c_char, *mut u16) -> i32;
        pitched(i32, i32) -> i32;
        pitch(i32, i32, i16, *mut u16) -> i32;
        selected() -> i32;
        select(i32) -> i32;
        by_bus(i32, i32, i32, i32, *mut i32) -> i32;
        set_data(i32, i32, This) -> i32;
    }
    EventsTable 0x3A2C4214 0x346349FE 0xB2C4F397 0xB9695A44 {
        count() -> i32;
        event(i32, *mut Event) -> i32;
        add(*mut Event) -> i32;
    }
    QueueTable 0x01263A18 0xED074F6F 0x98C9D356 0x4686F9BA {
        id() -> u32;
        count() -> i32;
        point(i32, *mut i32, *mut f64) -> i32;
        add(i32, f64, *mut i32) -> i32;
    }
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct FactoryInfo {
    pub vendor: [u8; 64],
    pub url: [u8; 256],
    pub email: [u8; 128],
    pub flags: i32,
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Class {
    pub id: Iid,
    pub many: i32,
    pub category: [u8; 32],
    pub name: [u8; 64],
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Class2 {
    pub class: Class,
    pub flags: u32,
    pub kinds: [u8; 128],
    pub vendor: [u8; 64],
    pub version: [u8; 64],
    pub sdk: [u8; 64],
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Bus {
    pub media: i32,
    pub way: i32,
    pub channels: i32,
    pub name: [u16; 128],
    pub kind: i32,
    pub flags: u32,
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Info {
    pub id: u32,
    pub title: [u16; 128],
    pub short: [u16; 128],
    pub units: [u16; 128],
    pub steps: i32,
    pub start: f64,
    pub unit: i32,
    pub flags: i32,
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Setup {
    pub mode: i32,
    pub sample: i32,
    pub most: i32,
    pub rate: f64,
}
/// From the left and the top to the right and the bottom.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Area {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}
impl Area {
    pub fn of((wide, high): (u32, u32)) -> Self {
        Self {
            right: wide as i32,
            bottom: high as i32,
            ..Self::default()
        }
    }
    pub fn size(&self) -> (u32, u32) {
        let long = |a: i32, b: i32| u32::try_from(b.saturating_sub(a)).unwrap_or(0);
        (long(self.left, self.right), long(self.top, self.bottom))
    }
}
/// One of an event list. What it says begins at a place of eight bytes, as it can have
/// pointers.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Event {
    pub bus: i32,
    pub at: i32,
    pub quarter: f64,
    pub flags: u16,
    pub kind: u16,
    pub none: u32,
    pub body: [u32; 6],
}
impl Event {
    /// Kinds of them.
    pub const ON: u16 = 0;
    pub const OFF: u16 = 1;
    pub const TOUCH: u16 = 3;
    /// As its channel and its key lie there.
    pub fn of(channel: u8, key: u8) -> u32 {
        let ([a, b], [c, d]) = (
            u16::from(channel).to_ne_bytes(),
            u16::from(key).to_ne_bytes(),
        );
        u32::from_ne_bytes([a, b, c, d])
    }
}
#[repr(C)]
pub struct Channels {
    pub count: i32,
    pub silent: u64,
    pub all: *mut *mut f32,
}
#[repr(C)]
pub struct Data {
    pub mode: i32,
    pub sample: i32,
    pub frames: i32,
    pub counts: [i32; 2],
    pub buses: [*mut Channels; 2],
    pub changes: [This; 2],
    pub events: [This; 2],
    pub context: *mut Context,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Context {
    pub state: u32,
    pub rate: f64,
    pub frame: i64,
    pub system: i64,
    pub running: i64,
    pub music: [f64; 4],
    pub tempo: f64,
    pub meter: [i32; 2],
    pub chord: [u8; 4],
    pub smpte: i32,
    pub frames: [u32; 2],
    pub clock: i32,
}
/// All numbers and texts, for which nothing at all is sound.
trait Zero: Copy {
    #[allow(unsafe_code)]
    fn zero() -> Self {
        // SAFETY: only the types below have it, which are numbers through and through.
        unsafe { std::mem::zeroed() }
    }
}
impl Zero for FactoryInfo {}
impl Zero for Class {}
impl Zero for Class2 {}
impl Zero for Bus {}
impl Zero for Info {}

/// An object of a plug-in, let go of when this is dropped.
pub struct Ptr<T: Table>(NonNull<*const T>);
// SAFETY: counting is safe from any thread by the rules of VST3, and which thread may call
// what is kept by `vst3.rs`.
#[allow(unsafe_code)]
unsafe impl<T: Table> Send for Ptr<T> {}
// SAFETY: the same.
#[allow(unsafe_code)]
unsafe impl<T: Table> Sync for Ptr<T> {}
macro_rules! call {
    ($own:expr, $f:ident $(, $a:expr)*) => {{
        let this = $own.0.as_ptr();
        // SAFETY: the object lives as long as its `Ptr`, and its table is of this kind,
        // as the plug-in said when it was asked for that id. What is passed is alive for
        // the call.
        #[allow(unsafe_code)]
        let done = unsafe { ((**this).$f)(this.cast() $(, $a)*) };
        done
    }};
}
impl<T: Table> Ptr<T> {
    /// Takes what somebody has counted for whoever gets it.
    ///
    /// # Safety
    /// It is null or an object with this table.
    // SAFETY: whoever calls it passes on what a plug-in has given.
    #[allow(unsafe_code)]
    unsafe fn taken(this: This) -> Option<Self> {
        NonNull::new(this.cast()).map(Self)
    }
    /// The same where the plug-in keeps its own count.
    ///
    /// # Safety
    /// As for `taken`.
    // SAFETY: the same.
    #[allow(unsafe_code)]
    unsafe fn shared(this: This) -> Option<Self> {
        let own = unsafe { Self::taken(this) }?;
        unsafe { (own.unknown().add)(this) };
        Some(own)
    }
    #[allow(unsafe_code)]
    fn unknown(&self) -> &Unknown {
        // SAFETY: every table begins with this one, see `Table`.
        unsafe { &*(*self.0.as_ptr()).cast::<Unknown>() }
    }
    pub fn this(&self) -> This {
        self.0.as_ptr().cast()
    }
    #[allow(unsafe_code)]
    pub fn query<U: Table>(&self) -> Option<Ptr<U>> {
        let mut there = null_mut();
        // SAFETY: as in `call!`. What comes back has the table that was asked for.
        unsafe {
            let done = (self.unknown().query)(self.this(), &U::IID, &mut there);
            Ptr::taken(there).filter(|_| done == OK)
        }
    }
}
impl<T: Table> Drop for Ptr<T> {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: this is the one count that it took.
        unsafe { (self.unknown().release)(self.this()) };
    }
}
/// The text up to its end, if it has one.
fn plain(all: &[u8]) -> String {
    let own = all.split(|b| *b == 0).next().unwrap_or_default();
    String::from_utf8_lossy(own).into_owned()
}
pub fn wide(all: &[u16]) -> String {
    let own = all.split(|b| *b == 0).next().unwrap_or_default();
    String::from_utf16_lossy(own)
}
/// What a file says of one of its classes.
pub struct About {
    pub id: Iid,
    pub category: String,
    pub name: String,
    pub vendor: String,
    pub version: String,
    pub kinds: String,
}
impl Ptr<Factory> {
    pub fn classes(&self, most: usize) -> Vec<About> {
        let mut maker = FactoryInfo::zero();
        let maker = match call!(self, about, &mut maker) {
            OK => plain(&maker.vendor),
            _ => String::new(),
        };
        let more = self.query::<Factory2>();
        let count = call!(self, count).clamp(0, most as i32);
        let class = |n| {
            let mut own = Class2::zero();
            if more
                .as_ref()
                .is_none_or(|m| call!(m, class2, n, &mut own) != OK)
            {
                own = Class2::zero();
                if call!(self, class, n, &mut own.class) != OK {
                    return None;
                }
            }
            let vendor = Some(plain(&own.vendor)).filter(|v| !v.is_empty());
            Some(About {
                id: own.class.id,
                category: plain(&own.class.category),
                name: plain(&own.class.name),
                vendor: vendor.unwrap_or_else(|| maker.clone()),
                version: plain(&own.version),
                kinds: plain(&own.kinds),
            })
        };
        (0..count).filter_map(class).collect()
    }
    pub fn greet(&self, host: &Ours<Host>) {
        if let Some(own) = self.query::<Factory3>() {
            call!(own, host, host.this());
        }
    }
    #[allow(unsafe_code)]
    pub fn make<T: Table>(&self, id: &Iid) -> Option<Ptr<T>> {
        let mut there = null_mut();
        let done = call!(self, make, id, &T::IID, &mut there);
        // SAFETY: it has the table that was asked for.
        unsafe { Ptr::taken(there) }.filter(|_| done == OK)
    }
}
pub const INPUT: i32 = 0;
pub const OUTPUT: i32 = 1;
impl Ptr<Component> {
    pub fn begin(&self, host: &Ours<Host>) -> bool {
        call!(self, begin, host.this()) == OK
    }
    pub fn end(&self) {
        call!(self, end);
    }
    pub fn controller(&self) -> Option<Iid> {
        let mut id = [0; 16];
        (call!(self, controller, &mut id) == OK && id != [0; 16]).then_some(id)
    }
    /// Whether it has an input for notes, which is opened or shut by this.
    pub fn notes(&self, on: bool) -> bool {
        call!(self, buses, 1, INPUT) > 0 && call!(self, open_bus, 1, INPUT, 0, on.into()) == OK
    }
    /// Those for audio.
    pub fn buses(&self, way: i32) -> i32 {
        call!(self, buses, 0, way)
    }
    pub fn bus(&self, way: i32, n: i32) -> Option<Bus> {
        let mut bus = Bus::zero();
        (call!(self, bus, 0, way, n, &mut bus) == OK).then_some(bus)
    }
    pub fn open_bus(&self, way: i32, n: i32, on: bool) -> bool {
        call!(self, open_bus, 0, way, n, on.into()) == OK
    }
    pub fn activate(&self, on: bool) -> bool {
        matches!(call!(self, activate, on.into()), OK | NOT_THERE)
    }
    pub fn load(&self, from: &Ours<Stream>) -> bool {
        call!(self, load, from.this()) == OK
    }
    /// Also whether it said that this has failed, which can mean that it has none.
    pub fn save(&self, most: usize) -> Result<(Option<Vec<u8>>, bool), Failed> {
        let to = Stream::of(&[], most);
        let answer = call!(self, save, to.this());
        Ok((to.said(answer)?, answer == NO))
    }
}
impl Ptr<Processor> {
    pub fn arrange(&self, all: &mut [Vec<u64>; 2]) -> bool {
        let [i, o] = all;
        let counts = [i.len() as i32, o.len() as i32];
        call!(
            self,
            arrange,
            i.as_mut_ptr(),
            counts[0],
            o.as_mut_ptr(),
            counts[1]
        ) == OK
    }
    pub fn arrangement(&self, way: i32, n: i32) -> Option<u64> {
        let mut own = 0;
        (call!(self, arrangement, way, n, &mut own) == OK).then_some(own)
    }
    /// For samples of 32 bits, a file never.
    pub fn setup(&self, rate: f64, most: usize) -> bool {
        let mut setup = Setup {
            mode: 0,
            sample: 0,
            most: most as i32,
            rate,
        };
        call!(self, can, 0) == OK && call!(self, setup, &mut setup) == OK
    }
    pub fn latency(&self) -> u32 {
        call!(self, latency)
    }
    pub fn tail(&self) -> u32 {
        call!(self, tail)
    }
    /// Many do not care, so what it answers does not count.
    pub fn processing(&self, on: bool) {
        call!(self, processing, on.into());
    }
    /// So many frames from this one of the buses on. Zero only pass on the changes.
    pub fn process(
        &self,
        (from, frames): (usize, usize),
        buses: [&mut Buses; 2],
        changes: [&Ours<Changes>; 2],
        events: [&Ours<Events>; 2],
        context: &mut Context,
    ) -> bool {
        let [i, o] = buses;
        assert!(from + frames <= i.frames.min(o.frames));
        let mut data = Data {
            mode: 0,
            sample: 0,
            frames: frames as i32,
            counts: [i.table.len() as i32, o.table.len() as i32],
            buses: [i.table(from), o.table(from)],
            changes: changes.map(Ours::this),
            events: events.map(Ours::this),
            context,
        };
        call!(self, process, &mut data) == OK
    }
}
impl Ptr<Mapping> {
    /// The control that this controller of this channel moves. Behind those of MIDI come the
    /// pressure of the channel and its bend.
    pub fn control(&self, channel: i16, controller: i16) -> Option<u32> {
        let mut id = 0;
        (call!(self, control, 0, channel, controller, &mut id) == OK).then_some(id)
    }
}
impl Ptr<Units> {
    /// The unit that this channel of its first input for notes plays.
    pub fn of(&self, channel: i32) -> Option<i32> {
        let mut unit = 0;
        (call!(self, by_bus, 1, INPUT, 0, channel, &mut unit) == OK).then_some(unit)
    }
}
impl Ptr<Controller> {
    pub fn begin(&self, host: &Ours<Host>) -> bool {
        call!(self, begin, host.this()) == OK
    }
    pub fn end(&self) {
        call!(self, end);
    }
    /// Where the component stands. Not every one wants to know.
    pub fn hear(&self, from: &Ours<Stream>) -> bool {
        matches!(call!(self, hear, from.this()), OK | NOT_THERE)
    }
    pub fn load(&self, from: &Ours<Stream>) -> bool {
        call!(self, load, from.this()) == OK
    }
    pub fn save(&self, most: usize) -> Result<Option<Vec<u8>>, Failed> {
        let to = Stream::of(&[], most);
        to.said(call!(self, save, to.this()))
    }
    pub fn count(&self) -> i32 {
        call!(self, count)
    }
    pub fn info(&self, n: i32) -> Option<Info> {
        let mut info = Info::zero();
        (call!(self, info, n, &mut info) == OK).then_some(info)
    }
    pub fn value(&self, id: u32) -> f64 {
        call!(self, value, id)
    }
    pub fn set(&self, id: u32, value: f64) {
        call!(self, set, id, value);
    }
    /// What a control shows there, from 0 to 1.
    pub fn reads(&self, id: u32, value: f64) -> Option<String> {
        let mut own = [0u16; 128];
        let done = call!(self, text, id, value, own.as_mut_ptr());
        own[127] = 0;
        (done == OK)
            .then(|| wide(&own))
            .filter(|t| !t.trim().is_empty())
    }
    pub fn handler(&self, own: Option<&Ours<Handler>>) {
        call!(self, handler, own.map_or(null_mut(), Ours::this));
    }
}
/// What a window is called here.
const PLATFORM: &CStr = if cfg!(windows) {
    c"HWND"
} else if cfg!(target_os = "macos") {
    c"NSView"
} else {
    c"X11EmbedWindowID"
};
impl Ptr<Controller> {
    /// The window of the plug-in, if it has one for this system.
    #[allow(unsafe_code)]
    pub fn look(&self) -> Option<Ptr<Look>> {
        let there = call!(self, view, c"editor".as_ptr());
        // SAFETY: it is null or a view, by the rules of VST3, and counted for us.
        let own = unsafe { Ptr::<Look>::taken(there) }?;
        (call!(own, fits, PLATFORM.as_ptr()) == OK).then_some(own)
    }
}
impl Ptr<Look> {
    pub fn size(&self) -> Option<(u32, u32)> {
        let mut area = Area::default();
        (call!(self, size, &mut area) == OK).then(|| area.size())
    }
    pub fn scale(&self, by: f32) {
        if let Some(own) = self.query::<Scaled>() {
            call!(own, scale, by);
        }
    }
    pub fn frame(&self, frame: Option<&Ours<Sill>>) {
        call!(self, frame, frame.map_or(null_mut(), Ours::this));
    }
    /// The window has to be there until `remove`.
    pub fn attach(&self, window: u64) -> bool {
        let window = window as usize as This;
        call!(self, attach, window, PLATFORM.as_ptr()) == OK
    }
    pub fn remove(&self) {
        call!(self, remove);
    }
    pub fn resizes(&self) -> bool {
        call!(self, resizes) == OK
    }
    /// The size nearest to this one that it can have.
    pub fn check(&self, size: (u32, u32)) -> (u32, u32) {
        let mut area = Area::of(size);
        call!(self, check, &mut area);
        area.size()
    }
    /// Returns whether it takes that.
    pub fn resize(&self, size: (u32, u32)) -> bool {
        call!(self, resize, &mut Area::of(size)) == OK
    }
}
/// One that is called for a file. Whoever has found it lets go of the lock before the plug-in
/// is called in any way, also for its count.
struct Watched<T: Table> {
    number: u64,
    own: Arc<Ptr<T>>,
}
/// The timers and files of the window of a plug-in, which it wants to be called for.
#[derive(Default)]
pub struct Loop {
    last: AtomicU64,
    files: Mutex<Vec<(Watched<FileHandler>, i32)>>,
    timers: Mutex<Vec<(Watched<TimerHandler>, Duration, Instant)>>,
}
/// More make no sense.
const CHORES: usize = 256;
// Only Linux has windows that ask for it.
#[cfg_attr(not(unix), allow(dead_code))]
impl Loop {
    /// Each with its number.
    pub fn files(&self) -> Vec<(u64, i32)> {
        let all = lock(&self.files);
        all.iter().map(|f| (f.0.number, f.1)).collect()
    }
    /// Calls it for these files, and for the timers that are due. Any call can take another
    /// one back, so each is looked up once more right before it.
    pub fn turn(&self, ready: &[u64]) {
        for number in ready {
            let own = {
                let all = lock(&self.files);
                let own = all.iter().find(|f| f.0.number == *number);
                own.map(|f| (f.0.own.clone(), f.1))
            };
            if let Some((own, file)) = own {
                call!(own, ready, file);
            }
        }
        let now = Instant::now();
        let due = {
            let all = lock(&self.timers);
            let due = all.iter().filter(|t| t.2 <= now);
            due.map(|t| t.0.number).collect::<Vec<_>>()
        };
        for number in due {
            let own = {
                let mut all = lock(&self.timers);
                let own = all.iter_mut().find(|t| t.0.number == number);
                own.map(|t| {
                    t.2 = now + t.1;
                    t.0.own.clone()
                })
            };
            if let Some(own) = own {
                call!(own, due);
            }
        }
    }
    pub fn clear(&self) {
        let files = std::mem::take(&mut *lock(&self.files));
        let timers = std::mem::take(&mut *lock(&self.timers));
        drop((files, timers));
    }
    fn watched<T: Table>(&self, own: Ptr<T>) -> Watched<T> {
        Watched {
            number: self.last.fetch_add(1, Relaxed) + 1,
            own: Arc::new(own),
        }
    }
}
/// Puts it there if there is room. If not it goes once the lock has.
fn join<T>(to: &Mutex<Vec<T>>, one: T) -> i32 {
    let mut all = lock(to);
    if all.len() < CHORES {
        all.push(one);
        return OK;
    }
    drop(all);
    drop(one);
    WRONG
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn add_file(this: This, to: This, file: i32) -> i32 {
    let own = unsafe { own::<Loop>(this) };
    match unsafe { Ptr::shared(to) } {
        Some(to) => join(&own.files, (own.watched(to), file)),
        None => WRONG,
    }
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn remove_file(this: This, to: This) -> i32 {
    let own = unsafe { own::<Loop>(this) };
    let gone = {
        let mut all = lock(&own.files);
        let gone = all.extract_if(.., |f| f.0.own.this() == to);
        gone.collect::<Vec<_>>()
    };
    if gone.is_empty() { WRONG } else { OK }
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn add_timer(this: This, to: This, every: u64) -> i32 {
    let own = unsafe { own::<Loop>(this) };
    let every = Duration::from_millis(every.clamp(5, 3_600_000));
    match unsafe { Ptr::shared(to) } {
        Some(to) => join(
            &own.timers,
            (own.watched(to), every, Instant::now() + every),
        ),
        None => WRONG,
    }
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn remove_timer(this: This, to: This) -> i32 {
    let own = unsafe { own::<Loop>(this) };
    let gone = {
        let mut all = lock(&own.timers);
        let gone = all.extract_if(.., |t| t.0.own.this() == to);
        gone.collect::<Vec<_>>()
    };
    if gone.is_empty() { WRONG } else { OK }
}
impl Give for Loop {
    type Table = LoopTable;
    const TABLE: &'static LoopTable = &LoopTable {
        unknown: unknown::<Self>(),
        add_file,
        remove_file,
        add_timer,
        remove_timer,
    };
}
/// What the window of a plug-in stands in.
#[derive(Default)]
pub struct Sill {
    pub wanted: Mutex<Option<(u32, u32)>>,
    pub chores: Option<Ours<Loop>>,
}
impl Sill {
    pub fn take(&self) -> Option<(u32, u32)> {
        lock(&self.wanted).take()
    }
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn sill_resize(this: This, _: This, to: *mut Area) -> i32 {
    if to.is_null() {
        return WRONG;
    }
    let size = unsafe { (*to).size() };
    *lock(unsafe { &own::<Sill>(this).wanted }) = Some(size);
    OK
}
impl Give for Sill {
    type Table = FrameTable;
    const TABLE: &'static FrameTable = &FrameTable {
        unknown: unknown::<Self>(),
        resize: sill_resize,
    };
    fn other(&self, id: &Iid) -> Option<This> {
        // Only Linux has no such thing of its own.
        let own = self.chores.as_ref().filter(|_| *id == LoopTable::IID)?;
        let own = own.clone();
        let this = own.this();
        std::mem::forget(own);
        Some(this)
    }
}
impl Ptr<Point> {
    pub fn connect(&self, other: &Self) {
        call!(self, connect, other.this());
    }
    pub fn disconnect(&self, other: &Self) {
        call!(self, disconnect, other.this());
    }
}
/// The samples of every bus of one side, and what a plug-in finds them by.
pub struct Buses {
    frames: usize,
    pub all: Vec<Vec<Box<[f32]>>>,
    places: Vec<Vec<*mut f32>>,
    table: Vec<Channels>,
}
// SAFETY: its pointers lead only to its own samples.
#[allow(unsafe_code)]
unsafe impl Send for Buses {}
impl Buses {
    pub fn new(channels: &[usize], frames: usize) -> Self {
        let bus = |n: &usize| vec![vec![0.; frames].into_boxed_slice(); *n];
        let mut own = Self {
            frames,
            all: channels.iter().map(bus).collect(),
            places: channels.iter().map(|n| vec![null_mut(); *n]).collect(),
            table: vec![],
        };
        own.table = channels.iter().map(|_| own.none()).collect();
        own
    }
    fn none(&self) -> Channels {
        Channels {
            count: 0,
            silent: 0,
            all: null_mut(),
        }
    }
    /// All of it from this frame on and anew, as a plug-in may write into it.
    fn table(&mut self, from: usize) -> *mut Channels {
        let all = self.all.iter_mut().zip(&mut self.places);
        for ((bus, places), own) in all.zip(&mut self.table) {
            for (samples, place) in bus.iter_mut().zip(&mut *places) {
                *place = samples[from..].as_mut_ptr();
            }
            (own.count, own.silent) = (places.len() as i32, 0);
            own.all = places.as_mut_ptr();
        }
        self.table.as_mut_ptr()
    }
}

/// What Bro Tools gives to plug-ins.
pub trait Give: Send + Sync + Sized + 'static {
    type Table: Table;
    const TABLE: &'static Self::Table;
    /// Another interface of the same object, counted for whoever asks.
    fn other(&self, _id: &Iid) -> Option<This> {
        None
    }
}
#[repr(C)]
pub struct Object<G: Give> {
    table: &'static G::Table,
    count: AtomicU32,
    own: G,
}
/// One of them, which goes once nobody has it.
pub struct Ours<G: Give>(NonNull<Object<G>>);
// SAFETY: it is counted with atomics, and `Give` is both.
#[allow(unsafe_code)]
unsafe impl<G: Give> Send for Ours<G> {}
// SAFETY: the same.
#[allow(unsafe_code)]
unsafe impl<G: Give> Sync for Ours<G> {}
impl<G: Give> Ours<G> {
    pub fn new(own: G) -> Self {
        let own = Box::new(Object {
            table: G::TABLE,
            count: AtomicU32::new(1),
            own,
        });
        Self(NonNull::from(Box::leak(own)))
    }
    pub fn this(&self) -> This {
        self.0.as_ptr().cast()
    }
}
impl<G: Give> Clone for Ours<G> {
    #[allow(unsafe_code)]
    fn clone(&self) -> Self {
        // SAFETY: it lives as long as anybody has it, as this does.
        unsafe { add::<G>(self.this()) };
        Self(self.0)
    }
}
impl<G: Give> Drop for Ours<G> {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: this is the one count that it has.
        unsafe { release::<G>(self.this()) };
    }
}
impl<G: Give> Deref for Ours<G> {
    type Target = G;
    #[allow(unsafe_code)]
    fn deref(&self) -> &G {
        // SAFETY: it lives as long as anybody has it, and is never changed.
        unsafe { &self.0.as_ref().own }
    }
}
pub const fn unknown<G: Give>() -> Unknown {
    Unknown {
        query: query::<G>,
        add: add::<G>,
        release: release::<G>,
    }
}
/// What is behind a pointer to one of ours.
///
/// # Safety
/// It came from `Ours::this` of the same kind, and somebody still has it.
#[allow(unsafe_code)]
pub unsafe fn own<'a, G: Give>(this: This) -> &'a G {
    // SAFETY: as said above.
    unsafe { &(*this.cast::<Object<G>>()).own }
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn query<G: Give>(this: This, id: *const Iid, to: *mut This) -> i32 {
    unsafe {
        if id.is_null() || to.is_null() {
            return WRONG;
        }
        let there = match *id {
            id if id == UNKNOWN || id == G::Table::IID => {
                add::<G>(this);
                Some(this)
            }
            id => own::<G>(this).other(&id),
        };
        *to = there.unwrap_or(null_mut());
        there.map_or(NO_INTERFACE, |_| OK)
    }
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn add<G: Give>(this: This) -> u32 {
    unsafe {
        let count = &(*this.cast::<Object<G>>()).count;
        count.fetch_add(1, Ordering::Relaxed) + 1
    }
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn release<G: Give>(this: This) -> u32 {
    unsafe {
        let own = this.cast::<Object<G>>();
        let left = (*own).count.fetch_sub(1, Ordering::AcqRel) - 1;
        if left == 0 {
            drop(Box::from_raw(own));
        }
        left
    }
}
fn lock<T>(own: &Mutex<T>) -> MutexGuard<'_, T> {
    own.lock().unwrap_or_else(PoisonError::into_inner)
}
/// Writes there, if there is a place.
// SAFETY: whoever calls it passes on what a plug-in has given.
#[allow(unsafe_code)]
unsafe fn put<T>(to: *mut T, what: T) {
    if !to.is_null() {
        unsafe { to.write(what) }
    }
}

/// What a controller tells Bro Tools.
#[derive(Default)]
pub struct Handler {
    /// What a hand does with controls in its window, from 0 to 1.
    moved: Mutex<Vec<HandMove>>,
    /// Whether there are any, for a look without the lock.
    any: AtomicBool,
    /// What it wants to be read again, by its bits.
    pub again: AtomicU32,
}
impl Handler {
    pub fn take(&self) -> Vec<HandMove> {
        match self.any.swap(false, Ordering::Acquire) {
            true => std::mem::take(&mut lock(&self.moved)),
            false => vec![],
        }
    }
    fn note(&self, hand: HandMove) -> i32 {
        lock(&self.moved).push(hand);
        self.any.store(true, Ordering::Release);
        OK
    }
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn hand_on(this: This, id: u32) -> i32 {
    unsafe { own::<Handler>(this) }.note(HandMove::On(id))
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn hand_off(this: This, id: u32) -> i32 {
    unsafe { own::<Handler>(this) }.note(HandMove::Off(id))
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn perform(this: This, id: u32, value: f64) -> i32 {
    unsafe { own::<Handler>(this) }.note(HandMove::To(id, value))
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn restart(this: This, flags: i32) -> i32 {
    let again = unsafe { &own::<Handler>(this).again };
    again.fetch_or(flags as u32, Ordering::Relaxed);
    OK
}
impl Give for Handler {
    type Table = HandlerTable;
    const TABLE: &'static HandlerTable = &HandlerTable {
        unknown: unknown::<Self>(),
        begin: hand_on,
        perform,
        end: hand_off,
        restart,
    };
}

/// Bro Tools itself. It makes the messages that the two halves of a plug-in exchange.
pub struct Host;
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn host_name(_: This, to: *mut u16) -> i32 {
    if to.is_null() {
        return WRONG;
    }
    for (n, x) in "Bro Tools\0".encode_utf16().enumerate() {
        unsafe { to.add(n).write(x) };
    }
    OK
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn host_make(
    _: This,
    class: *const Iid,
    id: *const Iid,
    to: *mut This,
) -> i32 {
    if class.is_null() || to.is_null() {
        return WRONG;
    }
    unsafe {
        to.write(null_mut());
        // Each only as what was asked for, or not at all.
        match *class {
            MessageTable::IID => {
                let made = Ours::new(Message::default());
                query::<Message>(made.this(), id, to)
            }
            AttributesTable::IID => {
                let made = Ours::new(Attributes::default());
                query::<Attributes>(made.this(), id, to)
            }
            _ => NO_INTERFACE,
        }
    }
}
impl Give for Host {
    type Table = HostTable;
    const TABLE: &'static HostTable = &HostTable {
        unknown: unknown::<Self>(),
        name: host_name,
        make: host_make,
    };
}
pub struct Message {
    id: Mutex<CString>,
    all: Ours<Attributes>,
}
impl Default for Message {
    fn default() -> Self {
        Self {
            id: Mutex::default(),
            all: Ours::new(Attributes::default()),
        }
    }
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn message_id(this: This) -> *const c_char {
    // It stays until another is set, as the interface says.
    lock(unsafe { &own::<Message>(this).id }).as_ptr()
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn set_message_id(this: This, id: *const c_char) {
    if let Some(id) = unsafe { key(id) } {
        *lock(unsafe { &own::<Message>(this).id }) = id;
    }
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn message_attributes(this: This) -> This {
    unsafe { own::<Message>(this) }.all.this()
}
impl Give for Message {
    type Table = MessageTable;
    const TABLE: &'static MessageTable = &MessageTable {
        unknown: unknown::<Self>(),
        id: message_id,
        set_id: set_message_id,
        attributes: message_attributes,
    };
}
enum Value {
    Int(i64),
    Float(f64),
    Text(Vec<u16>),
    Bytes(Box<[u8]>),
}
#[derive(Default)]
pub struct Attributes(Mutex<BTreeMap<CString, Value>>);
// SAFETY: whoever calls it passes on what a plug-in has given.
#[allow(unsafe_code)]
unsafe fn key(id: *const c_char) -> Option<CString> {
    (!id.is_null()).then(|| unsafe { CStr::from_ptr(id) }.to_owned())
}
// SAFETY: whoever calls it passes on what a plug-in has given.
#[allow(unsafe_code)]
unsafe fn note(this: This, id: *const c_char, value: Value) -> i32 {
    let Some(id) = (unsafe { key(id) }) else {
        return WRONG;
    };
    lock(unsafe { &own::<Attributes>(this).0 }).insert(id, value);
    OK
}
// SAFETY: whoever calls it passes on what a plug-in has given.
#[allow(unsafe_code)]
unsafe fn read(this: This, id: *const c_char, take: impl FnOnce(&Value) -> bool) -> i32 {
    let Some(id) = (unsafe { key(id) }) else {
        return WRONG;
    };
    let all = lock(unsafe { &own::<Attributes>(this).0 });
    match all.get(&id).is_some_and(take) {
        true => OK,
        false => NO,
    }
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn set_int(this: This, id: *const c_char, x: i64) -> i32 {
    unsafe { note(this, id, Value::Int(x)) }
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn int(this: This, id: *const c_char, to: *mut i64) -> i32 {
    let take = |v: &Value| match v {
        Value::Int(x) => {
            unsafe { put(to, *x) };
            true
        }
        _ => false,
    };
    unsafe { read(this, id, take) }
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn set_float(this: This, id: *const c_char, x: f64) -> i32 {
    unsafe { note(this, id, Value::Float(x)) }
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn float(this: This, id: *const c_char, to: *mut f64) -> i32 {
    let take = |v: &Value| match v {
        Value::Float(x) => {
            unsafe { put(to, *x) };
            true
        }
        _ => false,
    };
    unsafe { read(this, id, take) }
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn set_text(this: This, id: *const c_char, x: *const u16) -> i32 {
    if x.is_null() {
        return WRONG;
    }
    let mut all = vec![];
    loop {
        let next = unsafe { *x.add(all.len()) };
        all.push(next);
        if next == 0 {
            return unsafe { note(this, id, Value::Text(all)) };
        }
    }
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn text(this: This, id: *const c_char, to: *mut u16, bytes: u32) -> i32 {
    let room = bytes as usize / 2;
    let take = |v: &Value| match v {
        Value::Text(x) if room > 0 && !to.is_null() => {
            let long = x.len().min(room);
            unsafe {
                std::ptr::copy_nonoverlapping(x.as_ptr(), to, long);
                to.add(long - 1).write(0);
            }
            true
        }
        _ => false,
    };
    unsafe { read(this, id, take) }
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn set_bytes(this: This, id: *const c_char, x: *const u8, long: u32) -> i32 {
    let own = match long {
        0 => &[],
        _ if x.is_null() => return WRONG,
        n => unsafe { std::slice::from_raw_parts(x, n as usize) },
    };
    unsafe { note(this, id, Value::Bytes(own.into())) }
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn bytes(
    this: This,
    id: *const c_char,
    to: *mut *const u8,
    long: *mut u32,
) -> i32 {
    let take = |v: &Value| match v {
        // They stay there until another value is set.
        Value::Bytes(x) => {
            unsafe {
                put(to, x.as_ptr());
                put(long, x.len() as u32);
            }
            true
        }
        _ => false,
    };
    unsafe { read(this, id, take) }
}
impl Give for Attributes {
    type Table = AttributesTable;
    const TABLE: &'static AttributesTable = &AttributesTable {
        unknown: unknown::<Self>(),
        set_int,
        int,
        set_float,
        float,
        set_text,
        text,
        set_bytes,
        bytes,
    };
}

/// A state on its way from or to a plug-in, up to so many bytes.
pub struct Stream {
    all: Mutex<(Vec<u8>, usize)>,
    most: usize,
    /// Something did not fit, whatever the plug-in makes of that.
    full: AtomicBool,
}
impl Stream {
    pub fn of(all: &[u8], most: usize) -> Ours<Self> {
        Ours::new(Self {
            all: Mutex::new((all.into(), 0)),
            most,
            full: AtomicBool::new(false),
        })
    }
    /// Once more from the start, for whoever reads it next.
    pub fn rewind(&self) {
        lock(&self.all).1 = 0;
    }
    /// What a plug-in has written, if it answers this. None if it has nothing to say.
    fn said(&self, answer: i32) -> Result<Option<Vec<u8>>, Failed> {
        let all = std::mem::take(&mut lock(&self.all).0);
        match answer {
            _ if self.full.load(Ordering::Relaxed) => Err("its state is too large".into()),
            OK => Ok(Some(all)),
            NO | NOT_THERE if all.is_empty() => Ok(None),
            _ => Err("it does not say its state".into()),
        }
    }
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn stream_read(this: This, to: This, long: i32, done: *mut i32) -> i32 {
    let mut own = lock(unsafe { &own::<Stream>(this).all });
    let (all, at) = &mut *own;
    let rest = &all[(*at).min(all.len())..];
    let some = usize::try_from(long).unwrap_or(0).min(rest.len());
    if some > 0 && !to.is_null() {
        unsafe { std::ptr::copy_nonoverlapping(rest.as_ptr(), to.cast(), some) };
    }
    *at += some;
    unsafe { put(done, some as i32) };
    OK
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn stream_write(this: This, from: This, long: i32, done: *mut i32) -> i32 {
    let stream = unsafe { own::<Stream>(this) };
    let mut own = lock(&stream.all);
    let (all, at) = &mut *own;
    let long = usize::try_from(long).unwrap_or(0);
    let end = at.saturating_add(long);
    if from.is_null() || end > stream.most {
        stream.full.store(true, Ordering::Relaxed);
        unsafe { put(done, 0) };
        return NO;
    }
    if long > 0 {
        let part = unsafe { std::slice::from_raw_parts(from.cast::<u8>(), long) };
        all.resize(all.len().max(end), 0);
        all[*at..end].copy_from_slice(part);
    }
    *at = end;
    unsafe { put(done, long as i32) };
    OK
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn stream_seek(this: This, to: i64, how: i32, done: *mut i64) -> i32 {
    let mut own = lock(unsafe { &own::<Stream>(this).all });
    let (all, at) = &mut *own;
    let from = match how {
        0 => 0,
        1 => *at as i64,
        2 => all.len() as i64,
        _ => return WRONG,
    };
    *at = from.saturating_add(to).clamp(0, all.len() as i64) as usize;
    unsafe { put(done, *at as i64) };
    OK
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn stream_tell(this: This, to: *mut i64) -> i32 {
    let at = lock(unsafe { &own::<Stream>(this).all }).1;
    unsafe { put(to, at as i64) };
    OK
}
impl Give for Stream {
    type Table = StreamTable;
    const TABLE: &'static StreamTable = &StreamTable {
        unknown: unknown::<Self>(),
        read: stream_read,
        write: stream_write,
        seek: stream_seek,
        tell: stream_tell,
    };
}

/// The most points of a control in one block. Of more the last one counts.
const POINTS: usize = brotools_hosting::wire::BLOCK;
/// Room for controls that are in no list.
const SPARE: usize = 16;
/// Controls that are set in a block. All of it is made ahead of the audio, and is only used
/// by the thread of that.
pub struct Changes {
    /// The place of each control that is known.
    by: HashMap<u32, usize>,
    all: Box<[Ours<Queue>]>,
    /// The places of those that are in use, in their order, and how many there are.
    used: Box<[AtomicUsize]>,
    count: AtomicUsize,
}
pub struct Queue {
    id: AtomicU32,
    on: AtomicBool,
    /// Which of those in use it is.
    order: AtomicUsize,
    count: AtomicUsize,
    points: [(AtomicI32, AtomicU64); POINTS],
}
impl Queue {
    fn point(&self, n: usize) -> Option<(i32, f64)> {
        let (at, value) = self.points[..self.count.load(Relaxed)].get(n)?;
        Some((at.load(Relaxed), f64::from_bits(value.load(Relaxed))))
    }
    fn put(&self, n: usize, (at, value): (i32, f64)) {
        self.points[n].0.store(at, Relaxed);
        self.points[n].1.store(value.to_bits(), Relaxed);
    }
    /// Goes there from this frame of the block on. Returns which point that is.
    fn add(&self, at: i32, value: f64) -> usize {
        let count = self.count.load(Relaxed);
        let mut n = count;
        while n > 0 && self.point(n - 1).is_some_and(|p| p.0 > at) {
            n -= 1;
        }
        if n > 0 && self.point(n - 1).is_some_and(|p| p.0 == at) {
            n -= 1;
        } else if count == POINTS {
            n = n.min(POINTS - 1);
        } else {
            self.count.store(count + 1, Relaxed);
            for from in (n..count).rev() {
                self.put(from + 1, self.point(from).unwrap_or_default());
            }
        }
        self.put(n, (at, value));
        n
    }
}
impl Changes {
    pub fn new(ids: impl Iterator<Item = u32>) -> Self {
        let by = ids.enumerate().map(|(n, id)| (id, n));
        let by = by.collect::<HashMap<_, _>>();
        let count = by.len() + SPARE;
        let queue = |_| {
            Ours::new(Queue {
                id: AtomicU32::new(0),
                on: AtomicBool::new(false),
                order: AtomicUsize::new(0),
                count: AtomicUsize::new(0),
                points: std::array::from_fn(|_| (AtomicI32::new(0), AtomicU64::new(0))),
            })
        };
        Self {
            by,
            all: (0..count).map(queue).collect(),
            used: (0..count).map(|_| AtomicUsize::new(0)).collect(),
            count: AtomicUsize::new(0),
        }
    }
    /// The one for this control, if there is room for another.
    fn of(&self, id: u32) -> Option<&Queue> {
        let own = self.by.get(&id).copied().or_else(|| {
            let mut spare = self.by.len()..self.all.len();
            let fits = |q: &Queue| !q.on.load(Relaxed) || q.id.load(Relaxed) == id;
            spare.find(|n| fits(&self.all[*n]))
        })?;
        let queue = &*self.all[own];
        if !queue.on.swap(true, Relaxed) {
            let order = self.count.fetch_add(1, Relaxed);
            self.used[order].store(own, Relaxed);
            queue.id.store(id, Relaxed);
            queue.order.store(order, Relaxed);
            queue.count.store(0, Relaxed);
        }
        Some(queue)
    }
    /// From the first frame on, whatever it was set to before.
    pub fn set(&self, id: u32, value: f64) {
        if let Some(queue) = self.of(id) {
            queue.count.store(0, Relaxed);
            queue.add(0, value);
        }
    }
    /// From this frame on.
    pub fn add(&self, id: u32, at: i32, value: f64) {
        if let Some(queue) = self.of(id) {
            queue.add(at, value);
        }
    }
    /// Where it goes at this very frame.
    pub fn at(&self, id: u32, at: i32) -> Option<f64> {
        let queue = &self.all[*self.by.get(&id)?];
        let mut all = (0..POINTS).map_while(|n| queue.point(n));
        let own = all.find(|p| p.0 == at).filter(|_| queue.on.load(Relaxed));
        own.map(|p| p.1)
    }
    pub fn is_empty(&self) -> bool {
        self.count.load(Relaxed) == 0
    }
    fn nth(&self, n: usize) -> Option<&Ours<Queue>> {
        let used = self.used[..self.count.load(Relaxed)].get(n)?;
        self.all.get(used.load(Relaxed))
    }
    pub fn clear(&self) {
        for queue in (0..self.count.load(Relaxed)).filter_map(|n| self.nth(n)) {
            queue.on.store(false, Relaxed);
        }
        self.count.store(0, Relaxed);
    }
    /// Each control with its points.
    pub fn each(&self, mut tell: impl FnMut(u32, &mut dyn Iterator<Item = (i32, f64)>)) {
        for queue in (0..self.count.load(Relaxed)).filter_map(|n| self.nth(n)) {
            tell(
                queue.id.load(Relaxed),
                &mut (0..POINTS).map_while(|n| queue.point(n)),
            );
        }
    }
}
fn at(own: &Changes, n: i32) -> This {
    let queue = usize::try_from(n).ok().and_then(|n| own.nth(n));
    queue.map_or(null_mut(), Ours::this)
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn changes_count(this: This) -> i32 {
    unsafe { own::<Changes>(this) }.count.load(Relaxed) as i32
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn changes_queue(this: This, n: i32) -> This {
    at(unsafe { own::<Changes>(this) }, n)
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn changes_add(this: This, id: *const u32, to: *mut i32) -> This {
    if id.is_null() {
        return null_mut();
    }
    let (own, id) = unsafe { (own::<Changes>(this), *id) };
    let Some(queue) = own.of(id) else {
        return null_mut();
    };
    let place = queue.order.load(Relaxed);
    unsafe { put(to, place as i32) };
    at(own, place as i32)
}
impl Give for Changes {
    type Table = ChangesTable;
    const TABLE: &'static ChangesTable = &ChangesTable {
        unknown: unknown::<Self>(),
        count: changes_count,
        queue: changes_queue,
        add: changes_add,
    };
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn queue_id(this: This) -> u32 {
    unsafe { own::<Queue>(this) }.id.load(Relaxed)
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn queue_count(this: This) -> i32 {
    unsafe { own::<Queue>(this) }.count.load(Relaxed) as i32
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn queue_point(this: This, n: i32, at: *mut i32, to: *mut f64) -> i32 {
    let own = unsafe { own::<Queue>(this) };
    let Some(point) = usize::try_from(n).ok().and_then(|n| own.point(n)) else {
        return NO;
    };
    unsafe {
        put(at, point.0);
        put(to, point.1);
    }
    OK
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn queue_add(this: This, at: i32, value: f64, to: *mut i32) -> i32 {
    let place = unsafe { own::<Queue>(this) }.add(at, value);
    unsafe { put(to, place as i32) };
    OK
}
impl Give for Queue {
    type Table = QueueTable;
    const TABLE: &'static QueueTable = &QueueTable {
        unknown: unknown::<Self>(),
        id: queue_id,
        count: queue_count,
        point: queue_point,
        add: queue_add,
    };
}

/// The notes of a block. It is made ahead of the audio too, and only that uses it.
pub struct Events {
    all: Box<[[AtomicU64; 6]]>,
    count: AtomicUsize,
}
impl Events {
    pub fn new(room: usize) -> Self {
        let none = |_| std::array::from_fn(|_| AtomicU64::new(0));
        Self {
            all: (0..room).map(none).collect(),
            count: AtomicUsize::new(0),
        }
    }
    pub fn clear(&self) {
        self.count.store(0, Relaxed);
    }
    pub fn add(&self, own: &Event) {
        let count = self.count.load(Relaxed);
        let Some(to) = self.all.get(count) else {
            return;
        };
        let pair = |a: u32, b: u32| {
            let ([a, b, c, d], [e, f, g, h]) = (a.to_ne_bytes(), b.to_ne_bytes());
            u64::from_ne_bytes([a, b, c, d, e, f, g, h])
        };
        let ([a, b], [c, d]) = (own.flags.to_ne_bytes(), own.kind.to_ne_bytes());
        let [e, f, g, h, i, j] = own.body;
        let all = [
            pair(own.bus.cast_unsigned(), own.at.cast_unsigned()),
            own.quarter.to_bits(),
            pair(u32::from_ne_bytes([a, b, c, d]), 0),
            pair(e, f),
            pair(g, h),
            pair(i, j),
        ];
        to.iter().zip(all).for_each(|(to, x)| to.store(x, Relaxed));
        self.count.store(count + 1, Relaxed);
    }
}
// SAFETY: it is called by way of a table of ours, with pointers as VST3 says.
#[allow(unsafe_code)]
unsafe extern "system" fn events_count(this: This) -> i32 {
    unsafe { own::<Events>(this) }.count.load(Relaxed) as i32
}
// SAFETY: the same, and an event is as long as these, all of whose bytes may be anything.
#[allow(unsafe_code)]
unsafe extern "system" fn events_event(this: This, n: i32, to: *mut Event) -> i32 {
    let own = unsafe { own::<Events>(this) };
    let all = &own.all[..own.count.load(Relaxed)];
    let one = usize::try_from(n).ok().and_then(|n| all.get(n));
    let Some(one) = one.filter(|_| !to.is_null()) else {
        return NO;
    };
    let all = [0, 1, 2, 3, 4, 5].map(|n: usize| one[n].load(Relaxed));
    unsafe { to.cast::<[u64; 6]>().write(all) };
    OK
}
/// Notes that a plug-in plays go nowhere.
extern "system" fn events_add(_: This, _: *mut Event) -> i32 {
    OK
}
const _: () = assert!(size_of::<Event>() == 48);
impl Give for Events {
    type Table = EventsTable;
    const TABLE: &'static EventsTable = &EventsTable {
        unknown: unknown::<Self>(),
        count: events_count,
        event: events_event,
        add: events_add,
    };
}

/// Opens the library of a plug-in, which runs its code at once. It is never let go of, as
/// the helper ends soon after its plug-in. `bundle` is only of interest on a Mac.
#[allow(unsafe_code)]
pub fn load(library: &Path, bundle: &Path) -> Result<Ptr<Factory>, Failed> {
    let told = |e: libloading::Error| format!("{}: {e}", library.display());
    // SAFETY: the file has to be a library for this system that keeps to the VST3
    // interface, and nothing can prove that. This happens only in the helper, for a file
    // from a folder for plug-ins whose header `scan` has looked at.
    unsafe {
        #[cfg(unix)]
        let library = {
            use libloading::os::unix::{Library, RTLD_LOCAL, RTLD_NOW};
            let own = Library::open(Some(library), RTLD_NOW | RTLD_LOCAL).map_err(told)?;
            let handle = own.into_raw();
            let own = Library::from_raw(handle);
            #[cfg(target_os = "macos")]
            let (name, handle) = (&b"bundleEntry\0"[..], mac::bundle(bundle)?);
            #[cfg(not(target_os = "macos"))]
            let (name, _) = (&b"ModuleEntry\0"[..], bundle);
            let enter = own.get::<unsafe extern "C" fn(*mut c_void) -> bool>(name);
            if !enter.map_err(told)?(handle) {
                return Err("the plug-in does not begin".into());
            }
            own
        };
        #[cfg(windows)]
        let library = {
            let _ = bundle;
            let own = libloading::Library::new(library).map_err(told)?;
            // Not every one has it.
            if let Ok(enter) = own.get::<unsafe extern "system" fn() -> bool>(b"InitDll\0")
                && !enter()
            {
                return Err("the plug-in does not begin".into());
            }
            own
        };
        let factory = library.get::<unsafe extern "system" fn() -> This>(b"GetPluginFactory\0");
        let factory = Ptr::taken(factory.map_err(told)?());
        std::mem::forget(library);
        factory.ok_or("the file has no plug-ins".into())
    }
}
#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use std::os::unix::ffi::OsStrExt;
    #[link(name = "CoreFoundation", kind = "framework")]
    // SAFETY: these are declared as in the headers of Core Foundation.
    #[allow(unsafe_code)]
    unsafe extern "C" {
        fn CFURLCreateFromFileSystemRepresentation(
            _: *const c_void,
            path: *const u8,
            long: isize,
            folder: u8,
        ) -> *const c_void;
        fn CFBundleCreate(_: *const c_void, url: *const c_void) -> *mut c_void;
    }
    /// The bundle, which stays for as long as the helper does.
    #[allow(unsafe_code)]
    pub fn bundle(path: &Path) -> Result<*mut c_void, Failed> {
        let path = path.as_os_str().as_bytes();
        // SAFETY: both take a null for the usual way to find memory, and the path is as
        // long as said.
        let made = unsafe {
            let long = path.len() as isize;
            let url = CFURLCreateFromFileSystemRepresentation(null(), path.as_ptr(), long, 1);
            match url.is_null() {
                true => null_mut(),
                false => CFBundleCreate(null(), url),
            }
        };
        match made.is_null() {
            true => Err("the system does not open the bundle".into()),
            false => Ok(made),
        }
    }
}
#[cfg(not(target_os = "macos"))]
const _: *const c_void = null();
