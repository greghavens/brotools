//! VST3 plug-ins, in safe code on top of `com`. All that the rules of VST3 want on the
//! main thread is done there, by way of `Word::Call`. Audio runs on the thread that
//! speaks with Bro Tools.
use super::{
    com::{
        self, About, Buses, Changes, Component, Context, Controller, Event, Events, Factory,
        Handler, Host, INPUT, Info, Look, Loop, Mapping, OUTPUT, Ours, Point, Processor, Ptr, Sill,
        Stream, Units,
    },
    frame::Frame as Window,
    host::{ENDED, Maker, Word, key_name, spread},
    pane::{Line, Opened, Said, Size, TAKES, Talk, View},
};
use brotools_hosting::presets::{self, Preset, vst_parts, vst_state};
use brotools_hosting::{
    Frame, Result, Unit,
    clap::{Found, LONG, MOST, VST3, parts_of, program},
    helper::{News, Opening},
    notes::{ROOM, Strike, What},
    table::{Stamp, Table},
    wire::{
        BLOCK, HandMove, KNOBS, Kind, Knob, LATEST, Pane, Places, STATE, Saved, Show, Spot,
        accepted,
    },
};
use rtrb::Consumer;
use std::{
    collections::BTreeSet,
    path::Path,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{
            AtomicBool, AtomicU64,
            Ordering::{Acquire, Relaxed, Release},
        },
        mpsc::{Receiver, Sender, TryRecvError, sync_channel},
    },
};

/// What a controller can want to be read again.
const RELOAD: u32 = 1;
const BUS: u32 = 2;
const LATE: u32 = 8;
const VALUES: u32 = 4 | 16 | 32;
/// Flags of a control.
const AUTOMATED: i32 = 1;
const SHOWS: i32 = 2;
const HIDDEN: i32 = 16;
/// It chooses one of the programs of the plug-in.
const PROGRAM: i32 = 1 << 15;
/// Left and right, or one in the middle.
const STEREO: u64 = 3;
/// More buses than this, or channels in one, make no sense here.
const BUSES: i32 = 32;
const CHANNELS: i32 = 64;
/// So many blocks that fail one after the other are the end of it.
const FAILS: u32 = 64;

/// What of a `Context` counts.
const PLAYS: u32 = 1 << 1;
const LOOPS: u32 = 1 << 2;
const RECORDS: u32 = 1 << 3;
const QUARTERS: u32 = 1 << 9;
const TEMPO: u32 = 1 << 10;
const BAR: u32 = 1 << 11;
const BOUNDS: u32 = 1 << 12;
const METER: u32 = 1 << 13;
const COUNTS: u32 = 1 << 17;

/// What VST3 wants to know of a place in the session.
fn tell(context: &mut Context, spot: Option<&Spot>) {
    context.state = COUNTS;
    let Some(spot) = spot else {
        context.frame = context.running;
        return;
    };
    let [from, to] = spot.cycle.unwrap_or_default();
    context.frame = spot.frame;
    context.music = [spot.quarter, spot.bar, from.1, to.1];
    context.tempo = spot.tempo;
    context.meter = [spot.count.into(), spot.unit as i32];
    context.state |= QUARTERS | TEMPO | BAR | METER;
    for (on, flags) in [
        (spot.plays, PLAYS),
        (spot.records, RECORDS),
        (spot.cycle.is_some(), LOOPS | BOUNDS),
    ] {
        context.state |= if on { flags } else { 0 };
    }
}
fn load(file: &Path) -> Result<Ptr<Factory>> {
    let there = std::fs::metadata(file).map_err(|e| format!("{}: {e}", file.display()))?;
    match there.is_dir() {
        true => com::load(&program(file)?, file),
        false => com::load(file, file),
    }
}
fn is_effect(class: &About) -> bool {
    class.category == "Audio Module Class"
}
/// What a file has. Runs its code.
pub(super) fn list(file: &Path) -> Result<Vec<Found>> {
    let text = |s: &str| -> String {
        let plain = s.chars().map(|c| if c.is_control() { ' ' } else { c });
        plain.take(LONG).collect()
    };
    let all = load(file)?.classes(MOST).into_iter().filter(is_effect);
    let all = all.map(|c| Found {
        id: com::id_text(&c.id),
        name: text(&c.name),
        vendor: text(&c.vendor),
        version: text(&c.version),
        instrument: c.kinds.split('|').any(|k| k == "Instrument"),
        not: None,
    });
    Ok(all.collect())
}

