//! The windows of LV2 plug-ins: the few interfaces for them, written by hand after the
//! published ones, and a `View` around them. Such a window is a library of its own that
//! only ever hears of the controls, and says where a hand puts them.
//!
//! All of it is on the main thread of the helper.
use super::{
    frame::Frame,
    lv2c::{Feature, leaked, number_of, options},
    pane::{Opened, Size, View},
};
use brotools_hosting::{
    Result,
    clap::MOST,
    lv2::{Face, OPTIONS, UI, URID_MAP, URID_UNMAP},
    wire::{HandMove, Show},
};
use rtrb::Producer;
use std::{
    cell::{Cell, RefCell},
    ffi::{CStr, CString, c_char, c_void},
    path::PathBuf,
    ptr::{NonNull, null, null_mut},
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering::Relaxed},
    },
};

type This = *mut c_void;
type Write = unsafe extern "C" fn(This, u32, u32, u32, *const c_void);
#[repr(C)]
struct Descriptor {
    uri: *const c_char,
    make: Option<
        unsafe extern "C" fn(
            *const Descriptor,
            *const c_char,
            *const c_char,
            Write,
            This,
            *mut This,
            *const *const Feature,
        ) -> This,
    >,
    cleanup: Option<unsafe extern "C" fn(This)>,
    port: Option<unsafe extern "C" fn(This, u32, u32, u32, *const c_void)>,
    extension: Option<unsafe extern "C" fn(*const c_char) -> *const c_void>,
}
#[repr(C)]
struct Idle {
    idle: Option<unsafe extern "C" fn(This) -> i32>,
}
#[repr(C)]
struct Resize {
    own: This,
    resize: Option<unsafe extern "C" fn(This, i32, i32) -> i32>,
}
#[repr(C)]
struct Touch {
    own: This,
    touch: unsafe extern "C" fn(This, u32, bool),
}
/// The values of all ports as the audio has them, by their bits.
pub type Values = Arc<[AtomicU32]>;
/// What the audio is told: a port in place of the number of a control.
pub type Hands = Producer<HandMove>;

/// What the plug-in comes back to. It stays where it is while the window is there.
struct Ours {
    hands: RefCell<Hands>,
    wanted: Cell<Option<Size>>,
    /// What was last said to the window of each port, or by it.
    known: Vec<Cell<Option<u32>>>,
}
impl Ours {
    fn push(&self, hand: HandMove) {
        if let Ok(mut hands) = self.hands.try_borrow_mut() {
            let _ = hands.push(hand);
        }
    }
}
// SAFETY: the window calls it with what came with it, and a number where it says so.
#[allow(unsafe_code)]
unsafe extern "C" fn write(this: This, port: u32, size: u32, kind: u32, value: *const c_void) {
    // Messages of other kinds are not passed on.
    if kind != 0 || size != 4 || value.is_null() {
        return;
    }
    let (own, value) = unsafe { (&*this.cast::<Ours>(), value.cast::<f32>().read_unaligned()) };
    if let Some(known) = own.known.get(port as usize).filter(|_| value.is_finite()) {
        known.set(Some(value.to_bits()));
        own.push(HandMove::To(port, value.into()));
    }
}
// SAFETY: the window calls it with what came with it.
#[allow(unsafe_code)]
unsafe extern "C" fn touch(this: This, port: u32, on: bool) {
    let own = unsafe { &*this.cast::<Ours>() };
    own.push(match on {
        true => HandMove::On(port),
        false => HandMove::Off(port),
    });
}
// SAFETY: the same.
#[allow(unsafe_code)]
unsafe extern "C" fn resize(this: This, wide: i32, high: i32) -> i32 {
    let own = unsafe { &*this.cast::<Ours>() };
    match (u32::try_from(wide), u32::try_from(high)) {
        (Ok(wide @ 1..), Ok(high @ 1..)) => {
            own.wanted.set(Some((wide, high)));
            0
        }
        _ => 1,
    }
}

