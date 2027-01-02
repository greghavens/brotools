//! What plug-ins may ask of Bro Tools, and the main thread that makes them.
use super::{
    audio::Clap,
    gui::Chores,
    load::load,
    pane::{Close, Pane, Said, Talk, View},
};
use brotools_hosting::{
    Result,
    clap::parts,
    helper::Opening,
    table::{Stamp, Table},
    wire::{BLOCK, KNOBS, Kind, Knob, LATEST, Pane as Told, STATE, Saved, Show, accepted},
};
#[cfg(unix)]
use clack_extensions::posix_fd::{FdFlags, HostPosixFd, HostPosixFdImpl};
use clack_extensions::{
    audio_ports::{
        AudioPortFlags, AudioPortInfoBuffer, AudioPortRescanFlags, HostAudioPorts,
        HostAudioPortsImpl, PluginAudioPorts,
    },
    gui::{GuiSize, HostGui, HostGuiImpl, PluginGui},
    latency::{HostLatency, HostLatencyImpl, PluginLatency},
    log::{HostLog, HostLogImpl, LogSeverity},
    note_ports::{NoteDialect, NotePortInfoBuffer, PluginNotePorts},
    params::{
        HostParams, HostParamsImplMainThread, HostParamsImplShared, ParamClearFlags,
        ParamInfoBuffer, ParamInfoFlags, ParamRescanFlags, PluginParams,
    },
    state::{HostState, HostStateImpl, PluginState},
    thread_check::{HostThreadCheck, HostThreadCheckImpl},
    timer::{HostTimer, HostTimerImpl, TimerId},
};
use clack_host::{
    events::{Pckn, event_types::ParamValueEvent, io::EventBuffer},
    prelude::*,
    process::StoppedPluginAudioProcessor,
    utils::ClapId,
};
use rtrb::{Consumer, Producer, RingBuffer};
#[cfg(unix)]
use std::os::fd::RawFd;
use std::{
    collections::BTreeSet,
    ffi::{CStr, CString},
    io::Write,
    path::Path,
    sync::{
        Arc, OnceLock,
        atomic::{
            AtomicBool, AtomicU64,
            Ordering::{Acquire, Relaxed},
        },
        mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender, channel, sync_channel},
    },
    thread::{self, ThreadId},
    time::Duration,
};

/// How often the main thread looks for what a plug-in asked of it.
const LOOK: Duration = Duration::from_millis(5);
/// More ports than this, or channels in one, make no sense here.
const PORTS: u32 = 32;
const CHANNELS: u32 = 64;

pub(super) const ENDED: &str = "the main thread of the helper has ended";

