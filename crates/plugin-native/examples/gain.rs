//! A plug-in for the tests: half the level, and whatever `BROTOOLS_TEST_PLUGIN`
//! asks for. It checks that it is called as CLAP demands.
use clack_extensions::{audio_ports::*, latency::*, params::*, state::*, thread_check::*};
use clack_plugin::{
    events::event_types::ParamValueEvent,
    prelude::*,
    stream::{InputStream, OutputStream},
    utils::Cookie,
};
use std::{
    collections::VecDeque,
    io::{Read, Write},
    sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
};

fn asked(what: &str) -> bool {
    std::env::var("BROTOOLS_TEST_PLUGIN").is_ok_and(|all| all.split(',').any(|w| w == what))
}
/// The controls: how loud, how late, one that only shows something, and one whose
/// numbers make no sense.
const LEVEL: u32 = 7;
const LATE: u32 = 9;
const SHOWS: u32 = 11;
const WRONG: u32 = 13;

struct Gain;
struct Shared<'a> {
    host: HostSharedHandle<'a>,
    late: AtomicU32,
    /// 65,536 is all of it.
    level: AtomicU32,
    called: AtomicBool,
    /// What it has learnt by itself. No control shows it.
    learnt: AtomicU32,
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
                Some(LATE) => self.late.store(event.value() as u32, Relaxed),
                _ => {}
            }
        }
    }
}
impl PluginMainThreadParams for Main<'_> {
    fn count(&self) -> u32 {
        4
    }
    fn get_info(&self, index: u32, writer: &mut ParamInfoWriter) {
        let auto = ParamInfoFlags::IS_AUTOMATABLE;
        let (id, name, most, start, flags) = match index {
            0 => (LEVEL, "Level", 1., 0.5, auto),
            1 => (LATE, "Late", 100., 0., ParamInfoFlags::IS_STEPPED),
            2 => (SHOWS, "Shows", 1., 0., ParamInfoFlags::IS_READONLY),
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
    fn flush(&mut self, input: &InputEvents, _: &mut OutputEvents) {
        self.shared.take(input);
    }
}
impl<'a> PluginShared<'a> for Shared<'a> {}
struct Main<'a>(&'a Shared<'a>, HostMainThreadHandle<'a>);
impl<'a> PluginMainThread<'a, Shared<'a>> for Main<'a> {
    fn on_main_thread(&self) {
        self.0.called.store(self.0.is_on(true), Relaxed);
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
        if asked("instrument") && input { 0 } else { 2 }
    }
    fn get(&self, index: u32, input: bool, writer: &mut AudioPortInfoWriter) {
        // The main one is not always the first.
        let main = index == 1;
        let channels = match (main, asked("mono")) {
            (true, true) => 1,
            (true, false) => 2,
            _ => 3,
        };
        let flags = if main {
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
impl Plugin for Gain {
    type AudioProcessor<'a> = Audible<'a>;
    type Shared<'a> = Shared<'a>;
    type MainThread<'a> = Main<'a>;
    fn declare_extensions(all: &mut PluginExtensions<Self>, _: Option<&Shared>) {
        all.register::<PluginLatency>()
            .register::<PluginAudioPorts>()
            .register::<PluginParams>();
        if !asked("forgets") {
            all.register::<PluginState>();
        }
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
            .with_features([c"audio-effect"])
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
        })
    }
    fn new_main_thread<'a>(
        host: HostMainThreadHandle<'a>,
        shared: &'a Shared<'a>,
    ) -> Result<Main<'a>, PluginError> {
        Ok(Main(shared, host))
    }
}
struct Audible<'a> {
    shared: &'a Shared<'a>,
    count: u64,
    line: VecDeque<[f32; 2]>,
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
        // The second start is as it has asked for.
        if shared.called.load(Relaxed) && asked("restart") {
            shared.late.store(32, Relaxed);
        }
        let late = shared.late.load(Relaxed) as usize;
        Ok(Self {
            shared,
            count: 0,
            line: vec![[0.; 2]; late].into(),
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
        if self.count == 60 && asked("fail") {
            return Err(PluginError::Message("it has failed"));
        }
        // Nobody has called it on the main thread by now.
        let lost = self.count > 400 && !self.shared.called.load(Relaxed);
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
                    frame[c] = if n == 1 {
                        input[i] * level
                    } else {
                        9. * input[i]
                    };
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
fn process_frames(all: &[ChannelPair<f32>]) -> usize {
    match all.first() {
        Some(ChannelPair::InputOutput(input, _)) => input.len(),
        _ => 0,
    }
}
clack_export_entry!(SinglePluginEntry<Gain>);
