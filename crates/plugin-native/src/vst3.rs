//! VST3 plug-ins, in safe code on top of `com`. All that the rules of VST3 want on the
//! main thread is done there, by way of `Word::Call`. Audio runs on the thread that
//! speaks with Bro Tools.
use super::{
    com::{
        self, About, Buses, Changes, Component, Context, Controller, Factory, Handler, Host, INPUT,
        Info, OUTPUT, Ours, Point, Processor, Ptr, Stream,
    },
    host::{ENDED, Word},
};
use brotools_hosting::{
    Frame, Result, Unit,
    clap::{Found, LONG, MOST, VST3, parts_of, program},
    helper::{News, Opening},
    wire::{BLOCK, KNOBS, Kind, Knob, LATEST, STATE, Saved, accepted},
};
use std::{
    collections::BTreeSet,
    path::Path,
    sync::{
        Arc,
        atomic::Ordering::Relaxed,
        mpsc::{Receiver, Sender, TryRecvError, sync_channel},
    },
    time::{Duration, Instant},
};

/// What a controller can want to be read again.
const SHAPE: u32 = 1 | 2 | 8;
const VALUES: u32 = 4 | 16;
/// Flags of a control.
const AUTOMATED: i32 = 1;
const SHOWS: i32 = 2;
const HIDDEN: i32 = 16;
/// Left and right, or one in the middle.
const STEREO: u64 = 3;
/// More buses than this, or channels in one, make no sense here.
const BUSES: i32 = 32;
const CHANNELS: i32 = 64;
/// So many blocks that fail one after the other are the end of it.
const FAILS: u32 = 64;
/// Ahead of a state, which is that of the component and then that of its controller.
const HEAD: &[u8; 4] = b"VST3";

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
    });
    Ok(all.collect())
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
    }
}

