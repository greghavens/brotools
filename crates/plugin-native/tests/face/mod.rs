//! The window of our own plug-ins for the tests, on X11: one bar that is as long as the
//! level is high, and that a hand pulls.
use x11rb::{
    connection::Connection,
    protocol::{
        Event,
        xproto::{
            ChangeGCAux, ConfigureWindowAux, ConnectionExt as _, CreateGCAux, CreateWindowAux,
            EventMask, Rectangle, WindowClass,
        },
    },
    rust_connection::RustConnection,
};

pub const SIZE: (u32, u32) = (240, 120);
pub enum Hand {
    On,
    To(f64),
    Off,
}
pub struct Face {
    display: RustConnection,
    pub own: u32,
    ink: u32,
    size: (u32, u32),
    held: bool,
    shown: Option<f64>,
}
impl Face {
    pub fn new(parent: u32) -> Option<Self> {
        let (display, _) = RustConnection::connect(None).ok()?;
        let (own, ink) = (display.generate_id().ok()?, display.generate_id().ok()?);
        let events = EventMask::EXPOSURE
            | EventMask::BUTTON_PRESS
            | EventMask::BUTTON_RELEASE
            | EventMask::BUTTON1_MOTION;
        let look = CreateWindowAux::new()
            .background_pixel(0x0020_3040)
            .event_mask(events);
        let (wide, high) = (SIZE.0 as u16, SIZE.1 as u16);
        let kind = WindowClass::INPUT_OUTPUT;
        let made = display.create_window(0, own, parent, 0, 0, wide, high, 0, kind, 0, &look);
        made.ok()?.check().ok()?;
        display.create_gc(ink, own, &CreateGCAux::new()).ok()?;
        display.map_window(own).ok()?;
        display.flush().ok()?;
        Some(Self {
            display,
            own,
            ink,
            size: SIZE,
            held: false,
            shown: None,
        })
    }
    #[allow(dead_code)]
    pub fn resize(&mut self, size: (u32, u32)) {
        self.size = size;
        self.shown = None;
        let to = ConfigureWindowAux::new().width(size.0).height(size.1);
        let _ = self.display.configure_window(self.own, &to);
        let _ = self.display.flush();
    }
    /// What a hand did, with the level as it is elsewhere, from 0 to 1.
    pub fn turn(&mut self, level: f64) -> Vec<Hand> {
        let mut all = vec![];
        let to = |x: i16, wide: u32| (f64::from(x) / f64::from(wide)).clamp(0., 1.);
        while let Ok(Some(event)) = self.display.poll_for_event() {
            match event {
                Event::ButtonPress(e) if e.detail == 1 => {
                    self.held = true;
                    all.extend([Hand::On, Hand::To(to(e.event_x, self.size.0))]);
                }
                Event::MotionNotify(e) if self.held => {
                    all.push(Hand::To(to(e.event_x, self.size.0)));
                }
                Event::ButtonRelease(e) if e.detail == 1 && self.held => {
                    self.held = false;
                    all.push(Hand::Off);
                }
                Event::Expose(_) => self.shown = None,
                _ => {}
            }
        }
        let level = all
            .iter()
            .rev()
            .find_map(|h| match h {
                Hand::To(x) => Some(*x),
                _ => None,
            })
            .unwrap_or(level);
        if self.shown.replace(level) != Some(level) {
            let (wide, high) = (self.size.0 as u16, self.size.1 as u16);
            let long = (f64::from(wide) * level) as u16;
            for (color, x, width) in [
                (0x00e0_a030, 0, long),
                (0x0020_3040, long as i16, wide.saturating_sub(long)),
            ] {
                let ink = ChangeGCAux::new().foreground(color);
                let (y, height) = (0, high);
                let all = [Rectangle {
                    x,
                    y,
                    width,
                    height,
                }];
                let _ = self.display.change_gc(self.ink, &ink);
                let _ = self.display.poly_fill_rectangle(self.own, self.ink, &all);
            }
            let _ = self.display.flush();
        }
        all
    }
}
impl Drop for Face {
    fn drop(&mut self) {
        let _ = self.display.destroy_window(self.own);
        let _ = self.display.flush();
    }
}