/// The programs of one, which a control of its own chooses. What that reads at each step is
/// the name of the program.
pub(super) fn presets(id: &str, file: &Path) -> Result<Vec<Preset>> {
    // At any rate, as it does not play.
    let core = Core::open(id, file, (48_000, false))?;
    let Some(own) = &core.controller else {
        return Ok(vec![]);
    };
    let all = (0..own.count().clamp(0, KNOBS as i32)).filter_map(|n| own.info(n));
    let mut all = all.filter(|i| i.flags & PROGRAM != 0 && i.flags & SHOWS == 0 && i.steps > 0);
    let Some(chooser) = all.next() else {
        return Ok(vec![]);
    };
    let steps = chooser.steps.min(presets::MOST as i32 - 1);
    let made = (0..=steps).filter_map(|n| {
        let name = own.reads(chooser.id, f64::from(n) / f64::from(chooser.steps))?;
        let name = name.chars().filter(|c| !c.is_control()).take(LONG);
        Some(Preset {
            name: name.collect(),
            values: [(chooser.id, f64::from(n))].into(),
            state: None,
        })
    });
    Ok(made.collect())
}
/// A control goes from 0 to 1 for the plug-in. One with steps has whole numbers here.
fn shown(steps: i32, value: f64) -> f64 {
    match steps {
        0 => value.clamp(0., 1.),
        n => (value * (f64::from(n) + 1.)).floor().clamp(0., n.into()),
    }
}
fn normal(knob: &Knob, value: f64) -> f64 {
    value / knob.most
}
fn knob(info: &Info, value: f64) -> Knob {
    let steps = info.steps.max(0);
    let is = |flag| info.flags & flag != 0;
    let title = com::wide(&info.title);
    Knob {
        id: info.id,
        name: title.chars().filter(|c| !c.is_control()).collect(),
        group: String::new(),
        least: 0.,
        most: steps.max(1).into(),
        start: shown(steps, info.start),
        now: shown(steps, value),
        kind: Kind {
            steps: steps > 0,
            automated: is(AUTOMATED),
            hidden: is(HIDDEN),
            shows: is(SHOWS),
        },
        words: Default::default(),
    }
}

