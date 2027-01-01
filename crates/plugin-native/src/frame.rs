//! A plain window for X11, which plug-ins on Linux put theirs into. Under Wayland it comes
//! by way of XWayland. It speaks with the display by itself and shares nothing with what
//! the plug-in does there.
use super::pane::{Event, Size};
use brotools_hosting::{Result, wire::Show};
use x11rb::{
    connection::Connection,
    protocol::{
        Event as Said,
        xproto::{
            AtomEnum, ConfigureWindowAux, ConnectionExt as _, CreateWindowAux, EventMask, PropMode,
            StackMode, WindowClass,
        },
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

x11rb::atom_manager! {
    Atoms: Cookies {
        WM_PROTOCOLS,
        WM_DELETE_WINDOW,
        _NET_WM_NAME,
        UTF8_STRING,
        _NET_WM_STATE,
        _NET_WM_STATE_ABOVE,
        _NET_WM_WINDOW_TYPE,
        _NET_WM_WINDOW_TYPE_UTILITY,
        _NET_ACTIVE_WINDOW,
    }
}
pub struct Frame {
    display: RustConnection,
    root: u32,
    own: u32,
    atoms: Atoms,
    size: Size,
    resizes: bool,
    /// It was told where it is to be.
    placed: bool,
}
impl Frame {
    pub fn open(show: &Show, size: Size, resizes: bool) -> Result<Self> {
        let none = "its window needs X11 or XWayland, and there is none";
        let (display, screen) = RustConnection::connect(None).map_err(|_| none)?;
        let screen = display.setup().roots.get(screen).ok_or(none)?;
        let (root, black) = (screen.root, screen.black_pixel);
        let atoms = Atoms::new(&display)?.reply()?;
        let own = display.generate_id()?;
        let look = CreateWindowAux::new()
            .background_pixel(black)
            .event_mask(EventMask::STRUCTURE_NOTIFY | EventMask::SUBSTRUCTURE_NOTIFY);
        let long = |n: u32| n.min(u16::MAX.into()) as u16;
        let at = show.at.unwrap_or_default();
        let [x, y] = at.map(|n| n.clamp(i16::MIN.into(), i16::MAX.into()) as i16);
        display.create_window(
            x11rb::COPY_DEPTH_FROM_PARENT,
            own,
            root,
            x,
            y,
            long(size.0),
            long(size.1),
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &look,
        )?;
        let (replace, atom) = (PropMode::REPLACE, AtomEnum::ATOM);
        let list = |of: u32, what: u32| display.change_property32(replace, own, of, atom, &[what]);
        list(atoms.WM_PROTOCOLS, atoms.WM_DELETE_WINDOW)?;
        list(atoms._NET_WM_WINDOW_TYPE, atoms._NET_WM_WINDOW_TYPE_UTILITY)?;
        let (title, kind) = (show.title.as_bytes(), AtomEnum::STRING);
        display.change_property8(replace, own, AtomEnum::WM_NAME, kind, title)?;
        display.change_property8(replace, own, atoms._NET_WM_NAME, atoms.UTF8_STRING, title)?;
        let class = b"brotools-plugin\0brotools\0";
        display.change_property8(replace, own, AtomEnum::WM_CLASS, kind, class)?;
        // Above our window if that is known here, and else above all.
        let above = u32::try_from(show.above).ok().filter(|n| *n != 0);
        let above = above.filter(|n| {
            let there = display.get_geometry(*n);
            there.is_ok_and(|g| g.reply().is_ok())
        });
        match above {
            Some(other) => {
                let (to, kind) = (AtomEnum::WM_TRANSIENT_FOR, AtomEnum::WINDOW);
                display.change_property32(replace, own, to, kind, &[other])?;
            }
            None => {
                list(atoms._NET_WM_STATE, atoms._NET_WM_STATE_ABOVE)?;
            }
        }
        let made = Self {
            root,
            own,
            atoms,
            size,
            resizes,
            placed: show.at.is_some(),
            display,
        };
        made.hint()?;
        made.display.flush()?;
        // The plug-in looks for it by another way to the display.
        made.display.sync()?;
        Ok(made)
    }
    /// One that has a fixed size says so.
    fn hint(&self) -> Result<()> {
        let (wide, high) = self.size;
        let mut hints = [0u32; 18];
        if !self.resizes {
            hints[0] = 1 << 4 | 1 << 5;
            (hints[5], hints[6], hints[7], hints[8]) = (wide, high, wide, high);
        }
        if self.placed {
            // As the user wants it, and counted without what the desktop puts around it.
            hints[0] |= 1 | 1 << 9;
            hints[17] = 10;
        }
        let (of, kind) = (AtomEnum::WM_NORMAL_HINTS, AtomEnum::WM_SIZE_HINTS);
        let replace = PropMode::REPLACE;
        (self.display).change_property32(replace, self.own, of, kind, &hints)?;
        Ok(())
    }
    /// What the plug-in gets for it.
    pub fn handle(&self) -> u64 {
        self.own.into()
    }
    /// Shows what the plug-in has put into it.
    pub fn reveal(&self) {
        let _ = self.display.map_subwindows(self.own);
        let _ = self.display.flush();
    }
    pub const fn size(&self) -> Size {
        self.size
    }
    /// The plug-in is told what Bro Tools knows, as X11 says nothing of it.
    #[allow(clippy::unused_self)]
    pub const fn scale(&self) -> Option<f32> {
        None
    }
    /// How large the window in it is.
    pub fn inside(&self) -> Option<Size> {
        let all = self.display.query_tree(self.own).ok()?.reply().ok()?;
        let first = self.display.get_geometry(*all.children.first()?).ok()?;
        let first = first.reply().ok()?;
        Some((first.width.into(), first.height.into()))
    }
    /// Where it is on the screen.
    pub fn stands(&self) -> Option<[i32; 2]> {
        let at = self
            .display
            .translate_coordinates(self.own, self.root, 0, 0);
        let at = at.ok()?.reply().ok()?;
        Some([at.dst_x.into(), at.dst_y.into()])
    }
    pub fn set_size(&mut self, size: Size) {
        self.size = size;
        let own = ConfigureWindowAux::new().width(size.0).height(size.1);
        let _ = self.hint();
        let _ = self.display.configure_window(self.own, &own);
        let _ = self.display.flush();
    }
    pub fn raise(&mut self) {
        let top = ConfigureWindowAux::new().stack_mode(StackMode::ABOVE);
        let _ = self.display.map_window(self.own);
        let _ = self.display.configure_window(self.own, &top);
        let active = x11rb::protocol::xproto::ClientMessageEvent::new(
            32,
            self.own,
            self.atoms._NET_ACTIVE_WINDOW,
            [1, 0, 0, 0, 0],
        );
        let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
        let _ = self.display.send_event(false, self.root, mask, active);
        let _ = self.display.flush();
    }
    /// What has happened to it.
    pub fn next(&mut self) -> Option<Event> {
        loop {
            match self.display.poll_for_event() {
                // Without a display there is no window.
                Err(_) => return Some(Event::Close),
                Ok(None) => return None,
                Ok(Some(Said::ClientMessage(m)))
                    if m.window == self.own
                        && m.data.as_data32()[0] == self.atoms.WM_DELETE_WINDOW =>
                {
                    return Some(Event::Close);
                }
                Ok(Some(Said::ConfigureNotify(c))) if c.window == self.own => {
                    let size = (c.width.into(), c.height.into());
                    if size != self.size {
                        self.size = size;
                        return Some(Event::Size(size));
                    }
                }
                Ok(Some(_)) => {}
            }
        }
    }
}
impl Drop for Frame {
    fn drop(&mut self) {
        let _ = self.display.destroy_window(self.own);
        let _ = self.display.flush();
    }
}