/// What a plug-in has asked for, from any thread.
#[derive(Default)]
pub(super) struct Wishes {
    /// To be called on the main thread.
    call: AtomicBool,
    /// To be stopped and started again, as something about it changes.
    pub restart: AtomicBool,
    /// Its state is another one than it has said.
    pub changed: AtomicBool,
    /// Its controls are others, or stand elsewhere.
    scan: AtomicBool,
    /// The last edit of a control that it has.
    pub had: Arc<AtomicU64>,
    /// Its window has closed by itself.
    pub closed: AtomicBool,
    pub chores: Chores,
    main: OnceLock<ThreadId>,
    pub audio: OnceLock<ThreadId>,
}
/// Makes what the thread of the audio takes up, and keeps each until that has let go of it.
pub(super) struct Maker<T> {
    to: Producer<Arc<T>>,
    pub kept: Vec<Arc<T>>,
    count: u64,
    /// The last edit that the plug-in has.
    had: Arc<AtomicU64>,
}
impl<T> Maker<T> {
    pub fn new(had: Arc<AtomicU64>) -> (Self, Consumer<Arc<T>>) {
        let (to, from) = RingBuffer::new(4);
        let own = Self {
            to,
            kept: vec![],
            count: 0,
            had,
        };
        (own, from)
    }
    /// For the next one. Take it ahead of all that goes into that.
    pub fn stamp(&mut self) -> Stamp {
        self.count += 1;
        Stamp {
            number: self.count,
            seen: self.had.load(Acquire),
        }
    }
    pub fn keep(&mut self, own: T) -> Arc<T> {
        let own = Arc::new(own);
        self.kept.push(own.clone());
        own
    }
    /// Hands it over, if there is room. Otherwise it is to be made again later.
    pub fn give(&mut self, make: impl FnOnce() -> T) -> bool {
        if self.to.is_full() {
            return false;
        }
        let own = self.keep(make());
        self.to.push(own).is_ok()
    }
    /// Lets go of those that nobody has any more.
    pub fn sweep(&mut self, spent: impl Fn(&T) -> bool) {
        self.kept
            .retain(|own| Arc::strong_count(own) > 1 || !spent(own));
    }
}
pub(super) struct Shared(Arc<Wishes>);
impl SharedHandler<'_> for Shared {
    fn request_restart(&self) {
        self.0.restart.store(true, Relaxed);
    }
    // Its audio is always processed.
    fn request_process(&self) {}
    fn request_callback(&self) {
        self.0.call.store(true, Relaxed);
    }
}
impl HostLogImpl for Shared {
    fn log(&self, severity: LogSeverity, message: &str) {
        eprintln!(
            "{severity}: {}",
            message.chars().take(1000).collect::<String>()
        );
    }
}
impl HostThreadCheckImpl for Shared {
    fn is_main_thread(&self) -> bool {
        self.0.main.get() == Some(&thread::current().id())
    }
    fn is_audio_thread(&self) -> bool {
        self.0.audio.get() == Some(&thread::current().id())
    }
}
pub(super) struct Own<'a>(&'a Shared);
impl<'a> MainThreadHandler<'a> for Own<'a> {}
impl HostLatencyImpl for Own<'_> {
    // It may only change while the plug-in is stopped, and is read again then.
    fn changed(&self) {}
}
impl HostStateImpl for Own<'_> {
    fn mark_dirty(&self) {
        self.0.0.changed.store(true, Relaxed);
    }
}
impl HostAudioPortsImpl for Own<'_> {
    fn is_rescan_flag_supported(&self, flag: AudioPortRescanFlags) -> bool {
        flag == AudioPortRescanFlags::NAMES
    }
    fn rescan(&self, flags: AudioPortRescanFlags) {
        // Other channels take other buffers, which come with a new start.
        if flags != AudioPortRescanFlags::NAMES {
            self.0.request_restart();
        }
    }
}
impl HostGuiImpl for Shared {
    fn resize_hints_changed(&self) {}
    fn request_resize(&self, size: GuiSize) -> std::result::Result<(), HostError> {
        self.0.chores.want(size);
        Ok(())
    }
    // Only a hand opens it, and it is never hidden for long.
    fn request_show(&self) -> std::result::Result<(), HostError> {
        Err(HostError::Message("only the user opens it"))
    }
    fn request_hide(&self) -> std::result::Result<(), HostError> {
        self.0.closed.store(true, Relaxed);
        Ok(())
    }
    fn closed(&self, _: bool) {
        self.0.closed.store(true, Relaxed);
    }
}
impl HostTimerImpl for Own<'_> {
    fn register_timer(&self, every: u32) -> std::result::Result<TimerId, HostError> {
        let id = self.0.0.chores.add(every);
        id.ok_or(HostError::Message("there are too many timers"))
    }
    fn unregister_timer(&self, id: TimerId) -> std::result::Result<(), HostError> {
        match self.0.0.chores.remove(id) {
            true => Ok(()),
            false => Err(HostError::Message("there is no such timer")),
        }
    }
}
#[cfg(unix)]
impl HostPosixFdImpl for Own<'_> {
    fn register_fd(&self, file: RawFd, flags: FdFlags) -> std::result::Result<(), HostError> {
        match self.0.0.chores.watch(file, flags) {
            true => Ok(()),
            false => Err(HostError::Message("it cannot be waited for")),
        }
    }
    fn modify_fd(&self, file: RawFd, flags: FdFlags) -> std::result::Result<(), HostError> {
        self.register_fd(file, flags)
    }
    fn unregister_fd(&self, file: RawFd) -> std::result::Result<(), HostError> {
        match self.0.0.chores.forget(file) {
            true => Ok(()),
            false => Err(HostError::Message("nobody waits for it")),
        }
    }
}
impl HostParamsImplShared for Shared {
    // Every block has its events, so there is no need for one without audio.
    fn request_flush(&self) {}
}
impl HostParamsImplMainThread for Own<'_> {
    fn rescan(&self, _: ParamRescanFlags) {
        self.0.0.scan.store(true, Relaxed);
    }
    fn clear(&self, _: ClapId, _: ParamClearFlags) {}
}
pub(super) struct Tools;
impl HostHandlers for Tools {
    type Shared<'a> = Shared;
    type MainThread<'a> = Own<'a>;
    type AudioProcessor<'a> = ();
    fn declare_extensions(all: &mut HostExtensions<Self>, _: &Self::Shared<'_>) {
        all.register::<HostLog>()
            .register::<HostThreadCheck>()
            .register::<HostLatency>()
            .register::<HostAudioPorts>()
            .register::<HostParams>()
            .register::<HostState>()
            .register::<HostGui>()
            .register::<HostTimer>();
        #[cfg(unix)]
        all.register::<HostPosixFd>();
    }
}
pub(super) type Stopped = StoppedPluginAudioProcessor<Tools>;

