//! A plug-in for the tests: half the level, and whatever `BROTOOLS_TEST_PLUGIN`
//! asks for. It checks that it is called as CLAP demands.
use clack_extensions::{
    audio_ports::*, latency::*, note_ports::*, params::*, preset_discovery::prelude::*, state::*,
    tail::*, thread_check::*,
};
use clack_plugin::{
    entry::{EntryFactories, EntryLoadError},
    events::event_types::{
        MidiEvent, NoteOffEvent, NoteOnEvent, ParamGestureBeginEvent, ParamGestureEndEvent,
        ParamValueEvent, TransportEvent, TransportFlags,
    },
    prelude::*,
    stream::{InputStream, OutputStream},
    utils::Cookie,
};
use std::{
    collections::VecDeque,
    ffi::{CStr, CString},
    io::{Read, Write},
    sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
};

#[cfg(all(unix, not(target_os = "macos")))]
#[path = "../tests/face/mod.rs"]
mod face;
#[path = "../tests/tells/mod.rs"]
mod tells;

fn asked(what: &str) -> bool {
    std::env::var("BROTOOLS_TEST_PLUGIN").is_ok_and(|all| all.split(',').any(|w| w == what))
}
/// The controls: how loud, how late, one that only shows something, and one whose
/// numbers make no sense.
const LEVEL: u32 = 7;
const LATE: u32 = 9;
const SHOWS: u32 = 11;
const WRONG: u32 = 13;
/// Choosing one sets the level.
const PROGRAM: u32 = 20;

