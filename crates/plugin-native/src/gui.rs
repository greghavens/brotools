//! The windows of CLAP plug-ins, and their timers and files that wait for something.
use super::{
    frame::Frame,
    host::One,
    pane::{Opened, Size, View},
};
use brotools_hosting::{Result, wire::Show};
use clack_extensions::{
    gui::{GuiApiType, GuiConfiguration, GuiSize, PluginGui, Window},
    timer::{PluginTimer, TimerId},
};
use std::{
    ffi::CString,
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

/// What a plug-in has asked for beside its audio. Only the main thread has it, but for the
/// size, which any thread may ask for.
#[derive(Default)]
pub struct Chores {
    timers: Mutex<(u32, Vec<Timer>)>,
    #[cfg(unix)]
    files: Mutex<(u64, Vec<File>)>,
    /// Both numbers in one, or zero.
    size: AtomicU64,
}
/// Each has a number of its own, by which it is found again right before it is called.
#[cfg(unix)]
#[derive(Clone, Copy)]
struct File {
    file: std::os::fd::RawFd,
    flags: clack_extensions::posix_fd::FdFlags,
    number: u64,
}
struct Timer {
    id: u32,
    every: Duration,
    next: Instant,
}
/// More make no sense, and each is looked at all the time.
const MOST: usize = 256;
pub(super) fn lock<T>(own: &Mutex<T>) -> MutexGuard<'_, T> {
    own.lock().unwrap_or_else(PoisonError::into_inner)
}
impl Chores {
    pub fn want(&self, size: GuiSize) {
        let both = u64::from(size.width) << 32 | u64::from(size.height);
        self.size.store(both, Relaxed);
    }
    fn wanted(&self) -> Option<Size> {
        let both = self.size.swap(0, Relaxed);
        (both != 0).then_some(((both >> 32) as u32, both as u32))
    }
    /// Another one may have taken it back a moment ago.
    fn has(&self, id: TimerId) -> bool {
        lock(&self.timers).1.iter().any(|t| t.id == id.0)
    }
    pub fn add(&self, every: u32) -> Option<TimerId> {
        let mut own = lock(&self.timers);
        if own.1.len() >= MOST {
            return None;
        }
        own.0 += 1;
        let (id, every) = (own.0, Duration::from_millis(every.max(5).into()));
        let next = Instant::now() + every;
        own.1.push(Timer { id, every, next });
        Some(TimerId(id))
    }
    pub fn remove(&self, id: TimerId) -> bool {
        let mut own = lock(&self.timers);
        let count = own.1.len();
        own.1.retain(|t| t.id != id.0);
        own.1.len() < count
    }
    /// Those that are due by now.
    fn due(&self) -> Vec<TimerId> {
        let now = Instant::now();
        let mut own = lock(&self.timers);
        let due = own.1.iter_mut().filter(|t| t.next <= now);
        let due = due.map(|t| {
            // One that came late does not come twice for that.
            t.next = now + t.every;
            TimerId(t.id)
        });
        due.collect()
    }
}
#[cfg(unix)]
mod files {
    use super::{Chores, File, MOST, lock};
    use clack_extensions::posix_fd::FdFlags;
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    use std::os::fd::RawFd;

    impl Chores {
        pub fn watch(&self, file: RawFd, flags: FdFlags) -> bool {
            let mut own = lock(&self.files);
            own.0 += 1;
            let number = own.0;
            own.1.retain(|f| f.file != file);
            let room = own.1.len() < MOST && file >= 0;
            if room {
                own.1.push(File {
                    file,
                    flags,
                    number,
                });
            }
            room
        }
        pub fn forget(&self, file: RawFd) -> bool {
            let all = &mut lock(&self.files).1;
            let count = all.len();
            all.retain(|f| f.file != file);
            all.len() < count
        }
        pub fn has_file(&self, number: u64) -> bool {
            lock(&self.files).1.iter().any(|f| f.number == number)
        }
        /// With the number of each.
        pub fn ready(&self) -> Vec<(u64, RawFd, FdFlags)> {
            let all = lock(&self.files).1.clone();
            let flags = |f: FdFlags| {
                let mut own = PollFlags::empty();
                own.set(PollFlags::IN, f.contains(FdFlags::READ));
                own.set(PollFlags::OUT, f.contains(FdFlags::WRITE));
                own
            };
            let said = ready(
                &all.iter()
                    .map(|f| (f.file, flags(f.flags)))
                    .collect::<Vec<_>>(),
            );
            let said = all.iter().zip(said).filter_map(|(f, is)| {
                let mut own = FdFlags::empty();
                own.set(FdFlags::READ, is.contains(PollFlags::IN));
                own.set(FdFlags::WRITE, is.contains(PollFlags::OUT));
                let bad = PollFlags::ERR | PollFlags::HUP;
                own.set(FdFlags::ERROR, is.intersects(bad));
                (!own.is_empty()).then_some((f.number, f.file, own))
            });
            said.collect()
        }
    }
    /// What can be done with each of these at this moment.
    pub fn ready(all: &[(RawFd, PollFlags)]) -> Vec<PollFlags> {
        // SAFETY: the plug-in has named them, and keeps them open until it takes them back.
        // The worst that one that is closed does is to be told as an error.
        #[allow(unsafe_code)]
        let own = |f: RawFd| unsafe { std::os::fd::BorrowedFd::borrow_raw(f) };
        let files = all.iter().map(|f| own(f.0)).collect::<Vec<_>>();
        let mut polls = files
            .iter()
            .zip(all)
            .map(|(f, (_, flags))| PollFd::new(f, *flags))
            .collect::<Vec<_>>();
        if polls.is_empty() || poll(&mut polls, Some(&Timespec::default())).is_err() {
            return vec![PollFlags::empty(); all.len()];
        }
        polls.iter().map(PollFd::revents).collect()
    }
}
#[cfg(unix)]
pub use files::ready;