/// Channels of every bus of one side, and which one the track goes through.
#[derive(Clone, Debug, Default, PartialEq)]
struct Side {
    channels: Vec<usize>,
    /// There is none for an instrument that only takes notes.
    main: usize,
    /// The first that is beside the way of the track, and what it is called.
    key: Option<(usize, String)>,
}
/// What may only change while it is stopped.
struct Shape {
    sides: [Side; 2],
    latency: u32,
}
/// How far it has been started. Each step is taken back once, and only if it was taken.
#[derive(Default)]
struct Stage {
    active: bool,
    processing: bool,
    /// The buses that are open, in the order in which they were opened.
    open: Vec<(i32, i32)>,
    /// Its input for notes is open.
    notes: bool,
}
/// A plug-in with both its halves, which have begun by then. It ends with this, on the main
/// thread, and is let go of in the order in which this is written.
struct Core {
    links: Option<[Ptr<Point>; 2]>,
    controller: Option<Ptr<Controller>>,
    /// The controller is an object of its own.
    apart: bool,
    processor: Ptr<Processor>,
    component: Ptr<Component>,
    handler: Ours<Handler>,
    _host: Ours<Host>,
    rate: u32,
    /// Its key input has a source.
    keyed: bool,
    stage: Mutex<Stage>,
}
impl Core {
    fn open(id: &str, file: &Path, (rate, keyed): (u32, bool)) -> Result<Self> {
        let factory = load(file)?;
        let host = Ours::new(Host);
        factory.greet(&host);
        let class = com::text_id(id).ok_or("this names no plug-in")?;
        let component = factory.make::<Component>(&class);
        let component = component.ok_or("the file has no such plug-in")?;
        let processor = component.query::<Processor>();
        let processor = processor.ok_or("it processes no audio")?;
        if !component.begin(&host) {
            return Err("it does not begin".into());
        }
        // From here on whatever has begun also ends.
        let mut own = Self {
            links: None,
            controller: component.query(),
            apart: false,
            processor,
            component,
            handler: Ours::new(Handler::default()),
            _host: host,
            rate,
            keyed,
            stage: Mutex::default(),
        };
        if own.controller.is_none()
            && let Some(class) = own.component.controller()
            && let Some(other) = factory.make::<Controller>(&class)
            && other.begin(&own._host)
        {
            (own.controller, own.apart) = (Some(other), true);
        }
        if let Some(other) = &own.controller {
            other.handler(Some(&own.handler));
            if let (true, Some(a), Some(b)) = (own.apart, own.component.query(), other.query()) {
                let [a, b]: [Ptr<Point>; 2] = [a, b];
                a.connect(&b);
                b.connect(&a);
                own.links = Some([a, b]);
            }
        }
        // The controller has to know where the component stands.
        if let (Some(state), Some(other)) = (own.component.save(STATE)?.0, &own.controller) {
            other.hear(&Stream::of(&state, STATE));
        }
        Ok(own)
    }
    fn load(&self, state: &[u8]) -> Result<()> {
        let (own, more) = vst_parts(state).ok_or("its state is not one of VST3")?;
        let [own, more] = [own, more].map(|s| (!s.is_empty()).then(|| Stream::of(s, STATE)));
        let other = self.controller.as_ref();
        let good = own.is_none_or(|s| {
            self.component.load(&s) && {
                s.rewind();
                other.is_none_or(|c| c.hear(&s))
            }
        });
        match good && more.is_none_or(|s| other.is_some_and(|c| c.load(&s))) {
            true => Ok(()),
            false => Err("it does not take back its state".into()),
        }
    }
    fn save(&self) -> Saved {
        let both = || -> Result<_> {
            let (own, failed) = self.component.save(STATE)?;
            let other = self.controller.as_ref();
            let more = other.map_or(Ok(None), |c| c.save(STATE))?;
            // Half of a state would take the place of a whole one.
            if failed && more.as_ref().is_some_and(|m| !m.is_empty()) {
                return Err("it does not say its state".into());
            }
            Ok((own, more))
        };
        let (own, more) = match both() {
            Ok((None, None)) => return Saved::Nothing,
            Ok((own, more)) => (own.unwrap_or_default(), more.unwrap_or_default()),
            Err(e) => return Saved::Failed(e.to_string()),
        };
        let all = vst_state(&own, &more);
        match all.len() <= STATE {
            true => Saved::State(all.into()),
            false => Saved::Failed("its state is too large".into()),
        }
    }
    /// Its controls, and how many are left out.
    fn knobs(&self) -> (Vec<Knob>, u32) {
        let Some(own) = &self.controller else {
            return (vec![], 0);
        };
        let count = own.count().max(0);
        let mut seen = BTreeSet::new();
        let all = (0..count.min(KNOBS as i32)).filter_map(|n| own.info(n));
        let all = all.map(|i| knob(&i, own.value(i.id)));
        let all = all.filter(|k| k.is_sound() && seen.insert(k.id));
        let all = all.collect::<Vec<_>>();
        let omitted = count as u32 - all.len() as u32;
        (all, omitted)
    }
    fn wheels(&self) -> Wheels {
        let Some(own) = self.controller.as_ref().filter(|_| self.stage().notes) else {
            return Wheels::default();
        };
        let map = own.query::<Mapping>();
        let channel = |c: i16| {
            let one = |n: usize| map.as_ref()?.control(c, n as i16);
            std::array::from_fn(one)
        };
        let all = (0..own.count().clamp(0, KNOBS as i32)).filter_map(|n| own.info(n));
        let all = all.filter(|i| i.flags & PROGRAM != 0 && i.flags & SHOWS == 0 && i.steps > 0);
        let all = all.collect::<Vec<_>>();
        let units = own.query::<Units>();
        let chooser = |c: usize| {
            let unit = units.as_ref().and_then(|u| u.of(c as i32));
            let own = match (unit, &all[..]) {
                (Some(unit), _) => all.iter().find(|i| i.unit == unit)?,
                // There is but one for all of them.
                (None, [one]) => one,
                _ => return None,
            };
            Some((own.id, own.steps.into()))
        };
        Wheels {
            all: (0..16).map(channel).collect(),
            programs: std::array::from_fn(chooser),
        }
    }
    fn set(&self, id: u32, value: f64) {
        if let Some(own) = &self.controller {
            own.set(id, value);
        }
    }
    fn side(&self, way: i32, plays: bool) -> Result<Side> {
        let name = if way == INPUT { "input" } else { "output" };
        let count = self.component.buses(way);
        // One that sounds its notes needs no sound.
        let plays = plays && way == INPUT;
        if !(i32::from(!plays)..=BUSES).contains(&count) {
            return Err(format!("it has {count} audio {name}s").into());
        }
        let mut side = Side::default();
        let mut main = None;
        for n in 0..count {
            let bus = self.component.bus(way, n);
            let bus = bus.ok_or("it does not tell its audio buses")?;
            let own = self.processor.arrangement(way, n);
            let channels = own.map_or(bus.channels, |a| a.count_ones() as i32);
            if !(0..=CHANNELS).contains(&channels) {
                return Err(format!("an audio {name} has {channels} channels").into());
            }
            // The first of this kind is the one for the track, by the rules of VST3.
            if bus.kind == 0 && main.is_none() {
                main = Some(n as usize);
            } else if bus.kind == 1 && side.key.is_none() && channels > 0 {
                side.key = Some((n as usize, key_name(com::wide(&bus.name).as_bytes())));
            }
            side.channels.push(channels as usize);
        }
        if main.is_none() && plays {
            side.main = usize::MAX;
            return Ok(side);
        }
        side.main = main.ok_or(format!("none of its audio {name}s is the main one"))?;
        match side.channels[side.main] {
            1 | 2 => Ok(side),
            n => Err(format!("its main {name} has {n} channels, not one or two").into()),
        }
    }
    /// Starts it from the beginning, whatever it did before.
    fn start(&self) -> Result<Shape> {
        self.stop();
        self.handler.again.fetch_and(!BUS, Relaxed);
        let ways = [INPUT, OUTPUT];
        // Two channels, if it can. Whatever it says to that, what counts is what it has
        // then.
        let mut wanted = [vec![], vec![]];
        for (way, all) in ways.into_iter().zip(&mut wanted) {
            let mut main = Some(STEREO);
            for n in 0..self.component.buses(way).clamp(0, BUSES) {
                let first = self.component.bus(way, n).is_some_and(|b| b.kind == 0);
                let own = if first { main.take() } else { None };
                let there = || self.processor.arrangement(way, n).unwrap_or(0);
                all.push(own.unwrap_or_else(there));
            }
        }
        self.processor.arrange(&mut wanted);
        let notes = self.component.notes(true);
        self.stage().notes = notes;
        let sides = [self.side(INPUT, notes)?, self.side(OUTPUT, notes)?];
        if !self.processor.setup(self.rate.into(), BLOCK) {
            return Err("it does not play at this rate".into());
        }
        for (way, side) in ways.into_iter().zip(&sides) {
            let key = side.key.as_ref().filter(|_| self.keyed && way == INPUT);
            for n in 0..side.channels.len() {
                // One without a source stays shut, as some go by what comes in there.
                let on = n == side.main || key.is_some_and(|k| k.0 == n);
                // Nobody can ask how a bus stands, so all has to be as it was wanted.
                if !self.component.open_bus(way, n as i32, on) {
                    self.stop();
                    return Err("it does not open and close its buses".into());
                }
                if on {
                    self.stage().open.push((way, n as i32));
                }
            }
        }
        if !self.component.activate(true) {
            self.stop();
            return Err("it does not start".into());
        }
        self.stage().active = true;
        self.processor.processing(true);
        self.stage().processing = true;
        // Whatever it asks for from here on is not in this.
        self.handler.again.fetch_and(!LATE, Relaxed);
        let latency = self.processor.latency();
        if latency > LATEST {
            self.stop();
            return Err(format!("a delay of {latency} frames is too long").into());
        }
        Ok(Shape { sides, latency })
    }
    fn stage(&self) -> MutexGuard<'_, Stage> {
        self.stage.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn stop(&self) {
        let was = std::mem::take(&mut *self.stage());
        if was.processing {
            self.processor.processing(false);
        }
        if was.active {
            self.component.activate(false);
        }
        for (way, n) in was.open.into_iter().rev() {
            self.component.open_bus(way, n, false);
        }
        if was.notes {
            self.component.notes(false);
        }
    }
}
impl Drop for Core {
    fn drop(&mut self) {
        self.stop();
        if let Some([a, b]) = &self.links {
            a.disconnect(b);
            b.disconnect(a);
        }
        if let Some(own) = &self.controller {
            own.handler(None);
            if self.apart {
                own.end();
            }
        }
        self.component.end();
    }
}
/// Does this on the main thread, and waits for it.
pub(super) fn there<T: Send + 'static>(
    main: &Sender<Word>,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T> {
    let (say, said) = sync_channel(1);
    let call = Box::new(move || _ = say.send(work()));
    main.send(Word::Call(call)).map_err(|_| ENDED)?;
    said.recv().map_err(|_| ENDED.into())
}