pub struct Window {
    face: Face,
    plugin: String,
    bundle: PathBuf,
    rate: u32,
    scale: f32,
    values: Values,
    hands: Option<Hands>,
    open: Option<Open>,
    gone: bool,
}
/// Once it is made.
struct Open {
    table: NonNull<Descriptor>,
    this: NonNull<c_void>,
    idle: Option<unsafe extern "C" fn(This) -> i32>,
    resize: Option<unsafe extern "C" fn(This, i32, i32) -> i32>,
    ours: Box<Ours>,
    _given: Vec<Box<dyn std::any::Any>>,
}
impl Window {
    pub fn new(
        face: Face,
        (plugin, bundle): (String, PathBuf),
        rate: u32,
        values: Values,
        hands: Hands,
    ) -> Self {
        Self {
            face,
            plugin,
            bundle,
            rate,
            scale: 1.,
            values,
            hands: Some(hands),
            open: None,
            gone: false,
        }
    }
    /// Opens the library and finds the window in it.
    fn find(&self) -> Result<NonNull<Descriptor>> {
        let told = |e: libloading::Error| format!("its window: {e}");
        // SAFETY: the same as for the plug-in itself, see `lv2c::find`.
        #[allow(unsafe_code)]
        unsafe {
            let own = libloading::Library::new(&self.face.library).map_err(told)?;
            let get =
                own.get::<unsafe extern "C" fn(u32) -> *const Descriptor>(b"lv2ui_descriptor\0");
            let get = *get.map_err(told)?;
            std::mem::forget(own);
            for n in 0..MOST as u32 {
                let Some(there) = NonNull::new(get(n).cast_mut()) else {
                    break;
                };
                let name = (*there.as_ptr()).uri;
                if !name.is_null() && CStr::from_ptr(name).to_bytes() == self.face.uri.as_bytes() {
                    return Ok(there);
                }
            }
        }
        Err("the library does not have the window of the plug-in".into())
    }
    /// Says what stands elsewhere than it did.
    fn tell(&self) {
        let Some(open) = &self.open else { return };
        // SAFETY: the table stays for as long as the helper does, and `this` is of it.
        #[allow(unsafe_code)]
        let Some(port) = (unsafe { open.table.as_ref() }).port else {
            return;
        };
        for (n, (now, known)) in self.values.iter().zip(&open.ours.known).enumerate() {
            let now = now.load(Relaxed);
            // Those without a value have none of these bits.
            if now == NONE || known.replace(Some(now)) == Some(now) {
                continue;
            }
            let value = f32::from_bits(now);
            // SAFETY: a number of four bytes, as it is told.
            #[allow(unsafe_code)]
            unsafe {
                port(
                    open.this.as_ptr(),
                    n as u32,
                    4,
                    0,
                    (&raw const value).cast(),
                );
            }
        }
    }
}
/// For a port that has no value.
pub const NONE: u32 = u32::MAX;
/// Of what a window offers, if it does.
fn offered<T>(table: &Descriptor, name: &str) -> Option<&'static T> {
    let name = CString::new(format!("{UI}{name}")).ok()?;
    let ask = table.extension?;
    // SAFETY: what it gives for this name has this form, and never changes.
    #[allow(unsafe_code)]
    unsafe {
        ask(name.as_ptr()).cast::<T>().as_ref()
    }
}
impl View for Window {
    fn open(&mut self, show: &Show) -> Result<Opened> {
        self.scale = show.scale;
        // It tells its size once it is there.
        Ok(Opened {
            size: None,
            resizes: !self.face.fixed,
            floats: false,
        })
    }
    fn attach(&mut self, frame: &Frame) -> Result<()> {
        let found = self.find()?;
        let hands = self.hands.take().ok_or("it was open before")?;
        let ours = Box::new(Ours {
            hands: RefCell::new(hands),
            wanted: Cell::new(None),
            known: self.values.iter().map(|_| Cell::new(None)).collect(),
        });
        let this = (&raw const *ours).cast_mut().cast::<c_void>();
        let resizes = Box::new(Resize {
            own: this,
            resize: Some(resize),
        });
        let touches = Box::new(Touch { own: this, touch });
        let float = number_of("http://lv2plug.in/ns/ext/atom#Float");
        let scale = Box::new(self.scale);
        let more = (
            number_of(&format!("{UI}scaleFactor")),
            float,
            (&raw const *scale).cast::<c_void>(),
        );
        let choices = Box::new(options(self.rate, Some(more)));
        let window = frame.handle() as usize as *const c_void;
        let (map, unmap) = super::lv2c::names();
        let ui = |name: &str| format!("{UI}{name}");
        let all = [
            (URID_MAP.to_owned(), map),
            (URID_UNMAP.to_owned(), unmap),
            (OPTIONS.to_owned(), leaked(&raw const *choices)),
            (ui("parent"), window),
            (ui("resize"), (&raw const *resizes).cast()),
            (ui("touch"), (&raw const *touches).cast()),
            (ui("idleInterface"), null()),
        ];
        let names = all.iter().map(|a| CString::new(&*a.0));
        let names = names.collect::<std::result::Result<Vec<_>, _>>()?;
        let features = names.iter().zip(&all).map(|(uri, (_, data))| Feature {
            uri: uri.as_ptr(),
            data: *data,
        });
        let features = features.collect::<Vec<_>>();
        let mut list = features.iter().map(|f| &raw const *f).collect::<Vec<_>>();
        list.push(null());
        let (plugin, bundle) = (CString::new(&*self.plugin)?, self.bundle.join(""));
        let bundle = bundle
            .to_str()
            .ok_or("the path of the plug-in is no text")?;
        let bundle = CString::new(bundle)?;
        // SAFETY: the library is never let go of.
        #[allow(unsafe_code)]
        let table = unsafe { found.as_ref() };
        let make = table.make.ok_or("its window cannot be made")?;
        let mut widget = null_mut::<c_void>();
        // SAFETY: this is how LV2 wants it. All that it is given stays until the cleanup.
        #[allow(unsafe_code)]
        let made = unsafe {
            make(
                found.as_ptr(),
                plugin.as_ptr(),
                bundle.as_ptr(),
                write,
                this,
                &raw mut widget,
                list.as_ptr(),
            )
        };
        let made = NonNull::new(made).ok_or("the plug-in does not open its window")?;
        let resize = offered::<Resize>(table, "resize").and_then(|r| r.resize);
        self.open = Some(Open {
            table: found,
            this: made,
            idle: offered::<Idle>(table, "idleInterface").and_then(|i| i.idle),
            resize,
            ours,
            _given: vec![
                Box::new((names, plugin, bundle)),
                Box::new(features),
                Box::new(list),
                resizes,
                touches,
                choices,
                scale,
            ],
        });
        // Most leave it to the host to show what they have made.
        frame.reveal();
        self.tell();
        Ok(())
    }
    fn fit(&mut self, size: Size) -> Size {
        if let Some(open) = &self.open
            && let Some(resize) = open.resize
        {
            // SAFETY: it has said that it takes that.
            #[allow(unsafe_code)]
            unsafe {
                resize(open.this.as_ptr(), size.0 as i32, size.1 as i32);
            }
        }
        size
    }
    fn wants(&mut self) -> Option<Size> {
        self.open.as_ref()?.ours.wanted.take()
    }
    fn turn(&mut self) {
        self.tell();
        if let Some(open) = &self.open
            && let Some(idle) = open.idle
        {
            // SAFETY: it has said that it takes that.
            #[allow(unsafe_code)]
            let over = unsafe { idle(open.this.as_ptr()) };
            self.gone |= over != 0;
        }
    }
    fn is_gone(&mut self) -> bool {
        self.gone
    }
    fn close(&mut self) {
        let Some(open) = self.open.take() else { return };
        // SAFETY: the table stays, and this is done once.
        #[allow(unsafe_code)]
        unsafe {
            if let Some(cleanup) = open.table.as_ref().cleanup {
                cleanup(open.this.as_ptr());
            }
        }
    }
}