fn api() -> GuiApiType<'static> {
    match () {
        () if cfg!(windows) => GuiApiType::WIN32,
        () if cfg!(target_os = "macos") => GuiApiType::COCOA,
        () => GuiApiType::X11,
    }
}
impl One {
    /// Its timers and files, whether it has a window or not.
    pub fn chores(&mut self) {
        let plugin = self.instance.plugin_handle();
        let chores = &self.wishes.chores;
        if let Some(own) = plugin.get_extension::<PluginTimer>() {
            for id in chores.due() {
                if chores.has(id) {
                    own.on_timer(&plugin, id);
                }
            }
        }
        #[cfg(unix)]
        if let Some(own) = plugin.get_extension::<clack_extensions::posix_fd::PluginPosixFd>() {
            for (number, file, flags) in chores.ready() {
                if chores.has_file(number) {
                    own.on_fd(&plugin, file, flags);
                }
            }
        }
    }
}
impl View for One {
    fn open(&mut self, show: &Show) -> Result<Opened> {
        let plugin = self.instance.plugin_handle();
        let gui = plugin.get_extension::<PluginGui>();
        let gui = gui.ok_or("the plug-in has no window of its own")?;
        let how = |is_floating| GuiConfiguration {
            api_type: api(),
            is_floating,
        };
        let floats = !gui.is_api_supported(&plugin, how(false));
        if floats && !gui.is_api_supported(&plugin, how(true)) {
            return Err("the plug-in has no window for this system".into());
        }
        gui.create(&plugin, how(floats))?;
        self.view = Some((gui, floats));
        self.wishes.chores.wanted();
        self.wishes.closed.store(false, Relaxed);
        if floats {
            let title = CString::new(show.title.replace('\0', " "))?;
            gui.suggest_title(&plugin, &title);
            if show.above != 0 && !cfg!(target_os = "macos") {
                // SAFETY: the window is that of Bro Tools, which stays as long as this does.
                #[allow(unsafe_code)]
                let _ = unsafe { gui.set_transient(&plugin, window(show.above)) };
            }
            gui.show(&plugin)?;
        } else {
            self.scale(show.scale);
        }
        let plugin = self.instance.plugin_handle();
        Ok(Opened {
            size: gui.get_size(&plugin).map(|s| (s.width, s.height)),
            resizes: gui.can_resize(&plugin),
            floats,
        })
    }
    fn scale(&mut self, by: f32) {
        let plugin = self.instance.plugin_handle();
        if let Some((gui, _)) = self.view.filter(|_| !api().uses_logical_size()) {
            // Not every one cares.
            let _ = gui.set_scale(&plugin, by.into());
        }
    }
    fn attach(&mut self, frame: &Frame) -> Result<()> {
        let plugin = self.instance.plugin_handle();
        let (gui, _) = self.view.ok_or("there is no window")?;
        // SAFETY: the window of ours is closed behind that of the plug-in, see `Pane`.
        #[allow(unsafe_code)]
        unsafe { gui.set_parent(&plugin, window(frame.handle())) }?;
        // Some are there without that.
        let _ = gui.show(&plugin);
        Ok(())
    }
    fn fit(&mut self, (width, height): Size, asked: bool) -> Size {
        let plugin = self.instance.plugin_handle();
        let Some((gui, _)) = self.view else {
            return (width, height);
        };
        let wanted = GuiSize { width, height };
        let now = || {
            let own = gui.get_size(&plugin);
            own.map_or((width, height), |s| (s.width, s.height))
        };
        if !gui.can_resize(&plugin) {
            // It has that size already if it has asked for it.
            return if asked { (width, height) } else { now() };
        }
        let size = gui.adjust_size(&plugin, wanted).unwrap_or(wanted);
        match gui.set_size(&plugin, size) {
            Ok(()) => (size.width, size.height),
            Err(_) => now(),
        }
    }
    fn wants(&mut self) -> Option<Size> {
        self.wishes.chores.wanted()
    }
    fn turn(&mut self) {}
    fn is_gone(&mut self) -> bool {
        self.wishes.closed.swap(false, Relaxed)
    }
    fn raise(&mut self) {
        let plugin = self.instance.plugin_handle();
        if let Some((gui, _)) = self.view {
            let _ = gui.show(&plugin);
        }
    }
    fn close(&mut self) {
        let plugin = self.instance.plugin_handle();
        if let Some((gui, _)) = self.view.take() {
            let _ = gui.hide(&plugin);
            gui.destroy(&plugin);
        }
    }
}
fn window(handle: u64) -> Window<'static, 'static> {
    match () {
        #[cfg(all(unix, not(target_os = "macos")))]
        () => Window::from_x11_handle(handle),
        #[cfg(not(all(unix, not(target_os = "macos"))))]
        () => Window::from_generic_ptr(api(), handle as usize as *mut std::ffi::c_void),
    }
}