struct Gain;
struct Shared<'a> {
    host: HostSharedHandle<'a>,
    late: AtomicU32,
    /// 65,536 is all of it.
    level: AtomicU32,
    called: AtomicBool,
    /// What it has learnt by itself. No control shows it.
    learnt: AtomicU32,
    /// Its level only goes half as far.
    half: AtomicBool,
    tail: AtomicU32,
    /// What a hand did in the window: None on and off, or where it went.
    hands: std::sync::Mutex<Vec<(bool, Option<f64>)>>,
}
impl Shared<'_> {
    /// Whether this is the main thread, or else the audio thread.
    fn is_on(&self, main: bool) -> bool {
        let check = self.host.get_extension::<HostThreadCheck>().unwrap();
        let on = [
            check.is_main_thread(&self.host),
            check.is_audio_thread(&self.host),
        ];
        on == [Some(main), Some(!main)]
    }
}
impl Shared<'_> {
    /// What a hand did in the window.
    fn tell(&self, output: &mut OutputEvents) {
        for (on, to) in self.hands.lock().unwrap().drain(..) {
            let id = ClapId::new(LEVEL);
            let all = clack_plugin::events::Pckn::match_all();
            let _ = match (on, to) {
                (_, Some(to)) => (output).try_push(ParamValueEvent::new(0, id, all, to)),
                (true, None) => output.try_push(ParamGestureBeginEvent::new(0, id)),
                (false, None) => output.try_push(ParamGestureEndEvent::new(0, id)),
            };
        }
    }
    fn take(&self, events: &InputEvents) {
        for event in events {
            let Some(event) = event.as_event::<ParamValueEvent>() else {
                continue;
            };
            let id = event.param_id().map(|id| id.get());
            match id {
                Some(LEVEL) => self
                    .level
                    .store((event.value() * 65_536.).round() as u32, Relaxed),
                Some(PROGRAM) => self.level.store((event.value() * 4096.) as u32, Relaxed),
                Some(LATE) => self.late.store(event.value() as u32, Relaxed),
                _ => {}
            }
        }
    }
}
impl PluginMainThreadParams for Main<'_> {
    fn count(&self) -> u32 {
        6
    }
    fn get_info(&self, index: u32, writer: &mut ParamInfoWriter) {
        let auto = ParamInfoFlags::IS_AUTOMATABLE;
        let (id, name, most, start, flags) = match index {
            0 if self.0.half.load(Relaxed) => (LEVEL, "Level", 0.5, 0.5, auto),
            0 => (LEVEL, "Level", 1., 0.5, auto),
            1 => (LATE, "Late", 100., 0., ParamInfoFlags::IS_STEPPED),
            2 => (SHOWS, "Shows", 1., 0., ParamInfoFlags::IS_READONLY),
            3 => (PROGRAM, "Program", 16., 0., ParamInfoFlags::IS_STEPPED),
            // The same number once more.
            4 => (LATE, "Late", 1., 0., auto),
            _ => (WRONG, "Wrong", -1., 0., auto),
        };
        writer.set(&ParamInfo {
            id: ClapId::new(id),
            flags,
            cookie: Cookie::empty(),
            name: name.as_bytes(),
            module: b"Main/Sound",
            min_value: 0.,
            max_value: most,
            default_value: start,
        });
    }
    fn get_value(&self, id: ClapId) -> Option<f64> {
        (id.get() == LEVEL).then(|| f64::from(self.0.level.load(Relaxed)) / 65_536.)
    }
    fn value_to_text(
        &self,
        _: ClapId,
        value: f64,
        writer: &mut ParamDisplayWriter,
    ) -> std::fmt::Result {
        use std::fmt::Write;
        write!(writer, "{value}")
    }
    fn text_to_value(&self, _: ClapId, _: &std::ffi::CStr) -> Option<f64> {
        None
    }
    fn flush(&self, input: &InputEvents, _: &mut OutputEvents) {
        if self.0.is_on(true) {
            self.0.take(input);
        }
    }
}
impl PluginAudioProcessorParams for Audible<'_> {
    fn flush(&mut self, input: &InputEvents, output: &mut OutputEvents) {
        self.shared.take(input);
        self.shared.tell(output);
    }
}
impl<'a> PluginShared<'a> for Shared<'a> {}
struct Main<'a>(
    &'a Shared<'a>,
    HostMainThreadHandle<'a>,
    #[cfg(all(unix, not(target_os = "macos")))] std::cell::RefCell<Option<face::Face>>,
);
#[cfg(all(unix, not(target_os = "macos")))]
mod window {
    use super::*;
    use clack_extensions::{gui::*, timer::*};
    impl PluginTimerImpl for Main<'_> {
        fn on_timer(&self, _: TimerId) {
            let level = f64::from(self.0.level.load(Relaxed)) / 65_536.;
            let Some(face) = &mut *self.2.borrow_mut() else {
                return;
            };
            for hand in face.turn(level) {
                let hand = match hand {
                    face::Hand::On => (true, None),
                    face::Hand::Off => (false, None),
                    face::Hand::To(x) => {
                        self.0.level.store((x * 65_536.) as u32, Relaxed);
                        (true, Some(x))
                    }
                };
                self.0.hands.lock().unwrap().push(hand);
            }
        }
    }
    impl PluginGuiImpl for Main<'_> {
        fn is_api_supported(&self, how: GuiConfiguration) -> bool {
            how.api_type == GuiApiType::X11 && !how.is_floating
        }
        fn get_preferred_api(&self) -> Option<GuiConfiguration<'_>> {
            None
        }
        fn create(&self, _: GuiConfiguration) -> Result<(), PluginError> {
            let own = self.1.get_extension::<HostTimer>();
            own.unwrap().register_timer(&self.1, 20).unwrap();
            Ok(())
        }
        fn destroy(&self) {
            *self.2.borrow_mut() = None;
        }
        fn set_scale(&self, _: f64) -> Result<(), PluginError> {
            Ok(())
        }
        fn get_size(&self) -> Option<GuiSize> {
            let (width, height) = face::SIZE;
            Some(GuiSize { width, height })
        }
        fn can_resize(&self) -> bool {
            true
        }
        fn set_size(&self, size: GuiSize) -> Result<(), PluginError> {
            if let Some(face) = &mut *self.2.borrow_mut() {
                face.resize((size.width, size.height));
            }
            Ok(())
        }
        fn set_parent(&self, window: Window) -> Result<(), PluginError> {
            let parent = window.as_x11_handle().unwrap_or(0) as u32;
            *self.2.borrow_mut() = face::Face::new(parent);
            match self.2.borrow().is_some() {
                true => Ok(()),
                false => Err(PluginError::Message("there is no display")),
            }
        }
        fn set_transient(&self, _: Window) -> Result<(), PluginError> {
            Ok(())
        }
        fn show(&self) -> Result<(), PluginError> {
            Ok(())
        }
        fn hide(&self) -> Result<(), PluginError> {
            Ok(())
        }
    }
}
impl<'a> PluginMainThread<'a, Shared<'a>> for Main<'a> {
    fn on_main_thread(&self) {
        self.0.called.store(self.0.is_on(true), Relaxed);
        if asked("rescan") && !self.0.half.swap(true, Relaxed) {
            self.0.level.store(16_384, Relaxed);
            let own = self.1.get_extension::<HostParams>().unwrap();
            own.rescan(&self.1, ParamRescanFlags::INFO | ParamRescanFlags::VALUES);
        }
        if asked("learn") && self.0.learnt.swap(3, Relaxed) != 3 {
            let own = self.1.get_extension::<HostState>().unwrap();
            own.mark_dirty(&self.1);
        }
    }
}
/// The level and what it has learnt, with a mark ahead of them.
impl PluginStateImpl for Main<'_> {
    fn save(&self, output: &mut OutputStream) -> Result<(), PluginError> {
        if !self.0.is_on(true) || asked("full") {
            return Err(PluginError::Message("not now"));
        }
        if asked("huge") {
            // It does not care whether that goes well.
            while output.write_all(&[1; 1 << 16]).is_ok() {}
            return Ok(());
        }
        let numbers = [&self.0.level, &self.0.learnt].map(|n| n.load(Relaxed).to_le_bytes());
        output.write_all(b"gain")?;
        // Piece by piece, as many do.
        for byte in numbers.concat() {
            output.write_all(&[byte])?;
        }
        Ok(())
    }
    fn load(&self, input: &mut InputStream) -> Result<(), PluginError> {
        let mut all = vec![];
        input.read_to_end(&mut all)?;
        let own = all.strip_prefix(b"gain").filter(|_| self.0.is_on(true));
        let (Some([level, learnt]), 12) = (own.map(|own| own.as_chunks::<4>().0), all.len()) else {
            return Err(PluginError::Message("this is of somebody else"));
        };
        self.0.level.store(u32::from_le_bytes(*level), Relaxed);
        self.0.learnt.store(u32::from_le_bytes(*learnt), Relaxed);
        Ok(())
    }
}
impl PluginLatencyImpl for Main<'_> {
    fn get(&self) -> u32 {
        match self.0.is_on(true) {
            true => self.0.late.load(Relaxed),
            false => u32::MAX,
        }
    }
}
impl PluginAudioPortsImpl for Main<'_> {
    fn count(&self, input: bool) -> u32 {
        if (asked("instrument") || tells::plays()) && input {
            0
        } else {
            2
        }
    }
    fn get(&self, index: u32, input: bool, writer: &mut AudioPortInfoWriter) {
        // The main one is not always the first.
        let main = index == 1 || asked("two");
        let channels = match (main, asked("mono")) {
            (true, true) => 1,
            (true, false) => 2,
            _ => 3,
        };
        let flags = if main && !asked("none") {
            AudioPortFlags::IS_MAIN
        } else {
            AudioPortFlags::empty()
        };
        writer.set(&AudioPortInfo {
            id: ClapId::new(index + if input { 0 } else { 10 }),
            name: b"port",
            channel_count: channels,
            flags,
            port_type: None,
            in_place_pair: None,
        });
    }
}
impl PluginNotePortsImpl for Main<'_> {
    fn count(&self, input: bool) -> u32 {
        u32::from(input)
    }
    fn get(&self, _: u32, _: bool, writer: &mut NotePortInfoWriter) {
        writer.set(&NotePortInfo {
            id: ClapId::new(1),
            name: b"notes",
            supported_dialects: NoteDialects::CLAP | NoteDialects::MIDI,
            preferred_dialect: Some(NoteDialect::Clap),
        });
    }
}
impl Plugin for Gain {
    type AudioProcessor<'a> = Audible<'a>;
    type Shared<'a> = Shared<'a>;
    type MainThread<'a> = Main<'a>;
    fn declare_extensions(all: &mut PluginExtensions<Self>, _: Option<&Shared>) {
        all.register::<PluginLatency>()
            .register::<PluginAudioPorts>()
            .register::<PluginParams>()
            .register::<PluginPresetLoad>()
            .register::<PluginTail>();
        if tells::plays() {
            all.register::<PluginNotePorts>();
        }
        if !asked("forgets") {
            all.register::<PluginState>();
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        all.register::<clack_extensions::gui::PluginGui>()
            .register::<clack_extensions::timer::PluginTimer>();
    }
}
impl DefaultPluginFactory for Gain {
    fn get_descriptor() -> PluginDescriptor {
        // What happens as it is looked into goes by the name of its file.
        let file = std::env::args().next_back().unwrap_or_default();
        if file.ends_with("crash.clap") {
            std::process::abort();
        }
        while file.ends_with("hang.clap") {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
        PluginDescriptor::new("org.brotools.test.gain", "Test\nGain")
            .with_vendor("Bro Tools")
            .with_version("1.2")
            .with_features([if tells::plays() {
                c"instrument"
            } else {
                c"audio-effect"
            }])
    }
    fn new_shared(host: HostSharedHandle<'_>) -> Result<Shared<'_>, PluginError> {
        // This must not get in the way of what the helper says.
        println!("\0BTHELP\nhello");
        if asked("refuse") {
            return Err(PluginError::Message("not today"));
        }
        Ok(Shared {
            host,
            late: AtomicU32::new(if asked("late") { 64 } else { 0 }),
            level: AtomicU32::new(32_768),
            called: AtomicBool::new(false),
            learnt: AtomicU32::new(0),
            half: AtomicBool::new(false),
            tail: AtomicU32::new(100),
            hands: std::sync::Mutex::default(),
        })
    }
    fn new_main_thread<'a>(
        host: HostMainThreadHandle<'a>,
        shared: &'a Shared<'a>,
    ) -> Result<Main<'a>, PluginError> {
        Ok(Main(
            shared,
            host,
            #[cfg(all(unix, not(target_os = "macos")))]
            std::cell::RefCell::default(),
        ))
    }
}
/// What CLAP says, if it says all of it.
fn heard(event: &TransportEvent) -> Option<tells::Heard> {
    use TransportFlags as F;
    let all = F::HAS_TEMPO | F::HAS_BEATS_TIMELINE | F::HAS_SECONDS_TIMELINE;
    let is = |flag| event.flags.contains(flag);
    let cycle = [event.loop_start_beats, event.loop_end_beats].map(|b| b.to_float());
    is(all | F::HAS_TIME_SIGNATURE).then(|| tells::Heard {
        frame: (event.song_pos_seconds.to_float() * 48_000.).round() as i64,
        quarter: event.song_pos_beats.to_float(),
        tempo: event.tempo,
        bar: event.bar_start.to_float(),
        bars: event.bar_number.into(),
        meter: [
            event.time_signature_numerator.into(),
            event.time_signature_denominator.into(),
        ],
        plays: is(F::IS_PLAYING),
        records: is(F::IS_RECORDING),
        cycle: is(F::IS_LOOP_ACTIVE).then_some(cycle),
    })
}
struct Audible<'a> {
    shared: &'a Shared<'a>,
    count: u64,
    /// The time of the block before.
    time: Option<u64>,
    line: VecDeque<[f32; 2]>,
    keys: tells::Keys,
}
impl<'a> PluginAudioProcessor<'a, Shared<'a>, Main<'a>> for Audible<'a> {
    fn activate(
        _: HostAudioProcessorHandle<'a>,
        _: &Main<'a>,
        shared: &'a Shared<'a>,
        how: PluginAudioConfiguration,
    ) -> Result<Self, PluginError> {
        if how.sample_rate != 48_000. || !shared.is_on(true) {
            return Err(PluginError::Message("started in a wrong way"));
        }
        // One that cannot start a second time.
        if shared.called.load(Relaxed) && asked("stuck") {
            return Err(PluginError::Message("it is stuck"));
        }
        // The second start is as it has asked for.
        if shared.called.load(Relaxed) && asked("restart") {
            shared.late.store(32, Relaxed);
        }
        let late = shared.late.load(Relaxed) as usize;
        Ok(Self {
            shared,
            count: 0,
            time: None,
            line: vec![[0.; 2]; late].into(),
            keys: tells::Keys::new(),
        })
    }
    fn process(
        &mut self,
        process: Process,
        mut audio: Audio,
        events: Events,
    ) -> Result<ProcessStatus, PluginError> {
        if !self.shared.is_on(false) || process.steady_time.is_none() {
            return Err(PluginError::Message("called in a wrong way"));
        }
        // Each block is later than the one before, also behind one that has failed.
        let time = process.steady_time;
        if self
            .time
            .replace(time.unwrap_or(0))
            .is_some_and(|t| time != Some(t + 128))
        {
            return Err(PluginError::Message("time stands still"));
        }
        if self.count == 0 {
            println!("first block");
            self.shared.host.request_callback();
        }
        self.count += 1;
        self.shared.take(events.input);
        let level = self.shared.level.load(Relaxed) as f32 / 65_536.;
        if self.count == 60 && asked("restart") {
            self.shared.host.request_restart();
        }
        if self.count == 60 && asked("crash") {
            std::process::abort();
        }
        if self.count >= 60 && asked("ever") {
            return Err(PluginError::Message("it fails for ever"));
        }
        if self.count == 5 && asked("moves") {
            self.shared.level.store(8_192, Relaxed);
            self.shared.tail.store(4_800, Relaxed);
            let moved = ParamValueEvent::new(
                0,
                ClapId::new(LEVEL),
                clack_plugin::events::Pckn::match_all(),
                0.125,
            );
            let _ = events.output.try_push(moved);
        }
        self.shared.tell(events.output);
        if self.count == 60 && asked("fail") {
            return Err(PluginError::Message("it has failed"));
        }
        if tells::plays() {
            let midi = |event: &clack_plugin::events::UnknownEvent| {
                use clack_plugin::events::Match::Specific;
                let note = |kind: u8, pckn: clack_plugin::events::Pckn, velocity: f64| {
                    let (Specific(channel), Specific(key)) = (pckn.channel, pckn.key) else {
                        panic!("whose note is it?");
                    };
                    let velocity = (velocity * 127.).round() as u8;
                    [kind << 4 | channel as u8, key as u8, velocity]
                };
                let on = event.as_event::<NoteOnEvent>();
                let on = on.map(|e| note(9, e.pckn(), e.velocity()));
                let off = event.as_event::<NoteOffEvent>();
                let off = off.map(|e| note(8, e.pckn(), e.velocity()));
                on.or(off)
                    .or_else(|| Some(event.as_event::<MidiEvent>()?.data()))
            };
            let all = events.input.iter();
            let all = all.filter_map(|e| Some((e.header().time(), midi(e)?)));
            let mut all = all.peekable();
            let mut port = audio
                .output_port(1)
                .ok_or(PluginError::Message("no main port"))?;
            let channels = port.channels()?.into_f32();
            let channels = channels.ok_or(PluginError::Message("no 32 bits"))?;
            let mut out = [[0f32; 2]; 128];
            for (n, out) in out.iter_mut().enumerate() {
                while let Some((_, bytes)) = all.next_if(|e| e.0 as usize <= n) {
                    assert!(self.keys.midi(bytes), "a note ends that has not begun");
                }
                self.line.push_back([self.keys.level(); 2]);
                *out = self.line.pop_front().unwrap_or_default();
            }
            assert!(all.next().is_none(), "not in order");
            for (c, channel) in channels.into_iter().enumerate() {
                channel.iter_mut().zip(&out).for_each(|(to, f)| *to = f[c]);
            }
            return Ok(ProcessStatus::Continue);
        }
        // Nobody has called it on the main thread by now.
        let tells = tells::asked();
        let first = process.transport.and_then(heard).map(|h| (0, h));
        let later = events.input.iter().filter_map(|e| {
            let event = e.as_event::<TransportEvent>()?;
            Some((event.header.time() as usize, heard(event)?))
        });
        let told = first.into_iter().chain(later).collect::<Vec<_>>();
        let lost = self.count > 400 && !self.shared.called.load(Relaxed);
        let keyed = tells::keyed();
        let mut side = [[0.; 2]; 128];
        for (n, mut pair) in audio.port_pairs().enumerate() {
            let Some(channels) = pair.channels()?.into_f32() else {
                return Err(PluginError::Message("no 32 bits"));
            };
            let mut all = channels.into_iter().collect::<Vec<_>>();
            let frames = process_frames(&all);
            for i in 0..frames {
                let mut frame = [0.; 2];
                for (c, pair) in all.iter().take(2).enumerate() {
                    let ChannelPair::InputOutput(input, _) = pair else {
                        return Err(PluginError::Message("a port has no input"));
                    };
                    // Nothing comes in beside the main one.
                    if n == 0 {
                        side[i][c] = input[i];
                    }
                    frame[c] = if n == 1 && keyed {
                        input[i] + side[i][c]
                    } else if n == 1 {
                        input[i] * level
                    } else {
                        9. * input[i]
                    };
                }
                if tells {
                    let now = told.iter().rfind(|t| t.0 <= i);
                    let after = now.map_or(0, |t| i - t.0) as i64;
                    frame = [tells::said(now.map(|t| &t.1), after); 2];
                }
                if n == 1 {
                    self.line.push_back(frame);
                    frame = self.line.pop_front().unwrap_or_default();
                }
                if lost {
                    frame = [f32::NAN; 2];
                }
                for (c, pair) in all.iter_mut().enumerate() {
                    if let ChannelPair::InputOutput(_, output) = pair {
                        output[i] = if n == 1 { frame[c] } else { 5. };
                    }
                }
            }
        }
        Ok(ProcessStatus::Continue)
    }
    fn reset(&mut self) {
        self.line.iter_mut().for_each(|f| *f = [0.; 2]);
    }
}
impl PluginTailImpl for Audible<'_> {
    fn get(&self) -> TailLength {
        TailLength::Finite(self.shared.tail.load(Relaxed))
    }
}
fn process_frames(all: &[ChannelPair<f32>]) -> usize {
    match all.first() {
        Some(ChannelPair::InputOutput(input, _)) => input.len(),
        _ => 0,
    }
}