/// Channels of every bus of one side, and which one the track goes through.
#[derive(Clone, Debug, Default, PartialEq)]
struct Side {
    channels: Vec<usize>,
    main: usize,
}
/// What may only change while it is stopped.
struct Shape {
    sides: [Side; 2],
    latency: u32,
}
/// A plug-in with both its halves. It is let go of in the order in which this is written.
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
}
impl Core {
    fn open(id: &str, file: &Path, rate: u32) -> Result<Self> {
        let factory = load(file)?;
        let host = Ours::new(Host);
        factory.greet(&host);
        let class = com::text_id(id).ok_or("this names no plug-in")?;
        let component = factory.make::<Component>(&class);
        let component = component.ok_or("the file has no such plug-in")?;
        if !component.begin(&host) {
            return Err("it does not begin".into());
        }
        let processor = component.query::<Processor>();
        let processor = processor.ok_or("it processes no audio")?;
        let handler = Ours::new(Handler::default());
        let one = component.query::<Controller>();
        let apart = one.is_none();
        let controller = one.or_else(|| {
            let own = factory.make::<Controller>(&component.controller()?)?;
            own.begin(&host).then_some(own)
        });
        let mut links = None;
        if let Some(own) = &controller {
            own.handler(Some(&handler));
            if let (true, Some(a), Some(b)) = (apart, component.query(), own.query()) {
                let [a, b]: [Ptr<Point>; 2] = [a, b];
                a.connect(&b);
                b.connect(&a);
                links = Some([a, b]);
            }
        }
        let own = Self {
            links,
            controller,
            apart,
            processor,
            component,
            handler,
            _host: host,
            rate,
        };
        // The controller has to know where the component stands.
        let state = Stream::of(&[], STATE);
        if own.component.save(&state) {
            own.tell(&state.take());
        }
        Ok(own)
    }
    fn tell(&self, state: &[u8]) {
        if let Some(own) = &self.controller {
            own.hear(&Stream::of(state, STATE));
        }
    }
    fn load(&self, state: &[u8]) -> Result<()> {
        let parts = || {
            let rest = state.strip_prefix(HEAD)?;
            let (long, rest) = rest.split_first_chunk::<4>()?;
            rest.split_at_checked(u32::from_le_bytes(*long) as usize)
        };
        let (own, more) = parts().ok_or("its state is not one of VST3")?;
        if !own.is_empty() {
            if !self.component.load(&Stream::of(own, STATE)) {
                return Err("it does not take back its state".into());
            }
            self.tell(own);
        }
        if let (Some(own), false) = (&self.controller, more.is_empty()) {
            own.load(&Stream::of(more, STATE));
        }
        Ok(())
    }
    fn save(&self) -> Saved {
        let [own, more] = [(); 2].map(|()| Stream::of(&[], STATE));
        let said = self.component.save(&own);
        let more_said = self.controller.as_ref().is_some_and(|c| c.save(&more));
        if !said && !more_said {
            return Saved::Nothing;
        }
        if !said {
            return Saved::Failed("it does not say its state".into());
        }
        let own = own.take();
        let long = own.len() as u32;
        // What the controller could only say in part is of no use.
        let more = if more_said { more.take() } else { vec![] };
        let all = [&HEAD[..], &long.to_le_bytes(), &own, &more].concat();
        match all.len() <= STATE {
            true => Saved::State(all.into()),
            false => Saved::Failed("the state is too large".into()),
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
    fn set(&self, id: u32, value: f64) {
        if let Some(own) = &self.controller {
            own.set(id, value);
        }
    }
    fn side(&self, way: i32) -> Result<Side> {
        let name = if way == INPUT { "input" } else { "output" };
        let count = self.component.buses(way);
        if !(1..=BUSES).contains(&count) {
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
            }
            side.channels.push(channels as usize);
        }
        side.main = main.ok_or(format!("none of its audio {name}s is the main one"))?;
        match side.channels[side.main] {
            1 | 2 => Ok(side),
            n => Err(format!("its main {name} has {n} channels, not one or two").into()),
        }
    }
    fn start(&self) -> Result<Shape> {
        // Two channels, if it can. Else it stays as it is.
        let sides = [self.side(INPUT), self.side(OUTPUT)];
        let ways = [INPUT, OUTPUT];
        let counts = ways.map(|w| self.component.buses(w).clamp(0, BUSES));
        let main = [0, 1].map(|n| {
            let kind = |b: i32| self.component.bus(ways[n], b).map(|b| b.kind);
            let at = |b: &i32| kind(*b) == Some(0);
            (0..counts[n]).find(at).unwrap_or(0) as usize
        });
        let mut wanted = [0, 1].map(|n| {
            let own = |b| self.processor.arrangement(ways[n], b).unwrap_or(0);
            let mut all = (0..counts[n]).map(own).collect::<Vec<_>>();
            all.get_mut(main[n]).into_iter().for_each(|a| *a = STEREO);
            all
        });
        let sides = match self.processor.arrange(&mut wanted) {
            true => [self.side(INPUT)?, self.side(OUTPUT)?],
            false => {
                let [i, o] = sides;
                [i?, o?]
            }
        };
        if !self.processor.setup(self.rate.into(), BLOCK) {
            return Err("it does not play at this rate".into());
        }
        for (way, side) in ways.into_iter().zip(&sides) {
            for n in 0..side.channels.len() {
                self.component.open_bus(way, n as i32, n == side.main);
            }
        }
        if !self.component.activate(true) {
            return Err("it does not start".into());
        }
        self.processor.processing(true);
        let latency = self.processor.latency();
        if latency > LATEST {
            self.stop();
            return Err(format!("a delay of {latency} frames is too long").into());
        }
        Ok(Shape { sides, latency })
    }
    fn stop(&self) {
        self.processor.processing(false);
        self.component.activate(false);
    }
    fn close(&self) {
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
fn there<T: Send + 'static>(
    main: &Sender<Word>,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T> {
    let (say, said) = sync_channel(1);
    let call = Box::new(move || _ = say.send(work()));
    main.send(Word::Call(call)).map_err(|_| ENDED)?;
    said.recv().map_err(|_| ENDED.into())
}

/// The audio of one plug-in.
struct Audio {
    core: Arc<Core>,
    main: Sender<Word>,
    sides: [Side; 2],
    buses: [Buses; 2],
    latency: u32,
    tail: u32,
    knobs: Vec<Knob>,
    omitted: u32,
    changes: Ours<Changes>,
    said: Ours<Changes>,
    context: Context,
    fails: u32,
    news: Vec<News>,
    saved: Option<Receiver<Saved>>,
}
fn buses(sides: &[Side; 2]) -> [Buses; 2] {
    [0, 1].map(|n| Buses::new(&sides[n].channels, BLOCK))
}
/// Opens one, for the thread of the audio.
pub(super) fn open(how: &Opening, main: Sender<Word>) -> Result<Box<dyn Unit>> {
    let (id, file) = parts_of(VST3, how.name).ok_or("this names no plug-in")?;
    let (id, file) = (id.to_owned(), file.to_owned());
    let (rate, state) = (how.rate, how.state.map(Vec::from));
    let values = how.values.to_vec();
    let made = there(&main, move || -> Result<_> {
        let core = Core::open(&id, Path::new(&file), rate)?;
        if let Some(state) = &state {
            core.load(state)?;
        }
        let (knobs, omitted) = core.knobs();
        let mut shape = core.start()?;
        // The delay can depend on them, so they come first. They keep to the same rule
        // as those that a hand moves.
        let changes = Ours::new(Changes::default());
        for (id, value) in accepted(&knobs, &values) {
            if let Some(knob) = knobs.iter().find(|k| k.id == id) {
                changes.set(id, normal(knob, value));
                core.set(id, normal(knob, value));
            }
        }
        if !changes.last().is_empty() {
            let [mut i, mut o] = buses(&shape.sides);
            let said = Ours::new(Changes::default());
            let mut context = Context {
                rate: rate.into(),
                ..Context::default()
            };
            let all = [&changes, &said];
            core.processor
                .process(0, [&mut i, &mut o], all, &mut context);
            if core.processor.latency() != shape.latency {
                core.stop();
                shape = core.start()?;
            }
        }
        let (knobs, _) = core.knobs();
        core.handler.again.store(0, Relaxed);
        core.handler.take();
        let tail = core.processor.tail();
        Ok((Arc::new(core), shape, knobs, omitted, tail))
    })?;
    let (core, shape, knobs, omitted, tail) = made?;
    let context = Context {
        rate: rate.into(),
        ..Context::default()
    };
    Ok(Box::new(Audio {
        core,
        main,
        buses: buses(&shape.sides),
        sides: shape.sides,
        latency: shape.latency,
        tail,
        knobs,
        omitted,
        changes: Ours::new(Changes::default()),
        said: Ours::new(Changes::default()),
        context,
        fails: 0,
        news: vec![],
        saved: None,
    }))
}
impl Audio {
    fn restart(&mut self) -> Result<()> {
        let core = self.core.clone();
        let shape = there(&self.main, move || {
            core.stop();
            core.start()
        })??;
        if shape.sides != self.sides {
            (self.buses, self.sides) = (buses(&shape.sides), shape.sides);
        }
        self.latency = shape.latency;
        // What it has said of that while it started is known by now.
        self.core.handler.again.fetch_and(!SHAPE, Relaxed);
        Ok(())
    }
    /// The plug-in stands somewhere else by now, or has other controls.
    fn renew(&mut self) -> Result<()> {
        let core = self.core.clone();
        let (knobs, omitted) = there(&self.main, move || core.knobs())?;
        for new in &knobs {
            if let Some(old) = self.knobs.iter_mut().find(|k| k.id == new.id)
                && old.now != new.now
            {
                old.now = new.now;
                self.news.push(News::Moved(new.id, new.now));
            }
        }
        if self.knobs != knobs {
            self.news.push(News::Knobs(knobs.clone()));
            self.knobs = knobs;
        }
        self.omitted = omitted;
        self.news.push(News::State);
        Ok(())
    }
    /// It has moved one by itself.
    fn moved(&mut self, id: u32, value: f64) {
        let Some(knob) = self.knobs.iter_mut().find(|k| k.id == id) else {
            return;
        };
        let steps = if knob.kind.steps { knob.most as i32 } else { 0 };
        let now = shown(steps, value);
        if value.is_finite() && knob.now != now {
            knob.now = now;
            self.news.push(News::Moved(id, now));
        }
    }
    /// The controller hears of what is set, a little later and on its own thread.
    fn pass(&self, id: u32, value: f64) {
        let core = self.core.clone();
        let call = Box::new(move || core.set(id, value));
        // If the main thread has ended, the next block tells.
        let _ = self.main.send(Word::Call(call));
    }
    fn process(&mut self, audio: &mut [Frame; BLOCK]) -> bool {
        for side in &mut self.buses {
            side.all.iter_mut().flatten().for_each(|c| c.fill(0.));
        }
        match &mut self.buses[0].all[self.sides[0].main][..] {
            [one] => {
                for (x, frame) in one.iter_mut().zip(&*audio) {
                    *x = (frame[0] + frame[1]) / 2.;
                }
            }
            [left, right, ..] => {
                for (n, frame) in audio.iter().enumerate() {
                    (left[n], right[n]) = (frame[0], frame[1]);
                }
            }
            [] => {}
        }
        self.said.clear();
        let [i, o] = &mut self.buses;
        let changes = [&self.changes, &self.said];
        let processor = &self.core.processor;
        let done = processor.process(BLOCK, [i, o], changes, &mut self.context);
        self.changes.clear();
        self.context.frame += BLOCK as i64;
        for (id, value) in self.said.last() {
            self.moved(id, value);
            self.pass(id, value);
        }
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
impl Unit for Audio {
    fn latency(&self) -> u32 {
        self.latency
    }
    fn tail(&self) -> u32 {
        self.tail
    }
    fn knobs(&self) -> Vec<Knob> {
        self.knobs.clone()
    }
    fn omitted(&self) -> u32 {
        self.omitted
    }
    fn set(&mut self, id: u32, value: f64) {
        for (id, value) in accepted(&self.knobs, &[(id, value)]) {
            let knob = self.knobs.iter_mut().find(|k| k.id == id);
            let Some(knob) = knob else { continue };
            knob.now = value;
            let value = normal(knob, value);
            self.changes.set(id, value);
            self.pass(id, value);
        }
    }
    fn run(&mut self, audio: &mut [Frame; BLOCK]) -> Result<()> {
        let again = self.core.handler.again.swap(0, Relaxed);
        if again & SHAPE != 0 {
            self.restart()?;
        }
        if again & VALUES != 0 {
            self.renew()?;
        }
        for (id, value) in self.core.handler.take() {
            self.changes.set(id, value);
            self.moved(id, value);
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
        let tail = self.core.processor.tail();
        if tail != self.tail {
            self.tail = tail;
            self.news.push(News::Tail(tail));
        }
        Ok(())
    }
    fn reset(&mut self) {
        if let Err(e) = self.restart() {
            eprintln!("brotools-plugin-helper: {e}");
        }
    }
    fn save(&mut self) {
        let (answer, answered) = sync_channel(1);
        let core = self.core.clone();
        let call = Box::new(move || _ = answer.send(core.save()));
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
    fn news(&mut self) -> Vec<News> {
        std::mem::take(&mut self.news)
    }
}
impl Drop for Audio {
    fn drop(&mut self) {
        // The last one that has it is the main thread, where it also has to be let go of.
        let core = self.core.clone();
        let _ = self.main.send(Word::Call(Box::new(move || {
            core.close();
            let since = Instant::now();
            while Arc::strong_count(&core) > 1 && since.elapsed() < Duration::from_secs(1) {
                std::thread::yield_now();
            }
        })));
    }
}
