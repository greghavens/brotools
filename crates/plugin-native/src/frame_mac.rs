//! A plain window on the Mac, which plug-ins put their view into.
use super::pane::{Event, Size};
use brotools_hosting::{Result, wire::Show};
use objc2::{MainThreadMarker, MainThreadOnly, rc::Retained};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSEventMask,
    NSFloatingWindowLevel, NSView, NSWindow, NSWindowStyleMask,
};
use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSPoint, NSRect, NSSize, NSString};

pub struct Frame {
    program: Retained<NSApplication>,
    own: Retained<NSWindow>,
    view: Retained<NSView>,
    size: Size,
    shown: bool,
    /// Where it is to be once it shows.
    at: Option<[i32; 2]>,
}
fn size_of(view: &NSView) -> Size {
    let own = view.frame().size;
    (own.width.max(0.) as u32, own.height.max(0.) as u32)
}
fn area((wide, high): Size) -> NSSize {
    NSSize::new(wide.into(), high.into())
}
impl Frame {
    pub fn open(show: &Show, size: Size, resizes: bool) -> Result<Self> {
        let here = MainThreadMarker::new().ok_or("windows belong to the main thread")?;
        let program = NSApplication::sharedApplication(here);
        // It has no place in the Dock and no menu.
        program.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        program.finishLaunching();
        let mut style = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable;
        if resizes {
            style |= NSWindowStyleMask::Resizable;
        }
        let place = NSRect::new(NSPoint::new(200., 200.), area(size));
        let made = NSWindow::alloc(here);
        let kind = NSBackingStoreType::Buffered;
        // SAFETY: this is the main thread, and nobody but us lets go of the window.
        #[allow(unsafe_code)]
        let own = unsafe {
            let own = NSWindow::initWithContentRect_styleMask_backing_defer(
                made, place, style, kind, false,
            );
            own.setReleasedWhenClosed(false);
            own
        };
        own.setTitle(&NSString::from_str(&show.title));
        own.setLevel(NSFloatingWindowLevel);
        own.setHidesOnDeactivate(false);
        let view = own.contentView().ok_or("the system opens no window")?;
        Ok(Self {
            program,
            own,
            view,
            size,
            shown: false,
            at: show.at,
        })
    }
    /// What the plug-in gets for it.
    pub fn handle(&self) -> u64 {
        Retained::as_ptr(&self.view) as usize as u64
    }
    /// What the plug-in has put into it shows by itself.
    #[allow(clippy::unused_self)]
    pub const fn reveal(&self) {}
    pub const fn size(&self) -> Size {
        self.size
    }
    /// The system does that by itself.
    #[allow(clippy::unused_self)]
    pub const fn scale(&self) -> Option<f32> {
        None
    }
    /// How large the view in it is.
    pub fn inside(&self) -> Option<Size> {
        let first = self.view.subviews().firstObject()?;
        Some(size_of(&first)).filter(|s| s.0 > 0 && s.1 > 0)
    }
    pub fn set_size(&mut self, size: Size) {
        self.size = size;
        self.own.setContentSize(area(size));
    }
    /// Where it is on the screen.
    pub fn stands(&self) -> Option<[i32; 2]> {
        let at = self.own.frame().origin;
        Some([at.x.round() as i32, at.y.round() as i32])
    }
    pub fn raise(&mut self) {
        if let Some([x, y]) = self.at.take() {
            self.own.setFrameOrigin(NSPoint::new(x.into(), y.into()));
        }
        self.own.makeKeyAndOrderFront(None);
        self.shown = true;
    }
    /// What has happened to it. All events of the program go out on the way, also those for
    /// the view and the timers of the plug-in.
    pub fn next(&mut self) -> Option<Event> {
        for _ in 0..64 {
            let now = NSDate::distantPast();
            // SAFETY: a name of the system that never changes.
            #[allow(unsafe_code)]
            let mode = unsafe { NSDefaultRunLoopMode };
            let all = NSEventMask::Any;
            let event = self.program.nextEventMatchingMask_untilDate_inMode_dequeue(
                all,
                Some(&now),
                mode,
                true,
            );
            let Some(event) = event else { break };
            self.program.sendEvent(&event);
        }
        // Its close box only hides it.
        if self.shown && !self.own.isVisible() {
            self.shown = false;
            return Some(Event::Close);
        }
        let size = size_of(&self.view);
        (size != self.size).then(|| {
            self.size = size;
            Event::Size(size)
        })
    }
}
impl Drop for Frame {
    fn drop(&mut self) {
        self.own.close();
    }
}