impl PluginPresetLoadImpl for Main<'_> {
    fn load_from_location(
        &self,
        location: Location,
        key: Option<&CStr>,
    ) -> Result<(), PluginError> {
        if !self.0.is_on(true) {
            return Err(PluginError::Message("unexpected preset request"));
        }
        let level = match (location, key) {
            (Location::Plugin, Some(k)) if k == c"quiet" => 16_384,
            (Location::Plugin, Some(k)) if k == c"loud" => 131_072,
            (Location::File { path }, _) => path
                .to_str()
                .ok()
                .and_then(|p| std::fs::read_to_string(p).ok())
                .and_then(|n| n.parse().ok())
                .ok_or(PluginError::Message("bad level"))?,
            _ => return Err(PluginError::Message("missing preset")),
        };
        self.0.level.store(level, Relaxed);
        Ok(())
    }
}
struct Embedded;
impl ProviderImpl<'_> for Embedded {
    fn get_metadata(
        &mut self,
        location: Location,
        receiver: &mut MetadataReceiver,
    ) -> Result<(), PluginError> {
        let gain = UniversalPluginId::clap(c"org.brotools.test.gain");
        if let Location::File { path } = location {
            // One file reuses an embedded key. Another omits its name and key.
            let named = path.to_bytes().ends_with(b"Half.gain");
            receiver
                .begin_preset(named.then_some(c"Half level"), named.then_some(c"quiet"))
                .map_err(|_| PluginError::Message("file rejected"))?
                .add_plugin_id(gain);
            return Ok(());
        }
        for (name, key, id) in [
            (
                c"Unrelated",
                c"quiet",
                UniversalPluginId::clap(c"org.example.other"),
            ),
            (c"Quiet", c"quiet", gain),
            (c"Unavailable", c"unknown", gain),
            (c"Loud", c"loud", gain),
        ] {
            receiver
                .begin_preset(Some(name), Some(key))
                .map_err(|_| PluginError::Message("preset rejected"))?
                .add_plugin_id(id);
        }
        Ok(())
    }
}
struct Factory(ProviderDescriptor);
impl PresetDiscoveryFactoryImpl for Factory {
    fn provider_count(&self) -> u32 {
        1
    }
    fn provider_descriptor(&self, index: u32) -> Option<&ProviderDescriptor> {
        (index == 0).then_some(&self.0)
    }
    fn create_provider<'a>(
        &'a self,
        host_info: IndexerInfo<'a>,
        provider_id: &CStr,
    ) -> Option<ProviderInstance<'a>> {
        if self.0.id() != Some(provider_id) {
            return None;
        }
        Some(ProviderInstance::new(host_info, &self.0, |mut indexer| {
            indexer
                .declare_location(LocationInfo {
                    name: c"Built in",
                    flags: Flags::empty(),
                    location: Location::Plugin,
                })
                .map_err(|_| PluginError::Message("location rejected"))?;
            if let Some(folder) = std::env::var("BROTOOLS_TEST_PRESETS")
                .ok()
                .and_then(|p| CString::new(p).ok())
            {
                indexer
                    .declare_filetype(FileType {
                        name: c"Gain",
                        description: None,
                        file_extension: Some(c"gain"),
                    })
                    .map_err(|_| PluginError::Message("filetype rejected"))?;
                indexer
                    .declare_location(LocationInfo {
                        name: c"Files",
                        flags: Flags::empty(),
                        location: Location::File { path: &folder },
                    })
                    .map_err(|_| PluginError::Message("folder rejected"))?;
            }
            Ok(Embedded)
        }))
    }
}
struct TestEntry {
    base: SinglePluginEntry<Gain>,
    presets: PresetDiscoveryFactoryWrapper<Factory>,
}
impl Entry for TestEntry {
    fn new(path: Option<&CStr>) -> Result<Self, EntryLoadError> {
        let descriptor = ProviderDescriptor::new("org.brotools.test.presets", "Gain presets");
        Ok(Self {
            base: SinglePluginEntry::new(path)?,
            presets: PresetDiscoveryFactoryWrapper::new(Factory(descriptor)),
        })
    }
    fn declare_factories<'a>(&'a self, builder: &mut EntryFactories<'a>) {
        self.base.declare_factories(builder);
        builder.register_factory(&self.presets);
    }
}
clack_export_entry!(TestEntry);