/// The channels of every port, and which port is the main one.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Ports {
    pub channels: Vec<usize>,
    pub main: usize,
    /// The first that is beside the way of the track, and what it is called.
    pub key: Option<(usize, String)>,
}
/// How one takes notes. CLAP has a way of its own beside MIDI.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Hears {
    pub clap: bool,
    pub midi: bool,
}
/// A plug-in that is ready to play.
pub(super) struct Ready {
    pub audio: Stopped,
    pub latency: u32,
    pub ports: [Ports; 2],
    pub hears: Hears,
    pub table: Arc<Table>,
}
/// What a key input is called, which is never nothing.
pub(super) fn key_name(name: &[u8]) -> String {
    let name = String::from_utf8_lossy(name);
    let name = name
        .chars()
        .filter(|c| !c.is_control())
        .take(brotools_hosting::clap::LONG);
    let name = name.collect::<String>();
    match name.trim() {
        "" => "Side Chain".into(),
        name => name.into(),
    }
}
/// Puts the sound of a track into the first channels that there are.
pub(super) fn spread<T: AsMut<[f32]>>(to: &mut [T], from: &[[f32; 2]; BLOCK]) {
    match to {
        [] => {}
        [one] => {
            for (x, frame) in one.as_mut().iter_mut().zip(from) {
                *x = (frame[0] + frame[1]) / 2.;
            }
        }
        [left, right, ..] => {
            for (side, to) in [left, right].into_iter().enumerate() {
                let to = to.as_mut().iter_mut().zip(from);
                to.for_each(|(x, frame)| *x = frame[side]);
            }
        }
    }
}
/// Sets a control, from this frame of the next block on.
pub(super) fn turn(id: u32, at: usize, value: f64) -> Option<ParamValueEvent> {
    Some(ParamValueEvent::new(
        at as u32,
        ClapId::from_raw(id)?,
        Pckn::match_all(),
        value,
    ))
}
/// How to open one, for another thread.
pub(super) struct Whole {
    name: String,
    rate: u32,
    state: Option<Vec<u8>>,
    values: Vec<(u32, f64)>,
}
/// Takes what a plug-in writes, up to the most that a state may have.
#[derive(Default)]
struct Limited {
    all: Vec<u8>,
    full: bool,
}
impl Write for Limited {
    fn write(&mut self, part: &[u8]) -> std::io::Result<usize> {
        self.full |= part.len() > STATE - self.all.len();
        if self.full {
            return Err(std::io::ErrorKind::StorageFull.into());
        }
        self.all.extend(part);
        Ok(part.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
/// Makes the window of a plug-in, on the main thread.
pub(super) type Make = Box<dyn FnOnce() -> Result<Box<dyn View>> + Send>;
/// The same with what it wishes, and later lists of its controls.
type Opened = (Ready, Arc<Wishes>, Consumer<Arc<Table>>);
/// What the audio thread asks of the main one.
pub(super) enum Word {
    Open(Whole, SyncSender<Result<Opened>>),
    Save(SyncSender<Saved>),
    /// Stop it here, start it again and give it back.
    Again(Stopped, SyncSender<Result<Ready>>),
    Close(Stopped),
    /// For the other formats, which keep their plug-in themselves.
    Call(Box<dyn FnOnce() + Send>),
    /// Opens the window of the plug-in, or brings it to the front. Without a view of its own
    /// that is the one of the CLAP plug-in.
    Show(Show, Option<Make>, Talk),
    /// Whoever asks for it is told. Without that it is the end of the plug-in.
    Hide(Option<Close>),
    /// Done again and again, until it returns false.
    Watch(Box<dyn FnMut() -> bool + Send>),
}
/// Where the audio thread asks for plug-ins.
#[derive(Clone)]
pub(super) struct Door(pub(super) Sender<Word>);
impl Door {
    pub fn open(&self, how: Opening) -> Result<Clap> {
        let (answer, answered) = sync_channel(1);
        let whole = Whole {
            name: how.name.into(),
            rate: how.rate,
            state: how.state.map(Into::into),
            values: how.values.into(),
        };
        self.0.send(Word::Open(whole, answer)).map_err(|_| ENDED)?;
        let (ready, wishes, tables) = answered.recv().map_err(|_| ENDED)??;
        Clap::new(ready, how.rate, (wishes, tables), self.0.clone())
    }
}
/// The main thread of the helper.
pub(super) struct Main(Receiver<Word>);
pub(super) struct One {
    pub instance: PluginInstance<Tools>,
    pub wishes: Arc<Wishes>,
    /// Its window, and whether that is one by itself.
    pub view: Option<(PluginGui, bool)>,
    maker: Maker<Table>,
    rate: u32,
}
/// The window that is open, with its view if that is not the plug-in itself.
#[derive(Default)]
struct Open(Option<Pane>, Option<Box<dyn View>>);
impl Open {
    fn show(&mut self, own: &mut Option<One>, show: &Show, make: Option<Make>, talk: Talk) {
        if let Some(pane) = &mut self.0 {
            if let Some(view) = view(&mut self.1, own) {
                pane.raise(view, show.number);
            }
            return;
        }
        let none = |why: String| talk.say(Said::Pane(show.number, Told::None(why)));
        self.1 = match make.map(|m| m()).transpose() {
            Ok(view) => view,
            Err(e) => return none(e.to_string()),
        };
        self.0 = match view(&mut self.1, own) {
            Some(view) => Pane::open(view, show, talk),
            None => return none("there is no plug-in".into()),
        };
        if self.0.is_none() {
            self.1 = None;
        }
    }
    fn hide(&mut self, own: &mut Option<One>) {
        if let Some((mut pane, view)) = self.0.take().zip(view(&mut self.1, own)) {
            pane.close(view);
        }
        self.1 = None;
    }
    fn turn(&mut self, own: &mut Option<One>) {
        if let Some((pane, view)) = self.0.as_mut().zip(view(&mut self.1, own))
            && !pane.turn(view)
        {
            (self.0, self.1) = (None, None);
        }
    }
}
fn view<'a>(
    other: &'a mut Option<Box<dyn View>>,
    own: &'a mut Option<One>,
) -> Option<&'a mut dyn View> {
    match other {
        Some(view) => Some(&mut **view),
        None => own.as_mut().map(|one| one as &mut dyn View),
    }
}
impl Main {
    pub fn new() -> (Self, Door) {
        let (ask, asked) = channel();
        (Self(asked), Door(ask))
    }
    /// Serves one plug-in after the other until every door is gone.
    pub fn serve(self) {
        let mut own: Option<One> = None;
        let mut watched = Vec::<Box<dyn FnMut() -> bool + Send>>::new();
        let mut open = Open::default();
        loop {
            match self.0.recv_timeout(LOOK) {
                Ok(Word::Open(whole, answer)) => {
                    let made = One::open(&whole).map(|(one, ready, tables)| {
                        let wishes = one.wishes.clone();
                        own = Some(one);
                        (ready, wishes, tables)
                    });
                    let _ = answer.send(made);
                }
                Ok(Word::Again(audio, answer)) => {
                    let one = own.as_mut().ok_or("there is no plug-in".into());
                    let _ = answer.send(one.and_then(|one| {
                        one.instance.deactivate(audio);
                        one.ready()
                    }));
                }
                Ok(Word::Call(call)) => call(),
                Ok(Word::Watch(look)) => watched.push(look),
                Ok(Word::Save(answer)) => {
                    let saved = own.as_mut().map_or(Saved::Nothing, One::save);
                    let _ = answer.send(saved);
                }
                Ok(Word::Show(show, make, talk)) => open.show(&mut own, &show, make, talk),
                Ok(Word::Hide(close)) => {
                    open.hide(&mut own);
                    if let Some(close) = close {
                        close.done();
                    }
                }
                Ok(Word::Close(audio)) => {
                    open.hide(&mut own);
                    if let Some(mut one) = own.take() {
                        one.instance.deactivate(audio);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return open.hide(&mut own),
            }
            open.turn(&mut own);
            if let Some(one) = &mut own {
                one.chores();
            }
            #[cfg(target_os = "macos")]
            super::auc::turn();
            watched.retain_mut(|look| look());
            if let Some(one) = &mut own
                && one.wishes.call.swap(false, Relaxed)
            {
                one.instance.call_on_main_thread_callback();
            }
            if let Some(one) = &mut own {
                one.maker.sweep(|_| true);
            }
            if let Some(one) = &mut own
                && one.wishes.scan.swap(false, Relaxed)
            {
                let stamp = one.maker.stamp();
                let (knobs, omitted) = one.knobs();
                if !one.maker.give(|| Table::new(knobs, omitted, stamp)) {
                    one.wishes.scan.store(true, Relaxed);
                }
            }
        }
    }
}
pub(super) fn info() -> Result<HostInfo> {
    let version = env!("CARGO_PKG_VERSION");
    let site = "https://greghavens.github.io/brotools/";
    Ok(HostInfo::new("Bro Tools", "Bro Tools", site, version)?)
}

fn instantiate(
    entry: &PluginEntry,
    id: &CStr,
    host: &HostInfo,
) -> Result<(PluginInstance<Tools>, Arc<Wishes>)> {
    let wishes = Arc::new(Wishes::default());
    let _ = wishes.main.set(thread::current().id());
    let shared = Shared(wishes.clone());
    let made = PluginInstance::<Tools>::new(|_| shared, |s| Own(s), entry, id, host);
    let instance = made.map_err(|e| format!("{}: {e}", id.to_string_lossy()))?;
    Ok((instance, wishes))
}

pub(super) fn snapshot(
    entry: &PluginEntry,
    id: &CStr,
    host: &HostInfo,
    location: clack_extensions::preset_discovery::prelude::Location<'_>,
    key: Option<&CStr>,
) -> Option<brotools_hosting::presets::State> {
    use clack_extensions::preset_discovery::prelude::PluginPresetLoad;
    let (mut instance, _) = instantiate(entry, id, host).ok()?;
    let plugin = instance.plugin_handle();
    plugin
        .get_extension::<PluginPresetLoad>()?
        .load_from_location(&plugin, location, key)
        .ok()?;
    let mut all = Limited::default();
    plugin
        .get_extension::<PluginState>()?
        .save(&plugin, &mut all)
        .ok()?;
    if all.full || all.all.is_empty() {
        return None;
    }
    Some(brotools_hosting::presets::State(all.all.into()))
}
impl One {
    fn open(how: &Whole) -> Result<(Self, Ready, Consumer<Arc<Table>>)> {
        let (id, file) = parts(&how.name).ok_or("this names no plug-in")?;
        let entry = load(Path::new(file))?;
        let id = CString::new(id)?;
        let (instance, wishes) = instantiate(&entry, &id, &info()?)?;
        let (maker, tables) = Maker::new(wishes.had.clone());
        let mut own = Self {
            instance,
            wishes,
            view: None,
            maker,
            rate: how.rate,
        };
        if let Some(state) = &how.state {
            own.load(state)?;
        }
        own.set(&how.values);
        let ready = own.ready()?;
        Ok((own, ready, tables))
    }
    fn save(&mut self) -> Saved {
        let plugin = self.instance.plugin_handle();
        let Some(state) = plugin.get_extension::<PluginState>() else {
            return Saved::Nothing;
        };
        let mut all = Limited::default();
        match state.save(&plugin, &mut all) {
            // Whatever the plug-in makes of it, a part is of no use.
            _ if all.full => Saved::Failed("the state is too large".into()),
            Ok(()) => Saved::State(all.all.into()),
            Err(e) => Saved::Failed(e.to_string()),
        }
    }
    /// If it cannot take back its state, going on would soon replace it by another.
    fn load(&mut self, mut state: &[u8]) -> Result<()> {
        let plugin = self.instance.plugin_handle();
        let own = plugin.get_extension::<PluginState>();
        let own = own.ok_or("the plug-in takes back no state")?;
        Ok(own.load(&plugin, &mut state)?)
    }
    /// Sets controls before it starts, as its delay can depend on them.
    /// They keep to the same rule as those that a hand moves.
    fn set(&mut self, values: &[(u32, f64)]) {
        let values = accepted(&self.knobs().0, values);
        let mut events = EventBuffer::new();
        for event in values.iter().filter_map(|&(id, value)| turn(id, 0, value)) {
            events.push(&event);
        }
        let Some(mut plugin) = self.instance.inactive_plugin_handle() else {
            return;
        };
        let Some(all) = plugin.get_extension::<PluginParams>() else {
            return;
        };
        let mut said = EventBuffer::new();
        all.flush(
            &mut plugin,
            &InputEvents::from_buffer(&events),
            &mut OutputEvents::from_buffer(&mut said),
        );
    }
    /// Its controls, and how many are left out, as their numbers make no sense or
    /// another has the same.
    fn knobs(&mut self) -> (Vec<Knob>, u32) {
        let plugin = self.instance.plugin_handle();
        let Some(all) = plugin.get_extension::<PluginParams>() else {
            return (vec![], 0);
        };
        let text = |s: &[u8]| -> String {
            let s = String::from_utf8_lossy(s);
            s.chars().filter(|c| !c.is_control()).collect()
        };
        let count = all.count(&plugin);
        let knob = |n| {
            let mut room = ParamInfoBuffer::new();
            let own = all.get_info(&plugin, n, &mut room)?;
            let is = |flag| own.flags.contains(flag);
            let mut knob = Knob {
                id: own.id.get(),
                name: text(own.name),
                group: text(own.module),
                least: own.min_value,
                most: own.max_value,
                start: own.default_value,
                now: own.default_value,
                kind: Kind {
                    steps: is(ParamInfoFlags::IS_STEPPED),
                    automated: is(ParamInfoFlags::IS_AUTOMATABLE),
                    hidden: is(ParamInfoFlags::IS_HIDDEN),
                    shows: is(ParamInfoFlags::IS_READONLY),
                },
                words: Default::default(),
            };
            // Where it stands can lie a little beside what it can be.
            let now = all.get_value(&plugin, own.id).filter(|x| x.is_finite());
            if let Some(now) = now.filter(|_| knob.is_sound()) {
                knob.now = knob.fits(now);
            }
            knob.is_sound().then_some(knob)
        };
        let mut seen = BTreeSet::new();
        let knobs = (0..count.min(KNOBS as u32)).filter_map(knob);
        let knobs = knobs.filter(|k| seen.insert(k.id)).collect::<Vec<_>>();
        let omitted = count - knobs.len() as u32;
        (knobs, omitted)
    }
    /// Starts it, and reads all that may only change while it is stopped.
    fn ready(&mut self) -> Result<Ready> {
        self.wishes.restart.store(false, Relaxed);
        let hears = self.hears();
        let ports = [self.ports(true, hears)?, self.ports(false, hears)?];
        let block = BLOCK as u32;
        let how = PluginAudioConfiguration {
            sample_rate: f64::from(self.rate),
            min_frames_count: block,
            max_frames_count: block,
        };
        let stamp = self.maker.stamp();
        let (knobs, omitted) = self.knobs();
        self.wishes.scan.store(false, Relaxed);
        let audio = self.instance.activate(|_, _| (), how)?;
        let plugin = self.instance.plugin_handle();
        let late = plugin.get_extension::<PluginLatency>();
        let latency = late.map_or(0, |l| l.get(&plugin));
        if latency > LATEST {
            self.instance.deactivate(audio);
            return Err(format!("a delay of {latency} frames is too long").into());
        }
        Ok(Ready {
            audio,
            latency,
            ports,
            hears,
            table: self.maker.keep(Table::new(knobs, omitted, stamp)),
        })
    }
    /// How its first input for notes takes them.
    fn hears(&mut self) -> Hears {
        let plugin = self.instance.plugin_handle();
        let all = plugin.get_extension::<PluginNotePorts>();
        let mut room = NotePortInfoBuffer::new();
        let all = all.filter(|a| a.count(&plugin, true) > 0);
        let port = all.and_then(|a| a.get(&plugin, 0, true, &mut room));
        port.map_or(Hears::default(), |port| {
            let has = |own| port.supported_dialects.supports(own);
            let midi = has(NoteDialect::Midi) || has(NoteDialect::MidiMpe);
            let clap = has(NoteDialect::Clap);
            // What it likes best.
            let other = midi && port.preferred_dialect != Some(NoteDialect::Clap);
            Hears {
                clap: clap && !other,
                midi,
            }
        })
    }
    /// Its ports, one of which is the main one. Which that is has to be clear, or the
    /// track would go through a side chain.
    fn ports(&mut self, input: bool, hears: Hears) -> Result<Ports> {
        let plugin = self.instance.plugin_handle();
        let way = if input { "input" } else { "output" };
        let all = plugin.get_extension::<PluginAudioPorts>();
        let all = all.ok_or("it processes no audio")?;
        let count = all.count(&plugin, input);
        let plays = hears != Hears::default();
        if count == 0 && !(plays && input) || count > PORTS {
            return Err(format!("it has {count} audio {way}s").into());
        }
        let mut ports = Ports::default();
        let (mut main, mut names) = (vec![], vec![]);
        for n in 0..count {
            let mut room = AudioPortInfoBuffer::new();
            let port = all.get(&plugin, n, input, &mut room);
            let port = port.ok_or("it does not tell its audio ports")?;
            if port.channel_count > CHANNELS {
                return Err(format!("an audio {way} has {} channels", port.channel_count).into());
            }
            if port.flags.contains(AudioPortFlags::IS_MAIN) {
                main.push(n as usize);
            }
            names.push(key_name(port.name));
            ports.channels.push(port.channel_count as usize);
        }
        ports.main = match (&main[..], count) {
            ([one], _) => *one,
            // There is no other.
            ([], 1) => 0,
            // One that sounds its notes needs no sound, and the first of its outputs is heard.
            ([], _) if plays => {
                if input {
                    ports.main = usize::MAX;
                    return Ok(ports);
                }
                0
            }
            (all, _) => {
                let many = all.len();
                return Err(format!("{many} of its {count} audio {way}s are the main one").into());
            }
        };
        // Only another one can be for a key.
        let others = names.into_iter().enumerate();
        let mut others = others.filter(|(n, _)| *n != ports.main && ports.channels[*n] > 0);
        ports.key = others.next();
        match ports.channels[ports.main] {
            1 | 2 => Ok(ports),
            n => Err(format!("its main {way} has {n} channels, not one or two").into()),
        }
    }
}