/// Which controls the controllers of all channels move, as only the controller knows that.
#[derive(Default)]
struct Wheels {
    /// Behind those of MIDI come the pressure of the channel and its bend.
    all: Vec<[Option<u32>; 130]>,
    /// The one that chooses a program for each channel, and its last step.
    programs: [Option<(u32, f64)>; 16],
}
impl Wheels {
    fn of(&self, own: &Strike) -> Option<(u32, f64)> {
        let value = match own.what {
            What::Program => {
                let (id, last) = (*self.programs.get(usize::from(own.channel))?)?;
                let to = f64::from(own.key);
                return (to <= last).then_some((id, to / last));
            }
            What::Bend => (own.bend() + 1.) / 2.,
            _ => own.part(),
        };
        let which = usize::from(own.number()?);
        let id = (*self.all.get(usize::from(own.channel))?.get(which)?)?;
        Some((id, value.into()))
    }
}
/// The controls with all that a block needs for them. The main thread makes it.
struct Kit {
    table: Arc<Table>,
    wheels: Wheels,
    changes: Ours<Changes>,
    /// Those of one piece of the block.
    part: Ours<Changes>,
    /// What the processor reports.
    said: Ours<Changes>,
    /// Where each was moved to, for the controller, until the main thread looks.
    rode: Box<[(AtomicU64, AtomicBool)]>,
    any: AtomicBool,
}
impl Kit {
    fn new((knobs, omitted): (Vec<Knob>, u32), wheels: Wheels, stamp: Stamp) -> Self {
        // Also for those that are in no list.
        let notes = wheels.all.iter().flatten().flatten().copied();
        let notes = notes.chain(wheels.programs.iter().flatten().map(|p| p.0));
        let all = knobs.iter().map(|k| k.id).chain(notes);
        let all = all.collect::<BTreeSet<_>>();
        let changes = || Ours::new(Changes::new(all.iter().copied()));
        let [changes, part, said] = [(); 3].map(|()| changes());
        let rode = knobs
            .iter()
            .map(|_| (AtomicU64::new(0), AtomicBool::new(false)));
        Self {
            wheels,
            changes,
            part,
            said,
            rode: rode.collect(),
            any: AtomicBool::new(false),
            table: Arc::new(Table::new(knobs, omitted, stamp)),
        }
    }
    fn note(&self, place: usize, value: f64) {
        if let Some((to, fresh)) = self.rode.get(place) {
            to.store(value.to_bits(), Relaxed);
            fresh.store(true, Release);
            self.any.store(true, Release);
        }
    }
    fn pass(&self, controller: &Core) {
        if self.any.swap(false, Acquire) {
            for (place, (value, fresh)) in self.rode.iter().enumerate() {
                if fresh.swap(false, Acquire)
                    && let Some(knob) = self.table.get(place)
                {
                    controller.set(knob.id, f64::from_bits(value.load(Relaxed)));
                }
            }
        }
    }
}
/// What a hand did in the window goes on in its order.
fn pass(core: &Core, talk: &Talk) {
    for hand in core.handler.take() {
        talk.hand(hand);
    }
}
/// What the main thread does for the audio again and again: it has the controller hear of
/// what moved, passes on what that has moved, and reads the controls where they are others.
/// Returns the first kit and later ones.
#[allow(clippy::type_complexity)]
fn attend(
    core: &Arc<Core>,
    main: &Sender<Word>,
    knobs: (Vec<Knob>, u32),
    had: Arc<AtomicU64>,
    talk: Talk,
) -> Result<(Arc<Kit>, Consumer<Arc<Kit>>)> {
    let (mut maker, kits) = Maker::new(had);
    let stamp = maker.stamp();
    let wheels = core.clone();
    let wheels = there(main, move || wheels.wheels())?;
    let first = maker.keep(Kit::new(knobs, wheels, stamp));
    let core = Arc::downgrade(core);
    let look = Box::new(move || {
        let Some(core) = core.upgrade() else {
            return false;
        };
        // The controller has all edits up to this once it has heard of what moved.
        let stamp = maker.stamp();
        for kit in &maker.kept {
            kit.pass(&core);
        }
        pass(&core, &talk);
        let again = &core.handler.again;
        if again.fetch_and(!VALUES, Relaxed) & VALUES != 0
            && !maker.give(|| Kit::new(core.knobs(), core.wheels(), stamp))
        {
            again.fetch_or(VALUES, Relaxed);
        }
        maker.sweep(|kit| Arc::strong_count(&kit.table) == 1);
        true
    });
    main.send(Word::Watch(look)).map_err(|_| ENDED)?;
    Ok((first, kits))
}
/// The window of the plug-in.
struct Face {
    look: Option<Ptr<Look>>,
    sill: Ours<Sill>,
    attached: bool,
    /// What it belongs to ends behind it.
    core: Arc<Core>,
    talk: Talk,
}
impl View for Face {
    fn open(&mut self, show: &Show) -> Result<Opened> {
        let look = self.look.as_ref().ok_or("there is no window")?;
        look.frame(Some(&self.sill));
        self.scale(show.scale);
        let look = self.look.as_ref().ok_or("there is no window")?;
        Ok(Opened {
            size: look.size().filter(|s| s.0 > 0 && s.1 > 0),
            resizes: look.resizes(),
            floats: false,
        })
    }
    fn scale(&mut self, by: f32) {
        // On a Mac the system does that.
        if let Some(look) = self.look.as_ref().filter(|_| !cfg!(target_os = "macos")) {
            look.scale(by);
        }
    }
    fn attach(&mut self, frame: &Window) -> Result<()> {
        let look = self.look.as_ref().ok_or("there is no window")?;
        self.attached = look.attach(frame.handle());
        match self.attached {
            true => Ok(()),
            false => Err("the plug-in does not open its window".into()),
        }
    }
    fn fit(&mut self, size: Size, asked: bool) -> Size {
        let Some(look) = &self.look else { return size };
        let size = match look.resizes() {
            true => look.check(size),
            // It has asked for it, so that is how large it can be.
            false if asked => size,
            false => look.size().unwrap_or(size),
        };
        match look.resize(size) {
            true => size,
            false => look.size().unwrap_or(size),
        }
    }
    fn wants(&mut self) -> Option<Size> {
        self.sill.take()
    }
    fn turn(&mut self) {
        #[cfg(unix)]
        if let Some(own) = &self.sill.chores {
            let files = own.files();
            let wanted = rustix::event::PollFlags::IN;
            let all = files.iter().map(|f| (f.1, wanted)).collect::<Vec<_>>();
            let ready = super::gui::ready(&all).into_iter().zip(files);
            let ready = ready.filter(|(is, _)| is.contains(wanted));
            own.turn(&ready.map(|r| r.1.0).collect::<Vec<_>>());
        }
    }
    fn close(&mut self) {
        let Some(look) = self.look.take() else { return };
        if std::mem::take(&mut self.attached) {
            look.remove();
        }
        look.frame(None);
        if let Some(own) = &self.sill.chores {
            own.clear();
        }
        pass(&self.core, &self.talk);
    }
}
/// The audio of one plug-in.
struct Audio {
    /// None only once it ends, which it does on the main thread.
    core: Option<Arc<Core>>,
    main: Sender<Word>,
    sides: [Side; 2],
    buses: [Buses; 2],
    latency: u32,
    tail: u32,
    kit: Arc<Kit>,
    /// Later ones.
    kits: Consumer<Arc<Kit>>,
    /// The controls that a hand is on, in its window.
    held: Vec<u32>,
    line: Line,
    /// What the key input gets with the next block.
    side: Option<[Frame; BLOCK]>,
    /// The notes of the next block, those of one piece of it, and none.
    notes: Vec<Strike>,
    /// Those that wait for the one behind it, and the sample of each channel up to which they
    /// have come. See `strike`.
    later: Vec<Strike>,
    clock: [u8; 16],
    /// Channels with notes since it was started.
    rings: [bool; 16],
    events: [Ours<Events>; 2],
    /// The last edit of a control, and the last that the plug-in has.
    edit: u64,
    had: Arc<AtomicU64>,
    context: Context,
    places: Places,
    fails: u32,
    /// Why it cannot go on.
    broken: Option<String>,
    news: Vec<News>,
    saved: Option<Receiver<Saved>>,
}
/// A note as VST3 has it, in a piece of a block that begins there.
fn event(own: &Strike, from: usize) -> Option<Event> {
    let (note, value) = (Event::of(own.channel, own.key), own.part().to_bits());
    let id = own.id & i32::MAX as u32;
    let (kind, body) = match own.what {
        What::On => (Event::ON, [note, 0, value, 0, id, 0]),
        What::Off => (Event::OFF, [note, value, id, 0, 0, 0]),
        What::Touch => (Event::TOUCH, [note, value, u32::MAX, 0, 0, 0]),
        _ => return None,
    };
    Some(Event {
        at: i32::from(own.at) - from as i32,
        kind,
        body,
        ..Event::default()
    })
}
fn buses(sides: &[Side; 2]) -> [Buses; 2] {
    [0, 1].map(|n| Buses::new(&sides[n].channels, BLOCK))
}
/// Opens one, for the thread of the audio.
pub(super) fn open(how: &Opening, main: Sender<Word>) -> Result<Box<dyn Unit>> {
    let (id, file) = parts_of(VST3, how.name).ok_or("this names no plug-in")?;
    let (id, file) = (id.to_owned(), file.to_owned());
    let (rate, state) = (how.rate, how.state.map(Vec::from));
    let keyed = how.keyed;
    let values = how.values.to_vec();
    let made = there(&main, move || -> Result<_> {
        let core = Core::open(&id, Path::new(&file), (rate, keyed))?;
        if let Some(state) = &state {
            core.load(state)?;
        }
        // They keep to the same rule as those that a hand moves.
        let knobs = core.knobs().0;
        let values = accepted(&knobs, &values);
        for &(id, value) in &values {
            if let Some(knob) = knobs.iter().find(|k| k.id == id) {
                core.set(id, normal(knob, value));
            }
        }
        // The other half only hears of them once it plays, so what was asked for until now
        // is asked for again then.
        let asked = core.handler.again.load(Relaxed);
        let shape = core.start()?;
        core.handler.again.fetch_or(asked, Relaxed);
        let (knobs, omitted) = core.knobs();
        let tail = core.processor.tail();
        Ok((Arc::new(core), shape, knobs, omitted, tail, values))
    })?;
    let (core, shape, knobs, omitted, tail, values) = made?;
    let had = Arc::<AtomicU64>::default();
    let line = Line::new(&main);
    let knobs = (knobs, omitted);
    let (kit, kits) = attend(&core, &main, knobs, had.clone(), line.talk.clone())?;
    let mut own = Audio {
        core: Some(core),
        main,
        line,
        side: None,
        notes: Vec::with_capacity(ROOM),
        later: Vec::with_capacity(ROOM),
        clock: [0; 16],
        rings: [false; 16],
        events: [ROOM, 0].map(|n| Ours::new(Events::new(n))),
        buses: buses(&shape.sides),
        sides: shape.sides,
        latency: shape.latency,
        tail,
        kit,
        kits,
        edit: 0,
        held: Vec::with_capacity(KNOBS),
        had,
        context: Context {
            rate: rate.into(),
            ..Context::default()
        },
        places: Places::default(),
        fails: 0,
        broken: None,
        news: Vec::with_capacity(KNOBS),
        saved: None,
    };
    own.settle(&values)?;
    Ok(Box::new(own))
}
impl Audio {
    fn core(&self) -> Arc<Core> {
        self.core.clone().expect("it has not ended")
    }
    /// The delay can depend on the controls, so these are passed on before it is told.
    fn settle(&mut self, values: &[(u32, f64)]) -> Result<()> {
        for &(id, value) in values {
            let table = &self.kit.table;
            if let Some(knob) = table.place(id).and_then(|n| table.get(n)) {
                self.kit.changes.set(id, normal(knob, value));
            }
        }
        let core = self.core();
        self.pass_on();
        // It was made a moment ago, so a new start is all that it can want.
        let again = core.handler.again.fetch_and(!RELOAD, Relaxed);
        let latency = there(&self.main, move || core.processor.latency())?;
        if again & (RELOAD | BUS | LATE) != 0 || latency != self.latency {
            self.restart()?;
        }
        Ok(())
    }
    /// The processor gets what was set without audio. One that does not take it gets it with
    /// the next block.
    fn pass_on(&mut self) {
        if self.kit.changes.is_empty() {
            return;
        }
        let core = self.core();
        let [i, o] = &mut self.buses;
        let all = [&self.kit.changes, &self.kit.said];
        let context = &mut self.context;
        let [_, none] = &self.events;
        if core
            .processor
            .process((0, 0), [i, o], all, [none; 2], context)
        {
            self.kit.changes.clear();
        }
        self.heard();
    }
    fn restart(&mut self) -> Result<()> {
        let core = self.core();
        let shape = there(&self.main, move || core.start())??;
        if shape.sides != self.sides {
            (self.buses, self.sides) = (buses(&shape.sides), shape.sides);
        }
        self.latency = shape.latency;
        Ok(())
    }
    /// The plug-in stands somewhere else by now, or has other controls.
    fn renew(&mut self, kit: Arc<Kit>) {
        let old = std::mem::replace(&mut self.kit, kit);
        let new = &self.kit.changes;
        // What was set for the next block goes along.
        old.changes
            .each(|id, points| points.for_each(|(at, value)| new.add(id, at, value)));
        old.changes.clear();
        self.kit.table.follow(&old.table, &mut self.news);
        self.news.push(News::State);
    }
    /// What it has said of its controls while it played.
    fn heard(&mut self) {
        let kit = self.kit.clone();
        kit.said.each(|id, points| {
            if let Some((_, value)) = points.last() {
                self.moved(id, value);
                // The controller hears of it a little later.
                if let Some(place) = kit.table.place(id) {
                    kit.note(place, value);
                }
            }
        });
        kit.said.clear();
    }
    /// It has moved one by itself.
    fn moved(&mut self, id: u32, value: f64) {
        let table = &self.kit.table;
        let Some(place) = table.place(id) else { return };
        let Some(knob) = table.get(place) else { return };
        let steps = if knob.kind.steps { knob.most as i32 } else { 0 };
        let now = shown(steps, value);
        if value.is_finite() && table.now(place) != now {
            self.edit += 1;
            table.stand(place, now, self.edit);
            // With a hand on this one it is an edit, and else its own doing.
            self.news.push(match self.held.contains(&id) {
                true => News::Hand(HandMove::To(id, now)),
                false => News::Moved(id, now),
            });
        }
    }
    fn process(&mut self, audio: &mut [Frame; BLOCK]) -> bool {
        for side in &mut self.buses {
            side.all.iter_mut().flatten().for_each(|c| c.fill(0.));
        }
        if let Some(bus) = self.buses[0].all.get_mut(self.sides[0].main) {
            spread(bus, audio);
        }
        if let Some(((n, _), side)) = self.sides[0].key.as_ref().zip(self.side.take()) {
            spread(&mut self.buses[0].all[*n], &side);
        }
        let core = self.core();
        let mut done = true;
        // It can only be told of one place at a time.
        for (part, spot) in self.places.pieces() {
            tell(&mut self.context, spot.as_ref());
            let [i, o] = &mut self.buses;
            // What is set in this piece, counted from where that begins.
            let kit = &self.kit;
            kit.changes.each(|id, points| {
                let points = points.filter(|p| part.contains(&(p.0 as usize)));
                points.for_each(|(at, value)| kit.part.add(id, at - part.start as i32, value));
            });
            let [events, none] = &self.events;
            let notes = self.notes.iter();
            for own in notes.filter(|s| part.contains(&s.at.into())) {
                if let Some(event) = event(own, part.start) {
                    events.add(&event);
                }
            }
            let changes = [&kit.part, &kit.said];
            let part = (part.start, part.len());
            let context = &mut self.context;
            let events = [events, none];
            done &= (core.processor).process(part, [i, o], changes, events, context);
            events[0].clear();
            kit.part.clear();
            self.context.running += part.1 as i64;
            self.heard();
        }
        self.notes.clear();
        self.kit.changes.clear();
        self.clock = [0; 16];
        let mut later = std::mem::take(&mut self.later);
        later.drain(..).for_each(|own| self.strike(&own));
        self.later = later;
        self.had.store(self.edit, Release);
        match &self.buses[1].all[self.sides[1].main][..] {
            [one] => audio.iter_mut().zip(one).for_each(|(f, x)| *f = [*x; 2]),
            [left, right, ..] => {
                for (n, frame) in audio.iter_mut().enumerate() {
                    *frame = [left[n], right[n]];
                }
            }
            [] => {}
        }
        done
    }
}
impl Audio {
    fn hand(&mut self, hand: HandMove) {
        let at = |id: u32| self.held.iter().position(|h| *h == id);
        match hand {
            HandMove::To(id, value) => {
                self.kit.changes.set(id, value);
                // One that nobody begins or ends is a short touch by itself.
                let brief = self.line.open && at(id).is_none();
                if !brief {
                    return self.moved(id, value);
                }
                let count = self.news.len();
                self.news.push(News::Hand(HandMove::On(id)));
                self.held.push(id);
                self.moved(id, value);
                self.held.pop();
                match self.news.len() > count + 1 {
                    true => self.news.push(News::Hand(HandMove::Off(id))),
                    false => _ = self.news.pop(),
                }
                return;
            }
            HandMove::On(id) if at(id).is_none() && self.held.len() < KNOBS => self.held.push(id),
            HandMove::Off(id) => match at(id) {
                Some(at) => _ = self.held.swap_remove(at),
                None => return,
            },
            _ => return,
        }
        self.news.push(News::Hand(hand));
    }
}
impl Unit for Audio {
    fn latency(&self) -> u32 {
        self.latency
    }
    fn tail(&self) -> u32 {
        self.tail
    }
    fn knobs(&self) -> Vec<Knob> {
        self.kit.table.all()
    }
    fn omitted(&self) -> u32 {
        self.kit.table.omitted
    }
    fn set(&mut self, id: u32, value: f64) {
        let kit = &self.kit;
        if let Some((place, value)) = kit.table.accepts(id, value)
            && let Some(knob) = kit.table.get(place)
        {
            self.edit += 1;
            kit.table.stand(place, value, self.edit);
            let value = normal(knob, value);
            kit.changes.set(id, value);
            // The controller hears of it a little later and on its own thread.
            kit.note(place, value);
        }
    }
    fn ride(&mut self, place: usize, at: usize, value: f64) {
        let kit = &self.kit;
        if let Some(knob) = kit.table.get(place) {
            self.edit += 1;
            kit.table.stand(place, value, self.edit);
            let value = normal(knob, value);
            kit.changes.add(knob.id, at as i32, value);
            kit.note(place, value);
        }
    }
    fn place(&mut self, places: &Places) {
        self.places = *places;
    }
    fn accepts_notes(&self) -> bool {
        self.core().stage().notes
    }
    fn strike(&mut self, own: &Strike) {
        let mut own = *own;
        let channel = usize::from(own.channel & 15);
        own.at = own.at.max(self.clock[channel]);
        self.rings[channel] |= own.what == What::On;
        let to = self.kit.wheels.of(&own);
        // A control has one place for each sample, and that counts ahead of its notes. So a
        // pedal that goes down behind one of these goes down a sample later, and all that
        // follows on its channel with it.
        if let Some((id, 0.5..)) = to.filter(|_| own.number() == Some(64) && self.rings[channel]) {
            let same = |s: &Strike| (s.what, s.channel, s.at) == (What::Off, own.channel, own.at);
            let up = self.kit.changes.at(id, own.at.into());
            if up.is_some_and(|v| v < 0.5) || self.notes.iter().any(same) {
                own.at += 1;
                self.clock[channel] = own.at;
            }
        }
        if usize::from(own.at) == BLOCK {
            return self.later.push(Strike { at: 0, ..own });
        }
        let Some((id, value)) = to else {
            let place = self.notes.iter().rposition(|s| s.at <= own.at);
            return self.notes.insert(place.map_or(0, |n| n + 1), own);
        };
        let kit = &self.kit;
        kit.changes.add(id, own.at.into(), value);
        // Its window shows that too.
        if let Some(place) = kit.table.place(id) {
            kit.note(place, value);
        }
    }
    fn knows_pedal(&self, channel: u8) -> bool {
        let own = self.kit.wheels.all.get(usize::from(channel));
        own.is_some_and(|c| c[64].is_some())
    }
    fn run(&mut self, audio: &mut [Frame; BLOCK]) -> Result<()> {
        if let Some(why) = self.broken.take() {
            return Err(why.into());
        }
        let core = self.core();
        let again = core.handler.again.fetch_and(VALUES, Relaxed) & !VALUES;
        if again & RELOAD != 0 {
            // Another helper opens it with all that it has said last.
            return Err("it asks to be opened again".into());
        }
        if again & (BUS | LATE) != 0 {
            self.restart()?;
        }
        if !self.process(audio) {
            self.fails += 1;
            if self.fails >= FAILS {
                return Err("it fails all the time".into());
            }
            // Bro Tools plays the dry signal in place of what is no number.
            audio.fill([f32::NAN; 2]);
            return Ok(());
        }
        self.fails = 0;
        let tail = core.processor.tail();
        if tail != self.tail {
            self.tail = tail;
            self.news.push(News::Tail(tail));
        }
        Ok(())
    }
    fn key(&self) -> Option<String> {
        self.sides[0].key.as_ref().map(|k| k.1.clone())
    }
    fn hear(&mut self, key: Option<&[Frame; BLOCK]>) {
        self.side = key.copied();
    }
    fn check(&self) -> Result<()> {
        self.line.check()
    }
    fn door(&mut self) -> Option<brotools_hosting::Door> {
        let (core, talk) = (Arc::downgrade(&self.core()), self.line.talk.clone());
        Some(self.line.door(&self.main, move || {
            let (core, talk) = (core.clone(), talk.clone());
            Some(Box::new(move || {
                let core = core.upgrade().ok_or(ENDED)?;
                let own = core.controller.as_ref().and_then(Ptr::look);
                let look = own.ok_or("the plug-in has no window for this system")?;
                Ok(Box::new(Face {
                    look: Some(look),
                    sill: Ours::new(Sill {
                        chores: cfg!(all(unix, not(target_os = "macos")))
                            .then(|| Ours::new(Loop::default())),
                        ..Sill::default()
                    }),
                    attached: false,
                    core,
                    talk,
                }) as Box<dyn View>)
            }))
        }))
    }
    fn reset(&mut self) {
        // The ends of all notes are heard ahead of that, as not every one lets go by itself,
        // and a pedal could not go up and down at the same sample behind it.
        while !self.notes.is_empty() || !self.kit.changes.is_empty() {
            self.process(&mut [[0.; 2]; BLOCK]);
        }
        self.rings = [false; 16];
        // The next block tells.
        self.broken = self.restart().err().map(|e| e.to_string());
    }
    fn save(&mut self) {
        self.pass_on();
        let (answer, answered) = sync_channel(1);
        let (core, kit) = (self.core(), self.kit.clone());
        let call = Box::new(move || {
            // Its state has all that the controller is still to hear of.
            kit.pass(&core);
            let _ = answer.send(core.save());
        });
        // If it has ended, `saved` tells.
        let _ = self.main.send(Word::Call(call));
        self.saved = Some(answered);
    }
    fn saved(&mut self) -> Option<Saved> {
        let saved = match self.saved.as_ref()?.try_recv() {
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Saved::Failed(ENDED.into()),
            Ok(saved) => saved,
        };
        self.saved = None;
        Some(saved)
    }
    fn news(&mut self, to: &mut Vec<News>) {
        while let Ok(kit) = self.kits.pop() {
            self.renew(kit);
        }
        let mut room = TAKES;
        while let Some(said) = self.line.said(&mut room) {
            match said {
                Said::Hand(_, hand) => self.hand(hand),
                Said::Pane(number, pane) => {
                    if pane != Pane::Open {
                        self.held.clear();
                        self.news.push(News::Hand(HandMove::AllOff));
                    }
                    self.news.push(News::Window(number, pane));
                }
            }
        }
        to.append(&mut self.news);
    }
}
impl Drop for Audio {
    fn drop(&mut self) {
        // It goes along with the last word, behind all that was sent before. If the main
        // thread has ended there is no place where it could end.
        let core = self.core.take();
        // Its window goes first.
        let _ = self.main.send(Word::Hide(None));
        if let Err(e) = self.main.send(Word::Call(Box::new(move || drop(core)))) {
            std::mem::forget(e);
        }
    }
}
