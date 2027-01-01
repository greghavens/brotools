//! A plain window on Windows, which plug-ins put theirs into. Only the main thread has one.
use super::pane::{Event, Size};
use brotools_hosting::{Result, wire::Show};
use std::{cell::RefCell, collections::VecDeque, ptr::null};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::{BLACK_BRUSH, GetStockObject},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        HiDpi::{
            AdjustWindowRectExForDpi, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem,
            GetDpiForWindow, SetProcessDpiAwarenessContext,
        },
        WindowsAndMessaging::{
            CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
            GW_CHILD, GetClientRect, GetWindow, GetWindowRect, HWND_TOPMOST, MSG, PM_REMOVE,
            PeekMessageW, RegisterClassW, SW_SHOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER,
            SetForegroundWindow, SetWindowPos, ShowWindow, TranslateMessage, WINDOW_EX_STYLE,
            WINDOW_STYLE, WM_CLOSE, WM_DPICHANGED, WM_SIZE, WNDCLASSW, WS_CAPTION, WS_CLIPCHILDREN,
            WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_SYSMENU, WS_THICKFRAME,
        },
    },
};

thread_local! {
    static SAID: RefCell<VecDeque<Event>> = const { RefCell::new(VecDeque::new()) };
}
/// Above all others, as our own plug-in windows are. To belong to the window of another
/// process would tie both together, and one that hangs would hold up the other.
const ABOVE: WINDOW_EX_STYLE = WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
// SAFETY: the system calls it with the messages of our window, on the thread that made it.
#[allow(unsafe_code)]
unsafe extern "system" fn heard(own: HWND, what: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let say = |event| {
        let _ = SAID.try_with(|s| {
            if let Ok(mut all) = s.try_borrow_mut() {
                all.push_back(event);
            }
        });
    };
    match what {
        WM_CLOSE => {
            say(Event::Close);
            0
        }
        WM_SIZE => {
            let (wide, high) = (l as u32 & 0xffff, l as u32 >> 16 & 0xffff);
            if wide > 0 && high > 0 {
                say(Event::Size((wide, high)));
            }
            0
        }
        WM_DPICHANGED => {
            say(Event::Scale((w as u32 & 0xffff) as f32 / 96.));
            // SAFETY: with this message comes the place that the system proposes.
            if let Some(to) = unsafe { (l as *const RECT).as_ref() } {
                let (wide, high) = (to.right - to.left, to.bottom - to.top);
                let how = SWP_NOZORDER | SWP_NOACTIVATE;
                unsafe {
                    SetWindowPos(own, std::ptr::null_mut(), to.left, to.top, wide, high, how)
                };
            }
            0
        }
        _ => unsafe { DefWindowProcW(own, what, w, l) },
    }
}
/// Every window of this process gets the real size of its screen, and is told if that
/// becomes another. It has to be said before there is any.
pub fn prepare() {
    // SAFETY: nothing but a number goes in.
    #[allow(unsafe_code)]
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().filter(|c| *c != 0).chain([0]).collect()
}
pub struct Frame {
    own: HWND,
    style: WINDOW_STYLE,
    size: Size,
}
impl Frame {
    pub fn open(show: &Show, size: Size, resizes: bool) -> Result<Self> {
        let (name, title) = (wide("Bro Tools Plug-In"), wide(&show.title));
        let style = WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN;
        let style = if resizes {
            style | WS_THICKFRAME
        } else {
            style
        };
        let [x, y] = show.at.unwrap_or([CW_USEDEFAULT; 2]);
        // SAFETY: as the system wants it. Both texts end with a zero and stay until then. A
        // second class of this name is refused, and the first one is the same.
        #[allow(unsafe_code)]
        let own = unsafe {
            let program = GetModuleHandleW(null());
            let mut class = std::mem::zeroed::<WNDCLASSW>();
            class.lpfnWndProc = Some(heard);
            class.hInstance = program;
            class.hbrBackground = GetStockObject(BLACK_BRUSH);
            class.lpszClassName = name.as_ptr();
            RegisterClassW(&raw const class);
            CreateWindowExW(
                ABOVE,
                name.as_ptr(),
                title.as_ptr(),
                style,
                x,
                y,
                size.0 as i32,
                size.1 as i32,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                program,
                null(),
            )
        };
        if own.is_null() {
            return Err("the system opens no window".into());
        }
        let mut made = Self { own, style, size };
        made.set_size(size);
        let _ = SAID.try_with(|s| s.borrow_mut().clear());
        Ok(made)
    }
    /// What the plug-in gets for it.
    pub fn handle(&self) -> u64 {
        self.own as usize as u64
    }
    /// What the plug-in has put into it shows by itself.
    #[allow(clippy::unused_self)]
    pub const fn reveal(&self) {}
    pub const fn size(&self) -> Size {
        self.size
    }
    /// That of the screen where it is.
    pub fn scale(&self) -> Option<f32> {
        // SAFETY: the window is there.
        #[allow(unsafe_code)]
        let dpi = unsafe { GetDpiForWindow(self.own) };
        (dpi > 0).then_some(dpi as f32 / 96.)
    }
    /// How large the window in it is.
    pub fn inside(&self) -> Option<Size> {
        let mut area = RECT::default();
        // SAFETY: the window is there, and one in it is asked for at once.
        #[allow(unsafe_code)]
        let there = unsafe {
            let first = GetWindow(self.own, GW_CHILD);
            !first.is_null() && GetClientRect(first, &raw mut area) != 0
        };
        let long = |n: i32| u32::try_from(n).ok().filter(|n| *n > 0);
        Some((long(area.right).filter(|_| there)?, long(area.bottom)?))
    }
    /// Where it is on the screen.
    pub fn stands(&self) -> Option<[i32; 2]> {
        let mut area = RECT::default();
        // SAFETY: the window is there, and what is written is ours.
        #[allow(unsafe_code)]
        let there = unsafe { GetWindowRect(self.own, &raw mut area) } != 0;
        there.then_some([area.left, area.top])
    }
    pub fn set_size(&mut self, size: Size) {
        self.size = size;
        let mut area = RECT {
            left: 0,
            top: 0,
            right: size.0 as i32,
            bottom: size.1 as i32,
        };
        // SAFETY: the window is there, and what is written is ours.
        #[allow(unsafe_code)]
        unsafe {
            let dpi = match GetDpiForWindow(self.own) {
                0 => GetDpiForSystem(),
                dpi => dpi,
            };
            AdjustWindowRectExForDpi(&raw mut area, self.style, 0, ABOVE, dpi);
            let (wide, high) = (area.right - area.left, area.bottom - area.top);
            let how = SWP_NOMOVE | SWP_NOACTIVATE;
            SetWindowPos(self.own, HWND_TOPMOST, 0, 0, wide, high, how);
        }
    }
    pub fn raise(&mut self) {
        // SAFETY: the window is there.
        #[allow(unsafe_code)]
        unsafe {
            ShowWindow(self.own, SW_SHOW);
            SetForegroundWindow(self.own);
        }
    }
    /// What has happened to it. All messages of the thread go out on the way, also those
    /// for the window and the timers of the plug-in.
    pub fn next(&mut self) -> Option<Event> {
        // No plug-in can keep the thread here for ever.
        for _ in 0..64 {
            // SAFETY: the message is ours, and is filled before it is read.
            #[allow(unsafe_code)]
            unsafe {
                let mut message = MSG::default();
                let any = std::ptr::null_mut();
                if PeekMessageW(&raw mut message, any, 0, 0, PM_REMOVE) == 0 {
                    break;
                }
                TranslateMessage(&raw const message);
                DispatchMessageW(&raw const message);
            }
        }
        loop {
            match SAID.with(|s| s.borrow_mut().pop_front())? {
                Event::Size(size) if size == self.size => {}
                Event::Size(size) => {
                    self.size = size;
                    return Some(Event::Size(size));
                }
                other => return Some(other),
            }
        }
    }
}
impl Drop for Frame {
    fn drop(&mut self) {
        // SAFETY: it is there until now.
        #[allow(unsafe_code)]
        unsafe {
            DestroyWindow(self.own);
        }
    }
}
